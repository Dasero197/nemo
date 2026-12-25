//! Tests du magasin d'opérations IA.
use std::fs;

use serde_json::Value;
use uuid::Uuid;

use super::*;
use nemo_vault::Vault;
use serde_json::json;

fn vault(directory: &std::path::Path) -> Result<Vault, Box<dyn std::error::Error>> {
    Ok(Vault::initialize(directory.join("vault"), "UTC")?)
}

#[test]
fn execution_call_identity_is_stable_across_store_reopen_and_tracks_request_changes()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let identity = AiOperationIdentity {
        run_id: Uuid::now_v7().to_string(),
        operation_type: "planning-test".to_owned(),
        stage: "map".to_owned(),
        unit_id: "map-000001".to_owned(),
        input_fingerprint: "input-sha256-a".to_owned(),
        semantic_version: "v1".to_owned(),
        request_fingerprint: "request-sha256-a".to_owned(),
    };

    let first_store = AiOperationStore::open(&vault);
    let first =
        first_store.create_execution_call(identity.clone(), Some("profile-a"), Some("model-a"))?;
    assert_eq!(first.execution_identity.as_ref(), Some(&identity));
    assert_eq!(first.run_id.as_deref(), Some(identity.run_id.as_str()));

    let reopened_store = AiOperationStore::open(&vault);
    let reopened = reopened_store.create_execution_call(
        identity.clone(),
        Some("profile-a"),
        Some("model-a"),
    )?;
    assert_eq!(reopened.operation_id, first.operation_id);
    assert_eq!(reopened.created_at, first.created_at);

    let changed_identity =
        AiOperationIdentity { request_fingerprint: "request-sha256-b".to_owned(), ..identity };
    let changed = reopened_store.create_execution_call(
        changed_identity.clone(),
        Some("profile-a"),
        Some("model-a"),
    )?;
    assert_ne!(changed.operation_id, first.operation_id);
    assert_eq!(changed.execution_identity.as_ref(), Some(&changed_identity));
    assert_eq!(reopened_store.list()?.len(), 2);
    Ok(())
}

#[test]
fn schema_v3_operation_manifest_migrates_with_empty_execution_identity()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let store = AiOperationStore::open(&vault);
    let created = store.create("legacy", None, None, None)?;
    let path = store.record_path(&created.operation_id);
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path)?)?;
    manifest["schema_version"] = serde_json::json!(3);
    manifest.as_object_mut().ok_or("manifest object missing")?.remove("execution_identity");
    fs::write(&path, serde_json::to_vec_pretty(&manifest)?)?;

    let migrated = store.inspect(&created.operation_id)?;
    assert_eq!(migrated.record.schema_version, AI_OPERATION_SCHEMA_VERSION);
    assert!(migrated.record.execution_identity.is_none());
    let persisted: Value = serde_json::from_slice(&fs::read(&path)?)?;
    assert_eq!(persisted["schema_version"], AI_OPERATION_SCHEMA_VERSION);
    assert!(persisted.get("execution_identity").is_none());
    Ok(())
}

#[test]
fn raw_response_and_versioned_corrections_are_preserved_after_validation_failure()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let mut store = AiOperationStore::open(&vault);
    let created =
        store.create("digest", Some("run-1"), Some("gemini-main"), Some("gemini-test"))?;

    store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
    store.mark_state(&created.operation_id, AiOperationState::Generating)?;
    store.start_attempt(&created.operation_id, Some("gemini-main"), Some("gemini-test"))?;
    store.persist_raw_response(
        &created.operation_id,
        br#"{"title":"Digest","items":[]}"#,
        Some("gemini-main"),
        Some("gemini-test"),
    )?;
    store.persist_parsed(&created.operation_id, &json!({"title":"Digest","items":[]}))?;
    store.mark_state(&created.operation_id, AiOperationState::Validating)?;
    store.record_error(
        &created.operation_id,
        AiOperationState::ValidationFailed,
        AiOperationError {
            step: "validation".to_owned(),
            kind: "invalid_item".to_owned(),
            message: "champ items invalide".to_owned(),
            fields: vec!["items".to_owned()],
        },
    )?;
    store.correct(
        &created.operation_id,
        &json!({"title":"Digest corrigé","items":[{"title":"Élément"}]}),
    )?;
    store.correct(
        &created.operation_id,
        &json!({"title":"Digest final","items":[{"title":"Élément"}]}),
    )?;

    let inspected = store.inspect(&created.operation_id)?;
    assert_eq!(inspected.record.state, AiOperationState::RepairPending);
    assert_eq!(
        inspected.correction.as_ref().and_then(|value| value["title"].as_str()),
        Some("Digest final")
    );
    assert_eq!(inspected.record.correction_paths.len(), 2);
    assert_eq!(inspected.correction_history.len(), 2);
    assert_eq!(inspected.correction_history[0].version, 1);
    assert_eq!(inspected.correction_history[1].version, 2);
    assert!(inspected.record.correction_paths.iter().all(|path| vault.root().join(path).is_file()));
    assert!(
        vault
            .root()
            .join("operations")
            .join(&created.operation_id)
            .join("attempt-1")
            .join("raw-response.json")
            .is_file()
    );
    Ok(())
}

#[test]
fn operation_rejects_skipped_states_without_mutating_the_record()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let mut store = AiOperationStore::open(&vault);
    let created = store.create("digest", None, None, None)?;

    assert!(store.mark_state(&created.operation_id, AiOperationState::Completed).is_err());
    assert!(
        store
            .persist_raw_response(&created.operation_id, br#"{"title":"Digest"}"#, None, None,)
            .is_err()
    );
    let inspected = store.inspect(&created.operation_id)?;
    assert_eq!(inspected.record.state, AiOperationState::Created);
    assert!(inspected.record.attempts.is_empty());
    assert!(inspected.raw_response.is_none());

    Ok(())
}

#[test]
fn failed_provider_attempt_is_retained_without_a_raw_response()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let mut store = AiOperationStore::open(&vault);
    let created = store.create("questions", None, Some("ollama"), Some("qwen"))?;
    store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
    store.mark_state(&created.operation_id, AiOperationState::Generating)?;
    store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
    store.record_error(
        &created.operation_id,
        AiOperationState::Failed,
        AiOperationError {
            step: "generation".to_owned(),
            kind: "provider_error".to_owned(),
            message: "provider indisponible".to_owned(),
            fields: Vec::new(),
        },
    )?;

    let inspected = store.inspect(&created.operation_id)?;
    let attempt = inspected.record.attempts.first().ok_or("provider attempt was not retained")?;
    assert_eq!(attempt.number, 1);
    assert!(attempt.completed_at.is_some());
    assert_eq!(attempt.error.as_ref().map(|error| error.kind.as_str()), Some("provider_error"));
    assert!(attempt.raw_response_path.is_none());
    assert!(inspected.raw_response.is_none());

    Ok(())
}

#[test]
fn operation_lists_and_inspection_keep_provider_metadata_without_secrets()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = Vault::initialize(temp.path().join("vault"), "UTC")?;
    let store = AiOperationStore::open(&vault);
    let created = store.create("questions", None, Some("ollama"), Some("qwen"))?;
    let listed = store.list()?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].operation_id, created.operation_id);
    assert_eq!(listed[0].provider.as_deref(), Some("ollama"));
    assert_eq!(listed[0].model.as_deref(), Some("qwen"));
    let inspected = store.inspect(&created.operation_id)?;
    assert_eq!(inspected.record.provider.as_deref(), Some("ollama"));
    assert_eq!(inspected.record.model.as_deref(), Some("qwen"));
    let manifest =
        std::fs::read_to_string(store.operation_dir(&created.operation_id).join("operation.json"))?;
    let lowered = manifest.to_lowercase();
    for forbidden in ["api_key", "secret", "bearer", "authorization", "password"] {
        assert!(!lowered.contains(forbidden), "operation.json mentions {forbidden}");
    }
    Ok(())
}

#[test]
fn intermediate_artifacts_are_kept_per_attempt_and_returned_by_inspection()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let mut store = AiOperationStore::open(&vault);
    let created =
        store.create("digest_map:map-000001", Some("run-1"), Some("ollama"), Some("qwen"))?;

    store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
    store.mark_state(&created.operation_id, AiOperationState::Generating)?;
    store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
    let first_request =
        json!({"prompt_version": "digest-map-fragment-v2", "max_output_tokens": 2048});
    store.persist_intermediate_json(&created.operation_id, "request", &first_request)?;
    store.persist_raw_response(
        &created.operation_id,
        br#"{"output_text":"{\"items\":[]}"}"#,
        Some("ollama"),
        Some("qwen"),
    )?;
    store.mark_state(&created.operation_id, AiOperationState::Parsing)?;
    store.record_error(
        &created.operation_id,
        AiOperationState::ValidationFailed,
        AiOperationError {
            step: "validation".to_owned(),
            kind: "invalid_response".to_owned(),
            message: "fragment invalide".to_owned(),
            fields: Vec::new(),
        },
    )?;
    store.mark_state(&created.operation_id, AiOperationState::RetryPending)?;
    store.mark_state(&created.operation_id, AiOperationState::Generating)?;
    store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
    let second_request =
        json!({"prompt_version": "digest-map-fragment-v2", "max_output_tokens": 4096});
    store.persist_intermediate_json(&created.operation_id, "request", &second_request)?;

    let inspected = store.inspect(&created.operation_id)?;
    assert_eq!(inspected.intermediate_results.len(), 2);
    assert_eq!(inspected.intermediate_results[0].attempt, 1);
    assert_eq!(inspected.intermediate_results[0].value, first_request);
    assert_eq!(inspected.intermediate_results[1].attempt, 2);
    assert_eq!(inspected.intermediate_results[1].value, second_request);
    assert!(inspected.record.attempts.iter().all(|attempt| {
        attempt.intermediate_paths.len() == 1
            && attempt.intermediate_paths[0].ends_with("/request.json")
    }));
    assert!(
        store.persist_intermediate_json(&created.operation_id, "../outside", &json!({})).is_err()
    );
    Ok(())
}

#[test]
fn parsed_and_validated_results_are_preserved_for_each_local_evaluation()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let mut store = AiOperationStore::open(&vault);
    let created = store.create("questions", Some("run-1"), Some("ollama"), Some("qwen"))?;
    store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
    store.mark_state(&created.operation_id, AiOperationState::Generating)?;
    store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
    store.persist_raw_response(
        &created.operation_id,
        br#"{"output_text":"{\"questions\":[]}"}"#,
        Some("ollama"),
        Some("qwen"),
    )?;
    store.mark_state(&created.operation_id, AiOperationState::Parsing)?;
    store.persist_parsed(&created.operation_id, &json!({"questions": ["first"]}))?;
    store.mark_state(&created.operation_id, AiOperationState::Validating)?;
    store.record_error(
        &created.operation_id,
        AiOperationState::ValidationFailed,
        AiOperationError {
            step: "first_validation".to_owned(),
            kind: "validation_error".to_owned(),
            message: "échec simulé".to_owned(),
            fields: vec!["questions".to_owned()],
        },
    )?;
    store.correct(&created.operation_id, &json!({"questions": ["second"]}))?;
    store.prepare_local_retry(&created.operation_id)?;
    store.mark_state(&created.operation_id, AiOperationState::Parsing)?;
    store.persist_parsed(&created.operation_id, &json!({"questions": ["second"]}))?;
    store.mark_state(&created.operation_id, AiOperationState::Validating)?;
    store.persist_validated(&created.operation_id, &json!({"questions": ["second-valid"]}))?;
    store.mark_state(&created.operation_id, AiOperationState::Completed)?;

    let inspected = store.inspect(&created.operation_id)?;
    assert_eq!(inspected.record.evaluations.len(), 2);
    assert_eq!(inspected.evaluation_results.len(), 2);
    let first_evaluation =
        inspected.evaluation_results.first().ok_or("première évaluation locale absente")?;
    let first_parsed = first_evaluation
        .parsed_result
        .as_ref()
        .ok_or("résultat parsé de la première évaluation absent")?;
    assert_eq!(first_parsed["questions"][0], "first");
    assert!(first_evaluation.validated_result.is_none());
    let first_error = first_evaluation
        .evaluation
        .error
        .as_ref()
        .ok_or("erreur de validation de la première évaluation absente")?;
    assert_eq!(first_error.kind, "validation_error");
    let second_evaluation =
        inspected.evaluation_results.get(1).ok_or("seconde évaluation locale absente")?;
    let second_parsed = second_evaluation
        .parsed_result
        .as_ref()
        .ok_or("résultat parsé de la seconde évaluation absent")?;
    assert_eq!(second_parsed["questions"][0], "second");
    let second_validated = second_evaluation
        .validated_result
        .as_ref()
        .ok_or("résultat validé de la seconde évaluation absent")?;
    assert_eq!(second_validated["questions"][0], "second-valid");
    assert_eq!(inspected.record.attempts.len(), 1);
    Ok(())
}

#[test]
fn validation_failure_before_parsing_is_kept_in_a_local_evaluation()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let mut store = AiOperationStore::open(&vault);
    let created = store.create("questions", None, Some("ollama"), Some("qwen"))?;
    store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
    store.mark_state(&created.operation_id, AiOperationState::Generating)?;
    store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
    store.persist_raw_response(
        &created.operation_id,
        br#"{"output_text":"not-json"}"#,
        Some("ollama"),
        Some("qwen"),
    )?;
    store.mark_state(&created.operation_id, AiOperationState::Parsing)?;
    store.record_error(
        &created.operation_id,
        AiOperationState::ValidationFailed,
        AiOperationError {
            step: "provider_response_validation".to_owned(),
            kind: "invalid_response".to_owned(),
            message: "réponse fournisseur rejetée avant parsing".to_owned(),
            fields: Vec::new(),
        },
    )?;

    let inspected = store.inspect(&created.operation_id)?;
    assert_eq!(inspected.record.attempts.len(), 1);
    assert!(inspected.record.attempts[0].error.is_none());
    assert_eq!(inspected.record.evaluations.len(), 1);
    assert!(inspected.record.evaluations[0].parsed_result_path.is_none());
    assert_eq!(
        inspected.record.evaluations[0].error.as_ref().map(|error| error.kind.as_str()),
        Some("invalid_response")
    );
    assert!(inspected.record.evaluations[0].completed_at.is_some());
    Ok(())
}

#[test]
fn local_retry_normalizes_interrupted_states_without_starting_provider_attempts()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let mut store = AiOperationStore::open(&vault);
    let created = store.create("topics", None, Some("ollama"), Some("qwen"))?;
    store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
    store.mark_state(&created.operation_id, AiOperationState::Generating)?;
    store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
    store.persist_raw_response(
        &created.operation_id,
        br#"{"output_text":"{}"}"#,
        Some("ollama"),
        Some("qwen"),
    )?;
    store.mark_state(&created.operation_id, AiOperationState::Parsing)?;

    let retried = store.prepare_local_retry(&created.operation_id)?;
    assert_eq!(retried.state, AiOperationState::RetryPending);
    assert_eq!(retried.attempts.len(), 1);
    assert!(retried.attempts[0].completed_at.is_some());
    assert!(retried.attempts[0].error.is_none());
    Ok(())
}

#[test]
fn local_retry_normalizes_parsing_and_validating_states() -> Result<(), Box<dyn std::error::Error>>
{
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let mut store = AiOperationStore::open(&vault);

    for target_state in [AiOperationState::Parsing, AiOperationState::Validating] {
        let created = store.create("questions", None, Some("ollama"), Some("qwen"))?;
        store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
        store.mark_state(&created.operation_id, AiOperationState::Generating)?;
        store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
        store.persist_raw_response(
            &created.operation_id,
            br#"{"output_text":"{}"}"#,
            Some("ollama"),
            Some("qwen"),
        )?;
        store.mark_state(&created.operation_id, AiOperationState::Parsing)?;
        if target_state == AiOperationState::Validating {
            store.persist_parsed(&created.operation_id, &json!({"questions": []}))?;
            store.mark_state(&created.operation_id, AiOperationState::Validating)?;
        }

        let recovered = store.prepare_local_retry(&created.operation_id)?;
        assert_eq!(recovered.state, AiOperationState::RetryPending);
        assert_eq!(recovered.attempts.len(), 1);
        assert!(recovered.attempts[0].error.is_none());
        let evaluation =
            recovered.evaluations.first().ok_or("évaluation locale interrompue absente")?;
        assert!(evaluation.completed_at.is_some());
        assert_eq!(evaluation.error.as_ref().map(|error| error.kind.as_str()), Some("interrupted"));
    }

    Ok(())
}

#[test]
fn local_evaluation_keeps_the_attempt_that_produced_the_response()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let mut store = AiOperationStore::open(&vault);
    let created = store.create("questions", Some("run-1"), Some("ollama"), Some("qwen"))?;
    store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
    store.mark_state(&created.operation_id, AiOperationState::Generating)?;
    store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
    store.persist_raw_response(
        &created.operation_id,
        br#"{"output_text":"{\"questions\":[]}"}"#,
        Some("ollama"),
        Some("qwen"),
    )?;

    store.mark_state(&created.operation_id, AiOperationState::RetryPending)?;
    store.mark_state(&created.operation_id, AiOperationState::Generating)?;
    store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
    store.record_error(
        &created.operation_id,
        AiOperationState::Failed,
        AiOperationError {
            step: "provider_call".to_owned(),
            kind: "provider_error".to_owned(),
            message: "échec simulé de la seconde tentative".to_owned(),
            fields: Vec::new(),
        },
    )?;

    let inspected = store.inspect(&created.operation_id)?;
    assert_eq!(inspected.record.response_attempt().map(|attempt| attempt.number), Some(1));
    assert_eq!(inspected.record.request_attempt().map(|attempt| attempt.number), Some(1));
    store.prepare_local_retry(&created.operation_id)?;
    store.mark_state(&created.operation_id, AiOperationState::Parsing)?;
    store.persist_parsed(&created.operation_id, &json!({"questions": []}))?;
    let inspected = store.inspect(&created.operation_id)?;
    assert_eq!(
        inspected.record.evaluations.last().and_then(|evaluation| evaluation.source_attempt),
        Some(1)
    );
    assert_eq!(inspected.record.attempts.len(), 2);
    assert!(inspected.record.attempts[1].error.is_some());
    Ok(())
}

#[test]
fn local_retry_recovers_latest_attempt_not_the_previous_raw_response()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let mut store = AiOperationStore::open(&vault);
    let created =
        store.create("digest_single_shot", Some("run-1"), Some("ollama"), Some("qwen"))?;
    store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
    store.mark_state(&created.operation_id, AiOperationState::Generating)?;
    store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
    store.persist_raw_response(
        &created.operation_id,
        br#"{"output_text":"old"}"#,
        Some("ollama"),
        Some("qwen"),
    )?;
    store.mark_state(&created.operation_id, AiOperationState::RetryPending)?;
    store.mark_state(&created.operation_id, AiOperationState::Generating)?;
    store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;

    let latest_dir = store.operation_dir(&created.operation_id).join("attempt-2");
    fs::create_dir_all(&latest_dir)?;
    let latest_path = latest_dir.join("raw-response.json");
    fs::write(&latest_path, br#"{"output_text":"new"}"#)?;

    let recovered = store.prepare_local_retry(&created.operation_id)?;
    assert_eq!(recovered.state, AiOperationState::RetryPending);
    assert_eq!(recovered.attempts.len(), 2);
    assert!(recovered.attempts[1].completed_at.is_some());
    assert_eq!(
        recovered.raw_response_path.as_deref(),
        Some(latest_path.strip_prefix(vault.root())?.to_string_lossy().replace('\\', "/").as_str())
    );
    let inspected = store.inspect(&created.operation_id)?;
    let raw_response = inspected.raw_response.as_ref().ok_or("réponse brute récupérée absente")?;
    assert_eq!(raw_response["output_text"], "new");
    Ok(())
}

#[test]
fn local_retry_closes_interrupted_evaluation_without_corrupting_provider_attempt()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let mut store = AiOperationStore::open(&vault);
    let created = store.create("questions", None, Some("ollama"), Some("qwen"))?;
    store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
    store.mark_state(&created.operation_id, AiOperationState::Generating)?;
    store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
    store.persist_raw_response(
        &created.operation_id,
        br#"{"output_text":"{}"}"#,
        Some("ollama"),
        Some("qwen"),
    )?;
    store.mark_state(&created.operation_id, AiOperationState::Parsing)?;
    store.persist_parsed(&created.operation_id, &json!({"questions": []}))?;
    store.mark_state(&created.operation_id, AiOperationState::Validating)?;

    // Simule une fermeture brutale après la dernière transition durable.
    let mut interrupted = store.load(&created.operation_id)?;
    interrupted.state = AiOperationState::Interrupted;
    store.write_json(&store.record_path(&created.operation_id), &interrupted)?;

    let retried = store.prepare_local_retry(&created.operation_id)?;
    assert_eq!(retried.state, AiOperationState::RetryPending);
    assert!(retried.attempts[0].error.is_none());
    assert_eq!(retried.evaluations.len(), 1);
    let interruption = retried
        .evaluations
        .first()
        .and_then(|evaluation| evaluation.error.as_ref())
        .ok_or("erreur d'interruption de l'évaluation absente")?;
    assert_eq!(interruption.kind, "interrupted");
    assert!(retried.evaluations[0].completed_at.is_some());
    Ok(())
}

#[test]
fn local_retry_recovers_a_raw_response_written_before_manifest_update()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let mut store = AiOperationStore::open(&vault);
    let created = store.create("topics", None, Some("ollama"), Some("qwen"))?;
    store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
    store.mark_state(&created.operation_id, AiOperationState::Generating)?;
    store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;

    let attempt_dir = store.operation_dir(&created.operation_id).join("attempt-1");
    fs::create_dir_all(&attempt_dir)?;
    let raw_path = attempt_dir.join("raw-response.json");
    fs::write(&raw_path, br#"{"output_text":"{\"topics\":[]}"}"#)?;

    let recovered = store.prepare_local_retry(&created.operation_id)?;
    assert_eq!(recovered.state, AiOperationState::RetryPending);
    assert_eq!(recovered.attempts.len(), 1);
    assert!(recovered.attempts[0].completed_at.is_some());
    assert_eq!(
        recovered.raw_response_path.as_deref(),
        Some(raw_path.strip_prefix(vault.root())?.to_string_lossy().replace('\\', "/").as_str())
    );
    let inspected = store.inspect(&created.operation_id)?;
    let raw_response = inspected.raw_response.as_ref().ok_or("réponse brute récupérée absente")?;
    assert_eq!(raw_response["output_text"], "{\"topics\":[]}");
    Ok(())
}

#[test]
fn raw_response_is_bounded_and_persisted_atomically() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let mut store = AiOperationStore::open(&vault);
    let created = store.create("questions", None, None, None)?;
    store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
    store.mark_state(&created.operation_id, AiOperationState::Generating)?;
    store.start_attempt(&created.operation_id, None, None)?;
    let raw_path =
        store.operation_dir(&created.operation_id).join("attempt-1").join("raw-response.json");
    let oversized = vec![b'x'; usize::try_from(MAX_RAW_RESPONSE_BYTES).unwrap_or(0) + 1];
    assert!(store.persist_raw_response(&created.operation_id, &oversized, None, None).is_err());
    assert!(store.persist_raw_response(&created.operation_id, b"not-json", None, None).is_err());
    assert!(!raw_path.exists());
    store.persist_raw_response(&created.operation_id, br#"{"a":1}"#, None, None)?;
    assert!(raw_path.is_file());
    assert_eq!(fs::read(&raw_path)?, br#"{"a":1}"#);
    Ok(())
}

#[test]
fn post_validation_failure_is_not_attached_to_a_provider_attempt()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let mut store = AiOperationStore::open(&vault);
    let created = store.create("questions", None, Some("ollama"), Some("qwen"))?;
    store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
    store.mark_state(&created.operation_id, AiOperationState::Generating)?;
    store.start_attempt(&created.operation_id, Some("ollama"), Some("qwen"))?;
    store.persist_raw_response(
        &created.operation_id,
        br#"{"output_text":"{\"questions\":[]}"}"#,
        Some("ollama"),
        Some("qwen"),
    )?;
    store.mark_state(&created.operation_id, AiOperationState::Parsing)?;
    store.persist_parsed(&created.operation_id, &json!({"questions": []}))?;
    store.mark_state(&created.operation_id, AiOperationState::Validating)?;
    store.persist_validated(&created.operation_id, &json!({"questions": []}))?;
    store.record_error(
        &created.operation_id,
        AiOperationState::Failed,
        AiOperationError {
            step: "publish_questions".to_owned(),
            kind: "persistence_error".to_owned(),
            message: "échec simulé de publication".to_owned(),
            fields: Vec::new(),
        },
    )?;

    let inspected = store.inspect(&created.operation_id)?;
    assert!(inspected.record.attempts[0].error.is_none());
    assert_eq!(
        inspected.record.evaluations[0].error.as_ref().map(|error| error.step.as_str()),
        Some("publish_questions")
    );
    assert!(inspected.record.evaluations[0].completed_at.is_some());
    assert!(inspected.record.evaluations[0].validated_result_path.is_some());
    Ok(())
}

#[test]
fn legacy_operation_records_are_migrated_when_loaded() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let store = AiOperationStore::open(&vault);
    let created = store.create("questions", None, None, None)?;
    let record_path = store.record_path(&created.operation_id);
    let mut legacy: Value = serde_json::from_slice(&fs::read(&record_path)?)?;
    let object = legacy.as_object_mut().ok_or("operation record was not an object")?;
    object.remove("schema_version");
    object.remove("correction_paths");

    // Un ancien manifeste ne contenait qu'un pointeur vers sa correction.
    // Reconstituer aussi l'artefact historique : inspect() doit continuer à
    // refuser les références pendantes au lieu de les masquer pendant la migration.
    let legacy_correction_path =
        store.operation_dir(&created.operation_id).join("correction-v000001.json");
    let legacy_correction_relative =
        legacy_correction_path.strip_prefix(vault.root())?.to_string_lossy().replace('\\', "/");
    store.write_json_immutable(
        &legacy_correction_path,
        &serde_json::json!({"questions": [{"prompt": "Correction historique"}]}),
    )?;
    object.insert("correction_path".to_owned(), Value::String(legacy_correction_relative.clone()));
    fs::write(&record_path, serde_json::to_vec_pretty(&legacy)?)?;

    let inspected = store.inspect(&created.operation_id)?;
    let migrated = inspected.record;
    assert_eq!(migrated.schema_version, AI_OPERATION_SCHEMA_VERSION);
    assert_eq!(
        migrated.correction_paths.as_slice(),
        std::slice::from_ref(&legacy_correction_relative)
    );
    assert_eq!(
        inspected.correction.as_ref(),
        Some(&serde_json::json!({"questions": [{"prompt": "Correction historique"}]})),
    );
    assert_eq!(inspected.correction_history.len(), 1);
    assert_eq!(inspected.correction_history[0].path, legacy_correction_relative);
    let persisted: Value = serde_json::from_slice(&fs::read(record_path)?)?;
    assert_eq!(persisted["schema_version"], AI_OPERATION_SCHEMA_VERSION);

    Ok(())
}

#[test]
fn schema_v2_current_results_are_migrated_into_evaluation_history()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let mut store = AiOperationStore::open(&vault);
    let created = store.create("questions", None, None, None)?;
    store.mark_state(&created.operation_id, AiOperationState::Preparing)?;
    store.mark_state(&created.operation_id, AiOperationState::Generating)?;
    store.start_attempt(&created.operation_id, None, None)?;
    store.persist_raw_response(&created.operation_id, br#"{}"#, None, None)?;
    store.mark_state(&created.operation_id, AiOperationState::Parsing)?;
    store.persist_parsed(&created.operation_id, &json!({"parsed": true}))?;
    store.mark_state(&created.operation_id, AiOperationState::Validating)?;
    store.persist_validated(&created.operation_id, &json!({"valid": true}))?;
    store.mark_state(&created.operation_id, AiOperationState::Completed)?;

    let record_path = store.record_path(&created.operation_id);
    let mut manifest: Value = serde_json::from_slice(&fs::read(&record_path)?)?;
    manifest["schema_version"] = json!(2);
    manifest.as_object_mut().ok_or("manifest is not an object")?.remove("evaluations");
    fs::write(&record_path, serde_json::to_vec_pretty(&manifest)?)?;

    let inspected = store.inspect(&created.operation_id)?;
    assert_eq!(inspected.record.schema_version, AI_OPERATION_SCHEMA_VERSION);
    assert_eq!(inspected.record.evaluations.len(), 1);
    assert_eq!(inspected.evaluation_results.len(), 1);
    let evaluation_result =
        inspected.evaluation_results.first().ok_or("résultats d'évaluation migrés absents")?;
    let parsed_result =
        evaluation_result.parsed_result.as_ref().ok_or("résultat parsé migré absent")?;
    let validated_result =
        evaluation_result.validated_result.as_ref().ok_or("résultat validé migré absent")?;
    assert_eq!(parsed_result["parsed"], true);
    assert_eq!(validated_result["valid"], true);
    Ok(())
}

#[test]
fn list_reports_corrupt_operation_records_instead_of_skipping_them()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let store = AiOperationStore::open(&vault);
    let created = store.create("questions", None, None, None)?;
    fs::write(store.record_path(&created.operation_id), b"{")?;

    assert!(store.list().is_err());
    Ok(())
}

#[test]
fn operation_ids_cannot_escape_the_operations_directory() -> Result<(), Box<dyn std::error::Error>>
{
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let store = AiOperationStore::open(&vault);

    assert!(store.inspect("../outside").is_err());
    assert!(store.inspect("/tmp/outside").is_err());
    assert!(store.inspect("not-an-operation-id").is_err());
    Ok(())
}

#[test]
fn inspection_rejects_artifact_paths_outside_the_vault() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let store = AiOperationStore::open(&vault);
    let created = store.create("questions", None, None, None)?;
    let record_path = store.record_path(&created.operation_id);
    let mut record: Value = serde_json::from_slice(&fs::read(&record_path)?)?;
    record["raw_response_path"] = Value::String("../../outside.json".to_owned());
    fs::write(&record_path, serde_json::to_vec_pretty(&record)?)?;

    assert!(store.inspect(&created.operation_id).is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn inspection_rejects_symlinked_artifact_files() -> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let store = AiOperationStore::open(&vault);
    let created = store.create("questions", None, None, None)?;
    let operation_dir = store.operation_dir(&created.operation_id);
    let target = temp.path().join("outside.json");
    fs::write(&target, br#"{"secret":"outside"}"#)?;
    let link = operation_dir.join("outside-link.json");
    symlink(&target, &link)?;

    let record_path = store.record_path(&created.operation_id);
    let mut record: Value = serde_json::from_slice(&fs::read(&record_path)?)?;
    record["raw_response_path"] =
        Value::String(format!("operations/{}/outside-link.json", created.operation_id));
    fs::write(&record_path, serde_json::to_vec_pretty(&record)?)?;

    assert!(store.inspect(&created.operation_id).is_err());
    Ok(())
}

#[test]
fn list_ignores_legacy_checkpoint_only_directories_but_not_corrupt_operations()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let legacy_id = Uuid::now_v7().to_string();
    let legacy_checkpoint_dir =
        vault.root().join("operations").join(&legacy_id).join("checkpoints").join("one_shot");
    fs::create_dir_all(&legacy_checkpoint_dir)?;
    fs::write(legacy_checkpoint_dir.join("legacy.json"), b"{}")?;

    let store = AiOperationStore::open(&vault);
    assert!(store.list()?.is_empty());

    let corrupt_id = Uuid::now_v7().to_string();
    fs::create_dir_all(vault.root().join("operations").join(corrupt_id))?;
    assert!(store.list().is_err());
    Ok(())
}

#[test]
fn the_staging_of_an_execution_call_is_a_swept_group_and_leaves_nothing_behind()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let vault = vault(temp.path())?;
    let identity = AiOperationIdentity {
        run_id: Uuid::now_v7().to_string(),
        operation_type: "planning-test".to_owned(),
        stage: "map".to_owned(),
        unit_id: "map-000001".to_owned(),
        input_fingerprint: "input-sha256-a".to_owned(),
        semantic_version: "v1".to_owned(),
        request_fingerprint: "request-sha256-a".to_owned(),
    };
    let record = AiOperationStore::open(&vault).create_execution_call(identity, None, None)?;
    assert!(vault.root().join("operations").join(&record.operation_id).is_dir());
    let staging = vault.root().join("ai/operation-staging");
    assert_eq!(fs::read_dir(&staging)?.count(), 0, "le groupe de staging est retiré");

    // Un appel tué avant sa publication laisse un groupe sans propriétaire : le balayage du
    // vault le retire, un groupe tenu par un processus vivant reste.
    let dead = staging.join("0198-dead");
    fs::create_dir_all(dead.join("operation"))?;
    fs::write(dead.join("lock"), b"")?;
    fs::write(dead.join("operation/operation.json"), b"{}")?;
    let live = nemo_fs::scratch::ScratchGroup::create(&staging)?;
    assert_eq!(vault.sweep_crash_leftovers().removed, 1);
    assert!(!dead.exists() && live.path().exists());
    Ok(())
}
