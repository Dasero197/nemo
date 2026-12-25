//! Tests du gestionnaire runtime : quotas, cooldowns, réservations et multi-processus.
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use rusqlite::params;

use super::{
    CooldownMode, ManagedProvider, ProviderRuntimeManager, QuotaManagedProvider,
    ledger::{DAY_MS, Reservation, now_ms, try_reserve},
    providers::estimate_request_tokens,
    windows::{QuotaDay, WindowRecord, window_wait},
};
use crate::{
    AiCallObserver, AttemptReport, LlmError, LlmProvider, ProviderCapabilities,
    ProviderRuntimeConfig, ProviderTokenBudgetRatios, QuotaKind, QuotaWaitNotice, RetryPolicy,
    StructuredRequest, StructuredResponse, TokenUsage,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

struct ScriptedProvider {
    outcomes: Mutex<VecDeque<Result<StructuredResponse, LlmError>>>,
    calls: AtomicUsize,
    active: AtomicUsize,
    max_active: AtomicUsize,
}

impl ScriptedProvider {
    fn new(outcomes: impl IntoIterator<Item = Result<StructuredResponse, LlmError>>) -> Self {
        Self {
            outcomes: Mutex::new(outcomes.into_iter().collect()),
            calls: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
            max_active: AtomicUsize::new(0),
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::Relaxed)
    }
}

impl LlmProvider for ScriptedProvider {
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
        self.calls.fetch_add(1, Ordering::Relaxed);
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active.fetch_max(active, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(20));
        self.active.fetch_sub(1, Ordering::SeqCst);
        self.outcomes
            .lock()
            .map_err(|_| LlmError::Provider("test lock".to_owned()))?
            .pop_front()
            .unwrap_or_else(|| Err(LlmError::Transport("script exhausted".to_owned())))
    }
}

#[derive(Default)]
struct RecordingObserver {
    waits: Mutex<Vec<QuotaWaitNotice>>,
    attempts: Mutex<Vec<AttemptReport>>,
    cancel_on_wait: bool,
    cancelled: std::sync::atomic::AtomicBool,
}

impl AiCallObserver for RecordingObserver {
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
    fn quota_wait(&self, notice: &QuotaWaitNotice) {
        if let Ok(mut waits) = self.waits.lock() {
            waits.push(notice.clone());
        }
        if self.cancel_on_wait {
            self.cancelled.store(true, Ordering::SeqCst);
        }
    }
    fn attempt_finished(&self, report: &AttemptReport) {
        if let Ok(mut attempts) = self.attempts.lock() {
            attempts.push(report.clone());
        }
    }
}

fn request() -> StructuredRequest {
    StructuredRequest {
        model: "test-model".to_owned(),
        prompt_version: "test-v1".to_owned(),
        system_prompt: "instructions".to_owned(),
        user_prompt: "course text".to_owned(),
        response_schema: serde_json::json!({"type":"object"}),
        temperature: 0.1,
        max_output_tokens: 128,
    }
}

fn response() -> StructuredResponse {
    StructuredResponse {
        provider_id: "openai-compatible".to_owned(),
        provider_profile_id: None,
        model: "test-model".to_owned(),
        output_text: "{\"ok\":true}".to_owned(),
        raw_response: None,
        usage: Some(TokenUsage {
            input_tokens: Some(4),
            output_tokens: Some(3),
            total_tokens: Some(7),
            reasoning_tokens: None,
        }),
        finish_reason: None,
    }
}

fn reservation_count(
    manager: &ProviderRuntimeManager,
    key: &str,
) -> Result<i64, Box<dyn std::error::Error>> {
    let guard = manager.lock()?;
    let connection = guard.as_ref().ok_or("connexion absente")?;
    Ok(connection.query_row(
        "SELECT COUNT(*) FROM ai_runtime_reservations WHERE quota_key = ?1",
        params![key],
        |row| row.get(0),
    )?)
}

#[test]
fn estimates_prompt_schema_and_reserved_output_tokens() {
    let estimate = estimate_request_tokens(&request(), &ProviderTokenBudgetRatios::default());
    assert!(estimate >= 128);
    assert!(estimate < 512);
}

#[test]
fn runtime_tpm_estimation_uses_the_active_profile_token_ratio() {
    let request = request();
    let default_ratios = ProviderTokenBudgetRatios::default();
    let mut denser_ratio = default_ratios.clone();
    denser_ratio.tokens_per_byte_numerator =
        denser_ratio.tokens_per_byte_denominator.saturating_mul(2);
    denser_ratio.tokens_per_byte_denominator = default_ratios.tokens_per_byte_denominator;

    let default_estimate = estimate_request_tokens(&request, &default_ratios);
    let denser_estimate = estimate_request_tokens(&request, &denser_ratio);
    assert!(denser_estimate > default_estimate);
}

#[test]
fn rpm_window_waits_until_the_oldest_request_expires() {
    let now = 1_000_000;
    let records = [WindowRecord { started_at_ms: now - 30_000, tokens: 10 }];
    let wait = window_wait(&records, now, 60_000, Some(1), None, 1);
    assert_eq!(wait, Some(Duration::from_secs(30)));
}

#[test]
fn a_reservation_dated_in_the_future_never_waits_longer_than_the_window() {
    let now = 1_000_000;
    let records = [WindowRecord { started_at_ms: now + 3_600_000, tokens: 10 }];
    assert_eq!(window_wait(&records, now, 60_000, Some(1), None, 1), Some(Duration::from_secs(60)));
    assert_eq!(window_wait(&records, now, 60_000, None, Some(5), 1), Some(Duration::from_secs(60)));
}

#[test]
fn dates_left_by_a_clock_set_back_are_clamped_before_reserving() -> TestResult {
    let manager = ProviderRuntimeManager::new();
    let hour = 3_600_000;
    let mut guard = manager.lock()?;
    let connection = guard.as_mut().ok_or("connexion absente")?;
    let now = now_ms();
    connection.execute(
        "INSERT INTO ai_runtime_reservations(quota_key, started_at_ms, tokens, active, lease_expires_at_ms)
         VALUES ('fk', ?1, 1, 0, ?1)",
        params![now + hour],
    )?;
    connection.execute(
        "INSERT INTO ai_runtime_cooldowns(quota_key, until_ms, consecutive_failures)
         VALUES ('fk', ?1, 1)",
        params![now + 30 * DAY_MS],
    )?;
    let config = ProviderRuntimeConfig {
        max_requests_per_minute: Some(1),
        ..ProviderRuntimeConfig::default()
    };
    // Le cooldown absurde est ramené à 24 h au plus ; la réservation future à maintenant.
    let Reservation::Wait(_, wait) = try_reserve(connection, "fk", &config, 1, None)? else {
        return Err("le cooldown doit encore attendre".into());
    };
    assert!(wait <= Duration::from_secs(86_400), "{wait:?}");
    connection.execute("DELETE FROM ai_runtime_cooldowns", [])?;
    let Reservation::Wait(_, wait) = try_reserve(connection, "fk", &config, 1, None)? else {
        return Err("la limite par minute doit attendre".into());
    };
    assert!(wait <= Duration::from_secs(60), "{wait:?}");
    let latest: i64 = connection.query_row(
        "SELECT MAX(started_at_ms) FROM ai_runtime_reservations WHERE quota_key = 'fk'",
        [],
        |row| row.get(0),
    )?;
    assert!(latest <= now_ms());
    Ok(())
}

#[test]
fn tpm_window_releases_only_the_oldest_records_needed() {
    let now = 1_000_000;
    let records = [
        WindowRecord { started_at_ms: now - 50_000, tokens: 40 },
        WindowRecord { started_at_ms: now - 10_000, tokens: 40 },
    ];
    let wait = window_wait(&records, now, 60_000, None, Some(100), 50);
    assert_eq!(wait, Some(Duration::from_secs(10)));
}

#[test]
fn day_window_counts_requests_older_than_a_minute() {
    let now = 10 * DAY_MS;
    let records = [
        WindowRecord { started_at_ms: now - 3_600_000, tokens: 1 },
        WindowRecord { started_at_ms: now - 2 * DAY_MS, tokens: 1 },
    ];
    assert_eq!(window_wait(&records, now, 60_000, Some(1), None, 1), None);
    assert_eq!(
        window_wait(&records, now, DAY_MS, Some(1), None, 1),
        Some(Duration::from_millis(u64::try_from(DAY_MS - 3_600_000).unwrap_or(0)))
    );
}

#[test]
fn rejects_a_single_request_larger_than_the_tpm_quota() -> TestResult {
    let provider = ScriptedProvider::new([Ok(response())]);
    let config = ProviderRuntimeConfig {
        max_tokens_per_minute: Some(1),
        ..ProviderRuntimeConfig::default()
    };
    let limited =
        QuotaManagedProvider::new(&provider, "profile-tpm", config, ProviderRuntimeManager::new())?;
    assert!(matches!(
        limited.generate_structured(&request()),
        Err(LlmError::ProviderQuotaExceeded { quota: "TPM", .. })
    ));
    assert_eq!(provider.calls(), 0);
    Ok(())
}

#[test]
fn authentication_failures_do_not_put_a_profile_in_cooldown() {
    let manager = ProviderRuntimeManager::new();
    let config = ProviderRuntimeConfig::default();
    for status in [401, 403] {
        manager.record_failure(
            "profile-auth",
            &config,
            &LlmError::ProviderHttpStatus { status, retry_after: None, message: String::new() },
        );
    }
    assert_eq!(manager.cooldown_remaining("profile-auth", &config), None);
}

#[test]
fn cooldown_blocks_a_profile_and_survives_a_reopen() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("runtime.sqlite3");
    let config = ProviderRuntimeConfig::default();
    ProviderRuntimeManager::open(&path)?.record_failure(
        "profile-cooldown",
        &config,
        &LlmError::ProviderHttpStatus {
            status: 503,
            retry_after: None,
            message: "private body".to_owned(),
        },
    );
    let reopened = ProviderRuntimeManager::open(&path)?;
    assert!(reopened.cooldown_remaining("profile-cooldown", &config).is_some());
    let provider = ScriptedProvider::new([Ok(response())]);
    let limited =
        QuotaManagedProvider::new(&provider, "profile-cooldown", config.clone(), reopened.clone())?;
    assert!(matches!(
        limited.generate_structured(&request()),
        Err(LlmError::ProviderCoolingDown { .. })
    ));
    assert_eq!(provider.calls(), 0);
    reopened.record_success("profile-cooldown", &config);
    assert!(reopened.cooldown_remaining("profile-cooldown", &config).is_none());
    Ok(())
}

#[test]
fn cooldowns_are_listed_and_cleared_without_touching_quotas() -> TestResult {
    let directory = tempfile::tempdir()?;
    let manager = ProviderRuntimeManager::open(&directory.path().join("runtime.sqlite3"))?;
    let config = ProviderRuntimeConfig::default();
    let overloaded =
        LlmError::ProviderHttpStatus { status: 503, retry_after: None, message: String::new() };
    manager.record_failure("profile-a", &config, &overloaded);
    manager.record_failure("profile-a", &config, &overloaded);
    manager.record_failure("profile-b", &config, &overloaded);
    let active = manager.active_cooldowns(&|_| config.cooldown_max_seconds)?;
    assert_eq!(active.len(), 2);
    assert_eq!(active[0].quota_key, "profile-a");
    assert_eq!(active[0].consecutive_failures, 2);
    assert!(active[0].remaining_ms > active[1].remaining_ms);
    assert_eq!(manager.clear_cooldowns(Some("profile-a"))?, 1);
    assert!(manager.cooldown_remaining("profile-a", &config).is_none());
    assert!(manager.cooldown_remaining("profile-b", &config).is_some());
    assert_eq!(manager.clear_cooldowns(None)?, 1);
    assert!(manager.active_cooldowns(&|_| config.cooldown_max_seconds)?.is_empty());
    Ok(())
}

#[test]
fn future_dated_cooldowns_are_bounded_when_read() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("runtime.sqlite3");
    let manager = ProviderRuntimeManager::open(&path)?;
    let config = ProviderRuntimeConfig::default();
    let overloaded =
        LlmError::ProviderHttpStatus { status: 503, retry_after: None, message: String::new() };
    manager.record_failure("profile-far", &config, &overloaded);
    let far = rusqlite::Connection::open(&path)?;
    far.execute("UPDATE ai_runtime_cooldowns SET until_ms = until_ms + 400 * 86400000", [])?;
    let longest = std::time::Duration::from_secs(config.cooldown_max_seconds.max(86_400));
    let remaining = manager.cooldown_remaining("profile-far", &config).ok_or("absent")?;
    assert!(remaining <= longest, "{remaining:?}");
    let active = manager.active_cooldowns(&|_| config.cooldown_max_seconds)?;
    assert_eq!(active.len(), 1);
    assert!(u128::from(active[0].remaining_ms) <= longest.as_millis());
    Ok(())
}

#[test]
fn a_short_cooldown_is_awaited_when_the_mode_allows_it() -> TestResult {
    let directory = tempfile::tempdir()?;
    let manager = ProviderRuntimeManager::open(&directory.path().join("runtime.sqlite3"))?;
    let config = ProviderRuntimeConfig {
        cooldown_base_seconds: 1,
        cooldown_max_seconds: 1,
        ..ProviderRuntimeConfig::default()
    };
    let overloaded =
        LlmError::ProviderHttpStatus { status: 503, retry_after: None, message: String::new() };
    manager.record_failure("profile-short", &config, &overloaded);

    let provider = ScriptedProvider::new([Ok(response())]);
    let too_short =
        QuotaManagedProvider::new(&provider, "profile-short", config.clone(), manager.clone())?
            .with_cooldown_mode(CooldownMode::WaitUpTo(Duration::from_millis(10)));
    assert!(matches!(
        too_short.generate_structured(&request()),
        Err(LlmError::ProviderCoolingDown { .. })
    ));
    assert_eq!(provider.calls(), 0);

    let patient = QuotaManagedProvider::new(&provider, "profile-short", config, manager.clone())?
        .with_cooldown_mode(CooldownMode::WaitUpTo(Duration::from_secs(5)));
    patient.generate_structured(&request())?;
    assert_eq!(provider.calls(), 1);
    Ok(())
}

#[test]
fn calendar_quota_day_resets_at_the_provider_midnight() -> TestResult {
    use chrono::TimeZone;
    let zone = chrono_tz::America::Los_Angeles;
    let at = |day: u32, hour: u32, minute: u32| {
        zone.with_ymd_and_hms(2026, 12, day, hour, minute, 0)
            .single()
            .map(|instant| instant.timestamp_millis())
            .ok_or("date ambiguë")
    };
    // 20 requêtes la veille au soir (heure du Pacifique), aucune aujourd'hui.
    let yesterday = (0..20)
        .map(|index| Ok(WindowRecord { started_at_ms: at(10, 22, index)?, tokens: 1 }))
        .collect::<Result<Vec<_>, &str>>()?;
    let now = at(11, 0, 30)?;
    let calendar = QuotaDay::at(now, pacific(None));
    assert_eq!(calendar.start_ms, at(11, 0, 0)?);
    assert!(calendar.wait(&yesterday, now, Some(20), None, 1).is_none(), "nouvelle journée");
    // Sans fuseau, la fenêtre glissante de 24 h compte encore la veille.
    let rolling = QuotaDay::at(now, None);
    assert!(rolling.wait(&yesterday, now, Some(20), None, 1).is_some());
    // Journée épuisée : l'attente court jusqu'au prochain minuit du fuseau.
    let today = (0..20)
        .map(|index| Ok(WindowRecord { started_at_ms: at(11, 1, index)?, tokens: 1 }))
        .collect::<Result<Vec<_>, &str>>()?;
    let later = at(11, 9, 0)?;
    let wait = QuotaDay::at(later, pacific(None))
        .wait(&today, later, Some(20), None, 1)
        .ok_or("journée épuisée")?;
    assert_eq!(wait, Duration::from_secs(15 * 3_600));
    // Remise à zéro à 07:30 : à 07:00 on est encore dans la journée de la
    // veille (commencée la veille à 07:30), à 08:00 dans la nouvelle.
    let morning = pacific(Some("07:30"));
    let before = QuotaDay::at(at(11, 7, 0)?, morning);
    assert_eq!((before.start_ms, before.end_ms), (at(10, 7, 30)?, Some(at(11, 7, 30)?)));
    let after = QuotaDay::at(at(11, 8, 0)?, morning);
    assert_eq!((after.start_ms, after.end_ms), (at(11, 7, 30)?, Some(at(12, 7, 30)?)));
    Ok(())
}

fn pacific(time: Option<&str>) -> Option<(chrono_tz::Tz, chrono::NaiveTime)> {
    ProviderRuntimeConfig {
        daily_reset_timezone: Some("America/Los_Angeles".to_owned()),
        daily_reset_time: time.map(str::to_owned),
        ..ProviderRuntimeConfig::default()
    }
    .daily_reset()
}

#[test]
fn daily_reset_settings_are_validated() {
    let config = |zone: Option<&str>, time: Option<&str>| ProviderRuntimeConfig {
        daily_reset_timezone: zone.map(str::to_owned),
        daily_reset_time: time.map(str::to_owned),
        ..ProviderRuntimeConfig::default()
    };
    assert!(config(Some("Europe/Paris"), Some("07:30")).validate().is_ok());
    assert!(config(Some("UTC"), None).validate().is_ok());
    assert!(config(Some("Mars/Olympus"), None).validate().is_err(), "fuseau inconnu");
    assert!(config(Some("UTC"), Some("25:00")).validate().is_err(), "heure invalide");
    assert!(config(None, Some("07:30")).validate().is_err(), "heure sans fuseau");
    assert!(config(None, None).daily_reset().is_none(), "sans réglage : 24 h glissantes");
}

#[test]
fn daily_reset_errors_name_the_options_that_fix_them() {
    let config = |zone: Option<&str>, time: Option<&str>| ProviderRuntimeConfig {
        daily_reset_timezone: zone.map(str::to_owned),
        daily_reset_time: time.map(str::to_owned),
        ..ProviderRuntimeConfig::default()
    };
    let message = |config: ProviderRuntimeConfig| {
        config.validate().err().map(|error| error.to_string()).unwrap_or_default()
    };
    let without_zone = message(config(None, Some("07:30")));
    assert!(without_zone.contains("--daily-reset-timezone"), "{without_zone}");
    assert!(without_zone.contains("--clear-daily-reset"), "{without_zone}");
    assert!(message(config(Some("Mars/Olympus"), None)).contains("--daily-reset-timezone"));
    assert!(message(config(Some("UTC"), Some("25:00"))).contains("--daily-reset-time"));
    assert!(!without_zone.contains("daily_reset_timezone"), "{without_zone}");
}

#[test]
fn reservations_are_shared_between_managers_and_quota_groups() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("runtime.sqlite3");
    let config = ProviderRuntimeConfig {
        max_requests_per_day: Some(1),
        max_quota_wait_seconds: Some(1),
        quota_group: Some("gemini-account".to_owned()),
        ..ProviderRuntimeConfig::default()
    };
    // Premier processus / Vault : profil A consomme l'unique requête du jour.
    let first_provider = ScriptedProvider::new([Ok(response())]);
    let first = QuotaManagedProvider::new(
        &first_provider,
        "profile-a",
        config.clone(),
        ProviderRuntimeManager::open(&path)?,
    )?;
    first.generate_structured(&request())?;

    // Second gestionnaire indépendant, autre profil du même compte.
    let second_provider = ScriptedProvider::new([Ok(response())]);
    let observer = RecordingObserver::default();
    let second = QuotaManagedProvider::new(
        &second_provider,
        "profile-b",
        config,
        ProviderRuntimeManager::open(&path)?,
    )?;
    let result = second.generate_structured_observed(&request(), &observer);
    assert!(matches!(
        result,
        Err(LlmError::ProviderQuotaWaitExceeded { quota: "requests_per_day", .. })
    ));
    assert_eq!(second_provider.calls(), 0);
    Ok(())
}

#[test]
fn quota_waits_are_observable_and_cancellable() -> TestResult {
    let manager = ProviderRuntimeManager::new();
    let config = ProviderRuntimeConfig {
        max_requests_per_minute: Some(1),
        ..ProviderRuntimeConfig::default()
    };
    let provider = ScriptedProvider::new([Ok(response()), Ok(response())]);
    let limited = QuotaManagedProvider::new(&provider, "profile-wait", config, manager)?;
    let observer = RecordingObserver { cancel_on_wait: true, ..RecordingObserver::default() };
    limited.generate_structured_observed(&request(), &observer)?;
    let second = limited.generate_structured_observed(&request(), &observer);
    assert!(matches!(second, Err(LlmError::Cancelled)));
    assert_eq!(provider.calls(), 1);
    let waits = observer.waits.lock().map_err(|_| "mutex")?.clone();
    assert_eq!(waits.len(), 1);
    assert_eq!(waits[0].quota, QuotaKind::RequestsPerMinute);
    assert!(waits[0].wait.is_some_and(|wait| wait > Duration::from_secs(50)));
    let attempts = observer.attempts.lock().map_err(|_| "mutex")?.clone();
    assert_eq!(attempts.len(), 1, "seule la tentative réellement envoyée est rapportée");
    assert_eq!(attempts[0].profile_id, "profile-wait");
    assert_eq!(attempts[0].failure_code, None);
    Ok(())
}

#[test]
fn expired_leases_release_concurrency_after_a_crash() -> TestResult {
    let manager = ProviderRuntimeManager::new();
    {
        let guard = manager.lock()?;
        let connection = guard.as_ref().ok_or("connexion absente")?;
        // Réservation laissée active par un processus disparu, bail expiré.
        connection.execute(
            "INSERT INTO ai_runtime_reservations(quota_key, started_at_ms, tokens, active, lease_expires_at_ms)
             VALUES ('profile-crash', ?1, 1, 1, ?2)",
            params![now_ms() - 2 * 60_000, now_ms() - 1],
        )?;
    }
    let provider = ScriptedProvider::new([Ok(response())]);
    let limited = QuotaManagedProvider::new(
        &provider,
        "profile-crash",
        ProviderRuntimeConfig {
            max_concurrent_requests: 1,
            max_quota_wait_seconds: Some(1),
            ..ProviderRuntimeConfig::default()
        },
        manager.clone(),
    )?;
    limited.generate_structured(&request())?;
    assert_eq!(provider.calls(), 1);
    assert_eq!(reservation_count(&manager, "profile-crash")?, 2);
    Ok(())
}

#[test]
fn concurrency_limit_serializes_calls_for_one_profile() -> TestResult {
    let provider = Arc::new(ScriptedProvider::new([Ok(response()), Ok(response())]));
    let manager = ProviderRuntimeManager::new();
    // Une attente de concurrence courte ne doit pas être refusée d'avance :
    // sa durée est inconnue, le moteur attend réellement la place.
    let config = ProviderRuntimeConfig {
        max_concurrent_requests: 1,
        max_quota_wait_seconds: Some(1),
        ..ProviderRuntimeConfig::default()
    };
    let mut threads = Vec::new();
    for _ in 0..2 {
        let provider = Arc::clone(&provider);
        let manager = manager.clone();
        let config = config.clone();
        threads.push(thread::spawn(move || -> Result<(), LlmError> {
            let limited = QuotaManagedProvider::new(
                provider.as_ref(),
                "profile-concurrency",
                config,
                manager,
            )?;
            limited.generate_structured(&request()).map(|_| ())
        }));
    }
    for handle in threads {
        handle.join().map_err(|_| "thread")??;
    }
    assert_eq!(provider.max_active.load(Ordering::SeqCst), 1);
    assert_eq!(provider.calls(), 2);
    Ok(())
}

const CHILD_MODE_ENV: &str = "NEMO_AI_RUNTIME_CHILD_MODE";
const CHILD_DB_ENV: &str = "NEMO_AI_RUNTIME_CHILD_DB";
const CHILD_GO_ENV: &str = "NEMO_AI_RUNTIME_CHILD_GO";
const CHILD_TEST: &str = "runtime::tests::multi_process_child_entrypoint";

/// Point d'entrée des processus enfants : sans variable d'environnement, ce
/// test ne fait rien. Les tests multi-processus relancent le binaire de test
/// courant sur ce seul test pour obtenir de vrais processus concurrents qui
/// partagent le même registre SQLite.
#[test]
fn multi_process_child_entrypoint() -> TestResult {
    let (Ok(mode), Ok(database), Ok(go)) =
        (std::env::var(CHILD_MODE_ENV), std::env::var(CHILD_DB_ENV), std::env::var(CHILD_GO_ENV))
    else {
        return Ok(());
    };
    // Barrière de départ : tous les enfants démarrent ensemble.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !std::path::Path::new(&go).exists() {
        if std::time::Instant::now() > deadline {
            return Err("barrière de départ jamais levée".into());
        }
        thread::sleep(Duration::from_millis(5));
    }
    let manager = ProviderRuntimeManager::open(std::path::Path::new(&database))?;
    let outcome = match mode.as_str() {
        "rpm" => {
            let provider = ScriptedProvider::new([Ok(response())]);
            let config = ProviderRuntimeConfig {
                max_requests_per_minute: Some(3),
                max_concurrent_requests: 16,
                max_quota_wait_seconds: Some(1),
                ..ProviderRuntimeConfig::default()
            };
            let limited = QuotaManagedProvider::new(&provider, "profile-mp", config, manager)?;
            match limited.generate_structured(&request()) {
                Ok(_) => "GRANTED".to_owned(),
                Err(LlmError::ProviderQuotaWaitExceeded { quota: "rpm", .. }) => {
                    "DENIED".to_owned()
                }
                Err(error) => format!("ERROR {error}"),
            }
        }
        "concurrency" => {
            let provider = SlowProvider;
            let config = ProviderRuntimeConfig {
                max_concurrent_requests: 1,
                ..ProviderRuntimeConfig::default()
            };
            let limited = QuotaManagedProvider::new(&provider, "profile-mp-conc", config, manager)?;
            let started = now_ms();
            limited.generate_structured(&request())?;
            // L'horodatage de début est pris dans le fournisseur (permis acquis).
            format!("WINDOW {} {}", started, now_ms())
        }
        "cooldown" => {
            let provider = ScriptedProvider::new([Ok(response())]);
            let limited = QuotaManagedProvider::new(
                &provider,
                "profile-mp-cool",
                ProviderRuntimeConfig::default(),
                manager,
            )?
            .with_cooldown_mode(CooldownMode::Fail);
            match limited.generate_structured(&request()) {
                Err(LlmError::ProviderCoolingDown { .. }) if provider.calls() == 0 => {
                    "COOLING".to_owned()
                }
                Ok(_) => "CALLED".to_owned(),
                Err(error) => format!("ERROR {error}"),
            }
        }
        "abandon" => {
            // Arrêt forcé pendant un appel : la place est prise, le processus
            // sort sans rien libérer (aucun destructeur ne s'exécute).
            let config = ProviderRuntimeConfig {
                max_concurrent_requests: 1,
                ..ProviderRuntimeConfig::default()
            };
            let permit = manager.acquire(
                "profile-mp-abandon",
                &config,
                1,
                CooldownMode::Fail,
                &crate::NoopCallObserver,
            )?;
            report_line("NEMO-CHILD-RESULT HELD")?;
            std::mem::forget(permit);
            std::process::exit(0);
        }
        other => return Err(format!("mode enfant inconnu : {other}").into()),
    };
    report_line(&format!("NEMO-CHILD-RESULT {outcome}"))?;
    Ok(())
}

/// Fichier de compte rendu d'un processus enfant (pas d'écriture terminal).
fn report_path(database: &std::path::Path, pid: u32) -> std::path::PathBuf {
    database.with_extension(format!("{pid}.out"))
}

fn report_line(line: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let database = std::env::var(CHILD_DB_ENV).map_err(std::io::Error::other)?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(report_path(std::path::Path::new(&database), std::process::id()))?;
    writeln!(file, "{line}")
}

/// Fournisseur lent qui consigne l'intervalle pendant lequel il est actif.
struct SlowProvider;

impl LlmProvider for SlowProvider {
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
        let start = now_ms();
        thread::sleep(Duration::from_millis(150));
        report_line(&format!("NEMO-CHILD-ACTIVE {start} {}", now_ms()))
            .map_err(|error| LlmError::Provider(error.to_string()))?;
        Ok(response())
    }
}

/// Lance `count` processus enfants dans `mode`, lève la barrière et
/// retourne leurs comptes rendus.
fn run_children(
    mode: &str,
    database: &std::path::Path,
    count: usize,
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let executable = std::env::current_exe()?;
    let go = database.with_extension("go");
    let mut children = Vec::new();
    for _ in 0..count {
        children.push(
            std::process::Command::new(&executable)
                .args(["--exact", CHILD_TEST, "--nocapture", "--test-threads=1"])
                .env(CHILD_MODE_ENV, mode)
                .env(CHILD_DB_ENV, database)
                .env(CHILD_GO_ENV, &go)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped())
                .spawn()?,
        );
    }
    std::fs::write(&go, b"go")?;
    let mut outputs = Vec::new();
    for child in children {
        let pid = child.id();
        let output = child.wait_with_output()?;
        if !output.status.success() {
            return Err(format!(
                "processus enfant en échec : {}",
                String::from_utf8_lossy(&output.stderr)
            )
            .into());
        }
        outputs.push(std::fs::read_to_string(report_path(database, pid))?);
    }
    std::fs::remove_file(&go)?;
    Ok(outputs)
}

fn child_results(outputs: &[String]) -> Vec<String> {
    outputs
        .iter()
        .flat_map(|output| output.lines())
        .filter_map(|line| line.split_once("NEMO-CHILD-RESULT ").map(|(_, rest)| rest.to_owned()))
        .collect()
}

#[test]
fn rpm_limit_is_enforced_across_real_processes() -> TestResult {
    let directory = tempfile::tempdir()?;
    let database = directory.path().join("runtime.sqlite3");
    // Crée le schéma avant le départ pour mesurer uniquement la concurrence.
    drop(ProviderRuntimeManager::open(&database)?);
    let outputs = run_children("rpm", &database, 8)?;
    let results = child_results(&outputs);
    assert_eq!(results.len(), 8, "chaque enfant doit rapporter un résultat : {outputs:?}");
    let granted = results.iter().filter(|result| *result == "GRANTED").count();
    let denied = results.iter().filter(|result| *result == "DENIED").count();
    assert_eq!((granted, denied), (3, 5), "résultats : {results:?}");
    let manager = ProviderRuntimeManager::open(&database)?;
    assert_eq!(reservation_count(&manager, "profile-mp")?, 3);
    Ok(())
}

#[test]
fn concurrency_limit_is_enforced_across_real_processes() -> TestResult {
    let directory = tempfile::tempdir()?;
    let database = directory.path().join("runtime.sqlite3");
    drop(ProviderRuntimeManager::open(&database)?);
    let outputs = run_children("concurrency", &database, 4)?;
    let mut windows = outputs
        .iter()
        .flat_map(|output| output.lines())
        .filter_map(|line| line.split_once("NEMO-CHILD-ACTIVE ").map(|(_, rest)| rest))
        .map(|rest| -> Result<(i64, i64), Box<dyn std::error::Error>> {
            let (start, end) = rest.split_once(' ').ok_or("intervalle illisible")?;
            Ok((start.parse()?, end.parse()?))
        })
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(windows.len(), 4, "sorties : {outputs:?}");
    windows.sort_unstable();
    for pair in windows.windows(2) {
        assert!(
            pair[1].0 >= pair[0].1,
            "deux processus ont appelé le fournisseur en même temps : {windows:?}"
        );
    }
    let manager = ProviderRuntimeManager::open(&database)?;
    let guard = manager.lock()?;
    let connection = guard.as_ref().ok_or("connexion absente")?;
    let active: i64 = connection.query_row(
        "SELECT COUNT(*) FROM ai_runtime_reservations WHERE active = 1",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(active, 0, "aucune réservation ne doit rester active");
    Ok(())
}

#[test]
fn a_killed_process_releases_its_concurrency_slot_at_once() -> TestResult {
    let directory = tempfile::tempdir()?;
    let database = directory.path().join("runtime.sqlite3");
    drop(ProviderRuntimeManager::open(&database)?);
    let outputs = run_children("abandon", &database, 1)?;
    assert_eq!(child_results(&outputs), ["HELD"], "sorties : {outputs:?}");

    let manager = ProviderRuntimeManager::open(&database)?;
    // La place reste marquée active : seul le verrou du processus mort dit qu'elle
    // est libre. Le bail de 35 minutes n'est pas encore échu.
    assert_eq!(manager.reservation_counts("profile-mp-abandon")?, (1, 1));
    let provider = ScriptedProvider::new([Ok(response())]);
    let limited = QuotaManagedProvider::new(
        &provider,
        "profile-mp-abandon",
        ProviderRuntimeConfig {
            max_concurrent_requests: 1,
            max_quota_wait_seconds: Some(1),
            ..ProviderRuntimeConfig::default()
        },
        manager.clone(),
    )?;
    limited.generate_structured(&request())?;
    assert_eq!(provider.calls(), 1);
    assert_eq!(manager.reservation_counts("profile-mp-abandon")?, (2, 0));
    Ok(())
}

#[test]
fn a_live_process_keeps_its_concurrency_slot() -> TestResult {
    let directory = tempfile::tempdir()?;
    let database = directory.path().join("runtime.sqlite3");
    // Deux gestionnaires ouverts sur le même registre se comportent comme deux
    // processus : chacun a son propriétaire et son verrou.
    let holder = ProviderRuntimeManager::open(&database)?;
    let config = ProviderRuntimeConfig {
        max_concurrent_requests: 1,
        max_quota_wait_seconds: Some(1),
        ..ProviderRuntimeConfig::default()
    };
    let _permit =
        holder.acquire("profile-live", &config, 1, CooldownMode::Fail, &crate::NoopCallObserver)?;
    let other = ProviderRuntimeManager::open(&database)?;
    let provider = ScriptedProvider::new([Ok(response())]);
    let limited = QuotaManagedProvider::new(&provider, "profile-live", config, other)?;
    assert!(matches!(
        limited.generate_structured(&request()),
        Err(LlmError::ProviderQuotaWaitExceeded { quota: "concurrency", .. })
    ));
    assert_eq!(provider.calls(), 0);
    Ok(())
}

#[test]
fn cooldown_recorded_by_one_process_blocks_another() -> TestResult {
    let directory = tempfile::tempdir()?;
    let database = directory.path().join("runtime.sqlite3");
    let manager = ProviderRuntimeManager::open(&database)?;
    manager.record_failure(
        "profile-mp-cool",
        &ProviderRuntimeConfig::default(),
        &LlmError::ProviderHttpStatus {
            status: 429,
            retry_after: Some(Duration::from_secs(120)),
            message: "rate limited".to_owned(),
        },
    );
    assert!(
        manager.cooldown_remaining("profile-mp-cool", &ProviderRuntimeConfig::default()).is_some()
    );
    drop(manager);
    let outputs = run_children("cooldown", &database, 2)?;
    assert_eq!(child_results(&outputs), ["COOLING", "COOLING"], "sorties : {outputs:?}");
    Ok(())
}

#[test]
fn managed_provider_applies_retry_and_reports_stats() -> TestResult {
    let provider = ScriptedProvider::new([
        Err(LlmError::ProviderHttpStatus {
            status: 503,
            retry_after: None,
            message: "busy".to_owned(),
        }),
        Ok(response()),
    ]);
    let managed = ManagedProvider::new(
        &provider,
        "profile-retry",
        ProviderRuntimeConfig::default(),
        RetryPolicy {
            max_attempts: 2,
            base_delay_ms: 1,
            max_delay_ms: 1,
            jitter_percent: 0,
            ..RetryPolicy::default()
        },
        ProviderRuntimeManager::new(),
    )?;
    let observer = RecordingObserver::default();
    assert!(managed.generate_structured_observed(&request(), &observer).is_ok());
    assert_eq!(managed.retry_stats().attempts, 2);
    assert_eq!(managed.retry_stats().retries, 1);
    assert_eq!(managed.provider_profiles_used(), vec!["profile-retry".to_owned()]);
    let attempts = observer.attempts.lock().map_err(|_| "mutex")?.clone();
    assert_eq!(attempts.len(), 2, "chaque tentative HTTP est rapportée séparément");
    assert_eq!(attempts[0].failure_code, Some("HTTP 503"));
    assert_eq!(attempts[1].failure_code, None);
    let _ = CooldownMode::Wait;
    Ok(())
}

#[test]
fn a_damaged_local_registry_is_not_blamed_on_the_provider() {
    let error = rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_NOTADB),
        Some("file is not a database".to_owned()),
    );
    let mapped =
        super::ledger::ledger_error_at(&error, Some(std::path::Path::new("/c/runtime.sqlite3")));
    assert!(matches!(mapped, crate::LlmError::LocalRegistry(_)), "{mapped:?}");
    let text = mapped.to_string();
    assert!(text.contains("supprime-le"), "{text}");
    assert!(!text.contains("fournisseur LLM a refusé"), "{text}");
}

#[cfg(unix)]
#[test]
fn the_runtime_registry_and_its_owner_lock_are_private() -> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("ai/runtime.sqlite3");
    let _manager = ProviderRuntimeManager::open(&path)?;
    let mut files =
        vec![path.clone(), path.with_extension("sqlite3-wal"), path.with_extension("sqlite3-shm")];
    for entry in std::fs::read_dir(directory.path().join("ai/runtime-owners"))? {
        files.push(entry?.path());
    }
    assert!(files.len() >= 4, "le verrou du propriétaire doit exister");
    for candidate in files.into_iter().filter(|candidate| candidate.exists()) {
        let mode = std::fs::metadata(&candidate)?.permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{}", candidate.display());
    }
    Ok(())
}
