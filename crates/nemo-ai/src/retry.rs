//! Retry policy and transparent wrapper for transient LLM provider failures.
//!
//! Retries are deliberately limited to timeouts, transport failures and a small
//! allowlist of transient HTTP statuses. Invalid requests, authentication failures
//! and invalid model responses are never retried automatically.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};

use rand::RngExt;
use serde::{Deserialize, Serialize};

use crate::{LlmError, LlmProvider, ProviderCapabilities, StructuredRequest, StructuredResponse};

/// Politique non secrète, persistée dans chaque profil fournisseur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RetryPolicy {
    /// Nombre total d'appels, tentative initiale incluse.
    pub max_attempts: u8,
    /// Délai exponentiel de base avant jitter.
    pub base_delay_ms: u64,
    /// Plafond du délai exponentiel local.
    pub max_delay_ms: u64,
    /// Durée maximale de Retry-After acceptée pour un retry dans le même fournisseur.
    pub max_retry_after_seconds: u64,
    /// Jitter négatif en pourcentage du délai exponentiel (0 à 50).
    pub jitter_percent: u8,
}

/// Plus grande valeur qu'un entier TOML peut porter.
const MAX_RETRY_LIMIT: u64 = i64::MAX as u64;

/// Tranche d'attente entre deux contrôles d'annulation pendant un retry.
const RETRY_SLEEP_SLICE: Duration = Duration::from_secs(1);

impl Default for RetryPolicy {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().ai.retry;
        Self {
            max_attempts: defaults.max_attempts,
            base_delay_ms: defaults.base_delay_ms,
            max_delay_ms: defaults.max_delay_ms,
            max_retry_after_seconds: defaults.max_retry_after_seconds,
            jitter_percent: defaults.jitter_percent,
        }
    }
}

impl RetryPolicy {
    /// Valide les paramètres pour éviter les boucles, attentes ou débits excessifs.
    pub fn validate(&self) -> Result<(), String> {
        if self.max_attempts == 0 {
            return Err(
                "--max-attempts (retry.max_attempts) doit être au moins 1, reçu 0".to_owned()
            );
        }
        if self.base_delay_ms == 0 {
            return Err(
                "--base-delay-ms (retry.base_delay_ms) doit être strictement positif, reçu 0"
                    .to_owned(),
            );
        }
        if self.base_delay_ms > self.max_delay_ms {
            return Err(format!(
                "--base-delay-ms (retry.base_delay_ms) ne peut pas dépasser --max-delay-ms (retry.max_delay_ms) : reçu {} ms et {} ms",
                self.base_delay_ms, self.max_delay_ms
            ));
        }
        // TOML ne lit pas d'entier au-delà de `i64::MAX` : une valeur plus grande
        // écrirait un fichier que plus aucune commande ne peut relire.
        for (option, name, value) in [
            ("--base-delay-ms", "base_delay_ms", self.base_delay_ms),
            ("--max-delay-ms", "max_delay_ms", self.max_delay_ms),
            ("--max-retry-after-seconds", "max_retry_after_seconds", self.max_retry_after_seconds),
        ] {
            if value > MAX_RETRY_LIMIT {
                return Err(format!(
                    "{option} (retry.{name}) ne peut pas dépasser {MAX_RETRY_LIMIT}, reçu {value}"
                ));
            }
        }
        if self.jitter_percent > 50 {
            return Err(format!(
                "--jitter-percent (retry.jitter_percent) doit être compris entre 0 et 50, reçu {}",
                self.jitter_percent
            ));
        }
        Ok(())
    }
}

/// Statistiques agrégées des appels effectués par un wrapper de retry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetryStats {
    pub attempts: u64,
    pub retries: u64,
    #[serde(default)]
    pub failovers: u64,
}

/// Abstraction de l'attente, injectable afin de tester les retries sans temporisation.
pub trait RetrySleeper: Send + Sync {
    fn sleep(&self, duration: Duration);
}

#[derive(Debug, Clone, Copy, Default)]
struct ThreadRetrySleeper;

impl RetrySleeper for ThreadRetrySleeper {
    fn sleep(&self, duration: Duration) {
        thread::sleep(duration);
    }
}

/// Décore un fournisseur sans changer son identité ni ses capacités.
pub struct RetryingProvider<'a> {
    inner: &'a dyn LlmProvider,
    policy: RetryPolicy,
    sleeper: Arc<dyn RetrySleeper>,
    attempts: AtomicU64,
    retries: AtomicU64,
}

impl<'a> RetryingProvider<'a> {
    pub fn new(inner: &'a dyn LlmProvider, policy: RetryPolicy) -> Result<Self, LlmError> {
        Self::with_sleeper(inner, policy, Arc::new(ThreadRetrySleeper))
    }

    /// Constructeur public avec sleeper injectable, principalement utile aux intégrateurs.
    pub fn with_sleeper(
        inner: &'a dyn LlmProvider,
        policy: RetryPolicy,
        sleeper: Arc<dyn RetrySleeper>,
    ) -> Result<Self, LlmError> {
        policy.validate().map_err(LlmError::InvalidRequest)?;
        Ok(Self { inner, policy, sleeper, attempts: AtomicU64::new(0), retries: AtomicU64::new(0) })
    }

    #[must_use]
    pub fn stats(&self) -> RetryStats {
        RetryStats {
            attempts: self.attempts.load(Ordering::Relaxed),
            retries: self.retries.load(Ordering::Relaxed),
            failovers: 0,
        }
    }

    fn delay_before_retry(
        &self,
        retry_number: u8,
        retry_after: Option<Duration>,
    ) -> Option<Duration> {
        retry_delay(&self.policy, retry_number, retry_after)
    }
}

/// Délai avant le retry numéro `retry_number` (à partir de 1) : backoff
/// exponentiel borné avec jitter négatif, jamais inférieur à `Retry-After`.
/// `None` si le délai demandé par le serveur dépasse la politique : le retry
/// dans le même fournisseur est alors abandonné.
pub(crate) fn retry_delay(
    policy: &RetryPolicy,
    retry_number: u8,
    retry_after: Option<Duration>,
) -> Option<Duration> {
    if retry_after.is_some_and(|delay| delay > Duration::from_secs(policy.max_retry_after_seconds))
    {
        // Ne pas violer Retry-After en réessayant trop tôt. Le caller pourra
        // relancer plus tard ou, dans la prochaine couche, passer au fallback.
        return None;
    }

    let multiplier =
        1_u64.checked_shl(u32::from(retry_number.saturating_sub(1))).unwrap_or(u64::MAX);
    let ceiling_ms = policy.base_delay_ms.saturating_mul(multiplier).min(policy.max_delay_ms);
    let jitter_ms = ceiling_ms.saturating_mul(u64::from(policy.jitter_percent)) / 100;
    let minimum_ms = ceiling_ms.saturating_sub(jitter_ms);
    let local_delay_ms = if minimum_ms == ceiling_ms {
        ceiling_ms
    } else {
        rand::rng().random_range(minimum_ms..=ceiling_ms)
    };
    let local_delay = Duration::from_millis(local_delay_ms);
    Some(retry_after.map_or(local_delay, |server_delay| server_delay.max(local_delay)))
}

impl LlmProvider for RetryingProvider<'_> {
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
        self.generate_structured_observed(request, &crate::NoopCallObserver)
    }

    fn generate_structured_observed(
        &self,
        request: &StructuredRequest,
        observer: &dyn crate::AiCallObserver,
    ) -> Result<StructuredResponse, LlmError> {
        request.validate()?;
        let span = tracing::debug_span!(
            "llm_retry_policy",
            provider = self.inner.id(),
            model = %request.model,
            prompt_version = %request.prompt_version,
            max_attempts = self.policy.max_attempts,
        );
        let _entered = span.enter();
        for attempt in 1..=self.policy.max_attempts {
            self.attempts.fetch_add(1, Ordering::Relaxed);
            tracing::debug!(attempt = u64::from(attempt), "tentative fournisseur");
            if observer.is_cancelled() {
                return Err(LlmError::Cancelled);
            }
            match self.inner.generate_structured_observed(request, observer) {
                Ok(response) => {
                    tracing::info!(attempt = u64::from(attempt), "génération fournisseur réussie");
                    return Ok(response);
                }
                Err(error) => {
                    let retryable = error.is_retryable();
                    if attempt >= self.policy.max_attempts || !retryable {
                        tracing::warn!(
                            attempt = u64::from(attempt),
                            retryable,
                            "échec fournisseur sans nouvelle tentative"
                        );
                        return Err(error);
                    }
                    let Some(delay) = self.delay_before_retry(attempt, error.retry_after()) else {
                        tracing::warn!(
                            attempt = u64::from(attempt),
                            retryable,
                            "politique de retry épuisée"
                        );
                        return Err(error);
                    };
                    self.retries.fetch_add(1, Ordering::Relaxed);
                    let retry_delay_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX);
                    tracing::warn!(
                        attempt = u64::from(attempt),
                        retry_delay_ms,
                        "nouvelle tentative fournisseur planifiée"
                    );
                    observer.retry_scheduled(&crate::RetryNotice {
                        model: request.model.clone(),
                        failed_attempt: u32::from(attempt),
                        delay,
                        failure_code: error.safe_failure_code(),
                    });
                    // Attente par tranches : une annulation n'attend pas la fin
                    // d'un long `Retry-After`.
                    let mut remaining = delay;
                    while !remaining.is_zero() {
                        if observer.is_cancelled() {
                            return Err(LlmError::Cancelled);
                        }
                        let slice = remaining.min(RETRY_SLEEP_SLICE);
                        self.sleeper.sleep(slice);
                        remaining = remaining.saturating_sub(slice);
                    }
                }
            }
        }
        Err(LlmError::InvalidRequest(
            "la politique de retry n'a permis aucune tentative".to_owned(),
        ))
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
        self.stats()
    }

    fn provider_profiles_used(&self) -> Vec<String> {
        self.inner.provider_profiles_used()
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::VecDeque,
        sync::{Arc, Mutex},
        time::Duration,
    };

    use super::{RetryPolicy, RetrySleeper, RetryingProvider};
    use crate::{
        LlmError, LlmProvider, ProviderCapabilities, StructuredRequest, StructuredResponse,
    };

    #[derive(Default)]
    struct RecordingSleeper(Mutex<Vec<Duration>>);

    impl RetrySleeper for RecordingSleeper {
        fn sleep(&self, duration: Duration) {
            if let Ok(mut durations) = self.0.lock() {
                durations.push(duration);
            }
        }
    }

    struct ScriptedProvider {
        outcomes: Mutex<VecDeque<Result<StructuredResponse, LlmError>>>,
        calls: Mutex<usize>,
    }

    impl ScriptedProvider {
        fn new(outcomes: impl IntoIterator<Item = Result<StructuredResponse, LlmError>>) -> Self {
            Self { outcomes: Mutex::new(outcomes.into_iter().collect()), calls: Mutex::new(0) }
        }

        fn calls(&self) -> usize {
            self.calls.lock().map_or(0, |calls| *calls)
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
                max_context_tokens: Some(16_000),
            }
        }

        fn generate_structured(
            &self,
            _request: &StructuredRequest,
        ) -> Result<StructuredResponse, LlmError> {
            if let Ok(mut calls) = self.calls.lock() {
                *calls += 1;
            }
            self.outcomes
                .lock()
                .map_err(|_| LlmError::Transport("compteur test indisponible".to_owned()))?
                .pop_front()
                .unwrap_or_else(|| Err(LlmError::Transport("script épuisé".to_owned())))
        }
    }

    fn request() -> StructuredRequest {
        StructuredRequest {
            model: "test-model".to_owned(),
            prompt_version: "retry-test-v1".to_owned(),
            system_prompt: "system".to_owned(),
            user_prompt: "user".to_owned(),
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
            usage: None,
            finish_reason: None,
        }
    }

    fn fast_policy() -> RetryPolicy {
        RetryPolicy {
            max_attempts: 3,
            base_delay_ms: 10,
            max_delay_ms: 40,
            max_retry_after_seconds: 5,
            jitter_percent: 0,
        }
    }

    #[test]
    fn retries_transient_transport_errors_and_records_attempts()
    -> Result<(), Box<dyn std::error::Error>> {
        let inner = ScriptedProvider::new([
            Err(LlmError::Timeout),
            Err(LlmError::Transport("transient".to_owned())),
            Ok(response()),
        ]);
        let sleeper = Arc::new(RecordingSleeper::default());
        let provider = RetryingProvider::with_sleeper(&inner, fast_policy(), sleeper.clone())?;

        assert!(provider.generate_structured(&request()).is_ok());
        assert_eq!(inner.calls(), 3);
        assert_eq!(provider.stats().attempts, 3);
        assert_eq!(provider.stats().retries, 2);
        assert_eq!(sleeper.0.lock().map_or(usize::MAX, |values| values.len()), 2);
        Ok(())
    }

    #[test]
    fn retries_rate_limit_and_never_waits_less_than_retry_after()
    -> Result<(), Box<dyn std::error::Error>> {
        let inner = ScriptedProvider::new([
            Err(LlmError::ProviderHttpStatus {
                status: 429,
                retry_after: Some(Duration::from_secs(2)),
                message: "rate limited".to_owned(),
            }),
            Ok(response()),
        ]);
        let sleeper = Arc::new(RecordingSleeper::default());
        let provider = RetryingProvider::with_sleeper(&inner, fast_policy(), sleeper.clone())?;

        assert!(provider.generate_structured(&request()).is_ok());
        assert_eq!(inner.calls(), 2);
        // L'attente est découpée en tranches annulables ; leur somme fait foi.
        assert_eq!(
            sleeper.0.lock().map_or(Duration::ZERO, |values| values.iter().sum::<Duration>()),
            Duration::from_secs(2),
        );
        Ok(())
    }

    #[test]
    fn does_not_retry_authentication_or_invalid_response_errors()
    -> Result<(), Box<dyn std::error::Error>> {
        for error in [
            LlmError::ProviderHttpStatus {
                status: 401,
                retry_after: None,
                message: "unauthorized".to_owned(),
            },
            LlmError::InvalidResponse("bad JSON".to_owned()),
        ] {
            let inner = ScriptedProvider::new([Err(error)]);
            let provider = RetryingProvider::with_sleeper(
                &inner,
                fast_policy(),
                Arc::new(RecordingSleeper::default()),
            )?;
            assert!(provider.generate_structured(&request()).is_err());
            assert_eq!(inner.calls(), 1);
        }
        Ok(())
    }

    #[test]
    fn does_not_retry_when_retry_after_exceeds_policy_limit()
    -> Result<(), Box<dyn std::error::Error>> {
        let inner = ScriptedProvider::new([
            Err(LlmError::ProviderHttpStatus {
                status: 429,
                retry_after: Some(Duration::from_secs(10)),
                message: "rate limited".to_owned(),
            }),
            Ok(response()),
        ]);
        let provider = RetryingProvider::with_sleeper(
            &inner,
            fast_policy(),
            Arc::new(RecordingSleeper::default()),
        )?;

        assert!(provider.generate_structured(&request()).is_err());
        assert_eq!(inner.calls(), 1);
        Ok(())
    }

    #[test]
    fn retries_only_up_to_the_configured_attempt_limit() -> Result<(), Box<dyn std::error::Error>> {
        let inner = ScriptedProvider::new([
            Err(LlmError::Timeout),
            Err(LlmError::Timeout),
            Err(LlmError::Timeout),
            Ok(response()),
        ]);
        let provider = RetryingProvider::with_sleeper(
            &inner,
            fast_policy(),
            Arc::new(RecordingSleeper::default()),
        )?;

        assert!(provider.generate_structured(&request()).is_err());
        assert_eq!(inner.calls(), 3);
        assert_eq!(provider.stats().retries, 2);
        Ok(())
    }

    #[test]
    fn retryable_classification_is_explicit_and_does_not_include_auth_or_client_errors() {
        for status in [408, 425, 429, 500, 502, 503, 504, 529] {
            let error = LlmError::ProviderHttpStatus {
                status,
                retry_after: None,
                message: "temporary".to_owned(),
            };
            assert!(error.is_retryable());
        }
        for status in [400, 401, 403, 404, 501] {
            let error = LlmError::ProviderHttpStatus {
                status,
                retry_after: None,
                message: "permanent".to_owned(),
            };
            assert!(!error.is_retryable());
        }
    }

    #[test]
    fn retry_policy_refusals_name_one_option_and_the_received_values() {
        let refusal = |policy: RetryPolicy| policy.validate().err().unwrap_or_default();
        let base = RetryPolicy::default();
        let message = refusal(RetryPolicy { max_attempts: 0, ..base });
        assert!(message.starts_with("--max-attempts") && message.contains("reçu 0"), "{message}");
        let message = refusal(RetryPolicy { base_delay_ms: 0, ..base });
        assert!(message.starts_with("--base-delay-ms") && message.contains("reçu 0"), "{message}");
        assert!(!message.contains("--max-delay-ms"), "{message}");
        let message = refusal(RetryPolicy { base_delay_ms: 100, max_delay_ms: 10, ..base });
        assert!(
            message.contains("--max-delay-ms") && message.contains("100 ms et 10 ms"),
            "{message}"
        );
        let message = refusal(RetryPolicy { jitter_percent: 150, ..base });
        assert!(
            message.starts_with("--jitter-percent") && message.contains("reçu 150"),
            "{message}"
        );
    }

    #[test]
    fn retry_policy_rejects_zero_or_inconsistent_values() {
        assert!(RetryPolicy { max_attempts: 0, ..RetryPolicy::default() }.validate().is_err());
        assert!(RetryPolicy { max_attempts: 11, ..RetryPolicy::default() }.validate().is_ok());
        assert!(RetryPolicy { base_delay_ms: 9_000, ..RetryPolicy::default() }.validate().is_err());
        assert!(RetryPolicy { jitter_percent: 80, ..RetryPolicy::default() }.validate().is_err());
        assert!(RetryPolicy::default().validate().is_ok());
    }

    #[test]
    fn retry_values_above_the_toml_integer_range_are_refused_with_their_option() {
        let base = RetryPolicy::default();
        let too_big = i64::MAX as u64 + 1;
        for (policy, option) in [
            (RetryPolicy { max_retry_after_seconds: too_big, ..base }, "--max-retry-after-seconds"),
            (RetryPolicy { max_delay_ms: too_big, ..base }, "--max-delay-ms"),
            (
                RetryPolicy { base_delay_ms: too_big, max_delay_ms: u64::MAX, ..base },
                "--base-delay-ms",
            ),
        ] {
            let message = policy.validate().err().unwrap_or_default();
            assert!(message.starts_with(option), "{message}");
        }
        let largest = i64::MAX as u64;
        assert!(RetryPolicy { max_retry_after_seconds: largest, ..base }.validate().is_ok());
        // Une valeur acceptée doit se relire : le fichier reste lisible.
        let text = toml::to_string(&RetryPolicy { max_retry_after_seconds: largest, ..base });
        assert!(text.is_ok_and(|text| toml::from_str::<RetryPolicy>(&text).is_ok()));
    }
}
