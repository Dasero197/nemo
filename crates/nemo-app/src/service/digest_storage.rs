// Internal helpers for the service layer.
use super::*;

pub(super) fn acquire_digest_run_lock(
    vault: &Vault,
    run_directory: &Path,
    create_if_missing: bool,
) -> Result<File, AppError> {
    let relative = run_directory.join(".active.lock");
    let absolute = vault.resolve_relative(&relative)?;
    match fs::symlink_metadata(&absolute) {
        Ok(metadata) if !metadata.is_file() || metadata.file_type().is_symlink() => {
            return Err(CoreError::Conflict(
                "le verrou du run digest n'est pas un fichier régulier".to_owned(),
            )
            .into());
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && !create_if_missing => {
            return Err(CoreError::Conflict(
                "le run digest ne possède pas de verrou d'activité".to_owned(),
            )
            .into());
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut options = OpenOptions::new();
            options.read(true).write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&absolute) {
                Ok(file) => {
                    FileExt::try_lock_exclusive(&file).map_err(|error| {
                        CoreError::Conflict(format!(
                            "verrouillage du run digest impossible : {error}"
                        ))
                    })?;
                    return Ok(file);
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(CoreError::Persistence(format!(
                        "création du verrou digest : {error}"
                    ))
                    .into());
                }
            }
        }
        Err(error) => {
            return Err(
                CoreError::Persistence(format!("inspection du verrou digest : {error}")).into()
            );
        }
    }
    let file =
        OpenOptions::new().read(true).write(true).open(&absolute).map_err(|error| {
            CoreError::Persistence(format!("ouverture du verrou digest : {error}"))
        })?;
    if !file
        .metadata()
        .map_err(|error| {
            CoreError::Persistence(format!("inspection du verrou digest ouvert : {error}"))
        })?
        .is_file()
    {
        return Err(CoreError::Conflict(
            "le verrou du run digest n'est pas un fichier régulier".to_owned(),
        )
        .into());
    }
    FileExt::try_lock_exclusive(&file).map_err(|_| {
        CoreError::Conflict("ce run digest est déjà utilisé par un autre processus".to_owned())
    })?;
    Ok(file)
}

pub(super) fn copy_digest_pipeline_directory(
    vault: &Vault,
    source_run_directory: &Path,
    target_run_directory: &Path,
) -> Result<(), AppError> {
    let source_relative = source_run_directory.join("pipeline");
    let target_relative = target_run_directory.join("pipeline");
    let source = vault.resolve_relative(&source_relative)?;
    let target = vault.resolve_relative(&target_relative)?;
    let source_metadata = fs::symlink_metadata(&source).map_err(|error| {
        CoreError::Persistence(format!("inspection du pipeline source : {error}"))
    })?;
    if !source_metadata.is_dir() || source_metadata.file_type().is_symlink() {
        return Err(CoreError::Conflict(
            "le pipeline source n'est pas un répertoire sûr".to_owned(),
        )
        .into());
    }
    if fs::symlink_metadata(&target).is_ok() {
        return Err(CoreError::Conflict(
            "le dossier pipeline de la nouvelle tentative existe déjà".to_owned(),
        )
        .into());
    }
    let mut copied_bytes = 0_u64;
    let mut copied_entries = 0_usize;
    let result =
        copy_digest_directory_tree(&source, &target, &mut copied_bytes, &mut copied_entries);
    if let Err(error) = result {
        let _ = fs::remove_dir_all(&target);
        return Err(error);
    }
    if let Err(error) = DigestPipelineStore::open(vault, target_run_directory) {
        let _ = fs::remove_dir_all(&target);
        return Err(
            CoreError::Persistence(format!("vérification du pipeline restauré : {error}")).into()
        );
    }
    Ok(())
}

pub(super) fn copy_digest_directory_tree(
    source: &Path,
    target: &Path,
    copied_bytes: &mut u64,
    copied_entries: &mut usize,
) -> Result<(), AppError> {
    let source_metadata = fs::symlink_metadata(source).map_err(|error| {
        CoreError::Persistence(format!("inspection d'un artefact de pipeline : {error}"))
    })?;
    if !source_metadata.is_dir() || source_metadata.file_type().is_symlink() {
        return Err(CoreError::Conflict(
            "un dossier du pipeline contient un type de fichier interdit".to_owned(),
        )
        .into());
    }
    fs::create_dir(target).map_err(|error| {
        CoreError::Persistence(format!(
            "création du dossier restauré {} : {error}",
            target.display()
        ))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(target, fs::Permissions::from_mode(0o700)).map_err(|error| {
            CoreError::Persistence(format!("protection du dossier restauré : {error}"))
        })?;
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(source)
        .map_err(|error| CoreError::Persistence(format!("lecture du pipeline source : {error}")))?
    {
        if entries.len() >= MAX_DIGEST_PIPELINE_COPY_ENTRIES {
            return Err(CoreError::Conflict(format!(
                "le pipeline contient plus de {MAX_DIGEST_PIPELINE_COPY_ENTRIES} entrées dans un même dossier"
            )).into());
        }
        entries.push(entry.map_err(|error| {
            CoreError::Persistence(format!("lecture d'une entrée de pipeline : {error}"))
        })?);
    }
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        *copied_entries = copied_entries.saturating_add(1);
        if *copied_entries > MAX_DIGEST_PIPELINE_COPY_ENTRIES {
            return Err(CoreError::Conflict(format!(
                "le pipeline contient plus de {MAX_DIGEST_PIPELINE_COPY_ENTRIES} entrées"
            ))
            .into());
        }
        let source_path = entry.path();
        let target_path = target.join(entry.file_name());
        let metadata = fs::symlink_metadata(&source_path).map_err(|error| {
            CoreError::Persistence(format!("inspection d'un artefact de pipeline : {error}"))
        })?;
        if metadata.file_type().is_symlink() {
            return Err(CoreError::Conflict(
                "un lien symbolique est interdit dans les artefacts du pipeline".to_owned(),
            )
            .into());
        }
        if metadata.is_dir() {
            copy_digest_directory_tree(&source_path, &target_path, copied_bytes, copied_entries)?;
        } else if metadata.is_file() {
            *copied_bytes = copied_bytes.checked_add(metadata.len()).ok_or_else(|| {
                CoreError::Conflict("la taille du pipeline restauré déborde".to_owned())
            })?;
            if *copied_bytes > MAX_DIGEST_PIPELINE_COPY_BYTES {
                return Err(CoreError::Conflict(format!(
                    "le pipeline dépasse la limite de copie de {} Mio",
                    MAX_DIGEST_PIPELINE_COPY_BYTES / (1024 * 1024)
                ))
                .into());
            }
            let input = File::open(&source_path).map_err(|error| {
                CoreError::Persistence(format!("ouverture d'un artefact source : {error}"))
            })?;
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut output = options.open(&target_path).map_err(|error| {
                CoreError::Persistence(format!("création d'un artefact restauré : {error}"))
            })?;
            let mut bounded_input = input.take(metadata.len().saturating_add(1));
            let copied = std::io::copy(&mut bounded_input, &mut output).map_err(|error| {
                CoreError::Persistence(format!("copie d'un artefact de pipeline : {error}"))
            })?;
            output.sync_all().map_err(|error| {
                CoreError::Persistence(format!("synchronisation d'un artefact restauré : {error}"))
            })?;
            if copied != metadata.len() {
                return Err(CoreError::Conflict(
                    "un artefact source a changé de taille pendant la copie".to_owned(),
                )
                .into());
            }
        } else {
            return Err(CoreError::Conflict(
                "un type de fichier spécial est interdit dans les artefacts du pipeline".to_owned(),
            )
            .into());
        }
    }
    Ok(())
}
