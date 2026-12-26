//! Tests du chemin de transcription du moteur : runtime, retries, annulation,
//! usage, et façade [`crate::AiEngine::transcribe`].

use std::{
    collections::VecDeque,
    error::Error,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use serde_json::json;

use crate::{
    AUDIO_TRANSCRIPTION_OPERATION_TYPE, AiCancellation, AiCapability, AiConfig, AiEngine,
    AiEngineParts, AiError, AiExecutionEngine, AiProfileSelection, AiTranscriptionInput,
    AiUsageQuery, AiUsageStore, AudioPayload, AudioTranscriber, AudioTranscriptionRequest,
    AudioTranscriptionResponse, CredentialResolver, LlmError, ProviderConfigError, ProviderKind,
    ProviderProfile, ProviderRuntimeManager, RetryPolicy, TokenUsage,
    test_support::{ScriptedReply, ScriptedServer},
};

type TestResult = Result<(), Box<dyn Error>>;

const MODEL: &str = "gemini-transcribe-1";

/// Transcripteur scripté : rejoue les résultats dans l'ordre et compte les appels.
struct ScriptedTranscriber {
    outcomes: Mutex<VecDeque<Result<AudioTranscriptionResponse, LlmError>>>,
    calls: AtomicUsize,
}

impl ScriptedTranscriber {
    fn new(
        outcomes: impl IntoIterator<Item = Result<AudioTranscriptionResponse, LlmError>>,
    ) -> Self {
        Self { outcomes: Mutex::new(outcomes.into_iter().collect()), calls: AtomicUsize::new(0) }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl AudioTranscriber for ScriptedTranscriber {
    fn id(&self) -> &'static str {
        "gemini"
    }

    fn transcribe(
        &self,
        _request: &AudioTranscriptionRequest,
    ) -> Result<AudioTranscriptionResponse, LlmError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.outcomes
            .lock()
            .map_err(|_| LlmError::Provider("verrou".to_owned()))?
            .pop_front()
            .unwrap_or_else(|| Err(LlmError::Provider("script épuisé".to_owned())))
    }
}

fn fast_retry_policy(max_attempts: u8) -> RetryPolicy {
    RetryPolicy {
        max_attempts,
        base_delay_ms: 1,
        max_delay_ms: 1,
        max_retry_after_seconds: 1,
        jitter_percent: 0,
    }
}

fn profile() -> ProviderProfile {
    let mut profile =
        ProviderProfile::new("gemini-asr".to_owned(), ProviderKind::Gemini, MODEL.to_owned());
    profile.capabilities = vec![AiCapability::Transcription];
    profile.credential_env = Some("TEST_GEMINI_KEY".to_owned());
    profile.retry_policy = fast_retry_policy(3);
    profile
}

fn audio() -> AudioPayload {
    AudioPayload {
        bytes: vec![0_u8; 2_048],
        mime_type: "audio/ogg".to_owned(),
        duration_ms: Some(60_000),
    }
}

fn request() -> AudioTranscriptionRequest {
    AudioTranscriptionRequest {
        model: MODEL.to_owned(),
        audio: audio(),
        language_codes: vec!["fr".to_owned()],
        vocabulary: Vec::new(),
        word_timestamps: true,
    }
}

fn response() -> AudioTranscriptionResponse {
    AudioTranscriptionResponse {
        provider_id: "gemini".to_owned(),
        provider_profile_id: "gemini-asr".to_owned(),
        model: MODEL.to_owned(),
        text: "Bonjour".to_owned(),
        words: Vec::new(),
        detected_language: Some("fr".to_owned()),
        usage: Some(TokenUsage {
            input_tokens: Some(1_920),
            output_tokens: Some(3),
            total_tokens: Some(1_923),
            reasoning_tokens: None,
        }),
    }
}

fn unavailable() -> LlmError {
    LlmError::ProviderHttpStatus { status: 503, retry_after: None, message: "indisponible".into() }
}

fn engine() -> Result<(AiExecutionEngine, Arc<AiUsageStore>), Box<dyn Error>> {
    let usage = Arc::new(AiUsageStore::open_in_memory()?);
    let engine = AiExecutionEngine::in_memory().with_usage_store(Arc::clone(&usage));
    Ok((engine, usage))
}

#[test]
fn transient_failures_are_retried_and_every_http_attempt_is_recorded() -> TestResult {
    let (engine, usage) = engine()?;
    let transcriber = ScriptedTranscriber::new([Err(unavailable()), Ok(response())]);
    let outcome = engine.transcribe(&profile(), &transcriber, &request(), None)?;
    assert_eq!(outcome.response.text, "Bonjour");
    assert_eq!(outcome.attempts, 2);
    assert_eq!(transcriber.calls(), 2);

    let rows = usage.list(
        &AiUsageQuery {
            operation_id: Some(outcome.operation_id.clone()),
            ..AiUsageQuery::default()
        },
        10,
    )?;
    assert_eq!(rows.len(), 2);
    // Les plus récentes d'abord.
    let (success, failure) = (&rows[0], &rows[1]);
    for row in [success, failure] {
        assert_eq!(row.operation_type, AUDIO_TRANSCRIPTION_OPERATION_TYPE);
        assert_eq!(row.capability, "transcription");
        assert_eq!(row.provider_profile_id, "gemini-asr");
        assert_eq!(row.provider_kind, "gemini");
        assert_eq!(row.model, MODEL);
        assert_eq!(row.input_audio_bytes, Some(2_048));
        assert_eq!(row.input_audio_ms, Some(60_000));
        assert_eq!(row.estimated_input_tokens, 0);
        assert_eq!(row.record_kind, crate::AiUsageRecordKind::HttpAttempt);
    }
    assert_eq!(failure.status, "failed");
    assert_eq!(failure.attempt_number, Some(1));
    assert_eq!(failure.failure_code.as_deref(), Some("HTTP 503"));
    assert_eq!(success.status, "succeeded");
    assert_eq!(success.attempt_number, Some(2));
    assert_eq!(success.reported_input_tokens, Some(1_920));
    assert_eq!(success.cost, None, "aucun tarif configuré : coût inconnu");

    let summary = usage.summary(&AiUsageQuery {
        operation_type: Some(AUDIO_TRANSCRIPTION_OPERATION_TYPE.to_owned()),
        ..AiUsageQuery::default()
    })?;
    assert_eq!(summary.input_audio_bytes, 4_096);
    assert_eq!(summary.input_audio_ms, 120_000);
    Ok(())
}

#[test]
fn non_retryable_failures_stop_after_one_attempt() -> TestResult {
    let (engine, usage) = engine()?;
    let transcriber = ScriptedTranscriber::new([Err(LlmError::ProviderHttpStatus {
        status: 401,
        retry_after: None,
        message: "refus".into(),
    })]);
    let error = engine.transcribe(&profile(), &transcriber, &request(), None).err();
    assert!(matches!(
        error,
        Some(AiError::Provider(LlmError::ProviderHttpStatus { status: 401, .. }))
    ));
    assert_eq!(transcriber.calls(), 1);
    assert_eq!(usage.summary(&AiUsageQuery::default())?.failed_count, 1);
    Ok(())
}

#[test]
fn retries_stop_at_the_profile_limit() -> TestResult {
    let (engine, usage) = engine()?;
    let mut profile = profile();
    profile.retry_policy = fast_retry_policy(2);
    let transcriber =
        ScriptedTranscriber::new([Err(unavailable()), Err(unavailable()), Ok(response())]);
    let error = engine.transcribe(&profile, &transcriber, &request(), None).err();
    assert!(matches!(
        error,
        Some(AiError::Provider(LlmError::ProviderHttpStatus { status: 503, .. }))
    ));
    assert_eq!(transcriber.calls(), 2);
    assert_eq!(usage.summary(&AiUsageQuery::default())?.request_count, 2);
    Ok(())
}

#[test]
fn cancellation_is_checked_before_any_call() -> TestResult {
    let (engine, usage) = engine()?;
    let transcriber = ScriptedTranscriber::new([Ok(response())]);
    let cancellation = AiCancellation::new();
    cancellation.cancel();
    let error = engine.transcribe(&profile(), &transcriber, &request(), Some(&cancellation)).err();
    assert!(matches!(error, Some(AiError::Cancelled)));
    assert_eq!(transcriber.calls(), 0);
    assert!(usage.list(&AiUsageQuery::default(), 10)?.is_empty());
    Ok(())
}

#[test]
fn shared_runtime_limits_apply_to_transcriptions() -> TestResult {
    let (engine, _) = engine()?;
    let mut profile = profile();
    profile.runtime.max_requests_per_minute = Some(1);
    profile.runtime.max_quota_wait_seconds = Some(1);
    let transcriber = ScriptedTranscriber::new([Ok(response()), Ok(response())]);
    engine.transcribe(&profile, &transcriber, &request(), None)?;
    let second = engine.transcribe(&profile, &transcriber, &request(), None).err();
    assert!(matches!(
        second,
        Some(AiError::Provider(LlmError::ProviderQuotaWaitExceeded { quota: "rpm", .. }))
    ));
    assert_eq!(transcriber.calls(), 1, "la limite RPM bloque avant l'appel");
    Ok(())
}

#[test]
fn incompatible_profiles_and_requests_are_rejected_before_any_call() -> TestResult {
    let (engine, _) = engine()?;
    let transcriber = ScriptedTranscriber::new([Ok(response())]);

    let mut text_only = profile();
    text_only.capabilities = vec![AiCapability::TextGeneration];
    assert!(matches!(
        engine.transcribe(&text_only, &transcriber, &request(), None),
        Err(AiError::Configuration(_))
    ));

    let mut other_model = request();
    other_model.model = "autre-modele".to_owned();
    assert!(matches!(
        engine.transcribe(&profile(), &transcriber, &other_model, None),
        Err(AiError::Configuration(_))
    ));

    let mut invalid = request();
    invalid.audio.mime_type = "text/plain".to_owned();
    assert!(matches!(
        engine.transcribe(&profile(), &transcriber, &invalid, None),
        Err(AiError::Provider(LlmError::InvalidRequest(_)))
    ));
    assert_eq!(transcriber.calls(), 0);
    Ok(())
}

#[test]
fn a_response_for_another_profile_or_model_is_rejected() -> TestResult {
    let (engine, _) = engine()?;
    let mut foreign = response();
    foreign.provider_profile_id = "autre".to_owned();
    let transcriber = ScriptedTranscriber::new([Ok(foreign)]);
    let error = engine.transcribe(&profile(), &transcriber, &request(), None).err();
    assert!(matches!(error, Some(AiError::Provider(LlmError::InvalidResponse(_)))));
    Ok(())
}

struct StaticSecret;

impl CredentialResolver for StaticSecret {
    fn resolve(&self, profile: &ProviderProfile) -> Result<Option<String>, ProviderConfigError> {
        match &profile.credential_env {
            Some(variable) if variable == "TEST_ABSENT_KEY" => {
                Err(ProviderConfigError::MissingProviderCredential(profile.id.clone()))
            }
            Some(_) => Ok(Some("test-secret".to_owned())),
            None => Ok(None),
        }
    }
}

fn facade(
    profiles: Vec<ProviderProfile>,
    default: Option<&str>,
) -> Result<(AiEngine, Arc<AiUsageStore>), Box<dyn Error>> {
    let mut config = AiConfig::default();
    for profile in profiles {
        config.providers.upsert(profile)?;
    }
    if let Some(default) = default {
        config.providers.set_default_for(AiCapability::Transcription, default)?;
    }
    let usage_store = Arc::new(AiUsageStore::open_in_memory()?);
    let engine = AiEngine::from_parts(AiEngineParts {
        config,
        credentials: Arc::new(StaticSecret),
        runtime_manager: ProviderRuntimeManager::new(),
        usage_store: Arc::clone(&usage_store),
    })?;
    Ok((engine, usage_store))
}

fn input(profile: AiProfileSelection) -> AiTranscriptionInput<'static> {
    AiTranscriptionInput {
        profile,
        audio: audio(),
        language_codes: vec!["fr".to_owned()],
        vocabulary: vec!["Nemo".to_owned()],
        word_timestamps: false,
        cancellation: None,
    }
}

#[test]
fn engine_transcribes_over_http_with_the_transcription_default_profile() -> TestResult {
    let body = json!({
        "status": "completed",
        "steps": [{"type": "model_output", "content": [{"type": "text", "text": "Bonjour"}]}],
        "usage": {"total_input_tokens": 50, "total_output_tokens": 2}
    })
    .to_string();
    let server = ScriptedServer::spawn(vec![
        ScriptedReply {
            status: "503 Service Unavailable",
            extra_headers: "retry-after: 0\r\n",
            body: "{}".to_owned(),
        },
        ScriptedReply::json("200 OK", body),
    ])?;
    let mut asr = profile();
    asr.base_url = Some(format!("{}/v1beta", server.base_url));
    let mut text = ProviderProfile::new("texte".to_owned(), ProviderKind::Ollama, "local".into());
    text.base_url = Some("http://127.0.0.1:9".to_owned());
    let (engine, usage) = facade(vec![asr, text], Some("gemini-asr"))?;

    let outcome = engine.transcribe(input(AiProfileSelection::Default))?;
    assert_eq!(outcome.response.text, "Bonjour");
    assert_eq!(outcome.attempts, 2);
    let requests = server.finish()?;
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().all(|request| request.starts_with("POST /v1beta/interactions ")));
    assert!(requests[1].contains(&format!("\"model\":\"{MODEL}\"")));
    let rows = usage.list(&AiUsageQuery::default(), 10)?;
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.operation_id.as_deref() == Some(&outcome.operation_id)));
    assert_eq!(rows[0].reported_total_tokens, Some(52));
    Ok(())
}

#[test]
fn engine_refuses_unsupported_protocols_and_missing_keys_without_network() -> TestResult {
    let mut local = ProviderProfile::new("local".to_owned(), ProviderKind::Ollama, "m".into());
    local.capabilities = vec![AiCapability::Transcription];
    local.base_url = Some("http://127.0.0.1:9".to_owned());
    // Un protocole sans transcription audio est refusé dès la configuration.
    assert!(local.validate().is_err());
    let mut keyless = profile();
    keyless.id = "sans-cle".to_owned();
    keyless.credential_env = Some("TEST_ABSENT_KEY".to_owned());
    keyless.base_url = Some("http://127.0.0.1:9".to_owned());
    let mut second = keyless.clone();
    second.id = "sans-cle-bis".to_owned();
    let (engine, usage) = facade(vec![keyless, second], None)?;

    // Deux profils compatibles et aucun défaut : le choix doit être explicite.
    assert!(matches!(
        engine.transcribe(input(AiProfileSelection::Default)),
        Err(AiError::Configuration(_))
    ));
    assert!(matches!(
        engine.transcribe(input(AiProfileSelection::Named("inconnu".to_owned()))),
        Err(AiError::UnknownProfile(_))
    ));
    assert!(matches!(
        engine.transcribe(input(AiProfileSelection::Named("sans-cle".to_owned()))),
        Err(AiError::Provider(LlmError::MissingCredential { .. }))
    ));
    assert!(usage.list(&AiUsageQuery::default(), 10)?.is_empty());
    Ok(())
}

#[test]
fn transcription_waits_do_not_hang_when_cancelled_during_a_cooldown() -> TestResult {
    let (engine, _) = engine()?;
    let mut profile = profile();
    profile.retry_policy = fast_retry_policy(1);
    profile.runtime.cooldown_base_seconds = 60;
    profile.runtime.cooldown_max_seconds = 60;
    let failing = ScriptedTranscriber::new([Err(unavailable())]);
    assert!(engine.transcribe(&profile, &failing, &request(), None).is_err());

    // Un cooldown est maintenant actif : l'attente s'arrête dès l'annulation.
    let cancellation = AiCancellation::new();
    let canceller = cancellation.clone();
    let handle = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        canceller.cancel();
    });
    let transcriber = ScriptedTranscriber::new([Ok(response())]);
    let error = engine.transcribe(&profile, &transcriber, &request(), Some(&cancellation)).err();
    handle.join().map_err(|_| "thread d'annulation paniqué")?;
    assert!(matches!(error, Some(AiError::Cancelled)));
    assert_eq!(transcriber.calls(), 0);
    Ok(())
}
