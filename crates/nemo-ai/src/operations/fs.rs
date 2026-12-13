//! Accès disque du magasin d'opérations : chemins, garde-fous et écritures atomiques.
use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use super::*;
use crate::AiStorageError;

pub(super) fn read_optional_json(
    path: Option<&str>,
    vault: &Path,
) -> Result<Option<Value>, AiStorageError> {
    let Some(path) = path else {
        return Ok(None);
    };

    let relative = Path::new(path);
    if relative.is_absolute() || path.contains('\\') {
        return Err(AiStorageError::Conflict(
            "chemin d'artefact d'opération IA invalide".to_owned(),
        ));
    }
    let components = relative.components().collect::<Vec<_>>();
    if components.len() < 2
        || !matches!(components.first(), Some(std::path::Component::Normal(root)) if root.to_str() == Some("operations"))
        || components.iter().any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err(AiStorageError::Conflict(
            "chemin d'artefact d'opération IA hors du répertoire autorisé".to_owned(),
        ));
    }

    let mut absolute = vault.to_path_buf();
    for (index, component) in components.iter().enumerate() {
        let part = match component {
            std::path::Component::Normal(part) => part,
            _ => {
                return Err(AiStorageError::Conflict(
                    "chemin d'artefact d'opération IA invalide".to_owned(),
                ));
            }
        };
        absolute.push(part);
        let metadata = match fs::symlink_metadata(&absolute) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(AiStorageError::Persistence(format!(
                    "inspection d'un artefact d'opération IA: {error}"
                )));
            }
        };
        let is_last = index + 1 == components.len();
        if metadata.file_type().is_symlink() {
            return Err(AiStorageError::Conflict(
                "les liens symboliques sont interdits dans les artefacts d'opération IA".to_owned(),
            ));
        }
        if is_last {
            if !metadata.is_file() {
                return Ok(None);
            }
        } else if !metadata.is_dir() {
            return Err(AiStorageError::Conflict(
                "un composant du chemin d'artefact n'est pas un répertoire".to_owned(),
            ));
        }
    }

    let canonical_vault = fs::canonicalize(vault)
        .map_err(|error| AiStorageError::Persistence(format!("résolution du vault: {error}")))?;
    let canonical_artifact = fs::canonicalize(&absolute).map_err(|error| {
        AiStorageError::Persistence(format!("résolution de l'artefact IA: {error}"))
    })?;
    if !canonical_artifact.starts_with(&canonical_vault) {
        return Err(AiStorageError::Conflict("l'artefact d'opération IA sort du vault".to_owned()));
    }

    let metadata = fs::metadata(&canonical_artifact).map_err(|error| {
        AiStorageError::Persistence(format!(
            "inspection JSON d'un artefact d'opération IA: {error}"
        ))
    })?;
    let maximum_bytes =
        if relative.file_name().and_then(|name| name.to_str()) == Some("raw-response.json") {
            MAX_RAW_RESPONSE_BYTES
        } else {
            MAX_OPERATION_ARTIFACT_BYTES
        };
    if metadata.len() > maximum_bytes {
        return Err(AiStorageError::Persistence(format!(
            "artefact d'opération IA trop volumineux : {} octets (maximum : {} octets)",
            metadata.len(),
            maximum_bytes
        )));
    }
    let bytes = fs::read(&canonical_artifact).map_err(|error| {
        AiStorageError::Persistence(format!("lecture JSON d'un artefact d'opération IA: {error}"))
    })?;
    let value = serde_json::from_slice(&bytes).map_err(|error| {
        AiStorageError::Persistence(format!(
            "désérialisation JSON d'un artefact d'opération IA: {error}"
        ))
    })?;
    Ok(Some(value))
}

impl AiOperationStore {
    pub(super) fn operations_root(&self) -> PathBuf {
        self.vault.join("operations")
    }

    pub(super) fn operation_dir(&self, operation_id: &str) -> PathBuf {
        self.operations_root().join(operation_id)
    }

    pub(super) fn record_path(&self, operation_id: &str) -> PathBuf {
        self.operation_dir(operation_id).join("operation.json")
    }

    pub(super) fn validate_operation_id(operation_id: &str) -> Result<(), AiStorageError> {
        let parsed = Uuid::parse_str(operation_id).map_err(|_| {
            AiStorageError::Conflict("identifiant d'opération IA invalide".to_owned())
        })?;
        if parsed.to_string() != operation_id {
            return Err(AiStorageError::Conflict("identifiant d'opération IA invalide".to_owned()));
        }
        Ok(())
    }

    pub(super) fn ensure_real_directory_if_present(
        path: &Path,
        label: &str,
    ) -> Result<(), AiStorageError> {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                Err(AiStorageError::Conflict(format!("{label} doit être un répertoire réel")))
            }
            Ok(_) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => {
                Err(AiStorageError::Persistence(format!("inspection de {label}: {error}")))
            }
        }
    }

    pub(super) fn ensure_operation_storage_is_safe(
        &self,
        operation_id: &str,
    ) -> Result<(), AiStorageError> {
        Self::validate_operation_id(operation_id)?;
        let root = self.operations_root();
        let operation_dir = self.operation_dir(operation_id);
        Self::ensure_real_directory_if_present(&root, "le dossier des opérations IA")?;
        Self::ensure_real_directory_if_present(&operation_dir, "le dossier de l'opération IA")?;
        let record_path = self.record_path(operation_id);
        match fs::symlink_metadata(&record_path) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                Err(AiStorageError::Conflict(
                    "le manifeste de l'opération IA doit être un fichier régulier".to_owned(),
                ))
            }
            Ok(_) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(AiStorageError::Persistence(format!(
                "inspection du manifeste d'opération IA: {error}"
            ))),
        }
    }

    pub(super) fn write_json<T: Serialize>(
        &self,
        path: &Path,
        value: &T,
    ) -> Result<(), AiStorageError> {
        let bytes = serde_json::to_vec_pretty(value).map_err(|error| {
            AiStorageError::Persistence(format!("sérialisation opération IA: {error}"))
        })?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_OPERATION_ARTIFACT_BYTES {
            return Err(AiStorageError::Conflict(format!(
                "artefact JSON d'opération IA trop volumineux (maximum : {} octets)",
                MAX_OPERATION_ARTIFACT_BYTES
            )));
        }
        self.write_bytes_atomic(path, &bytes)
    }

    pub(super) fn write_bytes_atomic(
        &self,
        path: &Path,
        bytes: &[u8],
    ) -> Result<(), AiStorageError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                AiStorageError::Persistence(format!(
                    "création du dossier opération IA {}: {error}",
                    parent.display()
                ))
            })?;
        }
        let file_name = path.file_name().and_then(|name| name.to_str()).unwrap_or("artifact.bin");
        let temporary_path = path.with_file_name(format!(".{file_name}.{}.tmp", Uuid::now_v7()));
        let write_result = (|| -> std::io::Result<()> {
            let mut file =
                fs::OpenOptions::new().write(true).create_new(true).open(&temporary_path)?;
            std::io::Write::write_all(&mut file, bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temporary_path, path)?;
            if let Some(parent) = path.parent()
                && let Ok(directory) = fs::File::open(parent)
            {
                directory.sync_all()?;
            }
            Ok(())
        })();
        if let Err(error) = write_result {
            let _remove_temporary = fs::remove_file(&temporary_path);
            return Err(AiStorageError::Persistence(format!(
                "écriture atomique opération IA {}: {error}",
                path.display()
            )));
        }
        Ok(())
    }

    pub(super) fn write_bytes_immutable(
        &self,
        path: &Path,
        bytes: &[u8],
    ) -> Result<(), AiStorageError> {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                Err(AiStorageError::Conflict(
                    "un artefact IA immuable existant doit être un fichier régulier".to_owned(),
                ))
            }
            Ok(metadata) => {
                if metadata.len() > MAX_OPERATION_ARTIFACT_BYTES {
                    return Err(AiStorageError::Persistence(
                        "artefact IA immuable existant trop volumineux".to_owned(),
                    ));
                }
                let existing = fs::read(path).map_err(|error| {
                    AiStorageError::Persistence(format!(
                        "lecture de l'artefact IA immuable {} : {error}",
                        path.display()
                    ))
                })?;
                if existing != bytes {
                    return Err(AiStorageError::Conflict(
                        "un artefact IA immuable existe déjà avec un contenu différent".to_owned(),
                    ));
                }
                Ok(())
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.write_bytes_atomic(path, bytes)
            }
            Err(error) => Err(AiStorageError::Persistence(format!(
                "inspection de l'artefact IA immuable {} : {error}",
                path.display()
            ))),
        }
    }

    pub(super) fn write_json_immutable<T: Serialize>(
        &self,
        path: &Path,
        value: &T,
    ) -> Result<(), AiStorageError> {
        let bytes = serde_json::to_vec_pretty(value).map_err(|error| {
            AiStorageError::Persistence(format!(
                "sérialisation de l'artefact IA immuable : {error}"
            ))
        })?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_OPERATION_ARTIFACT_BYTES {
            return Err(AiStorageError::Conflict(format!(
                "artefact IA immuable trop volumineux (maximum : {} octets)",
                MAX_OPERATION_ARTIFACT_BYTES
            )));
        }
        self.write_bytes_immutable(path, &bytes)
    }
}
