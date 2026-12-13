//! Garde-fous du système de fichiers : répertoires de confiance, liens symboliques et lecture bornée.
use super::*;

pub(super) fn config_parent(path: &Path) -> &Path {
    path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."))
}

/// Vérifie chaque composant du chemin au lieu de ne contrôler que son dernier
/// répertoire : un parent intermédiaire symbolique redirigerait sinon la lecture
/// ou l'écriture hors du répertoire de configuration attendu.
pub(super) fn ensure_directory_chain(path: &Path, label: &str) -> Result<(), ProviderConfigError> {
    let trusted = trusted_base(path);
    if let Some(base) = &trusted {
        fs::create_dir_all(base).map_err(|error| {
            ProviderConfigError::Invalid(format!(
                "création de {label} {} : {error}",
                base.display()
            ))
        })?;
    }
    let skipped = trusted.as_ref().map_or(0, |base| base.components().count());
    let mut current = PathBuf::new();
    for (index, component) in path.components().enumerate() {
        current.push(component.as_os_str());
        if index < skipped {
            continue;
        }
        match fs::symlink_metadata(&current) {
            Ok(metadata) => validate_directory_metadata(&metadata, &current, label)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                match fs::create_dir(&current) {
                    Ok(()) => {}
                    Err(create_error)
                        if create_error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(create_error) => {
                        return Err(ProviderConfigError::Invalid(format!(
                            "création de {label} {} : {create_error}",
                            current.display()
                        )));
                    }
                }
                let metadata = fs::symlink_metadata(&current).map_err(|metadata_error| {
                    ProviderConfigError::Invalid(format!(
                        "inspection de {label} {} : {metadata_error}",
                        current.display()
                    ))
                })?;
                validate_directory_metadata(&metadata, &current, label)?;
            }
            Err(error) => {
                return Err(ProviderConfigError::Invalid(format!(
                    "inspection de {label} {} : {error}",
                    current.display()
                )));
            }
        }
    }
    Ok(())
}

/// Répertoire de configuration de l'utilisateur lorsque `path` s'y trouve.
///
/// Ses ancêtres et lui-même appartiennent à l'utilisateur (dotfiles liés,
/// `/home` ou `/tmp` symboliques) : qui les contrôle contrôle déjà le fichier.
/// Le refus des liens symboliques ne porte donc que sur ce que Nemo crée dessous.
pub(super) fn trusted_base(path: &Path) -> Option<PathBuf> {
    let base = nemo_config::user_config_directory().ok()?;
    (path.is_absolute() && path.starts_with(&base)).then_some(base)
}

pub(super) fn validate_directory_metadata(
    metadata: &fs::Metadata,
    path: &Path,
    label: &str,
) -> Result<(), ProviderConfigError> {
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(ProviderConfigError::Invalid(format!(
            "{label} doit être un répertoire réel non symbolique : {}",
            path.display()
        )));
    }
    Ok(())
}

pub(super) fn validate_existing_directory_chain(
    path: &Path,
    label: &str,
) -> Result<bool, ProviderConfigError> {
    let trusted = trusted_base(path);
    if let Some(base) = &trusted {
        match fs::metadata(base) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => {
                return Err(ProviderConfigError::Invalid(format!(
                    "{label} doit être un répertoire : {}",
                    base.display()
                )));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => {
                return Err(ProviderConfigError::Invalid(format!(
                    "inspection de {label} {} : {error}",
                    base.display()
                )));
            }
        }
    }
    let skipped = trusted.as_ref().map_or(0, |base| base.components().count());
    let mut current = PathBuf::new();
    for (index, component) in path.components().enumerate() {
        current.push(component.as_os_str());
        if index < skipped {
            continue;
        }
        match fs::symlink_metadata(&current) {
            Ok(metadata) => validate_directory_metadata(&metadata, &current, label)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => {
                return Err(ProviderConfigError::Invalid(format!(
                    "inspection de {label} {} : {error}",
                    current.display()
                )));
            }
        }
    }
    Ok(true)
}

pub(super) fn read_optional_regular_file(
    path: &Path,
    label: &str,
) -> Result<Option<String>, ProviderConfigError> {
    let parent = config_parent(path);
    if !validate_existing_directory_chain(parent, "répertoire de configuration")? {
        return Ok(None);
    }

    let metadata_before_open = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(ProviderConfigError::Invalid(format!("inspection de {label} : {error}")));
        }
    };
    if metadata_before_open.file_type().is_symlink() || !metadata_before_open.is_file() {
        return Err(ProviderConfigError::Invalid(format!(
            "{label} doit être un fichier régulier non symbolique"
        )));
    }
    if metadata_before_open.len() > MAX_AI_CONFIG_BYTES {
        return Err(ProviderConfigError::Invalid(format!(
            "{label} dépasse la limite de {MAX_AI_CONFIG_BYTES} octets"
        )));
    }

    // La lecture elle-même est bornée : le contrôle de taille par metadata ne
    // suffit pas si le fichier est agrandi entre l'inspection et sa lecture.
    let file = File::open(path)
        .map_err(|error| ProviderConfigError::Invalid(format!("lecture de {label} : {error}")))?;
    let opened_metadata = file.metadata().map_err(|error| {
        ProviderConfigError::Invalid(format!("inspection de {label} ouvert : {error}"))
    })?;
    if !opened_metadata.is_file() || opened_metadata.len() > MAX_AI_CONFIG_BYTES {
        return Err(ProviderConfigError::Invalid(format!(
            "{label} doit rester un fichier régulier inférieur à {MAX_AI_CONFIG_BYTES} octets"
        )));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata_before_open.dev() != opened_metadata.dev()
            || metadata_before_open.ino() != opened_metadata.ino()
        {
            return Err(ProviderConfigError::Invalid(format!(
                "{label} a été remplacé pendant son ouverture"
            )));
        }
    }

    let metadata_after_open = fs::symlink_metadata(path).map_err(|error| {
        ProviderConfigError::Invalid(format!("réinspection de {label} : {error}"))
    })?;
    if metadata_after_open.file_type().is_symlink() || !metadata_after_open.is_file() {
        return Err(ProviderConfigError::Invalid(format!(
            "{label} a été remplacé par un chemin non régulier pendant son ouverture"
        )));
    }

    let mut bytes = Vec::with_capacity(opened_metadata.len().min(MAX_AI_CONFIG_BYTES) as usize);
    file.take(MAX_AI_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| ProviderConfigError::Invalid(format!("lecture de {label} : {error}")))?;
    if bytes.len() as u64 > MAX_AI_CONFIG_BYTES {
        return Err(ProviderConfigError::Invalid(format!(
            "{label} dépasse la limite de {MAX_AI_CONFIG_BYTES} octets"
        )));
    }
    String::from_utf8(bytes).map(Some).map_err(|error| {
        ProviderConfigError::Invalid(format!("{label} n'est pas un fichier UTF-8 valide : {error}"))
    })
}

pub(super) fn temporary_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.{}.partial", std::process::id(), Uuid::now_v7()));
    path.with_file_name(name)
}
