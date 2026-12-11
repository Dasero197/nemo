//! Consultation des opérations du moteur `nemo-ai` d'un vault : registre des
//! runs et checkpoints validés. Les reprises passent par les commandes métier
//! (`digest run`, `questions generate`, `topics suggest`), qui retrouvent
//! l'opération par l'empreinte de ses entrées.

use super::*;

/// Résumé d'une unité validée, sans son résultat complet.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AiRunCheckpointSummary {
    pub stage: String,
    pub checkpoint_key: String,
    pub provider_profile_id: String,
    pub model: String,
    pub prompt_version: Option<String>,
    /// Appel fournisseur persisté qui a produit ce résultat.
    pub call_id: Option<String>,
    pub usage: Option<nemo_ai::TokenUsage>,
    pub created_at: chrono::DateTime<Utc>,
}

/// Opération du moteur et ses unités validées.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AiRunInspection {
    pub record: nemo_ai::AiRunRecord,
    pub checkpoints: Vec<AiRunCheckpointSummary>,
}

impl NemoApp {
    /// Opérations du moteur, les plus récentes d'abord, filtrées par type.
    pub fn list_ai_runs(
        &self,
        operation_type: Option<&str>,
        limit: usize,
    ) -> Result<Vec<nemo_ai::AiRunRecord>, AppError> {
        let mut records = nemo_ai::AiRunStore::open(&self.vault).list()?;
        records.reverse();
        Ok(records
            .into_iter()
            .filter(|record| operation_type.is_none_or(|kind| record.operation_type == kind))
            .take(limit)
            .collect())
    }

    /// Cas d'usage typé de consultation des opérations du moteur.
    #[tracing::instrument(skip_all, fields(operation = "ai.run.list"))]
    pub fn list_ai_runs_use_case(
        &self,
        input: &crate::ListAiRunsInput,
    ) -> Result<ApplicationResult<Vec<nemo_ai::AiRunRecord>>, AppError> {
        self.list_ai_runs(input.operation_type.as_deref(), input.limit).map(ApplicationResult::ok)
    }

    /// Opération du moteur et résumé de ses checkpoints.
    pub fn show_ai_run(&self, operation_id: &str) -> Result<AiRunInspection, AppError> {
        let record =
            nemo_ai::AiRunStore::open(&self.vault).get(operation_id)?.ok_or_else(|| {
                CoreError::NotFound { entity: "opération IA", reference: operation_id.to_owned() }
            })?;
        let checkpoints = nemo_ai::AiCheckpointStore::open(&self.vault)
            .list(operation_id)?
            .into_iter()
            .map(|checkpoint| AiRunCheckpointSummary {
                stage: checkpoint.stage,
                checkpoint_key: checkpoint.checkpoint_key,
                provider_profile_id: checkpoint.provider_profile_id,
                model: checkpoint.model,
                prompt_version: checkpoint.prompt_version,
                call_id: checkpoint.call_id,
                usage: checkpoint.usage,
                created_at: checkpoint.created_at,
            })
            .collect();
        Ok(AiRunInspection { record, checkpoints })
    }

    /// Cas d'usage typé d'inspection d'une opération du moteur.
    #[tracing::instrument(skip_all, fields(operation = "ai.run.show"))]
    pub fn show_ai_run_use_case(
        &self,
        input: &crate::ShowAiRunInput,
    ) -> Result<ApplicationResult<AiRunInspection>, AppError> {
        self.show_ai_run(&input.operation_id).map(ApplicationResult::ok)
    }

    /// Manifeste d'un run d'assistance (questions, topics) produit par une
    /// opération du moteur, avec le statut attendu. Renvoie son chemin relatif.
    pub(super) fn find_assistance_manifest(
        &self,
        directory: &str,
        operation_id: &str,
        status: &str,
    ) -> Result<Option<(String, serde_json::Value)>, AppError> {
        let root = self.vault.resolve_relative(directory)?;
        let entries = match std::fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(CoreError::Persistence(format!(
                    "lecture des runs d'assistance : {error}"
                ))
                .into());
            }
        };
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
            let manifest_path = entry.path().join("manifest.json");
            let Ok(bytes) =
                read_regular_file_limited(&manifest_path, MAX_DIGEST_REVIEW_ARTIFACT_BYTES)
            else {
                continue;
            };
            let Ok(manifest) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                continue;
            };
            if manifest["ai_operation_id"].as_str() == Some(operation_id)
                && manifest["status"].as_str() == Some(status)
            {
                return Ok(Some((format!("{directory}/{name}/manifest.json"), manifest)));
            }
        }
        Ok(None)
    }
}
