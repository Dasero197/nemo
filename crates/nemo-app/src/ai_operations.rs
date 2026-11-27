use std::{fs, path::{Path, PathBuf}};

use chrono::{DateTime, Utc};
use nemo_vault::Vault;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::AppError;

const AI_OPERATION_SCHEMA_VERSION: u32 = 2;
const MAX_INTERMEDIATE_ARTIFACTS_PER_ATTEMPT: usize = 32;
const MAX_INTERMEDIATE_ARTIFACT_BYTES: u64 = 32 * 1024 * 1024;

fn legacy_ai_operation_schema_version() -> u32 {
    1
}

fn is_valid_intermediate_artifact_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || byte == b'-'
                || byte == b'_'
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
            RepairPending, RetryPending, Validated, ValidationFailed, Validating,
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
                | (RetryPending, Preparing | Generating | Parsing | Validating | Failed | Interrupted)
                | (Failed, RetryPending)
        )
    }

    fn transition_to(self, next: Self) -> Result<Self, AppError> {
        if self == next || self.can_transition_to(next) {
            Ok(next)
        } else {
            Err(nemo_core::CoreError::Conflict(format!(
                "transition d'état d'opération IA interdite : {self:?} -> {next:?}"
            ))
            .into())
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationAttempt {
    pub number: u32,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub raw_response_path: Option<String>,
    #[serde(default)]
    pub intermediate_paths: Vec<String>,
    pub error: Option<AiOperationError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationError {
    pub step: String,
    pub kind: String,
    pub message: String,
    pub fields: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationRecord {
    #[serde(default = "legacy_ai_operation_schema_version")]
    pub schema_version: u32,
    pub operation_id: String,
    pub run_id: Option<String>,
    pub operation_type: String,
    pub state: AiOperationState,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub raw_response_path: Option<String>,
    pub parsed_result_path: Option<String>,
    pub validated_result_path: Option<String>,
    pub correction_path: Option<String>,
    #[serde(default)]
    pub correction_paths: Vec<String>,
    pub attempts: Vec<AiOperationAttempt>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationIntermediateArtifact {
    pub attempt: u32,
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

    fn validate_operation_id(operation_id: &str) -> Result<(), AppError> {
        let parsed = Uuid::parse_str(operation_id).map_err(|_| {
            nemo_core::CoreError::Conflict(
                "identifiant d'opération IA invalide".to_owned(),
            )
        })?;
        if parsed.to_string() != operation_id {
            return Err(nemo_core::CoreError::Conflict(
                "identifiant d'opération IA invalide".to_owned(),
            )
            .into());
        }
        Ok(())
    }

    fn ensure_real_directory_if_present(
        path: &Path,
        label: &str,
    ) -> Result<(), AppError> {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                Err(nemo_core::CoreError::Conflict(format!(
                    "{label} doit être un répertoire réel"
                ))
                .into())
            }
            Ok(_) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(nemo_core::CoreError::Persistence(format!(
                "inspection de {label}: {error}"
            ))
            .into()),
        }
    }

    fn ensure_operation_storage_is_safe(&self, operation_id: &str) -> Result<(), AppError> {
        Self::validate_operation_id(operation_id)?;
        let root = self.operations_root();
        let operation_dir = self.operation_dir(operation_id);
        Self::ensure_real_directory_if_present(&root, "le dossier des opérations IA")?;
        Self::ensure_real_directory_if_present(&operation_dir, "le dossier de l'opération IA")?;
        let record_path = self.record_path(operation_id);
        match fs::symlink_metadata(&record_path) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                Err(nemo_core::CoreError::Conflict(
                    "le manifeste de l'opération IA doit être un fichier régulier".to_owned(),
                )
                .into())
            }
            Ok(_) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(nemo_core::CoreError::Persistence(format!(
                "inspection du manifeste d'opération IA: {error}"
            ))
            .into()),
        }
    }

    fn write_json<T: Serialize>(&self, path: &Path, value: &T) -> Result<(), AppError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                nemo_core::CoreError::Persistence(format!(
                    "création du dossier opération IA {}: {error}",
                    parent.display()
                ))
            })?;
        }
        let bytes = serde_json::to_vec_pretty(value).map_err(|error| {
            nemo_core::CoreError::Persistence(format!(
                "sérialisation opération IA: {error}"
            ))
        })?;
        let file_name = path.file_name().and_then(|name| name.to_str()).unwrap_or("artifact.json");
        let temporary_path = path.with_file_name(format!(
            ".{file_name}.{}.tmp",
            Uuid::now_v7()
        ));
        let write_result = (|| -> std::io::Result<()> {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary_path)?;
            std::io::Write::write_all(&mut file, &bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temporary_path, path)?;
            Ok(())
        })();
        if let Err(error) = write_result {
            let _remove_temporary = fs::remove_file(&temporary_path);
            return Err(nemo_core::CoreError::Persistence(format!(
                "écriture atomique opération IA {}: {error}",
                path.display()
            ))
            .into());
        }
        Ok(())
    }

    pub fn create(
        &self,
        operation_type: impl Into<String>,
        run_id: Option<&str>,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<AiOperationRecord, AppError> {
        let operation_id = Uuid::now_v7().to_string();
        self.ensure_operation_storage_is_safe(&operation_id)?;
        let now = Utc::now();
        let record = AiOperationRecord {
            schema_version: AI_OPERATION_SCHEMA_VERSION,
            operation_id: operation_id.clone(),
            run_id: run_id.map(str::to_owned),
            operation_type: operation_type.into(),
            state: AiOperationState::Created,
            provider: provider.map(str::to_owned),
            model: model.map(str::to_owned),
            created_at: now,
            updated_at: now,
            raw_response_path: None,
            parsed_result_path: None,
            validated_result_path: None,
            correction_path: None,
            correction_paths: Vec::new(),
            attempts: Vec::new(),
        };
        fs::create_dir_all(self.operation_dir(&operation_id)).map_err(|error| {
            nemo_core::CoreError::Persistence(format!(
                "création opération IA {}: {error}",
                operation_id
            ))
        })?;
        self.write_json(&self.record_path(&operation_id), &record)?;
        tracing::info!(
            operation_id = %operation_id,
            operation_type = %record.operation_type,
            "opération IA créée"
        );
        Ok(record)
    }

    pub fn persist_raw_response(
        &mut self,
        operation_id: &str,
        raw_response: &[u8],
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<AiOperationRecord, AppError> {
        let mut record = self.load(operation_id)?;
        let attempt = record.attempts.last().ok_or_else(|| {
            nemo_core::CoreError::Conflict(
                "aucune tentative IA active pour conserver la réponse brute".to_owned(),
            )
        })?;
        if attempt.completed_at.is_some() {
            return Err(nemo_core::CoreError::Conflict(
                "la tentative IA est déjà terminée".to_owned(),
            )
            .into());
        }
        let next_state = record.state.transition_to(AiOperationState::Generated)?;
        fs::create_dir_all(self.operation_dir(operation_id)).map_err(|error| {
            nemo_core::CoreError::Persistence(format!("dossier réponse brute: {error}"))
        })?;
        let attempt_number = attempt.number;
        let attempt_dir = self.operation_dir(operation_id).join(format!("attempt-{attempt_number}"));
        fs::create_dir_all(&attempt_dir).map_err(|error| {
            nemo_core::CoreError::Persistence(format!("dossier tentative IA: {error}"))
        })?;
        let raw_path = attempt_dir.join("raw-response.json");
        fs::write(&raw_path, raw_response).map_err(|error| {
            nemo_core::CoreError::Persistence(format!("réponse brute IA: {error}"))
        })?;
        let relative = raw_path.strip_prefix(&self.vault).unwrap_or(&raw_path);
        let relative = relative.to_string_lossy().replace('\\', "/");
        record.raw_response_path = Some(relative.clone());
        record.provider = provider.map(str::to_owned).or(record.provider.clone());
        record.model = model.map(str::to_owned).or(record.model.clone());
        record.state = next_state;
        record.updated_at = Utc::now();
        if let Some(attempt) = record.attempts.last_mut() {
            attempt.completed_at = Some(record.updated_at);
            attempt.provider = record.provider.clone();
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
    ) -> Result<AiOperationRecord, AppError> {
        let mut record = self.load(operation_id)?;
        if record.state != AiOperationState::Generating {
            return Err(nemo_core::CoreError::Conflict(format!(
                "impossible de démarrer une tentative IA depuis l'état {:?}",
                record.state
            ))
            .into());
        }
        let number = u32::try_from(record.attempts.len())
            .ok()
            .and_then(|count| count.checked_add(1))
            .ok_or_else(|| {
                nemo_core::CoreError::Conflict(
                    "nombre maximal de tentatives IA atteint".to_owned(),
                )
            })?;
        let now = Utc::now();
        let attempt = AiOperationAttempt {
            number,
            started_at: now,
            completed_at: None,
            provider: provider.map(str::to_owned),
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
    ) -> Result<AiOperationRecord, AppError> {
        if !is_valid_intermediate_artifact_name(name) {
            return Err(nemo_core::CoreError::Conflict(
                "nom d'artefact intermédiaire IA invalide".to_owned(),
            )
            .into());
        }

        let mut record = self.load(operation_id)?;
        if record.state != AiOperationState::Generating {
            return Err(nemo_core::CoreError::Conflict(format!(
                "impossible de conserver un artefact intermédiaire IA depuis l'état {:?}",
                record.state
            ))
            .into());
        }
        let active_attempt = record
            .attempts
            .last()
            .filter(|attempt| attempt.completed_at.is_none())
            .ok_or_else(|| {
                nemo_core::CoreError::Conflict(
                    "aucune tentative IA active pour conserver un artefact intermédiaire".to_owned(),
                )
            })?;
        let attempt_number = active_attempt.number;
        let attempt_dir = self
            .operation_dir(operation_id)
            .join(format!("attempt-{attempt_number}"));
        Self::ensure_real_directory_if_present(
            &attempt_dir,
            "le dossier de tentative IA",
        )?;
        let path = attempt_dir.join(format!("{name}.json"));
        let relative = path
            .strip_prefix(&self.vault)
            .map_err(|_| {
                nemo_core::CoreError::Conflict(
                    "chemin d'artefact intermédiaire IA hors du coffre".to_owned(),
                )
            })?
            .to_string_lossy()
            .replace('\\', "/");
        let active_attempt = record
            .attempts
            .last()
            .ok_or_else(|| nemo_core::CoreError::Conflict("tentative IA absente".to_owned()))?;
        if active_attempt.intermediate_paths.len() >= MAX_INTERMEDIATE_ARTIFACTS_PER_ATTEMPT
            && !active_attempt.intermediate_paths.contains(&relative)
        {
            return Err(nemo_core::CoreError::Conflict(format!(
                "nombre maximal d'artefacts intermédiaires atteint pour la tentative {attempt_number}"
            ))
            .into());
        }
        let serialized = serde_json::to_vec_pretty(value).map_err(|error| {
            nemo_core::CoreError::Persistence(format!(
                "sérialisation de l'artefact intermédiaire IA : {error}"
            ))
        })?;
        if u64::try_from(serialized.len()).unwrap_or(u64::MAX)
            > MAX_INTERMEDIATE_ARTIFACT_BYTES
        {
            return Err(nemo_core::CoreError::Conflict(format!(
                "artefact intermédiaire IA trop volumineux (maximum : {} octets)",
                MAX_INTERMEDIATE_ARTIFACT_BYTES
            ))
            .into());
        }

        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                return Err(nemo_core::CoreError::Conflict(
                    "un artefact intermédiaire IA existant doit être un fichier régulier".to_owned(),
                )
                .into());
            }
            Ok(_) => {
                let existing = fs::read(&path).map_err(|error| {
                    nemo_core::CoreError::Persistence(format!(
                        "lecture de l'artefact intermédiaire IA {} : {error}",
                        path.display()
                    ))
                })?;
                if existing != serialized {
                    return Err(nemo_core::CoreError::Conflict(format!(
                        "l'artefact intermédiaire IA `{name}` de la tentative {attempt_number} existe déjà avec un contenu différent"
                    ))
                    .into());
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.write_json(&path, value)?;
            }
            Err(error) => {
                return Err(nemo_core::CoreError::Persistence(format!(
                    "inspection de l'artefact intermédiaire IA {} : {error}",
                    path.display()
                ))
                .into());
            }
        }

        let attempt = record
            .attempts
            .last_mut()
            .ok_or_else(|| nemo_core::CoreError::Conflict("tentative IA absente".to_owned()))?;
        if !attempt.intermediate_paths.contains(&relative) {
            if attempt.intermediate_paths.len() >= MAX_INTERMEDIATE_ARTIFACTS_PER_ATTEMPT {
                return Err(nemo_core::CoreError::Conflict(format!(
                    "nombre maximal d'artefacts intermédiaires atteint pour la tentative {attempt_number}"
                ))
                .into());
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

    fn read_intermediate_artifact(
        &self,
        operation_id: &str,
        attempt_number: u32,
        relative_path: &str,
    ) -> Result<AiOperationIntermediateArtifact, AppError> {
        Self::validate_operation_id(operation_id)?;
        let prefix = format!("operations/{operation_id}/attempt-{attempt_number}/");
        let filename = relative_path.strip_prefix(&prefix).ok_or_else(|| {
            nemo_core::CoreError::Conflict(
                "chemin d'artefact intermédiaire IA hors de sa tentative".to_owned(),
            )
        })?;
        let Some(name) = filename.strip_suffix(".json") else {
            return Err(nemo_core::CoreError::Conflict(
                "extension d'artefact intermédiaire IA invalide".to_owned(),
            )
            .into());
        };
        if !is_valid_intermediate_artifact_name(name) {
            return Err(nemo_core::CoreError::Conflict(
                "nom d'artefact intermédiaire IA invalide".to_owned(),
            )
            .into());
        }
        let attempt_dir = self
            .operation_dir(operation_id)
            .join(format!("attempt-{attempt_number}"));
        Self::ensure_real_directory_if_present(
            &attempt_dir,
            "le dossier de tentative IA",
        )?;
        let path = attempt_dir.join(filename);
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            nemo_core::CoreError::Persistence(format!(
                "lecture de l'artefact intermédiaire IA {} : {error}",
                path.display()
            ))
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(nemo_core::CoreError::Conflict(
                "un artefact intermédiaire IA doit être un fichier régulier".to_owned(),
            )
            .into());
        }
        if metadata.len() > MAX_INTERMEDIATE_ARTIFACT_BYTES {
            return Err(nemo_core::CoreError::Persistence(format!(
                "artefact intermédiaire IA trop volumineux : {} octets",
                metadata.len()
            ))
            .into());
        }
        let bytes = fs::read(&path).map_err(|error| {
            nemo_core::CoreError::Persistence(format!(
                "lecture de l'artefact intermédiaire IA {} : {error}",
                path.display()
            ))
        })?;
        let value = serde_json::from_slice(&bytes).map_err(|error| {
            nemo_core::CoreError::Persistence(format!(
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

    fn load(&self, operation_id: &str) -> Result<AiOperationRecord, AppError> {
        self.ensure_operation_storage_is_safe(operation_id)?;
        let path = self.record_path(operation_id);
        let bytes = fs::read(&path).map_err(|error| {
            nemo_core::CoreError::NotFound {
                entity: "opération IA",
                reference: format!("{operation_id}: {error}"),
            }
        })?;
        let mut record: AiOperationRecord =
            serde_json::from_slice(&bytes).map_err(|error| {
                nemo_core::CoreError::Persistence(format!(
                    "lecture opération IA {operation_id}: {error}"
                ))
            })?;
        if record.operation_id != operation_id {
            return Err(nemo_core::CoreError::Persistence(
                "l'identifiant du manifeste ne correspond pas à son dossier".to_owned(),
            )
            .into());
        }
        if record.schema_version > AI_OPERATION_SCHEMA_VERSION {
            return Err(nemo_core::CoreError::Persistence(format!(
                "version de schéma {} non prise en charge pour l'opération IA {operation_id}",
                record.schema_version
            ))
            .into());
        }
        if record.schema_version < AI_OPERATION_SCHEMA_VERSION {
            if record.correction_paths.is_empty()
                && let Some(correction_path) = record.correction_path.as_ref()
            {
                record.correction_paths.push(correction_path.clone());
            }
            record.schema_version = AI_OPERATION_SCHEMA_VERSION;
            record.updated_at = Utc::now();
            self.write_json(&path, &record)?;
        }
        Ok(record)
    }

    pub fn inspect(&self, operation_id: &str) -> Result<AiOperationInspection, AppError> {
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
        Ok(AiOperationInspection {
            raw_response: read_optional_json(
                record.raw_response_path.as_deref(),
                &self.vault,
            )?,
            parsed_result: read_optional_json(
                record.parsed_result_path.as_deref(),
                &self.vault,
            )?,
            validated_result: read_optional_json(
                record.validated_result_path.as_deref(),
                &self.vault,
            )?,
            correction: read_optional_json(
                record.correction_path.as_deref(),
                &self.vault,
            )?,
            intermediate_results,
            record,
        })
    }

    pub fn list(&self) -> Result<Vec<AiOperationRecord>, AppError> {
        let root = self.operations_root();
        let root_type = match fs::symlink_metadata(&root) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                return Err(nemo_core::CoreError::Persistence(format!(
                    "inspection du dossier opérations IA: {error}"
                ))
                .into());
            }
        };
        if !root_type.is_dir() || root_type.file_type().is_symlink() {
            return Err(nemo_core::CoreError::Conflict(
                "le dossier des opérations IA doit être un répertoire réel".to_owned(),
            )
            .into());
        }
        let mut records = Vec::new();
        for entry in fs::read_dir(root).map_err(|error| {
            nemo_core::CoreError::Persistence(format!("liste opérations IA: {error}"))
        })? {
            let entry = entry.map_err(|error| {
                nemo_core::CoreError::Persistence(format!("entrée opération IA: {error}"))
            })?;
            let entry_type = entry.file_type().map_err(|error| {
                nemo_core::CoreError::Persistence(format!("inspection d'une opération IA: {error}"))
            })?;
            if entry_type.is_symlink() {
                return Err(nemo_core::CoreError::Conflict(
                    "un lien symbolique est interdit dans les opérations IA".to_owned(),
                )
                .into());
            }
            if entry_type.is_dir() {
                let name = entry.file_name();
                let name = name.to_str().ok_or_else(|| {
                    nemo_core::CoreError::Persistence(
                        "identifiant d'opération IA non UTF-8".to_owned(),
                    )
                })?;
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
    ) -> Result<AiOperationRecord, AppError> {
        let mut record = self.load(operation_id)?;
        record.state = record.state.transition_to(state)?;
        record.updated_at = Utc::now();
        self.write_json(&self.record_path(operation_id), &record)?;
        Ok(record)
    }

    pub fn persist_parsed(
        &mut self,
        operation_id: &str,
        parsed: &Value,
    ) -> Result<AiOperationRecord, AppError> {
        let mut record = self.load(operation_id)?;
        let next_state = record.state.transition_to(AiOperationState::Parsing)?;
        let path = self.operation_dir(operation_id).join("parsed-result.json");
        self.write_json(&path, parsed)?;
        record.parsed_result_path =
            Some(path.strip_prefix(&self.vault).unwrap_or(&path).to_string_lossy().replace('\\', "/"));
        record.state = next_state;
        record.updated_at = Utc::now();
        self.write_json(&self.record_path(operation_id), &record)?;
        Ok(record)
    }

    pub fn persist_validated(
        &mut self,
        operation_id: &str,
        validated: &Value,
    ) -> Result<AiOperationRecord, AppError> {
        let mut record = self.load(operation_id)?;
        let next_state = record.state.transition_to(AiOperationState::Validated)?;
        let path = self.operation_dir(operation_id).join("validated-result.json");
        self.write_json(&path, validated)?;
        record.validated_result_path =
            Some(path.strip_prefix(&self.vault).unwrap_or(&path).to_string_lossy().replace('\\', "/"));
        record.state = next_state;
        record.updated_at = Utc::now();
        self.write_json(&self.record_path(operation_id), &record)?;
        Ok(record)
    }

    pub fn record_error(
        &mut self,
        operation_id: &str,
        state: AiOperationState,
        error: AiOperationError,
    ) -> Result<AiOperationRecord, AppError> {
        let mut record = self.load(operation_id)?;
        if !matches!(
            state,
            AiOperationState::ValidationFailed | AiOperationState::Interrupted | AiOperationState::Failed
        ) {
            return Err(nemo_core::CoreError::Conflict(format!(
                "l'état {state:?} ne représente pas un échec d'opération IA"
            ))
            .into());
        }
        record.state = record.state.transition_to(state)?;
        record.updated_at = Utc::now();
        if let Some(attempt) = record.attempts.last_mut() {
            attempt.completed_at = Some(record.updated_at);
            attempt.error = Some(error);
        }
        self.write_json(&self.record_path(operation_id), &record)?;
        Ok(record)
    }

    pub fn correct(
        &mut self,
        operation_id: &str,
        correction: &Value,
    ) -> Result<AiOperationRecord, AppError> {
        let mut record = self.load(operation_id)?;
        let next_state = record.state.transition_to(AiOperationState::RepairPending)?;
        let mut correction_paths = record.correction_paths.clone();
        if let Some(previous_path) = record.correction_path.as_ref()
            && !correction_paths.contains(previous_path)
        {
            correction_paths.push(previous_path.clone());
        }
        let version = correction_paths.len().checked_add(1).ok_or_else(|| {
            nemo_core::CoreError::Conflict("nombre maximal de corrections IA atteint".to_owned())
        })?;
        let path = self
            .operation_dir(operation_id)
            .join(format!("correction-v{version:06}.json"));
        self.write_json(&path, correction)?;
        let relative = path.strip_prefix(&self.vault).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        correction_paths.push(relative.clone());
        record.correction_paths = correction_paths;
        record.correction_path = Some(relative);
        record.state = next_state;
        record.updated_at = Utc::now();
        self.write_json(&self.record_path(operation_id), &record)?;
        Ok(record)
    }

}

fn read_optional_json(path: Option<&str>, vault: &Path) -> Result<Option<Value>, AppError> {
    let Some(path) = path else {
        return Ok(None);
    };

    let relative = Path::new(path);
    if relative.is_absolute() || path.contains('\\') {
        return Err(nemo_core::CoreError::Conflict(
            "chemin d'artefact d'opération IA invalide".to_owned(),
        )
        .into());
    }
    let components = relative.components().collect::<Vec<_>>();
    if components.len() < 2
        || !matches!(components.first(), Some(std::path::Component::Normal(root)) if root.to_str() == Some("operations"))
        || components.iter().any(|component| {
            !matches!(component, std::path::Component::Normal(_))
        })
    {
        return Err(nemo_core::CoreError::Conflict(
            "chemin d'artefact d'opération IA hors du répertoire autorisé".to_owned(),
        )
        .into());
    }

    let mut absolute = vault.to_path_buf();
    for (index, component) in components.iter().enumerate() {
        let part = match component {
            std::path::Component::Normal(part) => part,
            _ => {
                return Err(nemo_core::CoreError::Conflict(
                    "chemin d'artefact d'opération IA invalide".to_owned(),
                )
                .into());
            }
        };
        absolute.push(part);
        let metadata = match fs::symlink_metadata(&absolute) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(nemo_core::CoreError::Persistence(format!(
                    "inspection d'un artefact d'opération IA: {error}"
                ))
                .into());
            }
        };
        let is_last = index + 1 == components.len();
        if metadata.file_type().is_symlink() {
            return Err(nemo_core::CoreError::Conflict(
                "les liens symboliques sont interdits dans les artefacts d'opération IA".to_owned(),
            )
            .into());
        }
        if is_last {
            if !metadata.is_file() {
                return Ok(None);
            }
        } else if !metadata.is_dir() {
            return Err(nemo_core::CoreError::Conflict(
                "un composant du chemin d'artefact n'est pas un répertoire".to_owned(),
            )
            .into());
        }
    }

    let canonical_vault = fs::canonicalize(vault).map_err(|error| {
        nemo_core::CoreError::Persistence(format!("résolution du vault: {error}"))
    })?;
    let canonical_artifact = fs::canonicalize(&absolute).map_err(|error| {
        nemo_core::CoreError::Persistence(format!("résolution de l'artefact IA: {error}"))
    })?;
    if !canonical_artifact.starts_with(&canonical_vault) {
        return Err(nemo_core::CoreError::Conflict(
            "l'artefact d'opération IA sort du vault".to_owned(),
        )
        .into());
    }

    let bytes = fs::read(&canonical_artifact).map_err(|error| {
        nemo_core::CoreError::Persistence(format!(
            "lecture JSON d'un artefact d'opération IA: {error}"
        ))
    })?;
    let value = serde_json::from_slice(&bytes).map_err(|error| {
        nemo_core::CoreError::Persistence(format!(
            "désérialisation JSON d'un artefact d'opération IA: {error}"
        ))
    })?;
    Ok(Some(value))
}

pub(crate) fn merge_json(base: &Value, correction: &Value) -> Value {
    match (base, correction) {
        (Value::Object(base), Value::Object(correction)) => {
            let mut merged = base.clone();
            for (key, value) in correction {
                merged.insert(key.clone(), value.clone());
            }
            Value::Object(merged)
        }
        (_, correction) => correction.clone(),
    }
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
    fn raw_response_and_versioned_corrections_are_preserved_after_validation_failure()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let mut store = AiOperationStore::open(&vault);
        let created =
            store.create("digest", Some("run-1"), Some("gemini-main"), Some("gemini-test"))?;

        store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
        store.mark_state(&created.operation_id, AiOperationState::Generating)?;
        store.start_attempt(
            &created.operation_id,
            Some("gemini-main"),
            Some("gemini-test"),
        )?;
        store.persist_raw_response(
            &created.operation_id,
            br#"{"title":"Digest","items":[]}"#,
            Some("gemini-main"),
            Some("gemini-test"),
        )?;
        store.persist_parsed(
            &created.operation_id,
            &json!({"title":"Digest","items":[]}),
        )?;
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
        assert!(inspected.record.correction_paths.iter().all(|path| vault.root().join(path).is_file()));
        assert!(vault.root().join("operations")
            .join(&created.operation_id)
            .join("attempt-1")
            .join("raw-response.json")
            .is_file());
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
        assert!(store
            .persist_raw_response(
                &created.operation_id,
                br#"{"title":"Digest"}"#,
                None,
                None,
            )
            .is_err());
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
        let attempt = inspected
            .record
            .attempts
            .first()
            .ok_or("provider attempt was not retained")?;
        assert_eq!(attempt.number, 1);
        assert!(attempt.completed_at.is_some());
        assert_eq!(attempt.error.as_ref().map(|error| error.kind.as_str()), Some("provider_error"));
        assert!(attempt.raw_response_path.is_none());
        assert!(inspected.raw_response.is_none());

        Ok(())
    }

    #[test]
    fn operation_lists_and_inspection_keep_provider_metadata_without_secrets() {
        let temp = match tempfile::tempdir() {
            Ok(value) => value,
            Err(error) => panic!("tempdir: {error}"),
        };
        let vault = match Vault::initialize(temp.path().join("vault"), "UTC") {
            Ok(value) => value,
            Err(error) => panic!("vault: {error}"),
        };
        let store = AiOperationStore::open(&vault);
        let created = match store.create("questions", None, Some("ollama"), Some("qwen")) {
            Ok(value) => value,
            Err(error) => panic!("create: {error}"),
        };
        let listed = store.list().unwrap_or_else(|error| panic!("list: {error}"));
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].operation_id, created.operation_id);
    }

    #[test]
    fn intermediate_artifacts_are_kept_per_attempt_and_returned_by_inspection()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let mut store = AiOperationStore::open(&vault);
        let created = store.create(
            "digest_map:map-000001",
            Some("run-1"),
            Some("ollama"),
            Some("qwen"),
        )?;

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
        assert!(store
            .persist_intermediate_json(&created.operation_id, "../outside", &json!({}))
            .is_err());
        Ok(())
    }

    #[test]
    fn legacy_operation_records_are_migrated_when_loaded()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let store = AiOperationStore::open(&vault);
        let created = store.create("questions", None, None, None)?;
        let record_path = store.record_path(&created.operation_id);
        let mut legacy: Value = serde_json::from_slice(&fs::read(&record_path)?)?;
        let object = legacy.as_object_mut().ok_or("operation record was not an object")?;
        object.remove("schema_version");
        object.remove("correction_paths");
        object.insert(
            "correction_path".to_owned(),
            Value::String("operations/legacy/correction-v000001.json".to_owned()),
        );
        fs::write(&record_path, serde_json::to_vec_pretty(&legacy)?)?;

        let migrated = store.inspect(&created.operation_id)?.record;
        assert_eq!(migrated.schema_version, AI_OPERATION_SCHEMA_VERSION);
        assert_eq!(
            migrated.correction_paths,
            ["operations/legacy/correction-v000001.json"]
        );
        let persisted: Value = serde_json::from_slice(&fs::read(record_path)?)?;
        assert_eq!(persisted["schema_version"], AI_OPERATION_SCHEMA_VERSION);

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
    fn operation_ids_cannot_escape_the_operations_directory() -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let store = AiOperationStore::open(&vault);

        assert!(store.inspect("../outside").is_err());
        assert!(store.inspect("/tmp/outside").is_err());
        assert!(store.inspect("not-an-operation-id").is_err());
        Ok(())
    }

    #[test]
    fn inspection_rejects_artifact_paths_outside_the_vault() -> Result<(), Box<dyn std::error::Error>> {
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
        record["raw_response_path"] = Value::String(format!(
            "operations/{}/outside-link.json",
            created.operation_id
        ));
        fs::write(&record_path, serde_json::to_vec_pretty(&record)?)?;

        assert!(store.inspect(&created.operation_id).is_err());
        Ok(())
    }
}
