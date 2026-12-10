use std::{
    fs,
    path::{Path, PathBuf},
};

use chrono::{DateTime, Utc};
use nemo_vault::Vault;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::AiStorageError;

const AI_OPERATION_SCHEMA_VERSION: u32 = 4;
const MAX_RAW_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_OPERATION_ARTIFACT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_INTERMEDIATE_ARTIFACTS_PER_ATTEMPT: usize = 32;
const MAX_INTERMEDIATE_ARTIFACT_BYTES: u64 = 32 * 1024 * 1024;

fn legacy_ai_operation_schema_version() -> u32 {
    1
}

fn is_valid_intermediate_artifact_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiOperationState {
    Created,
    Preparing,
    Generating,
    Generated,
    Parsing,
    Validating,
    Validated,
    Completed,
    ValidationFailed,
    Interrupted,
    RepairPending,
    RetryPending,
    Failed,
}

impl AiOperationState {
    fn can_transition_to(self, next: Self) -> bool {
        use AiOperationState::{
            Completed, Created, Failed, Generated, Generating, Interrupted, Parsing, Preparing,
            RepairPending, RetryPending, Validated, Validating, ValidationFailed,
        };

        matches!(
            (self, next),
            (Created, Preparing | Failed | Interrupted)
                | (Preparing, Generating | Failed | Interrupted)
                | (Generating, Generated | Failed | Interrupted)
                | (Generated, Parsing | RetryPending | Failed | Interrupted)
                | (Parsing, Validating | ValidationFailed | Failed | Interrupted)
                | (Validating, Validated | ValidationFailed | Failed | Interrupted)
                | (Validated, Completed | RepairPending | RetryPending | Failed)
                | (ValidationFailed, RepairPending | RetryPending | Failed | Interrupted)
                | (Interrupted, Preparing | RetryPending | Failed)
                | (RepairPending, RetryPending | Failed)
                | (
                    RetryPending,
                    Preparing | Generating | Parsing | Validating | Failed | Interrupted
                )
                | (Failed, RetryPending)
        )
    }

    fn transition_to(self, next: Self) -> Result<Self, AiStorageError> {
        if self == next || self.can_transition_to(next) {
            Ok(next)
        } else {
            Err(AiStorageError::Conflict(format!(
                "transition d'état d'opération IA interdite : {self:?} -> {next:?}"
            )))
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationAttempt {
    pub number: u32,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub provider: Option<String>,
    /// Profil fournisseur qui a réellement répondu (après un éventuel fallback).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_profile_id: Option<String>,
    pub model: Option<String>,
    pub raw_response_path: Option<String>,
    #[serde(default)]
    pub intermediate_paths: Vec<String>,
    pub error: Option<AiOperationError>,
}

/// Une passe de parsing/validation locale. Elle est distincte d'une tentative
/// fournisseur : plusieurs évaluations locales peuvent réutiliser la même réponse.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationEvaluation {
    pub number: u32,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub source_attempt: Option<u32>,
    pub parsed_result_path: Option<String>,
    pub validated_result_path: Option<String>,
    pub error: Option<AiOperationError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationEvaluationInspection {
    pub evaluation: AiOperationEvaluation,
    pub parsed_result: Option<Value>,
    pub validated_result: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationError {
    pub step: String,
    pub kind: String,
    pub message: String,
    pub fields: Vec<String>,
}

/// Identité immuable d'un appel fournisseur au sein d'une opération logique.
/// Elle permet de retrouver le même appel après redémarrage, sans confondre deux
/// unités, versions sémantiques ou contrats de requête différents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiOperationIdentity {
    pub run_id: String,
    pub operation_type: String,
    pub stage: String,
    pub unit_id: String,
    pub input_fingerprint: String,
    pub semantic_version: String,
    pub request_fingerprint: String,
}

impl AiOperationIdentity {
    fn validate(&self) -> Result<(), AiStorageError> {
        AiOperationStore::validate_operation_id(&self.run_id)?;
        for (label, value) in [
            ("type d'opération", self.operation_type.as_str()),
            ("étape", self.stage.as_str()),
            ("unité", self.unit_id.as_str()),
            ("empreinte d'entrée", self.input_fingerprint.as_str()),
            ("version sémantique", self.semantic_version.as_str()),
            ("empreinte de requête", self.request_fingerprint.as_str()),
        ] {
            if value.is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
                return Err(AiStorageError::Conflict(format!("{label} de l'identité IA invalide")));
            }
        }
        Ok(())
    }

    fn stable_operation_id(&self) -> Result<String, AiStorageError> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|error| {
            AiStorageError::Persistence(format!("sérialisation de l'identité IA : {error}"))
        })?;
        let digest = Sha256::digest(bytes);
        let mut uuid_bytes = [0_u8; 16];
        uuid_bytes.copy_from_slice(&digest[..16]);
        // Identifiant déterministe portant les bits de version/variant UUID v5.
        uuid_bytes[6] = (uuid_bytes[6] & 0x0f) | 0x50;
        uuid_bytes[8] = (uuid_bytes[8] & 0x3f) | 0x80;
        Ok(Uuid::from_bytes(uuid_bytes).to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationRecord {
    #[serde(default = "legacy_ai_operation_schema_version")]
    pub schema_version: u32,
    pub operation_id: String,
    pub run_id: Option<String>,
    /// Absent sur les manifestes historiques ; présent pour les appels du moteur générique.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_identity: Option<AiOperationIdentity>,
    pub operation_type: String,
    pub state: AiOperationState,
    /// Type de fournisseur (`openai`, `gemini`…) de la dernière réponse.
    pub provider: Option<String>,
    /// Profil fournisseur qui a produit la dernière réponse persistée.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_profile_id: Option<String>,
    pub model: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub raw_response_path: Option<String>,
    pub parsed_result_path: Option<String>,
    pub validated_result_path: Option<String>,
    pub correction_path: Option<String>,
    #[serde(default)]
    pub correction_paths: Vec<String>,
    #[serde(default)]
    pub attempts: Vec<AiOperationAttempt>,
    #[serde(default)]
    pub evaluations: Vec<AiOperationEvaluation>,
}

impl AiOperationRecord {
    /// Returns the provider attempt that produced the response currently exposed by the record.
    /// A later failed attempt must not make a previous response appear to belong to its request.
    pub fn response_attempt(&self) -> Option<&AiOperationAttempt> {
        let Some(response_path) = self.raw_response_path.as_deref() else {
            return self.attempts.iter().rev().find(|attempt| attempt.raw_response_path.is_some());
        };
        if let Some(attempt) = self
            .attempts
            .iter()
            .rev()
            .find(|attempt| attempt.raw_response_path.as_deref() == Some(response_path))
        {
            return Some(attempt);
        }

        // Certains manifestes historiques ne renseignaient que le chemin racine.
        // Quand le chemin encode explicitement attempt-N, on peut encore rétablir
        // la provenance sans attribuer arbitrairement la réponse à la dernière tentative.
        let attempt_directory = Path::new(response_path)
            .parent()
            .and_then(|parent| parent.file_name())
            .and_then(|name| name.to_str())?;
        let attempt_number = attempt_directory.strip_prefix("attempt-")?.parse::<u32>().ok()?;
        self.attempts
            .iter()
            .find(|attempt| attempt.number == attempt_number)
            .or_else(|| (self.attempts.len() == 1).then(|| &self.attempts[0]))
    }

    /// Returns the request attempt associated with the current response, or the latest
    /// provider attempt when the operation has not produced any response yet.
    pub fn request_attempt(&self) -> Option<&AiOperationAttempt> {
        self.response_attempt()
            .or_else(|| if self.raw_response_path.is_none() { self.attempts.last() } else { None })
    }
}

/// Point de reprise d'un appel IA interrompu, calculé sans contacter le fournisseur.
#[derive(Debug, Clone, PartialEq)]
pub enum AiResumePoint {
    /// Le résultat validé existe déjà : seul le checkpoint manquait.
    Validated(Value),
    /// Une réponse brute persistée doit être réévaluée localement.
    RawResponse(Value),
    /// Aucune réponse persistée : un nouvel appel fournisseur est nécessaire.
    NoResponse,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationIntermediateArtifact {
    pub attempt: u32,
    pub path: String,
    pub value: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationCorrectionArtifact {
    pub version: u32,
    pub path: String,
    pub value: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationInspection {
    pub record: AiOperationRecord,
    pub raw_response: Option<Value>,
    pub parsed_result: Option<Value>,
    pub validated_result: Option<Value>,
    pub correction: Option<Value>,
    #[serde(default)]
    pub intermediate_results: Vec<AiOperationIntermediateArtifact>,
    #[serde(default)]
    pub evaluation_results: Vec<AiOperationEvaluationInspection>,
    #[serde(default)]
    pub correction_history: Vec<AiOperationCorrectionArtifact>,
}

pub struct AiOperationStore {
    vault: PathBuf,
}

impl AiOperationStore {
    pub fn open(vault: &Vault) -> Self {
        Self { vault: vault.root().to_path_buf() }
    }

    fn operations_root(&self) -> PathBuf {
        self.vault.join("operations")
    }

    fn operation_dir(&self, operation_id: &str) -> PathBuf {
        self.operations_root().join(operation_id)
    }

    fn record_path(&self, operation_id: &str) -> PathBuf {
        self.operation_dir(operation_id).join("operation.json")
    }

    fn validate_operation_id(operation_id: &str) -> Result<(), AiStorageError> {
        let parsed = Uuid::parse_str(operation_id).map_err(|_| {
            AiStorageError::Conflict("identifiant d'opération IA invalide".to_owned())
        })?;
        if parsed.to_string() != operation_id {
            return Err(AiStorageError::Conflict("identifiant d'opération IA invalide".to_owned()));
        }
        Ok(())
    }

    fn ensure_real_directory_if_present(path: &Path, label: &str) -> Result<(), AiStorageError> {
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

    fn ensure_operation_storage_is_safe(&self, operation_id: &str) -> Result<(), AiStorageError> {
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

    fn write_json<T: Serialize>(&self, path: &Path, value: &T) -> Result<(), AiStorageError> {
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

    fn write_bytes_atomic(&self, path: &Path, bytes: &[u8]) -> Result<(), AiStorageError> {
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

    fn write_bytes_immutable(&self, path: &Path, bytes: &[u8]) -> Result<(), AiStorageError> {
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

    fn write_json_immutable<T: Serialize>(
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

    pub fn create(
        &self,
        operation_type: impl Into<String>,
        run_id: Option<&str>,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<AiOperationRecord, AiStorageError> {
        let operation_id = Uuid::now_v7().to_string();
        self.ensure_operation_storage_is_safe(&operation_id)?;
        let now = Utc::now();
        let record = AiOperationRecord {
            schema_version: AI_OPERATION_SCHEMA_VERSION,
            operation_id: operation_id.clone(),
            run_id: run_id.map(str::to_owned),
            execution_identity: None,
            operation_type: operation_type.into(),
            state: AiOperationState::Created,
            provider: provider.map(str::to_owned),
            provider_profile_id: None,
            model: model.map(str::to_owned),
            created_at: now,
            updated_at: now,
            raw_response_path: None,
            parsed_result_path: None,
            validated_result_path: None,
            correction_path: None,
            correction_paths: Vec::new(),
            attempts: Vec::new(),
            evaluations: Vec::new(),
        };
        fs::create_dir_all(self.operation_dir(&operation_id)).map_err(|error| {
            AiStorageError::Persistence(format!("création opération IA {}: {error}", operation_id))
        })?;
        self.write_json(&self.record_path(&operation_id), &record)?;
        tracing::info!(
            operation_id = %operation_id,
            operation_type = %record.operation_type,
            "opération IA créée"
        );
        Ok(record)
    }

    /// Crée ou retrouve le manifeste d'un appel fournisseur identifié de façon stable.
    /// La publication du dossier final est atomique : un autre processus voit soit
    /// le manifeste complet, soit aucun appel, jamais un dossier partiellement publié.
    pub fn create_execution_call(
        &self,
        identity: AiOperationIdentity,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<AiOperationRecord, AiStorageError> {
        let operation_id = identity.stable_operation_id()?;
        self.ensure_operation_storage_is_safe(&operation_id)?;

        match self.load(&operation_id) {
            Ok(existing) => {
                if existing.execution_identity.as_ref() != Some(&identity) {
                    return Err(AiStorageError::Conflict(
                        "collision d'identité pour un appel IA persistant".to_owned(),
                    ));
                }
                return Ok(existing);
            }
            Err(AiStorageError::NotFound { .. }) => {}
            Err(error) => return Err(error),
        }

        let operations_root = self.operations_root();
        fs::create_dir_all(&operations_root).map_err(|error| {
            AiStorageError::Persistence(format!("création du dossier des opérations IA : {error}"))
        })?;
        Self::ensure_real_directory_if_present(&operations_root, "le dossier des opérations IA")?;

        // Le staging est hors du dossier énuméré par list(), dans le même Vault
        // pour garantir un rename atomique sur le même système de fichiers.
        let ai_root = self.vault.join("ai");
        let staging_root = ai_root.join("operation-staging");
        Self::ensure_real_directory_if_present(&ai_root, "le dossier des données IA")?;
        fs::create_dir_all(&staging_root).map_err(|error| {
            AiStorageError::Persistence(format!("création du staging des opérations IA : {error}"))
        })?;
        Self::ensure_real_directory_if_present(&ai_root, "le dossier des données IA")?;
        Self::ensure_real_directory_if_present(&staging_root, "le staging des opérations IA")?;
        let staging_dir = staging_root.join(format!("{}-{}", operation_id, Uuid::now_v7()));
        fs::create_dir(&staging_dir).map_err(|error| {
            AiStorageError::Persistence(format!("création du staging d'un appel IA : {error}"))
        })?;

        let now = Utc::now();
        let record = AiOperationRecord {
            schema_version: AI_OPERATION_SCHEMA_VERSION,
            operation_id: operation_id.clone(),
            run_id: Some(identity.run_id.clone()),
            execution_identity: Some(identity.clone()),
            operation_type: format!("{}:{}", identity.operation_type, identity.stage),
            state: AiOperationState::Created,
            provider: provider.map(str::to_owned),
            provider_profile_id: None,
            model: model.map(str::to_owned),
            created_at: now,
            updated_at: now,
            raw_response_path: None,
            parsed_result_path: None,
            validated_result_path: None,
            correction_path: None,
            correction_paths: Vec::new(),
            attempts: Vec::new(),
            evaluations: Vec::new(),
        };
        if let Err(error) = self.write_json(&staging_dir.join("operation.json"), &record) {
            let _cleanup = fs::remove_dir_all(&staging_dir);
            return Err(error);
        }

        let final_dir = self.operation_dir(&operation_id);
        match fs::rename(&staging_dir, &final_dir) {
            Ok(()) => {
                for directory_path in [&staging_root, &operations_root] {
                    if let Ok(directory) = fs::File::open(directory_path) {
                        let _ = directory.sync_all();
                    }
                }
                Ok(record)
            }
            Err(error) => {
                let _cleanup = fs::remove_dir_all(&staging_dir);
                // Un autre processus peut avoir publié exactement le même appel
                // entre notre lecture initiale et le rename atomique.
                if let Ok(existing) = self.load(&operation_id) {
                    if existing.execution_identity.as_ref() != Some(&identity) {
                        return Err(AiStorageError::Conflict(
                            "collision d'identité pour un appel IA persistant".to_owned(),
                        ));
                    }
                    return Ok(existing);
                }
                Err(AiStorageError::Persistence(format!(
                    "publication atomique d'un appel IA : {error}"
                )))
            }
        }
    }

    pub fn persist_raw_response(
        &mut self,
        operation_id: &str,
        raw_response: &[u8],
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<AiOperationRecord, AiStorageError> {
        self.persist_served_response(operation_id, raw_response, provider, None, model)
    }

    /// Persiste la réponse brute avec la route qui l'a réellement produite
    /// (type de fournisseur, profil et modèle), y compris après un fallback.
    pub fn persist_served_response(
        &mut self,
        operation_id: &str,
        raw_response: &[u8],
        provider: Option<&str>,
        provider_profile_id: Option<&str>,
        model: Option<&str>,
    ) -> Result<AiOperationRecord, AiStorageError> {
        if u64::try_from(raw_response.len()).unwrap_or(u64::MAX) > MAX_RAW_RESPONSE_BYTES {
            return Err(AiStorageError::Conflict(format!(
                "réponse brute IA trop volumineuse (maximum : {} octets)",
                MAX_RAW_RESPONSE_BYTES
            )));
        }
        let _: Value = serde_json::from_slice(raw_response).map_err(|error| {
            AiStorageError::Persistence(format!("réponse brute IA invalide : {error}"))
        })?;
        let mut record = self.load(operation_id)?;
        let attempt = record.attempts.last().ok_or_else(|| {
            AiStorageError::Conflict(
                "aucune tentative IA active pour conserver la réponse brute".to_owned(),
            )
        })?;
        if attempt.completed_at.is_some() {
            return Err(AiStorageError::Conflict("la tentative IA est déjà terminée".to_owned()));
        }
        let next_state = record.state.transition_to(AiOperationState::Generated)?;
        fs::create_dir_all(self.operation_dir(operation_id)).map_err(|error| {
            AiStorageError::Persistence(format!("dossier réponse brute: {error}"))
        })?;
        let attempt_number = attempt.number;
        let attempt_dir =
            self.operation_dir(operation_id).join(format!("attempt-{attempt_number}"));
        Self::ensure_real_directory_if_present(&attempt_dir, "le dossier de tentative IA")?;
        fs::create_dir_all(&attempt_dir).map_err(|error| {
            AiStorageError::Persistence(format!("dossier tentative IA: {error}"))
        })?;
        Self::ensure_real_directory_if_present(&attempt_dir, "le dossier de tentative IA")?;
        let raw_path = attempt_dir.join("raw-response.json");
        if let Ok(metadata) = fs::symlink_metadata(&raw_path)
            && metadata.len() > MAX_RAW_RESPONSE_BYTES
        {
            return Err(AiStorageError::Persistence(
                "la réponse brute IA existante dépasse la taille maximale".to_owned(),
            ));
        }
        self.write_bytes_immutable(&raw_path, raw_response)?;
        let relative = raw_path.strip_prefix(&self.vault).unwrap_or(&raw_path);
        let relative = relative.to_string_lossy().replace('\\', "/");
        record.raw_response_path = Some(relative.clone());
        record.provider = provider.map(str::to_owned).or(record.provider.clone());
        record.provider_profile_id =
            provider_profile_id.map(str::to_owned).or(record.provider_profile_id.clone());
        record.model = model.map(str::to_owned).or(record.model.clone());
        record.state = next_state;
        record.updated_at = Utc::now();
        if let Some(attempt) = record.attempts.last_mut() {
            attempt.completed_at = Some(record.updated_at);
            attempt.provider = record.provider.clone();
            attempt.provider_profile_id = record.provider_profile_id.clone();
            attempt.model = record.model.clone();
            attempt.raw_response_path = Some(relative);
        }
        self.write_json(&self.record_path(operation_id), &record)?;
        tracing::info!(
            operation_id = %operation_id,
            attempt = attempt_number,
            "réponse IA brute conservée"
        );
        Ok(record)
    }

    pub fn start_attempt(
        &mut self,
        operation_id: &str,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<AiOperationRecord, AiStorageError> {
        let mut record = self.load(operation_id)?;
        if record.state != AiOperationState::Generating {
            return Err(AiStorageError::Conflict(format!(
                "impossible de démarrer une tentative IA depuis l'état {:?}",
                record.state
            )));
        }
        let number = u32::try_from(record.attempts.len())
            .ok()
            .and_then(|count| count.checked_add(1))
            .ok_or_else(|| {
                AiStorageError::Conflict("nombre maximal de tentatives IA atteint".to_owned())
            })?;
        let now = Utc::now();
        let attempt = AiOperationAttempt {
            number,
            started_at: now,
            completed_at: None,
            provider: provider.map(str::to_owned),
            provider_profile_id: None,
            model: model.map(str::to_owned),
            raw_response_path: None,
            intermediate_paths: Vec::new(),
            error: None,
        };
        record.provider = provider.map(str::to_owned).or(record.provider);
        record.model = model.map(str::to_owned).or(record.model);
        record.attempts.push(attempt);
        record.updated_at = now;
        self.write_json(&self.record_path(operation_id), &record)?;
        Ok(record)
    }

    /// Persiste un artefact JSON intermédiaire immuable dans la tentative active
    /// et ajoute son chemin au manifeste de l'opération.
    ///
    /// Le nom est volontairement limité à un identifiant de fichier simple :
    /// aucun sous-répertoire ni chemin fourni par l'appelant n'est accepté.
    pub fn persist_intermediate_json<T: Serialize>(
        &mut self,
        operation_id: &str,
        name: &str,
        value: &T,
    ) -> Result<AiOperationRecord, AiStorageError> {
        if !is_valid_intermediate_artifact_name(name) {
            return Err(AiStorageError::Conflict(
                "nom d'artefact intermédiaire IA invalide".to_owned(),
            ));
        }

        let mut record = self.load(operation_id)?;
        if record.state != AiOperationState::Generating {
            return Err(AiStorageError::Conflict(format!(
                "impossible de conserver un artefact intermédiaire IA depuis l'état {:?}",
                record.state
            )));
        }
        let active_attempt =
            record.attempts.last().filter(|attempt| attempt.completed_at.is_none()).ok_or_else(
                || {
                    AiStorageError::Conflict(
                        "aucune tentative IA active pour conserver un artefact intermédiaire"
                            .to_owned(),
                    )
                },
            )?;
        let attempt_number = active_attempt.number;
        let attempt_dir =
            self.operation_dir(operation_id).join(format!("attempt-{attempt_number}"));
        Self::ensure_real_directory_if_present(&attempt_dir, "le dossier de tentative IA")?;
        let path = attempt_dir.join(format!("{name}.json"));
        let relative = path
            .strip_prefix(&self.vault)
            .map_err(|_| {
                AiStorageError::Conflict(
                    "chemin d'artefact intermédiaire IA hors du coffre".to_owned(),
                )
            })?
            .to_string_lossy()
            .replace('\\', "/");
        let active_attempt = record
            .attempts
            .last()
            .ok_or_else(|| AiStorageError::Conflict("tentative IA absente".to_owned()))?;
        if active_attempt.intermediate_paths.len() >= MAX_INTERMEDIATE_ARTIFACTS_PER_ATTEMPT
            && !active_attempt.intermediate_paths.contains(&relative)
        {
            return Err(AiStorageError::Conflict(format!(
                "nombre maximal d'artefacts intermédiaires atteint pour la tentative {attempt_number}"
            )));
        }
        let serialized = serde_json::to_vec_pretty(value).map_err(|error| {
            AiStorageError::Persistence(format!(
                "sérialisation de l'artefact intermédiaire IA : {error}"
            ))
        })?;
        if u64::try_from(serialized.len()).unwrap_or(u64::MAX) > MAX_INTERMEDIATE_ARTIFACT_BYTES {
            return Err(AiStorageError::Conflict(format!(
                "artefact intermédiaire IA trop volumineux (maximum : {} octets)",
                MAX_INTERMEDIATE_ARTIFACT_BYTES
            )));
        }

        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                return Err(AiStorageError::Conflict(
                    "un artefact intermédiaire IA existant doit être un fichier régulier"
                        .to_owned(),
                ));
            }
            Ok(_) => {
                let existing = fs::read(&path).map_err(|error| {
                    AiStorageError::Persistence(format!(
                        "lecture de l'artefact intermédiaire IA {} : {error}",
                        path.display()
                    ))
                })?;
                if existing != serialized {
                    return Err(AiStorageError::Conflict(format!(
                        "l'artefact intermédiaire IA `{name}` de la tentative {attempt_number} existe déjà avec un contenu différent"
                    )));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.write_json(&path, value)?;
            }
            Err(error) => {
                return Err(AiStorageError::Persistence(format!(
                    "inspection de l'artefact intermédiaire IA {} : {error}",
                    path.display()
                )));
            }
        }

        let attempt = record
            .attempts
            .last_mut()
            .ok_or_else(|| AiStorageError::Conflict("tentative IA absente".to_owned()))?;
        if !attempt.intermediate_paths.contains(&relative) {
            if attempt.intermediate_paths.len() >= MAX_INTERMEDIATE_ARTIFACTS_PER_ATTEMPT {
                return Err(AiStorageError::Conflict(format!(
                    "nombre maximal d'artefacts intermédiaires atteint pour la tentative {attempt_number}"
                )));
            }
            attempt.intermediate_paths.push(relative);
        }
        record.updated_at = Utc::now();
        self.write_json(&self.record_path(operation_id), &record)?;
        tracing::debug!(
            operation_id = %operation_id,
            attempt = attempt_number,
            artifact = name,
            "artefact intermédiaire IA conservé"
        );
        Ok(record)
    }

    /// Ouvre une passe locale de parsing/validation si aucune n'est déjà active.
    /// L'évaluation est inscrite au manifeste dès l'entrée en Parsing afin que les
    /// erreurs survenant avant la production d'un JSON parsé restent historisées.
    fn ensure_active_evaluation(
        &self,
        record: &mut AiOperationRecord,
    ) -> Result<(), AiStorageError> {
        if record.evaluations.last().is_some_and(|evaluation| evaluation.completed_at.is_none()) {
            return Ok(());
        }

        let mut number = match record.evaluations.last() {
            Some(evaluation) => evaluation.number.checked_add(1).ok_or_else(|| {
                AiStorageError::Conflict("nombre maximal d'évaluations IA atteint".to_owned())
            })?,
            None => 1,
        };
        let evaluations_root = self.operation_dir(&record.operation_id).join("evaluations");
        Self::ensure_real_directory_if_present(&evaluations_root, "le dossier des évaluations IA")?;
        fs::create_dir_all(&evaluations_root).map_err(|error| {
            AiStorageError::Persistence(format!("création du dossier des évaluations IA: {error}"))
        })?;
        Self::ensure_real_directory_if_present(&evaluations_root, "le dossier des évaluations IA")?;

        loop {
            let candidate = evaluations_root.join(format!("evaluation-{number:06}"));
            match fs::symlink_metadata(&candidate) {
                Ok(metadata) => {
                    if metadata.file_type().is_symlink() || !metadata.is_dir() {
                        return Err(AiStorageError::Conflict(
                            "un dossier d'évaluation IA existant doit être un répertoire réel"
                                .to_owned(),
                        ));
                    }
                    number = number.checked_add(1).ok_or_else(|| {
                        AiStorageError::Conflict(
                            "nombre maximal d'évaluations IA atteint".to_owned(),
                        )
                    })?;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                Err(error) => {
                    return Err(AiStorageError::Persistence(format!(
                        "inspection du dossier d'évaluation IA : {error}"
                    )));
                }
            }
        }

        let evaluation_dir = evaluations_root.join(format!("evaluation-{number:06}"));
        fs::create_dir(&evaluation_dir).map_err(|error| {
            AiStorageError::Persistence(format!("création du dossier d'évaluation IA: {error}"))
        })?;
        Self::ensure_real_directory_if_present(&evaluation_dir, "le dossier d'évaluation IA")?;
        let now = Utc::now();
        record.evaluations.push(AiOperationEvaluation {
            number,
            created_at: now,
            completed_at: None,
            source_attempt: record.response_attempt().map(|attempt| attempt.number),
            parsed_result_path: None,
            validated_result_path: None,
            error: None,
        });
        Ok(())
    }

    fn read_intermediate_artifact(
        &self,
        operation_id: &str,
        attempt_number: u32,
        relative_path: &str,
    ) -> Result<AiOperationIntermediateArtifact, AiStorageError> {
        Self::validate_operation_id(operation_id)?;
        let prefix = format!("operations/{operation_id}/attempt-{attempt_number}/");
        let filename = relative_path.strip_prefix(&prefix).ok_or_else(|| {
            AiStorageError::Conflict(
                "chemin d'artefact intermédiaire IA hors de sa tentative".to_owned(),
            )
        })?;
        let Some(name) = filename.strip_suffix(".json") else {
            return Err(AiStorageError::Conflict(
                "extension d'artefact intermédiaire IA invalide".to_owned(),
            ));
        };
        if !is_valid_intermediate_artifact_name(name) {
            return Err(AiStorageError::Conflict(
                "nom d'artefact intermédiaire IA invalide".to_owned(),
            ));
        }
        let attempt_dir =
            self.operation_dir(operation_id).join(format!("attempt-{attempt_number}"));
        Self::ensure_real_directory_if_present(&attempt_dir, "le dossier de tentative IA")?;
        let path = attempt_dir.join(filename);
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            AiStorageError::Persistence(format!(
                "lecture de l'artefact intermédiaire IA {} : {error}",
                path.display()
            ))
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(AiStorageError::Conflict(
                "un artefact intermédiaire IA doit être un fichier régulier".to_owned(),
            ));
        }
        if metadata.len() > MAX_INTERMEDIATE_ARTIFACT_BYTES {
            return Err(AiStorageError::Persistence(format!(
                "artefact intermédiaire IA trop volumineux : {} octets",
                metadata.len()
            )));
        }
        let bytes = fs::read(&path).map_err(|error| {
            AiStorageError::Persistence(format!(
                "lecture de l'artefact intermédiaire IA {} : {error}",
                path.display()
            ))
        })?;
        let value = serde_json::from_slice(&bytes).map_err(|error| {
            AiStorageError::Persistence(format!(
                "désérialisation de l'artefact intermédiaire IA {} : {error}",
                path.display()
            ))
        })?;
        Ok(AiOperationIntermediateArtifact {
            attempt: attempt_number,
            path: relative_path.to_owned(),
            value,
        })
    }

    fn load(&self, operation_id: &str) -> Result<AiOperationRecord, AiStorageError> {
        self.ensure_operation_storage_is_safe(operation_id)?;
        let path = self.record_path(operation_id);
        let metadata = fs::symlink_metadata(&path).map_err(|error| AiStorageError::NotFound {
            entity: "opération IA",
            reference: format!("{operation_id}: {error}"),
        })?;
        if metadata.len() > MAX_OPERATION_ARTIFACT_BYTES {
            return Err(AiStorageError::Persistence(
                "manifeste d'opération IA trop volumineux".to_owned(),
            ));
        }
        let bytes = fs::read(&path).map_err(|error| AiStorageError::NotFound {
            entity: "opération IA",
            reference: format!("{operation_id}: {error}"),
        })?;
        let mut record: AiOperationRecord = serde_json::from_slice(&bytes).map_err(|error| {
            AiStorageError::Persistence(format!("lecture opération IA {operation_id}: {error}"))
        })?;
        if record.operation_id != operation_id {
            return Err(AiStorageError::Persistence(
                "l'identifiant du manifeste ne correspond pas à son dossier".to_owned(),
            ));
        }
        if record.schema_version > AI_OPERATION_SCHEMA_VERSION {
            return Err(AiStorageError::Persistence(format!(
                "version de schéma {} non prise en charge pour l'opération IA {operation_id}",
                record.schema_version
            )));
        }
        if record.schema_version < AI_OPERATION_SCHEMA_VERSION {
            if let Some(correction_path) = record.correction_path.as_ref()
                && !record.correction_paths.contains(correction_path)
            {
                record.correction_paths.push(correction_path.clone());
            }
            if record.evaluations.is_empty() && record.parsed_result_path.is_some() {
                let evaluation_is_closed = record.validated_result_path.is_some()
                    || matches!(
                        record.state,
                        AiOperationState::Validated
                            | AiOperationState::Completed
                            | AiOperationState::ValidationFailed
                            | AiOperationState::RepairPending
                            | AiOperationState::RetryPending
                            | AiOperationState::Failed
                            | AiOperationState::Interrupted
                    );
                let evaluation_error = if matches!(
                    record.state,
                    AiOperationState::ValidationFailed
                        | AiOperationState::Interrupted
                        | AiOperationState::Failed
                ) {
                    record.attempts.last().and_then(|attempt| attempt.error.clone())
                } else {
                    None
                };
                record.evaluations.push(AiOperationEvaluation {
                    number: 1,
                    created_at: record.created_at,
                    completed_at: evaluation_is_closed.then_some(record.updated_at),
                    source_attempt: record.response_attempt().map(|attempt| attempt.number),
                    parsed_result_path: record.parsed_result_path.clone(),
                    validated_result_path: record.validated_result_path.clone(),
                    error: evaluation_error,
                });
            }
            record.schema_version = AI_OPERATION_SCHEMA_VERSION;
            record.updated_at = Utc::now();
            self.write_json(&path, &record)?;
        }
        Ok(record)
    }

    pub fn inspect(&self, operation_id: &str) -> Result<AiOperationInspection, AiStorageError> {
        let record = self.load(operation_id)?;
        let mut intermediate_results = Vec::new();
        for attempt in &record.attempts {
            for path in &attempt.intermediate_paths {
                intermediate_results.push(self.read_intermediate_artifact(
                    &record.operation_id,
                    attempt.number,
                    path,
                )?);
            }
        }
        let mut correction_history = Vec::with_capacity(record.correction_paths.len());
        for (index, path) in record.correction_paths.iter().enumerate() {
            let value = read_optional_json(Some(path), &self.vault)?.ok_or_else(|| {
                AiStorageError::Persistence(format!("correction IA versionnée absente : {path}"))
            })?;
            correction_history.push(AiOperationCorrectionArtifact {
                version: u32::try_from(index + 1).unwrap_or(u32::MAX),
                path: path.clone(),
                value,
            });
        }
        let mut evaluation_results = Vec::with_capacity(record.evaluations.len());
        for evaluation in &record.evaluations {
            evaluation_results.push(AiOperationEvaluationInspection {
                evaluation: evaluation.clone(),
                parsed_result: read_optional_json(
                    evaluation.parsed_result_path.as_deref(),
                    &self.vault,
                )?,
                validated_result: read_optional_json(
                    evaluation.validated_result_path.as_deref(),
                    &self.vault,
                )?,
            });
        }
        Ok(AiOperationInspection {
            raw_response: read_optional_json(record.raw_response_path.as_deref(), &self.vault)?,
            parsed_result: read_optional_json(record.parsed_result_path.as_deref(), &self.vault)?,
            validated_result: read_optional_json(
                record.validated_result_path.as_deref(),
                &self.vault,
            )?,
            correction: read_optional_json(record.correction_path.as_deref(), &self.vault)?,
            intermediate_results,
            evaluation_results,
            correction_history,
            record,
        })
    }

    /// Reconnaît les anciens dossiers créés uniquement pour héberger des
    /// checkpoints sous `operations/<run-id>/checkpoints`. Ce ne sont pas des
    /// opérations persistées : ils ne possèdent aucun manifeste et ne doivent
    /// donc pas être interprétés comme des opérations corrompues.
    fn is_legacy_checkpoint_container(&self, operation_dir: &Path) -> Result<bool, AiStorageError> {
        let manifest = operation_dir.join("operation.json");
        match fs::symlink_metadata(&manifest) {
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(AiStorageError::Persistence(format!(
                    "inspection du manifeste d'opération IA: {error}"
                )));
            }
        }

        let mut entries = fs::read_dir(operation_dir).map_err(|error| {
            AiStorageError::Persistence(format!(
                "inspection d'un ancien dossier de checkpoints IA: {error}"
            ))
        })?;
        let Some(entry) = entries.next() else {
            return Ok(false);
        };
        let entry = entry.map_err(|error| {
            AiStorageError::Persistence(format!(
                "inspection d'un ancien dossier de checkpoints IA: {error}"
            ))
        })?;
        if entry.file_name() != std::ffi::OsStr::new("checkpoints") {
            return Ok(false);
        }
        if let Some(extra) = entries.next() {
            extra.map_err(|error| {
                AiStorageError::Persistence(format!(
                    "inspection d'un ancien dossier de checkpoints IA: {error}"
                ))
            })?;
            return Ok(false);
        }
        let metadata = entry.file_type().map_err(|error| {
            AiStorageError::Persistence(format!(
                "inspection du dossier historique de checkpoints IA: {error}"
            ))
        })?;
        if metadata.is_symlink() {
            return Err(AiStorageError::Conflict(
                "un lien symbolique est interdit dans les anciens checkpoints IA".to_owned(),
            ));
        }
        Ok(metadata.is_dir())
    }

    pub fn list(&self) -> Result<Vec<AiOperationRecord>, AiStorageError> {
        let root = self.operations_root();
        let root_type = match fs::symlink_metadata(&root) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                return Err(AiStorageError::Persistence(format!(
                    "inspection du dossier opérations IA: {error}"
                )));
            }
        };
        if !root_type.is_dir() || root_type.file_type().is_symlink() {
            return Err(AiStorageError::Conflict(
                "le dossier des opérations IA doit être un répertoire réel".to_owned(),
            ));
        }
        let mut records = Vec::new();
        for entry in fs::read_dir(root)
            .map_err(|error| AiStorageError::Persistence(format!("liste opérations IA: {error}")))?
        {
            let entry = entry.map_err(|error| {
                AiStorageError::Persistence(format!("entrée opération IA: {error}"))
            })?;
            let entry_type = entry.file_type().map_err(|error| {
                AiStorageError::Persistence(format!("inspection d'une opération IA: {error}"))
            })?;
            if entry_type.is_symlink() {
                return Err(AiStorageError::Conflict(
                    "un lien symbolique est interdit dans les opérations IA".to_owned(),
                ));
            }
            if entry_type.is_dir() {
                let name = entry.file_name();
                let name = name.to_str().ok_or_else(|| {
                    AiStorageError::Persistence("identifiant d'opération IA non UTF-8".to_owned())
                })?;
                if self.is_legacy_checkpoint_container(&entry.path())? {
                    continue;
                }
                records.push(self.load(name)?);
            }
        }
        records.sort_by_key(|left| std::cmp::Reverse(left.updated_at));
        Ok(records)
    }

    pub fn mark_state(
        &mut self,
        operation_id: &str,
        state: AiOperationState,
    ) -> Result<AiOperationRecord, AiStorageError> {
        let mut record = self.load(operation_id)?;
        record.state = record.state.transition_to(state)?;
        if state == AiOperationState::Parsing {
            self.ensure_active_evaluation(&mut record)?;
        }
        record.updated_at = Utc::now();
        if state == AiOperationState::Completed
            && let Some(evaluation) = record.evaluations.last_mut()
            && evaluation.completed_at.is_none()
        {
            evaluation.completed_at = Some(record.updated_at);
        }
        self.write_json(&self.record_path(operation_id), &record)?;
        Ok(record)
    }

    fn recover_unindexed_latest_raw_response(
        &self,
        record: &mut AiOperationRecord,
    ) -> Result<(), AiStorageError> {
        let Some(attempt) = record.attempts.last() else {
            return Ok(());
        };
        let attempt_number = attempt.number;
        let attempt_dir =
            self.operation_dir(&record.operation_id).join(format!("attempt-{attempt_number}"));
        Self::ensure_real_directory_if_present(&attempt_dir, "le dossier de tentative IA")?;
        let raw_path = attempt_dir.join("raw-response.json");
        let metadata = match fs::symlink_metadata(&raw_path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(AiStorageError::Persistence(format!(
                    "inspection d'une réponse brute IA orpheline : {error}"
                )));
            }
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(AiStorageError::Conflict(
                "la réponse brute IA de la dernière tentative doit être un fichier régulier"
                    .to_owned(),
            ));
        }
        if metadata.len() > MAX_RAW_RESPONSE_BYTES {
            return Err(AiStorageError::Persistence(
                "la réponse brute IA de la dernière tentative dépasse la taille maximale"
                    .to_owned(),
            ));
        }
        let bytes = fs::read(&raw_path).map_err(|error| {
            AiStorageError::Persistence(format!(
                "lecture de la réponse brute IA de la dernière tentative : {error}"
            ))
        })?;
        let _: Value = serde_json::from_slice(&bytes).map_err(|error| {
            AiStorageError::Persistence(format!(
                "réponse brute IA de la dernière tentative invalide : {error}"
            ))
        })?;
        let relative = raw_path
            .strip_prefix(&self.vault)
            .unwrap_or(&raw_path)
            .to_string_lossy()
            .replace('\\', "/");
        let latest_attempt_already_indexed = record.raw_response_path.as_deref()
            == Some(relative.as_str())
            && record.attempts.last().and_then(|attempt| attempt.raw_response_path.as_deref())
                == Some(relative.as_str());
        if latest_attempt_already_indexed {
            return Ok(());
        }
        record.raw_response_path = Some(relative.clone());
        if let Some(attempt) = record.attempts.last_mut() {
            attempt.raw_response_path = Some(relative);
            attempt.completed_at.get_or_insert_with(Utc::now);
        }
        if record.state == AiOperationState::Generating {
            record.state = record.state.transition_to(AiOperationState::Generated)?;
        }
        record.updated_at = Utc::now();
        self.write_json(&self.record_path(&record.operation_id), record)?;
        Ok(())
    }

    /// Détermine comment reprendre un appel stable trouvé dans un état non terminal
    /// après une interruption (crash, arrêt du processus).
    ///
    /// - un résultat déjà validé est renvoyé tel quel (l'opération passe à `Completed`) ;
    /// - une réponse brute de la dernière tentative, pas encore évaluée avec échec,
    ///   est renvoyée pour une évaluation locale, sans rappeler le fournisseur ;
    /// - sinon la tentative interrompue est close et l'appel passe en `RetryPending`,
    ///   seul cas où un nouvel appel fournisseur est nécessaire.
    pub fn prepare_resume(&mut self, operation_id: &str) -> Result<AiResumePoint, AiStorageError> {
        let mut record = self.load(operation_id)?;
        match record.state {
            AiOperationState::Completed | AiOperationState::Validated => {
                let validated =
                    read_optional_json(record.validated_result_path.as_deref(), &self.vault)?
                        .ok_or_else(|| {
                            AiStorageError::Conflict(
                                "opération IA validée sans résultat validé lisible".to_owned(),
                            )
                        })?;
                if record.state == AiOperationState::Validated {
                    self.mark_state(operation_id, AiOperationState::Completed)?;
                }
                return Ok(AiResumePoint::Validated(validated));
            }
            AiOperationState::RepairPending => {
                return Err(AiStorageError::Conflict(
                    "l'appel IA attend une correction manuelle ; la reprise automatique est refusée"
                        .to_owned(),
                ));
            }
            _ => {}
        }

        self.recover_unindexed_latest_raw_response(&mut record)?;
        let latest_attempt = record.attempts.last();
        let latest_raw = latest_attempt.and_then(|attempt| attempt.raw_response_path.clone());
        let latest_already_rejected = latest_attempt.is_some_and(|attempt| {
            record.evaluations.iter().any(|evaluation| {
                evaluation.source_attempt == Some(attempt.number)
                    && evaluation.error.is_some()
                    && evaluation.completed_at.is_some()
                    && !matches!(
                        evaluation.error.as_ref().map(|error| error.kind.as_str()),
                        Some("interrupted")
                    )
            })
        });

        if let Some(raw_path) = latest_raw.filter(|_| !latest_already_rejected) {
            self.prepare_local_retry(operation_id)?;
            let raw = read_optional_json(Some(&raw_path), &self.vault)?.ok_or_else(|| {
                AiStorageError::Conflict("réponse brute IA indexée mais introuvable".to_owned())
            })?;
            return Ok(AiResumePoint::RawResponse(raw));
        }

        if !matches!(record.state, AiOperationState::Interrupted | AiOperationState::RetryPending) {
            self.record_error(
                operation_id,
                AiOperationState::Interrupted,
                AiOperationError {
                    step: "resume".to_owned(),
                    kind: "interrupted".to_owned(),
                    message: "tentative interrompue avant toute réponse fournisseur persistée"
                        .to_owned(),
                    fields: Vec::new(),
                },
            )?;
        }
        self.mark_state(operation_id, AiOperationState::RetryPending)?;
        Ok(AiResumePoint::NoResponse)
    }

    /// Prépare une reprise purement locale. Cette méthode ne démarre jamais de tentative
    /// fournisseur et refuse les opérations qui n'ont conservé ni réponse ni correction.
    pub fn prepare_local_retry(
        &mut self,
        operation_id: &str,
    ) -> Result<AiOperationRecord, AiStorageError> {
        let mut record = self.load(operation_id)?;
        if record.state == AiOperationState::Completed {
            return Ok(record);
        }
        self.recover_unindexed_latest_raw_response(&mut record)?;
        let has_raw_response =
            read_optional_json(record.raw_response_path.as_deref(), &self.vault)?.is_some();
        let has_parsed_result =
            read_optional_json(record.parsed_result_path.as_deref(), &self.vault)?.is_some();
        let has_correction =
            read_optional_json(record.correction_path.as_deref(), &self.vault)?.is_some();
        if !has_raw_response && !has_parsed_result && !has_correction {
            return Err(AiStorageError::Conflict(
                "aucune réponse brute, aucun résultat parsé et aucune correction disponibles : une reprise locale sans appel IA est impossible".to_owned(),
            )
            );
        }

        if matches!(
            record.state,
            AiOperationState::Generating
                | AiOperationState::Parsing
                | AiOperationState::Validating
                | AiOperationState::Interrupted
        ) {
            record.state = record.state.transition_to(AiOperationState::Interrupted)?;
            record.updated_at = Utc::now();
            let interrupted_error = AiOperationError {
                step: "local_recovery".to_owned(),
                kind: "interrupted".to_owned(),
                message: "traitement interrompu avant sa clôture".to_owned(),
                fields: Vec::new(),
            };
            let mut evaluation_recorded = false;
            if let Some(evaluation) = record.evaluations.last_mut()
                && evaluation.completed_at.is_none()
            {
                evaluation.completed_at = Some(record.updated_at);
                evaluation.error = Some(interrupted_error.clone());
                evaluation_recorded = true;
            }
            if !evaluation_recorded
                && let Some(attempt) = record.attempts.last_mut()
                && attempt.completed_at.is_none()
            {
                attempt.completed_at = Some(record.updated_at);
                attempt.error.get_or_insert(interrupted_error);
            }
            self.write_json(&self.record_path(operation_id), &record)?;
        }

        if record.state != AiOperationState::RetryPending {
            record.state = record.state.transition_to(AiOperationState::RetryPending)?;
            record.updated_at = Utc::now();
            self.write_json(&self.record_path(operation_id), &record)?;
        }
        Ok(record)
    }

    pub fn persist_parsed(
        &mut self,
        operation_id: &str,
        parsed: &Value,
    ) -> Result<AiOperationRecord, AiStorageError> {
        let mut record = self.load(operation_id)?;
        let next_state = record.state.transition_to(AiOperationState::Parsing)?;
        self.ensure_active_evaluation(&mut record)?;
        let evaluation = record.evaluations.last().ok_or_else(|| {
            AiStorageError::Conflict(
                "aucune évaluation locale active pour conserver le résultat parsé".to_owned(),
            )
        })?;
        if evaluation.parsed_result_path.is_some() || evaluation.completed_at.is_some() {
            return Err(AiStorageError::Conflict(
                "la dernière évaluation IA possède déjà un résultat parsé ou est terminée"
                    .to_owned(),
            ));
        }
        let number = evaluation.number;
        let evaluation_dir = self
            .operation_dir(operation_id)
            .join("evaluations")
            .join(format!("evaluation-{number:06}"));
        Self::ensure_real_directory_if_present(&evaluation_dir, "le dossier d'évaluation IA")?;
        let path = evaluation_dir.join("parsed-result.json");
        self.write_json_immutable(&path, parsed)?;
        let relative =
            path.strip_prefix(&self.vault).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        let now = Utc::now();
        if let Some(evaluation) = record.evaluations.last_mut() {
            evaluation.parsed_result_path = Some(relative.clone());
        }
        // Ces pointeurs racine restent disponibles pour les lecteurs historiques.
        record.parsed_result_path = Some(relative);
        record.state = next_state;
        record.updated_at = now;
        self.write_json(&self.record_path(operation_id), &record)?;
        Ok(record)
    }

    pub fn persist_validated(
        &mut self,
        operation_id: &str,
        validated: &Value,
    ) -> Result<AiOperationRecord, AiStorageError> {
        let mut record = self.load(operation_id)?;
        let next_state = record.state.transition_to(AiOperationState::Validated)?;
        let evaluation = record.evaluations.last().ok_or_else(|| {
            AiStorageError::Conflict(
                "aucune évaluation locale active pour conserver le résultat validé".to_owned(),
            )
        })?;
        if evaluation.completed_at.is_some() || evaluation.parsed_result_path.is_none() {
            return Err(AiStorageError::Conflict(
                "la dernière évaluation IA est déjà terminée ou ne possède aucun résultat parsé"
                    .to_owned(),
            ));
        }
        let number = evaluation.number;
        let evaluation_dir = self
            .operation_dir(operation_id)
            .join("evaluations")
            .join(format!("evaluation-{number:06}"));
        Self::ensure_real_directory_if_present(&evaluation_dir, "le dossier d'évaluation IA")?;
        let path = evaluation_dir.join("validated-result.json");
        self.write_json_immutable(&path, validated)?;
        let relative =
            path.strip_prefix(&self.vault).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        let now = Utc::now();
        if let Some(evaluation) = record.evaluations.last_mut() {
            evaluation.validated_result_path = Some(relative.clone());
            evaluation.completed_at = Some(now);
        }
        // Pointeur courant conservé pour compatibilité avec les anciens consommateurs.
        record.validated_result_path = Some(relative);
        record.state = next_state;
        record.updated_at = now;
        self.write_json(&self.record_path(operation_id), &record)?;
        Ok(record)
    }

    pub fn record_error(
        &mut self,
        operation_id: &str,
        state: AiOperationState,
        error: AiOperationError,
    ) -> Result<AiOperationRecord, AiStorageError> {
        let mut record = self.load(operation_id)?;
        if !matches!(
            state,
            AiOperationState::ValidationFailed
                | AiOperationState::Interrupted
                | AiOperationState::Failed
        ) {
            return Err(AiStorageError::Conflict(format!(
                "l'état {state:?} ne représente pas un échec d'opération IA"
            )));
        }
        let previous_state = record.state;
        record.state = record.state.transition_to(state)?;
        record.updated_at = Utc::now();
        let mut error_for_attempt = Some(error.clone());
        if matches!(
            state,
            AiOperationState::ValidationFailed
                | AiOperationState::Interrupted
                | AiOperationState::Failed
        ) && let Some(evaluation) = record.evaluations.last_mut()
            && evaluation.completed_at.is_none()
        {
            evaluation.completed_at = Some(record.updated_at);
            evaluation.error = Some(error.clone());
            error_for_attempt = None;
        } else if state == AiOperationState::Failed
            && previous_state == AiOperationState::Validated
            && let Some(evaluation) = record.evaluations.last_mut()
        {
            // La validation locale est terminée, mais la publication métier a échoué.
            // Conserver cette erreur sur l'évaluation évite de falsifier l'essai fournisseur.
            evaluation.error = Some(error.clone());
            error_for_attempt = None;
        }
        if let Some(error) = error_for_attempt
            && let Some(attempt) = record.attempts.last_mut()
        {
            if attempt.completed_at.is_none() {
                attempt.completed_at = Some(record.updated_at);
            }
            attempt.error = Some(error);
        }
        self.write_json(&self.record_path(operation_id), &record)?;
        Ok(record)
    }

    pub fn correct(
        &mut self,
        operation_id: &str,
        correction: &Value,
    ) -> Result<AiOperationRecord, AiStorageError> {
        let mut record = self.load(operation_id)?;
        let next_state = record.state.transition_to(AiOperationState::RepairPending)?;
        let mut correction_paths = record.correction_paths.clone();
        if let Some(previous_path) = record.correction_path.as_ref()
            && !correction_paths.contains(previous_path)
        {
            correction_paths.push(previous_path.clone());
        }
        let version = correction_paths.len().checked_add(1).ok_or_else(|| {
            AiStorageError::Conflict("nombre maximal de corrections IA atteint".to_owned())
        })?;
        let path = self.operation_dir(operation_id).join(format!("correction-v{version:06}.json"));
        self.write_json_immutable(&path, correction)?;
        let relative =
            path.strip_prefix(&self.vault).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        correction_paths.push(relative.clone());
        record.correction_paths = correction_paths;
        record.correction_path = Some(relative);
        record.state = next_state;
        record.updated_at = Utc::now();
        self.write_json(&self.record_path(operation_id), &record)?;
        Ok(record)
    }
}

fn read_optional_json(path: Option<&str>, vault: &Path) -> Result<Option<Value>, AiStorageError> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use nemo_vault::Vault;
    use serde_json::json;

    fn vault(directory: &std::path::Path) -> Result<Vault, Box<dyn std::error::Error>> {
        Ok(Vault::initialize(directory.join("vault"), "UTC")?)
    }

    #[test]
    fn execution_call_identity_is_stable_across_store_reopen_and_tracks_request_changes()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let identity = AiOperationIdentity {
            run_id: Uuid::now_v7().to_string(),
            operation_type: "planning-test".to_owned(),
            stage: "map".to_owned(),
            unit_id: "map-000001".to_owned(),
            input_fingerprint: "input-sha256-a".to_owned(),
            semantic_version: "v1".to_owned(),
            request_fingerprint: "request-sha256-a".to_owned(),
        };

        let first_store = AiOperationStore::open(&vault);
        let first = first_store.create_execution_call(
            identity.clone(),
            Some("profile-a"),
            Some("model-a"),
        )?;
        assert_eq!(first.execution_identity.as_ref(), Some(&identity));
        assert_eq!(first.run_id.as_deref(), Some(identity.run_id.as_str()));

        let reopened_store = AiOperationStore::open(&vault);
        let reopened = reopened_store.create_execution_call(
            identity.clone(),
            Some("profile-a"),
            Some("model-a"),
        )?;
        assert_eq!(reopened.operation_id, first.operation_id);
        assert_eq!(reopened.created_at, first.created_at);

        let changed_identity =
            AiOperationIdentity { request_fingerprint: "request-sha256-b".to_owned(), ..identity };
        let changed = reopened_store.create_execution_call(
            changed_identity.clone(),
            Some("profile-a"),
            Some("model-a"),
        )?;
        assert_ne!(changed.operation_id, first.operation_id);
        assert_eq!(changed.execution_identity.as_ref(), Some(&changed_identity));
        assert_eq!(reopened_store.list()?.len(), 2);
        Ok(())
    }

    #[test]
    fn schema_v3_operation_manifest_migrates_with_empty_execution_identity()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let store = AiOperationStore::open(&vault);
        let created = store.create("legacy", None, None, None)?;
        let path = store.record_path(&created.operation_id);
        let mut manifest: Value = serde_json::from_slice(&fs::read(&path)?)?;
        manifest["schema_version"] = serde_json::json!(3);
        manifest.as_object_mut().ok_or("manifest object missing")?.remove("execution_identity");
        fs::write(&path, serde_json::to_vec_pretty(&manifest)?)?;

        let migrated = store.inspect(&created.operation_id)?;
        assert_eq!(migrated.record.schema_version, AI_OPERATION_SCHEMA_VERSION);
        assert!(migrated.record.execution_identity.is_none());
        let persisted: Value = serde_json::from_slice(&fs::read(&path)?)?;
        assert_eq!(persisted["schema_version"], AI_OPERATION_SCHEMA_VERSION);
        assert!(persisted.get("execution_identity").is_none());
        Ok(())
    }

    #[test]
    fn raw_response_and_versioned_corrections_are_preserved_after_validation_failure()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let mut store = AiOperationStore::open(&vault);
        let created =
            store.create("digest", Some("run-1"), Some("gemini-main"), Some("gemini-test"))?;

        store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
        store.mark_state(&created.operation_id, AiOperationState::Generating)?;
        store.start_attempt(&created.operation_id, Some("gemini-main"), Some("gemini-test"))?;
        store.persist_raw_response(
            &created.operation_id,
            br#"{"title":"Digest","items":[]}"#,
            Some("gemini-main"),
            Some("gemini-test"),
        )?;
        store.persist_parsed(&created.operation_id, &json!({"title":"Digest","items":[]}))?;
        store.mark_state(&created.operation_id, AiOperationState::Validating)?;
        store.record_error(
            &created.operation_id,
            AiOperationState::ValidationFailed,
            AiOperationError {
                step: "validation".to_owned(),
                kind: "invalid_item".to_owned(),
                message: "champ items invalide".to_owned(),
                fields: vec!["items".to_owned()],
            },
        )?;
        store.correct(
            &created.operation_id,
            &json!({"title":"Digest corrigé","items":[{"title":"Élément"}]}),
        )?;
        store.correct(
            &created.operation_id,
            &json!({"title":"Digest final","items":[{"title":"Élément"}]}),
        )?;

        let inspected = store.inspect(&created.operation_id)?;
        assert_eq!(inspected.record.state, AiOperationState::RepairPending);
        assert_eq!(
            inspected.correction.as_ref().and_then(|value| value["title"].as_str()),
            Some("Digest final")
        );
        assert_eq!(inspected.record.correction_paths.len(), 2);
        assert_eq!(inspected.correction_history.len(), 2);
        assert_eq!(inspected.correction_history[0].version, 1);
        assert_eq!(inspected.correction_history[1].version, 2);
        assert!(
            inspected.record.correction_paths.iter().all(|path| vault.root().join(path).is_file())
        );
        assert!(
            vault
                .root()
                .join("operations")
                .join(&created.operation_id)
                .join("attempt-1")
                .join("raw-response.json")
                .is_file()
        );
        Ok(())
    }

    #[test]
    fn operation_rejects_skipped_states_without_mutating_the_record()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let mut store = AiOperationStore::open(&vault);
        let created = store.create("digest", None, None, None)?;

        assert!(store.mark_state(&created.operation_id, AiOperationState::Completed).is_err());
        assert!(
            store
                .persist_raw_response(&created.operation_id, br#"{"title":"Digest"}"#, None, None,)
                .is_err()
        );
        let inspected = store.inspect(&created.operation_id)?;
        assert_eq!(inspected.record.state, AiOperationState::Created);
        assert!(inspected.record.attempts.is_empty());
        assert!(inspected.raw_response.is_none());

        Ok(())
    }

    #[test]
    fn failed_provider_attempt_is_retained_without_a_raw_response()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let mut store = AiOperationStore::open(&vault);
        let created = store.create("questions", None, Some("ollama"), Some("qwen"))?;
        store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
        store.mark_state(&created.operation_id, AiOperationState::Generating)?;
        store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
        store.record_error(
            &created.operation_id,
            AiOperationState::Failed,
            AiOperationError {
                step: "generation".to_owned(),
                kind: "provider_error".to_owned(),
                message: "provider indisponible".to_owned(),
                fields: Vec::new(),
            },
        )?;

        let inspected = store.inspect(&created.operation_id)?;
        let attempt =
            inspected.record.attempts.first().ok_or("provider attempt was not retained")?;
        assert_eq!(attempt.number, 1);
        assert!(attempt.completed_at.is_some());
        assert_eq!(attempt.error.as_ref().map(|error| error.kind.as_str()), Some("provider_error"));
        assert!(attempt.raw_response_path.is_none());
        assert!(inspected.raw_response.is_none());

        Ok(())
    }

    #[test]
    fn operation_lists_and_inspection_keep_provider_metadata_without_secrets()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = Vault::initialize(temp.path().join("vault"), "UTC")?;
        let store = AiOperationStore::open(&vault);
        let created = store.create("questions", None, Some("ollama"), Some("qwen"))?;
        let listed = store.list()?;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].operation_id, created.operation_id);
        Ok(())
    }

    #[test]
    fn intermediate_artifacts_are_kept_per_attempt_and_returned_by_inspection()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let mut store = AiOperationStore::open(&vault);
        let created =
            store.create("digest_map:map-000001", Some("run-1"), Some("ollama"), Some("qwen"))?;

        store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
        store.mark_state(&created.operation_id, AiOperationState::Generating)?;
        store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
        let first_request =
            json!({"prompt_version": "digest-map-fragment-v2", "max_output_tokens": 2048});
        store.persist_intermediate_json(&created.operation_id, "request", &first_request)?;
        store.persist_raw_response(
            &created.operation_id,
            br#"{"output_text":"{\"items\":[]}"}"#,
            Some("ollama"),
            Some("qwen"),
        )?;
        store.mark_state(&created.operation_id, AiOperationState::Parsing)?;
        store.record_error(
            &created.operation_id,
            AiOperationState::ValidationFailed,
            AiOperationError {
                step: "validation".to_owned(),
                kind: "invalid_response".to_owned(),
                message: "fragment invalide".to_owned(),
                fields: Vec::new(),
            },
        )?;
        store.mark_state(&created.operation_id, AiOperationState::RetryPending)?;
        store.mark_state(&created.operation_id, AiOperationState::Generating)?;
        store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
        let second_request =
            json!({"prompt_version": "digest-map-fragment-v2", "max_output_tokens": 4096});
        store.persist_intermediate_json(&created.operation_id, "request", &second_request)?;

        let inspected = store.inspect(&created.operation_id)?;
        assert_eq!(inspected.intermediate_results.len(), 2);
        assert_eq!(inspected.intermediate_results[0].attempt, 1);
        assert_eq!(inspected.intermediate_results[0].value, first_request);
        assert_eq!(inspected.intermediate_results[1].attempt, 2);
        assert_eq!(inspected.intermediate_results[1].value, second_request);
        assert!(inspected.record.attempts.iter().all(|attempt| {
            attempt.intermediate_paths.len() == 1
                && attempt.intermediate_paths[0].ends_with("/request.json")
        }));
        assert!(
            store
                .persist_intermediate_json(&created.operation_id, "../outside", &json!({}))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn parsed_and_validated_results_are_preserved_for_each_local_evaluation()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let mut store = AiOperationStore::open(&vault);
        let created = store.create("questions", Some("run-1"), Some("ollama"), Some("qwen"))?;
        store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
        store.mark_state(&created.operation_id, AiOperationState::Generating)?;
        store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
        store.persist_raw_response(
            &created.operation_id,
            br#"{"output_text":"{\"questions\":[]}"}"#,
            Some("ollama"),
            Some("qwen"),
        )?;
        store.mark_state(&created.operation_id, AiOperationState::Parsing)?;
        store.persist_parsed(&created.operation_id, &json!({"questions": ["first"]}))?;
        store.mark_state(&created.operation_id, AiOperationState::Validating)?;
        store.record_error(
            &created.operation_id,
            AiOperationState::ValidationFailed,
            AiOperationError {
                step: "first_validation".to_owned(),
                kind: "validation_error".to_owned(),
                message: "échec simulé".to_owned(),
                fields: vec!["questions".to_owned()],
            },
        )?;
        store.correct(&created.operation_id, &json!({"questions": ["second"]}))?;
        store.prepare_local_retry(&created.operation_id)?;
        store.mark_state(&created.operation_id, AiOperationState::Parsing)?;
        store.persist_parsed(&created.operation_id, &json!({"questions": ["second"]}))?;
        store.mark_state(&created.operation_id, AiOperationState::Validating)?;
        store.persist_validated(&created.operation_id, &json!({"questions": ["second-valid"]}))?;
        store.mark_state(&created.operation_id, AiOperationState::Completed)?;

        let inspected = store.inspect(&created.operation_id)?;
        assert_eq!(inspected.record.evaluations.len(), 2);
        assert_eq!(inspected.evaluation_results.len(), 2);
        let first_evaluation =
            inspected.evaluation_results.first().ok_or("première évaluation locale absente")?;
        let first_parsed = first_evaluation
            .parsed_result
            .as_ref()
            .ok_or("résultat parsé de la première évaluation absent")?;
        assert_eq!(first_parsed["questions"][0], "first");
        assert!(first_evaluation.validated_result.is_none());
        let first_error = first_evaluation
            .evaluation
            .error
            .as_ref()
            .ok_or("erreur de validation de la première évaluation absente")?;
        assert_eq!(first_error.kind, "validation_error");
        let second_evaluation =
            inspected.evaluation_results.get(1).ok_or("seconde évaluation locale absente")?;
        let second_parsed = second_evaluation
            .parsed_result
            .as_ref()
            .ok_or("résultat parsé de la seconde évaluation absent")?;
        assert_eq!(second_parsed["questions"][0], "second");
        let second_validated = second_evaluation
            .validated_result
            .as_ref()
            .ok_or("résultat validé de la seconde évaluation absent")?;
        assert_eq!(second_validated["questions"][0], "second-valid");
        assert_eq!(inspected.record.attempts.len(), 1);
        Ok(())
    }

    #[test]
    fn validation_failure_before_parsing_is_kept_in_a_local_evaluation()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let mut store = AiOperationStore::open(&vault);
        let created = store.create("questions", None, Some("ollama"), Some("qwen"))?;
        store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
        store.mark_state(&created.operation_id, AiOperationState::Generating)?;
        store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
        store.persist_raw_response(
            &created.operation_id,
            br#"{"output_text":"not-json"}"#,
            Some("ollama"),
            Some("qwen"),
        )?;
        store.mark_state(&created.operation_id, AiOperationState::Parsing)?;
        store.record_error(
            &created.operation_id,
            AiOperationState::ValidationFailed,
            AiOperationError {
                step: "provider_response_validation".to_owned(),
                kind: "invalid_response".to_owned(),
                message: "réponse fournisseur rejetée avant parsing".to_owned(),
                fields: Vec::new(),
            },
        )?;

        let inspected = store.inspect(&created.operation_id)?;
        assert_eq!(inspected.record.attempts.len(), 1);
        assert!(inspected.record.attempts[0].error.is_none());
        assert_eq!(inspected.record.evaluations.len(), 1);
        assert!(inspected.record.evaluations[0].parsed_result_path.is_none());
        assert_eq!(
            inspected.record.evaluations[0].error.as_ref().map(|error| error.kind.as_str()),
            Some("invalid_response")
        );
        assert!(inspected.record.evaluations[0].completed_at.is_some());
        Ok(())
    }

    #[test]
    fn local_retry_normalizes_interrupted_states_without_starting_provider_attempts()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let mut store = AiOperationStore::open(&vault);
        let created = store.create("topics", None, Some("ollama"), Some("qwen"))?;
        store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
        store.mark_state(&created.operation_id, AiOperationState::Generating)?;
        store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
        store.persist_raw_response(
            &created.operation_id,
            br#"{"output_text":"{}"}"#,
            Some("ollama"),
            Some("qwen"),
        )?;
        store.mark_state(&created.operation_id, AiOperationState::Parsing)?;

        let retried = store.prepare_local_retry(&created.operation_id)?;
        assert_eq!(retried.state, AiOperationState::RetryPending);
        assert_eq!(retried.attempts.len(), 1);
        assert!(retried.attempts[0].completed_at.is_some());
        assert!(retried.attempts[0].error.is_none());
        Ok(())
    }

    #[test]
    fn local_retry_normalizes_parsing_and_validating_states()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let mut store = AiOperationStore::open(&vault);

        for target_state in [AiOperationState::Parsing, AiOperationState::Validating] {
            let created = store.create("questions", None, Some("ollama"), Some("qwen"))?;
            store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
            store.mark_state(&created.operation_id, AiOperationState::Generating)?;
            store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
            store.persist_raw_response(
                &created.operation_id,
                br#"{"output_text":"{}"}"#,
                Some("ollama"),
                Some("qwen"),
            )?;
            store.mark_state(&created.operation_id, AiOperationState::Parsing)?;
            if target_state == AiOperationState::Validating {
                store.persist_parsed(&created.operation_id, &json!({"questions": []}))?;
                store.mark_state(&created.operation_id, AiOperationState::Validating)?;
            }

            let recovered = store.prepare_local_retry(&created.operation_id)?;
            assert_eq!(recovered.state, AiOperationState::RetryPending);
            assert_eq!(recovered.attempts.len(), 1);
            assert!(recovered.attempts[0].error.is_none());
            let evaluation =
                recovered.evaluations.first().ok_or("évaluation locale interrompue absente")?;
            assert!(evaluation.completed_at.is_some());
            assert_eq!(
                evaluation.error.as_ref().map(|error| error.kind.as_str()),
                Some("interrupted")
            );
        }

        Ok(())
    }

    #[test]
    fn local_evaluation_keeps_the_attempt_that_produced_the_response()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let mut store = AiOperationStore::open(&vault);
        let created = store.create("questions", Some("run-1"), Some("ollama"), Some("qwen"))?;
        store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
        store.mark_state(&created.operation_id, AiOperationState::Generating)?;
        store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
        store.persist_raw_response(
            &created.operation_id,
            br#"{"output_text":"{\"questions\":[]}"}"#,
            Some("ollama"),
            Some("qwen"),
        )?;

        store.mark_state(&created.operation_id, AiOperationState::RetryPending)?;
        store.mark_state(&created.operation_id, AiOperationState::Generating)?;
        store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
        store.record_error(
            &created.operation_id,
            AiOperationState::Failed,
            AiOperationError {
                step: "provider_call".to_owned(),
                kind: "provider_error".to_owned(),
                message: "échec simulé de la seconde tentative".to_owned(),
                fields: Vec::new(),
            },
        )?;

        let inspected = store.inspect(&created.operation_id)?;
        assert_eq!(inspected.record.response_attempt().map(|attempt| attempt.number), Some(1));
        assert_eq!(inspected.record.request_attempt().map(|attempt| attempt.number), Some(1));
        store.prepare_local_retry(&created.operation_id)?;
        store.mark_state(&created.operation_id, AiOperationState::Parsing)?;
        store.persist_parsed(&created.operation_id, &json!({"questions": []}))?;
        let inspected = store.inspect(&created.operation_id)?;
        assert_eq!(
            inspected.record.evaluations.last().and_then(|evaluation| evaluation.source_attempt),
            Some(1)
        );
        assert_eq!(inspected.record.attempts.len(), 2);
        assert!(inspected.record.attempts[1].error.is_some());
        Ok(())
    }

    #[test]
    fn local_retry_recovers_latest_attempt_not_the_previous_raw_response()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let mut store = AiOperationStore::open(&vault);
        let created =
            store.create("digest_single_shot", Some("run-1"), Some("ollama"), Some("qwen"))?;
        store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
        store.mark_state(&created.operation_id, AiOperationState::Generating)?;
        store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
        store.persist_raw_response(
            &created.operation_id,
            br#"{"output_text":"old"}"#,
            Some("ollama"),
            Some("qwen"),
        )?;
        store.mark_state(&created.operation_id, AiOperationState::RetryPending)?;
        store.mark_state(&created.operation_id, AiOperationState::Generating)?;
        store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;

        let latest_dir = store.operation_dir(&created.operation_id).join("attempt-2");
        fs::create_dir_all(&latest_dir)?;
        let latest_path = latest_dir.join("raw-response.json");
        fs::write(&latest_path, br#"{"output_text":"new"}"#)?;

        let recovered = store.prepare_local_retry(&created.operation_id)?;
        assert_eq!(recovered.state, AiOperationState::RetryPending);
        assert_eq!(recovered.attempts.len(), 2);
        assert!(recovered.attempts[1].completed_at.is_some());
        assert_eq!(
            recovered.raw_response_path.as_deref(),
            Some(
                latest_path
                    .strip_prefix(vault.root())?
                    .to_string_lossy()
                    .replace('\\', "/")
                    .as_str()
            )
        );
        let inspected = store.inspect(&created.operation_id)?;
        let raw_response =
            inspected.raw_response.as_ref().ok_or("réponse brute récupérée absente")?;
        assert_eq!(raw_response["output_text"], "new");
        Ok(())
    }

    #[test]
    fn local_retry_closes_interrupted_evaluation_without_corrupting_provider_attempt()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let mut store = AiOperationStore::open(&vault);
        let created = store.create("questions", None, Some("ollama"), Some("qwen"))?;
        store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
        store.mark_state(&created.operation_id, AiOperationState::Generating)?;
        store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
        store.persist_raw_response(
            &created.operation_id,
            br#"{"output_text":"{}"}"#,
            Some("ollama"),
            Some("qwen"),
        )?;
        store.mark_state(&created.operation_id, AiOperationState::Parsing)?;
        store.persist_parsed(&created.operation_id, &json!({"questions": []}))?;
        store.mark_state(&created.operation_id, AiOperationState::Validating)?;

        // Simule une fermeture brutale après la dernière transition durable.
        let mut interrupted = store.load(&created.operation_id)?;
        interrupted.state = AiOperationState::Interrupted;
        store.write_json(&store.record_path(&created.operation_id), &interrupted)?;

        let retried = store.prepare_local_retry(&created.operation_id)?;
        assert_eq!(retried.state, AiOperationState::RetryPending);
        assert!(retried.attempts[0].error.is_none());
        assert_eq!(retried.evaluations.len(), 1);
        let interruption = retried
            .evaluations
            .first()
            .and_then(|evaluation| evaluation.error.as_ref())
            .ok_or("erreur d'interruption de l'évaluation absente")?;
        assert_eq!(interruption.kind, "interrupted");
        assert!(retried.evaluations[0].completed_at.is_some());
        Ok(())
    }

    #[test]
    fn local_retry_recovers_a_raw_response_written_before_manifest_update()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let mut store = AiOperationStore::open(&vault);
        let created = store.create("topics", None, Some("ollama"), Some("qwen"))?;
        store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
        store.mark_state(&created.operation_id, AiOperationState::Generating)?;
        store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;

        let attempt_dir = store.operation_dir(&created.operation_id).join("attempt-1");
        fs::create_dir_all(&attempt_dir)?;
        let raw_path = attempt_dir.join("raw-response.json");
        fs::write(&raw_path, br#"{"output_text":"{\"topics\":[]}"}"#)?;

        let recovered = store.prepare_local_retry(&created.operation_id)?;
        assert_eq!(recovered.state, AiOperationState::RetryPending);
        assert_eq!(recovered.attempts.len(), 1);
        assert!(recovered.attempts[0].completed_at.is_some());
        assert_eq!(
            recovered.raw_response_path.as_deref(),
            Some(
                raw_path.strip_prefix(vault.root())?.to_string_lossy().replace('\\', "/").as_str()
            )
        );
        let inspected = store.inspect(&created.operation_id)?;
        let raw_response =
            inspected.raw_response.as_ref().ok_or("réponse brute récupérée absente")?;
        assert_eq!(raw_response["output_text"], "{\"topics\":[]}");
        Ok(())
    }

    #[test]
    fn raw_response_is_bounded_and_persisted_atomically() -> Result<(), Box<dyn std::error::Error>>
    {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let mut store = AiOperationStore::open(&vault);
        let created = store.create("questions", None, None, None)?;
        store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
        store.mark_state(&created.operation_id, AiOperationState::Generating)?;
        store.start_attempt(&created.operation_id, None, None)?;
        let raw_path =
            store.operation_dir(&created.operation_id).join("attempt-1").join("raw-response.json");
        let oversized = vec![b'x'; usize::try_from(MAX_RAW_RESPONSE_BYTES).unwrap_or(0) + 1];
        assert!(store.persist_raw_response(&created.operation_id, &oversized, None, None).is_err());
        assert!(
            store.persist_raw_response(&created.operation_id, b"not-json", None, None).is_err()
        );
        assert!(!raw_path.exists());
        store.persist_raw_response(&created.operation_id, br#"{"a":1}"#, None, None)?;
        assert!(raw_path.is_file());
        assert_eq!(fs::read(&raw_path)?, br#"{"a":1}"#);
        Ok(())
    }

    #[test]
    fn post_validation_failure_is_not_attached_to_a_provider_attempt()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let mut store = AiOperationStore::open(&vault);
        let created = store.create("questions", None, Some("ollama"), Some("qwen"))?;
        store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
        store.mark_state(&created.operation_id, AiOperationState::Generating)?;
        store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
        store.persist_raw_response(
            &created.operation_id,
            br#"{"output_text":"{\"questions\":[]}"}"#,
            Some("ollama"),
            Some("qwen"),
        )?;
        store.mark_state(&created.operation_id, AiOperationState::Parsing)?;
        store.persist_parsed(&created.operation_id, &json!({"questions": []}))?;
        store.mark_state(&created.operation_id, AiOperationState::Validating)?;
        store.persist_validated(&created.operation_id, &json!({"questions": []}))?;
        store.record_error(
            &created.operation_id,
            AiOperationState::Failed,
            AiOperationError {
                step: "publish_questions".to_owned(),
                kind: "persistence_error".to_owned(),
                message: "échec simulé de publication".to_owned(),
                fields: Vec::new(),
            },
        )?;

        let inspected = store.inspect(&created.operation_id)?;
        assert!(inspected.record.attempts[0].error.is_none());
        assert_eq!(
            inspected.record.evaluations[0].error.as_ref().map(|error| error.step.as_str()),
            Some("publish_questions")
        );
        assert!(inspected.record.evaluations[0].completed_at.is_some());
        assert!(inspected.record.evaluations[0].validated_result_path.is_some());
        Ok(())
    }

    #[test]
    fn legacy_operation_records_are_migrated_when_loaded() -> Result<(), Box<dyn std::error::Error>>
    {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let store = AiOperationStore::open(&vault);
        let created = store.create("questions", None, None, None)?;
        let record_path = store.record_path(&created.operation_id);
        let mut legacy: Value = serde_json::from_slice(&fs::read(&record_path)?)?;
        let object = legacy.as_object_mut().ok_or("operation record was not an object")?;
        object.remove("schema_version");
        object.remove("correction_paths");

        // Un ancien manifeste ne contenait qu'un pointeur vers sa correction.
        // Reconstituer aussi l'artefact historique : inspect() doit continuer à
        // refuser les références pendantes au lieu de les masquer pendant la migration.
        let legacy_correction_path =
            store.operation_dir(&created.operation_id).join("correction-v000001.json");
        let legacy_correction_relative =
            legacy_correction_path.strip_prefix(vault.root())?.to_string_lossy().replace('\\', "/");
        store.write_json_immutable(
            &legacy_correction_path,
            &serde_json::json!({"questions": [{"prompt": "Correction historique"}]}),
        )?;
        object.insert(
            "correction_path".to_owned(),
            Value::String(legacy_correction_relative.clone()),
        );
        fs::write(&record_path, serde_json::to_vec_pretty(&legacy)?)?;

        let inspected = store.inspect(&created.operation_id)?;
        let migrated = inspected.record;
        assert_eq!(migrated.schema_version, AI_OPERATION_SCHEMA_VERSION);
        assert_eq!(
            migrated.correction_paths.as_slice(),
            std::slice::from_ref(&legacy_correction_relative)
        );
        assert_eq!(
            inspected.correction.as_ref(),
            Some(&serde_json::json!({"questions": [{"prompt": "Correction historique"}]})),
        );
        assert_eq!(inspected.correction_history.len(), 1);
        assert_eq!(inspected.correction_history[0].path, legacy_correction_relative);
        let persisted: Value = serde_json::from_slice(&fs::read(record_path)?)?;
        assert_eq!(persisted["schema_version"], AI_OPERATION_SCHEMA_VERSION);

        Ok(())
    }

    #[test]
    fn schema_v2_current_results_are_migrated_into_evaluation_history()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let mut store = AiOperationStore::open(&vault);
        let created = store.create("questions", None, None, None)?;
        store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
        store.mark_state(&created.operation_id, AiOperationState::Generating)?;
        store.start_attempt(&created.operation_id, None, None)?;
        store.persist_raw_response(&created.operation_id, br#"{}"#, None, None)?;
        store.mark_state(&created.operation_id, AiOperationState::Parsing)?;
        store.persist_parsed(&created.operation_id, &json!({"parsed": true}))?;
        store.mark_state(&created.operation_id, AiOperationState::Validating)?;
        store.persist_validated(&created.operation_id, &json!({"valid": true}))?;
        store.mark_state(&created.operation_id, AiOperationState::Completed)?;

        let record_path = store.record_path(&created.operation_id);
        let mut manifest: Value = serde_json::from_slice(&fs::read(&record_path)?)?;
        manifest["schema_version"] = json!(2);
        manifest.as_object_mut().ok_or("manifest is not an object")?.remove("evaluations");
        fs::write(&record_path, serde_json::to_vec_pretty(&manifest)?)?;

        let inspected = store.inspect(&created.operation_id)?;
        assert_eq!(inspected.record.schema_version, AI_OPERATION_SCHEMA_VERSION);
        assert_eq!(inspected.record.evaluations.len(), 1);
        assert_eq!(inspected.evaluation_results.len(), 1);
        let evaluation_result =
            inspected.evaluation_results.first().ok_or("résultats d'évaluation migrés absents")?;
        let parsed_result =
            evaluation_result.parsed_result.as_ref().ok_or("résultat parsé migré absent")?;
        let validated_result =
            evaluation_result.validated_result.as_ref().ok_or("résultat validé migré absent")?;
        assert_eq!(parsed_result["parsed"], true);
        assert_eq!(validated_result["valid"], true);
        Ok(())
    }

    #[test]
    fn list_reports_corrupt_operation_records_instead_of_skipping_them()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let store = AiOperationStore::open(&vault);
        let created = store.create("questions", None, None, None)?;
        fs::write(store.record_path(&created.operation_id), b"{")?;

        assert!(store.list().is_err());
        Ok(())
    }

    #[test]
    fn operation_ids_cannot_escape_the_operations_directory()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let store = AiOperationStore::open(&vault);

        assert!(store.inspect("../outside").is_err());
        assert!(store.inspect("/tmp/outside").is_err());
        assert!(store.inspect("not-an-operation-id").is_err());
        Ok(())
    }

    #[test]
    fn inspection_rejects_artifact_paths_outside_the_vault()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let store = AiOperationStore::open(&vault);
        let created = store.create("questions", None, None, None)?;
        let record_path = store.record_path(&created.operation_id);
        let mut record: Value = serde_json::from_slice(&fs::read(&record_path)?)?;
        record["raw_response_path"] = Value::String("../../outside.json".to_owned());
        fs::write(&record_path, serde_json::to_vec_pretty(&record)?)?;

        assert!(store.inspect(&created.operation_id).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn inspection_rejects_symlinked_artifact_files() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let store = AiOperationStore::open(&vault);
        let created = store.create("questions", None, None, None)?;
        let operation_dir = store.operation_dir(&created.operation_id);
        let target = temp.path().join("outside.json");
        fs::write(&target, br#"{"secret":"outside"}"#)?;
        let link = operation_dir.join("outside-link.json");
        symlink(&target, &link)?;

        let record_path = store.record_path(&created.operation_id);
        let mut record: Value = serde_json::from_slice(&fs::read(&record_path)?)?;
        record["raw_response_path"] =
            Value::String(format!("operations/{}/outside-link.json", created.operation_id));
        fs::write(&record_path, serde_json::to_vec_pretty(&record)?)?;

        assert!(store.inspect(&created.operation_id).is_err());
        Ok(())
    }

    #[test]
    fn list_ignores_legacy_checkpoint_only_directories_but_not_corrupt_operations()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let legacy_id = Uuid::now_v7().to_string();
        let legacy_checkpoint_dir =
            vault.root().join("operations").join(&legacy_id).join("checkpoints").join("one_shot");
        fs::create_dir_all(&legacy_checkpoint_dir)?;
        fs::write(legacy_checkpoint_dir.join("legacy.json"), b"{}")?;

        let store = AiOperationStore::open(&vault);
        assert!(store.list()?.is_empty());

        let corrupt_id = Uuid::now_v7().to_string();
        fs::create_dir_all(vault.root().join("operations").join(corrupt_id))?;
        assert!(store.list().is_err());
        Ok(())
    }
}
