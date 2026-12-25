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
        if !(1..=100).contains(&limit) {
            return Err(CoreError::Conflict(
                "la limite des opérations doit être comprise entre 1 et 100 ; ajuste --limit"
                    .to_owned(),
            )
            .into());
        }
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
    pub fn show_ai_run(&self, reference: &str) -> Result<AiRunInspection, AppError> {
        let operation_id = self.resolve_ai_run_reference(reference)?;
        let operation_id = operation_id.as_str();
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

    /// Vrai si `reference` est un identifiant d'opération complet (UUID
    /// canonique), qui n'a pas besoin d'être résolu dans le vault.
    #[must_use]
    pub fn is_full_ai_run_id(reference: &str) -> bool {
        uuid::Uuid::parse_str(reference).is_ok_and(|id| id.to_string() == reference)
    }

    /// Identifiant complet d'une opération désignée par sa référence courte
    /// (celle de `nemo ai list`) ou par un préfixe d'au moins quatre caractères.
    pub fn resolve_ai_run_reference(&self, reference: &str) -> Result<String, AppError> {
        let reference = reference.trim();
        if Self::is_full_ai_run_id(reference) {
            return Ok(reference.to_owned());
        }
        let records = nemo_ai::AiRunStore::open(&self.vault).list()?;
        let ids: Vec<&str> = records.iter().map(|record| record.operation_id.as_str()).collect();
        Ok(match_ai_run_reference(&ids, reference)?)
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

/// Cherche `reference` parmi des identifiants d'opération : préfixe de
/// l'identifiant complet ou de sa référence courte.
fn match_ai_run_reference(ids: &[&str], reference: &str) -> Result<String, CoreError> {
    let wanted = reference.to_ascii_lowercase();
    if wanted.len() < 4
        || wanted.len() > 36
        || !wanted.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
    {
        return Err(CoreError::InvalidArgument(
            "référence d'opération IA invalide : donne l'identifiant complet ou la référence \
             courte affichée par `nemo ai list` (au moins quatre caractères hexadécimaux)"
                .to_owned(),
        ));
    }
    let matches: Vec<&str> = ids
        .iter()
        .copied()
        .filter(|id| {
            id.starts_with(&wanted)
                || nemo_domain::short_ref_from_str(id)
                    .is_some_and(|short| short.starts_with(&wanted))
        })
        .collect();
    match matches.as_slice() {
        [only] => Ok((*only).to_owned()),
        [] => Err(CoreError::NotFound { entity: "opération IA", reference: reference.to_owned() }),
        several => Err(CoreError::AmbiguousReference {
            reference: reference.to_owned(),
            matches: several
                .iter()
                .map(|id| nemo_domain::short_ref_from_str(id).unwrap_or_else(|| (*id).to_owned()))
                .collect(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::match_ai_run_reference;

    const FIRST: &str = "01a298c1-6d14-7632-a276-d53e4205cc11";
    const SECOND: &str = "01a298c1-7000-7632-b276-aaaaaaaaaaaa";

    #[test]
    fn a_short_reference_or_a_prefix_finds_the_full_identifier() {
        let ids = [FIRST, SECOND];
        let short = nemo_domain::short_ref_from_str(FIRST).unwrap_or_default();
        assert_eq!(match_ai_run_reference(&ids, &short).ok().as_deref(), Some(FIRST));
        assert_eq!(match_ai_run_reference(&ids, "01a298c1-6d").ok().as_deref(), Some(FIRST));
        assert_eq!(
            match_ai_run_reference(&ids, &short.to_ascii_uppercase()).ok().as_deref(),
            Some(FIRST)
        );
    }

    #[test]
    fn an_ambiguous_or_unknown_reference_is_reported_instead_of_guessed() {
        let ids = [FIRST, SECOND];
        let ambiguous = match_ai_run_reference(&ids, "01a2").err().map(|e| e.to_string());
        assert!(ambiguous.is_some_and(|text| text.contains("ambiguë")));
        assert!(match_ai_run_reference(&ids, "ffff").is_err());
        let invalid = match_ai_run_reference(&ids, "zz").err().map(|e| e.to_string());
        assert!(invalid.is_some_and(|text| text.contains("nemo ai list")));
    }
}
