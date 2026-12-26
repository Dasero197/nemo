//! Tests du catalogue de consommation IA.
use super::*;

fn attempt(profile: &str, model: &str, status: &str, cost: Option<f64>) -> AiUsageEvent {
    AiUsageEvent {
        occurred_at: Utc::now(),
        operation_id: Some("op".to_owned()),
        operation_type: "digest".to_owned(),
        capability: "text_generation".to_owned(),
        provider_profile_id: profile.to_owned(),
        provider_kind: "gemini".to_owned(),
        model: model.to_owned(),
        status: status.to_owned(),
        estimated_input_tokens: 100,
        reported_input_tokens: Some(90),
        reported_output_tokens: Some(10),
        reported_total_tokens: Some(100),
        duration_ms: 5,
        retry_count: 0,
        record_kind: AiUsageRecordKind::HttpAttempt,
        stage: Some("map".to_owned()),
        unit_id: Some("map-1".to_owned()),
        attempt_number: Some(1),
        failure_code: (status != "succeeded").then(|| "HTTP 503".to_owned()),
        quota_wait_ms: 7,
        finish_reason: None,
        cost,
        currency: cost.map(|_| "EUR".to_owned()),
        pricing_version: cost.map(|_| "2026-12".to_owned()),
        reserved_output_tokens: None,
        input_audio_bytes: None,
        input_audio_ms: None,
    }
}

#[test]
fn usage_is_filtered_grouped_and_costed_only_when_priced() -> Result<(), AiStorageError> {
    let store = AiUsageStore::open_in_memory()?;
    store.record(&attempt("gemini", "flash", "failed", None))?;
    store.record(&attempt("gemini", "flash", "succeeded", Some(0.25)))?;
    store.record(&attempt("local", "llama", "succeeded", None))?;

    let all = store.summary(&AiUsageQuery::default())?;
    assert_eq!(all.request_count, 3);
    assert_eq!(all.failed_count, 1);
    assert_eq!(all.quota_wait_ms, 21);
    assert_eq!(all.uncosted_count, 2);
    assert_eq!(all.cost_by_currency.get("EUR"), Some(&0.25));

    let by_profile = store.aggregate(&AiUsageQuery::default(), AiUsageGrouping::ProviderProfile)?;
    assert_eq!(by_profile.len(), 2);
    assert_eq!(by_profile[0].key, "gemini");
    assert_eq!(by_profile[0].summary.request_count, 2);

    let flash = store
        .list(&AiUsageQuery { model: Some("flash".to_owned()), ..AiUsageQuery::default() }, 10)?;
    assert_eq!(flash.len(), 2);
    assert!(flash.iter().all(|event| event.record_kind == AiUsageRecordKind::HttpAttempt));
    Ok(())
}

#[test]
fn saturated_token_counts_do_not_make_the_whole_usage_unreadable() -> Result<(), AiStorageError> {
    let store = AiUsageStore::open_in_memory()?;
    for _ in 0..2 {
        let mut event = attempt("gemini", "flash", "succeeded", None);
        event.estimated_input_tokens = u64::MAX;
        event.reported_input_tokens = Some(u64::MAX);
        event.duration_ms = u64::MAX;
        store.record(&event)?;
    }
    let all = store.summary(&AiUsageQuery::default())?;
    assert_eq!(all.request_count, 2);
    assert_eq!(all.estimated_input_tokens, i64::MAX as u64);
    assert_eq!(all.reported_input_tokens, i64::MAX as u64);
    let by_day = store.aggregate(&AiUsageQuery::default(), AiUsageGrouping::Day)?;
    assert_eq!(by_day.len(), 1);
    Ok(())
}

#[test]
fn legacy_catalogue_is_migrated_additively() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("usage.sqlite3");
    {
        let connection = Connection::open(&path)?;
        connection.execute_batch(
            "CREATE TABLE ai_usage_events (
                id INTEGER PRIMARY KEY, occurred_at TEXT NOT NULL, operation_id TEXT,
                operation_type TEXT NOT NULL, capability TEXT NOT NULL,
                provider_profile_id TEXT NOT NULL, provider_kind TEXT NOT NULL,
                model TEXT NOT NULL, status TEXT NOT NULL,
                estimated_input_tokens INTEGER NOT NULL, reported_input_tokens INTEGER,
                reported_output_tokens INTEGER, reported_total_tokens INTEGER,
                duration_ms INTEGER NOT NULL, retry_count INTEGER NOT NULL);
             INSERT INTO ai_usage_events VALUES (1, '2026-12-01T00:00:00+00:00', 'op', 'digest',
                'text_generation', 'gemini', 'gemini', 'flash', 'succeeded', 10, NULL, NULL, NULL, 1, 0);",
        )?;
    }
    let store = AiUsageStore::open(&path)?;
    let legacy = store.list(&AiUsageQuery::default(), 10)?;
    assert_eq!(legacy.len(), 1);
    assert_eq!(legacy[0].record_kind, AiUsageRecordKind::LogicalCall);
    store.record(&attempt("gemini", "flash", "succeeded", None))?;
    assert_eq!(store.summary(&AiUsageQuery::default())?.request_count, 2);
    Ok(())
}

#[test]
fn a_damaged_usage_catalog_is_explained_in_french_with_its_path()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("usage.sqlite3");
    std::fs::write(&path, "pas une base SQLite du tout, juste du texte".repeat(10))?;
    let error = AiUsageStore::open(&path).err().ok_or("catalogue illisible accepté")?;
    let message = error.to_string();
    assert!(message.contains("illisible ou endommagé"), "{message}");
    assert!(message.contains(&path.display().to_string()), "{message}");
    assert!(!message.contains("not a database"), "{message}");
    Ok(())
}

#[cfg(unix)]
#[test]
fn the_usage_database_and_its_wal_files_are_private() -> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("ai/usage.sqlite3");
    let _store = AiUsageStore::open(&path)?;
    for candidate in
        [path.clone(), path.with_extension("sqlite3-wal"), path.with_extension("sqlite3-shm")]
    {
        if candidate.exists() {
            let mode = std::fs::metadata(&candidate)?.permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{}", candidate.display());
        }
    }
    Ok(())
}
