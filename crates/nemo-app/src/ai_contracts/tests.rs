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

    let fabricated_evidence = valid.replace("\"page_number\":2", "\"page_number\":9");
    assert!(
        QuestionDraftBatch::parse_and_validate(&fabricated_evidence, &items, &allowed_topics, 10,)
            .is_err()
    );

    let unknown_topic = valid.replace("topic-distributed-database", "unknown-topic");
    assert!(
        QuestionDraftBatch::parse_and_validate(&unknown_topic, &items, &allowed_topics, 10)
            .is_err()
    );

    let mut duplicate_source_item: Value = serde_json::from_str(&valid)?;
    let mut repeated_question = duplicate_source_item["questions"][0].clone();
    repeated_question["prompt"] = serde_json::json!("Pourquoi les données sont-elles réparties ?");
    duplicate_source_item["questions"]
        .as_array_mut()
        .ok_or("questions doit être un tableau")?
        .push(repeated_question);
    assert!(
        QuestionDraftBatch::parse_and_validate(
            &duplicate_source_item.to_string(),
            &items,
            &allowed_topics,
            10,
        )
        .is_err()
    );

    let empty = r#"{"schema_version":1,"questions":[]}"#;
    assert!(QuestionDraftBatch::parse_and_validate(empty, &items, &allowed_topics, 10).is_ok());
    Ok(())
}

#[test]
fn question_draft_schema_and_prompt_are_versioned() -> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(QUESTION_DRAFT_GENERATION_SCHEMA_VERSION, 1);
    assert_eq!(QUESTION_DRAFT_GENERATION_PROMPT_VERSION, "question-drafts-v3");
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
fn topic_suggestions_reject_unknown_topics_and_unsupported_evidence() {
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
    let unknown = valid.replace("topic-1", "topic-unknown");
    assert!(TopicSuggestionDraft::parse_and_validate(&unknown, &sources, &allowed).is_err());
    let fabricated_quote =
        valid.replace("régularisation L2 réduit le surapprentissage", "texte inventé");
    assert!(
        TopicSuggestionDraft::parse_and_validate(&fabricated_quote, &sources, &allowed).is_err()
    );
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
    assert!(TopicSuggestionDraft::parse_and_validate(&duplicate, &sources, &[]).is_err());

    let both_targets = serde_json::json!({
        "schema_version": 1,
        "suggestions": [{
            "topic_id": "topic-1", "new_topic_label": "Autre notion", "confidence": 0.8,
            "reason": "Cible ambiguë.", "evidence": evidence
        }]
    })
    .to_string();
    assert!(
        TopicSuggestionDraft::parse_and_validate(&both_targets, &sources, &["topic-1".to_owned()],)
            .is_err()
    );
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
    assert!(
        SourceQuestionBatch::parse_and_validate(&leaked_answer.to_string(), &[source()], &[])
            .is_err()
    );
    Ok(())
}

#[test]
fn generated_questions_refuse_bidi_and_zero_width_characters()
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
        assert!(
            QuestionDraftBatch::parse_and_validate(&build(bad), &items, &topics, 10).is_err(),
            "{bad:?}"
        );
    }
    Ok(())
}
