//! Aides communes des tests Digest : routes, budgets et fournisseurs LLM factices.

use super::*;

/// Le paquet écrit par `digest prepare` respecte le schéma publié `digest-context`.
pub(super) fn assert_packet_follows_schema(
    packet: &DigestPreparedPacket,
) -> Result<(), Box<dyn std::error::Error>> {
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("../../../../../schemas/digest-context.schema.json"))?;
    let violations =
        crate::service::schema_check::violations(&schema, &serde_json::to_value(packet)?);
    assert!(violations.is_empty(), "paquet non conforme au schéma : {violations:#?}");
    Ok(())
}

/// Les scénarios de ces tests sont dimensionnés sur les budgets du contrat
/// modèle : les diviseurs du profil sont neutralisés (plafond 1, réserve de
/// contexte négligeable, fan-in Reduce non borné) pour que seul le contrat
/// décide One-Shot ou Map/Reduce. Un test qui veut un ratio précis le fixe après.
/// Route nemo-ai de test : moteur en mémoire propre à chaque appel.
pub(super) fn digest_route<'a>(
    profile: &'a ProviderProfile,
    provider: &'a dyn LlmProvider,
) -> nemo_ai::AiRoute<'a> {
    let execution: &'static nemo_ai::AiExecutionEngine =
        Box::leak(Box::new(nemo_ai::AiExecutionEngine::in_memory()));
    nemo_ai::AiRoute { profile, provider, execution }
}

/// Génération explicitement recalculée, sans préflight ni réutilisation d'un
/// résultat antérieur.
pub(super) fn recompute_digest(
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
            workload: None,
        },
        route,
        &mut |_| {},
    )
}

/// Manifeste d'un run Digest et étapes validées de son opération nemo-ai.
pub(super) fn run_engine_checkpoints(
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

pub(super) fn contract_driven_budgets(profile: &mut ProviderProfile) {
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

pub(super) struct StaticDigestProvider {
    pub(super) output: String,
}

pub(super) fn adapt_legacy_digest_fixture(output: &str, request: &StructuredRequest) -> String {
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

pub(super) struct SourceQuestionDigestProvider {
    pub(super) digest_output: String,
    pub(super) fail_enrichment: bool,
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

pub(super) struct MapReduceDigestProvider {
    pub(super) prompt_versions: std::sync::Mutex<Vec<String>>,
    pub(super) max_context_tokens: u32,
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
            "digest-reduce-fragment-v5" => {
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
pub(super) struct PipelineCoverageDigestProvider {
    pub(super) map_call_count: std::sync::atomic::AtomicUsize,
    pub(super) fail_map_call: Option<usize>,
    pub(super) failed_once: std::sync::atomic::AtomicBool,
    pub(super) invalid_map_evidence_call: Option<usize>,
    pub(super) invalid_map_evidence_once: std::sync::atomic::AtomicBool,
    pub(super) reduce_call_count: std::sync::atomic::AtomicUsize,
    pub(super) invalid_reduce_evidence_call: Option<usize>,
    pub(super) invalid_reduce_evidence_once: std::sync::atomic::AtomicBool,
    pub(super) map_work_unit_ids: std::sync::Mutex<Vec<String>>,
    pub(super) map_source_formats: std::sync::Mutex<Vec<String>>,
    pub(super) reduce_work_unit_ids: std::sync::Mutex<Vec<String>>,
}

impl PipelineCoverageDigestProvider {
    pub(super) fn new(fail_map_call: Option<usize>) -> Self {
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

    pub(super) fn with_invalid_map_evidence_call(mut self, call: usize) -> Self {
        self.invalid_map_evidence_call = Some(call);
        self
    }

    pub(super) fn with_invalid_reduce_evidence_call(mut self, call: usize) -> Self {
        self.invalid_reduce_evidence_call = Some(call);
        self
    }

    pub(super) fn response(
        &self,
        request: &StructuredRequest,
        output: String,
    ) -> StructuredResponse {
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
            "digest-reduce-fragment-v5" => {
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
pub(super) fn consolidate_reduce_items(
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

pub(super) struct FailFirstReduceDigestProvider {
    pub(super) inner: MapReduceDigestProvider,
    pub(super) failed: std::sync::atomic::AtomicBool,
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
        if request.prompt_version == "digest-reduce-fragment-v5"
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

/// Adaptateur brut : il ne gère ni quotas, ni retries, ni fallbacks.
pub(super) struct RawAdapterProvider;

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
