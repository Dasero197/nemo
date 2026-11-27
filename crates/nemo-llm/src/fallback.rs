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

const MAX_FALLBACK_ROUTES: usize = 9;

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
        if !provider.capabilities().structured_json {
            return Err(LlmError::Unsupported(
                "un profil fallback ne prend pas en charge les sorties JSON structurées".to_owned(),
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
        if !(2..=MAX_FALLBACK_ROUTES).contains(&routes.len()) {
            return Err(LlmError::InvalidRequest(format!(
                "une chaîne fallback doit contenir entre 2 et {MAX_FALLBACK_ROUTES} profils"
            )));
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
                LlmError::InvalidRequest(format!(
                    "le profil `{}` doit déclarer max_context_tokens pour être utilisé en fallback",
                    route.profile.id
                ))
            })?;
            minimum_context = minimum_context.min(context);
            let primary_budgets = primary
                .digest_token_budgets()
                .map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
            let route_budgets = route
                .profile
                .digest_token_budgets()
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
                // Une route non construite reste connue par son type de protocole.
                json_schema &= !matches!(route.profile.kind, crate::ProviderKind::OpenAiCompatible);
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

    fn generate_structured(
        &self,
        request: &StructuredRequest,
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

            let quota_managed = QuotaManagedProvider::new_with_digest_budget_ratios(
                provider,
                route.profile.id.clone(),
                route.profile.runtime.clone(),
                route.profile.digest_budget_ratios.clone(),
                self.runtime_manager.clone(),
            )?;
            let retrying = RetryingProvider::new(&quota_managed, route.profile.retry_policy)?;
            let result = retrying.generate_structured(&routed_request);
            self.add_retry_stats(retrying.stats());

            match result {
                Ok(mut response) => {
                    self.runtime_manager.record_success(&route.profile.id);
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
                    self.runtime_manager.record_failure(
                        &route.profile.id,
                        &route.profile.runtime,
                        &error,
                    );
                    failures.push(format!("{} ({})", route.profile.id, error.safe_failure_code()));
                    tracing::warn!(
                        profile_id = %route.profile.id,
                        failure_code = %error.safe_failure_code(),
                        "route fournisseur abandonnée, fallback suivant"
                    );
                    self.failovers.fetch_add(1, Ordering::Relaxed);
                }
                Err(error) if error.is_fallback_eligible() => {
                    self.runtime_manager.record_failure(
                        &route.profile.id,
                        &route.profile.runtime,
                        &error,
                    );
                    failures.push(format!("{} ({})", route.profile.id, error.safe_failure_code()));
                    tracing::warn!(
                        profile_id = %route.profile.id,
                        failure_code = %error.safe_failure_code(),
                        "dernière route fournisseur épuisée"
                    );
                    return Err(LlmError::ProviderFallbackExhausted {
                        summary: failures.join(" → "),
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
        // La signature décrit uniquement les profils et leur ordre. La disponibilité
        // d'une route dépend du trousseau / de l'environnement au moment du lancement
        // et ne constitue pas une modification de la configuration persistée.
        let routes = self.routes.iter().map(|route| &route.profile).collect::<Vec<_>>();
        serde_json::to_string(&routes).ok()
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
    fn retries_are_per_profile_and_fallback_rewrites_the_requested_model() {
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
            )
            .expect("route"),
            ProviderRoute::available(
                profile("secondary", ProviderKind::Gemini, "secondary-model"),
                Box::new(secondary),
            )
            .expect("route"),
        ])
        .expect("fallback chain");

        let result = provider.generate_structured(&request()).expect("secondary result");
        assert_eq!(result.provider_profile_id.as_deref(), Some("secondary"));
        assert_eq!(result.model, "secondary-model");
        assert_eq!(provider.stats().failovers, 1);
        assert_eq!(provider.provider_profiles_used(), vec!["secondary".to_owned()]);
        provider.validate_response(&result, "primary-model").expect("route identity");
    }

    #[test]
    fn routing_signature_is_deterministic_and_tracks_ordered_non_secret_profiles() {
        let build = |secondary_model: &str| {
            let mut primary_profile = profile("primary", ProviderKind::OpenAi, "primary-model");
            primary_profile.credential_env = Some("NEMO_TEST_API_KEY".to_owned());
            let secondary_profile = profile("secondary", ProviderKind::Gemini, secondary_model);
            FallbackProvider::new(vec![
                ProviderRoute::unavailable(primary_profile).expect("primary route"),
                ProviderRoute::unavailable(secondary_profile).expect("secondary route"),
            ])
            .expect("fallback chain")
        };

        let first = build("secondary-model");
        let repeated = build("secondary-model");
        let changed = build("secondary-model-v2");
        let first_signature = first.routing_signature().expect("routing signature");

        assert_eq!(first_signature, repeated.routing_signature().expect("same signature"));
        assert_ne!(first_signature, changed.routing_signature().expect("changed signature"));
        assert!(first_signature.contains("NEMO_TEST_API_KEY"));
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
            )
            .expect("available primary route"),
            ProviderRoute::unavailable(secondary_profile.clone())
                .expect("unavailable secondary route"),
        ])
        .expect("partially available fallback chain");
        let unavailable_routes = FallbackProvider::new(vec![
            ProviderRoute::unavailable(primary_profile).expect("unavailable primary route"),
            ProviderRoute::unavailable(secondary_profile).expect("unavailable secondary route"),
        ])
        .expect("unavailable fallback chain");
        assert_eq!(
            available_primary.routing_signature(),
            unavailable_routes.routing_signature(),
            "credential availability must not alter the routing configuration signature",
        );
    }

    #[test]
    fn authentication_failures_can_use_an_independent_profile() {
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
            )
            .expect("route"),
            ProviderRoute::available(
                profile("secondary", ProviderKind::Gemini, "secondary-model"),
                Box::new(secondary),
            )
            .expect("route"),
        ])
        .expect("fallback chain");
        assert!(provider.generate_structured(&request()).is_ok());
    }

    #[test]
    fn invalid_requests_do_not_trigger_fallback() {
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
            )
            .expect("route"),
            ProviderRoute::available(
                profile("secondary", ProviderKind::Gemini, "secondary-model"),
                Box::new(secondary),
            )
            .expect("route"),
        ])
        .expect("fallback chain");
        assert!(matches!(
            provider.generate_structured(&request()),
            Err(LlmError::ProviderHttpStatus { status: 400, .. })
        ));
    }

    #[test]
    fn unavailable_routes_are_skipped_without_exposing_credentials() {
        let secondary =
            ScriptedProvider::new("gemini", [Ok(response("gemini", "secondary-model"))]);
        let provider = FallbackProvider::new(vec![
            ProviderRoute::unavailable(profile("primary", ProviderKind::OpenAi, "primary-model"))
                .expect("route"),
            ProviderRoute::available(
                profile("secondary", ProviderKind::Gemini, "secondary-model"),
                Box::new(secondary),
            )
            .expect("route"),
        ])
        .expect("fallback chain");
        let result = provider.generate_structured(&request()).expect("secondary result");
        assert_eq!(result.provider_profile_id.as_deref(), Some("secondary"));
    }

    #[test]
    fn fallback_requires_explicit_context_limits_and_sufficient_output_capacity() {
        let primary = ScriptedProvider::new("openai", []);
        let secondary = ScriptedProvider::new("gemini", []);
        let mut secondary_profile = profile("secondary", ProviderKind::Gemini, "secondary-model");
        secondary_profile.max_context_tokens = None;
        assert!(
            FallbackProvider::new(vec![
                ProviderRoute::available(
                    profile("primary", ProviderKind::OpenAi, "primary-model"),
                    Box::new(primary)
                )
                .expect("route"),
                ProviderRoute::available(secondary_profile, Box::new(secondary)).expect("route"),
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
                )
                .expect("route"),
                ProviderRoute::available(secondary_profile, Box::new(secondary)).expect("route"),
            ])
            .is_err()
        );
    }

    #[test]
    fn cooldown_skips_a_profile_without_spending_an_http_attempt() {
        let manager = ProviderRuntimeManager::new();
        let primary_profile = profile("primary", ProviderKind::OpenAi, "primary-model");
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
                ProviderRoute::available(primary_profile, Box::new(primary))
                    .expect("primary route"),
                ProviderRoute::available(
                    profile("secondary", ProviderKind::Gemini, "secondary-model"),
                    Box::new(secondary),
                )
                .expect("secondary route"),
            ],
            manager,
        )
        .expect("fallback chain");

        let result = provider.generate_structured(&request()).expect("secondary response");
        assert_eq!(result.provider_profile_id.as_deref(), Some("secondary"));
        assert_eq!(primary_calls.load(Ordering::Relaxed), 0);
        assert_eq!(provider.retry_stats().attempts, 2);
        assert_eq!(provider.retry_stats().failovers, 1);
    }

    #[test]
    fn exhausted_fallback_summary_never_includes_provider_error_bodies() {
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
            )
            .expect("route"),
            ProviderRoute::available(
                profile("secondary", ProviderKind::Gemini, "secondary-model"),
                Box::new(secondary),
            )
            .expect("route"),
        ])
        .expect("fallback chain");

        let error = provider.generate_structured(&request()).expect_err("chain exhausted");
        let message = error.to_string();
        assert!(message.contains("HTTP 401"));
        assert!(message.contains("HTTP 503"));
        assert!(!message.contains("secret-token-must-not-appear"));
        assert!(!message.contains("private-response-body"));
    }
}
