use std::path::PathBuf;

use super::{
    DIGEST_PROMPT_VERSION, DigestContextChunk, DigestPreparedPacket, NemoApp,
    build_digest_user_prompt_with_instructions, digest_evidence_sources, digest_run_options_match,
    read_regular_file_limited, resolve_digest_chunk_evidence, split_context_text,
    split_transcription_context, validate_digest_topics,
};
use chrono::{NaiveDate, Utc};
use nemo_core::TranscriptionSegment;
use nemo_domain::{
    JobState, QuestionAnswerStatus, QuestionOrigin, QuestionState, QuestionType,
    ReviewIterationState, RunValidationState, TopicSuggestionState,
};
use nemo_llm::{
    DigestDraft, DigestImportance, DigestItem, DigestItemKind, DigestItemPresentation,
    DigestPurpose, DigestReviewState, LlmError, LlmProvider, ProviderCapabilities, ProviderKind,
    ProviderProfile, StructuredRequest, StructuredResponse, TokenUsage,
};
use nemo_vault::Vault;
use sha2::Digest;

#[test]
fn digest_resume_ignores_only_transient_route_availability() {
    let expected = serde_json::json!({
        "model": "gemini-3.5-flash-lite",
        "input_budget_tokens": 1_038_336,
        "provider_routing_signature": concat!(
            "[[{\"id\":\"gemini35-flash-lite\",\"model\":\"gemini-3.5-flash-lite\"},true],",
            "[{\"id\":\"gemini31-flash-lite\",\"model\":\"gemini-3.1-flash-lite\"},true]]"
        )
    });
    let availability_changed = serde_json::json!({
        "model": "gemini-3.5-flash-lite",
        "input_budget_tokens": 1_038_336,
        "provider_routing_signature": concat!(
            "[{\"id\":\"gemini35-flash-lite\",\"model\":\"gemini-3.5-flash-lite\"},",
            "{\"id\":\"gemini31-flash-lite\",\"model\":\"gemini-3.1-flash-lite\"}]"
        )
    });
    assert!(digest_run_options_match(&availability_changed, &expected));

    let increased_output_budget = serde_json::json!({
        "model": "gemini-3.5-flash-lite",
        "generation_mode": "map_reduce",
        "max_output_tokens": 8192,
        "input_budget_tokens": 1_030_240,
        "provider_routing_signature": concat!(
            "[[{\"id\":\"gemini35-flash-lite\",\"model\":\"gemini-3.5-flash-lite\"},true],",
            "[{\"id\":\"gemini31-flash-lite\",\"model\":\"gemini-3.1-flash-lite\"},true]]"
        )
    });
    let previous_budget = serde_json::json!({
        "model": "gemini-3.5-flash-lite",
        "generation_mode": "map_reduce",
        "max_output_tokens": 4096,
        "input_budget_tokens": 1_034_336,
        "provider_routing_signature": concat!(
            "[[{\"id\":\"gemini35-flash-lite\",\"model\":\"gemini-3.5-flash-lite\"},true],",
            "[{\"id\":\"gemini31-flash-lite\",\"model\":\"gemini-3.1-flash-lite\"},true]]"
        )
    });
    assert!(digest_run_options_match(&increased_output_budget, &previous_budget));

    let changed_profile = serde_json::json!({
        "model": "gemini-3.5-flash-lite",
        "input_budget_tokens": 1_038_336,
        "provider_routing_signature": concat!(
            "[[{\"id\":\"gemini35-flash-lite\",\"model\":\"gemini-3.5-flash-lite-v2\"},true],",
            "[{\"id\":\"gemini31-flash-lite\",\"model\":\"gemini-3.1-flash-lite\"},true]]"
        )
    });
    assert!(!digest_run_options_match(&changed_profile, &expected));

    let changed_plan = serde_json::json!({
        "model": "gemini-3.5-flash-lite",
        "input_budget_tokens": 512_000,
        "provider_routing_signature": concat!(
            "[[{\"id\":\"gemini35-flash-lite\",\"model\":\"gemini-3.5-flash-lite\"},false],",
            "[{\"id\":\"gemini31-flash-lite\",\"model\":\"gemini-3.1-flash-lite\"},true]]"
        )
    });
    assert!(!digest_run_options_match(&changed_plan, &expected));
}

#[test]
fn digest_force_extends_an_exhausted_job_by_one_attempt_without_rewriting_runs()
-> Result<(), Box<dyn std::error::Error>> {
    use nemo_domain::{
        ProcessingFailure, ProcessingJob, ProcessingJobType, ProcessingTarget, RunMetadata,
    };

    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Digest force resume", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let job = ProcessingJob::with_max_attempts(
        ProcessingTarget::Session(session.id),
        ProcessingJobType::Digest,
        1,
    )?;
    app.repository.create_processing_job(&job)?;

    let mut running_job = job.clone();
    let metadata = RunMetadata::new(
        "llm:test",
        None,
        Some("test-model".to_owned()),
        serde_json::json!({"generation_mode": "map_reduce"}),
        Some("digest-map-reduce-test-v1".to_owned()),
        "manifests/digest-packet.json",
        Some("digest-v2".to_owned()),
    )?;
    let run = running_job.start_attempt(metadata)?;
    app.repository.start_processing_attempt(&running_job, &run)?;

    let failure = ProcessingFailure::new("test_failure", "échec simulé")?;
    let mut failed_job = app
        .repository
        .get_processing_job(job.id)?
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "job de test absent"))?;
    failed_job.mark_failed(failure.clone())?;
    let mut failed_run =
        app.repository.list_processing_runs(job.id)?.into_iter().next().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "run de test absent")
        })?;
    failed_run.mark_failed(failure)?;
    app.repository.persist_processing_job(&failed_job, JobState::Running, Some(&failed_run))?;

    let extended_to = app.extend_digest_job_attempt_limit(&job.id.short_ref())?;
    assert_eq!(extended_to, 2);
    let persisted = app
        .repository
        .get_processing_job(job.id)?
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "job étendu absent"))?;
    assert_eq!(persisted.max_attempts, 2);
    assert_eq!(persisted.attempt_count, 1);
    let runs = app.repository.list_processing_runs(job.id)?;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].state, nemo_domain::ProcessingRunState::Failed);

    assert!(app.extend_digest_job_attempt_limit(&job.id.short_ref()).is_err());
    Ok(())
}

struct StaticDigestProvider {
    output: String,
}

fn adapt_legacy_digest_fixture(output: &str, request: &StructuredRequest) -> String {
    if request.prompt_version != DIGEST_PROMPT_VERSION {
        return output.to_owned();
    }
    let Some(context_json) = request
        .user_prompt
        .split_once("CONTEXTE_JSON\n")
        .and_then(|(_, rest)| rest.split_once("\nFIN_CONTEXTE_JSON"))
        .map(|(context, _)| context)
    else {
        return output.to_owned();
    };
    let (Ok(context), Ok(mut response)) = (
        serde_json::from_str::<serde_json::Value>(context_json),
        serde_json::from_str::<serde_json::Value>(output),
    ) else {
        return output.to_owned();
    };
    let payload = if response.get("outcome").and_then(serde_json::Value::as_str) == Some("success")
    {
        response.get_mut("result")
    } else {
        Some(&mut response)
    };
    let Some(items) =
        payload.and_then(|value| value.get_mut("items")).and_then(serde_json::Value::as_array_mut)
    else {
        return output.to_owned();
    };
    let Some(chunks) = context.get("chunks").and_then(serde_json::Value::as_array) else {
        return output.to_owned();
    };

    for item in items {
        let Some(evidence) = item.get_mut("evidence").and_then(serde_json::Value::as_array_mut)
        else {
            continue;
        };
        for proof in evidence {
            let Some(fields) = proof.as_object_mut() else {
                continue;
            };
            if fields.contains_key("chunk_id") {
                continue;
            }
            let Some(resource_id) = fields.get("resource_id").and_then(serde_json::Value::as_str)
            else {
                continue;
            };
            let chunk = chunks.iter().find(|chunk| {
                if chunk["resource_id"].as_str() != Some(resource_id) {
                    return false;
                }
                if let Some(page) = fields.get("page_number").and_then(serde_json::Value::as_u64)
                    && chunk["page_number"].as_u64() != Some(page)
                {
                    return false;
                }
                if let (Some(start), Some(end)) = (
                    fields.get("start_ms").and_then(serde_json::Value::as_u64),
                    fields.get("end_ms").and_then(serde_json::Value::as_u64),
                ) && (chunk["start_ms"].as_u64().is_none_or(|value| value > start)
                    || chunk["end_ms"].as_u64().is_none_or(|value| value < end))
                {
                    return false;
                }
                if let Some(quote) =
                    fields.get("quote_or_excerpt").and_then(serde_json::Value::as_str)
                    && !chunk["content"].as_str().is_some_and(|content| content.contains(quote))
                {
                    return false;
                }
                true
            });
            let Some(chunk_id) = chunk.and_then(|chunk| chunk["chunk_id"].as_str()) else {
                continue;
            };
            fields.insert("chunk_id".to_owned(), serde_json::Value::String(chunk_id.to_owned()));
            for key in ["resource_id", "session_id", "page_number", "start_ms", "end_ms"] {
                fields.remove(key);
            }
        }
    }
    serde_json::to_string(&response).unwrap_or_else(|_| output.to_owned())
}

impl LlmProvider for StaticDigestProvider {
    fn id(&self) -> &'static str {
        "openai-compatible"
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            structured_json: true,
            json_schema: false,
            streaming: false,
            max_context_tokens: Some(32_768),
        }
    }

    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        Ok(StructuredResponse {
            provider_id: self.id().to_owned(),
            provider_profile_id: None,
            model: request.model.clone(),
            output_text: if request.prompt_version == "source-questions-v2" {
                r#"{"schema_version":1,"questions":[]}"#.to_owned()
            } else {
                adapt_legacy_digest_fixture(&self.output, request)
            },
            raw_response: Some(serde_json::json!({"mock": true}).to_string()),
            usage: Some(TokenUsage {
                input_tokens: Some(100),
                output_tokens: Some(50),
                total_tokens: Some(150),
                reasoning_tokens: None,
            }),
            finish_reason: Some("stop".to_owned()),
        })
    }
}

#[test]
fn one_shot_resolves_audio_chunk_references_instead_of_trusting_model_timestamps()
-> Result<(), Box<dyn std::error::Error>> {
    let packet = DigestPreparedPacket {
        schema_version: 2,
        packet_id: "audio-proof-packet".to_owned(),
        session_id: "session-audio-proof".to_owned(),
        session_title: "Cours audio".to_owned(),
        created_at: Utc::now().to_rfc3339(),
        chunks: vec![DigestContextChunk {
            chunk_id: "audio-segment-1".to_owned(),
            source_id: "audio-resource".to_owned(),
            source_kind: "professor_lecture".to_owned(),
            source_title: "Cours enregistré".to_owned(),
            source_media_kind: "audio".to_owned(),
            source_format: "approved_transcript".to_owned(),
            source_revision_id: Some("approved-revision-1".to_owned()),
            page_number: None,
            start_ms: Some(12_000),
            end_ms: Some(18_500),
            content: "Le modèle client envoie une requête au serveur.".to_owned(),
        }],
        lexicon_terms: Vec::new(),
        omitted_materials: Vec::new(),
        status: "prepared_for_ai_generation".to_owned(),
    };
    let prompt = build_digest_user_prompt_with_instructions(
        &packet,
        crate::DigestDetailLevel::Detailed,
        None,
    )?;
    let prompt_context = prompt
        .split_once("CONTEXTE_JSON\n")
        .and_then(|(_, rest)| rest.split_once("\nFIN_CONTEXTE_JSON"))
        .map(|(context, _)| context)
        .ok_or_else(|| std::io::Error::other("contexte du prompt digest absent"))?;
    let prompt_context: serde_json::Value = serde_json::from_str(prompt_context)?;
    assert_eq!(prompt_context["chunks"][0]["chunk_id"], "audio-segment-1");
    assert!(prompt_context["chunks"][0].get("start_ms").is_none());
    assert!(prompt_context["chunks"][0].get("end_ms").is_none());

    let output = serde_json::json!({
        "schema_version": 1,
        "outcome": "success",
        "result": {
            "schema_version": 3,
            "items": [{
                "id": "client-server",
                "kind": "definition",
                "subtype": null,
                "content": "Le modèle client envoie une requête au serveur.",
                "review_state": "needs_review",
                "topic_ids": [],
                "evidence": [{"chunk_id": "audio-segment-1"}],
                "latex": null,
                "explanation": null,
                "purposes": ["understand"],
                "importance": "important",
                "presentation": {"compact": null, "detailed": null},
                "origin": {
                    "type": "source_extracted",
                    "derived_from_item_ids": [],
                    "instruction_ref": null
                }
            }]
        },
        "issue": null
    })
    .to_string();
    let resolved = resolve_digest_chunk_evidence(&output, &packet)?;
    let evidence_sources = digest_evidence_sources(&packet)?;
    let draft = DigestDraft::parse_and_validate(&resolved, &evidence_sources)?;
    assert_eq!(draft.items[0].evidence[0].resource_id, "audio-resource");
    assert_eq!(draft.items[0].evidence[0].start_ms, Some(12_000));
    assert_eq!(draft.items[0].evidence[0].end_ms, Some(18_500));
    assert_eq!(draft.items[0].evidence[0].session_id.as_deref(), Some("session-audio-proof"));

    let invalid = output.replace("audio-segment-1", "unknown-segment");
    assert!(resolve_digest_chunk_evidence(&invalid, &packet).is_err());
    Ok(())
}

struct SourceQuestionDigestProvider {
    digest_output: String,
    fail_enrichment: bool,
}

impl LlmProvider for SourceQuestionDigestProvider {
    fn id(&self) -> &'static str {
        "openai-compatible"
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            structured_json: true,
            json_schema: false,
            streaming: false,
            max_context_tokens: Some(32_768),
        }
    }

    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        if self.fail_enrichment && request.prompt_version == "digest-enrich-v2" {
            return Err(LlmError::InvalidResponse(
                "enrichissement refusé par le fournisseur de test".to_owned(),
            ));
        }
        let output_text = if request.prompt_version == "digest-enrich-v2" {
            let context: serde_json::Value =
                serde_json::from_str(&request.user_prompt).map_err(|error| {
                    LlmError::InvalidRequest(format!(
                        "contexte d'enrichissement invalide : {error}"
                    ))
                })?;
            let source_id = context["source_items"][0]["id"].clone();
            serde_json::json!({
                "schema_version": 1,
                "items": [{
                    "id": "external-analogy",
                    "kind": "analogy",
                    "subtype": null,
                    "content": "Une analogie complémentaire générée.",
                    "topic_ids": [],
                    "derived_from_item_ids": [source_id],
                    "instruction_ref": "user_instructions",
                    "latex": null,
                    "explanation": null,
                    "purposes": ["understand"],
                    "importance": "supplementary",
                    "presentation": {"compact": "Analogie.", "detailed": null}
                }]
            })
            .to_string()
        } else if request.prompt_version == "source-questions-v2" {
            let context: serde_json::Value =
                serde_json::from_str(&request.user_prompt).map_err(|error| {
                    LlmError::InvalidRequest(format!("contexte source invalide : {error}"))
                })?;
            serde_json::json!({
                "schema_version": 1,
                "questions": [{
                    "question_type": "open_question",
                    "prompt": "Que faut-il calculer ?",
                    "options": [],
                    "answer_status": "not_in_source",
                    "expected_answer": null,
                    "explanation": null,
                    "topic_ids": [],
                    "evidence": [{
                        "resource_id": context["chunk"]["resource_id"],
                        "session_id": context["session_id"],
                        "quote_or_excerpt": "QUESTION: Que faut-il calculer ?"
                    }]
                }]
            })
            .to_string()
        } else {
            adapt_legacy_digest_fixture(&self.digest_output, request)
        };
        Ok(StructuredResponse {
            provider_id: self.id().to_owned(),
            provider_profile_id: None,
            model: request.model.clone(),
            output_text,
            raw_response: Some(serde_json::json!({"mock": true}).to_string()),
            usage: Some(TokenUsage {
                input_tokens: Some(100),
                output_tokens: Some(80),
                total_tokens: Some(180),
                reasoning_tokens: None,
            }),
            finish_reason: Some("stop".to_owned()),
        })
    }
}

struct MapReduceDigestProvider {
    prompt_versions: std::sync::Mutex<Vec<String>>,
    max_context_tokens: u32,
}

impl LlmProvider for MapReduceDigestProvider {
    fn id(&self) -> &'static str {
        "openai-compatible"
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            structured_json: true,
            json_schema: false,
            streaming: false,
            max_context_tokens: Some(self.max_context_tokens),
        }
    }

    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        self.prompt_versions
            .lock()
            .map_err(|_| LlmError::Provider("compteur de tests empoisonné".to_owned()))?
            .push(request.prompt_version.clone());
        let payload: serde_json::Value =
            serde_json::from_str(&request.user_prompt).map_err(|error| {
                LlmError::InvalidRequest(format!("prompt de test invalide : {error}"))
            })?;
        let output = match request.prompt_version.as_str() {
            "source-questions-v2" => r#"{"schema_version":1,"questions":[]}"#.to_owned(),
            "digest-map-fragment-v4" => {
                let work_unit = &payload["work_unit"];
                let chunks = payload["input_chunks"].as_array().ok_or_else(|| {
                    LlmError::InvalidRequest("chunks Map absents du prompt de test".to_owned())
                })?;
                let chunk = chunks.first().ok_or_else(|| {
                    LlmError::InvalidRequest("aucun chunk Map dans le prompt de test".to_owned())
                })?;
                let segment = chunk["segments"]
                    .as_array()
                    .and_then(|segments| segments.first())
                    .ok_or_else(|| {
                        LlmError::InvalidRequest(
                            "aucun segment Map dans le prompt de test".to_owned(),
                        )
                    })?;
                let source_text = segment["text"].as_str().ok_or_else(|| {
                    LlmError::InvalidRequest("texte du segment Map absent".to_owned())
                })?;
                let quote = source_text.chars().take(48).collect::<String>();
                serde_json::json!({
                    "schema_version": 2,
                    "fragment_id": work_unit["expected_fragment_id"],
                    "work_unit_id": work_unit["work_unit_id"],
                    "input_chunk_ids": work_unit["expected_input_chunk_ids"],
                    "items": [{
                        "id": "map-summary",
                        "kind": "summary",
                        "subtype": null,
                        "content": "Synthèse partielle issue d'une unité Map.",
                        "topic_ids": [],
                        "evidence": [{
                            "chunk_id": chunk["chunk_id"],
                            "quote_or_excerpt": quote
                        }],
                        "purposes": ["understand"],
                        "importance": "important",
                        "presentation": {
                            "compact": "Principe résumé.",
                            "detailed": "Synthèse partielle fidèle aux segments fournis."
                        },
                        "origin": {
                            "type": "source_extracted",
                            "derived_from_item_ids": [],
                            "instruction_ref": null
                        }
                    }]
                })
                .to_string()
            }
            "digest-reduce-fragment-v4" => {
                let reduce_unit = &payload["reduce_unit"];
                let fragments = payload["fragments"].as_array().ok_or_else(|| {
                    LlmError::InvalidRequest(
                        "fragments Reduce absents du prompt de test".to_owned(),
                    )
                })?;
                let mut item = fragments
                    .iter()
                    .filter_map(|fragment| fragment["items"].as_array())
                    .find_map(|items| items.first().cloned())
                    .ok_or_else(|| {
                        LlmError::InvalidRequest("aucun élément enfant Reduce".to_owned())
                    })?;
                item["id"] = serde_json::json!(format!(
                    "reduced-{}",
                    reduce_unit["work_unit_id"].as_str().unwrap_or("unit")
                ));
                serde_json::json!({
                    "schema_version": 2,
                    "fragment_id": reduce_unit["fragment_id"],
                    "work_unit_id": reduce_unit["work_unit_id"],
                    "input_chunk_ids": reduce_unit["expected_input_chunk_ids"],
                    "items": [item]
                })
                .to_string()
            }
            other => {
                return Err(LlmError::InvalidRequest(format!(
                    "version de prompt inattendue dans le test d'intégration : {other}"
                )));
            }
        };
        Ok(StructuredResponse {
            provider_id: self.id().to_owned(),
            provider_profile_id: None,
            model: request.model.clone(),
            output_text: output,
            raw_response: Some(serde_json::json!({"mock": true}).to_string()),
            usage: Some(TokenUsage {
                input_tokens: Some(100),
                output_tokens: Some(50),
                total_tokens: Some(150),
                reasoning_tokens: None,
            }),
            finish_reason: Some("stop".to_owned()),
        })
    }
}

/// Fournisseur déterministe qui conserve toutes les preuves pendant Reduce.
/// Il peut aussi injecter un seul échec Map à un numéro d'appel choisi.
struct PipelineCoverageDigestProvider {
    map_call_count: std::sync::atomic::AtomicUsize,
    fail_map_call: Option<usize>,
    failed_once: std::sync::atomic::AtomicBool,
    invalid_map_evidence_call: Option<usize>,
    invalid_map_evidence_once: std::sync::atomic::AtomicBool,
    reduce_call_count: std::sync::atomic::AtomicUsize,
    invalid_reduce_evidence_call: Option<usize>,
    invalid_reduce_evidence_once: std::sync::atomic::AtomicBool,
    map_work_unit_ids: std::sync::Mutex<Vec<String>>,
    map_source_formats: std::sync::Mutex<Vec<String>>,
    reduce_work_unit_ids: std::sync::Mutex<Vec<String>>,
}

impl PipelineCoverageDigestProvider {
    fn new(fail_map_call: Option<usize>) -> Self {
        Self {
            map_call_count: std::sync::atomic::AtomicUsize::new(0),
            fail_map_call,
            failed_once: std::sync::atomic::AtomicBool::new(false),
            invalid_map_evidence_call: None,
            invalid_map_evidence_once: std::sync::atomic::AtomicBool::new(false),
            reduce_call_count: std::sync::atomic::AtomicUsize::new(0),
            invalid_reduce_evidence_call: None,
            invalid_reduce_evidence_once: std::sync::atomic::AtomicBool::new(false),
            map_work_unit_ids: std::sync::Mutex::new(Vec::new()),
            map_source_formats: std::sync::Mutex::new(Vec::new()),
            reduce_work_unit_ids: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn with_invalid_map_evidence_call(mut self, call: usize) -> Self {
        self.invalid_map_evidence_call = Some(call);
        self
    }

    fn with_invalid_reduce_evidence_call(mut self, call: usize) -> Self {
        self.invalid_reduce_evidence_call = Some(call);
        self
    }

    fn response(&self, request: &StructuredRequest, output: String) -> StructuredResponse {
        StructuredResponse {
            provider_id: self.id().to_owned(),
            provider_profile_id: None,
            model: request.model.clone(),
            output_text: output,
            raw_response: Some(serde_json::json!({"mock": true}).to_string()),
            usage: Some(TokenUsage {
                input_tokens: Some(100),
                output_tokens: Some(50),
                total_tokens: Some(150),
                reasoning_tokens: None,
            }),
            finish_reason: Some("stop".to_owned()),
        }
    }
}

impl LlmProvider for PipelineCoverageDigestProvider {
    fn id(&self) -> &'static str {
        "openai-compatible"
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            structured_json: true,
            json_schema: false,
            streaming: false,
            max_context_tokens: Some(32_768),
        }
    }

    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        let payload: serde_json::Value =
            serde_json::from_str(&request.user_prompt).map_err(|error| {
                LlmError::InvalidRequest(format!("prompt de test invalide : {error}"))
            })?;
        let mut corrupt_evidence = false;
        let output = match request.prompt_version.as_str() {
            "source-questions-v2" => r#"{"schema_version":1,"questions":[]}"#.to_owned(),
            "digest-map-fragment-v4" => {
                let work_unit = &payload["work_unit"];
                let work_unit_id = work_unit["work_unit_id"].as_str().ok_or_else(|| {
                    LlmError::InvalidRequest("identifiant Map absent du prompt de test".to_owned())
                })?;
                self.map_work_unit_ids
                    .lock()
                    .map_err(|_| LlmError::Provider("journal Map de test empoisonné".to_owned()))?
                    .push(work_unit_id.to_owned());

                let chunks = payload["input_chunks"].as_array().ok_or_else(|| {
                    LlmError::InvalidRequest("chunks Map absents du prompt de test".to_owned())
                })?;
                let mut selected = Vec::new();
                for chunk in chunks {
                    let Some(segments) = chunk["segments"].as_array() else {
                        continue;
                    };
                    if let Some(segment) =
                        segments.iter().find(|segment| segment["overlap"].as_bool() == Some(false))
                    {
                        selected.push((chunk, segment));
                    }
                }
                if selected.is_empty() {
                    return Err(LlmError::InvalidRequest(
                        "aucun segment Map nouveau dans le prompt de test".to_owned(),
                    ));
                }
                let evidence = selected
                    .iter()
                    .map(|(chunk, segment)| {
                        let chunk_id = chunk["chunk_id"].as_str().ok_or_else(|| {
                            LlmError::InvalidRequest("identifiant du chunk Map absent".to_owned())
                        })?;
                        let source_format = chunk["source_format"].as_str().ok_or_else(|| {
                            LlmError::InvalidRequest(
                                "format de provenance absent du chunk Map".to_owned(),
                            )
                        })?;
                        self.map_source_formats
                            .lock()
                            .map_err(|_| {
                                LlmError::Provider(
                                    "journal des formats source empoisonné".to_owned(),
                                )
                            })?
                            .push(source_format.to_owned());
                        let source_text = segment["text"].as_str().ok_or_else(|| {
                            LlmError::InvalidRequest("texte du segment Map absent".to_owned())
                        })?;
                        Ok(serde_json::json!({
                            "chunk_id": chunk_id,
                            "quote_or_excerpt": source_text.chars().take(48).collect::<String>()
                        }))
                    })
                    .collect::<Result<Vec<_>, LlmError>>()?;
                let call_number =
                    self.map_call_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                if self.fail_map_call == Some(call_number)
                    && !self.failed_once.swap(true, std::sync::atomic::Ordering::SeqCst)
                {
                    return Err(LlmError::InvalidResponse(
                        "échec Map injecté par le test".to_owned(),
                    ));
                }
                if self.invalid_map_evidence_call == Some(call_number)
                    && !self
                        .invalid_map_evidence_once
                        .swap(true, std::sync::atomic::Ordering::SeqCst)
                {
                    corrupt_evidence = true;
                }
                serde_json::json!({
                    "schema_version": 2,
                    "fragment_id": work_unit["expected_fragment_id"],
                    "work_unit_id": work_unit["work_unit_id"],
                    "input_chunk_ids": work_unit["expected_input_chunk_ids"],
                    "items": [{
                        "id": format!("map-{work_unit_id}"),
                        "kind": "summary",
                        "subtype": null,
                        "content": "Synthèse issue d'une unité Map de test.",
                        "topic_ids": [],
                        "evidence": evidence,
                        "purposes": ["understand"],
                        "importance": "important",
                        "presentation": {
                            "compact": "Principe résumé.",
                            "detailed": "Synthèse fidèle au segment source fourni."
                        },
                        "origin": {
                            "type": "source_extracted",
                            "derived_from_item_ids": [],
                            "instruction_ref": null
                        }
                    }]
                })
                .to_string()
            }
            "digest-reduce-fragment-v4" => {
                let reduce_unit = &payload["reduce_unit"];
                let work_unit_id = reduce_unit["work_unit_id"].as_str().ok_or_else(|| {
                    LlmError::InvalidRequest(
                        "identifiant Reduce absent du prompt de test".to_owned(),
                    )
                })?;
                self.reduce_work_unit_ids
                    .lock()
                    .map_err(|_| {
                        LlmError::Provider("journal Reduce de test empoisonné".to_owned())
                    })?
                    .push(work_unit_id.to_owned());
                let call_number =
                    self.reduce_call_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                if self.invalid_reduce_evidence_call == Some(call_number)
                    && !self
                        .invalid_reduce_evidence_once
                        .swap(true, std::sync::atomic::Ordering::SeqCst)
                {
                    corrupt_evidence = true;
                }
                let fragments = payload["fragments"].as_array().ok_or_else(|| {
                    LlmError::InvalidRequest(
                        "fragments Reduce absents du prompt de test".to_owned(),
                    )
                })?;
                let mut items = Vec::new();
                for fragment in fragments {
                    if let Some(fragment_items) = fragment["items"].as_array() {
                        items.extend(fragment_items.iter().cloned());
                    }
                }
                if items.is_empty() {
                    return Err(LlmError::InvalidRequest("aucun élément enfant Reduce".to_owned()));
                }
                serde_json::json!({
                    "schema_version": 2,
                    "fragment_id": reduce_unit["fragment_id"],
                    "work_unit_id": reduce_unit["work_unit_id"],
                    "input_chunk_ids": reduce_unit["expected_input_chunk_ids"],
                    "items": items
                })
                .to_string()
            }
            other => {
                return Err(LlmError::InvalidRequest(format!(
                    "version de prompt inattendue dans le test : {other}"
                )));
            }
        };
        let output = if corrupt_evidence {
            let mut value: serde_json::Value = serde_json::from_str(&output).map_err(|error| {
                LlmError::InvalidResponse(format!("JSON de test à corrompre invalide : {error}"))
            })?;
            let evidence = value["items"][0]["evidence"]
                .as_array_mut()
                .and_then(|items| items.first_mut())
                .ok_or_else(|| {
                    LlmError::InvalidResponse("preuve de test absente pour corruption".to_owned())
                })?;
            evidence["chunk_id"] =
                serde_json::Value::String("missing-chunk-for-local-revalidation".to_owned());
            serde_json::to_string(&value).map_err(|error| {
                LlmError::InvalidResponse(format!("sérialisation du JSON de test : {error}"))
            })?
        } else {
            output
        };
        Ok(self.response(request, output))
    }
}

struct FailFirstReduceDigestProvider {
    inner: MapReduceDigestProvider,
    failed: std::sync::atomic::AtomicBool,
}

impl LlmProvider for FailFirstReduceDigestProvider {
    fn id(&self) -> &'static str {
        self.inner.id()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.inner.capabilities()
    }

    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        if request.prompt_version == "digest-reduce-fragment-v4"
            && !self.failed.swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            self.inner
                .prompt_versions
                .lock()
                .map_err(|_| LlmError::Provider("compteur de tests empoisonné".to_owned()))?
                .push(request.prompt_version.clone());
            return Err(LlmError::InvalidResponse("échec Reduce simulé".to_owned()));
        }
        self.inner.generate_structured(request)
    }
}

#[test]
fn digest_run_resume_reuses_map_checkpoints_and_retries_only_failed_reduce_units()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Digest reprise Map Reduce", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source_path = directory.path().join("support-long-resume.txt");
    let source_text =
        "Une phrase pédagogique décrit un principe, son fonctionnement et son application. "
            .repeat(1_800);
    std::fs::write(&source_path, &source_text)?;
    app.ingest_add(
        &source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    let failing_provider = FailFirstReduceDigestProvider {
        inner: MapReduceDigestProvider {
            prompt_versions: std::sync::Mutex::new(Vec::new()),
            max_context_tokens: 32_768,
        },
        failed: std::sync::atomic::AtomicBool::new(false),
    };
    let mut profile = ProviderProfile::new(
        "test-map-reduce-resume".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());

    let instructions = "Préserve les nuances et relie chaque principe à ses exemples.";
    assert!(
        app.run_digest_use_case(
            &crate::RunDigestInput {
                session_reference: session.id.short_ref(),
                packet_reference: Some(packet.packet_id.clone()),
                detail_level: crate::DigestDetailLevel::Detailed,
                user_instructions: Some(instructions.to_owned()),
            },
            &profile,
            &failing_provider,
            &mut |_| {},
        )
        .map(|_| ())
        .is_err()
    );

    let candidates = app.list_resumable_digest_runs(10)?;
    assert_eq!(candidates.len(), 1);
    let candidate = &candidates[0];
    assert!(candidate.can_resume, "{:?}", candidate.unavailable_reason);
    assert!(candidate.map_unit_count > 1);
    assert_eq!(candidate.map_succeeded_count, candidate.map_unit_count);
    assert_eq!(candidate.attempt_count, 1);
    let failed_reduce_operation = app
        .list_ai_operations()?
        .into_iter()
        .find(|operation| {
            operation.run_id.as_deref() == Some(candidate.run_id.as_str())
                && operation.operation_type.starts_with("digest_reduce:")
                && operation.state == crate::AiOperationState::Failed
        })
        .ok_or_else(|| std::io::Error::other("opération Reduce échouée absente"))?;
    let failed_attempt = failed_reduce_operation
        .attempts
        .first()
        .ok_or_else(|| std::io::Error::other("tentative Reduce échouée absente"))?;
    assert!(failed_attempt.raw_response_path.is_none());
    assert_eq!(failed_attempt.intermediate_paths.len(), 1);
    let failed_reduce_inspection =
        app.inspect_ai_operation(&failed_reduce_operation.operation_id)?;
    assert_eq!(failed_reduce_inspection.intermediate_results.len(), 1);
    assert_eq!(
        failed_reduce_inspection.intermediate_results[0].value["prompt_version"],
        "digest-reduce-fragment-v4"
    );
    assert_eq!(candidate.max_attempts, 3);
    let original_run_id = candidate.run_id.clone();
    let original_run_reference = candidate.run_reference.clone();
    let job_reference = candidate.job_reference.clone();

    // La prévalidation doit détecter une corruption Reduce avant d'autoriser
    // la reprise, et l'inspection ne doit pas modifier l'artefact source.
    let reduce_manifest_path = app.vault().resolve_relative(
        std::path::PathBuf::from(".nemo/digests/runs")
            .join(&candidate.session_id)
            .join(format!("run-{original_run_id}"))
            .join("pipeline/reduce/level-001/manifest.json"),
    )?;
    let reduce_manifest = std::fs::read(&reduce_manifest_path)?;
    std::fs::write(&reduce_manifest_path, b"not-json")?;
    let invalid_candidate = app.list_resumable_digest_runs(10)?;
    assert!(!invalid_candidate[0].can_resume);
    assert!(
        invalid_candidate[0]
            .unavailable_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("checkpoints Reduce invalides"))
    );
    std::fs::write(&reduce_manifest_path, &reduce_manifest)?;
    let restored_candidate = app.list_resumable_digest_runs(10)?;
    assert!(restored_candidate[0].can_resume, "{:?}", restored_candidate[0].unavailable_reason);

    let mut changed_profile = profile.clone();
    changed_profile.temperature = 0.4;
    let mismatch_provider = MapReduceDigestProvider {
        prompt_versions: std::sync::Mutex::new(Vec::new()),
        max_context_tokens: 32_768,
    };
    assert!(
        app.resume_digest_run(&original_run_reference, &changed_profile, &mismatch_provider,)
            .is_err()
    );
    let unchanged_details = app.show_processing_job(&job_reference)?;
    assert_eq!(unchanged_details.runs.len(), 1);
    assert_eq!(unchanged_details.job.state, nemo_domain::JobState::Failed);
    assert!(
        mismatch_provider
            .prompt_versions
            .lock()
            .map_err(|_| "compteur de prompts mismatch empoisonné")?
            .is_empty()
    );

    let resume_provider = MapReduceDigestProvider {
        prompt_versions: std::sync::Mutex::new(Vec::new()),
        max_context_tokens: 32_768,
    };
    let resumed = app.resume_digest_run(&original_run_reference, &profile, &resume_provider)?;
    assert_eq!(resumed.job_reference, job_reference);
    assert_ne!(resumed.run_id, original_run_id);
    assert_eq!(resumed.review_state, "needs_review");
    assert!(resumed.item_count > 0);

    let details = app.show_processing_job(&job_reference)?;
    assert_eq!(details.runs.len(), 2);
    assert_eq!(details.runs[0].id.to_string(), original_run_id);
    assert_eq!(details.runs[0].state, nemo_domain::ProcessingRunState::Failed);
    assert_eq!(details.runs[1].state, nemo_domain::ProcessingRunState::Succeeded);
    assert_eq!(details.runs[1].attempt_number, 2);

    let resumed_prompts = resume_provider
        .prompt_versions
        .lock()
        .map_err(|_| "compteur de prompts de reprise empoisonné")?;
    assert!(!resumed_prompts.iter().any(|version| version == "digest-map-fragment-v4"));
    assert!(resumed_prompts.iter().any(|version| version == "digest-reduce-fragment-v4"));
    drop(resumed_prompts);

    let request_index: serde_json::Value = serde_json::from_slice(&std::fs::read(
        app.vault().resolve_relative(&resumed.request_path)?,
    )?)?;
    assert!(request_index["map_units"].as_array().is_some_and(|units| units.len() > 1));
    let resumed_manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(
        app.vault().resolve_relative(&resumed.manifest_path)?,
    )?)?;
    let instruction_snapshot = resumed_manifest["files"]["user_instructions"]
        .as_str()
        .ok_or_else(|| std::io::Error::other("snapshot d'instructions de reprise absent"))?;
    assert_eq!(
        std::fs::read_to_string(app.vault().resolve_relative(instruction_snapshot)?)?,
        instructions,
    );
    let resumed_reduce_operation = app
        .list_ai_operations()?
        .into_iter()
        .find(|operation| {
            operation.run_id.as_deref() == Some(resumed.run_id.as_str())
                && operation.operation_type.starts_with("digest_reduce:")
        })
        .ok_or_else(|| std::io::Error::other("opération Reduce de reprise absente"))?;
    let resumed_reduce_inspection =
        app.inspect_ai_operation(&resumed_reduce_operation.operation_id)?;
    assert!(resumed_reduce_inspection.intermediate_results.iter().all(|artifact| {
        artifact
            .value
            .get("user_prompt")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|prompt| prompt.contains(instructions))
    }));
    let response_index: serde_json::Value = serde_json::from_slice(&std::fs::read(
        app.vault().resolve_relative(&resumed.raw_response_path)?,
    )?)?;
    let responses = response_index["responses"]
        .as_array()
        .ok_or_else(|| std::io::Error::other("index des réponses de reprise absent"))?;
    assert!(responses.iter().any(|entry| entry["stage"] == "map"));
    assert!(responses.iter().any(|entry| entry["stage"] == "reduce"));

    let original_pipeline = std::path::PathBuf::from(".nemo/digests/runs")
        .join(&resumed.session_id)
        .join(format!("run-{original_run_id}/pipeline/manifest.json"));
    assert!(app.vault().resolve_relative(original_pipeline)?.is_file());
    assert!(app.list_resumable_digest_runs(10)?.is_empty());
    Ok(())
}

#[test]
fn digest_topics_must_be_empty_until_approved_topics_are_in_context() {
    let mut draft = DigestDraft {
        schema_version: 1,
        items: vec![DigestItem {
            id: "summary-1".to_owned(),
            kind: DigestItemKind::Summary,
            subtype: None,
            content: "Résumé sourcé".to_owned(),
            review_state: DigestReviewState::NeedsReview,
            topic_ids: Vec::new(),
            evidence: Vec::new(),
            latex: None,
            explanation: None,
            purposes: Vec::new(),
            importance: None,
            presentation: None,
            origin: None,
        }],
    };
    assert!(validate_digest_topics(&draft).is_ok());
    draft.items[0].topic_ids.push("invented-topic".to_owned());
    assert!(validate_digest_topics(&draft).is_err());
}

#[test]
fn digest_run_diff_detects_pedagogical_metadata_changes() {
    let item =
        |purposes: Vec<DigestPurpose>, importance: DigestImportance, compact: &str| DigestItem {
            id: "essential-definition".to_owned(),
            kind: DigestItemKind::EssentialPoint,
            subtype: None,
            content: "Contenu canonique inchangé.".to_owned(),
            review_state: DigestReviewState::NeedsReview,
            topic_ids: Vec::new(),
            evidence: Vec::new(),
            latex: None,
            explanation: None,
            purposes,
            importance: Some(importance),
            presentation: Some(DigestItemPresentation {
                compact: Some(compact.to_owned()),
                detailed: None,
            }),
            origin: None,
        };
    let before = DigestDraft {
        schema_version: 2,
        items: vec![item(
            vec![DigestPurpose::Understand],
            DigestImportance::Important,
            "Ancien compact",
        )],
    };
    let after = DigestDraft {
        schema_version: 2,
        items: vec![item(
            vec![DigestPurpose::Understand, DigestPurpose::PrepareExam],
            DigestImportance::Essential,
            "Nouveau compact",
        )],
    };
    let (_, _, changed, unchanged) = super::diff_digest_items(&before, &after);
    assert_eq!(unchanged, 0);
    assert_eq!(changed.len(), 1);
    assert!(changed[0].changed_fields.iter().any(|field| field == "purposes"));
    assert!(changed[0].changed_fields.iter().any(|field| field == "importance"));
    assert!(changed[0].changed_fields.iter().any(|field| field == "presentation"));
}

#[test]
fn context_chunks_are_bounded_and_preserve_unicode() {
    let source = "é中a";
    let chunks = split_context_text(source, 2);
    assert_eq!(chunks, vec!["é中", "a"]);
    assert!(chunks.iter().all(|chunk| chunk.chars().count() <= 2));
}

#[test]
fn context_chunking_handles_empty_and_zero_limit() {
    assert!(split_context_text("", 3).is_empty());
    assert!(split_context_text("text", 0).is_empty());
}

#[test]
fn bounded_context_reader_rejects_oversized_files() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("oversized.txt");
    std::fs::write(&path, b"12345")?;
    assert!(read_regular_file_limited(&path, 4).is_err());
    assert_eq!(read_regular_file_limited(&path, 5)?, b"12345");
    Ok(())
}

#[test]
fn transcript_chunks_keep_timestamp_ranges_and_respect_character_limit() {
    let segments = vec![
        TranscriptionSegment {
            start_ms: 100,
            end_ms: 500,
            text: "Première phrase".to_owned(),
            speaker_label: None,
            confidence: None,
        },
        TranscriptionSegment {
            start_ms: 500,
            end_ms: 900,
            text: "Deuxième phrase".to_owned(),
            speaker_label: None,
            confidence: None,
        },
        TranscriptionSegment {
            start_ms: 900,
            end_ms: 1_300,
            text: "Troisième phrase".to_owned(),
            speaker_label: None,
            confidence: None,
        },
    ];
    let chunks = split_transcription_context(&segments, 40);
    assert!(chunks.len() > 1);
    assert_eq!(chunks.first().map(|chunk| chunk.start_ms), Some(100));
    assert_eq!(chunks.last().map(|chunk| chunk.end_ms), Some(1_300));
    assert!(chunks.iter().all(|chunk| chunk.content.chars().count() <= 40));
    assert!(chunks.iter().all(|chunk| chunk.content.contains(" ms] ")));
}

#[test]
fn digest_prepare_includes_text_and_records_explicit_exclusions()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Préparation digest", None)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 11)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session = app.create_session(&course.id.short_ref(), Some(date), None)?;
    let text_path = directory.path().join("support.txt");
    std::fs::write(&text_path, "Définition de la régression linéaire.")?;
    let material = app.ingest_add(
        &text_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;

    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    assert_eq!(packet.schema_version, 2);
    assert_eq!(packet.chunks.len(), 1);
    assert_eq!(packet.chunks[0].source_format, "text_file");
    assert_eq!(packet.chunks[0].source_id, material.material.id.to_string());
    assert_eq!(packet.chunks[0].content, "Définition de la régression linéaire.");

    let prepared_relative = PathBuf::from(".nemo/digests/prepared")
        .join(&packet.session_id)
        .join(format!("{}.json", packet.packet_id));
    let prepared_absolute = app.vault().resolve_relative(&prepared_relative)?;
    let prepared_bytes = std::fs::read(&prepared_absolute)?;
    let stored_packet: DigestPreparedPacket = serde_json::from_slice(&prepared_bytes)?;
    assert_eq!(stored_packet, packet);
    // Aucun plan tokenisé n'est créé ici : le profil provider n'est connu
    // qu'au lancement du digest.
    let plan_relative = PathBuf::from(".nemo/digests/plans")
        .join(&packet.session_id)
        .join(format!("{}.json", packet.packet_id));
    assert!(!app.vault().resolve_relative(&plan_relative)?.exists());

    let excluded = app.prepare_digest_context(
        &session.id.short_ref(),
        false,
        "fra+eng",
        &[material.material.id.short_ref()],
    )?;
    assert!(excluded.chunks.is_empty());
    assert_eq!(excluded.omitted_materials.len(), 1);
    assert!(excluded.omitted_materials[0].explicitly_excluded);
    Ok(())
}

#[test]
fn digest_prepare_reuses_persisted_ocr_extraction_when_pdf_has_no_native_text()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("PDF OCR vers Digest", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source = directory.path().join("support-sans-texte-natif.pdf");
    std::fs::write(&source, b"%PDF-1.7\nOCR-only fixture; source remains immutable\n")?;
    let imported = app.ingest_add(
        &source,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;

    let recognized_text =
        "La fragmentation horizontale répartit les lignes d'une relation entre plusieurs sites.";
    let extraction = app.extract_pdf_with(
        &imported.material.id.short_ref(),
        true,
        "fra+eng",
        |input, options| {
            assert!(input.is_file());
            assert!(options.ocr);
            assert_eq!(options.ocr_languages, "fra+eng");
            Ok(nemo_docs::ExtractionOutput {
                source_path: input.display().to_string(),
                pages: vec![nemo_docs::ExtractedPage {
                    page_number: 1,
                    text: recognized_text.to_owned(),
                    extraction_method: nemo_docs::ExtractionMethod::Ocr,
                    blocks: vec![nemo_docs::ExtractedBlock {
                        block_index: 1,
                        origin: nemo_docs::ExtractionOrigin::Ocr,
                        image_index: None,
                        text: recognized_text.to_owned(),
                        possible_overlap_with_native: false,
                    }],
                    ocr_attempted: true,
                    duplicate_blocks_suppressed: 0,
                }],
                native_pages: 0,
                ocr_pages: 1,
                mixed_pages: 0,
                ocr_attempted_pages: 1,
                embedded_images_detected: 0,
                empty_pages: 0,
            })
        },
    )?;
    assert_eq!(extraction.extraction.native_pages, 0);
    assert_eq!(extraction.extraction.ocr_pages, 1);
    assert_eq!(extraction.run.state, nemo_domain::ProcessingRunState::Succeeded);

    // `digest prepare` n'active pas explicitement l'OCR. Il doit réutiliser
    // l'artefact OCR déjà validé au lieu de relire uniquement le texte natif du PDF.
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;

    assert_eq!(packet.chunks.len(), 1);
    assert_eq!(packet.chunks[0].source_id, imported.material.id.to_string());
    assert_eq!(packet.chunks[0].source_format, "pdf_page");
    assert_eq!(packet.chunks[0].page_number, Some(1));
    assert_eq!(packet.chunks[0].content, recognized_text);
    assert!(packet.omitted_materials.is_empty());

    let extraction_jobs = app.repository.list_processing_jobs_for_target(
        nemo_domain::ProcessingTarget::Material(imported.material.id),
        nemo_domain::ProcessingJobType::Extraction,
        100,
    )?;
    assert_eq!(
        extraction_jobs.len(),
        1,
        "le run OCR validé doit être réutilisé sans relancer l'extraction"
    );
    Ok(())
}

#[test]
fn digest_uses_only_approved_transcription_revisions_and_keeps_lexicon()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Transcription digest", None)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 11)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session = app.create_session(&course.id.short_ref(), Some(date), None)?;
    let audio_path = directory.path().join("cours.m4a");
    std::fs::write(&audio_path, b"\0\0\0\x18ftypM4A \0\0\0\0 original")?;
    let imported = app.ingest_add(
        &audio_path,
        "professor_lecture",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    assert!(app.load_approved_transcription(&imported.material)?.is_none());
    let unapproved_packet =
        app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    assert!(unapproved_packet.chunks.is_empty());
    assert_eq!(unapproved_packet.omitted_materials.len(), 1);

    let material_directory =
        std::path::Path::new(&imported.material.stored_path).parent().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "dossier de ressource absent")
        })?;
    let old_run_id = uuid::Uuid::now_v7().to_string();
    let old_run_reference = nemo_domain::short_ref_from_str(&old_run_id)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "run id invalide"))?;
    let old_run_directory = material_directory
        .join("derived")
        .join("transcripts")
        .join(format!("run-{old_run_reference}"));
    app.vault().ensure_directory(&old_run_directory)?;
    let old_transcript_relative = old_run_directory.join("transcript.json");
    let old_transcript = serde_json::json!({
        "schema_version": 1,
        "artifact_kind": "transcription",
        "material_id": imported.material.id.to_string(),
        "audio_duration_ms": 1_000,
        "source": {"original_sha256": imported.material.sha256},
        "options": {}
    });
    app.vault()
        .write_atomic(&old_transcript_relative, &serde_json::to_vec_pretty(&old_transcript)?)?;
    let old_transcript_path = app.vault().resolve_relative(&old_transcript_relative)?;
    let old_fingerprint = nemo_vault::Vault::fingerprint_file(&old_transcript_path)?;
    let old_revision_id = uuid::Uuid::now_v7().to_string();
    let old_revision = super::StoredTranscriptionRevision {
        schema_version: 1,
        artifact_kind: "transcription_revision".to_owned(),
        revision_id: old_revision_id.clone(),
        created_at: "2020-01-01T00:00:00Z".to_owned(),
        review_state: "approved".to_owned(),
        source_run_id: old_run_id,
        source_transcript_path: old_transcript_relative.to_string_lossy().replace('\\', "/"),
        source_transcript_sha256: old_fingerprint.sha256,
        material_id: imported.material.id.to_string(),
        parent_revision_id: None,
        detected_language: Some("fr".to_owned()),
        segments: vec![TranscriptionSegment {
            start_ms: 250,
            end_ms: 1_250,
            text: "Ancienne transcription invalide.".to_owned(),
            speaker_label: None,
            confidence: None,
        }],
    };
    let old_revisions_directory = old_run_directory.join("revisions");
    app.vault().ensure_directory(&old_revisions_directory)?;
    app.vault().write_atomic(
        &old_revisions_directory.join(format!("revision-{old_revision_id}.json")),
        &serde_json::to_vec_pretty(&old_revision)?,
    )?;

    let run_id = uuid::Uuid::now_v7().to_string();
    let run_reference = nemo_domain::short_ref_from_str(&run_id)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "run id invalide"))?;
    let run_directory =
        material_directory.join("derived").join("transcripts").join(format!("run-{run_reference}"));
    app.vault().ensure_directory(&run_directory)?;
    let transcript_relative = run_directory.join("transcript.json");
    let transcript_path_string = transcript_relative.to_string_lossy().replace('\\', "/");
    let transcript_artifact = serde_json::json!({
        "schema_version": 1,
        "artifact_kind": "transcription",
        "material_id": imported.material.id.to_string(),
        "audio_duration_ms": 2_000,
        "source": {"original_sha256": imported.material.sha256},
        "options": {"lexicon_terms": ["QoS", "MikroTik", "qos"]}
    });
    let transcript_bytes = serde_json::to_vec_pretty(&transcript_artifact)?;
    app.vault().write_atomic(&transcript_relative, &transcript_bytes)?;
    let transcript_absolute = app.vault().resolve_relative(&transcript_relative)?;
    let fingerprint = nemo_vault::Vault::fingerprint_file(&transcript_absolute)?;
    let revision_id = uuid::Uuid::now_v7().to_string();
    let revision = super::StoredTranscriptionRevision {
        schema_version: 1,
        artifact_kind: "transcription_revision".to_owned(),
        revision_id: revision_id.clone(),
        created_at: chrono::Utc::now().to_rfc3339(),
        review_state: "approved".to_owned(),
        source_run_id: run_id,
        source_transcript_path: transcript_path_string,
        source_transcript_sha256: fingerprint.sha256,
        material_id: imported.material.id.to_string(),
        parent_revision_id: None,
        detected_language: Some("fr".to_owned()),
        segments: vec![TranscriptionSegment {
            start_ms: 250,
            end_ms: 1_250,
            text: "La qualité de service.".to_owned(),
            speaker_label: None,
            confidence: None,
        }],
    };
    let revisions_directory = run_directory.join("revisions");
    app.vault().ensure_directory(&revisions_directory)?;
    let revision_path = revisions_directory.join(format!("revision-{revision_id}.json"));
    app.vault().write_atomic(&revision_path, &serde_json::to_vec_pretty(&revision)?)?;

    let approved = app.load_approved_transcription(&imported.material)?.ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::NotFound, "révision approuvée non chargée")
    })?;
    assert_eq!(approved.revision.segments[0].text, "La qualité de service.");
    assert!(!approved.revision.revision_id.is_empty());
    assert_eq!(approved.lexicon_terms, vec!["QoS".to_owned(), "MikroTik".to_owned()]);

    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    assert_eq!(packet.chunks.len(), 1);
    assert_eq!(packet.chunks[0].source_format, "approved_transcript");
    assert_eq!(packet.chunks[0].source_revision_id.as_deref(), Some(revision_id.as_str()));
    assert_eq!(packet.chunks[0].start_ms, Some(250));
    assert_eq!(packet.chunks[0].end_ms, Some(1_250));
    assert!(packet.chunks[0].content.contains("La qualité de service."));
    assert_eq!(packet.lexicon_terms, vec!["QoS".to_owned(), "MikroTik".to_owned()]);

    std::fs::write(transcript_absolute, b"tampered")?;
    assert!(app.load_approved_transcription(&imported.material).is_err());
    Ok(())
}

#[test]
fn digest_map_reduce_mixed_sources_preserve_pdf_text_and_transcript_evidence_end_to_end()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Digest sources mixtes E2E", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;

    let mut chunks = Vec::new();
    for index in 0..4_u32 {
        let page = index + 1;
        let start_ms = u64::from(index) * 60_000;
        let end_ms = start_ms + 60_000;
        let repeated_content = |label: &str| {
            format!(
                    "{label} source segment {page} describes a pedagogical principle, its properties, and a verifiable application. "
                ).repeat(110)
        };
        // Alterner les types source force plusieurs frontières de provenance
        // à travers les unités Map, au lieu de tester trois lots isolés.
        chunks.push(DigestContextChunk {
            chunk_id: format!("pdf:p{page}:c1"),
            source_id: "synthetic-pdf-resource".to_owned(),
            source_kind: "professor_material".to_owned(),
            source_title: "Support PDF synthétique".to_owned(),
            source_media_kind: "pdf".to_owned(),
            source_format: "pdf_page".to_owned(),
            source_revision_id: None,
            page_number: Some(page),
            start_ms: None,
            end_ms: None,
            content: repeated_content("PDF"),
        });
        chunks.push(DigestContextChunk {
            chunk_id: format!("text:c{page}"),
            source_id: "synthetic-text-resource".to_owned(),
            source_kind: "professor_material".to_owned(),
            source_title: "Notes texte synthétiques".to_owned(),
            source_media_kind: "text".to_owned(),
            source_format: "text_file".to_owned(),
            source_revision_id: None,
            page_number: None,
            start_ms: None,
            end_ms: None,
            content: repeated_content("TEXT"),
        });
        chunks.push(DigestContextChunk {
            chunk_id: format!("audio:t{start_ms}-{end_ms}:c1"),
            source_id: "synthetic-audio-resource".to_owned(),
            source_kind: "professor_lecture".to_owned(),
            source_title: "Transcription approuvée synthétique".to_owned(),
            source_media_kind: "audio".to_owned(),
            source_format: "approved_transcript".to_owned(),
            source_revision_id: Some("approved-revision-synthetic".to_owned()),
            page_number: None,
            start_ms: Some(start_ms),
            end_ms: Some(end_ms),
            content: repeated_content("TRANSCRIPT"),
        });
    }
    let packet = DigestPreparedPacket {
        schema_version: 2,
        packet_id: "mixed-source-e2e-packet".to_owned(),
        session_id: session.id.to_string(),
        session_title: session.title.clone(),
        created_at: Utc::now().to_rfc3339(),
        chunks,
        lexicon_terms: vec!["QoS".to_owned()],
        omitted_materials: Vec::new(),
        status: "prepared_for_ai_generation".to_owned(),
    };
    let packet_path = PathBuf::from(".nemo/digests/prepared")
        .join(session.id.to_string())
        .join(format!("{}.json", packet.packet_id));
    app.vault().write_atomic(&packet_path, &serde_json::to_vec_pretty(&packet)?)?;

    let provider = PipelineCoverageDigestProvider::new(None);
    let mut profile = ProviderProfile::new(
        "test-mixed-source-e2e".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
    let outcome =
        app.run_digest(&session.id.short_ref(), Some(&packet.packet_id), &profile, &provider)?;

    assert_eq!(outcome.review_state, "needs_review");
    assert!(outcome.item_count > 1);
    let ai_operations = app
        .list_ai_operations()?
        .into_iter()
        .filter(|operation| operation.run_id.as_deref() == Some(outcome.run_id.as_str()))
        .collect::<Vec<_>>();
    assert!(!ai_operations.is_empty());
    assert!(
        ai_operations
            .iter()
            .all(|operation| { operation.state == crate::AiOperationState::Completed })
    );
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(
        app.vault().resolve_relative(&outcome.manifest_path)?,
    )?)?;
    assert_eq!(manifest["generation_mode"], "map_reduce");
    assert!(manifest["map_unit_count"].as_u64().is_some_and(|count| count >= 1));

    let digest: serde_json::Value = serde_json::from_slice(&std::fs::read(
        app.vault().resolve_relative(&outcome.digest_path)?,
    )?)?;
    let items = digest["items"]
        .as_array()
        .ok_or_else(|| std::io::Error::other("éléments du digest final absents"))?;
    let evidence =
        items.iter().filter_map(|item| item["evidence"].as_array()).flatten().collect::<Vec<_>>();
    assert!(evidence.iter().all(|entry| entry["resource_id"] != serde_json::Value::Null));
    assert!(
        evidence.iter().any(|entry| {
            entry["resource_id"] == "synthetic-pdf-resource"
                && entry["page_number"].as_u64().is_some()
        }),
        "la provenance PDF doit conserver le numéro de page"
    );
    assert!(
        evidence.iter().any(|entry| {
            entry["resource_id"] == "synthetic-text-resource"
                && entry["quote_or_excerpt"].as_str().is_some()
        }),
        "la provenance texte doit conserver une citation exacte"
    );
    assert!(
        evidence.iter().any(|entry| {
            entry["resource_id"] == "synthetic-audio-resource"
                && entry["start_ms"].as_u64().is_some()
                && entry["end_ms"].as_u64().is_some()
        }),
        "la provenance audio doit conserver l'intervalle temporel"
    );
    assert!(items.iter().all(|item| item["review_state"] == "needs_review"));

    let formats =
        provider.map_source_formats.lock().map_err(|_| "journal des formats source empoisonné")?;
    assert!(formats.iter().any(|format| format == "pdf_page"));
    assert!(formats.iter().any(|format| format == "text_file"));
    assert!(formats.iter().any(|format| format == "approved_transcript"));
    drop(formats);
    let reduce_calls =
        provider.reduce_work_unit_ids.lock().map_err(|_| "journal des unités Reduce empoisonné")?;
    assert!(!reduce_calls.is_empty(), "le scénario doit traverser au moins une unité Reduce");
    assert!(manifest["reduce_level_count"].as_u64().is_some_and(|count| count > 0));
    Ok(())
}

#[test]
fn digest_map_reduce_load_completes_many_units_with_all_checkpoints_verified()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Digest charge Map Reduce", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source_path = directory.path().join("support-load.txt");
    let source_text =
        "Une phrase pédagogique décrit un principe, son fonctionnement et son application. "
            .repeat(9_000);
    assert!(source_text.len() < 2 * 1024 * 1024);
    std::fs::write(&source_path, &source_text)?;
    app.ingest_add(
        &source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    assert_eq!(
        packet.chunks.len(),
        1,
        "le paquet préparé conserve une source texte entière ; la segmentation dépend du profil provider et intervient dans le plan Map",
    );

    let provider = MapReduceDigestProvider {
        prompt_versions: std::sync::Mutex::new(Vec::new()),
        max_context_tokens: 32_768,
    };
    let mut profile = ProviderProfile::new(
        "test-digest-load-large-text".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
    let outcome =
        app.run_digest(&session.id.short_ref(), Some(&packet.packet_id), &profile, &provider)?;
    assert_eq!(outcome.review_state, "needs_review");

    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(
        app.vault().resolve_relative(&outcome.manifest_path)?,
    )?)?;
    let map_unit_count = manifest["map_unit_count"]
        .as_u64()
        .ok_or_else(|| std::io::Error::other("compteur d'unités Map absent"))?;
    assert!(
        map_unit_count > 1,
        "le grand document doit être réparti en plusieurs unités, obtenu {map_unit_count}"
    );
    assert!(manifest["reduce_level_count"].as_u64().is_some_and(|count| count >= 1));
    let ai_operations = app
        .list_ai_operations()?
        .into_iter()
        .filter(|operation| operation.run_id.as_deref() == Some(outcome.run_id.as_str()))
        .collect::<Vec<_>>();
    assert!(ai_operations.len() >= usize::try_from(map_unit_count).unwrap_or(usize::MAX));
    assert!(
        ai_operations
            .iter()
            .all(|operation| { operation.state == crate::AiOperationState::Completed })
    );

    let pipeline_relative = PathBuf::from(".nemo/digests/runs")
        .join(&outcome.session_id)
        .join(format!("run-{}/pipeline/manifest.json", outcome.run_id));
    let pipeline: serde_json::Value =
        serde_json::from_slice(&std::fs::read(app.vault().resolve_relative(pipeline_relative)?)?)?;
    assert_eq!(pipeline["status"], "completed");
    let checkpoints = pipeline["units"]
        .as_array()
        .ok_or_else(|| std::io::Error::other("checkpoints Map absents"))?;
    assert_eq!(u64::try_from(checkpoints.len()).ok(), Some(map_unit_count));
    assert!(checkpoints.iter().all(|checkpoint| checkpoint["status"] == "succeeded"));
    assert!(checkpoints.iter().all(|checkpoint| {
        checkpoint["request_sha256"].as_str().is_some()
            && checkpoint["response_sha256"].as_str().is_some()
            && checkpoint["result_sha256"].as_str().is_some()
    }));

    let response_index: serde_json::Value = serde_json::from_slice(&std::fs::read(
        app.vault().resolve_relative(&outcome.raw_response_path)?,
    )?)?;
    let responses = response_index["responses"]
        .as_array()
        .ok_or_else(|| std::io::Error::other("index des réponses absent"))?;
    let recorded_map_count = responses.iter().filter(|entry| entry["stage"] == "map").count();
    let recorded_reduce_count = responses.iter().filter(|entry| entry["stage"] == "reduce").count();
    assert_eq!(u64::try_from(recorded_map_count).ok(), Some(map_unit_count));
    assert!(recorded_reduce_count >= 1);
    Ok(())
}

#[test]
fn digest_map_reduce_resume_after_map_failure_reuses_completed_map_units()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Digest reprise après panne Map", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source_path = directory.path().join("support-map-failure.txt");
    let source_text =
        "Une phrase pédagogique décrit un principe, son fonctionnement et son application. "
            .repeat(2_400);
    std::fs::write(&source_path, &source_text)?;
    app.ingest_add(
        &source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    let provider = PipelineCoverageDigestProvider::new(Some(2));
    let mut profile = ProviderProfile::new(
        "test-digest-map-resume-failure".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());

    assert!(
        app.run_digest(&session.id.short_ref(), Some(&packet.packet_id), &profile, &provider,)
            .is_err()
    );
    let candidates = app.list_resumable_digest_runs(10)?;
    assert_eq!(candidates.len(), 1);
    let candidate = &candidates[0];
    assert!(candidate.can_resume, "{:?}", candidate.unavailable_reason);
    assert_eq!(candidate.map_succeeded_count, 1);
    assert!(candidate.map_unit_count > 2);

    let resumed = app.resume_digest_run(&candidate.run_reference, &profile, &provider)?;
    assert_eq!(resumed.review_state, "needs_review");
    assert!(resumed.item_count > 0);
    let map_calls =
        provider.map_work_unit_ids.lock().map_err(|_| "journal Map de reprise empoisonné")?;
    assert_eq!(map_calls.iter().filter(|id| id.as_str() == "map-000001").count(), 1);
    assert_eq!(map_calls.iter().filter(|id| id.as_str() == "map-000002").count(), 2);
    drop(map_calls);

    let details = app.show_processing_job(&candidate.job_reference)?;
    assert_eq!(details.runs.len(), 2);
    assert_eq!(details.runs[0].state, nemo_domain::ProcessingRunState::Failed);
    assert_eq!(details.runs[1].state, nemo_domain::ProcessingRunState::Succeeded);
    assert_eq!(details.runs[1].attempt_number, 2);
    assert!(app.list_resumable_digest_runs(10)?.is_empty());
    Ok(())
}

#[test]
fn digest_map_operation_can_be_revalidated_locally_and_reused_on_resume()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Digest revalidation locale Map", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source_path = directory.path().join("support-local-map-revalidation.txt");
    let source_text =
        "Une phrase pédagogique décrit un principe, son fonctionnement et son application. "
            .repeat(2_400);
    std::fs::write(&source_path, &source_text)?;
    app.ingest_add(
        &source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    let provider = PipelineCoverageDigestProvider::new(None).with_invalid_map_evidence_call(2);
    let mut profile = ProviderProfile::new(
        "test-digest-local-map-revalidation".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());

    assert!(
        app.run_digest(&session.id.short_ref(), Some(&packet.packet_id), &profile, &provider)
            .is_err()
    );
    let candidates = app.list_resumable_digest_runs(10)?;
    assert_eq!(candidates.len(), 1);
    let candidate = &candidates[0];
    assert!(candidate.can_resume, "{:?}", candidate.unavailable_reason);
    assert_eq!(candidate.map_succeeded_count, 1);

    let operation = app
        .list_ai_operations()?
        .into_iter()
        .find(|operation| {
            operation.run_id.as_deref() == Some(candidate.run_id.as_str())
                && operation.operation_type == "digest_map:map-000002"
        })
        .ok_or_else(|| std::io::Error::other("opération Map invalide absente"))?;
    assert_eq!(operation.state, crate::AiOperationState::ValidationFailed);
    let inspection = app.inspect_ai_operation(&operation.operation_id)?;
    assert!(inspection.raw_response.is_some());
    let request_artifact = inspection
        .intermediate_results
        .iter()
        .find(|artifact| artifact.attempt == 1 && artifact.path.ends_with("/request.json"))
        .ok_or_else(|| std::io::Error::other("requête Map persistée absente"))?;
    let request: StructuredRequest = serde_json::from_value(request_artifact.value.clone())?;
    let prompt: serde_json::Value = serde_json::from_str(&request.user_prompt)?;
    let source_chunk = prompt["input_chunks"]
        .as_array()
        .and_then(|chunks| chunks.first())
        .ok_or_else(|| std::io::Error::other("chunk source de la requête Map absent"))?;
    let source_segment = source_chunk["segments"]
        .as_array()
        .and_then(|segments| {
            segments.iter().find(|segment| segment["overlap"].as_bool() == Some(false))
        })
        .ok_or_else(|| std::io::Error::other("segment source de la requête Map absent"))?;
    let chunk_id = source_chunk["chunk_id"]
        .as_str()
        .ok_or_else(|| std::io::Error::other("identifiant de chunk Map absent"))?;
    let excerpt = source_segment["text"]
        .as_str()
        .ok_or_else(|| std::io::Error::other("extrait source Map absent"))?
        .chars()
        .take(48)
        .collect::<String>();
    let raw_output = inspection
        .raw_response
        .as_ref()
        .and_then(|response| response["output_text"].as_str())
        .ok_or_else(|| std::io::Error::other("sortie brute Map absente"))?;
    let mut correction: serde_json::Value = serde_json::from_str(raw_output)?;
    correction["items"][0]["evidence"][0]["chunk_id"] =
        serde_json::Value::String(chunk_id.to_owned());
    correction["items"][0]["evidence"][0]["quote_or_excerpt"] = serde_json::Value::String(excerpt);
    app.correct_ai_operation(&operation.operation_id, &correction)?;

    let revalidated = app.retry_ai_operation_locally(&operation.operation_id)?;
    assert_eq!(revalidated.record.state, crate::AiOperationState::Completed);
    assert!(revalidated.validated_result.is_some());
    let resumable = app.list_resumable_digest_runs(10)?;
    assert_eq!(resumable.len(), 1);
    assert!(resumable[0].can_resume, "{:?}", resumable[0].unavailable_reason);
    assert_eq!(resumable[0].map_succeeded_count, 2);

    let recovery_provider = PipelineCoverageDigestProvider::new(None);
    let resumed =
        app.resume_digest_run(&resumable[0].run_reference, &profile, &recovery_provider)?;
    assert_eq!(resumed.review_state, "needs_review");
    assert!(
        !recovery_provider
            .map_work_unit_ids
            .lock()
            .map_err(|_| "journal Map local de reprise empoisonné")?
            .iter()
            .any(|work_unit_id| work_unit_id == "map-000002")
    );
    Ok(())
}

#[test]
fn digest_reduce_operation_can_be_revalidated_locally_and_reused_on_resume()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Digest revalidation locale Reduce", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source_path = directory.path().join("support-local-reduce-revalidation.txt");
    let source_text =
        "Une phrase pédagogique décrit un principe, son fonctionnement et son application. "
            .repeat(2_400);
    std::fs::write(&source_path, &source_text)?;
    app.ingest_add(
        &source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    let provider = PipelineCoverageDigestProvider::new(None).with_invalid_reduce_evidence_call(1);
    let mut profile = ProviderProfile::new(
        "test-digest-local-reduce-revalidation".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());

    assert!(
        app.run_digest(&session.id.short_ref(), Some(&packet.packet_id), &profile, &provider)
            .is_err()
    );
    let candidates = app.list_resumable_digest_runs(10)?;
    assert_eq!(candidates.len(), 1);
    let candidate = &candidates[0];
    assert!(candidate.can_resume, "{:?}", candidate.unavailable_reason);
    assert_eq!(candidate.map_succeeded_count, candidate.map_unit_count);

    let operation = app
        .list_ai_operations()?
        .into_iter()
        .find(|operation| {
            operation.run_id.as_deref() == Some(candidate.run_id.as_str())
                && operation.operation_type.starts_with("digest_reduce:")
                && operation.state == crate::AiOperationState::ValidationFailed
        })
        .ok_or_else(|| std::io::Error::other("opération Reduce invalide absente"))?;
    let failed_work_unit_id = operation
        .operation_type
        .rsplit(':')
        .next()
        .ok_or_else(|| std::io::Error::other("identifiant d'unité Reduce absent"))?
        .to_owned();
    let inspection = app.inspect_ai_operation(&operation.operation_id)?;
    assert!(inspection.raw_response.is_some());
    let request_artifact = inspection
        .intermediate_results
        .iter()
        .find(|artifact| artifact.attempt == 1 && artifact.path.ends_with("/request.json"))
        .ok_or_else(|| std::io::Error::other("requête Reduce persistée absente"))?;
    let request: StructuredRequest = serde_json::from_value(request_artifact.value.clone())?;
    let prompt: serde_json::Value = serde_json::from_str(&request.user_prompt)?;
    let correct_evidence = prompt["fragments"]
        .as_array()
        .and_then(|fragments| fragments.first())
        .and_then(|fragment| fragment["items"].as_array())
        .and_then(|items| items.first())
        .and_then(|item| item["evidence"].as_array())
        .and_then(|evidence| evidence.first())
        .cloned()
        .ok_or_else(|| std::io::Error::other("preuve source Reduce absente"))?;
    let raw_output = inspection
        .raw_response
        .as_ref()
        .and_then(|response| response["output_text"].as_str())
        .ok_or_else(|| std::io::Error::other("sortie brute Reduce absente"))?;
    let mut correction: serde_json::Value = serde_json::from_str(raw_output)?;
    correction["items"][0]["evidence"][0] = correct_evidence;
    app.correct_ai_operation(&operation.operation_id, &correction)?;

    let revalidated = app.retry_ai_operation_locally(&operation.operation_id)?;
    assert_eq!(revalidated.record.state, crate::AiOperationState::Completed);
    assert!(revalidated.validated_result.is_some());
    let resumable = app.list_resumable_digest_runs(10)?;
    assert_eq!(resumable.len(), 1);
    assert!(resumable[0].can_resume, "{:?}", resumable[0].unavailable_reason);

    let recovery_provider = PipelineCoverageDigestProvider::new(None);
    let resumed =
        app.resume_digest_run(&resumable[0].run_reference, &profile, &recovery_provider)?;
    assert_eq!(resumed.review_state, "needs_review");
    assert!(
        !recovery_provider
            .reduce_work_unit_ids
            .lock()
            .map_err(|_| "journal Reduce local de reprise empoisonné")?
            .iter()
            .any(|work_unit_id| work_unit_id == &failed_work_unit_id)
    );
    Ok(())
}

#[test]
fn digest_run_selects_map_reduce_from_the_active_provider_budget_even_with_large_context()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Digest limite single-shot", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source_path = directory.path().join("support-over-legacy-limit.txt");
    let source_text =
        "Une phrase pédagogique décrit un principe, son fonctionnement et son application. "
            .repeat(3_000);
    assert!(source_text.chars().count() > 180_000);
    std::fs::write(&source_path, &source_text)?;
    app.ingest_add(
        &source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    let provider = MapReduceDigestProvider {
        prompt_versions: std::sync::Mutex::new(Vec::new()),
        max_context_tokens: 1_000_000,
    };
    let mut profile = ProviderProfile::new(
        "test-large-context-map-reduce".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model-large-context".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
    profile.max_context_tokens = Some(1_000_000);
    profile.digest_budget_ratios.single_shot_input_context_divisor = 64;

    let outcome =
        app.run_digest(&session.id.short_ref(), Some(&packet.packet_id), &profile, &provider)?;
    assert_eq!(outcome.review_state, "needs_review");

    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(
        app.vault().resolve_relative(&outcome.manifest_path)?,
    )?)?;
    assert_eq!(manifest["generation_mode"], "map_reduce");
    assert!(manifest["map_unit_count"].as_u64().is_some_and(|count| count >= 1));

    let prompt_versions =
        provider.prompt_versions.lock().map_err(|_| "compteur de prompts empoisonné")?;
    assert!(prompt_versions.iter().any(|version| version == "digest-map-fragment-v4"));
    assert!(!prompt_versions.iter().any(|version| version == DIGEST_PROMPT_VERSION));
    Ok(())
}

#[test]
fn digest_run_selects_map_reduce_for_large_packets_and_persists_all_stages()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Digest Map Reduce", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source_path = directory.path().join("support-long.txt");
    let source_text =
        "Une phrase pédagogique décrit un principe, son fonctionnement et son application. "
            .repeat(1_800);
    std::fs::write(&source_path, &source_text)?;
    app.ingest_add(
        &source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    let provider = MapReduceDigestProvider {
        prompt_versions: std::sync::Mutex::new(Vec::new()),
        max_context_tokens: 32_768,
    };
    let mut profile = ProviderProfile::new(
        "test-map-reduce".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());

    let instructions = "Relie chaque idée aux exemples et garde les nuances.";
    let plan = app.inspect_digest_plan(
        &session.id.short_ref(),
        Some(&packet.packet_id),
        &profile,
        Some(instructions),
    )?;
    assert!(plan.user_instructions_tokens > 0);
    let outcome = app
        .run_digest_use_case(
            &crate::RunDigestInput {
                session_reference: session.id.short_ref(),
                packet_reference: Some(packet.packet_id.clone()),
                detail_level: crate::DigestDetailLevel::Detailed,
                user_instructions: Some(instructions.to_owned()),
            },
            &profile,
            &provider,
            &mut |_| {},
        )?
        .data;
    assert_eq!(outcome.review_state, "needs_review");
    assert!(outcome.item_count > 0);

    let run_operations = app
        .list_ai_operations()?
        .into_iter()
        .filter(|operation| operation.run_id.as_deref() == Some(outcome.run_id.as_str()))
        .collect::<Vec<_>>();
    let map_operations = run_operations
        .iter()
        .filter(|operation| operation.operation_type.starts_with("digest_map:"))
        .collect::<Vec<_>>();
    let reduce_operations = run_operations
        .iter()
        .filter(|operation| operation.operation_type.starts_with("digest_reduce:"))
        .collect::<Vec<_>>();
    assert!(!map_operations.is_empty(), "les opérations Map doivent être liées au run");
    assert!(!reduce_operations.is_empty(), "les opérations Reduce doivent être liées au run");
    for operation in map_operations.iter().chain(reduce_operations.iter()) {
        assert!(operation.attempts.iter().all(|attempt| {
            attempt.intermediate_paths.len() == 1
                && attempt.intermediate_paths[0].ends_with("/request.json")
        }));
        let inspection = app.inspect_ai_operation(&operation.operation_id)?;
        assert_eq!(inspection.intermediate_results.len(), operation.attempts.len());
        assert!(inspection.intermediate_results.iter().all(|artifact| {
            artifact.value.get("prompt_version").and_then(serde_json::Value::as_str).is_some()
                && artifact.value.get("user_prompt").and_then(serde_json::Value::as_str).is_some()
                && artifact
                    .value
                    .get("user_prompt")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|prompt| prompt.contains(instructions))
        }));
    }

    let manifest_absolute = app.vault().resolve_relative(&outcome.manifest_path)?;
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest_absolute)?)?;
    assert_eq!(manifest["generation_mode"], "map_reduce");
    assert!(manifest["pipeline_manifest_path"].as_str().is_some());
    assert!(manifest["map_unit_count"].as_u64().is_some_and(|count| count > 1));
    assert!(manifest["reduce_level_count"].as_u64().is_some_and(|count| count > 0));
    assert!(manifest["retry_stats"]["attempts"].as_u64().is_some_and(|count| count > 1));
    assert_eq!(manifest["retry_stats"]["retries"], 0);

    let request_absolute = app.vault().resolve_relative(&outcome.request_path)?;
    let request_index: serde_json::Value =
        serde_json::from_slice(&std::fs::read(request_absolute)?)?;
    let expected_budgets = profile.digest_token_budgets()?;
    assert_eq!(
        request_index["budgets"]["map_output_tokens"].as_u64(),
        Some(u64::from(expected_budgets.map_output_tokens)),
    );
    assert_eq!(
        request_index["budgets"]["reduce_output_tokens"].as_u64(),
        Some(u64::from(expected_budgets.reduce_output_tokens)),
    );
    assert_eq!(
        request_index["budgets"]["reduce_max_children"].as_u64(),
        Some(u64::from(expected_budgets.reduce_max_children)),
    );
    let reduce_units = request_index["reduce_units"]
        .as_array()
        .ok_or_else(|| std::io::Error::other("index Reduce absent"))?;
    assert!(!reduce_units.is_empty());
    assert!(reduce_units.iter().all(|entry| {
        entry["max_output_tokens"].as_u64().is_some_and(|tokens| {
            (u64::from(expected_budgets.reduce_output_tokens)
                ..=u64::from(expected_budgets.reduce_output_retry_cap))
                .contains(&tokens)
        })
    }));
    let map_units = request_index["map_units"]
        .as_array()
        .ok_or_else(|| std::io::Error::other("index Map absent"))?;
    assert!(map_units.len() > 1);
    assert!(map_units.iter().all(|entry| {
        entry["max_output_tokens"].as_u64().is_some_and(|tokens| {
            (u64::from(expected_budgets.map_output_tokens)
                ..=u64::from(expected_budgets.map_output_retry_cap))
                .contains(&tokens)
        })
    }));
    let response_absolute = app.vault().resolve_relative(&outcome.raw_response_path)?;
    let response_index: serde_json::Value =
        serde_json::from_slice(&std::fs::read(response_absolute)?)?;
    let responses = response_index["responses"]
        .as_array()
        .ok_or_else(|| std::io::Error::other("index réponses absent"))?;
    assert!(responses.iter().any(|entry| entry["stage"] == "map"));
    assert!(responses.iter().any(|entry| entry["stage"] == "reduce"));

    let pipeline_manifest_path = std::path::PathBuf::from(".nemo/digests/runs")
        .join(&outcome.session_id)
        .join(format!("run-{}/pipeline/manifest.json", outcome.run_id));
    let pipeline_manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(
        app.vault().resolve_relative(pipeline_manifest_path)?,
    )?)?;
    assert_eq!(pipeline_manifest["status"], "completed");

    let prompt_versions =
        provider.prompt_versions.lock().map_err(|_| "compteur de prompts empoisonné")?;
    assert!(prompt_versions.iter().any(|version| version == "digest-map-fragment-v4"));
    assert!(prompt_versions.iter().any(|version| version == "digest-reduce-fragment-v4"));
    Ok(())
}

#[test]
fn digest_run_persists_a_validated_immutable_run_for_review()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Digest exécutable", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source_path = directory.path().join("support.txt");
    let excerpt = "Définition de la régression linéaire.";
    std::fs::write(&source_path, excerpt)?;
    let material = app.ingest_add(
        &source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let second_source_path = directory.path().join("validation.txt");
    let second_excerpt = "La validation mesure la généralisation du modèle.";
    std::fs::write(&second_source_path, second_excerpt)?;
    let second_material = app.ingest_add(
        &second_source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    let output = serde_json::json!({
        "schema_version": 3,
        "items": [{
            "id": "definition-regression",
            "kind": "definition",
            "subtype": null,
            "content": "Définition de la régression linéaire.",
            "review_state": "needs_review",
            "topic_ids": [],
            "evidence": [{
                "resource_id": material.material.id.to_string(),
                "session_id": session.id.to_string(),
                "quote_or_excerpt": excerpt
            }],
            "latex": null,
            "explanation": null,
            "purposes": ["understand", "revise"],
            "importance": "essential",
            "presentation": {
                "compact": "Définition condensée de la régression linéaire.",
                "detailed": null
            },
            "origin": {
                "type": "source_extracted",
                "derived_from_item_ids": [],
                "instruction_ref": "user_instructions"
            }
        }, {
            "id": "summary-validation",
            "kind": "summary",
            "subtype": null,
            "content": "La validation mesure la généralisation du modèle.",
            "review_state": "needs_review",
            "topic_ids": [],
            "evidence": [{
                "resource_id": second_material.material.id.to_string(),
                "session_id": session.id.to_string(),
                "quote_or_excerpt": second_excerpt
            }],
            "latex": null,
            "explanation": null,
            "purposes": ["understand", "revise"],
            "importance": "essential",
            "presentation": {
                "compact": "La validation estime la généralisation.",
                "detailed": null
            },
            "origin": {
                "type": "source_extracted",
                "derived_from_item_ids": [],
                "instruction_ref": "user_instructions"
            }
        }]
    })
    .to_string();
    let provider = StaticDigestProvider { output };
    let mut profile = ProviderProfile::new(
        "test-compatible".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());

    let digest_input = crate::RunDigestInput {
        session_reference: session.id.short_ref(),
        packet_reference: Some(packet.packet_id.clone()),
        detail_level: crate::DigestDetailLevel::Detailed,
        user_instructions: Some("Priorise la distinction entre biais et variance.".to_owned()),
    };
    let mut progress_events = Vec::new();
    let first = app
        .run_digest_use_case(&digest_input, &profile, &provider, &mut |event| {
            progress_events.push(event)
        })?
        .data;
    assert!(progress_events.iter().any(|event| event.message == "Génération One-Shot"));
    assert!(progress_events.iter().any(|event| event.message.contains("Validation des éléments")));
    assert_eq!(first.review_state, "needs_review");
    assert_eq!(first.item_count, 2);
    let ai_operations = app
        .list_ai_operations()?
        .into_iter()
        .filter(|operation| operation.run_id.as_deref() == Some(first.run_id.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(ai_operations.len(), 1);
    let ai_operation = app.inspect_ai_operation(&ai_operations[0].operation_id)?;
    assert_eq!(ai_operation.record.operation_type, "digest_single_shot");
    assert_eq!(ai_operation.record.state, crate::AiOperationState::Completed);
    assert!(
        progress_events.iter().any(|event| {
            event.ai_operation_id.as_deref() == Some(ai_operation.record.operation_id.as_str())
                && event.run_id.as_deref() == Some(first.run_id.as_str())
        }),
        "la progression Digest doit exposer le ProcessingRun et l'opération IA persistés"
    );
    assert!(ai_operation.raw_response.is_some());
    assert!(ai_operation.parsed_result.is_some());
    assert!(ai_operation.validated_result.is_some());
    let request_artifact = ai_operation
        .intermediate_results
        .iter()
        .find(|artifact| artifact.path.ends_with("/request.json"))
        .ok_or_else(|| std::io::Error::other("requête One-Shot persistée absente"))?;
    let request: nemo_llm::StructuredRequest =
        serde_json::from_value(request_artifact.value.clone())?;
    assert!(
        request.user_prompt.contains(
            "\"user_instructions\": \"Priorise la distinction entre biais et variance.\""
        )
    );
    for path in
        [&first.digest_path, &first.raw_response_path, &first.request_path, &first.manifest_path]
    {
        assert!(app.vault().resolve_relative(path)?.is_file());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let run_directory = app.vault().resolve_relative(
            std::path::PathBuf::from(".nemo/digests/runs")
                .join(&first.session_id)
                .join(format!("run-{}", first.run_id)),
        )?;
        assert_eq!(std::fs::metadata(&run_directory)?.permissions().mode() & 0o777, 0o700);
        for path in [
            &first.digest_path,
            &first.raw_response_path,
            &first.request_path,
            &first.manifest_path,
        ] {
            let absolute = app.vault().resolve_relative(path)?;
            assert_eq!(std::fs::metadata(absolute)?.permissions().mode() & 0o777, 0o600);
        }
        let instructions_path = run_directory.join("user-instructions.txt");
        assert_eq!(std::fs::metadata(instructions_path)?.permissions().mode() & 0o777, 0o600);
    }
    let manifest_path = app.vault().resolve_relative(&first.manifest_path)?;
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest_path)?)?;
    assert_eq!(manifest["status"], "needs_review");
    assert_eq!(manifest["validation_state"], "valid");
    assert_eq!(manifest["retry_policy"]["max_attempts"], 3);
    assert!(manifest["retry_stats"]["attempts"].as_u64().is_some_and(|count| count >= 1));
    assert_eq!(manifest["retry_stats"]["retries"], 0);
    assert_eq!(manifest["digest_schema_version"].as_u64(), Some(3));
    assert_eq!(manifest["generation_mode"], "single_shot");
    let instruction_path = manifest["files"]["user_instructions"]
        .as_str()
        .ok_or_else(|| std::io::Error::other("snapshot d'instructions absent"))?;
    let instruction_bytes = std::fs::read(app.vault().resolve_relative(instruction_path)?)?;
    assert_eq!(
        std::str::from_utf8(&instruction_bytes)?,
        "Priorise la distinction entre biais et variance."
    );
    assert_eq!(
        manifest["user_instructions_sha256"],
        hex::encode(sha2::Sha256::digest(&instruction_bytes))
    );
    assert_eq!(
        manifest["user_instructions_bytes"].as_u64(),
        Some(u64::try_from(instruction_bytes.len())?)
    );
    let calibration_path = super::digest_calibration_path(
        profile.kind.as_str(),
        &profile.model,
        &profile.digest_tokenizer_id(),
    );
    let calibration_absolute = app.vault().resolve_relative(&calibration_path)?;
    let calibration: super::DigestCalibrationArtifact =
        serde_json::from_slice(&std::fs::read(calibration_absolute)?)?;
    assert_eq!(calibration.records.len(), 1);
    assert_eq!(calibration.records[0].stage, "single_shot");
    let diagnostics = app.digest_run_diagnostics(&first.run_reference)?;
    assert_eq!(diagnostics["usage_attempts"].as_array().map(Vec::len), Some(1));
    assert!(diagnostics["calibration"].as_array().is_some_and(|entries| !entries.is_empty()));
    let (calibrated_profile, calibration_p95) =
        super::apply_digest_calibration(app.vault(), &profile)?;
    assert!(calibration_p95.is_some());
    assert!(
        calibrated_profile.model_contract.output_estimation.expected_output_percent_of_input
            >= profile.model_contract.output_estimation.expected_output_percent_of_input
    );

    let review = app.load_digest_review(&first.run_reference)?;
    assert_eq!(review.items.len(), 2);
    assert_eq!(
        review.items[0].item.purposes,
        vec![nemo_llm::DigestPurpose::Understand, nemo_llm::DigestPurpose::Revise,]
    );
    assert_eq!(review.items[0].item.importance, Some(nemo_llm::DigestImportance::Essential));
    assert_eq!(
        review.items[0].item.presentation.as_ref().and_then(|value| value.compact.as_deref()),
        Some("Définition condensée de la régression linéaire."),
    );
    app.review_digest_item(
        &first.run_reference,
        "definition-regression",
        super::DigestReviewDecision::Approve,
        None,
    )?;
    app.review_digest_item(
        &first.run_reference,
        "summary-validation",
        super::DigestReviewDecision::Approve,
        None,
    )?;
    let export_options = nemo_export::SelectionOptions {
        profile: nemo_export::PdfProfile::Complete,
        include: None,
        exclude: None,
        detail_level: nemo_export::DetailLevel::Standard,
    };
    let export_document =
        app.build_digest_export_document(&session.id.short_ref(), &export_options)?;
    let exported_items =
        export_document.sections.iter().flat_map(|section| &section.items).collect::<Vec<_>>();
    assert_eq!(exported_items.len(), 2);
    assert!(exported_items.iter().any(|item| {
        item.id == "definition-regression"
            && item.evidence.len() == 1
            && item.evidence[0].resource_title.as_deref() == Some("support.txt")
    }));
    assert!(exported_items.iter().any(|item| {
        item.id == "summary-validation"
            && item.evidence.len() == 1
            && item.evidence[0].resource_title.as_deref() == Some("validation.txt")
    }));

    let first_resource_refs = vec![material.material.id.short_ref()];
    let first_resource_document = app.build_digest_export_document_with_resources(
        &session.id.short_ref(),
        None,
        &first_resource_refs,
        &export_options,
    )?;
    let first_resource_items = first_resource_document
        .sections
        .iter()
        .flat_map(|section| &section.items)
        .collect::<Vec<_>>();
    assert_eq!(first_resource_items.len(), 1);
    assert_eq!(first_resource_items[0].id, "definition-regression");
    assert_eq!(first_resource_items[0].evidence[0].resource_id, material.material.id.to_string());

    let second_resource_refs = vec![second_material.material.id.short_ref()];
    let second_resource_document = app.build_digest_export_document_with_resources(
        &session.id.short_ref(),
        None,
        &second_resource_refs,
        &export_options,
    )?;
    let second_resource_items = second_resource_document
        .sections
        .iter()
        .flat_map(|section| &section.items)
        .collect::<Vec<_>>();
    assert_eq!(second_resource_items.len(), 1);
    assert_eq!(second_resource_items[0].id, "summary-validation");
    assert_eq!(
        second_resource_items[0].evidence[0].resource_id,
        second_material.material.id.to_string()
    );

    let first_resource_catalog = app.load_digest_export_catalog_with_resources(
        &session.id.short_ref(),
        None,
        &first_resource_refs,
    )?;
    assert_eq!(first_resource_catalog.catalog.approved_item_count, 1);
    assert_eq!(first_resource_catalog.catalog.count(nemo_export::ElementCategory::Definition), 1);
    let second_resource_catalog = app.load_digest_export_catalog_with_resources(
        &session.id.short_ref(),
        None,
        &second_resource_refs,
    )?;
    assert_eq!(second_resource_catalog.catalog.approved_item_count, 1);
    assert_eq!(second_resource_catalog.catalog.count(nemo_export::ElementCategory::Summary), 1);

    let later_source_path = directory.path().join("later-source.txt");
    std::fs::write(&later_source_path, "Une ressource ajoutée après le run.")?;
    let later_material = app.ingest_add(
        &later_source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    assert!(
        app.build_digest_export_document_with_resources(
            &session.id.short_ref(),
            None,
            &[later_material.material.id.short_ref()],
            &export_options,
        )
        .is_err()
    );
    assert!(
        app.build_digest_export_document_with_resources(
            &session.id.short_ref(),
            None,
            &[material.material.id.short_ref(), material.material.id.short_ref()],
            &export_options,
        )
        .is_err()
    );
    let other_session = app.create_session(&course.id.short_ref(), None, None)?;
    assert!(
        app.build_digest_export_document_with_resources(
            &other_session.id.short_ref(),
            Some(&first.run_reference),
            &[],
            &export_options,
        )
        .is_err()
    );

    let job = app.show_processing_job(&first.job_reference)?;
    assert_eq!(job.job.state, JobState::Succeeded);
    assert_eq!(job.runs.len(), 1);
    assert_eq!(job.runs[0].validation_state, RunValidationState::Valid);

    let second = app.run_digest(&session.id.short_ref(), None, &profile, &provider)?;
    assert_ne!(first.run_id, second.run_id);
    assert_ne!(first.digest_path, second.digest_path);
    let latest_catalog = app.load_digest_export_catalog(&session.id.short_ref())?;
    assert_eq!(latest_catalog.run_reference, second.run_reference);

    let historical_document = app.build_digest_export_document_with_resources(
        &session.id.short_ref(),
        Some(&first.run_reference),
        &first_resource_refs,
        &export_options,
    )?;
    assert_eq!(historical_document.metadata.digest_run_ref, first.run_reference);
    Ok(())
}

#[test]
fn digest_extracts_unanswered_source_questions_as_drafts_and_deduplicates_by_fingerprint()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Questions de sources", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source_path = directory.path().join("exercice.txt");
    let source_text = "QUESTION: Que faut-il calculer ?\nAucune solution n'est fournie.";
    std::fs::write(&source_path, source_text)?;
    let material = app.ingest_add(
        &source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    let digest_output = serde_json::json!({
        "schema_version": 3,
        "items": [{
            "id": "source-exercise-summary",
            "kind": "summary",
            "subtype": null,
            "content": "Le support contient un exercice ouvert.",
            "review_state": "needs_review",
            "topic_ids": [],
            "evidence": [{
                "resource_id": material.material.id.to_string(),
                "session_id": session.id.to_string(),
                "quote_or_excerpt": "QUESTION: Que faut-il calculer ?"
            }],
            "latex": null,
            "explanation": null,
            "purposes": ["understand"],
            "importance": "important",
            "presentation": {"compact": null, "detailed": null},
            "origin": {
                "type": "source_extracted",
                "derived_from_item_ids": [],
                "instruction_ref": null
            }
        }]
    })
    .to_string();
    let provider = SourceQuestionDigestProvider { digest_output, fail_enrichment: false };
    let mut profile = ProviderProfile::new(
        "source-question-test".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());

    let first = app.run_digest(&session.id.short_ref(), None, &profile, &provider)?;
    assert_eq!(first.source_questions_created_count, 1);
    assert_eq!(first.source_questions_revised_count, 0);
    assert_eq!(first.enriched_item_count, 0);
    let questions =
        app.list_questions(Some(&course.id.short_ref()), Some(QuestionState::Draft), 10)?;
    assert_eq!(questions.len(), 1);
    assert_eq!(questions[0].question.question_type, QuestionType::OpenQuestion);
    assert_eq!(questions[0].question.active_version_id, None);
    let first_version = app
        .repository
        .list_question_versions(questions[0].question.id)?
        .into_iter()
        .next()
        .ok_or_else(|| std::io::Error::other("version source absente"))?;
    assert_eq!(first_version.payload.origin, QuestionOrigin::SourceExtracted);
    assert_eq!(first_version.payload.answer_status, QuestionAnswerStatus::NotInSource);
    assert!(!first_version.payload.is_gradable());
    assert_eq!(first_version.payload.evidence[0].source_revision_id, None);

    let second = app.run_digest(&session.id.short_ref(), None, &profile, &provider)?;
    assert_eq!(second.source_questions_created_count, 0);
    assert_eq!(second.source_questions_revised_count, 1);
    let questions =
        app.list_questions(Some(&course.id.short_ref()), Some(QuestionState::Draft), 10)?;
    assert_eq!(questions.len(), 1);
    let versions = app.repository.list_question_versions(questions[0].question.id)?;
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].payload.source_run_ids.len(), 2);
    let iteration = app.start_question_review_iteration(Some(&course.id.short_ref()))?;
    assert_eq!(iteration.items.len(), 1);
    assert_eq!(iteration.items[0].item_ref, versions[0].id.to_string());
    Ok(())
}

#[test]
fn explicit_out_of_source_instruction_creates_linked_unprovenanced_enrichment()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Enrichissement explicite", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source_path = directory.path().join("source.txt");
    let quote = "QUESTION: Que faut-il calculer ?";
    std::fs::write(&source_path, quote)?;
    let material = app.ingest_add(
        &source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    let digest_output = serde_json::json!({
        "schema_version": 3,
        "items": [{
            "id": "source-summary",
            "kind": "summary",
            "subtype": null,
            "content": "Le support demande un calcul.",
            "review_state": "needs_review",
            "topic_ids": [],
            "evidence": [{
                "resource_id": material.material.id.to_string(),
                "session_id": session.id.to_string(),
                "quote_or_excerpt": quote
            }],
            "latex": null,
            "explanation": null,
            "purposes": ["understand"],
            "importance": "important",
            "presentation": {"compact": null, "detailed": null},
            "origin": {
                "type": "source_extracted",
                "derived_from_item_ids": [],
                "instruction_ref": null
            }
        }]
    })
    .to_string();
    let provider = SourceQuestionDigestProvider { digest_output, fail_enrichment: false };
    let mut profile = ProviderProfile::new(
        "explicit-enrichment-test".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
    let instructions =
        "Ajoute un complément pédagogique hors des sources sous forme d'une analogie.";
    let outcome = app
        .run_digest_use_case(
            &crate::RunDigestInput {
                session_reference: session.id.short_ref(),
                packet_reference: Some(packet.packet_id),
                detail_level: crate::DigestDetailLevel::Detailed,
                user_instructions: Some(instructions.to_owned()),
            },
            &profile,
            &provider,
            &mut |_| {},
        )?
        .data;
    assert_eq!(outcome.enriched_item_count, 1);
    let run_directory = app.vault().resolve_relative(
        PathBuf::from(".nemo/digests/runs")
            .join(&outcome.session_id)
            .join(format!("run-{}", outcome.run_id)),
    )?;
    let digest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(run_directory.join("digest.json"))?)?;
    let enriched = digest["items"]
        .as_array()
        .and_then(|items| items.iter().find(|item| item["id"] == "digest-enrich-000001"))
        .ok_or_else(|| std::io::Error::other("complément enrichi absent"))?;
    assert_eq!(enriched["origin"]["type"], "ai_enriched");
    assert_eq!(enriched["origin"]["derived_from_item_ids"][0], "source-summary");
    assert_eq!(enriched["evidence"], serde_json::json!([]));
    assert_eq!(enriched["review_state"], "needs_review");
    assert_eq!(
        digest["items"][0]["origin"]["type"], "source_extracted",
        "l'enrichissement reste un élément séparé"
    );
    let iteration = app.start_digest_review_iteration(&outcome.run_reference)?;
    let enriched_review_item = iteration
        .items
        .iter()
        .find(|item| item.item_ref == "digest-enrich-000001")
        .ok_or_else(|| std::io::Error::other("complément absent de l'itération de revue"))?;
    assert_eq!(enriched_review_item.details["origin"]["type"], "ai_enriched");
    assert_eq!(
        enriched_review_item.details["origin"]["derived_from_item_ids"][0],
        "source-summary"
    );
    app.review_digest_item(
        &outcome.run_reference,
        "digest-enrich-000001",
        crate::DigestReviewDecision::Approve,
        None,
    )?;
    let adoption = app.adopt_digest_notes(&outcome.run_reference)?;
    let notes_path = app.vault().resolve_relative(PathBuf::from(&adoption.path))?;
    let notes = std::fs::read_to_string(notes_path)?;
    assert!(notes.contains("Complément généré par Nemo — non présent dans les sources"));
    assert!(notes.contains("Éléments sources liés"));
    assert!(notes.contains("source-summary"));
    Ok(())
}

#[test]
fn failed_enrichment_keeps_source_questions_and_records_failed_run()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Échec enrichissement", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source_path = directory.path().join("source.txt");
    let quote = "QUESTION: Que faut-il calculer ?";
    std::fs::write(&source_path, quote)?;
    let material = app.ingest_add(
        &source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    let digest_output = serde_json::json!({
        "schema_version": 3,
        "items": [{
            "id": "source-summary",
            "kind": "summary",
            "subtype": null,
            "content": "Le support demande un calcul.",
            "review_state": "needs_review",
            "topic_ids": [],
            "evidence": [{
                "resource_id": material.material.id.to_string(),
                "session_id": session.id.to_string(),
                "quote_or_excerpt": quote
            }],
            "latex": null,
            "explanation": null,
            "purposes": ["understand"],
            "importance": "important",
            "presentation": {"compact": null, "detailed": null},
            "origin": {
                "type": "source_extracted",
                "derived_from_item_ids": [],
                "instruction_ref": null
            }
        }]
    })
    .to_string();
    let provider = SourceQuestionDigestProvider { digest_output, fail_enrichment: true };
    let mut profile = ProviderProfile::new(
        "failed-enrichment-test".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());

    let result = app.run_digest_use_case(
        &crate::RunDigestInput {
            session_reference: session.id.short_ref(),
            packet_reference: Some(packet.packet_id),
            detail_level: crate::DigestDetailLevel::Detailed,
            user_instructions: Some(
                "Ajoute un complément pédagogique hors des sources.".to_owned(),
            ),
        },
        &profile,
        &provider,
        &mut |_| {},
    );
    assert!(result.is_err());

    let questions =
        app.list_questions(Some(&course.id.short_ref()), Some(QuestionState::Draft), 10)?;
    assert_eq!(questions.len(), 1);
    let runs_directory = app
        .vault()
        .resolve_relative(PathBuf::from(".nemo/digests/runs").join(session.id.to_string()))?;
    let run_directory = std::fs::read_dir(runs_directory)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("run-"))
        })
        .ok_or_else(|| std::io::Error::other("répertoire du run en échec absent"))?;
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(run_directory.join("manifest.json"))?)?;
    assert_eq!(manifest["status"], "failed");
    assert_eq!(manifest["failure_stage"], "enrichment");
    assert!(run_directory.join("source-questions/manifest.json").is_file());
    assert!(run_directory.join("enrichment/failure.json").is_file());
    Ok(())
}

#[test]
fn digest_run_diff_compares_previous_success_and_source_coverage()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Comparaison des digests", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;

    let first_source_text = "La régression décrit une relation entre variables.";
    let second_source_text = "La validation mesure la généralisation du modèle.";
    let first_source_path = directory.path().join("regression.txt");
    let second_source_path = directory.path().join("validation.txt");
    std::fs::write(&first_source_path, first_source_text)?;
    std::fs::write(&second_source_path, second_source_text)?;
    let first_source = app.ingest_add(
        &first_source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let second_source = app.ingest_add(
        &second_source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    let first_evidence = serde_json::json!([{
        "resource_id": first_source.material.id.to_string(),
        "session_id": session.id.to_string(),
        "quote_or_excerpt": first_source_text
    }]);
    let second_evidence = serde_json::json!([{
        "resource_id": second_source.material.id.to_string(),
        "session_id": session.id.to_string(),
        "quote_or_excerpt": second_source_text
    }]);
    let mut profile = ProviderProfile::new(
        "diff-compatible".to_owned(),
        ProviderKind::OpenAiCompatible,
        "diff-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());

    let first_provider = StaticDigestProvider {
        output: serde_json::json!({
            "schema_version": 1,
            "items": [
                {
                    "id": "definition-regression",
                    "kind": "definition",
                    "content": "Définition initiale de la régression.",
                    "review_state": "needs_review",
                    "topic_ids": [],
                    "evidence": first_evidence.clone()
                },
                {
                    "id": "summary-validation",
                    "kind": "summary",
                    "content": "Résumé conservé.",
                    "review_state": "needs_review",
                    "topic_ids": [],
                    "evidence": first_evidence.clone()
                },
                {
                    "id": "example-obsolete",
                    "kind": "example",
                    "content": "Ancien exemple.",
                    "review_state": "needs_review",
                    "topic_ids": [],
                    "evidence": first_evidence.clone()
                }
            ]
        })
        .to_string(),
    };
    let first_run = app.run_digest(
        &session.id.short_ref(),
        Some(&packet.packet_id),
        &profile,
        &first_provider,
    )?;
    assert!(app.diff_digest_runs(&first_run.run_reference).is_err());

    // Une tentative invalide intercalée ne doit jamais devenir la base du diff.
    let failed_provider = StaticDigestProvider { output: "{ invalid json".to_owned() };
    assert!(
        app.run_digest(
            &session.id.short_ref(),
            Some(&packet.packet_id),
            &profile,
            &failed_provider,
        )
        .is_err()
    );

    let second_provider = StaticDigestProvider {
        output: serde_json::json!({
            "schema_version": 1,
            "items": [
                {
                    "id": "definition-regression",
                    "kind": "definition",
                    "content": "Définition révisée de la régression.",
                    "review_state": "needs_review",
                    "topic_ids": [],
                    "evidence": second_evidence.clone()
                },
                {
                    "id": "summary-validation",
                    "kind": "summary",
                    "content": "Résumé conservé.",
                    "review_state": "needs_review",
                    "topic_ids": [],
                    "evidence": first_evidence
                },
                {
                    "id": "exercise-validation",
                    "kind": "exercise",
                    "content": "Nouvel exercice de validation.",
                    "review_state": "needs_review",
                    "topic_ids": [],
                    "evidence": second_evidence
                }
            ]
        })
        .to_string(),
    };
    let second_run = app.run_digest(
        &session.id.short_ref(),
        Some(&packet.packet_id),
        &profile,
        &second_provider,
    )?;

    let first_digest_path = directory.path().join("vault").join(&first_run.digest_path);
    let second_digest_path = directory.path().join("vault").join(&second_run.digest_path);
    let first_digest_before = std::fs::read(&first_digest_path)?;
    let second_digest_before = std::fs::read(&second_digest_path)?;
    let context_before = app.current_context()?;
    let diff = app.diff_digest_runs(&second_run.run_reference)?;
    let explicit_diff = app
        .diff_digest_runs_use_case(&crate::DiffDigestRunsInput {
            run_reference: second_run.run_reference.clone(),
            against_run_reference: Some(first_run.run_reference.clone()),
        })?
        .data;
    assert_eq!(explicit_diff, diff);
    assert!(
        app.diff_digest_runs_use_case(&crate::DiffDigestRunsInput {
            run_reference: first_run.run_reference.clone(),
            against_run_reference: Some(second_run.run_reference.clone()),
        })
        .is_err()
    );
    assert_eq!(app.current_context()?, context_before);
    assert_eq!(std::fs::read(&first_digest_path)?, first_digest_before);
    assert_eq!(std::fs::read(&second_digest_path)?, second_digest_before);

    let other_session = app.create_session(&course.id.short_ref(), None, None)?;
    let other_source_text = "Une ressource indépendante pour une autre séance.";
    let other_source_path = directory.path().join("independent-session.txt");
    std::fs::write(&other_source_path, other_source_text)?;
    let other_source = app.ingest_add(
        &other_source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&other_session.id.short_ref()),
    )?;
    let other_packet =
        app.prepare_digest_context(&other_session.id.short_ref(), false, "fra+eng", &[])?;
    let other_provider = StaticDigestProvider {
        output: serde_json::json!({
            "schema_version": 1,
            "items": [{
                "id": "independent-session-item",
                "kind": "definition",
                "content": "Définition propre à une autre séance.",
                "review_state": "needs_review",
                "topic_ids": [],
                "evidence": [{
                    "resource_id": other_source.material.id.to_string(),
                    "session_id": other_session.id.to_string(),
                    "quote_or_excerpt": other_source_text
                }]
            }]
        })
        .to_string(),
    };
    let other_run = app.run_digest(
        &other_session.id.short_ref(),
        Some(&other_packet.packet_id),
        &profile,
        &other_provider,
    )?;
    assert!(
        app.diff_digest_runs_use_case(&crate::DiffDigestRunsInput {
            run_reference: second_run.run_reference.clone(),
            against_run_reference: Some(other_run.run_reference),
        })
        .is_err()
    );

    assert_eq!(diff.previous_run.run_id, first_run.run_id);
    assert_eq!(diff.current_run.run_id, second_run.run_id);
    assert_eq!(
        diff.added_items.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(),
        vec!["exercise-validation"]
    );
    assert_eq!(
        diff.removed_items.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(),
        vec!["example-obsolete"]
    );
    assert_eq!(diff.changed_items.len(), 1);
    assert_eq!(diff.changed_items[0].item_id, "definition-regression");
    assert_eq!(diff.changed_items[0].changed_fields, vec!["content", "evidence"]);
    assert_eq!(diff.unchanged_items, 1);

    assert_eq!(diff.source_coverage.before.available_source_ids.len(), 2);
    assert_eq!(diff.source_coverage.after.available_source_ids.len(), 2);
    assert_eq!(
        diff.source_coverage.before.cited_source_ids,
        vec![first_source.material.id.to_string()]
    );
    assert_eq!(diff.source_coverage.after.cited_source_ids.len(), 2);
    assert_eq!(
        diff.source_coverage.newly_cited_source_ids,
        vec![second_source.material.id.to_string()]
    );
    assert_eq!(diff.source_coverage.before.coverage_percent, Some(50));
    assert_eq!(diff.source_coverage.after.coverage_percent, Some(100));
    assert_eq!(diff.source_coverage.before.evidence_reference_count, 3);
    assert_eq!(diff.source_coverage.after.evidence_reference_count, 3);
    assert!(diff.source_coverage.evidence_count_deltas.iter().any(|delta| {
        delta.resource_id == first_source.material.id.to_string()
            && delta.before_count == 3
            && delta.after_count == 1
            && delta.delta == -2
    }));
    assert!(diff.source_coverage.evidence_count_deltas.iter().any(|delta| {
        delta.resource_id == second_source.material.id.to_string()
            && delta.before_count == 0
            && delta.after_count == 2
            && delta.delta == 2
    }));
    Ok(())
}

#[test]
fn digest_review_is_versioned_and_adopts_only_approved_items()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Revue du digest", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source_path = directory.path().join("support.txt");
    let excerpt = "La régression linéaire estime une relation entre variables.";
    std::fs::write(&source_path, excerpt)?;
    let material = app.ingest_add(
        &source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    let evidence = serde_json::json!([{
        "resource_id": material.material.id.to_string(),
        "session_id": session.id.to_string(),
        "quote_or_excerpt": excerpt
    }]);
    let output = serde_json::json!({
        "schema_version": 1,
        "items": [
            {
                "id": "definition-regression",
                "kind": "definition",
                "content": "Définition initiale générée.",
                "review_state": "needs_review",
                "topic_ids": [],
                "evidence": evidence.clone()
            },
            {
                "id": "summary-regression",
                "kind": "summary",
                "content": "Résumé à rejeter.",
                "review_state": "needs_review",
                "topic_ids": [],
                "evidence": evidence
            }
        ]
    })
    .to_string();
    let provider = StaticDigestProvider { output };
    let mut profile = ProviderProfile::new(
        "review-compatible".to_owned(),
        ProviderKind::OpenAiCompatible,
        "review-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
    let run =
        app.run_digest(&session.id.short_ref(), Some(&packet.packet_id), &profile, &provider)?;
    let digest_path = app.vault().resolve_relative(&run.digest_path)?;
    let immutable_digest_before = std::fs::read(&digest_path)?;
    let manifest_path = app.vault().resolve_relative(&run.manifest_path)?;
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(&manifest_path)?)?;
    let digest_fingerprint = Vault::fingerprint_file(&digest_path)?;
    assert_eq!(manifest["digest_sha256"].as_str(), Some(digest_fingerprint.sha256.as_str()));

    let review_schema: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../schemas/digest-review-snapshot.schema.json"
    ))?;
    assert_eq!(review_schema["properties"]["artifact_kind"]["const"], "digest_review_snapshot");

    let initial = app.load_digest_review(&run.run_reference)?;
    assert_eq!(initial.review_revision, 0);
    assert_eq!(initial.pending_count, 2);
    assert_eq!(initial.approved_count, 0);
    let initial_catalog = app.load_digest_export_catalog(&session.id.short_ref())?;
    assert_eq!(initial_catalog.run_reference, run.run_reference);
    assert_eq!(initial_catalog.catalog.approved_item_count, 0);
    assert_eq!(initial_catalog.catalog.pending_item_count, 2);
    assert!(initial_catalog.catalog.entries.is_empty());
    assert!(app.adopt_digest_notes(&run.run_reference).is_err());

    let edit = app.edit_digest_item_fields(
        &run.run_reference,
        "definition-regression",
        Some("Définition corrigée et vérifiée par l'utilisateur."),
        Some(r"\hat{y} = \beta_0 + \beta_1 x"),
        Some("La pente et l'ordonnée à l'origine sont estimées depuis les observations."),
    )?;
    assert_eq!(edit.review_revision, 1);
    assert_eq!(edit.review_state, "needs_review");
    let after_edit = app.load_digest_review(&run.run_reference)?;
    assert_eq!(
        after_edit.items[0].item.content,
        "Définition corrigée et vérifiée par l'utilisateur."
    );
    assert_eq!(after_edit.items[0].item.latex.as_deref(), Some(r"\hat{y} = \beta_0 + \beta_1 x"));
    assert_eq!(
        after_edit.items[0].item.explanation.as_deref(),
        Some("La pente et l'ordonnée à l'origine sont estimées depuis les observations.")
    );
    assert_eq!(after_edit.items[0].review_state, "needs_review");

    assert!(
        app.edit_digest_item_fields(
            &run.run_reference,
            "definition-regression",
            Some("Définition corrigée et vérifiée par l'utilisateur."),
            None,
            None,
        )
        .is_err()
    );
    let approval = app.review_digest_item(
        &run.run_reference,
        "definition-regression",
        super::DigestReviewDecision::Approve,
        None,
    )?;
    assert_eq!(approval.review_revision, 2);
    let rejection = app.review_digest_item(
        &run.run_reference,
        "summary-regression",
        super::DigestReviewDecision::Reject,
        Some("affirmation insuffisamment étayée"),
    )?;
    assert_eq!(rejection.review_revision, 3);
    let reviewed_catalog = app.load_digest_export_catalog(&session.id.short_ref())?;
    assert_eq!(reviewed_catalog.review_revision, 3);
    assert_eq!(reviewed_catalog.catalog.approved_item_count, 1);
    assert_eq!(reviewed_catalog.catalog.rejected_item_count, 1);
    assert_eq!(reviewed_catalog.catalog.entries.len(), 1);
    assert_eq!(reviewed_catalog.catalog.entries[0].category.as_str(), "definition");
    let export_options = nemo_export::SelectionOptions::parse(
        nemo_export::PdfProfile::Complete,
        Some("definition"),
        None,
        nemo_export::DetailLevel::Standard,
    )?;
    let export_document =
        app.build_digest_export_document(&session.id.short_ref(), &export_options)?;
    assert_eq!(export_document.metadata.review_revision, 3);
    assert_eq!(export_document.metadata.course_title.as_deref(), Some("Revue du digest"));
    assert_eq!(export_document.sections.len(), 1);
    assert_eq!(export_document.sections[0].items.len(), 1);
    assert_eq!(
        export_document.sections[0].items[0].content,
        "Définition corrigée et vérifiée par l'utilisateur."
    );

    // Une correction après approbation réouvre l'élément et conserve les autres corrections.
    let reopened = app.edit_digest_item_fields(
        &run.run_reference,
        "definition-regression",
        Some("Définition finale révisée après approbation."),
        None,
        None,
    )?;
    assert_eq!(reopened.review_revision, 4);
    assert_eq!(reopened.review_state, "needs_review");
    let reopened_review = app.load_digest_review(&run.run_reference)?;
    assert_eq!(reopened_review.items[0].review_state, "needs_review");
    assert_eq!(
        reopened_review.items[0].item.latex.as_deref(),
        Some(r"\hat{y} = \beta_0 + \beta_1 x")
    );
    assert_eq!(
        reopened_review.items[0].item.explanation.as_deref(),
        Some("La pente et l'ordonnée à l'origine sont estimées depuis les observations.")
    );
    assert_eq!(reopened_review.items[1].review_state, "rejected");
    assert_eq!(
        reopened_review.items[1].review_reason.as_deref(),
        Some("affirmation insuffisamment étayée")
    );

    let final_approval = app.review_digest_item(
        &run.run_reference,
        "definition-regression",
        super::DigestReviewDecision::Approve,
        None,
    )?;
    assert_eq!(final_approval.review_revision, 5);
    let first_adoption = app.adopt_digest_notes(&run.run_reference)?;
    assert_eq!(first_adoption.approved_items, 1);
    assert_eq!(first_adoption.review_revision, 5);
    let first_note_path = app.vault().resolve_relative(&first_adoption.path)?;
    let first_markdown = std::fs::read_to_string(&first_note_path)?;
    assert!(first_markdown.contains("Définition finale révisée après approbation."));
    assert!(first_markdown.contains(r"\hat{y} = \beta_0 + \beta_1 x"));
    assert!(!first_markdown.contains("Résumé à rejeter."));

    // Modifier un élément rejeté le remet en attente et efface le motif devenu obsolète.
    let summary_edit = app.edit_digest_item_fields(
        &run.run_reference,
        "summary-regression",
        Some("Résumé corrigé, en attente d'une nouvelle approbation."),
        None,
        None,
    )?;
    assert_eq!(summary_edit.review_revision, 6);
    let reviewed = app.load_digest_review(&run.run_reference)?;
    assert_eq!(reviewed.review_revision, 6);
    assert_eq!(reviewed.approved_count, 1);
    assert_eq!(reviewed.rejected_count, 0);
    assert_eq!(reviewed.pending_count, 1);
    assert_eq!(reviewed.items[1].review_state, "needs_review");
    assert_eq!(reviewed.items[1].review_reason, None);
    assert_eq!(std::fs::read(&digest_path)?, immutable_digest_before);

    // Une nouvelle adoption produit une nouvelle note, sans modifier la version précédente.
    let adopted = app.adopt_digest_notes(&run.run_reference)?;
    assert_eq!(adopted.approved_items, 1);
    assert_eq!(adopted.review_revision, 6);
    assert_ne!(adopted.path, first_adoption.path);
    assert_eq!(std::fs::read_to_string(&first_note_path)?, first_markdown);
    let note_path = app.vault().resolve_relative(&adopted.path)?;
    let markdown = std::fs::read_to_string(note_path)?;
    assert!(markdown.contains("Définition finale révisée après approbation."));
    assert!(markdown.contains(r"\hat{y} = \beta_0 + \beta_1 x"));
    assert!(
        markdown
            .contains("La pente et l'ordonnée à l'origine sont estimées depuis les observations.")
    );
    assert!(!markdown.contains("Résumé corrigé, en attente d'une nouvelle approbation."));
    assert!(markdown.contains(&run.run_id));
    assert!(app.find("définition finale", 10)?.iter().any(|hit| hit.target_type == "note"));
    let repeated_adoption = app.adopt_digest_notes(&run.run_reference)?;
    assert_eq!(repeated_adoption.path, adopted.path);
    assert_eq!(repeated_adoption.sha256, adopted.sha256);

    let review_directory = app.vault().resolve_relative(
        std::path::PathBuf::from(".nemo/digests/runs")
            .join(&run.session_id)
            .join(format!("run-{}", run.run_id))
            .join("reviews"),
    )?;
    let snapshots = std::fs::read_dir(&review_directory)?.count();
    assert_eq!(snapshots, 6);

    let latest_snapshot_path = review_directory.join("revision-000006.json");
    let latest_snapshot_bytes = std::fs::read(&latest_snapshot_path)?;
    let latest_snapshot_text = String::from_utf8(latest_snapshot_bytes.clone())?;
    let mut tampered_snapshot: serde_json::Value = serde_json::from_str(&latest_snapshot_text)?;
    tampered_snapshot["items"].as_array_mut().ok_or("items doit être un tableau")?.push(
        serde_json::json!({
            "item_id": "unknown-item-not-in-digest",
            "review_state": "needs_review",
            "content_override": "entrée injectée",
            "reason": null,
            "last_action": "edit",
            "updated_at": chrono::Utc::now().to_rfc3339()
        }),
    );
    std::fs::write(&latest_snapshot_path, serde_json::to_vec_pretty(&tampered_snapshot)?)?;
    assert!(app.load_digest_review(&run.run_reference).is_err());

    // L'empreinte du manifeste doit également protéger l'artefact digest original.
    std::fs::write(&latest_snapshot_path, latest_snapshot_bytes)?;
    std::fs::write(&digest_path, "digest modifié")?;
    assert!(app.load_digest_review(&run.run_reference).is_err());
    Ok(())
}

#[test]
fn digest_direct_and_iter_review_paths_produce_equivalent_final_results()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Parité revue directe et itérative", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let excerpt = "La validation croisée évalue la généralisation sur des données inédites.";
    let source_path = directory.path().join("review-parity.txt");
    std::fs::write(&source_path, excerpt)?;
    let material = app.ingest_add(
        &source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    let evidence = serde_json::json!([{
        "resource_id": material.material.id.to_string(),
        "session_id": session.id.to_string(),
        "quote_or_excerpt": excerpt
    }]);
    let make_item = |id: &str, content: &str| {
        serde_json::json!({
            "id": id,
            "kind": "summary",
            "content": content,
            "review_state": "needs_review",
            "topic_ids": [],
            "evidence": evidence.clone(),
            "latex": null,
            "explanation": null
        })
    };
    let provider = StaticDigestProvider {
        output: serde_json::json!({
            "schema_version": 1,
            "items": [
                make_item("direct-correction", "Texte initial direct."),
                make_item("iter-correction", "Texte initial iter."),
                make_item("direct-rejection", "Rejet direct."),
                make_item("iter-rejection", "Rejet iter."),
                make_item("deferred-item", "Élément reporté.")
            ]
        })
        .to_string(),
    };
    let mut profile = ProviderProfile::new(
        "review-parity-compatible".to_owned(),
        ProviderKind::OpenAiCompatible,
        "review-parity-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
    let run =
        app.run_digest(&session.id.short_ref(), Some(&packet.packet_id), &profile, &provider)?;

    // Parcours direct : corriger puis approuver, et rejeter sans motif explicite.
    app.edit_digest_item_fields(
        &run.run_reference,
        "direct-correction",
        Some("Texte corrigé et validé."),
        Some(r"x_{t+1}=f(x_t)"),
        Some("La formulation explicite la transition."),
    )?;
    app.review_digest_item(
        &run.run_reference,
        "direct-correction",
        super::DigestReviewDecision::Approve,
        None,
    )?;
    app.review_digest_item(
        &run.run_reference,
        "direct-rejection",
        super::DigestReviewDecision::Reject,
        None,
    )?;

    // Parcours itératif : les mêmes décisions sont provisoires jusqu'à confirmation.
    let iteration = app.start_digest_review_iteration(&run.run_reference)?;
    assert_eq!(iteration.items.len(), 3);
    app.choose_review_iteration_item(
        "iter-correction",
        "correct",
        Some(serde_json::json!({
            "content": "Texte corrigé et validé.",
            "latex": r"x_{t+1}=f(x_t)",
            "explanation": "La formulation explicite la transition."
        })),
    )?;
    app.choose_review_iteration_item("iter-rejection", "reject", None)?;
    app.choose_review_iteration_item("deferred-item", "defer", None)?;
    let completed = app.confirm_review_iteration()?;
    assert_eq!(completed.state, ReviewIterationState::Completed);

    let reviewed = app.load_digest_review(&run.run_reference)?;
    let direct_correction =
        reviewed.items.iter().find(|entry| entry.item.id == "direct-correction").ok_or_else(
            || {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "élément de revue absent: direct-correction",
                )
            },
        )?;
    let iter_correction =
        reviewed.items.iter().find(|entry| entry.item.id == "iter-correction").ok_or_else(
            || {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "élément de revue absent: iter-correction",
                )
            },
        )?;
    assert_eq!(direct_correction.review_state, "approved");
    assert_eq!(iter_correction.review_state, direct_correction.review_state);
    assert_eq!(iter_correction.item.content, direct_correction.item.content);
    assert_eq!(iter_correction.item.latex, direct_correction.item.latex);
    assert_eq!(iter_correction.item.explanation, direct_correction.item.explanation);

    let direct_rejection =
        reviewed.items.iter().find(|entry| entry.item.id == "direct-rejection").ok_or_else(
            || {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "élément de revue absent: direct-rejection",
                )
            },
        )?;
    let iter_rejection =
        reviewed.items.iter().find(|entry| entry.item.id == "iter-rejection").ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "élément de revue absent: iter-rejection",
            )
        })?;
    assert_eq!(direct_rejection.review_state, "rejected");
    assert_eq!(iter_rejection.review_state, direct_rejection.review_state);
    assert_eq!(
        direct_rejection.review_reason, iter_rejection.review_reason,
        "le rejet direct et le rejet itératif doivent utiliser le même motif implicite"
    );
    assert_eq!(direct_rejection.review_reason.as_deref(), Some("rejeté lors de la revue humaine"));
    let deferred_item =
        reviewed.items.iter().find(|entry| entry.item.id == "deferred-item").ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "élément de revue absent: deferred-item",
            )
        })?;
    assert_eq!(deferred_item.review_state, "needs_review");
    assert_eq!(reviewed.pending_count, 1);
    Ok(())
}

#[test]
fn topic_direct_and_iter_acceptance_create_equivalent_canonical_topics()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Parité des suggestions de topics", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let excerpt = "La régression régularisée limite la complexité du modèle.";
    let source_path = directory.path().join("topic-review-parity.txt");
    std::fs::write(&source_path, excerpt)?;
    let material = app.ingest_add(
        &source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let provider = StaticDigestProvider {
        output: serde_json::json!({
            "schema_version": 1,
            "suggestions": [
                {
                    "topic_id": null,
                    "new_topic_label": "Régularisation élastique",
                    "confidence": 0.91,
                    "reason": "La source décrit la pénalisation des coefficients.",
                    "evidence": [{
                        "resource_id": material.material.id.to_string(),
                        "session_id": session.id.to_string(),
                        "quote_or_excerpt": "régression régularisée"
                    }]
                },
                {
                    "topic_id": null,
                    "new_topic_label": "Complexité du modèle",
                    "confidence": 0.88,
                    "reason": "La source relie la régularisation à la complexité.",
                    "evidence": [{
                        "resource_id": material.material.id.to_string(),
                        "session_id": session.id.to_string(),
                        "quote_or_excerpt": "limite la complexité"
                    }]
                }
            ]
        })
        .to_string(),
    };
    let mut profile = ProviderProfile::new(
        "topic-review-parity-compatible".to_owned(),
        ProviderKind::OpenAiCompatible,
        "topic-review-parity-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
    let outcome = app.suggest_topics_for_session(&session.id.short_ref(), &profile, &provider)?;
    assert_eq!(outcome.suggestions.len(), 2);

    // La commande directe accepte immédiatement la première suggestion.
    let direct = app.accept_topic_suggestion(&outcome.suggestions[0].id.short_ref())?;
    assert_eq!(direct.state, TopicSuggestionState::Accepted);

    // `iter` confirme la même action métier pour la seconde suggestion.
    let iteration =
        app.start_topic_suggestion_review_iteration(Some(&session.id.short_ref()), None)?;
    assert_eq!(iteration.items.len(), 1);
    app.choose_review_iteration_item(&outcome.suggestions[1].id.short_ref(), "accept", None)?;
    let completed = app.confirm_review_iteration()?;
    assert_eq!(completed.state, ReviewIterationState::Completed);

    let accepted = app.list_topic_suggestions(
        Some(&course.id.short_ref()),
        Some(TopicSuggestionState::Accepted),
    )?;
    let topics = app.list_topics(Some(&course.id.short_ref()))?;
    assert_eq!(accepted.len(), 2);
    assert_eq!(topics.len(), 2);
    assert!(accepted.iter().all(|suggestion| {
        suggestion
            .suggested_topic_id
            .is_some_and(|topic_id| topics.iter().any(|topic| topic.id == topic_id))
    }));
    assert!(
        direct
            .suggested_topic_id
            .as_ref()
            .is_some_and(|topic_id| topics.iter().any(|topic| &topic.id == topic_id)),
        "le topic accepté directement doit exister dans le catalogue"
    );
    assert!(topics.iter().any(|topic| topic.name == "Complexité du modèle"));
    Ok(())
}

#[test]
fn digest_run_rejects_unreferenced_evidence_and_keeps_failed_attempt()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Digest invalide", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source_path = directory.path().join("support.txt");
    std::fs::write(&source_path, "Source présente.")?;
    app.ingest_add(
        &source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    let provider = StaticDigestProvider {
        output: serde_json::json!({
            "schema_version": 1,
            "items": [{
                "id": "hallucinated-reference",
                "kind": "summary",
                "content": "Une affirmation sans source réelle.",
                "review_state": "needs_review",
                "topic_ids": [],
                "evidence": [{
                    "resource_id": "unknown-resource",
                    "quote_or_excerpt": "citation inventée"
                }],
                "latex": null,
                "explanation": null
            }]
        })
        .to_string(),
    };
    let mut profile = ProviderProfile::new(
        "test-compatible".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
    assert!(
        app.run_digest(&session.id.short_ref(), Some(&packet.packet_id), &profile, &provider,)
            .is_err()
    );
    let failed_jobs = app.list_processing_jobs(Some(JobState::Failed), 10)?;
    assert_eq!(failed_jobs.len(), 1);
    let details = app.show_processing_job(&failed_jobs[0].id.short_ref())?;
    assert_eq!(details.runs.len(), 1);
    let run_id = details.runs[0].id.to_string();
    let ai_operation = app
        .list_ai_operations()?
        .into_iter()
        .find(|operation| operation.run_id.as_deref() == Some(run_id.as_str()))
        .ok_or("single-shot AI operation not found")?;
    let corrected_digest = serde_json::json!({
        "schema_version": 2,
        "items": [{
            "id": "source-summary",
            "kind": "summary",
            "content": "La source présente un élément à réviser.",
            "review_state": "needs_review",
            "topic_ids": [],
            "evidence": [{
                "chunk_id": packet.chunks[0].chunk_id,
                "quote_or_excerpt": "Source présente."
            }],
            "latex": null,
            "explanation": null,
            "purposes": ["understand", "revise"],
            "importance": "essential",
            "presentation": {
                "compact": "Un élément à réviser.",
                "detailed": null
            }
        }]
    });
    app.correct_ai_operation(&ai_operation.operation_id, &corrected_digest)?;
    let revalidated = app.retry_ai_operation_locally(&ai_operation.operation_id)?;
    assert_eq!(revalidated.record.state, crate::AiOperationState::Completed);
    assert!(revalidated.validated_result.is_some());
    let run_directory = std::path::PathBuf::from(".nemo/digests/runs")
        .join(session.id.to_string())
        .join(format!("run-{run_id}"));
    assert!(app.vault().resolve_relative(run_directory.join("raw-response.json"))?.is_file());
    assert!(app.vault().resolve_relative(run_directory.join("manifest.json"))?.is_file());
    assert!(!app.vault().resolve_relative(run_directory.join("digest.json"))?.exists());
    Ok(())
}

#[test]
fn digest_review_uses_generic_iteration_for_responses_and_confirmed_corrections()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Revue itérative", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source_text = "La validation croisée estime la capacité de généralisation du modèle.";
    let source_path = directory.path().join("validation-iteration.txt");
    std::fs::write(&source_path, source_text)?;
    let material = app.ingest_add(
        &source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    let provider = StaticDigestProvider {
        output: serde_json::json!({
            "schema_version": 1,
            "items": [{
                "id": "summary-validation-iteration",
                "kind": "summary",
                "content": "La validation croisée évalue un modèle.",
                "review_state": "needs_review",
                "topic_ids": [],
                "evidence": [{
                    "resource_id": material.material.id.to_string(),
                    "session_id": session.id.to_string(),
                    "quote_or_excerpt": source_text
                }],
                "latex": null,
                "explanation": null
            }]
        })
        .to_string(),
    };
    let mut profile = ProviderProfile::new(
        "iteration-compatible".to_owned(),
        ProviderKind::OpenAiCompatible,
        "iteration-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
    let run =
        app.run_digest(&session.id.short_ref(), Some(&packet.packet_id), &profile, &provider)?;

    let response_iteration = app.start_digest_review_iteration(&run.run_reference)?;
    assert_eq!(response_iteration.kind, "digest_items");
    assert_eq!(response_iteration.items.len(), 1);
    let staged_response = app.respond_review_iteration_item(
        "summary-validation-iteration",
        "Conserver la nuance sur la généralisation.",
    )?;
    assert_eq!(staged_response.state, ReviewIterationState::AwaitingConfirmation);
    assert_eq!(
        app.load_digest_review(&run.run_reference)?.items[0].review_state,
        "needs_review",
        "une réponse provisoire ne modifie pas le digest avant confirmation"
    );
    let paused_response = app.suspend_review_iteration()?;
    assert_eq!(paused_response.state, ReviewIterationState::Suspended);
    let response_completed = app.confirm_review_iteration()?;
    assert_eq!(response_completed.state, ReviewIterationState::Completed);
    assert_eq!(
        response_completed.items[0]
            .selection_payload
            .as_ref()
            .and_then(|value| value.get("text"))
            .and_then(serde_json::Value::as_str),
        Some("Conserver la nuance sur la généralisation.")
    );
    let history = app.review_iteration_history(10)?;
    assert!(
        history.iter().any(|iteration| {
            iteration.id == response_completed.id
                && iteration.state == ReviewIterationState::Completed
                && iteration.items[0]
                    .selection_payload
                    .as_ref()
                    .and_then(|value| value.get("text"))
                    .and_then(serde_json::Value::as_str)
                    == Some("Conserver la nuance sur la généralisation.")
        }),
        "les avis libres doivent rester consultables après confirmation"
    );

    let correction_iteration = app.start_digest_review_iteration(&run.run_reference)?;
    assert_eq!(
        correction_iteration.items[0].details["content"],
        "La validation croisée évalue un modèle."
    );
    let staged_correction = app.correct_review_iteration_item(
            "summary-validation-iteration",
            Some("La validation croisée estime la capacité de généralisation sur des données non utilisées pour l'ajustement."),
            None,
            Some("La correction précise l'objectif de l'évaluation."),
        )?;
    assert_eq!(staged_correction.state, ReviewIterationState::AwaitingConfirmation);
    let still_pending = app.load_digest_review(&run.run_reference)?;
    assert_eq!(still_pending.items[0].review_state, "needs_review");
    assert_eq!(still_pending.items[0].item.content, "La validation croisée évalue un modèle.");
    let completed = app.confirm_review_iteration()?;
    assert_eq!(completed.state, ReviewIterationState::Completed);
    let reviewed = app.load_digest_review(&run.run_reference)?;
    assert_eq!(reviewed.items[0].review_state, "approved");
    assert_eq!(
        reviewed.items[0].item.content,
        "La validation croisée estime la capacité de généralisation sur des données non utilisées pour l'ajustement."
    );
    assert_eq!(
        reviewed.items[0].item.explanation.as_deref(),
        Some("La correction précise l'objectif de l'évaluation.")
    );
    assert_eq!(reviewed.approved_count, 1);
    assert_eq!(reviewed.pending_count, 0);
    assert_eq!(app.current_review_iteration()?, None);
    Ok(())
}

#[test]
fn topic_suggestions_require_human_review_before_taxonomy_changes()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Taxonomie assistée", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    app.use_reference(&session.id.to_string())?;

    let source_text = "La régularisation L2 pénalise les coefficients de grande amplitude et limite le surapprentissage.";
    let source_path = directory.path().join("support-topics.txt");
    std::fs::write(&source_path, source_text)?;
    let material = app.ingest_add(
        &source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let context_before = app.current_context()?;
    assert!(app.list_topics(Some(&course.id.short_ref()))?.is_empty());

    let first_output = serde_json::json!({
        "schema_version": 1,
        "suggestions": [{
            "topic_id": null,
            "new_topic_label": "Régularisation L2",
            "confidence": 0.91,
            "reason": "La séance explique explicitement l'effet de la pénalisation L2.",
            "evidence": [{
                "resource_id": material.material.id.to_string(),
                "session_id": session.id.to_string(),
                "quote_or_excerpt": "régularisation L2 pénalise les coefficients"
            }]
        }]
    })
    .to_string();
    let provider = StaticDigestProvider { output: first_output.clone() };
    let mut profile = ProviderProfile::new(
        "topic-review-compatible".to_owned(),
        ProviderKind::OpenAiCompatible,
        "topic-review-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());

    let topic_input =
        crate::SuggestTopicsForSessionInput { session_reference: session.id.short_ref() };
    let mut topic_progress = Vec::new();
    let outcome = app
        .suggest_topics_for_session_use_case(&topic_input, &profile, &provider, &mut |event| {
            topic_progress.push(event)
        })?
        .data;
    assert_eq!(outcome.suggestion_count, 1);
    assert_eq!(outcome.validation_state, "valid");
    let ai_operations = app.list_ai_operations()?;
    assert_eq!(ai_operations.len(), 1);
    let ai_operation = app.inspect_ai_operation(&ai_operations[0].operation_id)?;
    assert_eq!(ai_operation.record.run_id.as_deref(), Some(outcome.run_id.as_str()));
    assert_eq!(ai_operation.record.state, crate::AiOperationState::Completed);
    assert!(
        topic_progress.iter().any(|event| {
            event.ai_operation_id.as_deref() == Some(ai_operation.record.operation_id.as_str())
                && event.run_id.as_deref() == Some(outcome.run_id.as_str())
        }),
        "la progression doit exposer ensemble le run et l'opération IA persistés"
    );
    assert!(ai_operation.raw_response.is_some());
    assert!(ai_operation.parsed_result.is_some());
    assert!(ai_operation.validated_result.is_some());
    assert!(app.vault().resolve_relative(&outcome.input_manifest_path)?.is_file());
    assert!(app.vault().resolve_relative(&outcome.output_path)?.is_file());
    assert!(app.vault().resolve_relative(&outcome.raw_response_path)?.is_file());
    assert!(app.vault().resolve_relative(&outcome.manifest_path)?.is_file());
    let local_operation = app.create_ai_operation(
        "topic_suggestions",
        Some(&outcome.run_id),
        Some("test-provider"),
        Some("topic-review-model"),
    )?;
    app.mark_ai_operation_state(&local_operation.operation_id, crate::AiOperationState::Preparing)?;
    app.mark_ai_operation_state(
        &local_operation.operation_id,
        crate::AiOperationState::Generating,
    )?;
    app.start_ai_operation_attempt(
        &local_operation.operation_id,
        Some("test-provider"),
        Some("topic-review-model"),
    )?;
    app.persist_ai_raw_response(
        &local_operation.operation_id,
        &serde_json::to_vec(&serde_json::json!({"output_text": first_output}))?,
        Some("test-provider"),
        Some("topic-review-model"),
    )?;
    let locally_revalidated = app.retry_ai_operation_locally(&local_operation.operation_id)?;
    assert_eq!(locally_revalidated.record.state, crate::AiOperationState::Completed);
    assert_eq!(
        locally_revalidated
            .validated_result
            .as_ref()
            .and_then(serde_json::Value::as_array)
            .map(Vec::len),
        Some(1)
    );
    assert_eq!(app.current_context()?, context_before);
    // Une génération ne crée ni topic canonique ni association avant décision humaine.
    assert!(app.list_topics(Some(&course.id.short_ref()))?.is_empty());
    let pending = app.list_topic_suggestions(
        Some(&course.id.short_ref()),
        Some(TopicSuggestionState::Pending),
    )?;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, outcome.suggestions[0].id);
    assert_eq!(pending[0].suggested_label.as_deref(), Some("Régularisation L2"));
    assert_eq!(pending[0].evidence.len(), 1);
    assert_eq!(
        pending[0].reason,
        "La séance explique explicitement l'effet de la pénalisation L2."
    );

    let accepted = app.accept_topic_suggestion(&pending[0].id.short_ref())?;
    assert_eq!(accepted.state, TopicSuggestionState::Accepted);
    let canonical_topic_id =
        accepted.suggested_topic_id.ok_or("topic accepté sans identifiant canonique")?;
    let topics = app.list_topics(Some(&course.id.short_ref()))?;
    assert_eq!(topics.len(), 1);
    assert_eq!(topics[0].id, canonical_topic_id);
    assert_eq!(topics[0].name, "Régularisation L2");
    assert_eq!(
        app.list_topic_suggestions(
            Some(&course.id.short_ref()),
            Some(TopicSuggestionState::Accepted),
        )?
        .len(),
        1
    );
    assert!(app.accept_topic_suggestion(&pending[0].id.short_ref()).is_err());
    assert_eq!(app.current_context()?, context_before);

    // Le rejet garde une trace mais ne crée aucun nouveau topic.
    let second_output = serde_json::json!({
        "schema_version": 1,
        "suggestions": [{
            "topic_id": null,
            "new_topic_label": "Validation croisée",
            "confidence": 0.78,
            "reason": "La source mentionne explicitement la validation croisée.",
            "evidence": [{
                "resource_id": material.material.id.to_string(),
                "session_id": session.id.to_string(),
                "quote_or_excerpt": "limite le surapprentissage"
            }]
        }]
    })
    .to_string();
    let rejected_provider = StaticDigestProvider { output: second_output };
    let rejected_run =
        app.suggest_topics_for_session(&session.id.short_ref(), &profile, &rejected_provider)?;
    let iteration =
        app.start_topic_suggestion_review_iteration(Some(&session.id.short_ref()), None)?;
    assert_eq!(iteration.kind, "topic_suggestions");
    assert_eq!(iteration.items.len(), 1);
    assert!(
        app.start_topic_suggestion_review_iteration(Some(&session.id.short_ref()), None).is_err(),
        "une seule itération active ou suspendue doit être autorisée"
    );
    let staged = app.choose_review_iteration_item(
        &rejected_run.suggestions[0].id.short_ref(),
        "reject",
        None,
    )?;
    assert_eq!(staged.state, ReviewIterationState::AwaitingConfirmation);
    assert_eq!(staged.items[0].selected_option.as_deref(), Some("reject"));
    assert_eq!(
        app.list_topic_suggestions(
            Some(&course.id.short_ref()),
            Some(TopicSuggestionState::Rejected),
        )?
        .len(),
        0,
        "un choix provisoire ne doit pas muter la taxonomie ni l'état de la suggestion"
    );

    // Le récapitulatif conserve les choix : on peut le rouvrir, le suspendre et le reprendre.
    let revised = app.reopen_review_iteration(None)?;
    assert_eq!(revised.items[0].selected_option.as_deref(), Some("reject"));
    assert!(revised.revision_mode);
    let suspended = app.suspend_review_iteration()?;
    assert_eq!(suspended.state, ReviewIterationState::Suspended);
    let resumed = app.resume_review_iteration()?;
    assert_eq!(resumed.state, ReviewIterationState::InProgress);
    assert_eq!(resumed.cursor, 0);
    assert_eq!(resumed.items[0].selected_option.as_deref(), Some("reject"));
    let completed_item = app.choose_review_iteration_item(
        &rejected_run.suggestions[0].id.short_ref(),
        "reject",
        None,
    )?;
    assert_eq!(completed_item.state, ReviewIterationState::AwaitingConfirmation);
    let paused_summary = app.suspend_review_iteration()?;
    assert_eq!(paused_summary.state, ReviewIterationState::Suspended);
    let bulk_reviewed = app.choose_all_review_iteration_items("reject")?;
    assert_eq!(
        bulk_reviewed.state,
        ReviewIterationState::AwaitingConfirmation,
        "un choix groupé doit pouvoir reprendre un récapitulatif suspendu"
    );
    let completed = app.confirm_review_iteration()?;
    assert_eq!(completed.state, ReviewIterationState::Completed);
    assert_eq!(app.current_review_iteration()?, None);
    assert_eq!(app.list_topics(Some(&course.id.short_ref()))?.len(), 1);
    assert_eq!(
        app.list_topic_suggestions(
            Some(&course.id.short_ref()),
            Some(TopicSuggestionState::Rejected),
        )?
        .len(),
        1
    );
    assert_eq!(app.current_context()?, context_before);

    // Un label qui entre en collision avec un topic existant invalide le run, mais
    // conserve sa réponse brute et son manifeste au lieu de laisser un dossier orphelin.
    let collision_output = serde_json::json!({
        "schema_version": 1,
        "suggestions": [{
            "topic_id": null,
            "new_topic_label": "Régularisation L2",
            "confidence": 0.82,
            "reason": "Cette proposition duplique une notion canonique existante.",
            "evidence": [{
                "resource_id": material.material.id.to_string(),
                "session_id": session.id.to_string(),
                "quote_or_excerpt": "régularisation L2 pénalise les coefficients"
            }]
        }]
    })
    .to_string();
    let collision_provider = StaticDigestProvider { output: collision_output };
    assert!(
        app.suggest_topics_for_session(&session.id.short_ref(), &profile, &collision_provider,)
            .is_err()
    );
    let suggestions_root = app
        .vault()
        .resolve_relative(std::path::PathBuf::from(".nemo/assistance/topic-suggestions"))?;
    let mut invalid_manifests = 0;
    let mut suggestion_runs = 0;
    for entry in std::fs::read_dir(suggestions_root)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        suggestion_runs += 1;
        let manifest_path = entry.path().join("manifest.json");
        let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest_path)?)?;
        if manifest["status"] == "invalid" {
            invalid_manifests += 1;
            assert!(manifest.get("raw_response_path").is_some());
        }
    }
    assert_eq!(suggestion_runs, 3);
    assert_eq!(invalid_manifests, 1);
    assert_eq!(app.list_topics(Some(&course.id.short_ref()))?.len(), 1);
    assert_eq!(app.current_context()?, context_before);
    Ok(())
}
