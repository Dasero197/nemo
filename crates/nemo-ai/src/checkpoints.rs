//! Stockage générique de checkpoints IA, indépendant des fonctionnalités métier.
use std::{
    fs,
    path::{Path, PathBuf},
};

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
    /// Appel fournisseur persisté qui a produit ce résultat (`vault/operations/<call_id>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    /// Version du prompt utilisée pour cette unité.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_version: Option<String>,
    /// Empreinte du schéma de réponse demandé.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_schema_fingerprint: Option<String>,
    /// Usage rapporté par le fournisseur pour la réponse retenue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<crate::TokenUsage>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReduceFanIn {
    semantic_version: String,
    max_children: u64,
}

/// Checkpoints immuables : un changement d'entrée produit une autre adresse,
/// il n'écrase jamais silencieusement un résultat déjà validé.
pub struct AiCheckpointStore {
    vault_root: PathBuf,
}

impl AiCheckpointStore {
    pub fn open(vault: &Vault) -> Self {
        Self { vault_root: vault.root().to_path_buf() }
    }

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
        validate_stage(stage)?;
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

    /// Tous les checkpoints d'une opération, triés par étape puis par unité.
    pub fn list(&self, operation_id: &str) -> Result<Vec<AiCheckpoint>, AiStorageError> {
        validate_operation_id(operation_id)?;
        let root = self.vault_root.join("ai").join("checkpoints").join(operation_id);
        let stages = match fs::read_dir(&root) {
            Ok(stages) => stages,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(persist_error("lecture des checkpoints", error)),
        };
        let mut checkpoints = Vec::new();
        for stage in stages {
            let stage = stage.map_err(|error| persist_error("lecture des checkpoints", error))?;
            if !stage
                .file_type()
                .map_err(|error| persist_error("lecture des checkpoints", error))?
                .is_dir()
            {
                continue;
            }
            for entry in fs::read_dir(stage.path())
                .map_err(|error| persist_error("lecture des checkpoints", error))?
            {
                let path =
                    entry.map_err(|error| persist_error("lecture des checkpoints", error))?.path();
                if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
                    continue;
                }
                let metadata = fs::symlink_metadata(&path)
                    .map_err(|error| persist_error("inspection du checkpoint", error))?;
                if !metadata.is_file() || metadata.len() > MAX_CHECKPOINT_BYTES {
                    return Err(AiStorageError::Conflict(
                        "un checkpoint IA n'est pas un fichier régulier de taille admise"
                            .to_owned(),
                    ));
                }
                let bytes = nemo_fs::read_bounded_required(&path, MAX_CHECKPOINT_BYTES)
                    .map_err(|error| persist_error("lecture du checkpoint", error))?;
                let checkpoint: AiCheckpoint = serde_json::from_slice(&bytes).map_err(|error| {
                    AiStorageError::Persistence(format!("checkpoint IA illisible : {error}"))
                })?;
                if checkpoint.operation_id == operation_id {
                    checkpoints.push(checkpoint);
                }
            }
        }
        checkpoints.sort_by(|left, right| {
            (left.stage.as_str(), left.checkpoint_key.as_str())
                .cmp(&(right.stage.as_str(), right.checkpoint_key.as_str()))
        });
        Ok(checkpoints)
    }

    /// Fan-in Reduce retenu pour un niveau après une troncature persistante.
    ///
    /// Le fichier vit à la racine du dossier de l'opération : `list` ne lit que
    /// les sous-dossiers d'étape, il n'est donc compté ni comme étape validée
    /// ni comme usage, et `purge` l'emporte avec les checkpoints.
    pub fn load_reduce_fan_in(
        &self,
        operation_id: &str,
        stage: &str,
        semantic_version: &str,
    ) -> Result<Option<usize>, AiStorageError> {
        let path = self.reduce_fan_in_path(operation_id, stage)?;
        let bytes = match nemo_fs::read_bounded_required(&path, MAX_CHECKPOINT_BYTES) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(persist_error("lecture du fan-in Reduce", error)),
        };
        // Un fichier illisible ou d'une autre version sémantique est ignoré : le
        // moteur retrouve le fan-in en rejouant la troncature.
        let Ok(record) = serde_json::from_slice::<ReduceFanIn>(&bytes) else {
            return Ok(None);
        };
        Ok((record.semantic_version == semantic_version)
            .then(|| usize::try_from(record.max_children).ok())
            .flatten())
    }

    /// Retient le fan-in d'un niveau Reduce pour que la reprise ne rejoue pas
    /// l'échelle de troncatures qui l'a fait baisser.
    pub fn save_reduce_fan_in(
        &self,
        operation_id: &str,
        stage: &str,
        semantic_version: &str,
        max_children: usize,
    ) -> Result<(), AiStorageError> {
        let path = self.reduce_fan_in_path(operation_id, stage)?;
        let parent = path.parent().ok_or_else(|| {
            AiStorageError::Conflict(
                "le chemin du point de reprise de la réduction est invalide".to_owned(),
            )
        })?;
        ensure_real_directory(parent)?;
        nemo_fs::create_dir_all_private(parent)
            .map_err(|error| persist_error("création du dossier de checkpoint", error))?;
        let record = ReduceFanIn {
            semantic_version: semantic_version.to_owned(),
            max_children: u64::try_from(max_children).unwrap_or(u64::MAX),
        };
        let bytes = serde_json::to_vec_pretty(&record).map_err(|error| {
            AiStorageError::Persistence(format!("sérialisation du fan-in Reduce : {error}"))
        })?;
        nemo_fs::write_atomic(&path, &bytes, nemo_fs::Mode::Private)
            .map_err(|error| persist_error("publication du fan-in Reduce", error))
    }

    fn reduce_fan_in_path(
        &self,
        operation_id: &str,
        stage: &str,
    ) -> Result<PathBuf, AiStorageError> {
        validate_operation_id(operation_id)?;
        validate_stage(stage)?;
        Ok(self
            .vault_root
            .join("ai")
            .join("checkpoints")
            .join(operation_id)
            .join(format!("{stage}.fan-in.json")))
    }

    /// Supprime tous les checkpoints d'une opération (recalcul ou nettoyage
    /// explicites). Retourne le nombre de checkpoints supprimés.
    pub fn purge(&self, operation_id: &str) -> Result<usize, AiStorageError> {
        let count = self.list(operation_id)?.len();
        let root = self.vault_root.join("ai").join("checkpoints").join(operation_id);
        match fs::remove_dir_all(&root) {
            Ok(()) => Ok(count),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
            Err(error) => Err(persist_error("suppression des checkpoints", error)),
        }
    }

    pub fn save(&self, checkpoint: &AiCheckpoint) -> Result<(), AiStorageError> {
        validate_operation_id(&checkpoint.operation_id)?;
        validate_stage(&checkpoint.stage)?;
        validate_component(&checkpoint.checkpoint_key, "clé de checkpoint")?;
        for (label, value) in [
            ("empreinte d'entrée", checkpoint.input_fingerprint.as_str()),
            ("version sémantique", checkpoint.semantic_version.as_str()),
            ("empreinte de requête", checkpoint.request_fingerprint.as_str()),
            ("profil fournisseur", checkpoint.provider_profile_id.as_str()),
            ("modèle", checkpoint.model.as_str()),
        ] {
            validate_component(value, label)?;
        }

        let path = self.checkpoint_path(
            &checkpoint.operation_id,
            &checkpoint.stage,
            &checkpoint.checkpoint_key,
            &checkpoint.input_fingerprint,
            &checkpoint.semantic_version,
            &checkpoint.request_fingerprint,
        );
        let parent = path
            .parent()
            .ok_or_else(|| AiStorageError::Conflict("chemin de checkpoint invalide".to_owned()))?;
        ensure_real_directory(parent)?;
        nemo_fs::create_dir_all_private(parent)
            .map_err(|error| persist_error("création du dossier de checkpoint", error))?;
        ensure_real_directory(parent)?;

        let bytes = serde_json::to_vec_pretty(checkpoint).map_err(|error| {
            AiStorageError::Persistence(format!("sérialisation du checkpoint : {error}"))
        })?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_CHECKPOINT_BYTES {
            return Err(AiStorageError::Conflict("checkpoint IA trop volumineux".to_owned()));
        }
        let existing = match nemo_fs::read_bounded_required(&path, MAX_CHECKPOINT_BYTES) {
            Ok(existing) => Some(existing),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(persist_error("lecture du checkpoint existant", error)),
        };
        match existing {
            Some(existing) if existing == bytes => return Ok(()),
            // Un checkpoint valide et différent reste immuable ; un fichier
            // illisible (écriture interrompue d'une ancienne version) est remplacé.
            Some(existing) if serde_json::from_slice::<AiCheckpoint>(&existing).is_ok() => {
                return Err(AiStorageError::Conflict(
                    "un checkpoint immuable existe déjà avec un contenu différent".to_owned(),
                ));
            }
            _ => {}
        }
        // Un arrêt en cours d'écriture ne laisse jamais un checkpoint partiel au
        // nom final.
        nemo_fs::write_atomic(&path, &bytes, nemo_fs::Mode::Private)
            .map_err(|error| persist_error("publication du checkpoint", error))?;
        Ok(())
    }

    fn checkpoint_path(
        &self,
        operation_id: &str,
        stage: &str,
        key: &str,
        input: &str,
        semantic_version: &str,
        request_fingerprint: &str,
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
        &self,
        operation_id: &str,
        stage: &str,
        key: &str,
        input: &str,
        semantic_version: &str,
        request_fingerprint: &str,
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
            return Err(AiStorageError::Conflict(
                "le checkpoint IA doit être un fichier régulier".to_owned(),
            ));
        }
        Ok(meta) if meta.len() > MAX_CHECKPOINT_BYTES => {
            return Err(AiStorageError::Persistence(
                "checkpoint IA au-delà de la limite de sécurité".to_owned(),
            ));
        }
        Ok(_) => {}
    }
    let bytes = nemo_fs::read_bounded_required(path, MAX_CHECKPOINT_BYTES)
        .map_err(|error| persist_error("lecture du checkpoint", error))?;
    // Un checkpoint illisible est traité comme absent : l'unité est recalculée
    // et le fichier remplacé, au lieu de bloquer toute reprise.
    let checkpoint: AiCheckpoint = match serde_json::from_slice(&bytes) {
        Ok(checkpoint) => checkpoint,
        Err(error) => {
            tracing::warn!(%error, "checkpoint IA illisible ignoré");
            return Ok(None);
        }
    };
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
    let bytes = serde_json::to_vec(value).map_err(|error| {
        AiStorageError::Persistence(format!("calcul de l'empreinte IA : {error}"))
    })?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

fn validate_operation_id(value: &str) -> Result<(), AiStorageError> {
    let parsed = Uuid::parse_str(value)
        .map_err(|_| AiStorageError::Conflict("identifiant d'opération IA invalide".to_owned()))?;
    if parsed.to_string() != value {
        return Err(AiStorageError::Conflict("identifiant d'opération IA invalide".to_owned()));
    }
    Ok(())
}

/// L'étape sert de nom de dossier : aucun séparateur ni remontée de chemin.
fn validate_stage(value: &str) -> Result<(), AiStorageError> {
    validate_component(value, "étape")?;
    if value == "." || value == ".." || value.contains(['/', '\\']) {
        return Err(AiStorageError::Conflict(
            "le nom de l'étape IA est invalide (ni séparateur ni point seul)".to_owned(),
        ));
    }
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
        if !current.pop() {
            break;
        }
    }
    if let Ok(metadata) = fs::symlink_metadata(&current)
        && (metadata.file_type().is_symlink() || !metadata.is_dir())
    {
        return Err(AiStorageError::Conflict(
            "un chemin de checkpoint traverse un élément non sûr".to_owned(),
        ));
    }
    for directory in missing.into_iter().rev() {
        if directory.exists() {
            let metadata = fs::symlink_metadata(&directory)
                .map_err(|error| persist_error("inspection du chemin de checkpoint", error))?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(AiStorageError::Conflict(
                    "un chemin de checkpoint traverse un élément non sûr".to_owned(),
                ));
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
            call_id: None,
            prompt_version: None,
            response_schema_fingerprint: None,
            usage: None,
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

#[cfg(test)]
mod listing_tests {
    use chrono::Utc;
    use uuid::Uuid;

    use super::{AiCheckpoint, AiCheckpointStore};

    #[test]
    fn checkpoints_can_be_listed_and_purged_per_operation() -> Result<(), Box<dyn std::error::Error>>
    {
        let directory = tempfile::tempdir()?;
        let vault = nemo_vault::Vault::initialize(directory.path().join("vault"), "UTC")?;
        let store = AiCheckpointStore::open(&vault);
        let operation_id = Uuid::now_v7().to_string();
        let other_id = Uuid::now_v7().to_string();
        let checkpoint = |operation_id: &str, stage: &str, key: &str| AiCheckpoint {
            schema_version: 1,
            operation_id: operation_id.to_owned(),
            stage: stage.to_owned(),
            checkpoint_key: key.to_owned(),
            input_fingerprint: format!("input-{key}"),
            semantic_version: "v1".to_owned(),
            request_fingerprint: "request".to_owned(),
            provider_profile_id: "profile".to_owned(),
            model: "model".to_owned(),
            result: serde_json::json!({"key": key}),
            created_at: Utc::now(),
            call_id: Some("call".to_owned()),
            prompt_version: Some("prompt-v1".to_owned()),
            response_schema_fingerprint: None,
            usage: None,
        };
        store.save(&checkpoint(&operation_id, "reduce-0001", "b"))?;
        store.save(&checkpoint(&operation_id, "map", "a"))?;
        store.save(&checkpoint(&other_id, "map", "z"))?;

        let listed = store.list(&operation_id)?;
        let keys: Vec<_> =
            listed.iter().map(|item| (item.stage.as_str(), item.checkpoint_key.as_str())).collect();
        assert_eq!(keys, [("map", "a"), ("reduce-0001", "b")]);
        assert_eq!(listed[0].call_id.as_deref(), Some("call"));

        assert_eq!(store.purge(&operation_id)?, 2);
        assert!(store.list(&operation_id)?.is_empty());
        assert_eq!(store.list(&other_id)?.len(), 1, "les autres opérations sont intactes");
        assert_eq!(store.purge(&operation_id)?, 0);
        assert!(store.list("../escape").is_err());
        Ok(())
    }
}
