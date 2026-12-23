//! Tests de la reprise, du rejeu et du préflight des runs Digest.

use super::support::*;
use super::*;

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

/// Les prompts retirés du dépôt ne sont plus chargés par aucun code : un run ancien ne
/// garde que le nom de sa version, qui reste lisible tel quel.
#[test]
fn a_run_made_with_a_removed_prompt_version_stays_readable()
-> Result<(), Box<dyn std::error::Error>> {
    use nemo_domain::{ProcessingJob, ProcessingJobType, ProcessingTarget, RunMetadata};

    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Ancien run", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let job = ProcessingJob::with_max_attempts(
        ProcessingTarget::Session(session.id),
        ProcessingJobType::Digest,
        1,
    )?;
    app.repository.create_processing_job(&job)?;
    let mut running_job = job.clone();
    let removed = "digest-map-fragment-v2";
    let metadata = RunMetadata::new(
        "llm:test",
        None,
        Some("test-model".to_owned()),
        serde_json::json!({}),
        Some(removed.to_owned()),
        "manifests/digest-packet.json",
        None,
    )?;
    let run = running_job.start_attempt(metadata)?;
    app.repository.start_processing_attempt(&running_job, &run)?;
    let reread = app
        .repository
        .list_processing_runs(job.id)?
        .into_iter()
        .find(|candidate| candidate.id == run.id)
        .ok_or("run relu absent")?;
    assert_eq!(reread.prompt_version.as_deref(), Some(removed));
    Ok(())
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
    let accepted = crate::WorkloadRecord {
        total_calls: 10_000,
        amplification_tenths: 10_000,
        confirmed: true,
        level: crate::WorkloadLevel::ConfirmationRequired,
    };
    assert!(
        app.run_digest_use_case(
            &crate::RunDigestInput {
                session_reference: session.id.short_ref(),
                packet_reference: Some(packet.packet_id.clone()),
                detail_level: crate::DigestDetailLevel::Detailed,
                user_instructions: Some(instructions.to_owned()),
                mode: crate::DigestRunMode::Auto,
                enrich: false,
                workload: Some(accepted.clone()),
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

    // `digest runs show` diagnostique un run échoué, puis un run tué avant
    // l'écriture de son manifeste, sans erreur système brute.
    let failed_diagnostics = app.digest_run_diagnostics(&original_run_reference)?;
    assert_eq!(failed_diagnostics["can_resume"], true, "{failed_diagnostics}");
    assert_eq!(failed_diagnostics["ai_operation_id"], failed_operation_id.as_str());
    assert!(
        failed_diagnostics["workload"].is_object(),
        "la charge acceptée reste visible sur un run échoué : {failed_diagnostics}"
    );
    assert!(
        failed_diagnostics["validated_steps"].as_array().is_some_and(|steps| !steps.is_empty())
    );
    let manifest_path = app.vault().resolve_relative(
        std::path::PathBuf::from(".nemo/digests/runs")
            .join(&candidate.session_id)
            .join(format!("run-{original_run_id}"))
            .join("manifest.json"),
    )?;
    let manifest_bytes = std::fs::read(&manifest_path)?;
    std::fs::remove_file(&manifest_path)?;
    let killed = app.digest_run_diagnostics(&original_run_reference);
    std::fs::write(&manifest_path, &manifest_bytes)?;
    let killed = killed?;
    let text = killed["diagnostic"].as_str().unwrap_or_default();
    assert!(text.contains("avant l'écriture de son manifeste"), "{killed}");
    assert!(text.ends_with(&format!("{original_run_reference}`")), "{killed}");
    assert!(!text.contains("<run>"), "{killed}");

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
    // Une reprise refusée laisse le run listé et reprenable, sous la même référence.
    let still_resumable = app.list_resumable_digest_runs(10)?;
    assert_eq!(still_resumable.len(), 1, "{still_resumable:?}");
    assert_eq!(still_resumable[0].run_reference, original_run_reference);
    assert!(still_resumable[0].can_resume, "{:?}", still_resumable[0].unavailable_reason);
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
    // La charge de la reprise est mesurée sans appel : étapes validées et accord consigné.
    let measured = app.inspect_digest_resume_workload(
        &original_run_reference,
        digest_route(&profile, &resume_provider),
        crate::DigestDetailLevel::Detailed,
        &crate::WorkloadThresholds::default(),
    )?;
    match &measured.decision {
        crate::DigestRunPlanDecision::Resume { validated_steps, stored, .. } => {
            assert_eq!(*validated_steps, u64::try_from(candidate.validated_steps)?);
            assert_eq!(stored.as_ref(), Some(&accepted));
        }
        other => return Err(format!("reprise attendue, obtenu {other:?}").into()),
    }
    assert!(measured.already_confirmed(), "un plan qui n'a pas grandi ne redemande rien");
    let remaining = measured.effective_workload().ok_or("charge restante absente")?;
    let full = measured.workload.as_ref().ok_or("charge entière absente")?;
    assert!(remaining.total_calls < full.total_calls, "les étapes validées ne sont pas rejouées");
    let grown = crate::DigestRunAssessment {
        decision: crate::DigestRunPlanDecision::Resume {
            run_reference: original_run_reference.clone(),
            validated_steps: 0,
            stored: Some(crate::WorkloadRecord { total_calls: 1, ..accepted.clone() }),
        },
        ..measured.clone()
    };
    assert!(!grown.already_confirmed());
    assert_eq!(grown.grown_from_calls(), Some(1));
    assert!(
        resume_provider
            .prompt_versions
            .lock()
            .map_err(|_| "compteur de prompts de reprise empoisonné")?
            .is_empty(),
        "mesurer la reprise n'appelle aucun fournisseur"
    );
    let resumed =
        app.resume_digest_run(&original_run_reference, digest_route(&profile, &resume_provider))?;
    assert_eq!(resumed.job_reference, job_reference);
    assert_eq!(resumed.disposition, crate::DigestRunDisposition::Resumed);
    assert_ne!(resumed.run_id, original_run_id);
    assert_eq!(resumed.review_state, "needs_review");
    assert!(resumed.item_count > 0);

    let details = app.show_processing_job(&job_reference)?;
    assert_eq!(details.runs.len(), 2);
    assert_eq!(details.runs[0].id.to_string(), original_run_id);
    assert_eq!(details.runs[0].state, nemo_domain::ProcessingRunState::Failed);
    assert_eq!(details.runs[1].state, nemo_domain::ProcessingRunState::Succeeded);
    assert_eq!(details.runs[1].attempt_number, 2);
    // L'accord consigné suit la reprise : il n'est pas redemandé à la suivante.
    assert_eq!(details.runs[1].options["workload"], serde_json::to_value(&accepted)?);

    let resumed_prompts = resume_provider
        .prompt_versions
        .lock()
        .map_err(|_| "compteur de prompts de reprise empoisonné")?;
    assert!(!resumed_prompts.iter().any(|version| version == "digest-map-fragment-v4"));
    assert!(resumed_prompts.iter().any(|version| version == "digest-reduce-fragment-v5"));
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

    // Le run repris n'est plus listé : `runs show` le dit simplement, sans erreur
    // système ni chemin absolu.
    let replaced = app
        .digest_run_diagnostics(&original_run_reference)
        .err()
        .ok_or("le run remplacé par une reprise n'a plus de diagnostic")?
        .to_string();
    assert!(replaced.contains("nemo digest runs list"), "{replaced}");
    assert!(replaced.contains("état : échoué"), "{replaced}");
    assert!(!replaced.contains("os error") && !replaced.contains('/'), "{replaced}");
    let manifest_path = app.vault().resolve_relative(
        std::path::PathBuf::from(".nemo/digests/runs")
            .join(&candidate.session_id)
            .join(format!("run-{original_run_id}"))
            .join("manifest.json"),
    )?;
    std::fs::remove_file(&manifest_path)?;
    let missing = app
        .digest_run_diagnostics(&original_run_reference)
        .err()
        .ok_or("un run sans manifeste n'a pas de diagnostic")?
        .to_string();
    assert!(missing.contains("n'a pas de manifeste"), "{missing}");
    assert!(missing.contains("nemo digest runs list"), "{missing}");
    assert!(!missing.contains("os error") && !missing.contains('/'), "{missing}");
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

/// Une reprise après un changement de limite rejoue tout et se termine quand même.
#[test]
fn a_digest_resume_after_a_limit_change_replays_everything_and_still_completes()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Digest reprise limites", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source_path = directory.path().join("support-limits.txt");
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
        "test-limit-change".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model".to_owned(),
    );
    profile.max_context_tokens = Some(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
    contract_driven_budgets(&mut profile);
    let accepted = crate::WorkloadRecord {
        total_calls: 10_000,
        amplification_tenths: 10_000,
        confirmed: true,
        level: crate::WorkloadLevel::ConfirmationRequired,
    };
    assert!(
        app.run_digest_use_case(
            &crate::RunDigestInput {
                session_reference: session.id.short_ref(),
                packet_reference: Some(packet.packet_id.clone()),
                detail_level: crate::DigestDetailLevel::Detailed,
                user_instructions: None,
                mode: crate::DigestRunMode::Auto,
                enrich: false,
                workload: Some(accepted),
            },
            digest_route(&profile, &failing_provider),
            &mut |_| {},
        )
        .is_err()
    );
    let candidates = app.list_resumable_digest_runs(10)?;
    assert_eq!(candidates.len(), 1);
    assert!(candidates[0].validated_steps > 1, "des unités Map sont checkpointées");
    let run_reference = candidates[0].run_reference.clone();
    let operation_id = candidates[0].ai_operation_id.clone().ok_or("opération absente")?;

    // Le profil change de fenêtre : le découpage change, aucun checkpoint ne correspond.
    let mut smaller = profile.clone();
    smaller.max_context_tokens = Some(16_384);
    smaller.max_supported_output_tokens = Some(2_048);
    let provider = MapReduceDigestProvider {
        prompt_versions: std::sync::Mutex::new(Vec::new()),
        max_context_tokens: 16_384,
    };
    let resumed = app.resume_digest_run(&run_reference, digest_route(&smaller, &provider))?;
    assert_eq!(resumed.disposition, crate::DigestRunDisposition::ResumedReplayed);
    assert!(resumed.item_count > 0);
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(
        app.vault().resolve_relative(&resumed.manifest_path)?,
    )?)?;
    assert_eq!(manifest["reused_checkpoints"].as_u64(), Some(0), "{manifest}");
    assert_eq!(manifest["status"], "needs_review", "{manifest}");
    assert_eq!(manifest["generation_mode"], "map_reduce");
    // Le run est complet et cohérent : plus rien à reprendre, une seule opération terminée.
    assert!(app.list_resumable_digest_runs(10)?.is_empty());
    let ai_run = nemo_ai::AiRunStore::open(app.vault())
        .get(&operation_id)?
        .ok_or("opération nemo-ai absente")?;
    assert_eq!(ai_run.state, nemo_ai::AiRunState::Completed);
    Ok(())
}

/// Un run plus ancien que les 100 jobs les plus récents reste repris par sa référence.
#[test]
fn an_incomplete_run_older_than_the_hundred_newest_jobs_is_still_resumed()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Digest reprise ancienne", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source_path = directory.path().join("support-old.txt");
    std::fs::write(
        &source_path,
        "Une phrase pédagogique décrit un principe, son fonctionnement et son application. "
            .repeat(1_800),
    )?;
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
        "test-old-run".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model".to_owned(),
    );
    profile.max_context_tokens = Some(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
    contract_driven_budgets(&mut profile);
    let accepted = crate::WorkloadRecord {
        total_calls: 10_000,
        amplification_tenths: 10_000,
        confirmed: true,
        level: crate::WorkloadLevel::ConfirmationRequired,
    };
    assert!(
        app.run_digest_use_case(
            &crate::RunDigestInput {
                session_reference: session.id.short_ref(),
                packet_reference: Some(packet.packet_id.clone()),
                detail_level: crate::DigestDetailLevel::Detailed,
                user_instructions: None,
                mode: crate::DigestRunMode::Auto,
                enrich: false,
                workload: Some(accepted),
            },
            digest_route(&profile, &failing_provider),
            &mut |_| {},
        )
        .is_err()
    );
    let run_reference = app.list_resumable_digest_runs(10)?[0].run_reference.clone();
    // Plus de cent jobs plus récents : le run n'est plus dans la fenêtre des jobs récents.
    for _ in 0..=MAX_DIGEST_RESUME_JOB_SCAN {
        app.create_processing_job(
            nemo_domain::ProcessingTarget::Session(session.id),
            nemo_domain::ProcessingJobType::Transcription,
        )?;
    }
    assert!(app.list_resumable_digest_runs(10)?.is_empty(), "la liste ne montre que les récents");
    let diagnostics = app.digest_run_diagnostics(&run_reference)?;
    assert_eq!(diagnostics["run_reference"], run_reference.as_str(), "{diagnostics}");
    let provider = MapReduceDigestProvider {
        prompt_versions: std::sync::Mutex::new(Vec::new()),
        max_context_tokens: 32_768,
    };
    let resumed = app.resume_digest_run(&run_reference, digest_route(&profile, &provider))?;
    assert!(resumed.item_count > 0);
    let unknown = app.resume_digest_run("ffffffff", digest_route(&profile, &provider));
    assert!(unknown.is_err());
    // L'ancienne référence désigne un run remplacé : la plus récente est nommée.
    let replacement = app
        .digest_run_replacement(&run_reference)?
        .ok_or_else(|| std::io::Error::other("run remplacé non reconnu"))?;
    assert_eq!(replacement.replaced_reference, run_reference);
    assert_ne!(replacement.newest_reference, run_reference);
    assert!(replacement.newest_succeeded, "{replacement:?}");
    // La tentative la plus récente et une référence inconnue ne sont pas remplacées.
    assert_eq!(app.digest_run_replacement(&replacement.newest_reference)?, None);
    assert_eq!(app.digest_run_replacement("ffffffff")?, None);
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
                workload: None,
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
    // Un run incomplet n'a pas d'artefact : sa séance se retrouve par son job.
    assert_eq!(
        app.context_selection_for(&crate::ContextTarget::DigestRun(
            failed[0].run_reference.clone()
        ))?,
        nemo_core::SelectedReference::Session(session.id)
    );
    let assess = |mode: crate::DigestRunMode| {
        app.assess_digest_run_use_case(
            &crate::RunDigestInput {
                session_reference: session.id.short_ref(),
                packet_reference: Some(packet.packet_id.clone()),
                detail_level: crate::DigestDetailLevel::Detailed,
                user_instructions: None,
                mode,
                enrich: false,
                workload: None,
            },
            digest_route(&profile, &invalid),
            &crate::WorkloadThresholds::default(),
        )
        .map(|result| result.data)
    };
    // Le run incomplet aux mêmes entrées serait repris : sa charge est mesurée sans
    // écriture ni appel, et un nouveau run (`--recompute`) est mesuré en entier.
    let before_resume = assess(crate::DigestRunMode::Auto)?;
    assert!(matches!(
        before_resume.decision,
        crate::DigestRunPlanDecision::Resume { ref run_reference, .. }
            if *run_reference == failed[0].run_reference
    ));
    assert!(before_resume.workload.is_some() && before_resume.assessment.is_some());
    let recomputed_load = assess(crate::DigestRunMode::Recompute);
    assert!(recomputed_load.is_err(), "un run incomplet bloque le recalcul : {recomputed_load:?}");
    assert_eq!(digest_job_count(&app)?, 1, "mesurer ne crée aucun job");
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
            workload: None,
        },
        &profile,
    )?;
    assert_eq!(
        preflight.completed.as_ref().map(|run| run.run_reference.as_str()),
        Some(resumed.run_reference.as_str())
    );
    assert!(preflight.incomplete.is_empty());

    // Un run terminé aux mêmes entrées est réutilisé : aucune charge à mesurer.
    let reuse = assess(crate::DigestRunMode::Auto)?;
    assert_eq!(reuse.decision, crate::DigestRunPlanDecision::Reuse);
    assert!(reuse.workload.is_none() && reuse.assessment.is_none());
    let regenerate = assess(crate::DigestRunMode::Recompute)?;
    assert_eq!(regenerate.decision, crate::DigestRunPlanDecision::Generate);
    let load = regenerate.workload.ok_or("charge d'un nouveau run attendue")?;
    assert!(load.total_calls >= 1 && load.source_tokens >= 1);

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

/// Compte les appels par version de prompt et fait échouer l'enrichissement
/// tant que `fail_enrichment` est levé.
struct CountingSourceQuestionProvider {
    inner: SourceQuestionDigestProvider,
    fail_enrichment: std::sync::atomic::AtomicBool,
    prompt_versions: std::sync::Mutex<Vec<String>>,
}

impl CountingSourceQuestionProvider {
    fn calls(&self, prompt_version: &str) -> usize {
        self.prompt_versions
            .lock()
            .map(|calls| calls.iter().filter(|call| call.as_str() == prompt_version).count())
            .unwrap_or_default()
    }
}

impl LlmProvider for CountingSourceQuestionProvider {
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
        if let Ok(mut calls) = self.prompt_versions.lock() {
            calls.push(request.prompt_version.clone());
        }
        if request.prompt_version == "digest-enrich-v2"
            && self.fail_enrichment.load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(LlmError::InvalidResponse("enrichissement refusé par le test".to_owned()));
        }
        self.inner.generate_structured(request)
    }
}

#[test]
fn resuming_a_recomputed_run_reuses_its_completed_source_questions_operation()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Reprise après recalcul", None)?;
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
    let provider = CountingSourceQuestionProvider {
        inner: SourceQuestionDigestProvider { digest_output, fail_enrichment: false },
        fail_enrichment: std::sync::atomic::AtomicBool::new(true),
        prompt_versions: std::sync::Mutex::new(Vec::new()),
    };
    let mut profile = ProviderProfile::new(
        "recompute-resume-test".to_owned(),
        ProviderKind::OpenAiCompatible,
        "test-model".to_owned(),
    );
    profile.max_context_tokens.get_or_insert(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    profile.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
    contract_driven_budgets(&mut profile);

    // Premier lancement avec `--recompute` : les questions sources sont
    // extraites, puis l'enrichissement échoue.
    let failed = app.run_digest_use_case(
        &crate::RunDigestInput {
            session_reference: session.id.short_ref(),
            packet_reference: Some(packet.packet_id),
            detail_level: crate::DigestDetailLevel::Detailed,
            user_instructions: Some(
                "Ajoute un complément pédagogique hors des sources.".to_owned(),
            ),
            mode: crate::DigestRunMode::Recompute,
            enrich: true,
            workload: None,
        },
        digest_route(&profile, &provider),
        &mut |_| {},
    );
    assert!(failed.is_err());
    assert_eq!(provider.calls("source-questions-v2"), 1);

    let candidates = app.list_resumable_digest_runs(10)?;
    assert_eq!(candidates.len(), 1, "{candidates:?}");
    assert!(candidates[0].can_resume, "{:?}", candidates[0].unavailable_reason);

    // La reprise ne refait pas le travail validé : aucun second appel pour
    // les questions sources, et le run se termine.
    provider.fail_enrichment.store(false, std::sync::atomic::Ordering::SeqCst);
    let resumed =
        app.resume_digest_run(&candidates[0].run_reference, digest_route(&profile, &provider))?;
    assert_ne!(resumed.disposition, crate::DigestRunDisposition::ReusedExisting);
    assert_eq!(provider.calls("source-questions-v2"), 1, "opération terminée réutilisée");
    assert!(provider.calls("digest-enrich-v2") >= 2, "l'enrichissement est rejoué");
    let drafts =
        app.list_questions(Some(&course.id.short_ref()), Some(QuestionState::Draft), 10)?;
    assert_eq!(drafts.len(), 1, "aucun doublon après la reprise");
    assert!(app.list_resumable_digest_runs(10)?.is_empty());
    Ok(())
}

/// Un run tenu par une autre commande n'est ni un « conflit » doublé ni un run
/// « non reprenable » : le refus dit d'attendre et nomme la commande de suivi.
#[test]
fn a_run_held_by_another_command_says_to_wait_instead_of_nesting_conflicts()
-> Result<(), Box<dyn std::error::Error>> {
    let failing = PipelineCoverageDigestProvider::new(None).with_invalid_map_evidence_call(2);
    let directory = tempfile::tempdir()?;
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Digest verrouillé", None)?;
    let session = app.create_session(&course.id.short_ref(), None, None)?;
    let source_path = directory.path().join("support-locked.txt");
    std::fs::write(
        &source_path,
        "Une phrase pédagogique décrit un principe, son fonctionnement et son application. "
            .repeat(2_400),
    )?;
    app.ingest_add(
        &source_path,
        "professor_material",
        Some(&course.id.short_ref()),
        Some(&session.id.short_ref()),
    )?;
    let packet = app.prepare_digest_context(&session.id.short_ref(), false, "fra+eng", &[])?;
    let mut profile = ProviderProfile::new(
        "test-digest-locked".to_owned(),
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
            digest_route(&profile, &failing)
        )
        .is_err()
    );
    let candidate = app.list_resumable_digest_runs(10)?.remove(0);
    assert!(candidate.can_resume && !candidate.locked);

    let lock_path = app.vault().resolve_relative(
        PathBuf::from(".nemo/digests/runs")
            .join(&candidate.session_id)
            .join(format!("run-{}", candidate.run_id))
            .join(".active.lock"),
    )?;
    let held = std::fs::OpenOptions::new().read(true).write(true).open(lock_path)?;
    assert!(nemo_fs::lock::try_lock_file(&held)?);

    let busy = app.list_resumable_digest_runs(10)?.remove(0);
    assert!(busy.locked && !busy.can_resume && !busy.abandonable);
    let reason = busy.unavailable_reason.ok_or("raison attendue")?;
    assert!(reason.contains("en cours dans une autre commande"), "{reason}");
    assert!(reason.contains("`nemo jobs list`"), "{reason}");
    assert!(!reason.contains("conflit"), "{reason}");

    let recovery = PipelineCoverageDigestProvider::new(None);
    let error = app
        .resume_digest_run(&candidate.run_reference, digest_route(&profile, &recovery))
        .err()
        .ok_or("la reprise d'un run tenu doit être refusée")?
        .to_string();
    assert!(error.contains("en cours dans une autre commande"), "{error}");
    assert!(!error.contains("conflit : ce run digest"), "{error}");
    Ok(())
}
