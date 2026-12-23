//! Tests de la revue Digest : diff entre runs, versions, itérations et suggestions de topics.

use super::support::*;
use super::*;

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
        "../../../../../schemas/digest-review-snapshot.schema.json"
    ))?;
    assert_eq!(review_schema["properties"]["artifact_kind"]["const"], "digest_review_snapshot");
    let delta_schema: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../schemas/digest-review-delta.schema.json"
    ))?;
    assert_eq!(delta_schema["properties"]["artifact_kind"]["const"], "digest_review_delta");
    assert_eq!(delta_schema["$defs"], review_schema["$defs"]);
    let schema_actions: Vec<&str> =
        review_schema["$defs"]["reviewItem"]["properties"]["last_action"]["enum"]
            .as_array()
            .ok_or("énumération last_action absente du schéma")?
            .iter()
            .filter_map(serde_json::Value::as_str)
            .collect();
    let mut code_actions = crate::service::digest_review_support::REVIEW_LAST_ACTIONS.to_vec();
    code_actions.sort_unstable();
    let mut schema_sorted = schema_actions.clone();
    schema_sorted.sort_unstable();
    assert_eq!(schema_sorted, code_actions, "le schéma du snapshot suit les actions écrites");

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
    assert!(
        app.review_digest_item(
            &run.run_reference,
            "summary-regression",
            super::DigestReviewDecision::Reject,
            Some("mauvais \u{202e} motif"),
        )
        .is_err()
    );
    assert!(
        app.review_digest_item(
            &run.run_reference,
            "summary-regression",
            super::DigestReviewDecision::Reject,
            Some("mauvais\u{200b}motif"),
        )
        .is_err()
    );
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
    tampered_snapshot["changes"].as_array_mut().ok_or("changes doit être un tableau")?.push(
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
                make_item("deferred-item", "Élément\n\treporté   sur\nplusieurs lignes.")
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
    for item in &iteration.items {
        // Libellé français (jamais l'identifiant interne) et extrait sur une seule ligne.
        assert!(
            !item.title.contains("definition") && !item.title.contains("summary"),
            "{}",
            item.title
        );
        assert!(!item.summary.contains(['\n', '\t']), "{:?}", item.summary);
    }
    assert!(
        iteration
            .items
            .iter()
            .any(|item| item.summary.ends_with(" · Élément reporté sur plusieurs lignes.")),
        "{:?}",
        iteration.items.iter().map(|item| &item.summary).collect::<Vec<_>>()
    );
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
    // Avant tout run, la charge est mesurée sans appel ni écriture.
    let measured = app
        .inspect_topic_suggestions_workload(
            &session.id.short_ref(),
            false,
            digest_route(&profile, &StaticDigestProvider { output: "invalide".to_owned() }),
        )?
        .ok_or("une première suggestion n'a aucun résultat à réutiliser")?;
    assert_eq!(measured.total_calls, 1);
    assert_eq!(measured.source_questions_calls, 0);
    assert!(app.list_ai_runs(Some("topic_suggestions"), 10)?.is_empty());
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
    // Un résultat réutilisable n'envoie rien : aucune charge, sauf avec `--recompute`.
    assert!(
        app.inspect_topic_suggestions_workload(
            &session.id.short_ref(),
            false,
            digest_route(&profile, &silent_provider),
        )?
        .is_none()
    );
    assert!(
        app.inspect_topic_suggestions_workload(
            &session.id.short_ref(),
            true,
            digest_route(&profile, &silent_provider),
        )?
        .is_some()
    );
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

    // Un « nouveau » label identique à un topic approuvé devient un rattachement à ce
    // topic : le run reste valide au lieu d'être invalidé (puis rejoué depuis le cache).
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
    let existing_topic = app
        .list_topics(Some(&course.id.short_ref()))?
        .into_iter()
        .next()
        .ok_or("topic existant absent")?;
    app.suggest_topics_for_session(
        &session.id.short_ref(),
        digest_route(&collision_profile, &collision_provider),
    )?;
    let attached = app.list_topic_suggestions(
        Some(&course.id.short_ref()),
        Some(TopicSuggestionState::Pending),
    )?;
    assert_eq!(attached.len(), 1);
    assert_eq!(attached[0].suggested_topic_id, Some(existing_topic.id));
    assert_eq!(attached[0].suggested_label, None);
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
    assert_eq!(invalid_manifests, 0);
    assert_eq!(app.list_topics(Some(&course.id.short_ref()))?.len(), 1);
    assert_eq!(app.current_context()?, context_before);
    Ok(())
}

#[test]
fn a_review_revision_published_by_another_command_is_a_clear_conflict()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let relative = std::path::Path::new(".nemo/digests/runs/r/reviews/revision-000001.json");
    app.write_new_review_revision(relative, b"{}")?;
    let error = app
        .write_new_review_revision(relative, b"{\"autre\":true}")
        .err()
        .ok_or("la seconde écriture de la même révision a été acceptée")?;
    let message = error.to_string();
    assert!(message.contains("`nemo review <run>`") && message.contains("recommence"), "{message}");
    assert!(!message.contains("persistance") && !message.contains("immuable"), "{message}");
    assert_eq!(std::fs::read(directory.path().join("vault").join(relative))?, b"{}");
    Ok(())
}

/// Historique de revue : un enregistrement léger par action, un instantané complet toutes
/// les 50 actions, lecture sans limite de taille et anciens instantanés toujours lisibles.
#[test]
fn digest_review_history_stays_small_and_readable_after_many_actions()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Historique", None)?;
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
    let items = (0..20)
        .map(|index| {
            serde_json::json!({
                "id": format!("item-{index:02}"),
                "kind": "definition",
                "content": format!("Contenu {index}."),
                "review_state": "needs_review",
                "topic_ids": [],
                "evidence": evidence.clone()
            })
        })
        .collect::<Vec<_>>();
    let output = serde_json::json!({"schema_version": 1, "items": items}).to_string();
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
    for round in 0..120 {
        app.edit_digest_item_fields(
            &run.run_reference,
            &format!("item-{:02}", round % 20),
            Some(&format!("Version corrigée {round}.")),
            None,
            None,
        )?;
    }
    let review_directory = app.vault().resolve_relative(
        std::path::PathBuf::from(".nemo/digests/runs")
            .join(&run.session_id)
            .join(format!("run-{}", run.run_id))
            .join("reviews"),
    )?;
    let mut full = 0;
    let mut delta = 0;
    for revision in 1..=120_u64 {
        let path = review_directory.join(format!("revision-{revision:06}.json"));
        let value: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
        match value["artifact_kind"].as_str() {
            Some("digest_review_snapshot") => {
                assert_eq!((revision - 1) % 50, 0, "instantané inattendu en {revision}");
                full += 1;
            }
            Some("digest_review_delta") => {
                assert_eq!(value["changes"].as_array().map(Vec::len), Some(1));
                delta += 1;
            }
            other => panic!("type inattendu : {other:?}"),
        }
    }
    assert_eq!((full, delta), (3, 117));
    let loaded = app.load_digest_review(&run.run_reference)?;
    assert_eq!(loaded.review_revision, 120);
    let last = app.edit_digest_item_fields(
        &run.run_reference,
        "item-05",
        Some("Dernière correction."),
        None,
        None,
    )?;
    assert_eq!(last.review_revision, 121);
    let reloaded = app.load_digest_review(&run.run_reference)?;
    let edited = reloaded
        .items
        .iter()
        .filter(|item| {
            item.item.content.starts_with("Version corrigée 1")
                || item.item.content == "Dernière correction."
        })
        .count();
    assert!(
        edited >= 1,
        "contenus relus : {:?}",
        reloaded.items.iter().map(|i| &i.item.content).collect::<Vec<_>>()
    );
    let five = reloaded.items.iter().find(|item| item.item.id == "item-05").ok_or("item-05")?;
    assert_eq!(five.item.content, "Dernière correction.");
    let nineteen = reloaded.items.iter().find(|item| item.item.id == "item-19").ok_or("item-19")?;
    assert_eq!(nineteen.item.content, "Version corrigée 119.");

    // Un run écrit avant les deltas (tous les enregistrements sont des instantanés
    // complets, chaînés par empreinte) reste lisible et modifiable.
    let mut items: std::collections::BTreeMap<String, serde_json::Value> = Default::default();
    let mut previous: Option<String> = None;
    for revision in 1..=121_u64 {
        let path = review_directory.join(format!("revision-{revision:06}.json"));
        let mut value: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        let records = value
            .get("items")
            .or_else(|| value.get("changes"))
            .and_then(serde_json::Value::as_array)
            .cloned()
            .ok_or("enregistrement sans éléments")?;
        for record in records {
            items.insert(record["item_id"].as_str().ok_or("item_id")?.to_owned(), record);
        }
        value["artifact_kind"] = "digest_review_snapshot".into();
        value["previous_sha256"] = previous.clone().map_or(serde_json::Value::Null, Into::into);
        value.as_object_mut().ok_or("objet")?.remove("changes");
        value["items"] = items.values().cloned().collect::<Vec<_>>().into();
        std::fs::write(&path, serde_json::to_vec_pretty(&value)?)?;
        previous = Some(Vault::fingerprint_file(&path)?.sha256);
    }
    let legacy = app.load_digest_review(&run.run_reference)?;
    assert_eq!(legacy.review_revision, 121);
    let next = app.edit_digest_item_fields(
        &run.run_reference,
        "item-07",
        Some("Après l'ancien format."),
        None,
        None,
    )?;
    assert_eq!(next.review_revision, 122);
    let after = app.load_digest_review(&run.run_reference)?;
    assert!(after.items.iter().any(|item| item.item.content == "Après l'ancien format."));
    Ok(())
}

#[test]
fn a_digest_item_decided_elsewhere_names_the_way_out_of_the_iteration()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Conflit de revue", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let excerpt = "La validation croisée évalue la généralisation sur des données inédites.";
    let source_path = directory.path().join("conflit.txt");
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
    let provider = StaticDigestProvider {
        output: serde_json::json!({
            "schema_version": 1,
            "items": [{
                "id": "conflit",
                "kind": "summary",
                "content": "Résumé.",
                "review_state": "needs_review",
                "topic_ids": [],
                "evidence": evidence,
                "latex": null,
                "explanation": null
            }]
        })
        .to_string(),
    };
    let mut profile = ProviderProfile::new(
        "conflit-compatible".to_owned(),
        ProviderKind::OpenAiCompatible,
        "conflit-model".to_owned(),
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
    app.start_digest_review_iteration(&run.run_reference)?;
    app.review_digest_item(
        &run.run_reference,
        "conflit",
        super::DigestReviewDecision::Reject,
        None,
    )?;
    app.choose_all_review_iteration_items("approve")?;
    let message = app
        .confirm_review_iteration()
        .err()
        .ok_or("la confirmation aurait dû échouer")?
        .to_string();
    for expected in
        ["`nemo iter revise`", "`nemo iter choose <élément> defer`", "`nemo iter cancel`"]
    {
        assert!(message.contains(expected), "{expected} absent de : {message}");
    }
    Ok(())
}
