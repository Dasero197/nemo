//! Enrichissement pédagogique hors sources : activé explicitement, exécuté
//! par le moteur `nemo-ai` puis intégré au digest validé.

use super::*;

use super::enrichment_strategy::{
    ENRICHMENT_OPERATION_TYPE, ENRICHMENT_SEMANTIC_VERSION, EnrichmentInput, EnrichmentStrategy,
};
use crate::ai_contracts::DigestEnrichmentBatch;
use serde::Deserialize;

/// Bilan de l'enrichissement, repris dans le manifeste du run Digest.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct DigestEnrichmentSummary {
    pub item_count: usize,
    pub ai_operation_id: Option<String>,
    pub token_usage: Option<nemo_ai::AiUsageSummary>,
}

/// Paramètres d'un enrichissement de digest.
pub(super) struct DigestEnrichmentRequest<'a> {
    pub draft: &'a mut DigestDraft,
    pub run_directory: &'a Path,
    pub run_id: &'a str,
    pub instructions: Option<&'a str>,
    pub route: nemo_ai::AiRoute<'a>,
    pub evidence_sources: &'a [DigestEvidenceSource],
    /// Politique du run Digest : un `--recompute` recalcule aussi cette étape.
    pub policy: nemo_ai::AiRunPolicy,
}

impl NemoApp {
    /// Génère des compléments pédagogiques rattachés aux éléments sources du
    /// digest. L'appelant décide de l'activation (option explicite ou default).
    pub(super) fn enrich_digest(
        &self,
        request: DigestEnrichmentRequest<'_>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<DigestEnrichmentSummary, AppError> {
        let DigestEnrichmentRequest {
            draft,
            run_directory,
            run_id,
            instructions,
            route,
            evidence_sources,
            policy,
        } = request;
        let source_items = draft
            .items
            .iter()
            .filter(|item| {
                item.effective_origin_type() != nemo_domain::digest::DigestOriginType::AiEnriched
            })
            .cloned()
            .collect::<Vec<_>>();
        if source_items.is_empty() {
            return Ok(DigestEnrichmentSummary::default());
        }
        let authorized_topics = source_items
            .iter()
            .flat_map(|item| item.topic_ids.iter().cloned())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let source_item_ids = source_items.iter().map(|item| item.id.clone()).collect::<Vec<_>>();
        let input = EnrichmentInput {
            user_instructions: instructions.map(str::to_owned),
            source_items,
            authorized_topics,
        };
        let input_value = input.to_value()?;
        let strategy = EnrichmentStrategy::new(input, route.profile.temperature);

        let artifact_directory = run_directory.join("enrichment");
        self.vault.ensure_directory(&artifact_directory)?;
        let (outcome, _) = super::ai_engine_call::execute_on_engine(
            super::ai_engine_call::EngineCall {
                vault: &self.vault,
                route,
                strategy: &strategy,
                input: &input_value,
                operation_id: None,
                policy,
                label: "Enrichissement pédagogique IA",
            },
            run_id,
            progress,
        );
        let (value, report) = outcome?;
        let batch = DigestEnrichmentBatch::deserialize(&value).map_err(|error| {
            CoreError::Persistence(format!("compléments renvoyés illisibles : {error}"))
        })?;
        let instruction_ref = instructions.map(|_| "user_instructions");
        let mut enriched_items = batch.into_digest_items(instruction_ref);
        // Le digest est borné : les compléments au-delà de la limite sont
        // écartés (et signalés) au lieu de faire échouer le run à chaque reprise.
        let room = nemo_domain::digest::MAX_DIGEST_ITEMS.saturating_sub(draft.items.len());
        if enriched_items.len() > room {
            let dropped = enriched_items.len().saturating_sub(room);
            enriched_items.truncate(room);
            tracing::warn!(dropped, "compléments écartés : limite d'éléments du digest atteinte");
            progress(ExecutionProgress::activity(format!(
                "{dropped} complément(s) écarté(s) : le digest atteint sa limite de {} éléments",
                nemo_domain::digest::MAX_DIGEST_ITEMS
            )));
        }
        let mut item_ids = draft.items.iter().map(|item| item.id.as_str()).collect::<HashSet<_>>();
        if enriched_items.iter().any(|item| !item_ids.insert(item.id.as_str())) {
            return Err(CoreError::Conflict(
                "un identifiant d'enrichissement entre en collision avec un élément du digest"
                    .to_owned(),
            )
            .into());
        }
        let summary = DigestEnrichmentSummary {
            item_count: enriched_items.len(),
            ai_operation_id: Some(report.operation_id.clone()),
            token_usage: report.usage.clone(),
        };
        let artifact = serde_json::json!({
            "schema_version": 2,
            "artifact_kind": "digest_enrichment",
            "run_id": run_id,
            "prompt_version": crate::ai_contracts::DIGEST_ENRICHMENT_PROMPT_VERSION,
            "semantic_version": ENRICHMENT_SEMANTIC_VERSION,
            "ai_operation_id": report.operation_id,
            "ai_operation_type": ENRICHMENT_OPERATION_TYPE,
            "generation_mode": match report.mode {
                nemo_ai::AiExecutionMode::OneShot => "single_shot",
                nemo_ai::AiExecutionMode::MapReduce => "map_reduce",
            },
            "map_unit_count": report.map_units,
            "reused_checkpoints": report.reused_checkpoints,
            "reused_result": report.reused_result,
            "token_usage": report.usage,
            "instruction_sha256": instructions
                .map(|text| hex::encode(Sha256::digest(text.as_bytes()))),
            "source_item_ids": source_item_ids,
            "item_count": summary.item_count,
            "items": enriched_items,
        });
        self.write_new_digest_artifact(
            &artifact_directory.join("validated.json"),
            &serde_json::to_vec_pretty(&artifact).map_err(|error| {
                CoreError::Persistence(format!(
                    "sérialisation des enrichissements validés : {error}"
                ))
            })?,
        )?;
        draft.items.extend(enriched_items);
        draft.validate(evidence_sources)?;
        Ok(summary)
    }
}
