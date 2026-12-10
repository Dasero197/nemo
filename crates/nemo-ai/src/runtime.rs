//! Gestionnaire runtime partagé pour les quotas RPM/TPM, la concurrence et le cooldown.
//!
//! Les limites RPM/TPM sont explicites et configurées par profil : Nemo ne déduit
//! jamais les quotas commerciaux d'un fournisseur. Les tokens d'une requête sont
//! estimés à partir des prompts et du schéma avec le ratio de tokenisation du profil
//! actif, puis corrigés à la hausse lorsque le fournisseur expose un usage réel.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use crate::{
    LlmError, LlmProvider, ProviderCapabilities, ProviderTokenBudgetRatios, ProviderRuntimeConfig,
    RetryPolicy, RetryStats, RetryingProvider, StructuredRequest, StructuredResponse, TokenUsage,
};

const RATE_WINDOW: Duration = Duration::from_secs(60);
const CONCURRENCY_WAKE_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy)]
struct WindowRecord {
    id: u64,
    started_at: Instant,
    tokens: u64,
}

#[derive(Debug, Default)]
struct ProviderState {
    window: VecDeque<WindowRecord>,
    active_requests: u32,
    cooldown_until: Option<Instant>,
    consecutive_failures: u32,
}

struct RuntimeManagerInner {
    states: Mutex<HashMap<String, ProviderState>>,
    changed: Condvar,
    next_record_id: AtomicU64,
}

/// État runtime partagé entre tous les appels qui utilisent le même profil.
#[derive(Clone)]
pub struct ProviderRuntimeManager {
    inner: Arc<RuntimeManagerInner>,
}

impl Default for ProviderRuntimeManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ProviderRuntimeManager {
    /// Crée un gestionnaire isolé, utile aux tests et aux applications multi-tenant.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(RuntimeManagerInner {
                states: Mutex::new(HashMap::new()),
                changed: Condvar::new(),
                next_record_id: AtomicU64::new(1),
            }),
        }
    }

    /// Gestionnaire partagé à l'échelle du processus Nemo.
    #[must_use]
    pub fn global() -> Self {
        static GLOBAL: OnceLock<ProviderRuntimeManager> = OnceLock::new();
        GLOBAL.get_or_init(Self::new).clone()
    }

    /// Durée de cooldown restante, sans exposer les détails des erreurs fournisseur.
    #[must_use]
    pub fn cooldown_remaining(&self, profile_id: &str) -> Option<Duration> {
        let states = self.inner.states.lock().ok()?;
        let state = states.get(profile_id)?;
        state.cooldown_until.and_then(|until| {
            let remaining = until.saturating_duration_since(Instant::now());
            (!remaining.is_zero()).then_some(remaining)
        })
    }

    /// Attend une place de concurrence et une capacité RPM/TPM avant un appel.
    fn acquire(
        &self,
        profile_id: &str,
        config: &ProviderRuntimeConfig,
        estimated_tokens: u64,
    ) -> Result<RuntimePermit, LlmError> {
        config.validate().map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
        if profile_id.trim().is_empty() || profile_id.len() > 64 {
            return Err(LlmError::InvalidRequest(
                "identifiant de profil runtime invalide".to_owned(),
            ));
        }
        if let Some(limit) = config.max_tokens_per_minute {
            if estimated_tokens > limit {
                return Err(LlmError::ProviderQuotaExceeded {
                    quota: "TPM",
                    requested: estimated_tokens,
                    limit,
                });
            }
        }

        loop {
            let now = Instant::now();
            let mut states = self.inner.states.lock().map_err(|_| {
                LlmError::Provider("verrou du gestionnaire runtime indisponible".to_owned())
            })?;
            let state = states.entry(profile_id.to_owned()).or_default();
            prune_window(state, now);

            if let Some(until) = state.cooldown_until {
                if until > now {
                    let retry_after_ms = u64::try_from(until.duration_since(now).as_millis())
                        .unwrap_or(u64::MAX)
                        .max(1);
                    return Err(LlmError::ProviderCoolingDown {
                        profile_id: profile_id.to_owned(),
                        retry_after_ms,
                    });
                }
                state.cooldown_until = None;
            }

            let rate_wait = rate_limit_wait(state, config, estimated_tokens, now);
            let concurrency_full = state.active_requests >= config.max_concurrent_requests;
            if rate_wait.is_none() && !concurrency_full {
                let record_id = if config.max_requests_per_minute.is_some()
                    || config.max_tokens_per_minute.is_some()
                {
                    let id = self.inner.next_record_id.fetch_add(1, Ordering::Relaxed);
                    state.window.push_back(WindowRecord {
                        id,
                        started_at: now,
                        tokens: estimated_tokens,
                    });
                    Some(id)
                } else {
                    None
                };
                state.active_requests = state.active_requests.saturating_add(1);
                drop(states);
                return Ok(RuntimePermit {
                    inner: Arc::clone(&self.inner),
                    profile_id: profile_id.to_owned(),
                    record_id,
                });
            }

            let wait = rate_wait.unwrap_or(CONCURRENCY_WAKE_INTERVAL);
            let wait = wait.clamp(Duration::from_millis(1), CONCURRENCY_WAKE_INTERVAL);
            drop(self.inner.changed.wait_timeout(states, wait).map_err(|_| {
                LlmError::Provider("verrou du gestionnaire runtime indisponible".to_owned())
            })?);
        }
    }

    /// Enregistre la réussite et réinitialise le cooldown exponentiel du profil.
    pub(crate) fn record_success(&self, profile_id: &str) {
        if let Ok(mut states) = self.inner.states.lock() {
            if let Some(state) = states.get_mut(profile_id) {
                state.consecutive_failures = 0;
                state.cooldown_until = None;
            }
        }
        self.inner.changed.notify_all();
    }

    /// Active un cooldown seulement après l'épuisement des retries d'un profil.
    pub(crate) fn record_failure(
        &self,
        profile_id: &str,
        config: &ProviderRuntimeConfig,
        error: &LlmError,
    ) {
        if !is_cooldown_failure(error) {
            return;
        }
        let Ok(mut states) = self.inner.states.lock() else {
            return;
        };
        let state = states.entry(profile_id.to_owned()).or_default();
        state.consecutive_failures = state.consecutive_failures.saturating_add(1);
        let exponent = state.consecutive_failures.saturating_sub(1).min(31);
        let multiplier = 1_u64.checked_shl(exponent).unwrap_or(u64::MAX);
        let local_seconds = config
            .cooldown_base_seconds
            .saturating_mul(multiplier)
            .min(config.cooldown_max_seconds);
        let server_seconds = error.retry_after().map_or(0, |duration| duration.as_secs());
        // Retry-After est honoré jusqu'à 24 h, même si le cooldown local est plus court.
        let cooldown_seconds = local_seconds.max(server_seconds.min(86_400));
        state.cooldown_until = Some(Instant::now() + Duration::from_secs(cooldown_seconds));
        drop(states);
        self.inner.changed.notify_all();
    }
}

fn is_cooldown_failure(error: &LlmError) -> bool {
    matches!(
        error,
        LlmError::Timeout
            | LlmError::Transport(_)
            | LlmError::ProviderHttpStatus {
                status: 401 | 403 | 408 | 425 | 429 | 500 | 502 | 503 | 504,
                ..
            }
    )
}

fn prune_window(state: &mut ProviderState, now: Instant) {
    while state
        .window
        .front()
        .is_some_and(|record| now.saturating_duration_since(record.started_at) >= RATE_WINDOW)
    {
        state.window.pop_front();
    }
}

fn rate_limit_wait(
    state: &ProviderState,
    config: &ProviderRuntimeConfig,
    requested_tokens: u64,
    now: Instant,
) -> Option<Duration> {
    let mut wait_until: Option<Instant> = None;

    if config
        .max_requests_per_minute
        .is_some_and(|limit| u32::try_from(state.window.len()).unwrap_or(u32::MAX) >= limit)
    {
        if let Some(oldest) = state.window.front() {
            wait_until = Some(oldest.started_at + RATE_WINDOW);
        }
    }

    if let Some(limit) = config.max_tokens_per_minute {
        let current_tokens =
            state.window.iter().fold(0_u64, |total, record| total.saturating_add(record.tokens));
        if current_tokens.saturating_add(requested_tokens) > limit {
            let mut remaining = current_tokens.saturating_add(requested_tokens);
            for record in &state.window {
                remaining = remaining.saturating_sub(record.tokens);
                if remaining <= limit {
                    let candidate = record.started_at + RATE_WINDOW;
                    wait_until =
                        Some(wait_until.map_or(candidate, |current| current.max(candidate)));
                    break;
                }
            }
        }
    }

    wait_until.map(|until| until.saturating_duration_since(now))
}

fn estimate_request_tokens(
    request: &StructuredRequest,
    ratios: &ProviderTokenBudgetRatios,
) -> u64 {
    let schema = request.response_schema.to_string();
    let prompt_bytes = request
        .system_prompt
        .len()
        .saturating_add(request.user_prompt.len())
        .saturating_add(schema.len());
    ratios
        .estimate_tokens_for_bytes(prompt_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(u64::from(request.max_output_tokens))
}

struct RuntimePermit {
    inner: Arc<RuntimeManagerInner>,
    profile_id: String,
    record_id: Option<u64>,
}

impl RuntimePermit {
    fn finish(&self, usage: Option<TokenUsage>) {
        let Some(actual_tokens) = usage.and_then(|usage| usage.total_tokens) else {
            return;
        };
        let Ok(mut states) = self.inner.states.lock() else {
            return;
        };
        let Some(state) = states.get_mut(&self.profile_id) else {
            return;
        };
        let Some(record_id) = self.record_id else {
            return;
        };
        if let Some(record) = state.window.iter_mut().find(|record| record.id == record_id) {
            // Ne jamais sous-compter une estimation déjà réservée.
            record.tokens = record.tokens.max(actual_tokens);
        }
    }
}

impl Drop for RuntimePermit {
    fn drop(&mut self) {
        if let Ok(mut states) = self.inner.states.lock() {
            if let Some(state) = states.get_mut(&self.profile_id) {
                state.active_requests = state.active_requests.saturating_sub(1);
            }
        }
        self.inner.changed.notify_all();
    }
}

/// Décorateur qui réserve RPM/TPM et une place de concurrence par tentative HTTP.
pub struct QuotaManagedProvider<'a> {
    inner: &'a dyn LlmProvider,
    profile_id: String,
    config: ProviderRuntimeConfig,
    token_budget_ratios: ProviderTokenBudgetRatios,
    manager: ProviderRuntimeManager,
}

impl<'a> QuotaManagedProvider<'a> {
    pub fn new(
        inner: &'a dyn LlmProvider,
        profile_id: impl Into<String>,
        config: ProviderRuntimeConfig,
        manager: ProviderRuntimeManager,
    ) -> Result<Self, LlmError> {
        Self::new_with_token_budget_ratios(
            inner,
            profile_id,
            config,
            ProviderTokenBudgetRatios::default(),
            manager,
        )
    }

    /// Construit une limite TPM utilisant l'estimateur du profil fournisseur actif.
    pub fn new_with_token_budget_ratios(
        inner: &'a dyn LlmProvider,
        profile_id: impl Into<String>,
        config: ProviderRuntimeConfig,
        token_budget_ratios: ProviderTokenBudgetRatios,
        manager: ProviderRuntimeManager,
    ) -> Result<Self, LlmError> {
        config.validate().map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
        token_budget_ratios
            .validate()
            .map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
        Ok(Self { inner, profile_id: profile_id.into(), config, token_budget_ratios, manager })
    }
}

impl LlmProvider for QuotaManagedProvider<'_> {
    fn id(&self) -> &'static str {
        self.inner.id()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.inner.capabilities()
    }

    fn structured_output_mode(&self) -> Option<crate::ProviderStructuredOutputMode> {
        self.inner.structured_output_mode()
    }

    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        request.validate()?;
        let estimated_tokens = estimate_request_tokens(request, &self.token_budget_ratios);
        let permit = self.manager.acquire(&self.profile_id, &self.config, estimated_tokens)?;
        let result = self.inner.generate_structured(request);
        if let Ok(response) = &result {
            permit.finish(response.usage);
        }
        result
    }

    fn validate_response(
        &self,
        response: &StructuredResponse,
        requested_model: &str,
    ) -> Result<(), LlmError> {
        self.inner.validate_response(response, requested_model)
    }

    fn retry_stats(&self) -> RetryStats {
        self.inner.retry_stats()
    }

    fn provider_profiles_used(&self) -> Vec<String> {
        self.inner.provider_profiles_used()
    }

    fn routing_signature(&self) -> Option<String> {
        self.inner.routing_signature()
    }
}

/// Décorateur complet pour un profil sans chaîne fallback : quotas par tentative,
/// retry par profil et cooldown après épuisement des retries.
pub struct ManagedProvider<'a> {
    inner: &'a dyn LlmProvider,
    profile_id: String,
    runtime: ProviderRuntimeConfig,
    retry_policy: RetryPolicy,
    token_budget_ratios: ProviderTokenBudgetRatios,
    manager: ProviderRuntimeManager,
    stats: Mutex<RetryStats>,
    used: Mutex<bool>,
}

impl<'a> ManagedProvider<'a> {
    pub fn new(
        inner: &'a dyn LlmProvider,
        profile_id: impl Into<String>,
        runtime: ProviderRuntimeConfig,
        retry_policy: RetryPolicy,
        manager: ProviderRuntimeManager,
    ) -> Result<Self, LlmError> {
        Self::new_with_token_budget_ratios(
            inner,
            profile_id,
            runtime,
            retry_policy,
            ProviderTokenBudgetRatios::default(),
            manager,
        )
    }

    /// Construit le décorateur avec les ratios propres au profil actif.
    pub fn new_with_token_budget_ratios(
        inner: &'a dyn LlmProvider,
        profile_id: impl Into<String>,
        runtime: ProviderRuntimeConfig,
        retry_policy: RetryPolicy,
        token_budget_ratios: ProviderTokenBudgetRatios,
        manager: ProviderRuntimeManager,
    ) -> Result<Self, LlmError> {
        runtime.validate().map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
        retry_policy.validate().map_err(LlmError::InvalidRequest)?;
        token_budget_ratios
            .validate()
            .map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
        Ok(Self {
            inner,
            profile_id: profile_id.into(),
            runtime,
            retry_policy,
            token_budget_ratios,
            manager,
            stats: Mutex::new(RetryStats::default()),
            used: Mutex::new(false),
        })
    }
}

impl LlmProvider for ManagedProvider<'_> {
    fn id(&self) -> &'static str {
        self.inner.id()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.inner.capabilities()
    }

    fn structured_output_mode(&self) -> Option<crate::ProviderStructuredOutputMode> {
        self.inner.structured_output_mode()
    }

    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        if let Some(remaining) = self.manager.cooldown_remaining(&self.profile_id) {
            return Err(LlmError::ProviderCoolingDown {
                profile_id: self.profile_id.clone(),
                retry_after_ms: u64::try_from(remaining.as_millis()).unwrap_or(u64::MAX).max(1),
            });
        }
        let limited = QuotaManagedProvider::new_with_token_budget_ratios(
            self.inner,
            self.profile_id.clone(),
            self.runtime.clone(),
            self.token_budget_ratios.clone(),
            self.manager.clone(),
        )?;
        let retrying = RetryingProvider::new(&limited, self.retry_policy)?;
        let result = retrying.generate_structured(request);
        let retry_stats = retrying.stats();
        if let Ok(mut stats) = self.stats.lock() {
            stats.attempts = stats.attempts.saturating_add(retry_stats.attempts);
            stats.retries = stats.retries.saturating_add(retry_stats.retries);
        }
        match &result {
            Ok(_) => {
                self.manager.record_success(&self.profile_id);
                if let Ok(mut used) = self.used.lock() {
                    *used = true;
                }
            }
            Err(error) => self.manager.record_failure(&self.profile_id, &self.runtime, error),
        }
        result
    }

    fn validate_response(
        &self,
        response: &StructuredResponse,
        requested_model: &str,
    ) -> Result<(), LlmError> {
        self.inner.validate_response(response, requested_model)
    }

    fn manages_retry_policy(&self) -> bool {
        true
    }

    fn retry_stats(&self) -> RetryStats {
        self.stats.lock().map_or_else(|_| RetryStats::default(), |stats| *stats)
    }

    fn provider_profiles_used(&self) -> Vec<String> {
        if self.used.lock().is_ok_and(|used| *used) {
            vec![self.profile_id.clone()]
        } else {
            Vec::new()
        }
    }

    fn routing_signature(&self) -> Option<String> {
        self.inner.routing_signature()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use std::{
        collections::VecDeque,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        thread,
        time::Duration,
    };

    use super::{
        ManagedProvider, ProviderRuntimeManager, ProviderState, QuotaManagedProvider, WindowRecord,
        estimate_request_tokens, rate_limit_wait,
    };
    use crate::{
        LlmError, LlmProvider, ProviderCapabilities, ProviderTokenBudgetRatios,
        ProviderRuntimeConfig, RetryPolicy, StructuredRequest, StructuredResponse, TokenUsage,
    };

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
        let now = std::time::Instant::now();
        let mut state = ProviderState::default();
        state.window.push_back(WindowRecord {
            id: 1,
            started_at: now - Duration::from_secs(30),
            tokens: 10,
        });
        let config = ProviderRuntimeConfig {
            max_requests_per_minute: Some(1),
            ..ProviderRuntimeConfig::default()
        };
        let wait = rate_limit_wait(&state, &config, 1, now);
        assert!(wait.is_some_and(|duration| duration >= Duration::from_secs(29)));
        assert!(wait.is_some_and(|duration| duration <= Duration::from_secs(30)));
    }

    #[test]
    fn tpm_window_releases_only_the_oldest_records_needed() {
        let now = std::time::Instant::now();
        let mut state = ProviderState::default();
        state.window.push_back(WindowRecord {
            id: 1,
            started_at: now - Duration::from_secs(50),
            tokens: 40,
        });
        state.window.push_back(WindowRecord {
            id: 2,
            started_at: now - Duration::from_secs(10),
            tokens: 40,
        });
        let config = ProviderRuntimeConfig {
            max_tokens_per_minute: Some(100),
            ..ProviderRuntimeConfig::default()
        };
        let wait = rate_limit_wait(&state, &config, 50, now).expect("TPM wait");
        assert!(wait >= Duration::from_secs(9));
        assert!(wait <= Duration::from_secs(10));
    }

    #[test]
    fn rejects_a_single_request_larger_than_the_tpm_quota() {
        let provider = ScriptedProvider::new([Ok(response())]);
        let config = ProviderRuntimeConfig {
            max_tokens_per_minute: Some(1),
            ..ProviderRuntimeConfig::default()
        };
        let limited = QuotaManagedProvider::new(
            &provider,
            "profile-tpm",
            config,
            ProviderRuntimeManager::new(),
        )
        .expect("managed");
        assert!(matches!(
            limited.generate_structured(&request()),
            Err(LlmError::ProviderQuotaExceeded { quota: "TPM", .. })
        ));
        assert_eq!(provider.calls(), 0);
    }

    #[test]
    fn cooldown_blocks_a_profile_until_successful_recovery_period() {
        let manager = ProviderRuntimeManager::new();
        let config = ProviderRuntimeConfig::default();
        manager.record_failure(
            "profile-cooldown",
            &config,
            &LlmError::ProviderHttpStatus {
                status: 503,
                retry_after: None,
                message: "private body".to_owned(),
            },
        );
        assert!(manager.cooldown_remaining("profile-cooldown").is_some());
        let provider = ScriptedProvider::new([Ok(response())]);
        let limited = QuotaManagedProvider::new(&provider, "profile-cooldown", config, manager)
            .expect("managed");
        assert!(matches!(
            limited.generate_structured(&request()),
            Err(LlmError::ProviderCoolingDown { .. })
        ));
        assert_eq!(provider.calls(), 0);
    }

    #[test]
    fn concurrency_limit_serializes_calls_for_one_profile() {
        let provider = Arc::new(ScriptedProvider::new([Ok(response()), Ok(response())]));
        let manager = ProviderRuntimeManager::new();
        let config = ProviderRuntimeConfig {
            max_concurrent_requests: 1,
            ..ProviderRuntimeConfig::default()
        };
        let mut threads = Vec::new();
        for _ in 0..2 {
            let provider = Arc::clone(&provider);
            let manager = manager.clone();
            let config = config.clone();
            threads.push(thread::spawn(move || {
                let limited = QuotaManagedProvider::new(
                    provider.as_ref(),
                    "profile-concurrency",
                    config,
                    manager,
                )
                .expect("managed");
                limited.generate_structured(&request()).expect("generation");
            }));
        }
        for handle in threads {
            handle.join().expect("thread");
        }
        assert_eq!(provider.max_active.load(Ordering::SeqCst), 1);
        assert_eq!(provider.calls(), 2);
    }

    #[test]
    fn managed_provider_applies_retry_and_reports_stats() {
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
        )
        .expect("managed");
        assert!(managed.generate_structured(&request()).is_ok());
        assert_eq!(managed.retry_stats().attempts, 2);
        assert_eq!(managed.retry_stats().retries, 1);
        assert_eq!(managed.provider_profiles_used(), vec!["profile-retry".to_owned()]);
    }
}
