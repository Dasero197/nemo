use std::path::PathBuf;

use super::{
    DIGEST_PROMPT_VERSION, DigestContextChunk, DigestPreparedPacket, NemoApp,
    build_digest_user_prompt_with_instructions, digest_evidence_sources, read_regular_file_limited,
    resolve_digest_chunk_evidence, split_context_text, split_transcription_context,
    validate_digest_topics,
};
use chrono::{NaiveDate, Utc};
use nemo_ai::{
    LlmError, LlmProvider, ProviderCapabilities, ProviderKind, ProviderProfile, StructuredRequest,
    StructuredResponse, TokenUsage,
};
use nemo_core::TranscriptionSegment;
use nemo_domain::digest::{
    DigestDraft, DigestImportance, DigestItem, DigestItemKind, DigestItemPresentation,
    DigestPurpose, DigestReviewState,
};
use nemo_domain::{
    JobState, QuestionAnswerStatus, QuestionOrigin, QuestionState, QuestionType,
    ReviewIterationState, RunValidationState, TopicSuggestionState,
};
use nemo_vault::Vault;
use sha2::Digest;

/// Les scénarios de ces tests sont dimensionnés sur les budgets du contrat
/// modèle : les diviseurs du profil sont neutralisés (plafond 1, réserve de
/// contexte négligeable, fan-in Reduce non borné) pour que seul le contrat
/// décide One-Shot ou Map/Reduce. Un test qui veut un ratio précis le fixe après.
/// Route nemo-ai de test : moteur en mémoire propre à chaque appel.
fn digest_route<'a>(
    profile: &'a ProviderProfile,
    provider: &'a dyn LlmProvider,
) -> nemo_ai::AiRoute<'a> {
    let execution: &'static nemo_ai::AiExecutionEngine =
        Box::leak(Box::new(nemo_ai::AiExecutionEngine::in_memory()));
    nemo_ai::AiRoute { profile, provider, execution }
}

/// Génération explicitement recalculée, sans préflight ni réutilisation d'un
/// résultat antérieur.
fn recompute_digest(
    app: &NemoApp,
    session_reference: &str,
    packet_reference: Option<&str>,
    route: nemo_ai::AiRoute<'_>,
) -> Result<crate::DigestRunOutcome, crate::AppError> {
    app.run_digest_with_detail_level_and_progress(
        &crate::RunDigestInput {
            session_reference: session_reference.to_owned(),
            packet_reference: packet_reference.map(str::to_owned),
            detail_level: crate::DigestDetailLevel::Detailed,
            user_instructions: None,
            mode: crate::DigestRunMode::Recompute,
            enrich: false,
        },
        route,
        &mut |_| {},
    )
}

/// Manifeste d'un run Digest et étapes validées de son opération nemo-ai.
fn run_engine_checkpoints(
    app: &NemoApp,
    manifest_path: &str,
) -> Result<(serde_json::Value, Vec<nemo_ai::AiCheckpoint>), Box<dyn std::error::Error>> {
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(app.vault().resolve_relative(manifest_path)?)?)?;
    let operation_id = manifest["ai_operation_id"]
        .as_str()
        .ok_or_else(|| std::io::Error::other("opération nemo-ai absente du manifeste"))?;
    let checkpoints = nemo_ai::AiCheckpointStore::open(app.vault()).list(operation_id)?;
    Ok((manifest, checkpoints))
}

fn contract_driven_budgets(profile: &mut ProviderProfile) {
    let ratios = &mut profile.token_budget_ratios;
    ratios.context_overhead_divisor = u32::MAX;
    ratios.single_shot_input_context_divisor = 1;
    ratios.single_shot_output_capacity_divisor = 1;
    ratios.map_input_context_divisor = 1;
    ratios.map_output_capacity_divisor = 1;
    ratios.reduce_input_context_divisor = 1;
    ratios.reduce_output_capacity_divisor = 1;
    ratios.reduce_fan_in_multiplier = u32::MAX;
    ratios.reduce_fan_in_divisor = 1;
}

#[test]
fn digest_resume_extends_an_exhausted_job_by_one_attempt_without_rewriting_runs()
-> Result<(), Box<dyn std::error::Error>> {
    use nemo_domain::{
        ProcessingFailure, ProcessingJob, ProcessingJobType, ProcessingTarget, RunMetadata,
    };

    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Digest reprise sans plafond", None)?;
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
    // Les doubles de test se présentent comme une route nemo-ai déjà gérée.
    fn manages_retry_policy(&self) -> bool {
        true
    }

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
        input_fingerprint: None,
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
    let draft = crate::ai_contracts::parse_digest_draft(&resolved, &evidence_sources)?;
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
    // Les doubles de test se présentent comme une route nemo-ai déjà gérée.
    fn manages_retry_policy(&self) -> bool {
        true
    }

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
                        "resource_id": context["chunks"][0]["resource_id"],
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
    // Les doubles de test se présentent comme une route nemo-ai déjà gérée.
    fn manages_retry_policy(&self) -> bool {
        true
    }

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
    // Les doubles de test se présentent comme une route nemo-ai déjà gérée.
    fn manages_retry_policy(&self) -> bool {
        true
    }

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
                // Comme un modèle réel, le Reduce consolide : un seul élément
                // portant l'union des preuves des enfants.
                let items = consolidate_reduce_items(fragments, work_unit_id)?;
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

/// Consolide les éléments enfants d'un Reduce de test en un seul élément.
fn consolidate_reduce_items(
    fragments: &[serde_json::Value],
    work_unit_id: &str,
) -> Result<Vec<serde_json::Value>, LlmError> {
    let children = fragments
        .iter()
        .filter_map(|fragment| fragment["items"].as_array())
        .flatten()
        .collect::<Vec<_>>();
    let Some(first) = children.first() else {
        return Err(LlmError::InvalidRequest("aucun élément enfant Reduce".to_owned()));
    };
    if first["evidence"].is_null() {
        return Err(LlmError::InvalidRequest("élément enfant Reduce sans preuve".to_owned()));
    }
    // Un élément consolidé par ressource source, portant l'union de ses preuves.
    let mut groups = Vec::<(String, serde_json::Value)>::new();
    for child in &children {
        let resource = child["evidence"][0]["chunk_id"]
            .as_str()
            .and_then(|chunk_id| chunk_id.split(':').next())
            .unwrap_or_default()
            .to_owned();
        let position = match groups.iter().position(|(key, _)| *key == resource) {
            Some(position) => position,
            None => {
                let mut item = (*child).clone();
                item["id"] =
                    serde_json::Value::String(format!("reduce-{work_unit_id}-{}", groups.len()));
                item["evidence"] = serde_json::Value::Array(Vec::new());
                groups.push((resource, item));
                groups.len() - 1
            }
        };
        let evidence = groups[position].1["evidence"].as_array_mut().ok_or_else(|| {
            LlmError::InvalidRequest("preuves consolidées de test invalides".to_owned())
        })?;
        for proof in child["evidence"].as_array().into_iter().flatten() {
            if !evidence.contains(proof) {
                evidence.push(proof.clone());
            }
        }
    }
    Ok(groups.into_iter().map(|(_, item)| item).collect())
}

struct FailFirstReduceDigestProvider {
    inner: MapReduceDigestProvider,
    failed: std::sync::atomic::AtomicBool,
}

impl LlmProvider for FailFirstReduceDigestProvider {
    // Les doubles de test se présentent comme une route nemo-ai déjà gérée.
    fn manages_retry_policy(&self) -> bool {
        true
    }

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
    contract_driven_budgets(&mut profile);

    let instructions = "Préserve les nuances et relie chaque principe à ses exemples.";
    assert!(
        app.run_digest_use_case(
            &crate::RunDigestInput {
                session_reference: session.id.short_ref(),
                packet_reference: Some(packet.packet_id.clone()),
                detail_level: crate::DigestDetailLevel::Detailed,
                user_instructions: Some(instructions.to_owned()),
                mode: crate::DigestRunMode::Auto,
                enrich: false,
            },
            digest_route(&profile, &failing_provider),
            &mut |_| {},
        )
        .map(|_| ())
        .is_err()
    );

    let candidates = app.list_resumable_digest_runs(10)?;
    assert_eq!(candidates.len(), 1);
    let candidate = &candidates[0];
    assert!(candidate.can_resume, "{:?}", candidate.unavailable_reason);
    assert_eq!(candidate.ai_operation_state, "failed");
    assert_eq!(candidate.ai_executions, 1);
    assert!(candidate.validated_steps > 1, "les unités Map validées restent checkpointées");
    assert_eq!(candidate.attempt_count, 1);
    let failed_operation_id = candidate
        .ai_operation_id
        .clone()
        .ok_or_else(|| std::io::Error::other("opération nemo-ai absente du run échoué"))?;
    let original_run_id = candidate.run_id.clone();
    let original_run_reference = candidate.run_reference.clone();
    let job_reference = candidate.job_reference.clone();

    // Une reprise exige le même profil et le même modèle.
    let mut changed_profile = profile.clone();
    changed_profile.model = "another-model".to_owned();
    let mismatch_provider = MapReduceDigestProvider {
        prompt_versions: std::sync::Mutex::new(Vec::new()),
        max_context_tokens: 32_768,
    };
    assert!(
        app.resume_digest_run(
            &original_run_reference,
            digest_route(&changed_profile, &mismatch_provider)
        )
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
    let resumed =
        app.resume_digest_run(&original_run_reference, digest_route(&profile, &resume_provider))?;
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

    let resumed_manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(
        app.vault().resolve_relative(&resumed.manifest_path)?,
    )?)?;
    assert_eq!(resumed_manifest["ai_operation_id"], failed_operation_id.as_str());
    assert_eq!(resumed_manifest["generation_mode"], "map_reduce");
    assert!(resumed_manifest["reused_checkpoints"].as_u64().is_some_and(|count| count > 1));
    let instruction_snapshot = resumed_manifest["files"]["user_instructions"]
        .as_str()
        .ok_or_else(|| std::io::Error::other("snapshot d'instructions de reprise absent"))?;
    assert_eq!(
        std::fs::read_to_string(app.vault().resolve_relative(instruction_snapshot)?)?,
        instructions,
    );
    let ai_run = nemo_ai::AiRunStore::open(app.vault())
        .get(&failed_operation_id)?
        .ok_or_else(|| std::io::Error::other("opération nemo-ai absente"))?;
    assert_eq!(ai_run.state, nemo_ai::AiRunState::Completed);
    assert_eq!(ai_run.executions, 2);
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
fn digest_prepare_is_idempotent_and_reactivates_a_reused_packet()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Préparation idempotente", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let text_path = directory.path().join("support.txt");
    std::fs::write(&text_path, "Définition de la dérivée.")?;
    let material = app.ingest_add(
        &text_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let session_ref = session.id.short_ref();
    let session_id = session.id.to_string();
    let packet_files = |app: &NemoApp| -> Result<usize, Box<dyn std::error::Error>> {
        let directory = app
            .vault()
            .resolve_relative(PathBuf::from(".nemo/digests/prepared").join(&session_id))?;
        Ok(std::fs::read_dir(directory)?
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
            .count())
    };

    let first = app.prepare_digest_context_tracked(&session_ref, false, "fra+eng", &[])?;
    assert!(!first.reused_existing);
    let fingerprint = first.packet.input_fingerprint.clone();
    assert!(fingerprint.as_ref().is_some_and(|value| value.len() == 64));

    // Rien n'a changé (les langues OCR sont sans effet sans OCR) : même paquet.
    let second = app.prepare_digest_context_tracked(&session_ref, false, "eng", &[])?;
    assert!(second.reused_existing);
    assert_eq!(second.packet, first.packet);
    assert_eq!(packet_files(&app)?, 1);

    // Une exclusion change les entrées : nouveau paquet, devenu actif.
    let excluded = app.prepare_digest_context_tracked(
        &session_ref,
        false,
        "fra+eng",
        &[material.material.id.short_ref()],
    )?;
    assert!(!excluded.reused_existing);
    assert_ne!(excluded.packet.packet_id, first.packet.packet_id);
    assert_ne!(excluded.packet.input_fingerprint, fingerprint);
    let (active, _, _) = app.load_prepared_digest_packet(&session_id, None)?;
    assert_eq!(active.packet_id, excluded.packet.packet_id);

    // Revenir aux entrées initiales réutilise l'ancien paquet, sans le réécrire,
    // et le rend de nouveau actif malgré sa date plus ancienne.
    let prepared_path = app.vault().resolve_relative(
        PathBuf::from(".nemo/digests/prepared")
            .join(&session_id)
            .join(format!("{}.json", first.packet.packet_id)),
    )?;
    let bytes_before = std::fs::read(&prepared_path)?;
    let back = app.prepare_digest_context_tracked(&session_ref, false, "fra+eng", &[])?;
    assert!(back.reused_existing);
    assert_eq!(back.packet.packet_id, first.packet.packet_id);
    assert_eq!(std::fs::read(&prepared_path)?, bytes_before);
    let (active, _, _) = app.load_prepared_digest_packet(&session_id, None)?;
    assert_eq!(active.packet_id, first.packet.packet_id);
    assert_eq!(packet_files(&app)?, 2);

    // Un index périmé (paquet supprimé) ne bloque rien : le paquet est reconstruit.
    std::fs::remove_file(&prepared_path)?;
    let rebuilt = app.prepare_digest_context_tracked(&session_ref, false, "fra+eng", &[])?;
    assert!(!rebuilt.reused_existing);
    assert_ne!(rebuilt.packet.packet_id, first.packet.packet_id);
    assert_eq!(rebuilt.packet.input_fingerprint, fingerprint);
    Ok(())
}

#[test]
fn digest_prepare_detects_an_approved_source_change() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Sources modifiées", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let first_path = directory.path().join("partie-1.txt");
    std::fs::write(&first_path, "Première partie.")?;
    app.ingest_add(
        &first_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let first = app.prepare_digest_context_tracked(&session.id.short_ref(), false, "fra", &[])?;

    let second_path = directory.path().join("partie-2.txt");
    std::fs::write(&second_path, "Seconde partie.")?;
    app.ingest_add(
        &second_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let second = app.prepare_digest_context_tracked(&session.id.short_ref(), false, "fra", &[])?;
    assert!(!second.reused_existing);
    assert_ne!(second.packet.input_fingerprint, first.packet.input_fingerprint);
    assert_eq!(second.packet.chunks.len(), 2);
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
        old_revisions_directory.join(format!("revision-{old_revision_id}.json")),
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
        input_fingerprint: None,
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
    contract_driven_budgets(&mut profile);
    let outcome = app.run_digest(
        &session.id.short_ref(),
        Some(&packet.packet_id),
        digest_route(&profile, &provider),
    )?;

    assert_eq!(outcome.review_state, "needs_review");
    assert!(outcome.item_count > 1);
    let (manifest, checkpoints) = run_engine_checkpoints(&app, &outcome.manifest_path)?;
    assert!(checkpoints.iter().any(|checkpoint| checkpoint.stage == "map"));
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
    contract_driven_budgets(&mut profile);
    let outcome = app.run_digest(
        &session.id.short_ref(),
        Some(&packet.packet_id),
        digest_route(&profile, &provider),
    )?;
    assert_eq!(outcome.review_state, "needs_review");

    let (manifest, checkpoints) = run_engine_checkpoints(&app, &outcome.manifest_path)?;
    let map_unit_count = manifest["map_unit_count"]
        .as_u64()
        .ok_or_else(|| std::io::Error::other("compteur d'unités Map absent"))?;
    assert!(
        map_unit_count > 1,
        "le grand document doit être réparti en plusieurs unités, obtenu {map_unit_count}"
    );
    assert!(manifest["reduce_level_count"].as_u64().is_some_and(|count| count >= 1));
    // Chaque unité Map et chaque regroupement Reduce sont validés puis checkpointés,
    // avec la requête et le schéma qui les ont produits.
    let recorded_map_count =
        checkpoints.iter().filter(|checkpoint| checkpoint.stage == "map").count();
    let recorded_reduce_count =
        checkpoints.iter().filter(|checkpoint| checkpoint.stage.starts_with("reduce")).count();
    assert_eq!(u64::try_from(recorded_map_count).ok(), Some(map_unit_count));
    assert!(checkpoints.iter().all(|checkpoint| {
        checkpoint.prompt_version.is_some() && checkpoint.response_schema_fingerprint.is_some()
    }));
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
    contract_driven_budgets(&mut profile);

    assert!(
        app.run_digest(
            &session.id.short_ref(),
            Some(&packet.packet_id),
            digest_route(&profile, &provider),
        )
        .is_err()
    );
    let candidates = app.list_resumable_digest_runs(10)?;
    assert_eq!(candidates.len(), 1);
    let candidate = &candidates[0];
    assert!(candidate.can_resume, "{:?}", candidate.unavailable_reason);
    assert!(candidate.validated_steps >= 1, "l'unité Map réussie reste checkpointée");

    let resumed =
        app.resume_digest_run(&candidate.run_reference, digest_route(&profile, &provider))?;
    assert_eq!(resumed.review_state, "needs_review");
    assert!(resumed.item_count > 0);
    let map_calls =
        provider.map_work_unit_ids.lock().map_err(|_| "journal Map de reprise empoisonné")?;
    let mut calls_per_unit = std::collections::BTreeMap::<&str, usize>::new();
    for id in map_calls.iter() {
        *calls_per_unit.entry(id.as_str()).or_default() += 1;
    }
    assert!(calls_per_unit.len() > 2);
    // Seule l'unité en échec est rejouée ; les unités validées ne le sont jamais.
    assert_eq!(calls_per_unit.values().filter(|count| **count == 2).count(), 1);
    assert!(calls_per_unit.values().all(|count| *count <= 2));
    drop(map_calls);

    let details = app.show_processing_job(&candidate.job_reference)?;
    assert_eq!(details.runs.len(), 2);
    assert_eq!(details.runs[0].state, nemo_domain::ProcessingRunState::Failed);
    assert_eq!(details.runs[1].state, nemo_domain::ProcessingRunState::Succeeded);
    assert_eq!(details.runs[1].attempt_number, 2);
    assert!(app.list_resumable_digest_runs(10)?.is_empty());
    Ok(())
}

/// Une preuve invalide n'est jamais checkpointée : la reprise ne rejoue que
/// l'étape refusée, les autres restent validées.
fn assert_invalid_evidence_step_is_replayed_alone(
    failing: &PipelineCoverageDigestProvider,
    stage_is_map: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Digest preuve invalide", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source_path = directory.path().join("support-invalid-evidence.txt");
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
    let mut profile = ProviderProfile::new(
        "test-digest-invalid-evidence".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
    contract_driven_budgets(&mut profile);

    assert!(
        app.run_digest(
            &session.id.short_ref(),
            Some(&packet.packet_id),
            digest_route(&profile, failing)
        )
        .is_err()
    );
    let candidates = app.list_resumable_digest_runs(10)?;
    assert_eq!(candidates.len(), 1);
    let candidate = &candidates[0];
    assert!(candidate.can_resume, "{:?}", candidate.unavailable_reason);
    let failed_maps = failing.map_work_unit_ids.lock().map_err(|_| "journal Map")?.clone();
    let failed_reduces = failing.reduce_work_unit_ids.lock().map_err(|_| "journal Reduce")?.clone();

    let recovery = PipelineCoverageDigestProvider::new(None);
    let resumed =
        app.resume_digest_run(&candidate.run_reference, digest_route(&profile, &recovery))?;
    assert_eq!(resumed.review_state, "needs_review");
    let replayed_maps = recovery.map_work_unit_ids.lock().map_err(|_| "journal Map")?.clone();
    let replayed_reduces =
        recovery.reduce_work_unit_ids.lock().map_err(|_| "journal Reduce")?.clone();
    if stage_is_map {
        // L'unité validée n'est jamais rejouée ; l'unité refusée l'est.
        let [validated, refused, ..] = failed_maps.as_slice() else {
            return Err("deux appels Map attendus avant le refus".into());
        };
        assert!(!replayed_maps.contains(validated));
        assert!(replayed_maps.contains(refused));
    } else {
        // Toutes les unités Map étaient validées : aucune n'est rejouée.
        assert!(failed_maps.len() > 1);
        assert!(replayed_maps.is_empty());
        let refused = failed_reduces.first().ok_or("appel Reduce refusé attendu")?;
        assert!(replayed_reduces.contains(refused));
    }
    Ok(())
}

#[test]
fn digest_map_step_with_invalid_evidence_is_not_checkpointed_and_replayed_alone()
-> Result<(), Box<dyn std::error::Error>> {
    let failing = PipelineCoverageDigestProvider::new(None).with_invalid_map_evidence_call(2);
    assert_invalid_evidence_step_is_replayed_alone(&failing, true)
}

#[test]
fn digest_reduce_step_with_invalid_evidence_is_not_checkpointed_and_replayed_alone()
-> Result<(), Box<dyn std::error::Error>> {
    let failing = PipelineCoverageDigestProvider::new(None).with_invalid_reduce_evidence_call(1);
    assert_invalid_evidence_step_is_replayed_alone(&failing, false)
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
    contract_driven_budgets(&mut profile);
    profile.max_context_tokens = Some(1_000_000);
    profile.token_budget_ratios.single_shot_input_context_divisor = 64;

    let outcome = app.run_digest(
        &session.id.short_ref(),
        Some(&packet.packet_id),
        digest_route(&profile, &provider),
    )?;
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
    contract_driven_budgets(&mut profile);

    let instructions = "Relie chaque idée aux exemples et garde les nuances.";
    // Le plan à blanc du moteur annonce le mode et les unités que le run exécutera.
    let report = app.inspect_digest_plan(
        &crate::InspectDigestPlanInput {
            session_reference: session.id.short_ref(),
            packet_reference: Some(packet.packet_id.clone()),
            user_instructions: Some(instructions.to_owned()),
            detail_level: crate::DigestDetailLevel::Detailed,
            enrich: false,
        },
        digest_route(&profile, &provider),
    )?;
    assert_eq!(report.plan.mode, nemo_ai::AiExecutionMode::MapReduce);
    assert!(report.plan.map_units.len() > 1);
    assert!(
        provider.prompt_versions.lock().map_err(|_| "compteur de prompts empoisonné")?.is_empty(),
        "le plan ne doit appeler aucun fournisseur"
    );
    let outcome = app
        .run_digest_use_case(
            &crate::RunDigestInput {
                session_reference: session.id.short_ref(),
                packet_reference: Some(packet.packet_id.clone()),
                detail_level: crate::DigestDetailLevel::Detailed,
                user_instructions: Some(instructions.to_owned()),
                mode: crate::DigestRunMode::Auto,
                enrich: false,
            },
            digest_route(&profile, &provider),
            &mut |_| {},
        )?
        .data;
    assert_eq!(outcome.review_state, "needs_review");
    assert!(outcome.item_count > 0);

    let (manifest, checkpoints) = run_engine_checkpoints(&app, &outcome.manifest_path)?;
    assert!(checkpoints.iter().any(|checkpoint| checkpoint.stage == "map"));
    assert!(checkpoints.iter().any(|checkpoint| checkpoint.stage.starts_with("reduce")));
    assert_eq!(manifest["generation_mode"], "map_reduce");
    assert_eq!(
        manifest["map_unit_count"].as_u64(),
        u64::try_from(report.plan.map_units.len()).ok()
    );
    assert_eq!(manifest["digest_input_fingerprint"], report.digest_input_fingerprint.as_str());
    assert!(manifest["reduce_level_count"].as_u64().is_some_and(|count| count > 0));
    // Le décompte des tentatives appartient à la route nemo-ai (testé dans nemo-ai) ;
    // le manifeste doit seulement le consigner.
    assert!(manifest["retry_stats"]["attempts"].as_u64().is_some());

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
    contract_driven_budgets(&mut profile);

    let digest_input = crate::RunDigestInput {
        session_reference: session.id.short_ref(),
        packet_reference: Some(packet.packet_id.clone()),
        detail_level: crate::DigestDetailLevel::Detailed,
        user_instructions: Some("Priorise la distinction entre biais et variance.".to_owned()),
        mode: crate::DigestRunMode::Auto,
        enrich: false,
    };
    let mut progress_events = Vec::new();
    let first = app
        .run_digest_use_case(&digest_input, digest_route(&profile, &provider), &mut |event| {
            progress_events.push(event)
        })?
        .data;
    assert!(progress_events.iter().any(|event| event.message.contains("Génération IA du digest")));
    assert!(progress_events.iter().any(|event| event.message.contains("Validation des éléments")));
    assert_eq!(first.review_state, "needs_review");
    assert_eq!(first.item_count, 2);
    let first_manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(
        app.vault().resolve_relative(&first.manifest_path)?,
    )?)?;
    let ai_operation_id = first_manifest["ai_operation_id"]
        .as_str()
        .ok_or_else(|| std::io::Error::other("opération nemo-ai absente du manifeste"))?
        .to_owned();
    let ai_run = nemo_ai::AiRunStore::open(app.vault())
        .get(&ai_operation_id)?
        .ok_or_else(|| std::io::Error::other("opération nemo-ai introuvable"))?;
    assert_eq!(ai_run.operation_type, "digest");
    assert_eq!(ai_run.state, nemo_ai::AiRunState::Completed);
    assert!(
        progress_events.iter().any(|event| {
            event.ai_operation_id.as_deref() == Some(ai_operation_id.as_str())
                && event.run_id.as_deref() == Some(first.run_id.as_str())
        }),
        "la progression Digest doit exposer le ProcessingRun et l'opération nemo-ai"
    );
    let checkpoints = nemo_ai::AiCheckpointStore::open(app.vault()).list(&ai_operation_id)?;
    assert_eq!(checkpoints.len(), 1, "un One-Shot valide produit une seule étape validée");
    assert_eq!(
        checkpoints[0].prompt_version.as_deref(),
        Some(crate::ai_contracts::DIGEST_PROMPT_VERSION)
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
    // Le décompte des tentatives appartient à la route nemo-ai (testé dans nemo-ai) ;
    // le manifeste doit seulement le consigner.
    assert!(manifest["retry_stats"]["attempts"].as_u64().is_some());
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
    let diagnostics = app.digest_run_diagnostics(&first.run_reference)?;
    assert_eq!(diagnostics["ai_operation_id"], ai_operation_id.as_str());
    assert_eq!(diagnostics["validated_steps"].as_array().map(Vec::len), Some(1));

    let review = app.load_digest_review(&first.run_reference)?;
    assert_eq!(review.items.len(), 2);
    assert_eq!(
        review.items[0].item.purposes,
        vec![
            nemo_domain::digest::DigestPurpose::Understand,
            nemo_domain::digest::DigestPurpose::Revise,
        ]
    );
    assert_eq!(
        review.items[0].item.importance,
        Some(nemo_domain::digest::DigestImportance::Essential)
    );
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

    let second =
        app.run_digest(&session.id.short_ref(), None, digest_route(&profile, &provider))?;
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
    contract_driven_budgets(&mut profile);

    let first = app.run_digest(&session.id.short_ref(), None, digest_route(&profile, &provider))?;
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

    let second =
        app.run_digest(&session.id.short_ref(), None, digest_route(&profile, &provider))?;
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
    contract_driven_budgets(&mut profile);
    let instructions =
        "Ajoute un complément pédagogique hors des sources sous forme d'une analogie.";
    let outcome = app
        .run_digest_use_case(
            &crate::RunDigestInput {
                session_reference: session.id.short_ref(),
                packet_reference: Some(packet.packet_id),
                detail_level: crate::DigestDetailLevel::Detailed,
                user_instructions: Some(instructions.to_owned()),
                mode: crate::DigestRunMode::Auto,
                enrich: true,
            },
            digest_route(&profile, &provider),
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
    contract_driven_budgets(&mut profile);

    let result = app.run_digest_use_case(
        &crate::RunDigestInput {
            session_reference: session.id.short_ref(),
            packet_reference: Some(packet.packet_id),
            detail_level: crate::DigestDetailLevel::Detailed,
            user_instructions: Some(
                "Ajoute un complément pédagogique hors des sources.".to_owned(),
            ),
            mode: crate::DigestRunMode::Auto,
            enrich: true,
        },
        digest_route(&profile, &provider),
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
    contract_driven_budgets(&mut profile);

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
        digest_route(&profile, &first_provider),
    )?;
    assert!(app.diff_digest_runs(&first_run.run_reference).is_err());

    // Une tentative invalide intercalée ne doit jamais devenir la base du diff.
    let failed_provider = StaticDigestProvider { output: "{ invalid json".to_owned() };
    assert!(
        recompute_digest(
            &app,
            &session.id.short_ref(),
            Some(&packet.packet_id),
            digest_route(&profile, &failed_provider),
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
    let second_run = recompute_digest(
        &app,
        &session.id.short_ref(),
        Some(&packet.packet_id),
        digest_route(&profile, &second_provider),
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
        digest_route(&profile, &other_provider),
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
    contract_driven_budgets(&mut profile);
    let run = app.run_digest(
        &session.id.short_ref(),
        Some(&packet.packet_id),
        digest_route(&profile, &provider),
    )?;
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
    contract_driven_budgets(&mut profile);
    let run = app.run_digest(
        &session.id.short_ref(),
        Some(&packet.packet_id),
        digest_route(&profile, &provider),
    )?;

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
    contract_driven_budgets(&mut profile);
    let outcome =
        app.suggest_topics_for_session(&session.id.short_ref(), digest_route(&profile, &provider))?;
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
    contract_driven_budgets(&mut profile);
    assert!(
        app.run_digest(
            &session.id.short_ref(),
            Some(&packet.packet_id),
            digest_route(&profile, &provider),
        )
        .is_err()
    );
    let failed_jobs = app.list_processing_jobs(Some(JobState::Failed), 10)?;
    assert_eq!(failed_jobs.len(), 1);
    let details = app.show_processing_job(&failed_jobs[0].id.short_ref())?;
    assert_eq!(details.runs.len(), 1);
    let run_id = details.runs[0].id.to_string();
    let manifest_relative = std::path::PathBuf::from(".nemo/digests/runs")
        .join(session.id.to_string())
        .join(format!("run-{run_id}"))
        .join("manifest.json");
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(app.vault().resolve_relative(&manifest_relative)?)?)?;
    assert_eq!(manifest["status"], "failed");
    let operation_id = manifest["ai_operation_id"]
        .as_str()
        .ok_or("opération nemo-ai absente du manifeste d'échec")?;
    let ai_run = nemo_ai::AiRunStore::open(app.vault())
        .get(operation_id)?
        .ok_or("opération nemo-ai introuvable")?;
    assert_eq!(ai_run.state, nemo_ai::AiRunState::Failed);
    // Une preuve invalide n'est jamais checkpointée comme étape validée.
    assert!(nemo_ai::AiCheckpointStore::open(app.vault()).list(operation_id)?.is_empty());
    let run_directory = std::path::PathBuf::from(".nemo/digests/runs")
        .join(session.id.to_string())
        .join(format!("run-{run_id}"));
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
    contract_driven_budgets(&mut profile);
    let run = app.run_digest(
        &session.id.short_ref(),
        Some(&packet.packet_id),
        digest_route(&profile, &provider),
    )?;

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
    contract_driven_budgets(&mut profile);

    let topic_input = crate::SuggestTopicsForSessionInput {
        session_reference: session.id.short_ref(),
        recompute: false,
    };
    let mut topic_progress = Vec::new();
    let outcome = app
        .suggest_topics_for_session_use_case(
            &topic_input,
            digest_route(&profile, &provider),
            &mut |event| topic_progress.push(event),
        )?
        .data;
    assert_eq!(outcome.suggestion_count, 1);
    assert_eq!(outcome.validation_state, "valid");
    let runs = app.list_ai_runs(Some("topic_suggestions"), 10)?;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].operation_id, outcome.ai_operation_id);
    assert_eq!(runs[0].state, nemo_ai::AiRunState::Completed);
    let inspection = app.show_ai_run(&outcome.ai_operation_id)?;
    assert!(!inspection.checkpoints.is_empty(), "le résultat validé est checkpointé");
    assert!(
        topic_progress.iter().any(|event| event.run_id.as_deref() == Some(outcome.run_id.as_str())),
        "la progression doit exposer le run de suggestions"
    );
    assert!(app.vault().resolve_relative(&outcome.input_manifest_path)?.is_file());
    assert!(app.vault().resolve_relative(&outcome.output_path)?.is_file());
    assert!(app.vault().resolve_relative(&outcome.manifest_path)?.is_file());

    // Entrées identiques : le run précédent est renvoyé, sans appel ni écriture.
    let silent_provider = StaticDigestProvider { output: "invalide".to_owned() };
    let reused = app
        .suggest_topics_for_session_use_case(
            &topic_input,
            digest_route(&profile, &silent_provider),
            &mut |_| {},
        )?
        .data;
    assert!(reused.reused_existing);
    assert_eq!(reused.run_id, outcome.run_id);
    assert_eq!(reused.suggestions.len(), 1);
    assert_eq!(app.list_ai_runs(Some("topic_suggestions"), 10)?.len(), 1);
    // `--recompute` : nouvelle opération, puis fusion ; la proposition de même
    // cible remplace la suggestion en attente au lieu de la dupliquer.
    let recomputed = app
        .suggest_topics_for_session_use_case(
            &crate::SuggestTopicsForSessionInput {
                session_reference: session.id.short_ref(),
                recompute: true,
            },
            digest_route(&profile, &provider),
            &mut |_| {},
        )?
        .data;
    assert!(!recomputed.reused_existing);
    assert_ne!(recomputed.run_id, outcome.run_id);
    assert_eq!(recomputed.suggestions.len(), 1);
    assert_eq!(recomputed.suggestions[0].id, outcome.suggestions[0].id, "remplacée sur place");
    assert_eq!(recomputed.suggestions[0].model_run_id, recomputed.run_id);
    assert_eq!(app.list_ai_runs(Some("topic_suggestions"), 10)?.len(), 2);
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
    let rejected_run = app.suggest_topics_for_session(
        &session.id.short_ref(),
        digest_route(&profile, &rejected_provider),
    )?;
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
    // Mêmes entrées et même modèle : le moteur réutiliserait le résultat
    // précédent ; un autre modèle produit une nouvelle réponse.
    let mut collision_profile = profile.clone();
    collision_profile.model = "topic-review-collision-model".to_owned();
    assert!(
        app.suggest_topics_for_session(
            &session.id.short_ref(),
            digest_route(&collision_profile, &collision_provider)
        )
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
            assert!(manifest.get("ai_operation_id").is_some());
        }
    }
    assert_eq!(suggestion_runs, 4);
    assert_eq!(invalid_manifests, 1);
    assert_eq!(app.list_topics(Some(&course.id.short_ref()))?.len(), 1);
    assert_eq!(app.current_context()?, context_before);
    Ok(())
}

/// Adaptateur brut : il ne gère ni quotas, ni retries, ni fallbacks.
struct RawAdapterProvider;

impl LlmProvider for RawAdapterProvider {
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
        _request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        Err(LlmError::Provider("un adaptateur brut ne doit jamais être appelé".to_owned()))
    }
}

#[test]
fn ai_features_refuse_a_provider_that_bypasses_the_nemo_ai_runtime()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Route nemo-ai", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let mut profile = ProviderProfile::new(
        "raw-test".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model".to_owned(),
    );
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
    let provider = RawAdapterProvider;
    let is_route_refusal = |message: String| message.contains("route nemo-ai");

    let digest = app.run_digest(&session.id.short_ref(), None, digest_route(&profile, &provider));
    assert!(digest.is_err_and(|error| is_route_refusal(error.to_string())));
    let topics =
        app.suggest_topics_for_session(&session.id.short_ref(), digest_route(&profile, &provider));
    assert!(topics.is_err_and(|error| is_route_refusal(error.to_string())));
    let questions = app.generate_question_drafts_for_digest(
        "run-inexistant",
        &[],
        5,
        digest_route(&profile, &provider),
    );
    assert!(questions.is_err_and(|error| is_route_refusal(error.to_string())));
    Ok(())
}

/// `digest run` (cas d'usage) : préflight sur l'empreinte métier des entrées.
#[test]
fn digest_run_preflight_resumes_reuses_refuses_and_abandons_by_inputs()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Préflight Digest", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source_text = "La régression décrit une relation entre variables.";
    let source_path = directory.path().join("regression.txt");
    std::fs::write(&source_path, source_text)?;
    let source = app.ingest_add(
        &source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    let mut profile = ProviderProfile::new(
        "preflight-compatible".to_owned(),
        ProviderKind::OpenAiCompatible,
        "preflight-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
    contract_driven_budgets(&mut profile);
    let valid = StaticDigestProvider {
        output: serde_json::json!({
            "schema_version": 1,
            "items": [{
                "id": "definition-regression",
                "kind": "definition",
                "content": "Définition de la régression.",
                "review_state": "needs_review",
                "topic_ids": [],
                "evidence": [{
                    "resource_id": source.material.id.to_string(),
                    "session_id": session.id.to_string(),
                    "quote_or_excerpt": source_text
                }]
            }]
        })
        .to_string(),
    };
    let invalid = StaticDigestProvider { output: "{ invalid json".to_owned() };
    let run = |mode: crate::DigestRunMode,
               instructions: Option<&str>,
               provider: &StaticDigestProvider|
     -> Result<crate::DigestRunOutcome, crate::AppError> {
        app.run_digest_use_case(
            &crate::RunDigestInput {
                session_reference: session.id.short_ref(),
                packet_reference: Some(packet.packet_id.clone()),
                detail_level: crate::DigestDetailLevel::Detailed,
                user_instructions: instructions.map(str::to_owned),
                mode,
                enrich: false,
            },
            digest_route(&profile, provider),
            &mut |_| {},
        )
        .map(|result| result.data)
    };
    let digest_job_count = |app: &NemoApp| -> Result<usize, crate::AppError> {
        Ok(app
            .list_processing_jobs(None, 100)?
            .iter()
            .filter(|job| job.job_type == nemo_domain::ProcessingJobType::Digest)
            .count())
    };

    // Un échec laisse un run incomplet ; la relance aux mêmes entrées le reprend.
    assert!(run(crate::DigestRunMode::Auto, None, &invalid).is_err());
    let failed = app.list_resumable_digest_runs(10)?;
    assert_eq!(failed.len(), 1);
    assert!(!failed[0].legacy_pipeline && failed[0].digest_input_fingerprint.is_some());
    let resumed = run(crate::DigestRunMode::Auto, None, &valid)?;
    assert_eq!(resumed.disposition, crate::DigestRunDisposition::Resumed);
    assert_eq!(resumed.job_reference, failed[0].job_reference);
    assert_eq!(digest_job_count(&app)?, 1);

    // Mêmes entrées, run terminé : réutilisé sans nouveau job ni appel IA.
    let reused = run(crate::DigestRunMode::Auto, None, &invalid)?;
    assert_eq!(reused.disposition, crate::DigestRunDisposition::ReusedExisting);
    assert_eq!(reused.run_reference, resumed.run_reference);
    assert_eq!(reused.digest_path, resumed.digest_path);
    assert_eq!(reused.item_count, 1);
    assert_eq!(digest_job_count(&app)?, 1);
    let preflight = app.preflight_digest_run(
        &crate::RunDigestInput {
            session_reference: session.id.short_ref(),
            packet_reference: Some(packet.packet_id.clone()),
            detail_level: crate::DigestDetailLevel::Detailed,
            user_instructions: None,
            mode: crate::DigestRunMode::Auto,
            enrich: false,
        },
        &profile,
    )?;
    assert_eq!(
        preflight.completed.as_ref().map(|run| run.run_reference.as_str()),
        Some(resumed.run_reference.as_str())
    );
    assert!(preflight.incomplete.is_empty());

    // `--recompute` crée un nouveau run même aux mêmes entrées.
    let recomputed = run(crate::DigestRunMode::Recompute, None, &valid)?;
    assert_eq!(recomputed.disposition, crate::DigestRunDisposition::Generated);
    assert_ne!(recomputed.run_reference, resumed.run_reference);
    assert_eq!(digest_job_count(&app)?, 2);

    // Un run incomplet sur d'autres entrées bloque la génération automatique.
    assert!(
        run(crate::DigestRunMode::Auto, Some("Insiste sur les hypothèses."), &invalid).is_err()
    );
    let stale = app.list_resumable_digest_runs(10)?;
    assert_eq!(stale.len(), 1);
    let refused = run(crate::DigestRunMode::Auto, None, &valid);
    let Err(crate::AppError::Core(nemo_core::CoreError::Conflict(message))) = refused else {
        return Err(format!("refus attendu, obtenu {refused:?}").into());
    };
    assert!(message.contains(&format!("--resume {}", stale[0].run_reference)), "{message}");
    assert!(message.contains("--abandon"), "{message}");
    assert!(run(crate::DigestRunMode::Recompute, None, &valid).is_err());

    // `--abandon` annule le run incomplet puis recalcule sur les entrées actuelles.
    let regenerated = run(crate::DigestRunMode::Abandon, None, &valid)?;
    assert_eq!(regenerated.disposition, crate::DigestRunDisposition::Generated);
    assert_eq!(regenerated.abandoned_run_references, vec![stale[0].run_reference.clone()]);
    assert!(app.list_resumable_digest_runs(10)?.is_empty());
    assert_eq!(app.show_processing_job(&stale[0].job_reference)?.job.state, JobState::Cancelled);

    // `--resume <run>` reprend explicitement un run avec ses entrées d'origine.
    assert!(run(crate::DigestRunMode::Auto, Some("Autre consigne."), &invalid).is_err());
    let pending = app.list_resumable_digest_runs(10)?;
    let explicit = run(
        crate::DigestRunMode::Resume { run_reference: pending[0].run_reference.clone() },
        None,
        &valid,
    )?;
    assert_eq!(explicit.disposition, crate::DigestRunDisposition::Resumed);
    assert_eq!(explicit.job_reference, pending[0].job_reference);
    Ok(())
}
