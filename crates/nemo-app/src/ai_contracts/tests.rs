use nemo_ai::{LlmError, MODEL_OUTCOME_SCHEMA_VERSION};
use nemo_domain::digest::{
    DIGEST_SCHEMA_VERSION, DigestEvidenceSource, DigestImportance, DigestItem, DigestOriginType,
    DigestReviewState, DigestTimeRange, LEGACY_DIGEST_SCHEMA_VERSION,
    LEGACY_DIGEST_V2_SCHEMA_VERSION, supports_digest_schema_version,
};
use serde_json::Value;

use super::digest::parse_digest_draft;
use super::digest_enrichment::DigestEnrichmentBatch;
use super::question_generation::{
    QuestionDraftBatch, question_draft_generation_prompt, question_draft_generation_schema,
};
use super::schema::{
    DIGEST_PROMPT_VERSION, QUESTION_DRAFT_GENERATION_PROMPT_VERSION,
    QUESTION_DRAFT_GENERATION_SCHEMA_VERSION, TOPIC_SUGGESTION_SCHEMA_VERSION,
    digest_enrichment_schema, digest_generation_schema, digest_schema, digest_system_prompt,
    digest_v2_schema, source_questions_schema, topic_suggestion_schema,
    topic_suggestion_system_prompt,
};
use super::source_questions::SourceQuestionBatch;
use super::topic_suggestions::TopicSuggestionDraft;

fn source() -> DigestEvidenceSource {
    DigestEvidenceSource {
        resource_id: "material-1".to_owned(),
        session_id: Some("session-1".to_owned()),
        page_numbers: vec![1, 2],
        time_ranges: vec![DigestTimeRange { start_ms: 1_000, end_ms: 8_000 }],
        text_chunks: Vec::new(),
        allow_resource_only: false,
    }
}

fn valid_json() -> String {
    serde_json::json!({
        "schema_version": 1,
        "items": [{
            "id": "definition-1",
            "kind": "definition",
            "content": "Une définition issue du support.",
            "review_state": "needs_review",
            "topic_ids": ["topic-regression"],
            "evidence": [{
                "resource_id": "material-1",
                "session_id": "session-1",
                "page_number": 2,
                "quote_or_excerpt": "Définition"
            }]
        }]
    })
    .to_string()
}

#[test]
fn accepts_a_page_evidence_from_the_prepared_packet() {
    let parsed = parse_digest_draft(&valid_json(), &[source()]);
    assert!(parsed.is_ok());
}

#[test]
fn digest_parser_accepts_best_effort_success_envelopes_and_typed_blocking_issues()
-> Result<(), LlmError> {
    let result: Value = serde_json::from_str(&valid_json())
        .map_err(|error| LlmError::InvalidResult(error.to_string()))?;
    let success = serde_json::json!({
        "schema_version": MODEL_OUTCOME_SCHEMA_VERSION,
        "outcome": "success",
        "result": result,
        "issue": null
    });
    assert!(parse_digest_draft(&success.to_string(), &[source()]).is_ok());

    let blocked = serde_json::json!({
        "schema_version": MODEL_OUTCOME_SCHEMA_VERSION,
        "outcome": "blocked",
        "result": null,
        "issue": {
            "kind": "contradictory_sources",
            "summary": "Les passages essentiels sont incompatibles.",
            "affected_input_refs": ["material-1"],
            "suggested_actions": ["Vérifier la source puis préparer à nouveau le digest."]
        }
    });
    let error = match parse_digest_draft(&blocked.to_string(), &[source()]) {
        Err(error) => error,
        Ok(_) => {
            return Err(LlmError::InvalidResult(
                "un blocage métier ne doit pas devenir un succès".to_owned(),
            ));
        }
    };
    assert!(matches!(error, LlmError::ModelOutcomeIssue(_)));
    assert!(!error.is_retryable());
    Ok(())
}

#[test]
fn accepts_resource_only_quote_for_non_paginated_text() -> Result<(), LlmError> {
    let mut text_source = source();
    text_source.page_numbers.clear();
    text_source.time_ranges.clear();
    text_source.allow_resource_only = true;
    text_source.text_chunks = vec!["un extrait exact du fichier texte".to_owned()];
    let mut value: Value = serde_json::from_str(&valid_json())
        .map_err(|error| LlmError::InvalidResult(error.to_string()))?;
    let evidence = value["items"][0]["evidence"][0]
        .as_object_mut()
        .ok_or_else(|| LlmError::InvalidResult("preuve de test absente".to_owned()))?;
    evidence.remove("page_number");
    evidence.insert("quote_or_excerpt".to_owned(), Value::String("extrait exact".to_owned()));
    let draft = parse_digest_draft(&value.to_string(), &[text_source])?;
    assert_eq!(draft.items.len(), 1);
    Ok(())
}

#[test]
fn rejects_non_matching_resource_only_quote() -> Result<(), LlmError> {
    let mut text_source = source();
    text_source.page_numbers.clear();
    text_source.time_ranges.clear();
    text_source.allow_resource_only = true;
    text_source.text_chunks = vec!["contenu réellement présent".to_owned()];
    let mut value: Value = serde_json::from_str(&valid_json())
        .map_err(|error| LlmError::InvalidResult(error.to_string()))?;
    let evidence = value["items"][0]["evidence"][0]
        .as_object_mut()
        .ok_or_else(|| LlmError::InvalidResult("preuve de test absente".to_owned()))?;
    evidence.remove("page_number");
    evidence.insert("quote_or_excerpt".to_owned(), Value::String("citation inventée".to_owned()));
    assert!(parse_digest_draft(&value.to_string(), &[text_source]).is_err());
    Ok(())
}

#[test]
fn rejects_resource_only_quote_for_paged_sources() -> Result<(), LlmError> {
    let mut value: Value = serde_json::from_str(&valid_json())
        .map_err(|error| LlmError::InvalidResult(error.to_string()))?;
    let evidence = value["items"][0]["evidence"][0]
        .as_object_mut()
        .ok_or_else(|| LlmError::InvalidResult("preuve de test absente".to_owned()))?;
    evidence.remove("page_number");
    evidence.insert("quote_or_excerpt".to_owned(), Value::String("extrait sans page".to_owned()));
    assert!(parse_digest_draft(&value.to_string(), &[source()]).is_err());
    Ok(())
}

#[test]
fn accepts_a_transcript_time_range_inside_the_source_chunk() {
    let raw = serde_json::json!({
        "schema_version": 1,
        "items": [{
            "id": "summary-1",
            "kind": "summary",
            "content": "Une explication orale.",
            "review_state": "needs_review",
            "topic_ids": [],
            "evidence": [{
                "resource_id": "material-1",
                "session_id": "session-1",
                "start_ms": 2_000,
                "end_ms": 4_000
            }]
        }]
    })
    .to_string();
    assert!(parse_digest_draft(&raw, &[source()]).is_ok());
}

#[test]
fn rejects_references_to_unknown_resources_or_pages() {
    let unknown = valid_json().replace("material-1", "unknown-material");
    assert!(parse_digest_draft(&unknown, &[source()]).is_err());
    let missing_page = valid_json().replace("\"page_number\":2", "\"page_number\":9");
    assert!(parse_digest_draft(&missing_page, &[source()]).is_err());
}

#[test]
fn rejects_invalid_time_ranges_and_unlocated_evidence() -> Result<(), Box<dyn std::error::Error>> {
    let invalid = serde_json::json!({
        "schema_version": 1,
        "items": [{
            "id": "summary-1",
            "kind": "summary",
            "content": "Texte",
            "review_state": "needs_review",
            "topic_ids": [],
            "evidence": [{
                "resource_id": "material-1",
                "start_ms": 7_000,
                "end_ms": 9_000
            }]
        }]
    })
    .to_string();
    assert!(parse_digest_draft(&invalid, &[source()]).is_err());
    let mut no_location: Value = serde_json::from_str(&valid_json())?;
    let evidence = no_location["items"]
        .as_array_mut()
        .and_then(|items| items.first_mut())
        .and_then(|item| item["evidence"].as_array_mut())
        .and_then(|items| items.first_mut())
        .and_then(Value::as_object_mut)
        .ok_or_else(|| std::io::Error::other("preuve de test introuvable"))?;
    let _ = evidence.remove("page_number");
    assert!(parse_digest_draft(&no_location.to_string(), &[source()]).is_err());
    Ok(())
}

#[test]
fn legacy_v1_digest_remains_readable_without_v2_metadata() {
    let parsed = parse_digest_draft(&valid_json(), &[source()]);
    assert!(parsed.is_ok());
    let draft = parsed.ok();
    assert_eq!(draft.as_ref().map(|value| value.schema_version), Some(1));
    assert!(draft.as_ref().is_some_and(|value| value.items[0].purposes.is_empty()));
    assert!(draft.as_ref().is_some_and(|value| value.items[0].importance.is_none()));
    assert!(draft.as_ref().is_some_and(|value| value.items[0].presentation.is_none()));
}

fn v2_json() -> String {
    let mut value: Value = serde_json::from_str(&valid_json()).unwrap_or(Value::Null);
    value["schema_version"] = Value::from(2);
    let item = &mut value["items"][0];
    item["purposes"] = serde_json::json!(["understand", "revise"]);
    item["importance"] = serde_json::json!("essential");
    item["presentation"] = serde_json::json!({
        "compact": "Définition condensée.",
        "detailed": null
    });
    value.to_string()
}

#[test]
fn v2_digest_accepts_pedagogical_metadata_and_optional_variants() {
    let parsed = parse_digest_draft(&v2_json(), &[source()]);
    assert!(parsed.is_ok());
    let draft = parsed.ok();
    assert_eq!(draft.as_ref().map(|value| value.schema_version), Some(2));
    assert_eq!(draft.as_ref().map(|value| value.items[0].purposes.len()), Some(2));
    assert_eq!(
        draft.as_ref().and_then(|value| value.items[0].importance),
        Some(DigestImportance::Essential)
    );
    assert_eq!(
        draft
            .as_ref()
            .and_then(|value| value.items[0].presentation.as_ref())
            .and_then(|value| value.compact.as_deref()),
        Some("Définition condensée.")
    );
    assert_eq!(
        draft.as_ref().map(|value| value.items[0].content.as_str()),
        Some("Une définition issue du support.")
    );
    let serialized = draft.as_ref().and_then(|value| serde_json::to_value(value).ok());
    assert_eq!(
        serialized
            .as_ref()
            .and_then(|value| value["items"][0]["presentation"]["detailed"].as_str()),
        None
    );
    assert!(serialized.as_ref().is_some_and(|value| {
        value["items"][0]["presentation"].get("detailed").is_some_and(Value::is_null)
    }));
}

#[test]
fn v2_digest_requires_non_empty_unique_purposes_importance_and_presentation() {
    let mut missing_purpose: Value = serde_json::from_str(&v2_json()).unwrap_or(Value::Null);
    missing_purpose["items"][0]["purposes"] = serde_json::json!([]);
    assert!(parse_digest_draft(&missing_purpose.to_string(), &[source()]).is_err());

    let mut duplicate_purpose: Value = serde_json::from_str(&v2_json()).unwrap_or(Value::Null);
    duplicate_purpose["items"][0]["purposes"] = serde_json::json!(["apply", "apply"]);
    assert!(parse_digest_draft(&duplicate_purpose.to_string(), &[source()]).is_err());

    let mut missing_importance: Value = serde_json::from_str(&v2_json()).unwrap_or(Value::Null);
    let _ =
        missing_importance["items"][0].as_object_mut().and_then(|item| item.remove("importance"));
    assert!(parse_digest_draft(&missing_importance.to_string(), &[source()]).is_err());

    let mut missing_presentation: Value = serde_json::from_str(&v2_json()).unwrap_or(Value::Null);
    let _ = missing_presentation["items"][0]
        .as_object_mut()
        .and_then(|item| item.remove("presentation"));
    assert!(parse_digest_draft(&missing_presentation.to_string(), &[source()]).is_err());

    let mut empty_variant: Value = serde_json::from_str(&v2_json()).unwrap_or(Value::Null);
    empty_variant["items"][0]["presentation"]["compact"] = serde_json::json!("  ");
    assert!(parse_digest_draft(&empty_variant.to_string(), &[source()]).is_err());
}

#[test]
fn v2_digest_rejects_invalid_importance_and_oversized_variants() {
    let mut invalid_importance: Value = serde_json::from_str(&v2_json()).unwrap_or(Value::Null);
    invalid_importance["items"][0]["importance"] = serde_json::json!("critical");
    assert!(parse_digest_draft(&invalid_importance.to_string(), &[source()]).is_err());

    let mut oversized_compact: Value = serde_json::from_str(&v2_json()).unwrap_or(Value::Null);
    oversized_compact["items"][0]["presentation"]["compact"] = serde_json::json!("x".repeat(4_001));
    assert!(parse_digest_draft(&oversized_compact.to_string(), &[source()]).is_err());

    let mut unknown_presentation_field: Value =
        serde_json::from_str(&v2_json()).unwrap_or(Value::Null);
    unknown_presentation_field["items"][0]["presentation"]["font_size"] = serde_json::json!(12);
    assert!(parse_digest_draft(&unknown_presentation_field.to_string(), &[source()]).is_err());
}

#[test]
fn v2_digest_supports_new_pedagogical_element_kinds() {
    let mut value: Value = serde_json::from_str(&v2_json()).unwrap_or(Value::Null);
    for kind in [
        "essential_point",
        "comprehension_question",
        "application",
        "key_command",
        "comparison",
        "exam_guidance",
        "revision_checklist",
    ] {
        value["items"][0]["kind"] = serde_json::json!(kind);
        assert!(
            parse_digest_draft(&value.to_string(), &[source()]).is_ok(),
            "kind invalide : {kind}"
        );
    }
    value["items"][0]["kind"] = serde_json::json!("unknown_element");
    assert!(parse_digest_draft(&value.to_string(), &[source()]).is_err());
}

#[test]
fn formula_requires_latex_and_explanation() -> Result<(), Box<dyn std::error::Error>> {
    let raw = serde_json::json!({
        "schema_version": 1,
        "items": [{
            "id": "formula-1",
            "kind": "formula",
            "content": "Relation mathématique",
            "review_state": "needs_review",
            "topic_ids": [],
            "evidence": [],
            "latex": "y = ax + b",
            "explanation": "Une relation affine."
        }]
    })
    .to_string();
    assert!(parse_digest_draft(&raw, &[source()]).is_ok());
    let mut invalid: Value = serde_json::from_str(&raw)?;
    let item = invalid["items"]
        .as_array_mut()
        .and_then(|items| items.first_mut())
        .and_then(Value::as_object_mut)
        .ok_or_else(|| std::io::Error::other("élément de formule introuvable"))?;
    let _ = item.remove("explanation");
    assert!(parse_digest_draft(&invalid.to_string(), &[source()]).is_err());
    Ok(())
}

#[test]
fn rejects_approved_state_and_unknown_fields_from_the_model() {
    let approved = valid_json().replace("needs_review", "approved");
    assert!(parse_digest_draft(&approved, &[source()]).is_err());
    let unknown =
        valid_json().replace("\"schema_version\":1", "\"schema_version\":1,\"accepted\":true");
    assert!(parse_digest_draft(&unknown, &[source()]).is_err());
}

#[test]
fn digest_schema_version_support_is_backward_compatible_but_bounded() {
    assert!(supports_digest_schema_version(LEGACY_DIGEST_SCHEMA_VERSION));
    assert!(supports_digest_schema_version(LEGACY_DIGEST_V2_SCHEMA_VERSION));
    assert!(supports_digest_schema_version(DIGEST_SCHEMA_VERSION));
    assert!(!supports_digest_schema_version(0));
    assert!(!supports_digest_schema_version(4));
}

#[test]
fn embedded_digest_prompt_and_schema_are_versioned_and_parseable() -> Result<(), LlmError> {
    assert_eq!(DIGEST_SCHEMA_VERSION, 3);
    assert_eq!(DIGEST_PROMPT_VERSION, "digest-v6");
    assert!(digest_system_prompt().contains("Nemo"));
    assert!(digest_system_prompt().contains("purposes"));
    assert!(digest_system_prompt().contains("origin"));
    let schema = digest_schema();
    assert!(schema.is_ok());
    let schema = schema.ok();
    assert_eq!(
        schema.as_ref().and_then(|value| {
            value["properties"]["result"]["properties"]["schema_version"]["const"].as_u64()
        }),
        Some(3)
    );
    assert_eq!(
        schema.as_ref().and_then(|value| {
            value["$defs"]["item"]["properties"]["purposes"]["minItems"].as_u64()
        }),
        Some(1)
    );
    assert_eq!(
        schema
            .as_ref()
            .and_then(|value| value["$defs"]["item"]["properties"]["presentation"]["required"][0]
                .as_str()),
        Some("compact")
    );
    let generation_schema = digest_generation_schema()?;
    let generation_evidence = &generation_schema["$defs"]["evidence"];
    assert_eq!(generation_evidence["required"], serde_json::json!(["chunk_id"]));
    assert!(generation_evidence["properties"]["chunk_id"].is_object());
    assert!(generation_evidence["properties"].get("start_ms").is_none());
    assert!(generation_evidence.get("oneOf").is_none());
    assert!(digest_v2_schema().is_ok());
    assert!(digest_enrichment_schema().is_ok());
    assert!(source_questions_schema().is_ok());
    Ok(())
}

/// Le schéma envoyé au fournisseur doit annoncer les règles que le validateur Rust applique :
/// une formule sans latex ni explication et des topics dupliqués sont refusés.
#[test]
fn enrichment_schema_declares_the_rules_the_validator_enforces() -> Result<(), LlmError> {
    let schema = digest_enrichment_schema()?;
    let item = &schema["$defs"]["enrichment_item"];
    assert_eq!(item["properties"]["topic_ids"]["uniqueItems"], serde_json::json!(true));
    let rule = &item["allOf"][0];
    assert_eq!(rule["if"]["properties"]["kind"]["const"], serde_json::json!("formula"));
    assert_eq!(rule["then"]["required"], serde_json::json!(["latex", "explanation"]));
    // Même règle que celle des schémas de fragment et de digest.
    let fragment = digest_generation_schema()?;
    assert_eq!(fragment["$defs"]["item"]["allOf"][0]["then"], rule["then"]);
    Ok(())
}

#[test]
fn topic_suggestion_schema_and_prompt_are_versioned() {
    assert_eq!(TOPIC_SUGGESTION_SCHEMA_VERSION, 1);
    assert!(topic_suggestion_system_prompt().contains("Nemo"));
    let schema = topic_suggestion_schema();
    assert!(schema.is_ok());
}

#[test]
fn generated_questions_must_use_unique_digest_items_topics_and_evidence()
-> Result<(), Box<dyn std::error::Error>> {
    let item: DigestItem = serde_json::from_value(serde_json::json!({
        "id": "definition-1",
        "kind": "definition",
        "content": "Une base distribuée répartit les données entre plusieurs sites.",
        "review_state": "needs_review",
        "topic_ids": [],
        "evidence": [{
            "resource_id": "material-1",
            "session_id": "session-1",
            "page_number": 2
        }]
    }))?;
    let items = [item];
    let valid = serde_json::json!({
        "schema_version": 1,
        "questions": [{
            "source_item_ids": ["definition-1"],
            "question_type": "single_choice",
            "prompt": "Que répartit une base distribuée ?",
            "options": [
                {"key": "a", "text": "Les données entre plusieurs sites", "is_correct": true},
                {"key": "b", "text": "Les utilisateurs entre plusieurs cours", "is_correct": false}
            ],
            "explanation": "Le digest précise que les données sont réparties entre plusieurs sites.",
            "topic_ids": ["topic-distributed-database"],
            "evidence": [{
                "resource_id": "material-1",
                "session_id": "session-1",
                "page_number": 2
            }]
        }]
    })
    .to_string();
    let allowed_topics = vec!["topic-distributed-database".to_owned()];
    assert!(QuestionDraftBatch::parse_and_validate(&valid, &items, &allowed_topics, 10).is_ok());

    let mut malformed_keys: Value = serde_json::from_str(&valid)?;
    malformed_keys["questions"][0]["options"][0]["key"] = serde_json::json!("A");
    malformed_keys["questions"][0]["options"][1]["key"] = serde_json::json!("A");
    let normalized = QuestionDraftBatch::parse_and_validate(
        &malformed_keys.to_string(),
        &items,
        &allowed_topics,
        10,
    )?;
    assert_eq!(normalized.questions[0].options[0].key, "a");
    assert_eq!(normalized.questions[0].options[1].key, "b");

    let mut localized_true_false: Value = serde_json::from_str(&valid)?;
    localized_true_false["questions"][0]["question_type"] = serde_json::json!("true_false");
    localized_true_false["questions"][0]["options"][0]["key"] = serde_json::json!("Vrai");
    localized_true_false["questions"][0]["options"][1]["key"] = serde_json::json!("Faux");
    let normalized = QuestionDraftBatch::parse_and_validate(
        &localized_true_false.to_string(),
        &items,
        &allowed_topics,
        10,
    )?;
    assert_eq!(normalized.questions[0].options[0].key, "true");
    assert_eq!(normalized.questions[0].options[1].key, "false");

    // Une question invalide est écartée du lot (jamais conservée) ; le contrôle strict du
    // lot brut la refuse.
    let dropped = |raw: &str| -> Result<bool, Box<dyn std::error::Error>> {
        let kept = QuestionDraftBatch::parse_and_validate(raw, &items, &allowed_topics, 10)?;
        let strict: QuestionDraftBatch = serde_json::from_str(raw)?;
        // Le motif de chaque question écartée est conservé : un lot entièrement invalide ne
        // doit pas passer pour une réponse vide.
        Ok(kept.questions.is_empty()
            && kept.dropped.len() == 1
            && !kept.dropped[0].is_empty()
            && strict.validate(&items, &allowed_topics, 10).is_err())
    };
    let fabricated_evidence = valid.replace("\"page_number\":2", "\"page_number\":9");
    assert!(dropped(&fabricated_evidence)?);

    let unknown_topic = valid.replace("topic-distributed-database", "unknown-topic");
    assert!(dropped(&unknown_topic)?);

    let mut duplicate_source_item: Value = serde_json::from_str(&valid)?;
    let mut repeated_question = duplicate_source_item["questions"][0].clone();
    repeated_question["prompt"] = serde_json::json!("Pourquoi les données sont-elles réparties ?");
    duplicate_source_item["questions"]
        .as_array_mut()
        .ok_or("questions doit être un tableau")?
        .push(repeated_question);
    let kept = QuestionDraftBatch::parse_and_validate(
        &duplicate_source_item.to_string(),
        &items,
        &allowed_topics,
        10,
    )?;
    assert_eq!(kept.questions.len(), 1, "seule la première question garde l'élément du digest");
    assert_eq!(kept.dropped.len(), 1);
    assert_eq!(kept.questions[0].prompt, "Que répartit une base distribuée ?");
    let strict: QuestionDraftBatch = serde_json::from_str(&duplicate_source_item.to_string())?;
    assert!(strict.validate(&items, &allowed_topics, 10).is_err());

    let empty = r#"{"schema_version":1,"questions":[]}"#;
    assert!(QuestionDraftBatch::parse_and_validate(empty, &items, &allowed_topics, 10).is_ok());
    Ok(())
}

#[test]
fn model_supplied_dropped_field_is_ignored_for_question_drafts()
-> Result<(), Box<dyn std::error::Error>> {
    let items: [DigestItem; 0] = [];
    let raw = r#"{"schema_version":1,"questions":[],"dropped":["motif forgé par le modèle"]}"#;
    let batch = QuestionDraftBatch::parse_and_validate(raw, &items, &[], 10)?;
    assert!(batch.dropped.is_empty());
    Ok(())
}

#[test]
fn dropped_causes_are_bounded_and_carry_no_generic_prefix() {
    let long_id = "x".repeat(5_000);
    let cause = super::dropped_cause(&LlmError::InvalidResult(format!(
        "la preuve de `source-question-1` est fausse : {long_id}"
    )));
    assert!(cause.starts_with("la preuve de `source-question-1`"), "{cause}");
    assert!(cause.chars().count() <= super::MAX_DROPPED_CAUSE_CHARS + 1, "{}", cause.len());
    assert!(cause.ends_with('…'));
    let accented = super::dropped_cause(&LlmError::InvalidResponse("é".repeat(1_000)));
    assert!(accented.ends_with('…'));
    assert_eq!(super::dropped_cause(&LlmError::InvalidResponse("court".to_owned())), "court");
}

#[test]
fn evidence_error_shortens_a_forged_resource_identifier() {
    let sources = [text_source()];
    let Ok(map) = nemo_domain::digest::DigestSourceMap::new(&sources) else {
        panic!("sources valides");
    };
    let evidence = nemo_domain::digest::DigestEvidence {
        resource_id: "z".repeat(10_000),
        session_id: None,
        page_number: None,
        start_ms: None,
        end_ms: None,
        quote_or_excerpt: None,
    };
    let message = map
        .validate_evidence("q-1", &evidence)
        .err()
        .map(|error| error.message().to_owned())
        .unwrap_or_default();
    assert!(message.contains("ressource absente"), "{message}");
    assert!(message.chars().count() < 200, "{}", message.len());
}

#[test]
fn question_draft_schema_and_prompt_are_versioned() -> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(QUESTION_DRAFT_GENERATION_SCHEMA_VERSION, 1);
    assert_eq!(QUESTION_DRAFT_GENERATION_PROMPT_VERSION, "question-drafts-v4");
    assert!(question_draft_generation_prompt().contains("Nemo"));
    assert!(question_draft_generation_prompt().contains("clés uniques"));
    assert_eq!(
        question_draft_generation_schema(12)?["properties"]["result"]["properties"]["questions"]["maxItems"],
        12
    );
    assert_eq!(
        question_draft_generation_schema(12)?["$defs"]["question"]["properties"]["options"]["maxItems"],
        8
    );
    assert!(question_draft_generation_schema(0).is_err());
    Ok(())
}

#[test]
fn question_draft_schema_requires_a_position_in_every_evidence()
-> Result<(), Box<dyn std::error::Error>> {
    // Le domaine refuse une preuve sans page ni intervalle pour une question générée :
    // le contrat ne doit pas offrir au modèle une forme que le code rejette.
    let schema = question_draft_generation_schema(12)?;
    let branches = schema["$defs"]["evidence"]["oneOf"].as_array().ok_or("oneOf manquant")?;
    assert_eq!(branches.len(), 2);
    assert!(branches.iter().all(|branch| {
        let required = branch["required"].to_string();
        required.contains("page_number") || required.contains("start_ms")
    }));
    Ok(())
}

#[test]
fn topic_suggestions_reject_unknown_topics_and_unsupported_evidence()
-> Result<(), Box<dyn std::error::Error>> {
    let sources = [DigestEvidenceSource {
        resource_id: "material-1".to_owned(),
        session_id: Some("session-1".to_owned()),
        page_numbers: Vec::new(),
        time_ranges: Vec::new(),
        text_chunks: vec!["La régularisation L2 réduit le surapprentissage.".to_owned()],
        allow_resource_only: true,
    }];
    let allowed = vec!["topic-1".to_owned()];
    let valid = serde_json::json!({
        "schema_version": 1,
        "suggestions": [{
            "topic_id": "topic-1",
            "new_topic_label": null,
            "confidence": 0.87,
            "reason": "La notion est explicitement traitée.",
            "evidence": [{
                "resource_id": "material-1",
                "session_id": "session-1",
                "quote_or_excerpt": "régularisation L2 réduit le surapprentissage"
            }]
        }]
    })
    .to_string();
    assert!(TopicSuggestionDraft::parse_and_validate(&valid, &sources, &allowed).is_ok());
    // Un topic hors du cours est écarté avec son motif, sans perdre le reste ; le contrôle strict
    // du brouillon brut le refuse toujours.
    let unknown = valid.replace("topic-1", "topic-unknown");
    let draft = TopicSuggestionDraft::parse_and_validate(&unknown, &sources, &allowed)?;
    assert!(draft.suggestions.is_empty());
    assert_eq!(draft.dropped.len(), 1);
    assert!(draft.dropped[0].contains("hors du cours"), "{:?}", draft.dropped);
    let raw: TopicSuggestionDraft = serde_json::from_str(&unknown)?;
    assert!(raw.validate(&sources, &allowed).is_err());
    // Une citation inventée est écartée avec sa suggestion : le résultat reste valide mais vide,
    // et le contrôle strict du brouillon brut la refuse toujours.
    let fabricated_quote =
        valid.replace("régularisation L2 réduit le surapprentissage", "texte inventé");
    let draft = TopicSuggestionDraft::parse_and_validate(&fabricated_quote, &sources, &allowed)?;
    assert!(draft.suggestions.is_empty());
    let raw: TopicSuggestionDraft = serde_json::from_str(&fabricated_quote)?;
    assert!(raw.validate(&sources, &allowed).is_err());
    Ok(())
}

#[test]
fn topic_suggestions_drop_unverified_evidence_instead_of_failing()
-> Result<(), Box<dyn std::error::Error>> {
    let sources = [source()];
    let evidence = |start: u64, end: u64| serde_json::json!({"resource_id": "material-1", "session_id": "session-1", "start_ms": start, "end_ms": end});
    let raw = serde_json::json!({
        "schema_version": 1,
        "suggestions": [
            {
                "topic_id": null,
                "new_topic_label": "Régularisation",
                "confidence": 0.8,
                "reason": "Notion traitée.",
                "evidence": [evidence(2_000, 4_000), evidence(7_000, 95_000)]
            },
            {
                "topic_id": null,
                "new_topic_label": "Horodatage inventé",
                "confidence": 0.6,
                "reason": "Preuve hors de la source.",
                "evidence": [evidence(90_000, 95_000)]
            }
        ]
    })
    .to_string();
    let draft = TopicSuggestionDraft::parse_and_validate(&raw, &sources, &[])?;
    assert_eq!(draft.suggestions.len(), 1, "la suggestion sans preuve valide est retirée");
    assert_eq!(draft.suggestions[0].evidence.len(), 1, "seule la preuve confirmée reste");
    assert_eq!(draft.suggestions[0].evidence[0].start_ms, Some(2_000));
    Ok(())
}

#[test]
fn topic_suggestion_validator_rejects_duplicate_targets_and_invalid_target_shapes() {
    let sources = [DigestEvidenceSource {
        resource_id: "material-1".to_owned(),
        session_id: Some("session-1".to_owned()),
        page_numbers: Vec::new(),
        time_ranges: Vec::new(),
        text_chunks: vec!["La régularisation L2 limite le surapprentissage.".to_owned()],
        allow_resource_only: true,
    }];
    let evidence = serde_json::json!([{
        "resource_id": "material-1",
        "session_id": "session-1",
        "quote_or_excerpt": "régularisation L2 limite le surapprentissage"
    }]);
    let duplicate = serde_json::json!({
        "schema_version": 1,
        "suggestions": [
            {"topic_id": null, "new_topic_label": "Régularisation L2", "confidence": 0.8, "reason": "Première proposition.", "evidence": evidence.clone()},
            {"topic_id": null, "new_topic_label": "régularisation l2", "confidence": 0.7, "reason": "Doublon.", "evidence": evidence}
        ]
    }).to_string();
    let draft = TopicSuggestionDraft::parse_and_validate(&duplicate, &sources, &[])
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(draft.suggestions.len(), 1, "la première proposition d'une cible est gardée");
    assert_eq!(draft.suggestions[0].reason, "Première proposition.");
    assert_eq!(draft.dropped.len(), 1);
    let raw: TopicSuggestionDraft =
        serde_json::from_str(&duplicate).unwrap_or_else(|error| panic!("{error}"));
    assert!(raw.validate(&sources, &[]).is_err(), "le contrôle strict refuse un doublon");

    let both_targets = serde_json::json!({
        "schema_version": 1,
        "suggestions": [{
            "topic_id": "topic-1", "new_topic_label": "Autre notion", "confidence": 0.8,
            "reason": "Cible ambiguë.", "evidence": evidence
        }]
    })
    .to_string();
    let draft =
        TopicSuggestionDraft::parse_and_validate(&both_targets, &sources, &["topic-1".to_owned()])
            .unwrap_or_else(|error| panic!("{error}"));
    assert!(draft.suggestions.is_empty());
    assert!(draft.dropped[0].contains("topic existant ou un nouveau label"), "{:?}", draft.dropped);
}

fn v3_json() -> String {
    let mut value: Value = serde_json::from_str(&v2_json()).unwrap_or(Value::Null);
    value["schema_version"] = Value::from(3);
    value["items"][0]["origin"] = serde_json::json!({
        "type": "source_extracted",
        "derived_from_item_ids": [],
        "instruction_ref": null
    });
    value.to_string()
}

#[test]
fn v3_digest_validates_origin_new_kinds_subtype_and_enrichment_links()
-> Result<(), Box<dyn std::error::Error>> {
    let parsed = parse_digest_draft(&v3_json(), &[source()])?;
    assert_eq!(parsed.schema_version, 3);
    assert_eq!(parsed.items[0].effective_origin_type(), DigestOriginType::SourceExtracted);

    let mut value: Value = serde_json::from_str(&v3_json())?;
    for kind in [
        "principle",
        "prerequisite",
        "theorem_or_law",
        "assumption",
        "proof_outline",
        "algorithm",
        "procedure",
        "workflow_step",
        "case_study",
        "counterexample",
        "analogy",
        "limitation",
        "trade_off",
        "common_pitfall",
    ] {
        value["items"][0]["kind"] = serde_json::json!(kind);
        value["items"][0]["subtype"] = serde_json::json!("nuance");
        assert!(parse_digest_draft(&value.to_string(), &[source()]).is_ok());
    }

    // Missing origin in v3 must fail.
    let mut missing_origin: Value = serde_json::from_str(&v3_json())?;
    let _ = missing_origin["items"][0].as_object_mut().and_then(|obj| obj.remove("origin"));
    assert!(parse_digest_draft(&missing_origin.to_string(), &[source()]).is_err());

    // source_extracted without evidence must fail in v3.
    let mut missing_evidence: Value = serde_json::from_str(&v3_json())?;
    missing_evidence["items"][0]["evidence"] = serde_json::json!([]);
    assert!(parse_digest_draft(&missing_evidence.to_string(), &[source()]).is_err());

    // ai_enriched linked to source item without evidence succeeds.
    let mut with_enrichment: Value = serde_json::from_str(&v3_json())?;
    with_enrichment["items"].as_array_mut().ok_or("items array")?.push(serde_json::json!({
        "id": "enrich-1",
        "kind": "analogy",
        "subtype": "pedagogique",
        "content": "Analogie générée pour clarifier la définition.",
        "review_state": "needs_review",
        "topic_ids": [],
        "evidence": [],
        "latex": null,
        "explanation": null,
        "purposes": ["understand"],
        "importance": "supplementary",
        "presentation": {"compact": null, "detailed": null},
        "origin": {
            "type": "ai_enriched",
            "derived_from_item_ids": ["definition-1"],
            "instruction_ref": "user_instructions"
        }
    }));
    assert!(parse_digest_draft(&with_enrichment.to_string(), &[source()]).is_ok());

    // ai_enriched with documentary evidence must be rejected.
    let mut fake_proof_enrichment = with_enrichment.clone();
    fake_proof_enrichment["items"][1]["evidence"] =
        fake_proof_enrichment["items"][0]["evidence"].clone();
    assert!(parse_digest_draft(&fake_proof_enrichment.to_string(), &[source()]).is_err());

    // ai_enriched pointing to unknown derived_from_item_id must be rejected.
    let mut unknown_derived = with_enrichment.clone();
    unknown_derived["items"][1]["origin"]["derived_from_item_ids"] =
        serde_json::json!(["missing-item"]);
    assert!(parse_digest_draft(&unknown_derived.to_string(), &[source()]).is_err());

    // ai_enriched with duplicate derived_from_item_ids must be rejected.
    let mut duplicate_derived = with_enrichment;
    duplicate_derived["items"][1]["origin"]["derived_from_item_ids"] =
        serde_json::json!(["definition-1", "definition-1"]);
    assert!(parse_digest_draft(&duplicate_derived.to_string(), &[source()]).is_err());

    Ok(())
}

#[test]
fn enrichment_batch_validates_links_and_converts_without_evidence()
-> Result<(), Box<dyn std::error::Error>> {
    let draft = parse_digest_draft(&v3_json(), &[source()])?;
    let valid_batch = serde_json::json!({
        "schema_version": 1,
        "items": [{
            "id": "e1",
            "kind": "example",
            "subtype": null,
            "content": "Exemple complémentaire hors source.",
            "topic_ids": [],
            "derived_from_item_ids": ["definition-1"],
            "instruction_ref": "user_instructions",
            "latex": null,
            "explanation": null,
            "purposes": ["understand"],
            "importance": "supplementary",
            "presentation": {"compact": "Exemple court", "detailed": null}
        }]
    })
    .to_string();
    let parsed = DigestEnrichmentBatch::parse_and_validate(&valid_batch, &draft.items, &[])?;
    let converted = parsed.into_digest_items(Some("user_instructions"));
    assert_eq!(converted.len(), 1);
    assert!(converted[0].evidence.is_empty());
    assert_eq!(converted[0].effective_origin_type(), DigestOriginType::AiEnriched);
    assert_eq!(converted[0].review_state, DigestReviewState::NeedsReview);

    let bad_link = valid_batch.replace("definition-1", "unknown-id");
    assert!(DigestEnrichmentBatch::parse_and_validate(&bad_link, &draft.items, &[]).is_err());
    Ok(())
}

#[test]
fn source_question_batch_validates_answered_and_unanswered_questions()
-> Result<(), Box<dyn std::error::Error>> {
    let valid = serde_json::json!({
        "schema_version": 1,
        "questions": [
            {
                "question_type": "single_choice",
                "prompt": "Quel est le rôle principal d'un hyperviseur de type 1 ?",
                "options": [
                    {"key": "a", "text": "S'exécuter directement sur le matériel", "is_correct": null},
                    {"key": "b", "text": "S'exécuter dans un navigateur", "is_correct": null}
                ],
                "answer_status": "not_in_source",
                "expected_answer": null,
                "explanation": null,
                "topic_ids": [],
                "evidence": [{
                    "resource_id": "material-1",
                    "session_id": "session-1",
                    "page_number": 2
                }]
            },
            {
                "question_type": "open_question",
                "prompt": "Expliquez la différence entre conteneur et machine virtuelle.",
                "options": [],
                "answer_status": "present_in_source",
                "expected_answer": "La VM virtualise le matériel complet ; le conteneur partage le noyau.",
                "explanation": "Défini explicitement à la page 2.",
                "topic_ids": [],
                "evidence": [{
                    "resource_id": "material-1",
                    "session_id": "session-1",
                    "page_number": 2
                }]
            }
        ]
    })
    .to_string();
    let batch = SourceQuestionBatch::parse_and_validate(&valid, &[source()], &[])?;
    assert_eq!(batch.questions.len(), 2);

    // Forbidding invented answers when answer_status=not_in_source.
    let mut leaked_answer: Value = serde_json::from_str(&valid)?;
    leaked_answer["questions"][0]["options"][0]["is_correct"] = serde_json::json!(true);
    // La question contradictoire est écartée ; l'autre est conservée.
    let kept =
        SourceQuestionBatch::parse_and_validate(&leaked_answer.to_string(), &[source()], &[])?;
    assert_eq!(kept.questions.len(), 1);
    assert_eq!(kept.questions[0].question_type, "open_question");
    let raw: SourceQuestionBatch = serde_json::from_value(leaked_answer)?;
    assert!(raw.validate(&[source()], &[]).is_err());
    Ok(())
}

#[test]
fn generated_questions_strip_bidi_and_zero_width_characters_but_refuse_them_when_typed()
-> Result<(), Box<dyn std::error::Error>> {
    let item: DigestItem = serde_json::from_value(serde_json::json!({
        "id": "definition-1", "kind": "definition", "content": "Texte.",
        "review_state": "needs_review", "topic_ids": [],
        "evidence": [{"resource_id": "material-1", "session_id": "session-1", "page_number": 2}]
    }))?;
    let items = [item];
    let topics = vec!["topic-x".to_owned()];
    let build = |prompt: &str| {
        serde_json::json!({
            "schema_version": 1,
            "questions": [{
                "source_item_ids": ["definition-1"],
                "question_type": "single_choice",
                "prompt": prompt,
                "options": [
                    {"key": "a", "text": "Oui", "is_correct": true},
                    {"key": "b", "text": "Non", "is_correct": false}
                ],
                "explanation": "Parce que.",
                "topic_ids": ["topic-x"],
                "evidence": [{"resource_id": "material-1", "session_id": "session-1", "page_number": 2}]
            }]
        })
        .to_string()
    };
    assert!(QuestionDraftBatch::parse_and_validate(&build("Quoi ?"), &items, &topics, 10).is_ok());
    for bad in ["a\u{202e}b", "a\u{200b}b", "a\u{2066}b"] {
        // Le texte du modèle est nettoyé et la question gardée ; le contrôle strict d'un texte
        // brut (saisie) refuse toujours ces caractères.
        let batch = QuestionDraftBatch::parse_and_validate(&build(bad), &items, &topics, 10)?;
        assert_eq!(batch.questions.len(), 1, "{bad:?}");
        assert_eq!(batch.questions[0].prompt, "ab", "{bad:?}");
        let raw: QuestionDraftBatch = serde_json::from_str(&build(bad))?;
        assert!(raw.validate(&items, &topics, 10).is_err(), "{bad:?}");
    }
    Ok(())
}

fn topic_suggestion_sources() -> [DigestEvidenceSource; 1] {
    [DigestEvidenceSource {
        resource_id: "material-1".to_owned(),
        session_id: Some("session-1".to_owned()),
        page_numbers: Vec::new(),
        time_ranges: Vec::new(),
        text_chunks: vec!["La régularisation L2 réduit le surapprentissage.".to_owned()],
        allow_resource_only: true,
    }]
}

#[test]
fn an_empty_topic_suggestion_list_is_a_valid_result() -> Result<(), Box<dyn std::error::Error>> {
    // Le prompt dit qu'une liste vide est un succès valide : le validateur et le schéma
    // doivent l'accepter, enveloppe Nemo Outcome comprise.
    let sources = topic_suggestion_sources();
    let empty = r#"{"schema_version":1,"suggestions":[]}"#;
    let draft = TopicSuggestionDraft::parse_and_validate(empty, &sources, &[])?;
    assert!(draft.suggestions.is_empty());
    let enveloped = serde_json::json!({
        "schema_version": 1, "outcome": "success", "issue": null,
        "result": {"schema_version": 1, "suggestions": []}
    })
    .to_string();
    assert!(
        TopicSuggestionDraft::parse_and_validate(&enveloped, &sources, &[])?.suggestions.is_empty()
    );
    let schema = topic_suggestion_schema()?;
    assert!(
        schema["properties"]["result"]["properties"]["suggestions"].get("minItems").is_none(),
        "le schéma ne doit plus exiger une suggestion : {schema}"
    );
    Ok(())
}

#[test]
fn topic_suggestions_with_no_confirmed_evidence_leave_an_empty_valid_list()
-> Result<(), Box<dyn std::error::Error>> {
    let sources = topic_suggestion_sources();
    let raw = serde_json::json!({
        "schema_version": 1,
        "suggestions": [{
            "topic_id": null,
            "new_topic_label": "Régularisation",
            "confidence": 0.8,
            "reason": "Notion traitée.",
            "evidence": [{"resource_id": "autre-ressource", "quote_or_excerpt": "inventé"}]
        }]
    })
    .to_string();
    let draft = TopicSuggestionDraft::parse_and_validate(&raw, &sources, &[])?;
    assert!(draft.suggestions.is_empty());
    Ok(())
}

fn enrichment_batch_with(item_patch: Value) -> Result<String, Box<dyn std::error::Error>> {
    let mut item = serde_json::json!({
        "id": "e1",
        "kind": "example",
        "subtype": null,
        "content": "Exemple complémentaire hors source.",
        "topic_ids": [],
        "derived_from_item_ids": ["definition-1"],
        "instruction_ref": "user_instructions",
        "latex": null,
        "explanation": null,
        "purposes": ["understand"],
        "importance": "supplementary",
        "presentation": {"compact": "Exemple court", "detailed": null}
    });
    if let (Some(target), Some(patch)) = (item.as_object_mut(), item_patch.as_object()) {
        target.extend(patch.clone());
    }
    Ok(serde_json::json!({"schema_version": 1, "items": [item]}).to_string())
}

#[test]
fn enrichment_refuses_control_characters_in_content_latex_and_explanation()
-> Result<(), Box<dyn std::error::Error>> {
    let draft = parse_digest_draft(&v3_json(), &[source()])?;
    let accepted = enrichment_batch_with(serde_json::json!({
        "content": "Ligne 1\nLigne 2\tfin",
        "kind": "formula",
        "latex": "x^2",
        "explanation": "Carré.\nSuite."
    }))?;
    assert!(DigestEnrichmentBatch::parse_and_validate(&accepted, &draft.items, &[]).is_ok());
    for bad in ["Exemple \u{1b}[2J fin", "Exemple \u{0} fin", "bip\u{7}"] {
        for patch in [
            serde_json::json!({"content": bad}),
            serde_json::json!({"kind": "formula", "latex": bad, "explanation": "e"}),
            serde_json::json!({"kind": "formula", "latex": "x", "explanation": bad}),
        ] {
            let raw = enrichment_batch_with(patch.clone())?;
            assert!(
                DigestEnrichmentBatch::parse_and_validate(&raw, &draft.items, &[]).is_err(),
                "{patch}"
            );
        }
    }
    Ok(())
}

#[test]
fn digest_draft_refuses_control_characters_in_content_latex_and_explanation()
-> Result<(), Box<dyn std::error::Error>> {
    let mut value: Value = serde_json::from_str(&v3_json())?;
    assert!(parse_digest_draft(&value.to_string(), &[source()]).is_ok());
    value["items"][0]["content"] = serde_json::json!("Définition \u{1b}[2J");
    assert!(parse_digest_draft(&value.to_string(), &[source()]).is_err());
    value["items"][0]["content"] = serde_json::json!("Définition");
    value["items"][0]["explanation"] = serde_json::json!("e\u{0}");
    assert!(parse_digest_draft(&value.to_string(), &[source()]).is_err());
    Ok(())
}

fn source_questions_json(options: [&str; 2], quote: &str) -> String {
    serde_json::json!({
        "schema_version": 1,
        "questions": [
            {
                "question_type": "single_choice",
                "prompt": "Quelle est la dérivée de sin(x) ?",
                "options": [
                    {"key": "a", "text": options[0], "is_correct": null},
                    {"key": "b", "text": options[1], "is_correct": null}
                ],
                "answer_status": "not_in_source",
                "topic_ids": [],
                "evidence": [{"resource_id": "text-1", "session_id": "session-1", "quote_or_excerpt": quote}]
            },
            {
                "question_type": "open_question",
                "prompt": "Définis la dérivée.",
                "options": [],
                "answer_status": "not_in_source",
                "topic_ids": [],
                "evidence": [{"resource_id": "text-1", "session_id": "session-1", "quote_or_excerpt": "Définis la dérivée."}]
            }
        ]
    })
    .to_string()
}

fn text_source() -> DigestEvidenceSource {
    DigestEvidenceSource {
        resource_id: "text-1".to_owned(),
        session_id: Some("session-1".to_owned()),
        page_numbers: Vec::new(),
        time_ranges: Vec::new(),
        text_chunks: vec![
            "Quelle est la dérivée de sin(x) ? a) cos(x)  b) -cos(x)\nDéfinis la dérivée."
                .to_owned(),
        ],
        allow_resource_only: true,
    }
}

#[test]
fn source_questions_flatten_multiline_options_instead_of_failing_the_batch()
-> Result<(), Box<dyn std::error::Error>> {
    let raw =
        source_questions_json(["cos(x)\nsuite", "-cos(x)"], "Quelle est la dérivée de sin(x) ?");
    let batch = SourceQuestionBatch::parse_and_validate(&raw, &[text_source()], &[])?;
    assert_eq!(batch.questions.len(), 2);
    assert_eq!(batch.questions[0].options[0].text, "cos(x) suite");
    Ok(())
}

#[test]
fn model_supplied_dropped_field_is_ignored() -> Result<(), Box<dyn std::error::Error>> {
    let raw = source_questions_json(["cos(x)", "-cos(x)"], "Quelle est la dérivée de sin(x) ?");
    let mut value: Value = serde_json::from_str(&raw)?;
    value["dropped"] = serde_json::json!(["motif forgé par le modèle"]);
    let batch = SourceQuestionBatch::parse_and_validate(&value.to_string(), &[text_source()], &[])?;
    assert!(batch.dropped.is_empty());
    Ok(())
}

#[test]
fn source_questions_drop_only_the_invalid_question() -> Result<(), Box<dyn std::error::Error>> {
    // Citation absente de la source : seule la première question est écartée.
    let raw = source_questions_json(["cos(x)", "-cos(x)"], "QUELLE EST LA DÉRIVÉE DE SIN(X) ?");
    let batch = SourceQuestionBatch::parse_and_validate(&raw, &[text_source()], &[])?;
    assert_eq!(batch.questions.len(), 1);
    assert_eq!(batch.dropped.len(), 1, "le motif de la question écartée est conservé");
    assert_eq!(batch.questions[0].question_type, "open_question");
    // Le lot entier reste refusé quand sa version ou sa taille est fausse.
    let mut wrong_version: Value = serde_json::from_str(&raw)?;
    wrong_version["schema_version"] = serde_json::json!(9);
    assert!(
        SourceQuestionBatch::parse_and_validate(&wrong_version.to_string(), &[text_source()], &[])
            .is_err()
    );
    Ok(())
}

#[test]
fn evidence_errors_tell_a_missing_excerpt_from_a_missing_location() {
    let sources = [text_source()];
    let map = nemo_domain::digest::DigestSourceMap::new(&sources);
    let Ok(map) = map else {
        panic!("sources valides");
    };
    let message = |quote: Option<&str>| {
        let evidence = nemo_domain::digest::DigestEvidence {
            resource_id: "text-1".to_owned(),
            session_id: None,
            page_number: None,
            start_ms: None,
            end_ms: None,
            quote_or_excerpt: quote.map(str::to_owned),
        };
        map.validate_evidence("q-1", &evidence).err().map(|error| error.message().to_owned())
    };
    let absent = message(None).unwrap_or_default();
    assert!(absent.contains("ni page, ni intervalle temporel, ni extrait"), "{absent}");
    let not_found = message(Some("Texte absent")).unwrap_or_default();
    assert!(not_found.contains("ne figure pas tel quel dans la source"), "{not_found}");
    assert_eq!(message(Some("Définis la dérivée.")), None);
}

fn generated_question_item() -> Result<DigestItem, serde_json::Error> {
    serde_json::from_value(serde_json::json!({
        "id": "definition-1", "kind": "definition", "content": "Texte.",
        "review_state": "needs_review", "topic_ids": [],
        "evidence": [{"resource_id": "material-1", "session_id": "session-1", "page_number": 2}]
    }))
}

fn generated_question(prompt: &str, option_a: &str) -> Value {
    serde_json::json!({
        "source_item_ids": ["definition-1"],
        "question_type": "single_choice",
        "prompt": prompt,
        "options": [
            {"key": "a", "text": option_a, "is_correct": true},
            {"key": "b", "text": "Non", "is_correct": false}
        ],
        "explanation": "Parce que.\nEt voilà.",
        "topic_ids": ["topic-x"],
        "evidence": [{"resource_id": "material-1", "session_id": "session-1", "page_number": 2}]
    })
}

#[test]
fn generated_questions_accept_multiline_prompts_and_flatten_option_lines()
-> Result<(), Box<dyn std::error::Error>> {
    let items = [generated_question_item()?];
    let topics = vec!["topic-x".to_owned()];
    let raw = serde_json::json!({
        "schema_version": 1,
        "questions": [generated_question("Ligne1\nLigne2\tfin", "2x\nsuite")]
    })
    .to_string();
    let batch = QuestionDraftBatch::parse_and_validate(&raw, &items, &topics, 10)?;
    assert_eq!(batch.questions.len(), 1);
    assert_eq!(batch.questions[0].prompt, "Ligne1\nLigne2\tfin");
    assert_eq!(batch.questions[0].options[0].text, "2x suite");
    Ok(())
}

#[test]
fn generated_questions_drop_one_invalid_question_not_the_whole_batch()
-> Result<(), Box<dyn std::error::Error>> {
    let items = [generated_question_item()?, {
        let mut second = generated_question_item()?;
        second.id = "definition-2".to_owned();
        second
    }];
    let topics = vec!["topic-x".to_owned()];
    let mut bad = generated_question("Question 1 avec NUL \u{0}", "Oui");
    bad["source_item_ids"] = serde_json::json!(["definition-1"]);
    let mut good = generated_question("Question 2 valide ?", "Oui");
    good["source_item_ids"] = serde_json::json!(["definition-1"]);
    // La question invalide ne réserve pas l'élément du digest : la suivante peut l'utiliser.
    let raw = serde_json::json!({"schema_version": 1, "questions": [bad, good]}).to_string();
    let batch = QuestionDraftBatch::parse_and_validate(&raw, &items, &topics, 10)?;
    assert_eq!(batch.questions.len(), 1);
    assert_eq!(batch.questions[0].prompt, "Question 2 valide ?");
    // Plus de huit topics : écartée (le schéma n'en accepte pas plus).
    let many = (0..9).map(|index| format!("topic-{index}")).collect::<Vec<_>>();
    let mut crowded = generated_question("Trop de topics ?", "Oui");
    crowded["topic_ids"] = serde_json::json!(many);
    let raw = serde_json::json!({"schema_version": 1, "questions": [crowded]}).to_string();
    let batch = QuestionDraftBatch::parse_and_validate(&raw, &items, &many, 10)?;
    assert!(batch.questions.is_empty());
    Ok(())
}

#[test]
fn question_draft_validator_bounds_match_the_embedded_schema()
-> Result<(), Box<dyn std::error::Error>> {
    let schema = question_draft_generation_schema(12)?;
    let question = &schema["$defs"]["question"]["properties"];
    assert_eq!(
        question["topic_ids"]["maxItems"],
        super::question_generation::MAX_TOPIC_IDS_PER_QUESTION
    );
    assert_eq!(question["prompt"]["maxLength"], super::question_generation::MAX_PROMPT_CHARS);
    assert_eq!(
        question["explanation"]["maxLength"],
        super::question_generation::MAX_EXPLANATION_CHARS
    );
    assert_eq!(
        schema["$defs"]["option"]["properties"]["text"]["maxLength"],
        super::question_generation::MAX_OPTION_CHARS
    );
    Ok(())
}

#[test]
fn digest_contracts_strip_invisible_format_characters_instead_of_refusing_the_output()
-> Result<(), Box<dyn std::error::Error>> {
    let mut value: Value = serde_json::from_str(&v3_json())?;
    value["items"][0]["content"] =
        Value::String("Avant \u{202e}RTL\u{200b} fin é\u{200d}f".to_owned());
    let draft = parse_digest_draft(&value.to_string(), &[source()])?;
    assert_eq!(draft.items[0].content, "Avant RTL fin é\u{200d}f");

    let draft = parse_digest_draft(&v3_json(), &[source()])?;
    let raw = enrichment_batch_with(serde_json::json!({
        "content": "Exemple \u{202e}inversé\u{feff} clair",
        "kind": "formula",
        "latex": "x\u{200b}^2",
        "explanation": "Carré.\u{2066}"
    }))?;
    let batch = DigestEnrichmentBatch::parse_and_validate(&raw, &draft.items, &[])?;
    let items = batch.into_digest_items(Some("user_instructions"));
    assert_eq!(items[0].content, "Exemple inversé clair");
    assert_eq!(items[0].latex.as_deref(), Some("x^2"));
    assert_eq!(items[0].explanation.as_deref(), Some("Carré."));
    Ok(())
}

fn json_schema(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|error| panic!("schéma illisible : {error}"))
}

fn assert_valid_against(schema: &str, artifact: &impl serde::Serialize) {
    let value = serde_json::to_value(artifact).unwrap_or_else(|error| panic!("{error}"));
    let violations = crate::service::schema_check::violations(&json_schema(schema), &value);
    assert!(violations.is_empty(), "artefact non conforme au schéma : {violations:#?}");
}

const SOFT_HYPHEN_TEXT: &str = "co\u{ad}sinus\u{2060} \u{e0041}ok";

#[test]
fn topic_suggestions_drop_each_invalid_suggestion_and_keep_the_rest()
-> Result<(), Box<dyn std::error::Error>> {
    let sources = topic_suggestion_sources();
    let allowed = vec!["topic-1".to_owned()];
    let evidence = serde_json::json!([{
        "resource_id": "material-1", "session_id": "session-1",
        "quote_or_excerpt": "régularisation L2 réduit le surapprentissage"
    }]);
    let suggestion = |topic: Value, label: Value, reason: &str, confidence: f64| {
        serde_json::json!({
            "topic_id": topic, "new_topic_label": label, "confidence": confidence,
            "reason": reason, "evidence": evidence.clone()
        })
    };
    let raw = serde_json::json!({"schema_version": 1, "suggestions": [
        suggestion(Value::Null, serde_json::json!("Régularisation"), "Notion traitée.", 0.8),
        suggestion(serde_json::json!("topic-inconnu"), Value::Null, "Topic halluciné.", 0.5),
        suggestion(serde_json::json!("topic-1"), Value::Null, "Raison avec \u{1b}ESC.", 0.5),
        suggestion(Value::Null, serde_json::json!("Libellé\u{7}"), "Libellé de contrôle.", 0.5),
        suggestion(serde_json::json!("topic-1"), Value::Null, "Confiance folle.", 7.0),
        suggestion(Value::Null, serde_json::json!("régularisation"), "Doublon de libellé.", 0.5),
        suggestion(serde_json::json!("topic-1"), Value::Null, "Topic du cours.", 0.9),
        suggestion(serde_json::json!("topic-1"), Value::Null, "Même topic, répété.", 0.4),
    ]})
    .to_string();
    let draft = TopicSuggestionDraft::parse_and_validate(&raw, &sources, &allowed)?;
    let reasons: Vec<&str> = draft.suggestions.iter().map(|s| s.reason.as_str()).collect();
    assert_eq!(reasons, ["Notion traitée.", "Topic du cours."]);
    assert_eq!(draft.dropped.len(), 6, "{:?}", draft.dropped);
    assert!(
        draft.dropped[0].contains("suggestion 2") && draft.dropped[0].contains("hors du cours")
    );
    // Le caractère de contrôle a son propre motif, pas « vide ou trop longue ».
    assert!(draft.dropped[1].contains("raison de la suggestion 3"), "{:?}", draft.dropped);
    assert!(draft.dropped[1].contains("contrôle") && !draft.dropped[1].contains("vide"));
    assert!(draft.dropped[2].contains("label de la suggestion 4"), "{:?}", draft.dropped);
    assert!(draft.dropped[3].contains("confiance"), "{:?}", draft.dropped);
    assert!(draft.dropped[4].contains("répète"), "{:?}", draft.dropped);
    assert!(draft.dropped[5].contains("répète"), "{:?}", draft.dropped);
    // Ce que le modèle met dans `dropped` est ignoré.
    let mut forged: Value = serde_json::from_str(&raw)?;
    forged["dropped"] = serde_json::json!(["forgé"]);
    let again = TopicSuggestionDraft::parse_and_validate(&forged.to_string(), &sources, &allowed)?;
    assert_eq!(again.dropped.len(), 6);
    assert_valid_against(include_str!("../../../../schemas/topic-suggestions.schema.json"), &draft);
    Ok(())
}

#[test]
fn topic_suggestion_batch_header_stays_blocking() {
    let sources = topic_suggestion_sources();
    let raw = r#"{"schema_version":9,"suggestions":[]}"#;
    assert!(TopicSuggestionDraft::parse_and_validate(raw, &sources, &[]).is_err());
}

#[test]
fn ai_text_loses_invisible_characters_in_every_contract_instead_of_failing()
-> Result<(), Box<dyn std::error::Error>> {
    let clean = "cosinus ok";
    // Suggestions de topics : label et raison.
    let sources = topic_suggestion_sources();
    let raw = serde_json::json!({"schema_version": 1, "suggestions": [{
        "topic_id": null, "new_topic_label": SOFT_HYPHEN_TEXT, "confidence": 0.5,
        "reason": SOFT_HYPHEN_TEXT,
        "evidence": [{"resource_id": "material-1", "session_id": "session-1",
            "quote_or_excerpt": "régularisation L2 réduit le surapprentissage"}]
    }]})
    .to_string();
    let draft = TopicSuggestionDraft::parse_and_validate(&raw, &sources, &[])?;
    assert_eq!(draft.suggestions.len(), 1);
    assert_eq!(draft.suggestions[0].new_topic_label.as_deref(), Some(clean));
    assert_eq!(draft.suggestions[0].reason, clean);
    assert!(draft.dropped.is_empty());

    // Questions des sources : énoncé, réponse, explication, choix.
    let raw = serde_json::json!({"schema_version": 1, "questions": [
        {
            "question_type": "single_choice", "prompt": SOFT_HYPHEN_TEXT,
            "options": [
                {"key": "a", "text": SOFT_HYPHEN_TEXT, "is_correct": true},
                {"key": "b", "text": "Autre", "is_correct": false}
            ],
            "answer_status": "present_in_source", "expected_answer": null,
            "explanation": SOFT_HYPHEN_TEXT, "topic_ids": [],
            "evidence": [{"resource_id": "text-1", "session_id": "session-1",
                "quote_or_excerpt": "Définis la dérivée."}]
        },
        {
            "question_type": "open_question", "prompt": "Définis la dérivée.", "options": [],
            "answer_status": "present_in_source", "expected_answer": SOFT_HYPHEN_TEXT,
            "explanation": null, "topic_ids": [],
            "evidence": [{"resource_id": "text-1", "session_id": "session-1",
                "quote_or_excerpt": "Définis la dérivée."}]
        }
    ]})
    .to_string();
    let batch = SourceQuestionBatch::parse_and_validate(&raw, &[text_source()], &[])?;
    assert_eq!(batch.questions.len(), 2, "{:?}", batch.dropped);
    assert_eq!(batch.questions[0].prompt, clean);
    assert_eq!(batch.questions[0].options[0].text, clean);
    assert_eq!(batch.questions[0].explanation.as_deref(), Some(clean));
    assert_eq!(batch.questions[1].expected_answer.as_deref(), Some(clean));

    // Questions générées : énoncé, explication, choix.
    let items = [generated_question_item()?];
    let topics = vec!["topic-x".to_owned()];
    let mut question = generated_question(SOFT_HYPHEN_TEXT, SOFT_HYPHEN_TEXT);
    question["explanation"] = serde_json::json!(SOFT_HYPHEN_TEXT);
    let raw = serde_json::json!({"schema_version": 1, "questions": [question]}).to_string();
    let batch = QuestionDraftBatch::parse_and_validate(&raw, &items, &topics, 10)?;
    assert_eq!(batch.questions.len(), 1, "{:?}", batch.dropped);
    assert_eq!(batch.questions[0].prompt, clean);
    assert_eq!(batch.questions[0].explanation, clean);
    assert_eq!(batch.questions[0].options[0].text, clean);

    // Un caractère de contrôle reste refusé (la question est écartée avec son motif).
    let mut question = generated_question("Énoncé\u{1b}", "Oui");
    question["explanation"] = serde_json::json!("Parce que.");
    let raw = serde_json::json!({"schema_version": 1, "questions": [question]}).to_string();
    let batch = QuestionDraftBatch::parse_and_validate(&raw, &items, &topics, 10)?;
    assert!(batch.questions.is_empty());
    assert_eq!(batch.dropped.len(), 1);
    Ok(())
}

#[test]
fn persisted_ai_artifacts_follow_their_published_schemas() -> Result<(), Box<dyn std::error::Error>>
{
    // Lot de questions sources avec une question écartée et des réponses absentes (null).
    let raw = source_questions_json(["cos(x)", "-cos(x)"], "QUELLE EST LA DÉRIVÉE DE SIN(X) ?");
    let batch = SourceQuestionBatch::parse_and_validate(&raw, &[text_source()], &[])?;
    assert_eq!(batch.dropped.len(), 1);
    let value = serde_json::to_value(&batch)?;
    assert!(value["questions"][0].get("expected_answer").is_some_and(Value::is_null));
    assert!(value["questions"][0].get("explanation").is_some_and(Value::is_null));
    assert_valid_against(include_str!("../../../../schemas/source-questions.schema.json"), &batch);
    // Un lot relu depuis un ancien run (sans ces clés) reste lisible.
    let old: SourceQuestionBatch = serde_json::from_str(
        r#"{"schema_version":1,"questions":[{"question_type":"open_question","prompt":"Q ?",
        "options":[],"answer_status":"not_in_source","topic_ids":[],
        "evidence":[{"resource_id":"text-1"}]}]}"#,
    )?;
    assert!(old.questions[0].expected_answer.is_none());

    // Questions générées avec une question écartée.
    let items = [generated_question_item()?];
    let topic = "01a2a33f-d1d3-7364-8a3d-133568bff3b0";
    let topics = vec![topic.to_owned()];
    let mut good = generated_question("Question valide ?", "Oui");
    good["topic_ids"] = serde_json::json!([topic]);
    let mut bad = generated_question("Question avec NUL \u{0}", "Oui");
    bad["topic_ids"] = serde_json::json!([topic]);
    let raw = serde_json::json!({"schema_version": 1, "questions": [bad, good]}).to_string();
    let drafts = QuestionDraftBatch::parse_and_validate(&raw, &items, &topics, 10)?;
    assert_eq!(drafts.dropped.len(), 1);
    assert_valid_against(include_str!("../../../../schemas/question-drafts.schema.json"), &drafts);

    // Le schéma envoyé au modèle ne lui demande pas le champ que Nemo écrit seul.
    for schema in [
        source_questions_schema()?,
        topic_suggestion_schema()?,
        question_draft_generation_schema(10)?,
    ] {
        assert!(!schema.to_string().contains("\"dropped\""), "{schema}");
    }
    Ok(())
}

/// Un fichier d'entrée de `nemo questions new` : une preuve de page ou une preuve audio, avec
/// ou sans `null` explicite pour les champs de l'autre forme.
fn question_input_with(evidence: Value) -> Value {
    serde_json::json!({
        "question_type": "single_choice", "prompt": "Quoi ?",
        "options": [
            {"key": "a", "text": "Oui", "is_correct": true},
            {"key": "b", "text": "Non", "is_correct": false}
        ],
        "explanation": "Parce que.",
        "topic_ids": ["01a2a33f-d1d3-7364-8a3d-133568bff3b0"],
        "evidence": [evidence]
    })
}

#[test]
fn question_input_schema_accepts_explicit_nulls_like_nemo_does() {
    let schema = json_schema(include_str!("../../../../schemas/question-input.schema.json"));
    let material = "01a2a33f-d1d3-7364-8a3d-133568bff3b0";
    let accepted = [
        serde_json::json!({"material_id": material, "page_number": 1}),
        serde_json::json!({"material_id": material, "page_number": 1, "start_ms": null, "end_ms": null}),
        serde_json::json!({"material_id": material, "page_number": 3, "quote_or_excerpt": null}),
        serde_json::json!({"material_id": material, "start_ms": 0, "end_ms": 10}),
        serde_json::json!({"material_id": material, "page_number": null, "start_ms": 0, "end_ms": 10}),
        serde_json::json!({"material_id": material, "page_number": 2, "quote_or_excerpt": "extrait"}),
    ];
    for evidence in accepted {
        let violations = crate::service::schema_check::violations(
            &schema,
            &question_input_with(evidence.clone()),
        );
        assert!(violations.is_empty(), "{evidence} : {violations:?}");
    }
    let rejected = [
        serde_json::json!({"material_id": material}),
        serde_json::json!({"material_id": material, "page_number": 1, "start_ms": 0, "end_ms": 10}),
        serde_json::json!({"material_id": material, "start_ms": 0}),
        serde_json::json!({"material_id": material, "page_number": null, "start_ms": null, "end_ms": null}),
    ];
    for evidence in rejected {
        let violations = crate::service::schema_check::violations(
            &schema,
            &question_input_with(evidence.clone()),
        );
        assert!(!violations.is_empty(), "{evidence} aurait dû être refusé");
    }
}

#[test]
fn digest_and_enrichment_artifacts_follow_their_published_schemas()
-> Result<(), Box<dyn std::error::Error>> {
    // `digest.json` : le digest validé que Nemo écrit.
    let draft = parse_digest_draft(&v3_json(), &[source()])?;
    assert_valid_against(include_str!("../../../../schemas/digest-v3.schema.json"), &draft);
    // Un digest v2 relu reste décrit par le schéma historique.
    let legacy = parse_digest_draft(&v2_json(), &[source()])?;
    assert_valid_against(include_str!("../../../../schemas/digest.schema.json"), &legacy);
    // Les compléments hors sources.
    let raw = enrichment_batch_with(serde_json::json!({"content": "Exemple clair."}))?;
    let batch = DigestEnrichmentBatch::parse_and_validate(&raw, &draft.items, &[])?;
    assert_valid_against(include_str!("../../../../schemas/digest-enrichment.schema.json"), &batch);
    Ok(())
}
