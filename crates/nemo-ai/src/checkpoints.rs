//! Stockage générique de checkpoints IA, indépendant des fonctionnalités métier.
use std::{fs, path::{Path, PathBuf}};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use nemo_core::CoreError;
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
    ) -> Result<Option<AiCheckpoint>, CoreError> {
        validate_operation_id(operation_id)?;
        validate_component(stage, "étape")?;
        validate_component(checkpoint_key, "clé de checkpoint")?;
        let path = self.checkpoint_path(
            operation_id, stage, checkpoint_key, input_fingerprint, semantic_version, request_fingerprint,
        );
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(persist_error("inspection du checkpoint", error)),
            Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
                return Err(CoreError::Conflict("le checkpoint IA doit être un fichier régulier".to_owned()));
            }
            Ok(meta) if meta.len() > MAX_CHECKPOINT_BYTES => {
                return Err(CoreError::Persistence("checkpoint IA au-delà de la limite de sécurité".to_owned()));
            }
            Ok(_) => {}
        }
        let bytes = fs::read(&path).map_err(|error| persist_error("lecture du checkpoint", error))?;
        let checkpoint: AiCheckpoint = serde_json::from_slice(&bytes)
            .map_err(|error| CoreError::Persistence(format!("checkpoint IA illisible : {error}")))?;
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

    pub fn save(&self, checkpoint: &AiCheckpoint) -> Result<(), CoreError> {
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
        let parent = path.parent().ok_or_else(|| CoreError::Conflict("chemin de checkpoint invalide".to_owned()))?;
        ensure_real_directory(parent)?;
        fs::create_dir_all(parent).map_err(|error| persist_error("création du dossier de checkpoint", error))?;
        ensure_real_directory(parent)?;

        let bytes = serde_json::to_vec_pretty(checkpoint)
            .map_err(|error| CoreError::Persistence(format!("sérialisation du checkpoint : {error}")))?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_CHECKPOINT_BYTES {
            return Err(CoreError::Conflict("checkpoint IA trop volumineux".to_owned()));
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
                    Err(CoreError::Conflict("un checkpoint immuable existe déjà avec un contenu différent".to_owned()))
                }
            }
            Err(error) => Err(persist_error("création du checkpoint", error)),
        }
    }

    fn checkpoint_path(
        &self, operation_id: &str, stage: &str, key: &str, input: &str,
        semantic_version: &str, request_fingerprint: &str,
    ) -> PathBuf {
        let digest = Sha256::digest(
            format!("{stage}\0{key}\0{input}\0{semantic_version}\0{request_fingerprint}").as_bytes(),
        );
        self.vault_root.join("operations").join(operation_id).join("checkpoints")
            .join(stage).join(format!("{}.json", hex::encode(digest)))
    }
}

pub fn fingerprint<T: Serialize>(value: &T) -> Result<String, CoreError> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| CoreError::Persistence(format!("calcul de l'empreinte IA : {error}")))?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

fn validate_operation_id(value: &str) -> Result<(), CoreError> {
    let parsed = Uuid::parse_str(value).map_err(|_| CoreError::Conflict("identifiant d'opération IA invalide".to_owned()))?;
    if parsed.to_string() != value { return Err(CoreError::Conflict("identifiant d'opération IA invalide".to_owned())); }
    Ok(())
}

fn validate_component(value: &str, label: &str) -> Result<(), CoreError> {
    if value.is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
        return Err(CoreError::Conflict(format!("{label} IA invalide")));
    }
    Ok(())
}

fn ensure_real_directory(path: &Path) -> Result<(), CoreError> {
    let mut current = path.to_path_buf();
    let mut missing = Vec::new();
    while !current.exists() {
        missing.push(current.clone());
        if !current.pop() { break; }
    }
    if let Ok(metadata) = fs::symlink_metadata(&current) {
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(CoreError::Conflict("un chemin de checkpoint traverse un élément non sûr".to_owned()));
        }
    }
    for directory in missing.into_iter().rev() {
        if directory.exists() {
            let metadata = fs::symlink_metadata(&directory).map_err(|error| persist_error("inspection du chemin de checkpoint", error))?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(CoreError::Conflict("un chemin de checkpoint traverse un élément non sûr".to_owned()));
            }
        }
    }
    Ok(())
}

fn persist_error(context: &str, error: std::io::Error) -> CoreError {
    CoreError::Persistence(format!("{context} : {error}"))
}
