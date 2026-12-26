//! Tests de la génération Digest (One-Shot, Map/Reduce, questions sources, enrichissement).

use super::support::*;
use super::*;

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
            compaction: None,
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

    // Une citation inventée d'une plage horodatée est retirée, comme en Map.
    let invented = output.replace(
        r#"{"chunk_id":"audio-segment-1"}"#,
        r#"{"chunk_id":"audio-segment-1","quote_or_excerpt":"phrase jamais prononcée"}"#,
    );
    assert_ne!(invented, output);
    let resolved = resolve_digest_chunk_evidence(&invented, &packet)?;
    let draft = crate::ai_contracts::parse_digest_draft(&resolved, &evidence_sources)?;
    assert_eq!(
        draft
            .items
            .first()
            .and_then(|item| item.evidence.first())
            .map(|proof| proof.quote_or_excerpt.clone()),
        Some(None)
    );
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
            compaction: None,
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
            compaction: None,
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
            compaction: None,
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
            thresholds: crate::WorkloadThresholds::default(),
        },
        digest_route(&profile, &provider),
    )?;
    assert_eq!(report.plan.mode, nemo_ai::AiExecutionMode::MapReduce);
    assert!(report.plan.map_units.len() > 1);
    assert!(
        provider.prompt_versions.lock().map_err(|_| "compteur de prompts empoisonné")?.is_empty(),
        "le plan ne doit appeler aucun fournisseur"
    );
    // La charge compte aussi l'extraction des questions des sources, jouée à chaque run.
    let source_questions_plan =
        report.source_questions_plan.as_ref().ok_or("le plan des questions des sources manque")?;
    assert!(report.workload.source_questions_planned);
    assert_eq!(report.workload.source_questions_calls, source_questions_plan.planned_calls());
    assert_eq!(
        report.workload.total_calls,
        report.plan.planned_calls() + source_questions_plan.planned_calls()
    );
    assert_eq!(
        report.workload.planned_input_tokens,
        report.plan.planned_input_tokens() + source_questions_plan.planned_input_tokens()
    );
    assert_eq!(report.assessment, report.workload.assess(&crate::WorkloadThresholds::default()));
    assert!(
        report.plan.map_units.iter().all(|unit| unit.request.fixed_overhead_tokens > 0),
        "chaque requête Map porte les consignes fixes de Nemo"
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
                workload: None,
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
    assert!(prompt_versions.iter().any(|version| version == "digest-reduce-fragment-v5"));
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
        workload: None,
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
    // Un run abouti (en attente de revue) se montre par sa référence, sans la note
    // réservée aux runs non aboutis.
    assert_eq!(diagnostics["status"], "needs_review", "{diagnostics}");
    assert_eq!(diagnostics["run_reference"], first.run_reference.as_str(), "{diagnostics}");
    assert!(diagnostics.get("note").is_none(), "{diagnostics}");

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
    // Le même énoncé retrouvé par un nouveau run n'est pas une révision.
    assert_eq!(second.source_questions_created_count, 0);
    assert_eq!(second.source_questions_revised_count, 0);
    let questions =
        app.list_questions(Some(&course.id.short_ref()), Some(QuestionState::Draft), 10)?;
    assert_eq!(questions.len(), 1);
    let versions = app.repository.list_question_versions(questions[0].question.id)?;
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0].payload.source_run_ids.len(), 1);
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
                workload: None,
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
            workload: None,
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
fn an_empty_digest_run_is_recorded_as_empty_and_is_not_resumable()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Digest vide", None)?;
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
    /// Répond « aucun élément », comme les consignes du modèle le permettent.
    struct EmptyFragmentProvider;
    impl LlmProvider for EmptyFragmentProvider {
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
            let output_text = if request.prompt_version == "source-questions-v2" {
                r#"{"schema_version":1,"questions":[]}"#.to_owned()
            } else {
                serde_json::json!({"schema_version": 3, "items": []}).to_string()
            };
            Ok(StructuredResponse {
                provider_id: self.id().to_owned(),
                provider_profile_id: None,
                model: request.model.clone(),
                output_text,
                raw_response: Some(serde_json::json!({"mock": true}).to_string()),
                usage: None,
                finish_reason: Some("stop".to_owned()),
            })
        }
    }
    let provider = EmptyFragmentProvider;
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
    let candidates = app.list_resumable_digest_runs(10)?;
    assert_eq!(candidates.len(), 1);
    let candidate = &candidates[0];
    assert_eq!(candidate.failure_code.as_deref(), Some("digest_empty"), "{candidate:?}");
    assert!(candidate.empty_result);
    assert!(!candidate.can_resume);
    assert!(candidate.abandonable, "un run vide reste abandonnable");
    assert!(
        candidate.unavailable_reason.as_deref().is_some_and(|reason| reason.contains("--abandon"))
    );
    let diagnostics = app.digest_run_diagnostics(&candidate.run_reference)?;
    assert_eq!(diagnostics["can_resume"], false, "{diagnostics}");
    assert!(!diagnostics["diagnostic"].to_string().contains("digest resume"), "{diagnostics}");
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

/// Fournisseur dont l'appel est annulé avant toute réponse.
struct CancelledProvider;

impl LlmProvider for CancelledProvider {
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
        _request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        Err(LlmError::Cancelled)
    }
}

#[test]
fn a_cancelled_generation_leaves_the_job_interrupted_and_resumable()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Digest interrompu", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source_path = directory.path().join("support.txt");
    std::fs::write(&source_path, "Définition de la régression linéaire.")?;
    app.ingest_add(
        &source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    let mut profile = ProviderProfile::new(
        "test-cancelled".to_owned(),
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
            packet_reference: Some(packet.packet_id.clone()),
            detail_level: crate::DigestDetailLevel::Detailed,
            user_instructions: None,
            mode: crate::DigestRunMode::Auto,
            enrich: false,
            workload: None,
        },
        digest_route(&profile, &CancelledProvider),
        &mut |_| {},
    );
    assert!(result.is_err(), "une génération annulée n'est pas un succès");
    let jobs = app.list_processing_jobs(None, 10)?;
    let job = jobs.first().ok_or("job digest absent")?;
    assert_eq!(job.state, nemo_domain::JobState::Interrupted);
    let details = app.show_processing_job(&job.id.short_ref())?;
    assert!(
        details.runs.iter().all(|run| run.state == nemo_domain::ProcessingRunState::Interrupted)
    );
    let manifest = find_run_manifest(&directory.path().join("vault"), "digest_run_manifest")
        .ok_or("manifeste du run interrompu absent")?;
    assert_eq!(manifest["status"], "interrupted");
    assert!(
        manifest["ai_operation_id"].as_str().is_some_and(|id| !id.is_empty()),
        "le manifeste garde l'opération IA : {manifest}"
    );
    Ok(())
}

/// Fournisseur qui répond au digest puis subit l'arrêt demandé à une étape
/// suivante (questions sources ou enrichissement), désignée par sa version de prompt.
struct CancelledAtStage(SourceQuestionDigestProvider, &'static str);

impl LlmProvider for CancelledAtStage {
    fn manages_retry_policy(&self) -> bool {
        true
    }

    fn id(&self) -> &'static str {
        self.0.id()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.0.capabilities()
    }

    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        if request.prompt_version == self.1 {
            return Err(LlmError::Cancelled);
        }
        self.0.generate_structured(request)
    }
}

#[test]
fn a_cancelled_source_questions_stage_leaves_the_job_and_manifest_interrupted()
-> Result<(), Box<dyn std::error::Error>> {
    interrupted_stage_is_resumable("source-questions-v2", false)
}

#[test]
fn a_cancelled_enrichment_stage_leaves_the_job_and_manifest_interrupted()
-> Result<(), Box<dyn std::error::Error>> {
    interrupted_stage_is_resumable("digest-enrich-v2", true)
}

/// Un arrêt confirmé à l'étape `prompt_version` n'est ni un échec ni une perte :
/// job et manifeste restent « interrompus », aucun fichier d'échec n'est écrit
/// et le run se reprend.
fn interrupted_stage_is_resumable(
    prompt_version: &'static str,
    enrich: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault_path = directory.path().join("vault");
    let app = NemoApp::initialize(&vault_path, None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Arrêt aux questions", None)?;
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
    let provider = CancelledAtStage(
        SourceQuestionDigestProvider { digest_output, fail_enrichment: false },
        prompt_version,
    );
    let mut profile = ProviderProfile::new(
        "cancelled-source-questions".to_owned(),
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
            user_instructions: enrich
                .then(|| "Ajoute un complément pédagogique hors des sources.".to_owned()),
            mode: crate::DigestRunMode::Auto,
            enrich,
            workload: None,
        },
        digest_route(&profile, &provider),
        &mut |_| {},
    );
    assert!(result.is_err(), "un arrêt n'est pas un succès");
    let jobs = app.list_processing_jobs(None, 10)?;
    let job = jobs.first().ok_or("job digest absent")?;
    assert_eq!(job.state, nemo_domain::JobState::Interrupted);
    assert_eq!(
        job.failure.as_ref().map(|failure| failure.code.as_str()),
        Some("digest_interrupted"),
        "{job:?}"
    );
    let manifest = find_run_manifest(&vault_path, "digest_run_manifest")
        .ok_or("manifeste du run interrompu absent")?;
    assert_eq!(manifest["status"], "interrupted", "{manifest}");
    assert!(manifest.get("failure_stage").is_none(), "{manifest}");
    assert!(find_run_manifest(&vault_path, "digest_source_questions_failure").is_none());
    assert!(find_run_manifest(&vault_path, "digest_enrichment_failure").is_none());
    let resumable = app.list_resumable_digest_runs(10)?;
    assert_eq!(resumable.len(), 1, "{resumable:?}");
    assert!(resumable[0].can_resume, "{:?}", resumable[0].unavailable_reason);
    Ok(())
}

#[test]
fn a_cancelled_question_generation_records_an_interrupted_manifest()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault_path = directory.path().join("vault");
    let app = NemoApp::initialize(&vault_path, None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Questions interrompues", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source = directory.path().join("support.pdf");
    std::fs::write(&source, b"%PDF-1.7\nOCR-only fixture; source remains immutable\n")?;
    let imported = app.ingest_add(
        &source,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let text =
        "La fragmentation horizontale répartit les lignes d'une relation entre plusieurs sites.";
    app.extract_pdf_with(&imported.material.id.short_ref(), true, "fra+eng", |input, _| {
        Ok(nemo_docs::ExtractionOutput {
            source_path: input.display().to_string(),
            pages: vec![nemo_docs::ExtractedPage {
                page_number: 1,
                text: text.to_owned(),
                extraction_method: nemo_docs::ExtractionMethod::Ocr,
                blocks: vec![nemo_docs::ExtractedBlock {
                    block_index: 1,
                    origin: nemo_docs::ExtractionOrigin::Ocr,
                    image_index: None,
                    text: text.to_owned(),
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
            total_pages: 0,
            selected_pages: None,
        })
    })?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    let resource_id = imported.material.id.to_string();
    let session_id = session.id.to_string();
    let mut profile = ProviderProfile::new(
        "test-cancelled-questions".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
    contract_driven_budgets(&mut profile);

    let digest_provider = StaticDigestProvider {
        output: serde_json::json!({
            "schema_version": 3,
            "items": [{
                "id": "fragmentation",
                "kind": "definition",
                "subtype": null,
                "content": "La fragmentation horizontale répartit les lignes.",
                "review_state": "needs_review",
                "topic_ids": [],
                "evidence": [{
                    "resource_id": resource_id,
                    "session_id": session_id,
                    "quote_or_excerpt": "fragmentation horizontale"
                }],
                "latex": null,
                "explanation": null,
                "purposes": ["understand"],
                "importance": "essential",
                "presentation": {"compact": null, "detailed": null},
                "origin": {
                    "type": "source_extracted",
                    "derived_from_item_ids": [],
                    "instruction_ref": null
                }
            }]
        })
        .to_string(),
    };
    let digest = app
        .run_digest_use_case(
            &crate::RunDigestInput {
                session_reference: session.id.short_ref(),
                packet_reference: Some(packet.packet_id.clone()),
                detail_level: crate::DigestDetailLevel::Detailed,
                user_instructions: None,
                mode: crate::DigestRunMode::Auto,
                enrich: false,
                workload: None,
            },
            digest_route(&profile, &digest_provider),
            &mut |_| {},
        )?
        .data;
    app.review_digest_item(
        &digest.run_reference,
        "fragmentation",
        super::DigestReviewDecision::Approve,
        None,
    )?;
    let topic =
        app.create_topic("Fragmentation", Some(&course.id.to_string()), None, Vec::new(), None)?;
    let suggestion = nemo_domain::TopicSuggestion::new(
        session.id,
        Some(topic.id),
        None,
        0.9,
        vec![nemo_domain::TopicSuggestionEvidence {
            resource_id: resource_id.clone(),
            session_id: Some(session_id.clone()),
            page_number: Some(1),
            start_ms: None,
            end_ms: None,
            quote_or_excerpt: Some("fragmentation horizontale".to_owned()),
        }],
        "La source décrit la fragmentation.",
        "run-questions",
    )?;
    nemo_core::TopicRepository::create_topic_suggestion_run(
        &*app.store,
        "run-questions",
        "mock",
        "model",
        "in.json",
        None,
        "valid",
        &chrono::Utc::now().to_rfc3339(),
        std::slice::from_ref(&suggestion),
    )?;
    app.accept_topic_suggestion(&suggestion.id.to_string())?;

    // La charge est mesurée avant la génération, sans appel ni écriture.
    let measured = app
        .inspect_question_drafts_workload(
            &digest.run_reference,
            &[],
            5,
            false,
            digest_route(&profile, &CancelledProvider),
        )?
        .ok_or("aucun résultat à réutiliser avant la première génération")?;
    assert!(measured.total_calls >= 1 && measured.source_tokens >= 1);
    assert!(find_run_manifest(&vault_path, "question_draft_generation").is_none());
    let result = app.generate_question_drafts_for_digest(
        &digest.run_reference,
        &[],
        5,
        digest_route(&profile, &CancelledProvider),
    );
    assert!(result.is_err(), "une génération annulée n'est pas un succès");
    let manifest = find_run_manifest(&vault_path, "question_draft_generation")
        .ok_or("manifeste de génération absent")?;
    assert_eq!(manifest["status"], "interrupted", "{manifest}");
    let operation_id = manifest["ai_operation_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("le manifeste doit garder l'opération IA")?;
    let operation = nemo_ai::AiRunStore::open(app.vault())
        .get(operation_id)?
        .ok_or("opération IA introuvable")?;
    assert_eq!(operation.state, nemo_ai::AiRunState::Interrupted);
    Ok(())
}

fn find_run_manifest(root: &std::path::Path, kind: &str) -> Option<serde_json::Value> {
    for entry in std::fs::read_dir(root).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_run_manifest(&path, kind) {
                return Some(found);
            }
        } else if path.file_name().is_some_and(|name| name == "manifest.json") {
            let value: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
            if value["artifact_kind"] == kind {
                return Some(value);
            }
        }
    }
    None
}
