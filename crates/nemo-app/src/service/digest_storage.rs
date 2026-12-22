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
    let acquired = nemo_fs::lock::try_lock_file(&file)
        .map_err(|error| CoreError::Persistence(format!("verrou du run digest : {error}")))?;
    if !acquired {
        return Err(CoreError::Conflict(
            "ce run digest est déjà utilisé par un autre processus".to_owned(),
        )
        .into());
    }
    Ok(file)
}
