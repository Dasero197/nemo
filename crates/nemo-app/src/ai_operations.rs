use std::{fs, path::{Path, PathBuf}};

use chrono::{DateTime, Utc};
use nemo_vault::Vault;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::AppError;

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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationAttempt {
    pub number: u32,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub raw_response_path: Option<String>,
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
    pub attempts: Vec<AiOperationAttempt>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiOperationInspection {
    pub record: AiOperationRecord,
    pub raw_response: Option<Value>,
    pub parsed_result: Option<Value>,
    pub validated_result: Option<Value>,
    pub correction: Option<Value>,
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
        fs::write(path, bytes).map_err(|error| {
            nemo_core::CoreError::Persistence(format!(
                "écriture opération IA {}: {error}",
                path.display()
            ))
        })?;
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
        let now = Utc::now();
        let record = AiOperationRecord {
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
        fs::create_dir_all(self.operation_dir(operation_id)).map_err(|error| {
            nemo_core::CoreError::Persistence(format!("dossier réponse brute: {error}"))
        })?;
        let attempt_number = record.attempts.len() as u32 + 1;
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
        record.state = AiOperationState::Generated;
        record.updated_at = Utc::now();
        record.attempts.push(AiOperationAttempt {
            number: attempt_number,
            started_at: record.updated_at,
            completed_at: Some(record.updated_at),
            provider: record.provider.clone(),
            model: record.model.clone(),
            raw_response_path: Some(relative),
            intermediate_paths: Vec::new(),
            error: None,
        });
        self.write_json(&self.record_path(operation_id), &record)?;
        tracing::info!(
            operation_id = %operation_id,
            attempt = attempt_number,
            "réponse IA brute conservée"
        );
        Ok(record)
    }

    fn load(&self, operation_id: &str) -> Result<AiOperationRecord, AppError> {
        let path = self.record_path(operation_id);
        let bytes = fs::read(&path).map_err(|error| {
            nemo_core::CoreError::NotFound {
                entity: "opération IA",
                reference: format!("{operation_id}: {error}"),
            }
        })?;
        let record: AiOperationRecord =
            serde_json::from_slice(&bytes).map_err(|error| {
                nemo_core::CoreError::Persistence(format!(
                    "lecture opération IA {operation_id}: {error}"
                ))
            })?;
        Ok(record)
    }

    pub fn inspect(&self, operation_id: &str) -> Result<AiOperationInspection, AppError> {
        let record = self.load(operation_id)?;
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
            record,
        })
    }

    pub fn list(&self) -> Result<Vec<AiOperationRecord>, AppError> {
        let root = self.operations_root();
        if !root.is_dir() {
            return Ok(Vec::new());
        }
        let mut records = Vec::new();
        for entry in fs::read_dir(root).map_err(|error| {
            nemo_core::CoreError::Persistence(format!("liste opérations IA: {error}"))
        })? {
            let entry = entry.map_err(|error| {
                nemo_core::CoreError::Persistence(format!("entrée opération IA: {error}"))
            })?;
            if entry.file_type().map(|value| value.is_dir()).unwrap_or(false) {
                if let Some(name) = entry.file_name().to_str() {
                    if let Ok(record) = self.load(name) {
                        records.push(record);
                    }
                }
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
        record.state = state;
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
        let path = self.operation_dir(operation_id).join("parsed-result.json");
        self.write_json(&path, parsed)?;
        record.parsed_result_path =
            Some(path.strip_prefix(&self.vault).unwrap_or(&path).to_string_lossy().replace('\\', "/"));
        record.state = AiOperationState::Parsing;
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
        let path = self.operation_dir(operation_id).join("validated-result.json");
        self.write_json(&path, validated)?;
        record.validated_result_path =
            Some(path.strip_prefix(&self.vault).unwrap_or(&path).to_string_lossy().replace('\\', "/"));
        record.state = AiOperationState::Validated;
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
        record.state = state;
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
        let path = self.operation_dir(operation_id).join("correction.json");
        self.write_json(&path, correction)?;
        record.correction_path =
            Some(path.strip_prefix(&self.vault).unwrap_or(&path).to_string_lossy().replace('\\', "/"));
        record.state = AiOperationState::RepairPending;
        record.updated_at = Utc::now();
        self.write_json(&self.record_path(operation_id), &record)?;
        Ok(record)
    }

    pub fn retry_local(
        &mut self,
        operation_id: &str,
    ) -> Result<AiOperationInspection, AppError> {
        let mut record = self.load(operation_id)?;
        record.state = AiOperationState::RetryPending;
        record.updated_at = Utc::now();
        self.write_json(&self.record_path(operation_id), &record)?;

        if let Some(parsed_path) = record.parsed_result_path.as_deref() {
            if let Some(parsed) = read_optional_json(Some(parsed_path), &self.vault)? {
                record.state = AiOperationState::Validating;
                record.updated_at = Utc::now();
                self.write_json(&self.record_path(operation_id), &record)?;
                let result = if let Some(correction_path) = record.correction_path.as_deref() {
                    match read_optional_json(Some(correction_path), &self.vault)? {
                        Some(correction) => merge_json(&parsed, &correction),
                        None => parsed.clone(),
                    }
                } else {
                    parsed.clone()
                };
                self.persist_validated(operation_id, &result)?;
                record = self.load(operation_id)?;
                record.state = AiOperationState::Completed;
                record.updated_at = Utc::now();
                self.write_json(&self.record_path(operation_id), &record)?;
            }
        }
        self.inspect(operation_id)
    }
}

fn read_optional_json(path: Option<&str>, vault: &Path) -> Result<Option<Value>, AppError> {
    let Some(path) = path else {
        return Ok(None);
    };
    let absolute = vault.join(path);
    if !absolute.is_file() {
        return Ok(None);
    }
    let bytes = fs::read(&absolute).map_err(|error| {
        nemo_core::CoreError::Persistence(format!("lecture JSON {}: {error}", absolute.display()))
    })?;
    let value = serde_json::from_slice(&bytes).map_err(|error| {
        nemo_core::CoreError::Persistence(format!(
            "lecture JSON {}: {error}",
            absolute.display()
        ))
    })?;
    Ok(Some(value))
}

fn merge_json(base: &Value, correction: &Value) -> Value {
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
    fn raw_response_survives_validation_failure_and_local_retry_revalidates_correction()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let mut store = AiOperationStore::open(&vault);
        let created =
            store.create("digest", Some("run-1"), Some("gemini-main"), Some("gemini-test"))?;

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

        let inspected = store.retry_local(&created.operation_id)?;
        assert_eq!(
            inspected.record.state,
            AiOperationState::Completed
        );
        assert_eq!(
            inspected.validated_result.as_ref().and_then(|value| value["title"].as_str()),
            Some("Digest corrigé")
        );
        assert!(vault.root().join("operations")
            .join(&created.operation_id)
            .join("attempt-1")
            .join("raw-response.json")
            .is_file());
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
}
