//! Façade applicative de compatibilité pour le stockage partagé des opérations IA.
//!
//! La logique de persistance, les transitions d'état, la récupération et les
//! contrôles d'intégrité sont possédés par `nemo-ai`. Cette façade conserve les
//! signatures historiques de `nemo-app` et convertit les erreurs du noyau en
//! `AppError`, sans maintenir une seconde implémentation du format sur disque.

use nemo_vault::Vault;
use serde::Serialize;
use serde_json::Value;

use crate::AppError;

pub use nemo_ai::{
    AiOperationAttempt, AiOperationCorrectionArtifact, AiOperationError,
    AiOperationEvaluation, AiOperationEvaluationInspection, AiOperationInspection,
    AiOperationIntermediateArtifact, AiOperationRecord, AiOperationState,
};

pub(crate) struct AiOperationStore {
    inner: nemo_ai::AiOperationStore,
}

impl AiOperationStore {
    #[must_use]
    pub(crate) fn open(vault: &Vault) -> Self {
        Self { inner: nemo_ai::AiOperationStore::open(vault) }
    }

    pub(crate) fn create(
        &self,
        operation_type: impl Into<String>,
        run_id: Option<&str>,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<AiOperationRecord, AppError> {
        self.inner.create(operation_type, run_id, provider, model).map_err(Into::into)
    }

    pub(crate) fn persist_raw_response(
        &mut self,
        operation_id: &str,
        raw_response: &[u8],
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<AiOperationRecord, AppError> {
        self.inner
            .persist_raw_response(operation_id, raw_response, provider, model)
            .map_err(Into::into)
    }

    pub(crate) fn start_attempt(
        &mut self,
        operation_id: &str,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<AiOperationRecord, AppError> {
        self.inner.start_attempt(operation_id, provider, model).map_err(Into::into)
    }

    pub(crate) fn persist_intermediate_json<T: Serialize>(
        &mut self,
        operation_id: &str,
        name: &str,
        value: &T,
    ) -> Result<AiOperationRecord, AppError> {
        self.inner
            .persist_intermediate_json(operation_id, name, value)
            .map_err(Into::into)
    }

    pub(crate) fn inspect(
        &self,
        operation_id: &str,
    ) -> Result<AiOperationInspection, AppError> {
        self.inner.inspect(operation_id).map_err(Into::into)
    }

    pub(crate) fn list(&self) -> Result<Vec<AiOperationRecord>, AppError> {
        self.inner.list().map_err(Into::into)
    }

    pub(crate) fn mark_state(
        &mut self,
        operation_id: &str,
        state: AiOperationState,
    ) -> Result<AiOperationRecord, AppError> {
        self.inner.mark_state(operation_id, state).map_err(Into::into)
    }

    pub(crate) fn prepare_local_retry(
        &mut self,
        operation_id: &str,
    ) -> Result<AiOperationRecord, AppError> {
        self.inner.prepare_local_retry(operation_id).map_err(Into::into)
    }

    pub(crate) fn persist_parsed(
        &mut self,
        operation_id: &str,
        parsed: &Value,
    ) -> Result<AiOperationRecord, AppError> {
        self.inner.persist_parsed(operation_id, parsed).map_err(Into::into)
    }

    pub(crate) fn persist_validated(
        &mut self,
        operation_id: &str,
        validated: &Value,
    ) -> Result<AiOperationRecord, AppError> {
        self.inner.persist_validated(operation_id, validated).map_err(Into::into)
    }

    pub(crate) fn record_error(
        &mut self,
        operation_id: &str,
        state: AiOperationState,
        error: AiOperationError,
    ) -> Result<AiOperationRecord, AppError> {
        self.inner.record_error(operation_id, state, error).map_err(Into::into)
    }

    pub(crate) fn correct(
        &mut self,
        operation_id: &str,
        correction: &Value,
    ) -> Result<AiOperationRecord, AppError> {
        self.inner.correct(operation_id, correction).map_err(Into::into)
    }
}

/// Fusion superficielle conservée pour les corrections humaines historiques.
/// Les clés de premier niveau sont remplacées ; les objets imbriqués ne sont pas
/// fusionnés récursivement, ce qui préserve le contrat existant des consommateurs.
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
    use serde_json::json;

    fn vault(directory: &std::path::Path) -> Result<Vault, Box<dyn std::error::Error>> {
        Ok(Vault::initialize(directory.join("vault"), "UTC")?)
    }

    #[test]
    fn app_facade_and_nemo_ai_share_the_same_operation_records()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let mut app_store = AiOperationStore::open(&vault);
        let created = app_store.create(
            "question_drafts",
            Some("run-1"),
            Some("gemini-main"),
            Some("gemini-test"),
        )?;

        app_store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
        app_store.mark_state(&created.operation_id, AiOperationState::Generating)?;
        app_store.start_attempt(
            &created.operation_id,
            Some("gemini-main"),
            Some("gemini-test"),
        )?;
        app_store.persist_intermediate_json(
            &created.operation_id,
            "request",
            &json!({"model": "gemini-test", "prompt_version": "v1"}),
        )?;
        app_store.persist_raw_response(
            &created.operation_id,
            br#"{"questions":[]}"#,
            Some("gemini-main"),
            Some("gemini-test"),
        )?;
        app_store.persist_parsed(&created.operation_id, &json!({"questions": []}))?;
        app_store.mark_state(&created.operation_id, AiOperationState::Validating)?;
        app_store.persist_validated(&created.operation_id, &json!({"questions": []}))?;
        app_store.mark_state(&created.operation_id, AiOperationState::Completed)?;

        let shared_store = nemo_ai::AiOperationStore::open(&vault);
        let inspection = shared_store.inspect(&created.operation_id)?;
        assert_eq!(inspection.record.operation_id, created.operation_id);
        assert_eq!(inspection.record.state, AiOperationState::Completed);
        assert_eq!(inspection.record.attempts.len(), 1);
        assert_eq!(inspection.intermediate_results.len(), 1);
        assert_eq!(inspection.intermediate_results[0].value["model"], "gemini-test");
        assert_eq!(shared_store.list()?.len(), 1);
        assert_eq!(app_store.list()?.len(), 1);
        Ok(())
    }

    #[test]
    fn app_facade_reads_existing_schema_v3_operation_manifests()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let operation_id = "01a25a35-1bc3-75e2-9c34-9bf9219d7d6f";
        let operation_directory = vault.root().join("operations").join(operation_id);
        std::fs::create_dir_all(&operation_directory)?;
        let now = chrono::Utc::now();
        let legacy_manifest = json!({
            "schema_version": 3,
            "operation_id": operation_id,
            "run_id": "legacy-run",
            "operation_type": "digest_single_shot",
            "state": "created",
            "provider": "gemini-main",
            "model": "gemini-test",
            "created_at": now,
            "updated_at": now,
            "raw_response_path": null,
            "parsed_result_path": null,
            "validated_result_path": null,
            "correction_path": null,
            "correction_paths": [],
            "attempts": [],
            "evaluations": [],
        });
        std::fs::write(
            operation_directory.join("operation.json"),
            serde_json::to_vec_pretty(&legacy_manifest)?,
        )?;

        let app_store = AiOperationStore::open(&vault);
        let inspection = app_store.inspect(operation_id)?;
        assert_eq!(inspection.record.schema_version, 4);
        assert_eq!(inspection.record.operation_type, "digest_single_shot");
        assert_eq!(inspection.record.state, AiOperationState::Created);
        assert_eq!(app_store.list()?.len(), 1);
        Ok(())
    }

    #[test]
    fn app_facade_preserves_error_conversion_and_legacy_json_merge()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = vault(temp.path())?;
        let app_store = AiOperationStore::open(&vault);
        assert!(matches!(app_store.inspect("../outside"), Err(AppError::Core(_))));

        let merged = merge_json(
            &json!({"title": "original", "nested": {"keep": true}}),
            &json!({"title": "corrected", "nested": {"replace": true}}),
        );
        assert_eq!(merged, json!({"title": "corrected", "nested": {"replace": true}}));
        Ok(())
    }
}
