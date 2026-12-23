//! Tests de la stratégie Digest sur le moteur `nemo-ai`.

use super::*;
use nemo_ai::{
    AiExecutionEngine, AiExecutionMode, AiExecutionRequest, AiRunOptions, NoopAiEventSink,
    ProviderCapabilities, ProviderKind, StructuredRequest, StructuredResponse,
};
use std::sync::Mutex;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const SESSION_ID: &str = "0193a8f2-0000-7000-8000-000000000001";
const PDF_ID: &str = "0193a8f2-0000-7000-8000-0000000000a1";
const TEXT_ID: &str = "0193a8f2-0000-7000-8000-0000000000b2";

fn chunk(chunk_id: &str, source_id: &str, format: &str, content: String) -> DigestContextChunk {
    DigestContextChunk {
        chunk_id: chunk_id.to_owned(),
        source_id: source_id.to_owned(),
        source_kind: "professor_material".to_owned(),
        source_title: "Support".to_owned(),
        source_media_kind: if format == "pdf_page" { "pdf" } else { "text" }.to_owned(),
        source_format: format.to_owned(),
        source_revision_id: None,
        page_number: (format == "pdf_page").then_some(1),
        start_ms: None,
        end_ms: None,
        content,
        compaction: None,
    }
}

fn input(chunks: Vec<DigestContextChunk>) -> DigestOperationInput {
    DigestOperationInput {
        session_id: SESSION_ID.to_owned(),
        session_title: "Analyse".to_owned(),
        detail_level: DigestDetailLevel::Standard,
        user_instructions: None,
        lexicon_terms: Vec::new(),
        chunks,
    }
}

fn paragraph(index: usize) -> String {
    format!(
        "Paragraphe {index}. La dérivée mesure la variation instantanée d'une fonction. {}\n\n",
        "Le cours détaille les limites et les exemples associés. ".repeat(40)
    )
}

fn profile(context_tokens: u32) -> Result<ProviderProfile, Box<dyn std::error::Error>> {
    let mut profile =
        ProviderProfile::new("digest-test".to_owned(), ProviderKind::Ollama, "model".to_owned());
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
    ratios.reduce_fan_in_multiplier = u32::MAX;
    ratios.reduce_fan_in_divisor = 1;
    profile.model_contract.output_estimation.expected_output_percent_of_input = 0;
    profile.validate()?;
    Ok(profile)
}

/// Fournisseur déterministe : un élément par chunk au Map (citation exacte
/// du premier segment), concaténation des éléments au Reduce.
#[derive(Default)]
struct DigestProvider {
    prompt_versions: Mutex<Vec<String>>,
}

impl DigestProvider {
    fn calls(&self) -> Vec<String> {
        self.prompt_versions.lock().map(|calls| calls.clone()).unwrap_or_default()
    }

    fn respond(&self, request: &StructuredRequest) -> Result<serde_json::Value, LlmError> {
        let invalid = |message: &str| LlmError::InvalidRequest(message.to_owned());
        if request.prompt_version == DIGEST_PROMPT_VERSION {
            let context = request
                .user_prompt
                .split("CONTEXTE_JSON\n")
                .nth(1)
                .and_then(|rest| rest.split("\nFIN_CONTEXTE_JSON").next())
                .ok_or_else(|| invalid("contexte One-Shot absent"))?;
            let context: serde_json::Value = serde_json::from_str(context)
                .map_err(|_| invalid("contexte One-Shot illisible"))?;
            let chunk = &context["chunks"][0];
            return Ok(serde_json::json!({
                "schema_version": 3,
                "items": [{
                    "id": "item-1", "kind": "definition", "subtype": null,
                    "content": "La dérivée mesure une variation instantanée.",
                    "review_state": "needs_review", "topic_ids": [],
                    "evidence": [{"chunk_id": chunk["chunk_id"], "quote_or_excerpt": null}],
                    "latex": null, "explanation": null, "purposes": ["understand"],
                    "importance": "important",
                    "presentation": {"compact": null, "detailed": null},
                    "origin": {"type": "source_extracted", "derived_from_item_ids": [], "instruction_ref": null}
                }]
            }));
        }
        let payload: serde_json::Value =
            serde_json::from_str(&request.user_prompt).map_err(|_| invalid("prompt illisible"))?;
        if request.prompt_version == DIGEST_FRAGMENT_PROMPT_VERSION {
            let unit = &payload["work_unit"];
            let items = payload["input_chunks"]
                .as_array()
                .ok_or_else(|| invalid("chunks absents"))?
                .iter()
                .enumerate()
                .map(|(index, chunk)| {
                    let quote = chunk["segments"][0]["text"]
                        .as_str()
                        .map(|text| text.chars().take(40).collect::<String>());
                    serde_json::json!({
                        "id": format!("map-{index}"), "kind": "summary", "subtype": null,
                        "content": "Synthèse partielle.", "topic_ids": [],
                        "evidence": [{"chunk_id": chunk["chunk_id"], "quote_or_excerpt": quote}],
                        "latex": null, "explanation": null, "purposes": ["understand"],
                        "importance": "important",
                        "presentation": {"compact": null, "detailed": null},
                        "origin": {"type": "source_extracted", "derived_from_item_ids": [], "instruction_ref": null}
                    })
                })
                .collect::<Vec<_>>();
            return Ok(serde_json::json!({
                "schema_version": 2,
                "fragment_id": unit["expected_fragment_id"],
                "work_unit_id": unit["work_unit_id"],
                "input_chunk_ids": unit["expected_input_chunk_ids"],
                "items": items
            }));
        }
        let unit = &payload["reduce_unit"];
        let items = payload["fragments"]
            .as_array()
            .ok_or_else(|| invalid("fragments absents"))?
            .iter()
            .filter_map(|fragment| fragment["items"].as_array())
            .flatten()
            .enumerate()
            .map(|(index, item)| {
                let mut item = item.clone();
                item["id"] = serde_json::json!(format!("reduced-{index}"));
                item
            })
            .collect::<Vec<_>>();
        Ok(serde_json::json!({
            "schema_version": 2,
            "fragment_id": unit["fragment_id"],
            "work_unit_id": unit["work_unit_id"],
            "input_chunk_ids": unit["expected_input_chunk_ids"],
            "items": items
        }))
    }
}

impl nemo_ai::LlmProvider for DigestProvider {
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
        if let Ok(mut calls) = self.prompt_versions.lock() {
            calls.push(request.prompt_version.clone());
        }
        let output = self.respond(request)?;
        Ok(StructuredResponse {
            provider_id: self.id().to_owned(),
            provider_profile_id: None,
            model: request.model.clone(),
            output_text: output.to_string(),
            raw_response: None,
            usage: None,
            finish_reason: Some("stop".to_owned()),
        })
    }
}

fn execute(
    vault: &Vault,
    profile: &ProviderProfile,
    provider: &DigestProvider,
    input: &DigestOperationInput,
) -> Result<(DigestDraft, nemo_ai::AiExecutionReport), Box<dyn std::error::Error>> {
    let strategy = DigestStrategy::new(input.clone(), 0.0)?;
    let value = input.to_value()?;
    let engine = AiExecutionEngine::in_memory();
    let (result, report) = engine.execute(AiExecutionRequest {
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
    Ok((serde_json::from_value(result)?, report))
}

#[test]
fn digest_map_reduce_runs_on_the_engine_and_a_completed_result_is_reused() -> TestResult {
    let directory = tempfile::tempdir()?;
    let vault = Vault::initialize(directory.path().join("vault"), "Europe/Paris")?;
    let chunks = (1..=12)
        .map(|page| chunk(&format!("{PDF_ID}:p{page}"), PDF_ID, "pdf_page", paragraph(page)))
        .chain(std::iter::once(chunk(
            &format!("{TEXT_ID}:text"),
            TEXT_ID,
            "text_file",
            paragraph(99),
        )))
        .collect::<Vec<_>>();
    let input = input(chunks);
    let profile = profile(16_384)?;
    let provider = DigestProvider::default();

    let (draft, report) = execute(&vault, &profile, &provider, &input)?;
    assert_eq!(report.mode, AiExecutionMode::MapReduce);
    assert!(report.map_units > 1);
    assert!(report.reduce_levels >= 1);
    assert_eq!(draft.items.len(), 13);
    let resources = draft
        .items
        .iter()
        .flat_map(|item| item.evidence.iter())
        .map(|evidence| evidence.resource_id.as_str())
        .collect::<HashSet<_>>();
    assert_eq!(resources, HashSet::from([PDF_ID, TEXT_ID]));
    assert!(draft.items.iter().all(|item| item.id.starts_with("digest-item-")));
    let calls = provider.calls().len();

    // Mêmes entrées : le résultat terminé est servi sans aucun appel.
    let (again, reused) = execute(&vault, &profile, &provider, &input)?;
    assert!(reused.reused_result);
    assert_eq!(again, draft);
    assert_eq!(provider.calls().len(), calls);
    Ok(())
}

#[test]
fn digest_one_shot_resolves_chunk_evidence() -> TestResult {
    let directory = tempfile::tempdir()?;
    let vault = Vault::initialize(directory.path().join("vault"), "Europe/Paris")?;
    let input = input(vec![chunk(&format!("{PDF_ID}:p1"), PDF_ID, "pdf_page", paragraph(1))]);
    let provider = DigestProvider::default();
    let (draft, report) = execute(&vault, &profile(128_000)?, &provider, &input)?;
    assert_eq!(report.mode, AiExecutionMode::OneShot);
    assert_eq!(provider.calls(), vec![DIGEST_PROMPT_VERSION.to_owned()]);
    assert_eq!(draft.items[0].evidence[0].resource_id, PDF_ID);
    assert_eq!(draft.items[0].evidence[0].page_number, Some(1));
    Ok(())
}

fn map_items(strategy: &DigestStrategy) -> Result<Vec<AiWorkItem>, AiError> {
    strategy.map_items(&serde_json::Value::Null)
}

fn fragment_value(
    identity: &FragmentIdentity,
    chunk_id: &str,
    quote: Option<&str>,
) -> serde_json::Value {
    serde_json::json!({
        "schema_version": 2,
        "fragment_id": identity.fragment_id,
        "work_unit_id": identity.work_unit_id,
        "input_chunk_ids": identity.input_chunk_ids,
        "items": [{
            "id": "a", "kind": "summary", "subtype": null, "content": "Synthèse.",
            "topic_ids": [], "evidence": [{"chunk_id": chunk_id, "quote_or_excerpt": quote}],
            "latex": null, "explanation": null, "purposes": ["understand"],
            "importance": "important", "presentation": {"compact": null, "detailed": null},
            "origin": {"type": "source_extracted", "derived_from_item_ids": [], "instruction_ref": null}
        }]
    })
}

#[test]
fn map_results_must_cite_exactly_the_transmitted_text() -> TestResult {
    let text_chunk = format!("{TEXT_ID}:text");
    let strategy = DigestStrategy::new(
        input(vec![chunk(&text_chunk, TEXT_ID, "text_file", paragraph(1))]),
        0.0,
    )?;
    let items = map_items(&strategy)?;
    let identity = DigestStrategy::map_identity(&items)?;
    let context = AiStageContext { unit_id: "map-test", input: AiStageInput::Map(&items) };

    let exact = fragment_value(&identity, &text_chunk, Some("La dérivée mesure"));
    assert!(strategy.accept_stage_result(&context, exact).is_ok());
    // Une citation inexacte ou absente écarte l'élément qui n'a pas d'autre preuve, sans faire
    // échouer l'unité Map (et donc tout le digest).
    let item_count = |value: serde_json::Value| -> Result<usize, Box<dyn std::error::Error>> {
        let accepted = strategy.accept_stage_result(&context, value)?;
        Ok(accepted["fragment"]["items"].as_array().map_or(0, Vec::len))
    };
    let invented = fragment_value(&identity, &text_chunk, Some("Une citation inventée"));
    assert_eq!(item_count(invented)?, 0);
    let missing_quote = fragment_value(&identity, &text_chunk, None);
    assert_eq!(item_count(missing_quote)?, 0);

    // Une preuve exacte à côté d'une preuve inventée garde l'élément, avec la seule preuve exacte.
    let mut mixed = fragment_value(&identity, &text_chunk, Some("La dérivée mesure"));
    mixed["items"][0]["evidence"] = serde_json::json!([
        {"chunk_id": text_chunk, "quote_or_excerpt": "Une citation inventée"},
        {"chunk_id": text_chunk, "quote_or_excerpt": "La dérivée mesure"}
    ]);
    let accepted = strategy.accept_stage_result(&context, mixed)?;
    let evidence = &accepted["fragment"]["items"][0]["evidence"];
    assert_eq!(evidence.as_array().map(Vec::len), Some(1), "{accepted}");
    assert_eq!(evidence[0]["quote_or_excerpt"], "La dérivée mesure");

    Ok(())
}

#[test]
fn map_refuses_topic_ids_before_the_unit_is_checkpointed() -> TestResult {
    let pdf_chunk = format!("{PDF_ID}:p1");
    let strategy =
        DigestStrategy::new(input(vec![chunk(&pdf_chunk, PDF_ID, "pdf_page", paragraph(1))]), 0.0)?;
    let items = map_items(&strategy)?;
    let identity = DigestStrategy::map_identity(&items)?;
    let context = AiStageContext { unit_id: "map-test", input: AiStageInput::Map(&items) };
    let mut value = fragment_value(&identity, &pdf_chunk, Some("La dérivée"));
    value["items"][0]["topic_ids"] = serde_json::json!(["bogus-topic"]);
    let error = strategy
        .accept_stage_result(&context, value)
        .err()
        .ok_or_else(|| std::io::Error::other("un topic_ids non vide doit être refusé au Map"))?;
    assert!(matches!(error, AiError::InvalidResult(_)), "{error}");
    let shown = crate::AppError::from(error).to_string();
    assert_eq!(shown.matches("résultat métier invalide").count(), 1, "{shown}");
    Ok(())
}

#[test]
fn an_empty_final_digest_names_the_way_out() -> TestResult {
    let pdf_chunk = format!("{PDF_ID}:p1");
    let strategy =
        DigestStrategy::new(input(vec![chunk(&pdf_chunk, PDF_ID, "pdf_page", paragraph(1))]), 0.0)?;
    let items = map_items(&strategy)?;
    let identity = DigestStrategy::map_identity(&items)?;
    let context = AiStageContext { unit_id: "map-test", input: AiStageInput::Map(&items) };
    let mut value = fragment_value(&identity, &pdf_chunk, Some("La dérivée"));
    value["items"] = serde_json::json!([]);
    let accepted = strategy.accept_stage_result(&context, value)?;
    let error = strategy
        .finalize(AiStageResult { id: "root".to_owned(), value: accepted })
        .err()
        .ok_or_else(|| std::io::Error::other("un digest vide doit échouer"))?;
    let shown = error.to_string();
    assert!(shown.contains("nemo digest run <séance> --abandon"), "{shown}");
    assert!(matches!(&error, AiError::InvalidResult(message) if message == EMPTY_DIGEST_MESSAGE));
    Ok(())
}

#[test]
fn a_digest_emptied_by_unconfirmed_evidence_gives_the_causes() -> TestResult {
    let text_chunk = format!("{TEXT_ID}:text");
    let strategy = DigestStrategy::new(
        input(vec![chunk(&text_chunk, TEXT_ID, "text_file", paragraph(1))]),
        0.0,
    )?;
    let items = map_items(&strategy)?;
    let identity = DigestStrategy::map_identity(&items)?;
    let context = AiStageContext { unit_id: "map", input: AiStageInput::Map(&items) };
    let mut value = fragment_value(&identity, &text_chunk, Some("Citation inventée"));
    value["items"][0]["content"] = serde_json::json!("Une affirmation inventée.");
    let accepted = strategy.accept_stage_result(&context, value)?;
    let error = strategy
        .finalize(AiStageResult { id: "root".to_owned(), value: accepted })
        .err()
        .ok_or_else(|| std::io::Error::other("un digest vidé doit échouer"))?;
    let shown = error.to_string();
    assert!(shown.contains("la source n'en confirme aucun"), "{shown}");
    assert!(shown.contains("Une affirmation inventée"), "{shown}");
    assert!(shown.contains("nemo digest run <séance> --abandon"), "{shown}");
    assert!(!shown.contains("n'a extrait aucun"), "{shown}");
    assert!(is_empty_digest_error(&crate::AppError::from(error)));
    Ok(())
}

#[test]
fn only_a_final_empty_digest_error_gives_the_empty_failure_code() {
    let empty = crate::AppError::from(AiError::InvalidResult(EMPTY_DIGEST_MESSAGE.to_owned()));
    assert!(is_empty_digest_error(&empty));
    let transport = crate::AppError::from(AiError::Provider(nemo_ai::LlmError::Provider(
        "connexion refusée".to_owned(),
    )));
    assert!(!is_empty_digest_error(&transport));
    let other = crate::AppError::from(AiError::InvalidResult("autre refus".to_owned()));
    assert!(!is_empty_digest_error(&other));
}

#[test]
fn reduce_cannot_introduce_evidence_absent_from_its_children() -> TestResult {
    let pdf_chunk = format!("{PDF_ID}:p1");
    let strategy =
        DigestStrategy::new(input(vec![chunk(&pdf_chunk, PDF_ID, "pdf_page", paragraph(1))]), 0.0)?;
    let items = map_items(&strategy)?;
    let map_identity = DigestStrategy::map_identity(&items)?;
    let map_context = AiStageContext { unit_id: "map", input: AiStageInput::Map(&items) };
    let child = strategy.accept_stage_result(
        &map_context,
        fragment_value(&map_identity, &pdf_chunk, Some("La dérivée")),
    )?;
    let children = vec![
        AiStageResult { id: "c1".to_owned(), value: child.clone() },
        AiStageResult { id: "c2".to_owned(), value: child },
    ];
    let fragments = child_fragments(&children)?;
    let identity = DigestStrategy::reduce_identity(&fragments);
    let context = AiStageContext { unit_id: "reduce", input: AiStageInput::Reduce(&children) };

    let kept = fragment_value(&identity, &pdf_chunk, Some("La dérivée"));
    assert!(strategy.accept_stage_result(&context, kept).is_ok());
    let changed = fragment_value(&identity, &pdf_chunk, Some("La dérivée mesure"));
    assert!(strategy.accept_stage_result(&context, changed).is_err());
    Ok(())
}

#[test]
fn oversized_items_split_at_semantic_boundaries_with_bounded_overlap() -> TestResult {
    let pdf_chunk = format!("{PDF_ID}:p1");
    let content = (1..=4).map(paragraph).collect::<String>();
    let strategy = DigestStrategy::new(
        input(vec![chunk(&pdf_chunk, PDF_ID, "pdf_page", content.clone())]),
        0.0,
    )?;
    let item = map_items(&strategy)?.remove(0);
    let pieces = strategy.split_oversized_item(&item)?.ok_or("subdivision attendue")?;
    assert_eq!(pieces.len(), 2);
    let first = item_payload(&pieces[0])?;
    let second = item_payload(&pieces[1])?;
    let first_own = &first.segments[0];
    let second_own = second.segments.iter().find(|segment| !segment.overlap).ok_or("contenu")?;
    assert_eq!(first_own.start_byte, 0);
    assert_eq!(first_own.end_byte, second_own.start_byte);
    assert_eq!(second_own.end_byte, content.len());
    assert_eq!(format!("{}{}", first_own.text, second_own.text), content);
    let overlap = second.segments.iter().find(|segment| segment.overlap).ok_or("overlap")?;
    assert_eq!(overlap.end_byte, first_own.end_byte);
    assert!(overlap.text.len() <= first_own.text.len() / OVERLAP_DIVISOR);
    // Les identifiants restent stables et distincts du chunk entier.
    assert_ne!(pieces[0].id, pieces[1].id);
    assert!(pieces.iter().all(|piece| piece.id.starts_with(&pdf_chunk)));

    // Subdivisions successives : le contexte hérité reste borné au quart du
    // contenu propre de chaque morceau, sinon la subdivision ne converge pas.
    let mut current = pieces[1].clone();
    for _ in 0..4 {
        let Some(mut pieces) = strategy.split_oversized_item(&current)? else {
            break;
        };
        for piece in &pieces {
            let payload = item_payload(piece)?;
            let own = payload.segments.iter().find(|segment| !segment.overlap).ok_or("own")?;
            let overlap_len = payload
                .segments
                .iter()
                .filter(|segment| segment.overlap)
                .map(|segment| segment.text.len())
                .sum::<usize>();
            assert!(overlap_len <= own.text.len() / OVERLAP_DIVISOR);
        }
        current = pieces.remove(0);
    }
    Ok(())
}

#[test]
fn what_a_map_unit_drops_is_named_and_survives_reduce_and_the_final_result() -> TestResult {
    let text_chunk = format!("{TEXT_ID}:text");
    let strategy = DigestStrategy::new(
        input(vec![chunk(&text_chunk, TEXT_ID, "text_file", paragraph(1))]),
        0.0,
    )?;
    let items = map_items(&strategy)?;
    let identity = DigestStrategy::map_identity(&items)?;
    let context = AiStageContext { unit_id: "map", input: AiStageInput::Map(&items) };
    let mut value = fragment_value(&identity, &text_chunk, Some("La dérivée mesure"));
    let mut invented = value["items"][0].clone();
    invented["id"] = serde_json::json!("b");
    invented["content"] = serde_json::json!("Une affirmation que la source ne contient pas.");
    invented["evidence"] =
        serde_json::json!([{"chunk_id": text_chunk, "quote_or_excerpt": "Citation inventée"}]);
    value["items"] = serde_json::json!([value["items"][0].clone(), invented]);
    // Ce que le modèle met dans `dropped` est ignoré.
    value["dropped"] = serde_json::json!(["motif forgé"]);

    let child = strategy.accept_stage_result(&context, value)?;
    assert_eq!(child["fragment"]["items"].as_array().map(Vec::len), Some(1), "{child}");
    let causes = child["fragment"]["dropped"].as_array().cloned().unwrap_or_default();
    assert_eq!(causes.len(), 1, "{child}");
    let cause = causes[0].as_str().unwrap_or_default();
    assert!(cause.contains("Une affirmation que la source ne contient pas"), "{cause}");
    assert!(cause.contains("citation ne se retrouve pas exactement"), "{cause}");

    // Reduce (le modèle ne voit ni ne réécrit `dropped`) transmet les motifs de ses enfants.
    let children = vec![AiStageResult { id: "c1".to_owned(), value: child }];
    let fragments = child_fragments(&children)?;
    let reduce_identity = DigestStrategy::reduce_identity(&fragments);
    let reduce_context =
        AiStageContext { unit_id: "reduce", input: AiStageInput::Reduce(&children) };
    let reduced = strategy.accept_stage_result(
        &reduce_context,
        fragment_value(&reduce_identity, &text_chunk, Some("La dérivée mesure")),
    )?;
    assert_eq!(reduced["fragment"]["dropped"], serde_json::json!([cause]));

    let result = strategy.finalize(AiStageResult { id: "root".to_owned(), value: reduced })?;
    assert_eq!(result["dropped"], serde_json::json!([cause]));
    assert_eq!(result["items"].as_array().map(Vec::len), Some(1));
    Ok(())
}
