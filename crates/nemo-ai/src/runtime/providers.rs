//! Fournisseurs soumis au runtime : réservation de quota et suivi des tentatives.
use std::{sync::Mutex, time::Instant};

use super::ledger::{CooldownMode, ProviderRuntimeManager};
use crate::{
    AiCallObserver, AttemptReport, LlmError, LlmProvider, NoopCallObserver, ProviderCapabilities,
    ProviderRuntimeConfig, ProviderTokenBudgetRatios, RetryPolicy, RetryStats, RetryingProvider,
    StructuredRequest, StructuredResponse,
};

/// Tokens d'entrée estimés (instructions, prompt et schéma), sans la sortie.
pub(super) fn estimate_input_tokens(
    request: &StructuredRequest,
    ratios: &ProviderTokenBudgetRatios,
) -> u64 {
    let schema = request.response_schema.to_string();
    let prompt_bytes = request
        .system_prompt
        .len()
        .saturating_add(request.user_prompt.len())
        .saturating_add(schema.len());
    ratios.estimate_tokens_for_bytes(prompt_bytes).unwrap_or(u64::MAX)
}

/// Tokens réservés auprès des quotas : entrée estimée plus sortie maximale demandée.
pub(super) fn estimate_request_tokens(
    request: &StructuredRequest,
    ratios: &ProviderTokenBudgetRatios,
) -> u64 {
    estimate_input_tokens(request, ratios).saturating_add(u64::from(request.max_output_tokens))
}

/// Décorateur qui réserve les quotas et une place de concurrence par tentative
/// HTTP, puis rapporte la tentative à l'observateur.
pub struct QuotaManagedProvider<'a> {
    inner: &'a dyn LlmProvider,
    profile_id: String,
    config: ProviderRuntimeConfig,
    token_budget_ratios: ProviderTokenBudgetRatios,
    manager: ProviderRuntimeManager,
    cooldown_mode: CooldownMode,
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
        Ok(Self {
            inner,
            profile_id: profile_id.into(),
            config,
            token_budget_ratios,
            manager,
            cooldown_mode: CooldownMode::Fail,
        })
    }

    /// Choisit d'attendre ou d'échouer pendant un cooldown actif.
    #[must_use]
    pub fn with_cooldown_mode(mut self, mode: CooldownMode) -> Self {
        self.cooldown_mode = mode;
        self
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
        self.generate_structured_observed(request, &NoopCallObserver)
    }

    fn generate_structured_observed(
        &self,
        request: &StructuredRequest,
        observer: &dyn AiCallObserver,
    ) -> Result<StructuredResponse, LlmError> {
        request.validate()?;
        let estimated_input_tokens = estimate_input_tokens(request, &self.token_budget_ratios);
        let estimated_tokens = estimate_request_tokens(request, &self.token_budget_ratios);
        let permit = self.manager.acquire(
            &self.profile_id,
            &self.config,
            estimated_tokens,
            self.cooldown_mode,
            observer,
        )?;
        let started = Instant::now();
        let result = self.inner.generate_structured_observed(request, observer);
        let duration = started.elapsed();
        if let Ok(response) = &result {
            permit.finish(response.usage);
        }
        observer.attempt_finished(&AttemptReport {
            profile_id: self.profile_id.clone(),
            provider_kind: self.inner.id(),
            model: request.model.clone(),
            estimated_input_tokens,
            reserved_output_tokens: u64::from(request.max_output_tokens),
            usage: result.as_ref().ok().and_then(|response| response.usage),
            duration,
            quota_wait: permit.quota_wait,
            failure_code: result.as_ref().err().map(LlmError::safe_failure_code),
            finish_reason: result.as_ref().ok().and_then(|response| response.finish_reason.clone()),
        });
        drop(permit);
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
/// retry par profil et cooldown après épuisement des retries. Sans route
/// alternative, un cooldown actif est attendu plutôt que transformé en échec.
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
        self.generate_structured_observed(request, &NoopCallObserver)
    }

    fn generate_structured_observed(
        &self,
        request: &StructuredRequest,
        observer: &dyn AiCallObserver,
    ) -> Result<StructuredResponse, LlmError> {
        let limited = QuotaManagedProvider::new_with_token_budget_ratios(
            self.inner,
            self.profile_id.clone(),
            self.runtime.clone(),
            self.token_budget_ratios.clone(),
            self.manager.clone(),
        )?
        .with_cooldown_mode(CooldownMode::Wait);
        let retrying = RetryingProvider::new(&limited, self.retry_policy)?;
        let result = retrying.generate_structured_observed(request, observer);
        let retry_stats = retrying.stats();
        if let Ok(mut stats) = self.stats.lock() {
            stats.attempts = stats.attempts.saturating_add(retry_stats.attempts);
            stats.retries = stats.retries.saturating_add(retry_stats.retries);
        }
        match &result {
            Ok(_) => {
                self.manager.record_success(&self.profile_id, &self.runtime);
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
