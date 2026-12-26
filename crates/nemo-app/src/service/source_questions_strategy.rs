//! Extraction des questions déjà présentes dans les sources, exécutée par
//! `nemo_ai::AiExecutionEngine`.
//!
//! La stratégie décrit seulement la sémantique : une requête multi-sources
//! (One-Shot) ou des lots d'extraits regroupés par le moteur selon le budget
//! réel du prompt (Map), chaque lot validé contre ses propres preuves avant
//! checkpoint, puis une consolidation locale sans appel IA. Le moteur choisit
//! le mode, regroupe ou subdivise les extraits, gère quotas, retries,
//! fallbacks, reprise et usage.

use super::strategy_error::ai_error;
use super::*;
use crate::ai_contracts::{
    SourceQuestionBatch, source_questions_schema, source_questions_system_prompt,
};
use crate::digest::segmentation::{overlap_start, split_point};
use nemo_ai::{
    AiCapability, AiError, AiOperationStrategy, AiPromptTemplate, AiReduction, AiStageContext,
    AiStageInput, AiStageResult, AiWorkItem,
};
use serde::Deserialize;
use std::collections::BTreeMap;

/// Type d'opération IA dans le registre `nemo-ai`.
pub(crate) const SOURCE_QUESTIONS_OPERATION_TYPE: &str = "digest_source_questions";
/// Version sémantique : prompt, schéma, règles de lots et de validation.
pub(crate) const SOURCE_QUESTIONS_SEMANTIC_VERSION: &str = "source-questions-v2+strategy-1";
/// Part maximale (en octets) de la première moitié reprise au début de la
/// seconde lors d'une subdivision, pour ne pas couper un énoncé en deux.
const OVERLAP_DIVISOR: usize = 4;

/// Topic approuvé que les questions extraites peuvent référencer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AuthorizedTopic {
    pub(crate) id: String,
    pub(crate) name: String,
}

/// Entrées sémantiques de l'extraction : tout ce qui influence les prompts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SourceQuestionsInput {
    pub(crate) session_id: String,
    pub(crate) session_title: String,
    pub(crate) authorized_topics: Vec<AuthorizedTopic>,
    pub(crate) chunks: Vec<DigestContextChunk>,
}

impl SourceQuestionsInput {
    pub(crate) fn to_value(&self) -> Result<serde_json::Value, AppError> {
        serde_json::to_value(self).map_err(|error| {
            CoreError::Persistence(format!("entrée des questions sources : {error}")).into()
        })
    }
}

/// Plage d'un extrait soumise au modèle ; `text` est la plage exacte, contexte
/// de continuité compris, et sert aussi de preuve citable pour les fichiers texte.
/// Partagée par les stratégies qui travaillent sur les extraits du paquet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ChunkSlice {
    pub(super) chunk_id: String,
    pub(super) start_byte: usize,
    pub(super) end_byte: usize,
    pub(super) text: String,
}

#[derive(Serialize)]
struct PromptChunk<'a> {
    chunk_id: &'a str,
    resource_id: &'a str,
    session_id: &'a str,
    source_title: &'a str,
    source_format: &'a str,
    source_revision_id: Option<&'a str>,
    page_number: Option<u32>,
    start_ms: Option<u64>,
    end_ms: Option<u64>,
    content: &'a str,
}

#[derive(Serialize)]
struct PromptContext<'a> {
    session_id: &'a str,
    session_title: &'a str,
    authorized_topics: &'a [AuthorizedTopic],
    chunks: Vec<PromptChunk<'a>>,
}

pub(crate) struct SourceQuestionsStrategy {
    input: SourceQuestionsInput,
    allowed_topic_ids: Vec<String>,
    temperature: f32,
}

impl SourceQuestionsStrategy {
    pub(crate) fn new(input: SourceQuestionsInput, temperature: f32) -> Self {
        let allowed_topic_ids =
            input.authorized_topics.iter().map(|topic| topic.id.clone()).collect();
        Self { input, allowed_topic_ids, temperature }
    }

    fn chunk(&self, chunk_id: &str) -> Result<&DigestContextChunk, AiError> {
        find_chunk(&self.input.chunks, chunk_id)
    }

    fn whole_chunk_items(&self) -> Vec<ChunkSlice> {
        whole_chunk_slices(&self.input.chunks)
    }

    fn template(&self, items: &[ChunkSlice]) -> Result<AiPromptTemplate, AiError> {
        let chunks = items
            .iter()
            .map(|item| {
                let chunk = self.chunk(&item.chunk_id)?;
                Ok(PromptChunk {
                    chunk_id: &chunk.chunk_id,
                    resource_id: &chunk.source_id,
                    session_id: &self.input.session_id,
                    source_title: &chunk.source_title,
                    source_format: &chunk.source_format,
                    source_revision_id: chunk.source_revision_id.as_deref(),
                    page_number: chunk.page_number,
                    start_ms: chunk.start_ms,
                    end_ms: chunk.end_ms,
                    content: &item.text,
                })
            })
            .collect::<Result<Vec<_>, AiError>>()?;
        let context = PromptContext {
            session_id: &self.input.session_id,
            session_title: &self.input.session_title,
            authorized_topics: &self.input.authorized_topics,
            chunks,
        };
        let user_prompt = serde_json::to_string_pretty(&context).map_err(|error| {
            AiError::Strategy(format!("sérialisation du contexte des questions : {error}"))
        })?;
        Ok(AiPromptTemplate {
            prompt_version: SOURCE_QUESTIONS_PROMPT_VERSION.to_owned(),
            system_prompt: source_questions_system_prompt().to_owned(),
            user_prompt,
            response_schema: source_questions_schema().map_err(ai_error)?,
            output_estimation_input: Some(
                items.iter().map(|item| item.text.as_str()).collect::<Vec<_>>().join("\n"),
            ),
            temperature: self.temperature,
        })
    }

    fn evidence_sources(&self, items: &[ChunkSlice]) -> Result<Vec<DigestEvidenceSource>, AiError> {
        slices_evidence_sources(&self.input.session_id, &self.input.chunks, items)
    }

    fn accept(
        &self,
        items: &[ChunkSlice],
        value: &serde_json::Value,
    ) -> Result<serde_json::Value, AiError> {
        let raw = serde_json::to_string(value).map_err(|error| {
            AiError::InvalidResult(format!("réponse des questions sources illisible : {error}"))
        })?;
        let batch = SourceQuestionBatch::parse_and_validate(
            &raw,
            &self.evidence_sources(items)?,
            &self.allowed_topic_ids,
        )
        .map_err(ai_error)?;
        serde_json::to_value(&batch).map_err(|error| {
            AiError::Strategy(format!("sérialisation des questions validées : {error}"))
        })
    }
}

impl AiOperationStrategy for SourceQuestionsStrategy {
    fn operation_type(&self) -> &'static str {
        SOURCE_QUESTIONS_OPERATION_TYPE
    }

    fn capability(&self) -> AiCapability {
        AiCapability::TextGeneration
    }

    fn semantic_version(&self) -> &'static str {
        SOURCE_QUESTIONS_SEMANTIC_VERSION
    }

    fn build_one_shot(&self, _input: &serde_json::Value) -> Result<AiPromptTemplate, AiError> {
        self.template(&self.whole_chunk_items())
    }

    fn map_items(&self, _input: &serde_json::Value) -> Result<Vec<AiWorkItem>, AiError> {
        self.whole_chunk_items()
            .into_iter()
            .map(|item| work_item(item.chunk_id.clone(), &item))
            .collect()
    }

    fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
        self.template(&item_payloads(items)?)
    }

    fn build_reduce(&self, _children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
        Err(AiError::Strategy(
            "les questions sources sont consolidées localement, sans Reduce IA".to_owned(),
        ))
    }

    fn reduction(&self) -> AiReduction {
        AiReduction::Local
    }

    /// Concatène les lots validés dans l'ordre des unités ; la déduplication
    /// par empreinte a lieu à la persistance.
    fn reduce_locally(&self, children: Vec<AiStageResult>) -> Result<serde_json::Value, AiError> {
        let mut questions = Vec::new();
        let mut dropped = Vec::new();
        for child in children {
            let batch = stage_batch(&child.value)?;
            questions.extend(batch.questions);
            dropped.extend(batch.dropped);
        }
        serde_json::to_value(SourceQuestionBatch {
            schema_version: crate::ai_contracts::SOURCE_QUESTIONS_SCHEMA_VERSION,
            questions,
            dropped,
        })
        .map_err(|error| AiError::Strategy(format!("consolidation des questions : {error}")))
    }

    fn finalize(&self, root: AiStageResult) -> Result<serde_json::Value, AiError> {
        let batch = stage_batch(&root.value)?;
        serde_json::to_value(batch)
            .map_err(|error| AiError::Strategy(format!("sérialisation des questions : {error}")))
    }

    /// Coupe l'extrait à la frontière sémantique la plus proche du milieu ; la
    /// seconde moitié reprend la fin de la première (au plus un quart) pour
    /// qu'un énoncé à cheval reste lisible dans l'une des deux.
    fn split_oversized_item(&self, item: &AiWorkItem) -> Result<Option<Vec<AiWorkItem>>, AiError> {
        split_chunk_slice(&self.input.chunks, item)
    }

    fn accept_stage_result(
        &self,
        context: &AiStageContext<'_>,
        value: serde_json::Value,
    ) -> Result<serde_json::Value, AiError> {
        match context.input {
            AiStageInput::OneShot(_) => self.accept(&self.whole_chunk_items(), &value),
            AiStageInput::Map(items) => self.accept(&item_payloads(items)?, &value),
            AiStageInput::Reduce(_) => Err(AiError::Strategy(
                "aucune étape Reduce IA n'est attendue pour les questions sources".to_owned(),
            )),
        }
    }
}

/// Extrait du paquet désigné par une unité.
pub(super) fn find_chunk<'a>(
    chunks: &'a [DigestContextChunk],
    chunk_id: &str,
) -> Result<&'a DigestContextChunk, AiError> {
    chunks.iter().find(|chunk| chunk.chunk_id == chunk_id).ok_or_else(|| {
        AiError::Strategy(format!("extrait `{chunk_id}` absent de l'entrée de l'opération"))
    })
}

/// Extraits non vides du paquet, entiers.
pub(super) fn whole_chunk_slices(chunks: &[DigestContextChunk]) -> Vec<ChunkSlice> {
    chunks
        .iter()
        .filter(|chunk| !chunk.content.trim().is_empty())
        .map(|chunk| ChunkSlice {
            chunk_id: chunk.chunk_id.clone(),
            start_byte: 0,
            end_byte: chunk.content.len(),
            text: chunk.content.clone(),
        })
        .collect()
}

/// Bornes de provenance des extraits soumis, fusionnées par ressource.
pub(super) fn slices_evidence_sources(
    session_id: &str,
    chunks: &[DigestContextChunk],
    items: &[ChunkSlice],
) -> Result<Vec<DigestEvidenceSource>, AiError> {
    let mut by_resource = BTreeMap::<String, DigestEvidenceSource>::new();
    for item in items {
        let chunk = find_chunk(chunks, &item.chunk_id)?;
        let source = chunk_evidence_source(session_id, chunk, &item.text)?;
        match by_resource.get_mut(&source.resource_id) {
            None => {
                by_resource.insert(source.resource_id.clone(), source);
            }
            Some(existing) => {
                for page in source.page_numbers {
                    if !existing.page_numbers.contains(&page) {
                        existing.page_numbers.push(page);
                    }
                }
                for range in source.time_ranges {
                    if !existing.time_ranges.contains(&range) {
                        existing.time_ranges.push(range);
                    }
                }
                existing.text_chunks.extend(source.text_chunks);
                existing.allow_resource_only |= source.allow_resource_only;
            }
        }
    }
    Ok(by_resource.into_values().collect())
}

/// Coupe l'extrait à la frontière sémantique la plus proche du milieu ; la
/// seconde moitié reprend la fin de la première (au plus un quart) pour
/// qu'un énoncé à cheval reste lisible dans l'une des deux.
pub(super) fn split_chunk_slice(
    chunks: &[DigestContextChunk],
    item: &AiWorkItem,
) -> Result<Option<Vec<AiWorkItem>>, AiError> {
    let payload = item_payload(item)?;
    let chunk = find_chunk(chunks, &payload.chunk_id)?;
    let Some((split, _)) = split_point(&payload.text) else {
        return Ok(None);
    };
    let first_end = payload
        .start_byte
        .checked_add(split)
        .ok_or_else(|| AiError::Strategy("décalage de découpe hors limites".to_owned()))?;
    let first_text = slice(chunk, payload.start_byte, first_end)?;
    let second_start = overlap_start(first_text, first_text.len() / OVERLAP_DIVISOR)
        .filter(|start| *start > 0)
        .map_or(first_end, |start| payload.start_byte.saturating_add(start));
    let pieces = [(payload.start_byte, first_end), (second_start, payload.end_byte)]
        .into_iter()
        .map(|(start, end)| {
            let piece = ChunkSlice {
                chunk_id: payload.chunk_id.clone(),
                start_byte: start,
                end_byte: end,
                text: slice(chunk, start, end)?.to_owned(),
            };
            work_item(format!("{}@{start}-{end}", payload.chunk_id), &piece)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(pieces))
}

/// Bornes de provenance d'un extrait : page, intervalle ou citation exacte.
pub(super) fn chunk_evidence_source(
    session_id: &str,
    chunk: &DigestContextChunk,
    content: &str,
) -> Result<DigestEvidenceSource, AiError> {
    let mut source = DigestEvidenceSource {
        resource_id: chunk.source_id.clone(),
        session_id: Some(session_id.to_owned()),
        page_numbers: Vec::new(),
        time_ranges: Vec::new(),
        text_chunks: Vec::new(),
        allow_resource_only: false,
    };
    match chunk.source_format.as_str() {
        "pdf_page" => {
            let page = chunk.page_number.ok_or_else(|| {
                AiError::Strategy("page absente d'un extrait PDF du paquet".to_owned())
            })?;
            source.page_numbers.push(page);
        }
        "approved_transcript" => {
            let (Some(start_ms), Some(end_ms)) = (chunk.start_ms, chunk.end_ms) else {
                return Err(AiError::Strategy(
                    "intervalle absent d'un extrait de transcription du paquet".to_owned(),
                ));
            };
            source.time_ranges.push(DigestTimeRange { start_ms, end_ms });
        }
        "text_file" => {
            source.text_chunks.push(content.to_owned());
            source.allow_resource_only = true;
        }
        other => {
            return Err(AiError::Strategy(format!(
                "format de source non pris en charge pour les preuves : {other}"
            )));
        }
    }
    Ok(source)
}

fn slice(chunk: &DigestContextChunk, start: usize, end: usize) -> Result<&str, AiError> {
    chunk.content.get(start..end).ok_or_else(|| {
        AiError::Strategy(format!("plage invalide dans l'extrait `{}`", chunk.chunk_id))
    })
}

pub(super) fn work_item(id: String, item: &ChunkSlice) -> Result<AiWorkItem, AiError> {
    let payload = serde_json::to_value(item).map_err(|error| {
        AiError::Strategy(format!("sérialisation d'un extrait à questionner : {error}"))
    })?;
    Ok(AiWorkItem { id, payload, provenance: serde_json::Value::Null })
}

pub(super) fn item_payload(item: &AiWorkItem) -> Result<ChunkSlice, AiError> {
    ChunkSlice::deserialize(&item.payload).map_err(|error| {
        AiError::Strategy(format!("unité de questions `{}` illisible : {error}", item.id))
    })
}

pub(super) fn item_payloads(items: &[AiWorkItem]) -> Result<Vec<ChunkSlice>, AiError> {
    items.iter().map(item_payload).collect()
}

fn stage_batch(value: &serde_json::Value) -> Result<SourceQuestionBatch, AiError> {
    SourceQuestionBatch::deserialize(value).map_err(|error| {
        AiError::Strategy(format!("lot de questions checkpointé illisible : {error}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nemo_ai::{
        AiExecutionEngine, AiExecutionMode, AiExecutionRequest, AiRunOptions, LlmError,
        NoopAiEventSink, ProviderCapabilities, ProviderKind, StructuredRequest, StructuredResponse,
    };
    use std::sync::Mutex;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const SESSION_ID: &str = "0193a8f2-0000-7000-8000-000000000001";
    const PDF_ID: &str = "0193a8f2-0000-7000-8000-0000000000a1";
    const TEXT_ID: &str = "0193a8f2-0000-7000-8000-0000000000b2";

    fn chunk(
        chunk_id: &str,
        source_id: &str,
        page: Option<u32>,
        content: String,
    ) -> DigestContextChunk {
        let format = if page.is_some() { "pdf_page" } else { "text_file" };
        DigestContextChunk {
            chunk_id: chunk_id.to_owned(),
            source_id: source_id.to_owned(),
            source_kind: "professor_material".to_owned(),
            source_title: "Support".to_owned(),
            source_media_kind: if page.is_some() { "pdf" } else { "text" }.to_owned(),
            source_format: format.to_owned(),
            source_revision_id: None,
            page_number: page,
            start_ms: None,
            end_ms: None,
            content,
            compaction: None,
        }
    }

    fn input(chunks: Vec<DigestContextChunk>) -> SourceQuestionsInput {
        SourceQuestionsInput {
            session_id: SESSION_ID.to_owned(),
            session_title: "Analyse".to_owned(),
            authorized_topics: Vec::new(),
            chunks,
        }
    }

    fn exercise_page(index: usize) -> String {
        format!(
            "Exercice {index}. Calculer la dérivée de f(x) = x^{index}. {}\n\n",
            "Le cours rappelle les règles de dérivation usuelles. ".repeat(30)
        )
    }

    fn profile(context_tokens: u32) -> Result<ProviderProfile, Box<dyn std::error::Error>> {
        let mut profile = ProviderProfile::new(
            "questions-test".to_owned(),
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

    /// Fournisseur déterministe : une question par extrait soumis, citant sa
    /// ressource (page ou citation exacte). `foreign_resource` simule une
    /// preuve hors du lot.
    #[derive(Default)]
    struct QuestionsProvider {
        requests: Mutex<Vec<usize>>,
        foreign_resource: Option<String>,
    }

    impl QuestionsProvider {
        fn chunk_counts(&self) -> Vec<usize> {
            self.requests.lock().map(|requests| requests.clone()).unwrap_or_default()
        }
    }

    impl nemo_ai::LlmProvider for QuestionsProvider {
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
            let chunks = context["chunks"].as_array().cloned().unwrap_or_default();
            if let Ok(mut requests) = self.requests.lock() {
                requests.push(chunks.len());
            }
            let questions = chunks
                .iter()
                .map(|chunk| {
                    let content = chunk["content"].as_str().unwrap_or_default();
                    let resource = self
                        .foreign_resource
                        .clone()
                        .unwrap_or_else(|| chunk["resource_id"].as_str().unwrap_or_default().to_owned());
                    let mut evidence = serde_json::json!({
                        "resource_id": resource,
                        "session_id": SESSION_ID,
                    });
                    if chunk["page_number"].is_null() {
                        evidence["quote_or_excerpt"] =
                            serde_json::json!(content.chars().take(30).collect::<String>());
                    } else {
                        evidence["page_number"] = chunk["page_number"].clone();
                    }
                    serde_json::json!({
                        "question_type": "open_question",
                        "prompt": format!("Question de {}", chunk["chunk_id"].as_str().unwrap_or_default()),
                        "options": [],
                        "answer_status": "not_in_source",
                        "expected_answer": null,
                        "explanation": null,
                        "topic_ids": [],
                        "evidence": [evidence]
                    })
                })
                .collect::<Vec<_>>();
            Ok(StructuredResponse {
                provider_id: self.id().to_owned(),
                provider_profile_id: None,
                model: request.model.clone(),
                output_text: serde_json::json!({"schema_version": 1, "questions": questions})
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
        provider: &QuestionsProvider,
        input: &SourceQuestionsInput,
    ) -> Result<(SourceQuestionBatch, nemo_ai::AiExecutionReport), AiError> {
        let strategy = SourceQuestionsStrategy::new(input.clone(), 0.0);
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
    fn small_sources_are_extracted_in_one_multi_source_request() -> TestResult {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let chunks = vec![
            chunk("pdf-1", PDF_ID, Some(1), exercise_page(1)),
            chunk("pdf-2", PDF_ID, Some(2), exercise_page(2)),
            chunk("text-1", TEXT_ID, None, exercise_page(3)),
        ];
        let provider = QuestionsProvider::default();
        let (batch, report) = execute(&vault, &profile(200_000)?, &provider, &input(chunks))?;
        assert_eq!(report.mode, AiExecutionMode::OneShot);
        assert_eq!(provider.chunk_counts(), vec![3], "une seule requête multi-sources");
        assert_eq!(batch.questions.len(), 3);
        Ok(())
    }

    #[test]
    fn large_sources_are_packed_into_validated_batches_and_consolidated_locally() -> TestResult {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let chunks = (1..=12)
            .map(|page| {
                chunk(&format!("pdf-{page}"), PDF_ID, Some(page), exercise_page(page as usize))
            })
            .collect::<Vec<_>>();
        let provider = QuestionsProvider::default();
        let (batch, report) = execute(&vault, &profile(8_000)?, &provider, &input(chunks))?;
        assert_eq!(report.mode, AiExecutionMode::MapReduce);
        assert_eq!(report.reduce_levels, 0, "consolidation locale, sans Reduce IA");
        let counts = provider.chunk_counts();
        assert!(counts.len() > 1 && counts.len() < 12, "lots multi-extraits attendus : {counts:?}");
        assert!(counts.iter().any(|count| *count > 1), "lots multi-extraits attendus : {counts:?}");
        assert_eq!(batch.questions.len(), 12);
        Ok(())
    }

    #[test]
    fn an_oversized_extract_is_split_with_a_bounded_overlap() -> TestResult {
        let strategy = SourceQuestionsStrategy::new(
            input(vec![chunk("text-1", TEXT_ID, None, (1..=8).map(exercise_page).collect())]),
            0.0,
        );
        let items = strategy.map_items(&serde_json::Value::Null)?;
        let [item] = items.as_slice() else {
            return Err("un seul élément attendu".into());
        };
        let pieces = strategy.split_oversized_item(item)?.ok_or("subdivision attendue")?;
        let [first, second] = pieces.as_slice() else {
            return Err("deux moitiés attendues".into());
        };
        let (first, second) = (item_payload(first)?, item_payload(second)?);
        let whole = item_payload(item)?;
        assert_eq!(first.start_byte, 0);
        assert_eq!(second.end_byte, whole.end_byte);
        assert!(second.start_byte < first.end_byte, "la seconde moitié reprend un contexte");
        assert!(first.end_byte - second.start_byte <= first.text.len() / OVERLAP_DIVISOR);
        assert!(first.text.len() < whole.text.len() && second.text.len() < whole.text.len());
        Ok(())
    }

    #[test]
    fn evidence_outside_the_batch_is_refused_before_checkpoint() -> TestResult {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let provider = QuestionsProvider {
            foreign_resource: Some("0193a8f2-0000-7000-8000-0000000000ff".to_owned()),
            ..QuestionsProvider::default()
        };
        let result = execute(
            &vault,
            &profile(200_000)?,
            &provider,
            &input(vec![chunk("pdf-1", PDF_ID, Some(1), exercise_page(1))]),
        );
        // La question aux preuves étrangères est écartée avant le checkpoint : rien de ce qui
        // est conservé n'échappe à la vérification, et le reste de l'extraction n'échoue pas.
        let (batch, _) = result?;
        assert!(batch.questions.is_empty(), "{batch:?}");
        Ok(())
    }
}
