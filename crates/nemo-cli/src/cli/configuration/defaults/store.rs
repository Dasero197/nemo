//! Lecture, validation et écriture atomique de `defaults.toml`.
use super::*;

pub(crate) fn load_defaults(path: &Path) -> Result<DefaultsRegistry> {
    let defaults = read_defaults_unvalidated(path)?;
    defaults.validate().with_context(|| {
        format!(
            "validation des defaults {} ; corrige le fichier, retire la clé fautive avec `nemo config defaults reset <clé>` ou repars des valeurs livrées avec `nemo config defaults reset`",
            path.display()
        )
    })?;
    Ok(defaults)
}

/// Lit `defaults.toml` sans le valider : `defaults reset` doit pouvoir réparer un fichier
/// qui ne passe plus la validation (clé inconnue, valeur hors bornes).
pub(super) fn read_defaults_unvalidated(path: &Path) -> Result<DefaultsRegistry> {
    if let Some(config_directory) = path.parent() {
        nemo_asr::migrate_legacy_configuration(config_directory, path)
            .with_context(|| format!("migration ASR du fichier {}", path.display()))?;
    }
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(DefaultsRegistry::default());
        }
        Err(error) => return Err(error).with_context(|| format!("lecture de {}", path.display())),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!(
            "les defaults doivent être un fichier régulier, pas un lien symbolique : {}",
            path.display()
        );
    }
    if metadata.len() > MAX_PROVIDER_CONFIG_BYTES {
        bail!("le fichier defaults dépasse {MAX_PROVIDER_CONFIG_BYTES} octets");
    }
    let raw = fs::read_to_string(path)
        .with_context(|| format!("lecture UTF-8 des defaults {}", path.display()))?;
    toml::from_str(&raw).with_context(|| {
        format!(
            "analyse des defaults {} ; corrige le fichier ou repars des valeurs livrées avec `nemo config defaults reset`",
            path.display()
        )
    })
}

pub(crate) fn save_defaults(path: &Path, defaults: &DefaultsRegistry) -> Result<()> {
    defaults.validate().context("validation des defaults")?;
    let parent = path.parent().context("répertoire parent des defaults absent")?;
    fs::create_dir_all(parent)
        .with_context(|| format!("création du répertoire de configuration {}", parent.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).with_context(|| {
            format!("protection du répertoire de configuration {}", parent.display())
        })?;
    }
    if let Ok(metadata) = fs::symlink_metadata(path) {
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            bail!(
                "refus d'écraser des defaults non réguliers ou un lien symbolique : {}",
                path.display()
            );
        }
    }
    let serialized = toml::to_string_pretty(defaults).context("sérialisation des defaults")?;
    if serialized.len() as u64 > MAX_PROVIDER_CONFIG_BYTES {
        bail!("le fichier defaults dépasse {MAX_PROVIDER_CONFIG_BYTES} octets");
    }
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let temporary = parent.join(format!(".defaults-{}-{nonce}.partial", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| -> Result<()> {
        let mut file = options.open(&temporary).with_context(|| {
            format!("création des defaults temporaires {}", temporary.display())
        })?;
        file.write_all(serialized.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, path)
            .with_context(|| format!("publication des defaults {}", path.display()))?;
        if let Ok(directory) = fs::File::open(parent) {
            let _ = directory.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _remove_temporary = fs::remove_file(&temporary);
    }
    result
}
