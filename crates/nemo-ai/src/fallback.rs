//! Routage déterministe vers des profils fournisseurs de secours.
//!
//! Le fallback n'est tenté qu'après une erreur de transport/quota ou une erreur
//! d'authentification/autorisation explicitement classée. Les erreurs de requête,
//! les réponses structurées invalides et les preuves métier invalides ne déclenchent
//! jamais une seconde génération.

use std::{
    collections::BTreeSet,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use crate::{
    LlmError, LlmProvider, ProviderCapabilities, ProviderProfile, ProviderRuntimeManager,
    QuotaManagedProvider, RetryStats, RetryingProvider, StructuredRequest, StructuredResponse,
};

/// Route fournisseur prête ou temporairement indisponible.
///
/// Une route indisponible (par exemple une clé API absente) est ignorée sans
/// empêcher l'utilisation du profil principal ou des autres routes.
pub struct ProviderRoute {
    profile: ProviderProfile,
    provider: Option<Box<dyn LlmProvider>>,
}

impl ProviderRoute {
    /// Construit une route avec un adaptateur déjà configuré.
    pub fn available(
        profile: ProviderProfile,
        provider: Box<dyn LlmProvider>,
    ) -> Result<Self, LlmError> {
        profile.validate().map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
        if provider.id() != profile.kind.as_str() {
            return Err(LlmError::InvalidRequest(
                "l'adaptateur ne correspond pas au type du profil fallback".to_owned(),
            ));
        }
        let capabilities = provider.capabilities();
        if !capabilities.structured_json {
            return Err(LlmError::Unsupported(
                "un profil fallback ne prend pas en charge les sorties JSON structurées".to_owned(),
            ));
        }
        let profile_uses_json_schema = profile.effective_structured_output_mode()
            == crate::ProviderStructuredOutputMode::JsonSchema;
        if capabilities.json_schema != profile_uses_json_schema {
            return Err(LlmError::InvalidRequest(
                "le mode JSON Schema effectif du fournisseur ne correspond pas au mode déclaré dans son profil".to_owned(),
            ));
        }
        Ok(Self { profile, provider: Some(provider) })
    }

    /// Construit une route déclarée mais indisponible localement.
    ///
    /// Elle sera sautée pendant l'exécution ; aucun détail de résolution de secret
    /// n'est conservé dans les erreurs ou les artefacts.
    pub fn unavailable(profile: ProviderProfile) -> Result<Self, LlmError> {
        profile.validate().map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
        Ok(Self { profile, provider: None })
    }

    #[must_use]
    pub fn profile(&self) -> &ProviderProfile {
        &self.profile
    }
}

/// Exécute une requête sur plusieurs profils ordonnés avec leur retry individuel.
pub struct FallbackProvider {
    routes: Vec<ProviderRoute>,
    capabilities: ProviderCapabilities,
    attempts: AtomicU64,
    retries: AtomicU64,
    failovers: AtomicU64,
    used_profiles: Mutex<BTreeSet<String>>,
    runtime_manager: ProviderRuntimeManager,
}

impl FallbackProvider {
    /// Construit une chaîne avec un gestionnaire runtime isolé.
    pub fn new(routes: Vec<ProviderRoute>) -> Result<Self, LlmError> {
        Self::new_with_runtime_manager(routes, ProviderRuntimeManager::new())
    }

    /// Construit une chaîne en partageant les quotas/cooldowns du gestionnaire fourni.
    pub fn new_with_runtime_manager(
        routes: Vec<ProviderRoute>,
        runtime_manager: ProviderRuntimeManager,
    ) -> Result<Self, LlmError> {
        if routes.is_empty() {
            return Err(LlmError::InvalidRequest(
                "une chaîne fallback doit contenir au moins un profil".to_owned(),
            ));
        }
        let primary = &routes[0].profile;
        let mut identifiers = BTreeSet::new();
        let mut minimum_context = u32::MAX;
        let mut json_schema = true;
        let mut streaming = true;

        for route in &routes {
            route
                .profile
                .validate()
                .map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
            if !identifiers.insert(route.profile.id.clone()) {
                return Err(LlmError::InvalidRequest(
                    "la chaîne fallback contient un profil dupliqué".to_owned(),
                ));
            }
            let context = route.profile.max_context_tokens.ok_or_else(|| {
                // Le même refus que pour le calcul des budgets : il vaut aussi pour le profil
                // principal et nomme la commande qui déclare la limite.
                LlmError::InvalidRequest(route.profile.missing_limit_error("max_context_tokens"))
            })?;
            minimum_context = minimum_context.min(context);
            let primary_budgets = primary
                .token_budgets()
                .map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
            let route_budgets = route
                .profile
                .token_budgets()
                .map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
            if route_budgets.single_shot_input_tokens < primary_budgets.single_shot_input_tokens
                || route_budgets.single_shot_output_tokens
                    < primary_budgets.single_shot_output_tokens
                || route_budgets.single_shot_output_retry_cap
                    < primary_budgets.single_shot_output_retry_cap
                || route_budgets.map_input_tokens < primary_budgets.map_input_tokens
                || route_budgets.map_output_tokens < primary_budgets.map_output_tokens
                || route_budgets.map_output_retry_cap < primary_budgets.map_output_retry_cap
                || route_budgets.reduce_input_tokens < primary_budgets.reduce_input_tokens
                || route_budgets.reduce_output_tokens < primary_budgets.reduce_output_tokens
                || route_budgets.reduce_output_retry_cap < primary_budgets.reduce_output_retry_cap
                || route_budgets.reduce_max_children < primary_budgets.reduce_max_children
            {
                return Err(LlmError::InvalidRequest(format!(
                    "les capacités et ratios du profil fallback `{}` ne permettent pas de respecter les budgets calculés du profil principal `{}`",
                    route.profile.id, primary.id
                )));
            }
            if let Some(provider) = &route.provider {
                let capabilities = provider.capabilities();
                if !capabilities.structured_json {
                    return Err(LlmError::Unsupported(format!(
                        "le profil `{}` ne prend pas en charge JSON structuré",
                        route.profile.id
                    )));
                }
                if let Some(provider_context) = capabilities.max_context_tokens {
                    minimum_context = minimum_context.min(provider_context);
                }
                json_schema &= capabilities.json_schema;
                streaming &= capabilities.streaming;
            } else {
                // Une route non construite reste connue via le contrat technique
                // déclaré pour ce modèle et son endpoint.
                json_schema &= route.profile.effective_structured_output_mode()
                    == crate::ProviderStructuredOutputMode::JsonSchema;
                streaming = false;
            }
        }

        Ok(Self {
            routes,
            capabilities: ProviderCapabilities {
                structured_json: true,
                json_schema,
                streaming,
                // Le budget est calculé sur le plus petit contexte déclaré de la chaîne.
                max_context_tokens: Some(minimum_context),
            },
            attempts: AtomicU64::new(0),
            retries: AtomicU64::new(0),
            failovers: AtomicU64::new(0),
            used_profiles: Mutex::new(BTreeSet::new()),
            runtime_manager,
        })
    }

    fn add_retry_stats(&self, stats: RetryStats) {
        self.attempts.fetch_add(stats.attempts, Ordering::Relaxed);
        self.retries.fetch_add(stats.retries, Ordering::Relaxed);
    }

    #[must_use]
    pub fn stats(&self) -> RetryStats {
        RetryStats {
            attempts: self.attempts.load(Ordering::Relaxed),
            retries: self.retries.load(Ordering::Relaxed),
            failovers: self.failovers.load(Ordering::Relaxed),
        }
    }

    fn remember_profile(&self, profile_id: &str) {
        if let Ok(mut used) = self.used_profiles.lock() {
            used.insert(profile_id.to_owned());
        }
    }
}

impl LlmProvider for FallbackProvider {
    fn id(&self) -> &'static str {
        self.routes[0].profile.kind.as_str()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.capabilities
    }

    fn structured_output_mode(&self) -> Option<crate::ProviderStructuredOutputMode> {
        self.routes.first().map(|route| route.profile.effective_structured_output_mode())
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
        if request.model != self.routes[0].profile.model {
            return Err(LlmError::InvalidRequest(
                "le modèle de la requête ne correspond pas au profil principal de la chaîne fallback".to_owned(),
            ));
        }

        let span = tracing::info_span!(
            "llm_fallback_routing",
            route_count = u64::try_from(self.routes.len()).unwrap_or(u64::MAX),
            requested_model = %request.model,
        );
        let _entered = span.enter();
        let mut failures = Vec::new();
        let mut kinds: Vec<crate::ProfileFailure> = Vec::new();
        let mut missing_credential_profiles = Vec::new();
        for (index, route) in self.routes.iter().enumerate() {
            tracing::info!(
                route_index = u64::try_from(index + 1).unwrap_or(u64::MAX),
                profile_id = %route.profile.id,
                provider = route.profile.kind.as_str(),
                model = %route.profile.model,
                "évaluation d'une route fournisseur"
            );
            let Some(provider) = route.provider.as_deref() else {
                tracing::warn!(profile_id = %route.profile.id, "profil fournisseur indisponible localement");
                failures.push(format!("{} (profil indisponible localement)", route.profile.id));
                missing_credential_profiles.push(route.profile.id.clone());
                if index + 1 < self.routes.len() {
                    self.failovers.fetch_add(1, Ordering::Relaxed);
                }
                continue;
            };

            let mut routed_request = request.clone();
            routed_request.model = route.profile.model.clone();
            if route
                .profile
                .max_supported_output_tokens
                .is_none_or(|capacity| routed_request.max_output_tokens > capacity)
            {
                return Err(LlmError::InvalidRequest(format!(
                    "la sortie demandée dépasse la capacité déclarée du profil `{}`",
                    route.profile.id
                )));
            }

            // Une route suivante disponible permet d'échouer vite sur un cooldown ;
            // la dernière route attend plutôt que d'abandonner l'opération, et le
            // profil choisi patiente pendant un cooldown court avant de basculer.
            let is_last_route = index + 1 == self.routes.len();
            let quota_managed = QuotaManagedProvider::new_with_token_budget_ratios(
                provider,
                route.profile.id.clone(),
                route.profile.runtime.clone(),
                route.profile.token_budget_ratios.clone(),
                self.runtime_manager.clone(),
            )?
            .with_cooldown_mode(if is_last_route {
                crate::CooldownMode::Wait
            } else if index == 0 {
                crate::CooldownMode::WaitUpTo(crate::PRIMARY_COOLDOWN_WAIT)
            } else {
                crate::CooldownMode::Fail
            });
            let retrying = RetryingProvider::new(&quota_managed, route.profile.retry_policy)?;
            let result = retrying.generate_structured_observed(&routed_request, observer);
            self.add_retry_stats(retrying.stats());

            match result {
                Ok(mut response) => {
                    self.runtime_manager.record_success(&route.profile.id, &route.profile.runtime);
                    response.validate_for_profile(
                        provider.id(),
                        &route.profile.id,
                        &route.profile.model,
                    )?;
                    response.provider_profile_id = Some(route.profile.id.clone());
                    self.remember_profile(&route.profile.id);
                    tracing::info!(
                        profile_id = %route.profile.id,
                        provider = provider.id(),
                        model = %response.model,
                        "route fournisseur sélectionnée"
                    );
                    return Ok(response);
                }
                Err(error) if error.is_fallback_eligible() && index + 1 < self.routes.len() => {
                    if matches!(error, LlmError::MissingCredential { .. }) {
                        missing_credential_profiles.push(route.profile.id.clone());
                    }
                    self.runtime_manager.record_failure(
                        &route.profile.id,
                        &route.profile.runtime,
                        &error,
                    );
                    failures.push(format!("{} ({})", route.profile.id, error.safe_failure_code()));
                    kinds.push(crate::ProfileFailure {
                        profile_id: route.profile.id.clone(),
                        kind: error.failure_kind().1,
                    });
                    tracing::warn!(
                        profile_id = %route.profile.id,
                        failure_code = %error.safe_failure_code(),
                        "route fournisseur abandonnée, fallback suivant"
                    );
                    self.failovers.fetch_add(1, Ordering::Relaxed);
                    let paused_for_ms = match &error {
                        LlmError::ProviderCoolingDown { retry_after_ms, .. }
                        | LlmError::ProviderQuotaWaitExceeded { retry_after_ms, .. } => {
                            Some(*retry_after_ms)
                        }
                        _ => self
                            .runtime_manager
                            .cooldown_remaining(
                                route.profile.runtime.quota_key(&route.profile.id),
                                &route.profile.runtime,
                            )
                            .map(|pause| u64::try_from(pause.as_millis()).unwrap_or(u64::MAX)),
                    };
                    observer.fallback_switched(&crate::FallbackNotice {
                        from_profile_id: route.profile.id.clone(),
                        to_profile_id: self.routes[index + 1].profile.id.clone(),
                        to_model: self.routes[index + 1].profile.model.clone(),
                        failure_code: error.safe_failure_code(),
                        paused_for_ms,
                    });
                }
                Err(error) if error.is_fallback_eligible() => {
                    if matches!(error, LlmError::MissingCredential { .. }) {
                        missing_credential_profiles.push(route.profile.id.clone());
                    }
                    self.runtime_manager.record_failure(
                        &route.profile.id,
                        &route.profile.runtime,
                        &error,
                    );
                    failures.push(format!("{} ({})", route.profile.id, error.safe_failure_code()));
                    kinds.push(crate::ProfileFailure {
                        profile_id: route.profile.id.clone(),
                        kind: error.failure_kind().1,
                    });
                    tracing::warn!(
                        profile_id = %route.profile.id,
                        failure_code = %error.safe_failure_code(),
                        "dernière route fournisseur épuisée"
                    );
                    return Err(LlmError::ProviderFallbackExhausted {
                        summary: failures.join(" → "),
                        missing_credential_profiles,
                        failures: kinds,
                    });
                }
                Err(error) => {
                    tracing::warn!(
                        profile_id = %route.profile.id,
                        failure_code = %error.safe_failure_code(),
                        "route fournisseur refusée sans fallback"
                    );
                    return Err(error);
                }
            }
        }

        Err(LlmError::ProviderFallbackExhausted {
            summary: if failures.is_empty() {
                "aucun profil fournisseur disponible".to_owned()
            } else {
                failures.join(" → ")
            },
            missing_credential_profiles,
            failures: kinds,
        })
    }

    fn validate_response(
        &self,
        response: &StructuredResponse,
        _requested_model: &str,
    ) -> Result<(), LlmError> {
        let profile_id = response.provider_profile_id.as_deref().ok_or_else(|| {
            LlmError::InvalidResponse(
                "la réponse fallback ne contient pas l'identifiant du profil utilisé".to_owned(),
            )
        })?;
        let route =
            self.routes.iter().find(|route| route.profile.id == profile_id).ok_or_else(|| {
                LlmError::InvalidResponse(
                    "la réponse provient d'un profil absent de la chaîne fallback".to_owned(),
                )
            })?;
        response.validate_for_profile(
            route.profile.kind.as_str(),
            &route.profile.id,
            &route.profile.model,
        )
    }

    fn manages_retry_policy(&self) -> bool {
        true
    }

    fn retry_stats(&self) -> RetryStats {
        self.stats()
    }

    fn provider_profiles_used(&self) -> Vec<String> {
        self.used_profiles.lock().map(|used| used.iter().cloned().collect()).unwrap_or_default()
    }

    fn routing_signature(&self) -> Option<String> {
        // La signature décrit uniquement ce qui peut changer le résultat produit :
        // profils ordonnés, modèle, endpoint effectif, protocole, contrat de sortie,
        // température, contrat de capacité et ratios de budget. Les quotas, retries,
        // tarifs, timeout, secrets et la disponibilité d'une route au lancement n'en
        // font pas partie : les modifier ne doit pas invalider un travail déjà payé.
        let routes =
            self.routes.iter().map(|route| RouteSignature::of(&route.profile)).collect::<Vec<_>>();
        serde_json::to_string(&routes).ok()
    }
}

/// Projection sémantique d'un profil pour les empreintes de requête.
#[derive(serde::Serialize)]
struct RouteSignature<'a> {
    id: &'a str,
    kind: crate::ProviderKind,
    model: &'a str,
    base_url: &'a str,
    protocol: crate::ProviderProtocol,
    structured_output_mode: crate::ProviderStructuredOutputMode,
    temperature: f32,
    max_context_tokens: Option<u32>,
    max_input_tokens: Option<u32>,
    max_supported_output_tokens: Option<u32>,
    model_contract: &'a crate::ProviderModelContract,
    token_budget_ratios: &'a crate::ProviderTokenBudgetRatios,
}

impl<'a> RouteSignature<'a> {
    fn of(profile: &'a ProviderProfile) -> Self {
        Self {
            id: &profile.id,
            kind: profile.kind,
            model: &profile.model,
            base_url: profile.effective_base_url(),
            protocol: profile.kind.protocol(),
            structured_output_mode: profile.effective_structured_output_mode(),
            temperature: profile.temperature,
            max_context_tokens: profile.max_context_tokens,
            max_input_tokens: profile.max_input_tokens,
            max_supported_output_tokens: profile.max_supported_output_tokens,
            model_contract: &profile.model_contract,
            token_budget_ratios: &profile.token_budget_ratios,
        }
    }
}

#[cfg(test)]
mod tests {

    use std::{
        collections::VecDeque,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
    };

    use super::{FallbackProvider, ProviderRoute};
    use crate::{
        LlmError, LlmProvider, ProviderCapabilities, ProviderKind, ProviderProfile,
        ProviderRuntimeManager, StructuredRequest, StructuredResponse,
    };

    struct ScriptedProvider {
        id: &'static str,
        outcomes: Mutex<VecDeque<Result<StructuredResponse, LlmError>>>,
        calls: Arc<AtomicUsize>,
    }

    impl ScriptedProvider {
        fn new(
            id: &'static str,
            outcomes: impl IntoIterator<Item = Result<StructuredResponse, LlmError>>,
        ) -> Self {
            Self::with_counter(id, outcomes, Arc::new(AtomicUsize::new(0)))
        }

        fn with_counter(
            id: &'static str,
            outcomes: impl IntoIterator<Item = Result<StructuredResponse, LlmError>>,
            calls: Arc<AtomicUsize>,
        ) -> Self {
            Self { id, outcomes: Mutex::new(outcomes.into_iter().collect()), calls }
        }
    }

    impl LlmProvider for ScriptedProvider {
        fn id(&self) -> &'static str {
            self.id
        }
        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                structured_json: true,
                json_schema: true,
                streaming: false,
                max_context_tokens: None,
            }
        }
        fn generate_structured(
            &self,
            _request: &StructuredRequest,
        ) -> Result<StructuredResponse, LlmError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            self.outcomes
                .lock()
                .map_err(|_| LlmError::Transport("test".to_owned()))?
                .pop_front()
                .unwrap_or_else(|| Err(LlmError::Transport("script exhausted".to_owned())))
        }
    }

    fn profile(id: &str, kind: ProviderKind, model: &str) -> ProviderProfile {
        let mut profile = ProviderProfile::new(id.to_owned(), kind, model.to_owned());
        profile.max_context_tokens = Some(32_768);
        profile.max_supported_output_tokens = Some(4_096);
        profile.retry_policy.max_attempts = 1;
        profile
    }

    fn request() -> StructuredRequest {
        StructuredRequest {
            model: "primary-model".to_owned(),
            prompt_version: "test-v1".to_owned(),
            system_prompt: "system".to_owned(),
            user_prompt: "user".to_owned(),
            response_schema: serde_json::json!({"type":"object"}),
            temperature: 0.1,
            max_output_tokens: 512,
        }
    }

    fn response(provider: &str, model: &str) -> StructuredResponse {
        StructuredResponse {
            provider_id: provider.to_owned(),
            provider_profile_id: None,
            model: model.to_owned(),
            output_text: "{\"ok\":true}".to_owned(),
            raw_response: None,
            usage: None,
            finish_reason: None,
        }
    }

    #[test]
    fn retries_are_per_profile_and_fallback_rewrites_the_requested_model()
    -> Result<(), Box<dyn std::error::Error>> {
        let primary = ScriptedProvider::new(
            "openai",
            [Err(LlmError::ProviderHttpStatus {
                status: 503,
                retry_after: None,
                message: "unavailable".to_owned(),
            })],
        );
        let secondary =
            ScriptedProvider::new("gemini", [Ok(response("gemini", "secondary-model"))]);
        let provider = FallbackProvider::new(vec![
            ProviderRoute::available(
                profile("primary", ProviderKind::OpenAi, "primary-model"),
                Box::new(primary),
            )?,
            ProviderRoute::available(
                profile("secondary", ProviderKind::Gemini, "secondary-model"),
                Box::new(secondary),
            )?,
        ])?;

        let result = provider.generate_structured(&request())?;
        assert_eq!(result.provider_profile_id.as_deref(), Some("secondary"));
        assert_eq!(result.model, "secondary-model");
        assert_eq!(provider.stats().failovers, 1);
        assert_eq!(provider.provider_profiles_used(), vec!["secondary".to_owned()]);
        provider.validate_response(&result, "primary-model")?;
        Ok(())
    }

    #[test]
    fn routing_signature_is_deterministic_and_tracks_ordered_non_secret_profiles()
    -> Result<(), Box<dyn std::error::Error>> {
        let build =
            |secondary_model: &str| -> Result<FallbackProvider, Box<dyn std::error::Error>> {
                let mut primary_profile = profile("primary", ProviderKind::OpenAi, "primary-model");
                primary_profile.credential_env = Some("NEMO_TEST_API_KEY".to_owned());
                let secondary_profile = profile("secondary", ProviderKind::Gemini, secondary_model);
                Ok(FallbackProvider::new(vec![
                    ProviderRoute::unavailable(primary_profile)?,
                    ProviderRoute::unavailable(secondary_profile)?,
                ])?)
            };

        let first = build("secondary-model")?;
        let repeated = build("secondary-model")?;
        let changed = build("secondary-model-v2")?;
        let first_signature = first.routing_signature().ok_or("missing signature")?;

        assert_eq!(Some(first_signature.clone()), repeated.routing_signature());
        assert_ne!(Some(first_signature.clone()), changed.routing_signature());
        assert!(first_signature.contains(ProviderKind::OpenAi.default_base_url()));

        let mut endpoint_profile = profile("primary", ProviderKind::OpenAi, "primary-model");
        endpoint_profile.base_url = Some("https://gateway.example.invalid/v1".to_owned());
        let endpoint_changed_signature = ProviderRoute::unavailable(endpoint_profile)
            .and_then(|route| FallbackProvider::new(vec![route]))
            .ok()
            .and_then(|provider| provider.routing_signature());
        assert_ne!(
            Some(first_signature.clone()),
            endpoint_changed_signature,
            "changing the effective provider endpoint must invalidate a routing signature",
        );
        assert!(
            !first_signature.contains("NEMO_TEST_API_KEY"),
            "le nom du secret ne change pas le résultat"
        );
        assert!(!first_signature.contains("actual-secret-value"));

        let mut primary_profile = profile("primary", ProviderKind::OpenAi, "primary-model");
        primary_profile.credential_env = Some("NEMO_TEST_API_KEY".to_owned());
        let secondary_profile = profile("secondary", ProviderKind::Gemini, "secondary-model");
        let available_primary = FallbackProvider::new(vec![
            ProviderRoute::available(
                primary_profile.clone(),
                Box::new(ScriptedProvider::new(
                    "openai",
                    std::iter::empty::<Result<StructuredResponse, LlmError>>(),
                )),
            )?,
            ProviderRoute::unavailable(secondary_profile.clone())?,
        ])?;
        let unavailable_routes = FallbackProvider::new(vec![
            ProviderRoute::unavailable(primary_profile)?,
            ProviderRoute::unavailable(secondary_profile)?,
        ])?;
        assert_eq!(
            available_primary.routing_signature(),
            unavailable_routes.routing_signature(),
            "credential availability must not alter the routing configuration signature",
        );
        Ok(())
    }

    type Adjust = dyn Fn(&mut ProviderProfile);

    /// Les réglages opérationnels (quotas, retries, tarifs, timeout, secrets,
    /// HTTP non sécurisé, capacités déclarées, liste de fallback) ne doivent pas
    /// invalider les checkpoints ; les paramètres qui changent le résultat, si.
    #[test]
    fn routing_signature_ignores_operational_settings_but_tracks_semantic_ones()
    -> Result<(), Box<dyn std::error::Error>> {
        let signature =
            |adjust: &dyn Fn(&mut ProviderProfile)| -> Result<String, Box<dyn std::error::Error>> {
                let mut primary = profile("primary", ProviderKind::OpenAi, "primary-model");
                adjust(&mut primary);
                let provider = FallbackProvider::new(vec![
                    ProviderRoute::unavailable(primary)?,
                    ProviderRoute::unavailable(profile(
                        "secondary",
                        ProviderKind::Gemini,
                        "secondary-model",
                    ))?,
                ])?;
                Ok(provider.routing_signature().ok_or("signature absente")?)
            };
        let baseline = signature(&|_| {})?;
        let operational: [(&str, &Adjust); 9] = [
            ("rpm", &|p| p.runtime.max_requests_per_minute = Some(7)),
            ("quota_group", &|p| p.runtime.quota_group = Some("compte".to_owned())),
            ("quota_wait", &|p| p.runtime.max_quota_wait_seconds = Some(30)),
            ("retry", &|p| p.retry_policy.max_attempts = 5),
            ("timeout", &|p| p.timeout_seconds = 600),
            ("credential_env", &|p| p.credential_env = Some("OTHER_KEY".to_owned())),
            ("fallback_profiles", &|p| p.fallback_profiles = vec!["secondary".to_owned()]),
            ("insecure_http", &|p| p.allow_insecure_http = true),
            ("pricing", &|p| {
                p.pricing = Some(crate::ProviderPricing {
                    version: "2026-12".to_owned(),
                    currency: "EUR".to_owned(),
                    input_per_million: 1.0,
                    output_per_million: 2.0,
                });
            }),
        ];
        for (label, adjust) in operational {
            assert_eq!(
                signature(adjust)?,
                baseline,
                "{label} ne doit pas invalider les checkpoints"
            );
        }
        let semantic: [(&str, &Adjust); 4] = [
            ("model", &|p| p.model = "other-model".to_owned()),
            ("temperature", &|p| p.temperature = 0.9),
            ("base_url", &|p| p.base_url = Some("https://gateway.example.invalid/v1".to_owned())),
            ("context", &|p| p.max_context_tokens = Some(16_384)),
        ];
        for (label, adjust) in semantic {
            assert_ne!(signature(adjust)?, baseline, "{label} doit invalider les checkpoints");
        }
        Ok(())
    }

    #[test]
    fn route_signature_and_capabilities_track_the_effective_output_mode()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::ProviderStructuredOutputMode;

        let build = |mode: ProviderStructuredOutputMode| -> Result<FallbackProvider, LlmError> {
            let mut selected = profile("primary", ProviderKind::OpenAi, "primary-model");
            selected.structured_output_mode = mode;
            FallbackProvider::new(vec![ProviderRoute::unavailable(selected)?])
        };

        let protocol_default = build(ProviderStructuredOutputMode::ProtocolDefault)?;
        let explicit_schema = build(ProviderStructuredOutputMode::JsonSchema)?;
        let json_object = build(ProviderStructuredOutputMode::JsonObject)?;
        assert!(protocol_default.capabilities().json_schema);
        assert!(explicit_schema.capabilities().json_schema);
        assert!(!json_object.capabilities().json_schema);
        assert_eq!(
            protocol_default.structured_output_mode(),
            Some(ProviderStructuredOutputMode::JsonSchema),
        );
        assert_eq!(
            json_object.structured_output_mode(),
            Some(ProviderStructuredOutputMode::JsonObject),
        );
        assert_eq!(
            protocol_default.routing_signature(),
            explicit_schema.routing_signature(),
            "protocol_default and its effective explicit mode describe the same route",
        );
        assert_ne!(
            protocol_default.routing_signature(),
            json_object.routing_signature(),
            "switching JSON Schema to JSON mode must invalidate route-dependent checkpoints",
        );
        Ok(())
    }

    #[test]
    fn mixed_fallback_modes_expose_the_primary_mode_and_validate_routes_individually()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::ProviderStructuredOutputMode;

        let mut primary = profile("primary", ProviderKind::OpenAi, "primary-model");
        primary.structured_output_mode = ProviderStructuredOutputMode::JsonSchema;
        let mut secondary = profile("secondary", ProviderKind::Gemini, "secondary-model");
        secondary.structured_output_mode = ProviderStructuredOutputMode::JsonObject;

        let provider = FallbackProvider::new(vec![
            ProviderRoute::unavailable(primary)?,
            ProviderRoute::unavailable(secondary)?,
        ])?;

        assert_eq!(
            provider.structured_output_mode(),
            Some(ProviderStructuredOutputMode::JsonSchema),
            "le routeur expose le mode de la route primaire, même si le fallback secondaire en utilise un autre",
        );
        assert!(provider.capabilities().structured_json);
        assert!(
            !provider.capabilities().json_schema,
            "toutes les routes ne garantissent pas JSON Schema"
        );
        Ok(())
    }

    #[test]
    fn available_route_checks_the_provider_output_mode_against_its_profile()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::{ProviderAdapter, ProviderStructuredOutputMode};

        let mut selected = profile("primary", ProviderKind::OpenAi, "primary-model");
        selected.structured_output_mode = ProviderStructuredOutputMode::JsonObject;
        let mismatched_provider = ScriptedProvider::new(
            "openai",
            std::iter::empty::<Result<StructuredResponse, LlmError>>(),
        );
        let result = ProviderRoute::available(selected.clone(), Box::new(mismatched_provider));
        assert!(matches!(
            result,
            Err(LlmError::InvalidRequest(message))
                if message.contains("ne correspond pas au mode déclaré")
        ));

        let adapter = ProviderAdapter::new(selected.clone(), None)?;
        let route = ProviderRoute::available(selected, Box::new(adapter))?;
        assert_eq!(
            route.profile().effective_structured_output_mode(),
            ProviderStructuredOutputMode::JsonObject,
        );
        Ok(())
    }

    #[test]
    fn authentication_failures_can_use_an_independent_profile()
    -> Result<(), Box<dyn std::error::Error>> {
        let primary = ScriptedProvider::new(
            "openai",
            [Err(LlmError::ProviderHttpStatus {
                status: 401,
                retry_after: None,
                message: "unauthorized".to_owned(),
            })],
        );
        let secondary =
            ScriptedProvider::new("gemini", [Ok(response("gemini", "secondary-model"))]);
        let provider = FallbackProvider::new(vec![
            ProviderRoute::available(
                profile("primary", ProviderKind::OpenAi, "primary-model"),
                Box::new(primary),
            )?,
            ProviderRoute::available(
                profile("secondary", ProviderKind::Gemini, "secondary-model"),
                Box::new(secondary),
            )?,
        ])?;
        assert!(provider.generate_structured(&request()).is_ok());
        Ok(())
    }

    #[test]
    fn invalid_requests_do_not_trigger_fallback() -> Result<(), Box<dyn std::error::Error>> {
        let primary = ScriptedProvider::new(
            "openai",
            [Err(LlmError::ProviderHttpStatus {
                status: 400,
                retry_after: None,
                message: "bad request".to_owned(),
            })],
        );
        let secondary =
            ScriptedProvider::new("gemini", [Ok(response("gemini", "secondary-model"))]);
        let provider = FallbackProvider::new(vec![
            ProviderRoute::available(
                profile("primary", ProviderKind::OpenAi, "primary-model"),
                Box::new(primary),
            )?,
            ProviderRoute::available(
                profile("secondary", ProviderKind::Gemini, "secondary-model"),
                Box::new(secondary),
            )?,
        ])?;
        assert!(matches!(
            provider.generate_structured(&request()),
            Err(LlmError::ProviderHttpStatus { status: 400, .. })
        ));
        Ok(())
    }

    #[test]
    fn unavailable_routes_are_skipped_without_exposing_credentials()
    -> Result<(), Box<dyn std::error::Error>> {
        let secondary =
            ScriptedProvider::new("gemini", [Ok(response("gemini", "secondary-model"))]);
        let provider = FallbackProvider::new(vec![
            ProviderRoute::unavailable(profile("primary", ProviderKind::OpenAi, "primary-model"))?,
            ProviderRoute::available(
                profile("secondary", ProviderKind::Gemini, "secondary-model"),
                Box::new(secondary),
            )?,
        ])?;
        let result = provider.generate_structured(&request())?;
        assert_eq!(result.provider_profile_id.as_deref(), Some("secondary"));
        Ok(())
    }

    #[test]
    fn exhausted_chain_lists_the_profiles_that_lack_credentials()
    -> Result<(), Box<dyn std::error::Error>> {
        let provider = FallbackProvider::new(vec![
            ProviderRoute::unavailable(profile("primary", ProviderKind::OpenAi, "primary-model"))?,
            ProviderRoute::unavailable(profile(
                "secondary",
                ProviderKind::Gemini,
                "secondary-model",
            ))?,
        ])?;
        let Err(LlmError::ProviderFallbackExhausted {
            summary, missing_credential_profiles, ..
        }) = provider.generate_structured(&request())
        else {
            return Err("la chaîne sans identifiant doit être épuisée".into());
        };
        assert_eq!(missing_credential_profiles, ["primary", "secondary"]);
        assert!(!summary.contains("sk-"));
        Ok(())
    }

    #[test]
    fn a_profile_without_context_window_is_refused_with_the_repairing_commands()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut gemini = profile("sans-limites", ProviderKind::Gemini, "model");
        gemini.max_context_tokens = None;
        let route =
            ProviderRoute::available(gemini, Box::new(ScriptedProvider::new("gemini", [])))?;
        let Err(error) = FallbackProvider::new(vec![route]) else {
            return Err("un profil sans fenêtre doit être refusé".into());
        };
        let message = error.to_string();
        assert!(!message.contains("fallback"), "{message}");
        assert!(
            message.contains("nemo config providers set-model-limits sans-limites"),
            "{message}"
        );
        assert!(message.contains("providers refresh --profile sans-limites"), "{message}");
        Ok(())
    }

    #[test]
    fn fallback_requires_explicit_context_limits_and_sufficient_output_capacity()
    -> Result<(), Box<dyn std::error::Error>> {
        let primary = ScriptedProvider::new("openai", []);
        let secondary = ScriptedProvider::new("gemini", []);
        let mut secondary_profile = profile("secondary", ProviderKind::Gemini, "secondary-model");
        secondary_profile.max_context_tokens = None;
        assert!(
            FallbackProvider::new(vec![
                ProviderRoute::available(
                    profile("primary", ProviderKind::OpenAi, "primary-model"),
                    Box::new(primary)
                )?,
                ProviderRoute::available(secondary_profile, Box::new(secondary))?,
            ])
            .is_err()
        );

        let primary = ScriptedProvider::new("openai", []);
        let secondary = ScriptedProvider::new("gemini", []);
        let mut secondary_profile = profile("secondary", ProviderKind::Gemini, "secondary-model");
        secondary_profile.max_supported_output_tokens = Some(512);
        assert!(
            FallbackProvider::new(vec![
                ProviderRoute::available(
                    profile("primary", ProviderKind::OpenAi, "primary-model"),
                    Box::new(primary)
                )?,
                ProviderRoute::available(secondary_profile, Box::new(secondary))?,
            ])
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn cooldown_skips_a_profile_without_spending_an_http_attempt()
    -> Result<(), Box<dyn std::error::Error>> {
        let manager = ProviderRuntimeManager::new();
        let mut primary_profile = profile("primary", ProviderKind::OpenAi, "primary-model");
        // Au-delà de la pause courte que le profil choisi accepte d'attendre.
        primary_profile.runtime.cooldown_base_seconds = 120;
        manager.record_failure(
            "primary",
            &primary_profile.runtime,
            &LlmError::ProviderHttpStatus {
                status: 503,
                retry_after: None,
                message: "temporary provider error".to_owned(),
            },
        );
        let primary_calls = Arc::new(AtomicUsize::new(0));
        let primary = ScriptedProvider::with_counter(
            "openai",
            [Ok(response("openai", "primary-model"))],
            Arc::clone(&primary_calls),
        );
        let secondary =
            ScriptedProvider::new("gemini", [Ok(response("gemini", "secondary-model"))]);
        let provider = FallbackProvider::new_with_runtime_manager(
            vec![
                ProviderRoute::available(primary_profile, Box::new(primary))?,
                ProviderRoute::available(
                    profile("secondary", ProviderKind::Gemini, "secondary-model"),
                    Box::new(secondary),
                )?,
            ],
            manager,
        )?;

        let result = provider.generate_structured(&request())?;
        assert_eq!(result.provider_profile_id.as_deref(), Some("secondary"));
        assert_eq!(primary_calls.load(Ordering::Relaxed), 0);
        assert_eq!(provider.retry_stats().attempts, 2);
        assert_eq!(provider.retry_stats().failovers, 1);
        Ok(())
    }

    #[derive(Default)]
    struct RecordingObserver {
        retries: Mutex<Vec<crate::RetryNotice>>,
        fallbacks: Mutex<Vec<crate::FallbackNotice>>,
        attempts: Mutex<Vec<crate::AttemptReport>>,
    }

    impl crate::AiCallObserver for RecordingObserver {
        fn retry_scheduled(&self, notice: &crate::RetryNotice) {
            if let Ok(mut retries) = self.retries.lock() {
                retries.push(notice.clone());
            }
        }
        fn fallback_switched(&self, notice: &crate::FallbackNotice) {
            if let Ok(mut fallbacks) = self.fallbacks.lock() {
                fallbacks.push(notice.clone());
            }
        }
        fn attempt_finished(&self, report: &crate::AttemptReport) {
            if let Ok(mut attempts) = self.attempts.lock() {
                attempts.push(report.clone());
            }
        }
    }

    fn rate_limited(retry_after: std::time::Duration) -> LlmError {
        LlmError::ProviderHttpStatus {
            status: 429,
            retry_after: Some(retry_after),
            message: "quota exceeded for key sk-secret-value".to_owned(),
        }
    }

    /// Bout en bout (fallback → retry → quotas → fournisseur) : un Retry-After
    /// court est respecté sur le même profil, sans bascule ni double réservation.
    #[test]
    fn short_retry_after_is_honoured_on_the_same_profile_end_to_end()
    -> Result<(), Box<dyn std::error::Error>> {
        let manager = ProviderRuntimeManager::new();
        let mut primary_profile = profile("primary", ProviderKind::OpenAi, "primary-model");
        primary_profile.retry_policy.max_attempts = 3;
        primary_profile.retry_policy.base_delay_ms = 10;
        primary_profile.retry_policy.max_delay_ms = 20;
        primary_profile.retry_policy.max_retry_after_seconds = 5;
        let primary_calls = Arc::new(AtomicUsize::new(0));
        let primary = ScriptedProvider::with_counter(
            "openai",
            [
                Err(rate_limited(std::time::Duration::from_secs(1))),
                Ok(response("openai", "primary-model")),
            ],
            Arc::clone(&primary_calls),
        );
        let secondary_calls = Arc::new(AtomicUsize::new(0));
        let secondary = ScriptedProvider::with_counter(
            "gemini",
            [Ok(response("gemini", "secondary-model"))],
            Arc::clone(&secondary_calls),
        );
        let provider = FallbackProvider::new_with_runtime_manager(
            vec![
                ProviderRoute::available(primary_profile, Box::new(primary))?,
                ProviderRoute::available(
                    profile("secondary", ProviderKind::Gemini, "secondary-model"),
                    Box::new(secondary),
                )?,
            ],
            manager.clone(),
        )?;
        let observer = RecordingObserver::default();

        let started = std::time::Instant::now();
        let result = provider.generate_structured_observed(&request(), &observer)?;

        assert!(started.elapsed() >= std::time::Duration::from_secs(1), "retry prématuré");
        assert_eq!(result.provider_profile_id.as_deref(), Some("primary"));
        assert_eq!(primary_calls.load(Ordering::Relaxed), 2);
        assert_eq!(secondary_calls.load(Ordering::Relaxed), 0);
        let retries = observer.retries.lock().map_err(|_| "mutex")?.clone();
        assert_eq!(retries.len(), 1);
        assert!(retries[0].delay >= std::time::Duration::from_secs(1));
        assert_eq!(retries[0].failure_code, "HTTP 429");
        assert!(observer.fallbacks.lock().map_err(|_| "mutex")?.is_empty());
        let attempts = observer.attempts.lock().map_err(|_| "mutex")?.clone();
        let codes: Vec<_> = attempts.iter().map(|attempt| attempt.failure_code).collect();
        assert_eq!(codes, [Some("HTTP 429"), None]);
        // Une réservation par tentative HTTP, toutes libérées ; succès = pas de cooldown.
        assert_eq!(manager.reservation_counts("primary")?, (2, 0));
        assert_eq!(
            manager.cooldown_remaining("primary", &crate::ProviderRuntimeConfig::default()),
            None
        );
        Ok(())
    }

    /// Bout en bout : un Retry-After trop long n'est jamais violé par un retry
    /// local ; la chaîne bascule, mémorise le cooldown et ne rappelle plus le
    /// profil limité tant qu'il dure.
    #[test]
    fn long_retry_after_switches_route_and_keeps_the_profile_cooling_down()
    -> Result<(), Box<dyn std::error::Error>> {
        let manager = ProviderRuntimeManager::new();
        let mut primary_profile = profile("primary", ProviderKind::OpenAi, "primary-model");
        primary_profile.retry_policy.max_attempts = 3;
        primary_profile.retry_policy.max_retry_after_seconds = 5;
        let primary_calls = Arc::new(AtomicUsize::new(0));
        let primary = ScriptedProvider::with_counter(
            "openai",
            [
                Err(rate_limited(std::time::Duration::from_secs(600))),
                Ok(response("openai", "primary-model")),
            ],
            Arc::clone(&primary_calls),
        );
        let secondary = ScriptedProvider::new(
            "gemini",
            [Ok(response("gemini", "secondary-model")), Ok(response("gemini", "secondary-model"))],
        );
        let provider = FallbackProvider::new_with_runtime_manager(
            vec![
                ProviderRoute::available(primary_profile, Box::new(primary))?,
                ProviderRoute::available(
                    profile("secondary", ProviderKind::Gemini, "secondary-model"),
                    Box::new(secondary),
                )?,
            ],
            manager.clone(),
        )?;
        let observer = RecordingObserver::default();

        let first = provider.generate_structured_observed(&request(), &observer)?;
        assert_eq!(first.provider_profile_id.as_deref(), Some("secondary"));
        assert_eq!(primary_calls.load(Ordering::Relaxed), 1, "aucun retry avant Retry-After");
        assert!(observer.retries.lock().map_err(|_| "mutex")?.is_empty());
        let fallbacks = observer.fallbacks.lock().map_err(|_| "mutex")?.clone();
        assert_eq!(fallbacks.len(), 1);
        assert_eq!(fallbacks[0].from_profile_id, "primary");
        assert_eq!(fallbacks[0].to_profile_id, "secondary");
        assert_eq!(fallbacks[0].failure_code, "HTTP 429");
        let cooldown = manager
            .cooldown_remaining("primary", &crate::ProviderRuntimeConfig::default())
            .ok_or("cooldown absent")?;
        assert!(
            cooldown > std::time::Duration::from_secs(590),
            "Retry-After ignoré : {cooldown:?}"
        );

        // Seconde requête : le profil en cooldown est sauté sans tentative HTTP.
        let second = provider.generate_structured_observed(&request(), &observer)?;
        assert_eq!(second.provider_profile_id.as_deref(), Some("secondary"));
        assert_eq!(primary_calls.load(Ordering::Relaxed), 1);
        let attempts = observer.attempts.lock().map_err(|_| "mutex")?.clone();
        let sent: Vec<_> = attempts
            .iter()
            .map(|attempt| (attempt.profile_id.as_str(), attempt.failure_code))
            .collect();
        assert_eq!(sent, [("primary", Some("HTTP 429")), ("secondary", None), ("secondary", None)]);
        assert_eq!(manager.reservation_counts("primary")?, (1, 0));
        assert_eq!(manager.reservation_counts("secondary")?, (2, 0));
        // Aucun détail fournisseur (ni secret) dans les notices.
        assert!(fallbacks.iter().all(|notice| !notice.failure_code.contains("sk-")));
        Ok(())
    }

    #[test]
    fn exhausted_fallback_summary_never_includes_provider_error_bodies()
    -> Result<(), Box<dyn std::error::Error>> {
        let primary = ScriptedProvider::new(
            "openai",
            [Err(LlmError::ProviderHttpStatus {
                status: 401,
                retry_after: None,
                message: "secret-token-must-not-appear".to_owned(),
            })],
        );
        let secondary = ScriptedProvider::new(
            "gemini",
            [Err(LlmError::ProviderHttpStatus {
                status: 503,
                retry_after: None,
                message: "private-response-body".to_owned(),
            })],
        );
        let provider = FallbackProvider::new(vec![
            ProviderRoute::available(
                profile("primary", ProviderKind::OpenAi, "primary-model"),
                Box::new(primary),
            )?,
            ProviderRoute::available(
                profile("secondary", ProviderKind::Gemini, "secondary-model"),
                Box::new(secondary),
            )?,
        ])?;

        let Err(error) = provider.generate_structured(&request()) else {
            return Err("chain should be exhausted".into());
        };
        let message = error.to_string();
        assert!(message.contains("HTTP 401"));
        assert!(message.contains("HTTP 503"));
        assert!(!message.contains("secret-token-must-not-appear"));
        assert!(!message.contains("private-response-body"));
        Ok(())
    }
}
