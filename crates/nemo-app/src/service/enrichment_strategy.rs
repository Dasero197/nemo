//! Enrichissement pédagogique hors sources, exécuté par
//! `nemo_ai::AiExecutionEngine`.
//!
//! L'étape est activée explicitement (option ou default `digest.enrichment`).
//! Les éléments sources du digest validé forment les unités : une requête
//! groupée s'ils tiennent dans le budget, sinon des lots formés par le moteur ;
//! chaque lot est validé (rattachement aux éléments du lot, topics autorisés)
//! avant checkpoint, puis les compléments sont consolidés localement.

use super::*;
use crate::ai_contracts::{
    DIGEST_ENRICHMENT_PROMPT_VERSION, DIGEST_ENRICHMENT_SCHEMA_VERSION, DigestEnrichmentBatch,
    digest_enrichment_schema, digest_enrichment_system_prompt,
};
use nemo_ai::{
    AiCapability, AiError, AiOperationStrategy, AiPromptTemplate, AiReduction, AiStageContext,
    AiStageInput, AiStageResult, AiWorkItem, LlmError,
};
use serde::Deserialize;

/// Type d'opération IA dans le registre `nemo-ai`.
pub(crate) const ENRICHMENT_OPERATION_TYPE: &str = "digest_enrichment";
/// Version sémantique : prompt, schéma, règles de lots et de validation.
pub(crate) const ENRICHMENT_SEMANTIC_VERSION: &str = "digest-enrich-v2+strategy-1";

/// Entrées sémantiques de l'enrichissement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EnrichmentInput {
    pub(crate) user_instructions: Option<String>,
    pub(crate) source_items: Vec<DigestItem>,
    pub(crate) authorized_topics: Vec<String>,
}

impl EnrichmentInput {
    pub(crate) fn to_value(&self) -> Result<serde_json::Value, AppError> {
        serde_json::to_value(self).map_err(|error| {
            CoreError::Persistence(format!("entrée d'enrichissement : {error}")).into()
        })
    }
}

#[derive(Serialize)]
struct PromptItem<'a> {
    id: &'a str,
    kind: nemo_domain::digest::DigestItemKind,
    subtype: Option<&'a str>,
    content: &'a str,
    topic_ids: &'a [String],
    purposes: &'a [nemo_domain::digest::DigestPurpose],
    importance: Option<nemo_domain::digest::DigestImportance>,
}

#[derive(Serialize)]
struct PromptContext<'a> {
    user_instructions: Option<&'a str>,
    source_items: Vec<PromptItem<'a>>,
    authorized_topics: &'a [String],
}

pub(crate) struct EnrichmentStrategy {
    input: EnrichmentInput,
    temperature: f32,
}

impl EnrichmentStrategy {
    pub(crate) const fn new(input: EnrichmentInput, temperature: f32) -> Self {
        Self { input, temperature }
    }

    fn items(&self, ids: &[String]) -> Result<Vec<&DigestItem>, AiError> {
        ids.iter()
            .map(|id| {
                self.input.source_items.iter().find(|item| &item.id == id).ok_or_else(|| {
                    AiError::Strategy(format!("élément source `{id}` absent de l'entrée"))
                })
            })
            .collect()
    }

    fn template(&self, items: &[&DigestItem]) -> Result<AiPromptTemplate, AiError> {
        let context = PromptContext {
            user_instructions: self.input.user_instructions.as_deref(),
            source_items: items
                .iter()
                .map(|item| PromptItem {
                    id: &item.id,
                    kind: item.kind,
                    subtype: item.subtype.as_deref(),
                    content: &item.content,
                    topic_ids: &item.topic_ids,
                    purposes: &item.purposes,
                    importance: item.importance,
                })
                .collect(),
            authorized_topics: &self.input.authorized_topics,
        };
        let user_prompt = serde_json::to_string_pretty(&context).map_err(|error| {
            AiError::Strategy(format!("sérialisation du contexte d'enrichissement : {error}"))
        })?;
        Ok(AiPromptTemplate {
            prompt_version: DIGEST_ENRICHMENT_PROMPT_VERSION.to_owned(),
            system_prompt: digest_enrichment_system_prompt().to_owned(),
            user_prompt,
            response_schema: digest_enrichment_schema().map_err(ai_error)?,
            output_estimation_input: Some(
                items.iter().map(|item| item.content.as_str()).collect::<Vec<_>>().join("\n"),
            ),
            temperature: self.temperature,
        })
    }

    fn accept(
        &self,
        items: &[&DigestItem],
        value: &serde_json::Value,
    ) -> Result<serde_json::Value, AiError> {
        let raw = serde_json::to_string(value).map_err(|error| {
            AiError::InvalidResult(format!("réponse d'enrichissement illisible : {error}"))
        })?;
        let owned = items.iter().map(|item| (*item).clone()).collect::<Vec<_>>();
        let batch =
            DigestEnrichmentBatch::parse_and_validate(&raw, &owned, &self.input.authorized_topics)
                .map_err(ai_error)?;
        serde_json::to_value(&batch).map_err(|error| {
            AiError::Strategy(format!("sérialisation des compléments validés : {error}"))
        })
    }

    fn all_ids(&self) -> Vec<String> {
        self.input.source_items.iter().map(|item| item.id.clone()).collect()
    }
}

impl AiOperationStrategy for EnrichmentStrategy {
    fn operation_type(&self) -> &'static str {
        ENRICHMENT_OPERATION_TYPE
    }

    fn capability(&self) -> AiCapability {
        AiCapability::TextGeneration
    }

    fn semantic_version(&self) -> &'static str {
        ENRICHMENT_SEMANTIC_VERSION
    }

    fn build_one_shot(&self, _input: &serde_json::Value) -> Result<AiPromptTemplate, AiError> {
        self.template(&self.items(&self.all_ids())?)
    }

    fn map_items(&self, _input: &serde_json::Value) -> Result<Vec<AiWorkItem>, AiError> {
        Ok(self
            .input
            .source_items
            .iter()
            .map(|item| AiWorkItem {
                id: item.id.clone(),
                payload: serde_json::json!({ "item_id": item.id }),
                provenance: serde_json::Value::Null,
            })
            .collect())
    }

    fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
        self.template(&self.items(&item_ids(items))?)
    }

    fn build_reduce(&self, _children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
        Err(AiError::Strategy(
            "les compléments sont consolidés localement, sans Reduce IA".to_owned(),
        ))
    }

    fn reduction(&self) -> AiReduction {
        AiReduction::Local
    }

    /// Concatène les compléments des lots ; les identifiants définitifs sont
    /// attribués à l'intégration dans le digest.
    fn reduce_locally(&self, children: Vec<AiStageResult>) -> Result<serde_json::Value, AiError> {
        let mut items = Vec::new();
        for child in children {
            items.extend(stage_batch(&child.value)?.items);
        }
        serde_json::to_value(DigestEnrichmentBatch {
            schema_version: DIGEST_ENRICHMENT_SCHEMA_VERSION,
            items,
        })
        .map_err(|error| AiError::Strategy(format!("consolidation des compléments : {error}")))
    }

    fn finalize(&self, root: AiStageResult) -> Result<serde_json::Value, AiError> {
        serde_json::to_value(stage_batch(&root.value)?)
            .map_err(|error| AiError::Strategy(format!("sérialisation des compléments : {error}")))
    }

    fn accept_stage_result(
        &self,
        context: &AiStageContext<'_>,
        value: serde_json::Value,
    ) -> Result<serde_json::Value, AiError> {
        match context.input {
            AiStageInput::OneShot(_) => self.accept(&self.items(&self.all_ids())?, &value),
            AiStageInput::Map(items) => self.accept(&self.items(&item_ids(items))?, &value),
            AiStageInput::Reduce(_) => Err(AiError::Strategy(
                "aucune étape Reduce IA n'est attendue pour l'enrichissement".to_owned(),
            )),
        }
    }
}

fn item_ids(items: &[AiWorkItem]) -> Vec<String> {
    items.iter().map(|item| item.id.clone()).collect()
}

fn ai_error(error: LlmError) -> AiError {
    match error {
        LlmError::ModelOutcomeIssue(issue) => AiError::ModelOutcome(issue),
        other => AiError::InvalidResult(other.to_string()),
    }
}

pub(super) fn stage_batch(value: &serde_json::Value) -> Result<DigestEnrichmentBatch, AiError> {
    DigestEnrichmentBatch::deserialize(value).map_err(|error| {
        AiError::Strategy(format!("lot de compléments checkpointé illisible : {error}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nemo_ai::{
        AiExecutionEngine, AiExecutionMode, AiExecutionRequest, AiRunOptions, NoopAiEventSink,
        ProviderCapabilities, ProviderKind, StructuredRequest, StructuredResponse,
    };
    use nemo_domain::digest::{DigestImportance, DigestItemKind, DigestPurpose, DigestReviewState};
    use std::sync::Mutex;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn source_item(index: usize) -> DigestItem {
        DigestItem {
            id: format!("item-{index}"),
            kind: DigestItemKind::Summary,
            subtype: None,
            content: format!(
                "Notion {index}. {}",
                "Le cours détaille la dérivation et ses usages. ".repeat(40)
            ),
            review_state: DigestReviewState::NeedsReview,
            topic_ids: vec!["topic-a".to_owned()],
            evidence: Vec::new(),
            latex: None,
            explanation: None,
            purposes: vec![DigestPurpose::Understand],
            importance: Some(DigestImportance::Important),
            presentation: None,
            origin: None,
        }
    }

    fn input(count: usize) -> EnrichmentInput {
        EnrichmentInput {
            user_instructions: Some("Ajoute une analogie par notion.".to_owned()),
            source_items: (1..=count).map(source_item).collect(),
            authorized_topics: vec!["topic-a".to_owned()],
        }
    }

    fn profile(context_tokens: u32) -> Result<ProviderProfile, Box<dyn std::error::Error>> {
        let mut profile = ProviderProfile::new(
            "enrichment-test".to_owned(),
            ProviderKind::Ollama,
            "model".to_owned(),
        );
        profile.max_context_tokens = Some(context_tokens);
        profile.max_input_tokens = Some(context_tokens);
        profile.max_supported_output_tokens = Some(4_096);
        profile.structured_output_mode = nemo_ai::ProviderStructuredOutputMode::JsonObject;
        let ratios = &mut profile.token_budget_ratios;
        ratios.context_overhead_divisor = u32::MAX;
        ratios.single_shot_input_context_divisor = 1;
        ratios.single_shot_output_capacity_divisor = 1;
        ratios.map_input_context_divisor = 1;
        ratios.map_output_capacity_divisor = 1;
        ratios.reduce_input_context_divisor = 1;
        ratios.reduce_output_capacity_divisor = 1;
        profile.model_contract.output_estimation.expected_output_percent_of_input = 0;
        profile.validate()?;
        Ok(profile)
    }

    /// Fournisseur déterministe : un complément par élément soumis, rattaché
    /// à cet élément (ou à `foreign_item` pour simuler un rattachement hors lot).
    #[derive(Default)]
    struct EnrichmentProvider {
        requests: Mutex<Vec<usize>>,
        foreign_item: Option<String>,
    }

    impl EnrichmentProvider {
        fn item_counts(&self) -> Vec<usize> {
            self.requests.lock().map(|requests| requests.clone()).unwrap_or_default()
        }
    }

    impl nemo_ai::LlmProvider for EnrichmentProvider {
        fn id(&self) -> &'static str {
            "ollama"
        }

        fn manages_retry_policy(&self) -> bool {
            true
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                structured_json: true,
                json_schema: false,
                streaming: false,
                max_context_tokens: None,
            }
        }

        fn generate_structured(
            &self,
            request: &StructuredRequest,
        ) -> Result<StructuredResponse, LlmError> {
            let context: serde_json::Value = serde_json::from_str(&request.user_prompt)
                .map_err(|_| LlmError::InvalidRequest("contexte illisible".to_owned()))?;
            let items = context["source_items"].as_array().cloned().unwrap_or_default();
            if let Ok(mut requests) = self.requests.lock() {
                requests.push(items.len());
            }
            let enrichments = items
                .iter()
                .map(|item| {
                    let id = item["id"].as_str().unwrap_or_default();
                    let derived = self.foreign_item.clone().unwrap_or_else(|| id.to_owned());
                    serde_json::json!({
                        "id": format!("enrich-{id}"),
                        "kind": "analogy",
                        "subtype": null,
                        "content": format!("Analogie pour {id}."),
                        "topic_ids": ["topic-a"],
                        "derived_from_item_ids": [derived],
                        "instruction_ref": "user_instructions",
                        "latex": null,
                        "explanation": null,
                        "purposes": ["understand"],
                        "importance": "supplementary",
                        "presentation": {"compact": null, "detailed": null}
                    })
                })
                .collect::<Vec<_>>();
            Ok(StructuredResponse {
                provider_id: self.id().to_owned(),
                provider_profile_id: None,
                model: request.model.clone(),
                output_text: serde_json::json!({
                    "schema_version": DIGEST_ENRICHMENT_SCHEMA_VERSION,
                    "items": enrichments
                })
                .to_string(),
                raw_response: None,
                usage: None,
                finish_reason: Some("stop".to_owned()),
            })
        }
    }

    fn execute(
        vault: &Vault,
        profile: &ProviderProfile,
        provider: &EnrichmentProvider,
        input: &EnrichmentInput,
    ) -> Result<(DigestEnrichmentBatch, nemo_ai::AiExecutionReport), AiError> {
        let strategy = EnrichmentStrategy::new(input.clone(), 0.0);
        let value =
            serde_json::to_value(input).map_err(|error| AiError::Strategy(error.to_string()))?;
        let (result, report) = AiExecutionEngine::in_memory().execute(AiExecutionRequest {
            vault,
            operation_id: None,
            profile,
            provider,
            strategy: &strategy,
            input: &value,
            events: &NoopAiEventSink,
            cancellation: None,
            run: AiRunOptions::default(),
        })?;
        Ok((stage_batch(&result)?, report))
    }

    #[test]
    fn small_digest_is_enriched_in_one_request() -> TestResult {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let provider = EnrichmentProvider::default();
        let (batch, report) = execute(&vault, &profile(200_000)?, &provider, &input(3))?;
        assert_eq!(report.mode, AiExecutionMode::OneShot);
        assert_eq!(provider.item_counts(), vec![3]);
        assert_eq!(batch.items.len(), 3);
        Ok(())
    }

    #[test]
    fn large_digest_is_enriched_by_lots_and_consolidated_locally() -> TestResult {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let provider = EnrichmentProvider::default();
        let (batch, report) = execute(&vault, &profile(8_000)?, &provider, &input(12))?;
        assert_eq!(report.mode, AiExecutionMode::MapReduce);
        assert_eq!(report.reduce_levels, 0, "consolidation locale, sans Reduce IA");
        let counts = provider.item_counts();
        assert!(counts.len() > 1, "plusieurs lots attendus : {counts:?}");
        assert_eq!(counts.iter().sum::<usize>(), 12, "chaque élément soumis une fois");
        assert_eq!(batch.items.len(), 12);
        let items = batch.into_digest_items(Some("user_instructions"));
        let ids = items.iter().map(|item| item.id.as_str()).collect::<HashSet<_>>();
        assert_eq!(ids.len(), 12, "identifiants définitifs uniques après consolidation");
        Ok(())
    }

    #[test]
    fn enrichment_linked_outside_its_lot_is_rejected() -> TestResult {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let provider =
            EnrichmentProvider { foreign_item: Some("item-404".to_owned()), ..Default::default() };
        let result = execute(&vault, &profile(200_000)?, &provider, &input(2));
        assert!(result.is_err(), "un rattachement hors lot doit être refusé");
        Ok(())
    }
}
