//! Stockage générique de checkpoints IA, indépendant des fonctionnalités métier.
use std::{fs, path::{Path, PathBuf}};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::AiStorageError;
use nemo_vault::Vault;

const CHECKPOINT_SCHEMA_VERSION: u32 = 1;
const MAX_CHECKPOINT_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiCheckpoint {
    pub schema_version: u32,
    pub operation_id: String,
    pub stage: String,
    pub checkpoint_key: String,
    pub input_fingerprint: String,
    pub semantic_version: String,
    pub request_fingerprint: String,
    pub provider_profile_id: String,
    pub model: String,
    pub result: Value,
    pub created_at: DateTime<Utc>,
}

/// Checkpoints immuables : un changement d'entrée produit une autre adresse,
/// il n'écrase jamais silencieusement un résultat déjà validé.
pub struct AiCheckpointStore {
    vault_root: PathBuf,
}

impl AiCheckpointStore {
    pub fn open(vault: &Vault) -> Self { Self { vault_root: vault.root().to_path_buf() } }

    pub fn load(
        &self,
        operation_id: &str,
        stage: &str,
        checkpoint_key: &str,
        input_fingerprint: &str,
        semantic_version: &str,
        request_fingerprint: &str,
    ) -> Result<Option<AiCheckpoint>, AiStorageError> {
        validate_operation_id(operation_id)?;
        validate_component(stage, "étape")?;
        validate_component(checkpoint_key, "clé de checkpoint")?;
        let paths = [
            self.checkpoint_path(
                operation_id,
                stage,
                checkpoint_key,
                input_fingerprint,
                semantic_version,
                request_fingerprint,
            ),
            self.legacy_checkpoint_path(
                operation_id,
                stage,
                checkpoint_key,
                input_fingerprint,
                semantic_version,
                request_fingerprint,
            ),
        ];
        for path in paths {
            if let Some(checkpoint) = read_checkpoint(
                &path,
                operation_id,
                stage,
                checkpoint_key,
                input_fingerprint,
                semantic_version,
                request_fingerprint,
            )? {
                return Ok(Some(checkpoint));
            }
        }
        Ok(None)
    }

    pub fn save(&self, checkpoint: &AiCheckpoint) -> Result<(), AiStorageError> {
        validate_operation_id(&checkpoint.operation_id)?;
        validate_component(&checkpoint.stage, "étape")?;
        validate_component(&checkpoint.checkpoint_key, "clé de checkpoint")?;
        for (label, value) in [
            ("empreinte d'entrée", checkpoint.input_fingerprint.as_str()),
            ("version sémantique", checkpoint.semantic_version.as_str()),
            ("empreinte de requête", checkpoint.request_fingerprint.as_str()),
            ("profil fournisseur", checkpoint.provider_profile_id.as_str()),
            ("modèle", checkpoint.model.as_str()),
        ] { validate_component(value, label)?; }

        let path = self.checkpoint_path(
            &checkpoint.operation_id, &checkpoint.stage, &checkpoint.checkpoint_key,
            &checkpoint.input_fingerprint,
            &checkpoint.semantic_version,
            &checkpoint.request_fingerprint,
        );
        let parent = path.parent().ok_or_else(|| AiStorageError::Conflict("chemin de checkpoint invalide".to_owned()))?;
        ensure_real_directory(parent)?;
        fs::create_dir_all(parent).map_err(|error| persist_error("création du dossier de checkpoint", error))?;
        ensure_real_directory(parent)?;

        let bytes = serde_json::to_vec_pretty(checkpoint)
            .map_err(|error| AiStorageError::Persistence(format!("sérialisation du checkpoint : {error}")))?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_CHECKPOINT_BYTES {
            return Err(AiStorageError::Conflict("checkpoint IA trop volumineux".to_owned()));
        }
        match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                use std::io::Write;
                file.write_all(&bytes).map_err(|error| persist_error("écriture du checkpoint", error))?;
                file.sync_all().map_err(|error| persist_error("synchronisation du checkpoint", error))?;
                if let Some(directory) = path.parent() {
                    if let Ok(handle) = fs::File::open(directory) { let _ = handle.sync_all(); }
                }
                Ok(())
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let existing = fs::read(&path).map_err(|read_error| persist_error("lecture du checkpoint existant", read_error))?;
                if existing == bytes { Ok(()) } else {
                    Err(AiStorageError::Conflict("un checkpoint immuable existe déjà avec un contenu différent".to_owned()))
                }
            }
            Err(error) => Err(persist_error("création du checkpoint", error)),
        }
    }

    fn checkpoint_path(
        &self, operation_id: &str, stage: &str, key: &str, input: &str,
        semantic_version: &str, request_fingerprint: &str,
    ) -> PathBuf {
        let digest = checkpoint_digest(stage, key, input, semantic_version, request_fingerprint);
        self.vault_root
            .join("ai")
            .join("checkpoints")
            .join(operation_id)
            .join(stage)
            .join(format!("{digest}.json"))
    }

    /// Emplacement historique. Conservé en lecture seule pour les vaults créés
    /// avant la séparation entre checkpoints et opérations persistées.
    fn legacy_checkpoint_path(
        &self, operation_id: &str, stage: &str, key: &str, input: &str,
        semantic_version: &str, request_fingerprint: &str,
    ) -> PathBuf {
        let digest = checkpoint_digest(stage, key, input, semantic_version, request_fingerprint);
        self.vault_root
            .join("operations")
            .join(operation_id)
            .join("checkpoints")
            .join(stage)
            .join(format!("{digest}.json"))
    }
}

fn checkpoint_digest(
    stage: &str,
    key: &str,
    input: &str,
    semantic_version: &str,
    request_fingerprint: &str,
) -> String {
    let digest = Sha256::digest(
        format!("{stage}\0{key}\0{input}\0{semantic_version}\0{request_fingerprint}").as_bytes(),
    );
    hex::encode(digest)
}

fn read_checkpoint(
    path: &Path,
    operation_id: &str,
    stage: &str,
    checkpoint_key: &str,
    input_fingerprint: &str,
    semantic_version: &str,
    request_fingerprint: &str,
) -> Result<Option<AiCheckpoint>, AiStorageError> {
    let Some(parent) = path.parent() else {
        return Err(AiStorageError::Conflict("chemin de checkpoint invalide".to_owned()));
    };
    ensure_real_directory(parent)?;
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(persist_error("inspection du checkpoint", error)),
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
            return Err(AiStorageError::Conflict("le checkpoint IA doit être un fichier régulier".to_owned()));
        }
        Ok(meta) if meta.len() > MAX_CHECKPOINT_BYTES => {
            return Err(AiStorageError::Persistence("checkpoint IA au-delà de la limite de sécurité".to_owned()));
        }
        Ok(_) => {}
    }
    let bytes = fs::read(path).map_err(|error| persist_error("lecture du checkpoint", error))?;
    let checkpoint: AiCheckpoint = serde_json::from_slice(&bytes)
        .map_err(|error| AiStorageError::Persistence(format!("checkpoint IA illisible : {error}")))?;
    if checkpoint.schema_version != CHECKPOINT_SCHEMA_VERSION
        || checkpoint.operation_id != operation_id
        || checkpoint.stage != stage
        || checkpoint.checkpoint_key != checkpoint_key
        || checkpoint.input_fingerprint != input_fingerprint
        || checkpoint.semantic_version != semantic_version
        || checkpoint.request_fingerprint != request_fingerprint
    {
        return Ok(None);
    }
    Ok(Some(checkpoint))
}

pub fn fingerprint<T: Serialize>(value: &T) -> Result<String, AiStorageError> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| AiStorageError::Persistence(format!("calcul de l'empreinte IA : {error}")))?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

fn validate_operation_id(value: &str) -> Result<(), AiStorageError> {
    let parsed = Uuid::parse_str(value).map_err(|_| AiStorageError::Conflict("identifiant d'opération IA invalide".to_owned()))?;
    if parsed.to_string() != value { return Err(AiStorageError::Conflict("identifiant d'opération IA invalide".to_owned())); }
    Ok(())
}

fn validate_component(value: &str, label: &str) -> Result<(), AiStorageError> {
    if value.is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
        return Err(AiStorageError::Conflict(format!("{label} IA invalide")));
    }
    Ok(())
}

fn ensure_real_directory(path: &Path) -> Result<(), AiStorageError> {
    let mut current = path.to_path_buf();
    let mut missing = Vec::new();
    while !current.exists() {
        missing.push(current.clone());
        if !current.pop() { break; }
    }
    if let Ok(metadata) = fs::symlink_metadata(&current) {
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(AiStorageError::Conflict("un chemin de checkpoint traverse un élément non sûr".to_owned()));
        }
    }
    for directory in missing.into_iter().rev() {
        if directory.exists() {
            let metadata = fs::symlink_metadata(&directory).map_err(|error| persist_error("inspection du chemin de checkpoint", error))?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(AiStorageError::Conflict("un chemin de checkpoint traverse un élément non sûr".to_owned()));
            }
        }
    }
    Ok(())
}

fn persist_error(context: &str, error: std::io::Error) -> AiStorageError {
    AiStorageError::Persistence(format!("{context} : {error}"))
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::AiOperationStore;
    use nemo_vault::Vault;

    fn test_vault(directory: &Path) -> Result<Vault, Box<dyn std::error::Error>> {
        Ok(Vault::initialize(directory.join("vault"), "UTC")?)
    }

    fn sample_checkpoint(operation_id: String) -> AiCheckpoint {
        AiCheckpoint {
            schema_version: CHECKPOINT_SCHEMA_VERSION,
            operation_id,
            stage: "one_shot".to_owned(),
            checkpoint_key: "result".to_owned(),
            input_fingerprint: "input-fingerprint".to_owned(),
            semantic_version: "strategy-v1".to_owned(),
            request_fingerprint: "request-fingerprint".to_owned(),
            provider_profile_id: "profile".to_owned(),
            model: "test-model".to_owned(),
            result: serde_json::json!({"ok": true}),
            created_at: Utc::now(),
        }
    }

    #[test]
    fn saved_checkpoints_do_not_appear_as_persisted_operations()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = test_vault(directory.path())?;
        let checkpoint = sample_checkpoint(Uuid::now_v7().to_string());
        let store = AiCheckpointStore::open(&vault);

        store.save(&checkpoint)?;

        let checkpoint_root = vault.root().join("ai").join("checkpoints");
        assert!(checkpoint_root.is_dir());
        assert!(!vault.root().join("operations").join(&checkpoint.operation_id).exists());
        assert!(AiOperationStore::open(&vault).list()?.is_empty());
        assert_eq!(
            store.load(
                &checkpoint.operation_id,
                &checkpoint.stage,
                &checkpoint.checkpoint_key,
                &checkpoint.input_fingerprint,
                &checkpoint.semantic_version,
                &checkpoint.request_fingerprint,
            )?,
            Some(checkpoint),
        );
        Ok(())
    }

    #[test]
    fn legacy_checkpoint_paths_remain_readable() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = test_vault(directory.path())?;
        let checkpoint = sample_checkpoint(Uuid::now_v7().to_string());
        let store = AiCheckpointStore::open(&vault);
        let legacy_path = store.legacy_checkpoint_path(
            &checkpoint.operation_id,
            &checkpoint.stage,
            &checkpoint.checkpoint_key,
            &checkpoint.input_fingerprint,
            &checkpoint.semantic_version,
            &checkpoint.request_fingerprint,
        );
        if let Some(parent) = legacy_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&legacy_path, serde_json::to_vec_pretty(&checkpoint)?)?;

        assert_eq!(
            store.load(
                &checkpoint.operation_id,
                &checkpoint.stage,
                &checkpoint.checkpoint_key,
                &checkpoint.input_fingerprint,
                &checkpoint.semantic_version,
                &checkpoint.request_fingerprint,
            )?,
            Some(checkpoint),
        );
        assert!(AiOperationStore::open(&vault).list()?.is_empty());
        Ok(())
    }
}
