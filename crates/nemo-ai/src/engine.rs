//! Façade de résolution des providers et d'exécution des opérations IA.
use std::sync::Arc;

use crate::{
    AiCancellation, AiCapability, AiConfig, AiConfigStore, AiError, AiEventSink, AiExecutionEngine,
    AiExecutionReport, AiExecutionRequest, AiOperationStrategy, AiUsageStore, CredentialResolver,
    FallbackProvider, LlmProvider, ProviderAdapter, ProviderModelContract, ProviderProfile,
    ProviderRegistry, ProviderRoute, ProviderRuntimeManager, ProviderTokenBudgetRatios,
};
use nemo_vault::Vault;
use serde_json::Value;

/// Point d'entrée unique des consommateurs Nemo.
pub struct AiEngine {
    registry: ProviderRegistry,
    runtime_manager: ProviderRuntimeManager,
    execution: AiExecutionEngine,
    usage_store: Arc<AiUsageStore>,
    credentials: Arc<dyn CredentialResolver>,
}

impl AiEngine {
    /// Variante destinée aux intégrateurs qui possèdent leur propre coffre de secrets.
    /// Le registre runtime et l'usage sont ceux, persistants, de l'utilisateur ;
    /// s'ils sont indisponibles, la construction échoue plutôt que de laisser les
    /// quotas ne valoir que pour ce processus.
    pub fn with_credential_resolver(
        config: AiConfig,
        credentials: Arc<dyn CredentialResolver>,
    ) -> Result<Self, AiError> {
        let runtime_manager = ProviderRuntimeManager::global()?;
        let data_root = nemo_config::user_data_directory()
            .map_err(|error| AiError::Configuration(error.to_string()))?;
        let usage_store = Arc::new(
            AiUsageStore::open(data_root.join("ai").join("usage.sqlite3"))
                .map_err(AiError::Storage)?,
        );
        Self::from_parts(AiEngineParts { config, credentials, runtime_manager, usage_store })
    }

    /// Construit le moteur à partir de composants explicites (tests, intégrateurs,
    /// répertoires de données non standard).
    pub fn from_parts(parts: AiEngineParts) -> Result<Self, AiError> {
        let AiEngineParts { config, credentials, runtime_manager, usage_store } = parts;
        config.validate().map_err(|error| AiError::Configuration(error.to_string()))?;
        let pricing = config.providers.providers.iter().filter_map(|profile| {
            profile.pricing.clone().map(|pricing| (profile.id.clone(), pricing))
        });
        let execution = AiExecutionEngine::new(runtime_manager.clone())
            .with_usage_store(Arc::clone(&usage_store))
            .with_pricing_catalog(pricing);
        Ok(Self {
            registry: config.providers,
            runtime_manager,
            execution,
            usage_store,
            credentials,
        })
    }

    /// Moteur du registre de `store`, qui lit les clés selon leurs liaisons.
    pub fn load(store: &AiConfigStore) -> Result<Self, AiError> {
        let config = store.load().map_err(|error| AiError::Configuration(error.to_string()))?;
        Self::with_credential_resolver(config, Arc::new(store.credential_resolver()))
    }

    pub fn load_user_default() -> Result<Self, AiError> {
        let store = AiConfigStore::user_default()
            .map_err(|error| AiError::Configuration(error.to_string()))?;
        Self::load(&store)
    }

    #[must_use]
    pub fn usage_store(&self) -> &AiUsageStore {
        &self.usage_store
    }

    /// Cooldowns actifs, chacun avec les profils configurés qui partagent son compte.
    pub fn active_cooldowns(&self) -> Result<Vec<crate::CooldownEntry>, AiError> {
        let max_seconds_for = |quota_key: &str| {
            self.registry
                .providers
                .iter()
                .filter(|profile| profile.runtime.quota_key(&profile.id) == quota_key)
                .map(|profile| profile.runtime.cooldown_max_seconds)
                .max()
                .unwrap_or(0)
        };
        let mut entries =
            self.runtime_manager.active_cooldowns(&max_seconds_for).map_err(AiError::Provider)?;
        for entry in &mut entries {
            entry.profile_ids = self
                .registry
                .providers
                .iter()
                .filter(|profile| profile.runtime.quota_key(&profile.id) == entry.quota_key)
                .map(|profile| profile.id.clone())
                .collect();
        }
        Ok(entries)
    }

    /// Lève le cooldown d'un profil (et des profils de son groupe de quotas), ou
    /// tous les cooldowns sans profil. Les compteurs RPM/TPM/RPD restent intacts.
    pub fn clear_cooldowns(&self, profile_id: Option<&str>) -> Result<usize, AiError> {
        let quota_key = match profile_id {
            Some(id) => Some(
                self.registry
                    .get(id)
                    .map(|profile| profile.runtime.quota_key(&profile.id).to_owned())
                    .ok_or_else(|| AiError::UnknownProfile(id.to_owned()))?,
            ),
            None => None,
        };
        self.runtime_manager.clear_cooldowns(quota_key.as_deref()).map_err(AiError::Provider)
    }

    #[must_use]
    pub fn registry(&self) -> &ProviderRegistry {
        &self.registry
    }

    pub fn resolve_profile(
        &self,
        capability: AiCapability,
        explicit_profile: Option<&str>,
    ) -> Result<crate::ResolvedProvider<'_>, AiError> {
        self.registry.resolve_for(capability, explicit_profile).map_err(AiError::from)
    }

    /// Résout le profil primaire demandé pour une capacité, puis applique les
    /// seuls ajustements autorisés. Endpoint, HTTP non sécurisé, identifiants,
    /// quotas, retries et fallbacks restent toujours ceux de la configuration.
    fn select_profile(
        &self,
        capability: AiCapability,
        selection: &AiProfileSelection,
        adjustment: &AiProfileAdjustment,
    ) -> Result<ProviderProfile, AiError> {
        let explicit = match selection {
            AiProfileSelection::Default => None,
            AiProfileSelection::Named(id) => Some(id.as_str()),
        };
        let mut profile = self.resolve_profile(capability, explicit)?.profile.clone();
        adjustment.apply(&mut profile);
        profile.validate().map_err(|error| AiError::Configuration(error.to_string()))?;
        Ok(profile)
    }

    /// Construit la chaîne d'adaptateurs pour une capacité structurée, à partir
    /// du profil primaire puis des fallbacks configurés compatibles.
    /// Les profils sans credentials sont conservés comme routes indisponibles,
    /// afin qu'un fallback configuré puisse être utilisé sans exposer de secrets.
    fn build_structured_provider(
        &self,
        capability: AiCapability,
        primary: &ProviderProfile,
        overrides: &AiRouteOverrides,
        use_fallbacks: bool,
    ) -> Result<Box<dyn LlmProvider>, AiError> {
        if !capability.uses_generation_budgets() {
            return Err(AiError::Configuration(format!(
                "la capacité `{capability}` ne possède pas encore d'adaptateur de génération JSON"
            )));
        }
        let chain = if use_fallbacks {
            self.registry.fallback_chain_for(&primary.id, capability).map_err(AiError::from)?
        } else {
            vec![primary.clone()]
        };
        let mut routes = Vec::with_capacity(chain.len());
        for profile in chain {
            let mut profile = if profile.id == primary.id { primary.clone() } else { profile };
            overrides.apply(&mut profile)?;
            // Une clé absente ou illisible (trousseau injoignable) n'écarte que ce
            // profil : les suivants de la chaîne servent encore.
            let credential = match self.credentials.resolve(&profile) {
                Ok(secret) => secret,
                Err(
                    crate::ProviderConfigError::MissingCredential(_)
                    | crate::ProviderConfigError::MissingProviderCredential(_),
                ) => {
                    routes.push(ProviderRoute::unavailable(profile)?);
                    continue;
                }
                Err(crate::ProviderConfigError::CredentialStore(error)) => {
                    tracing::warn!(profile_id = %profile.id, cause = %error, "clé du profil illisible");
                    routes.push(ProviderRoute::unavailable(profile)?);
                    continue;
                }
                Err(error @ crate::ProviderConfigError::CredentialBoundElsewhere { .. }) => {
                    tracing::warn!(profile_id = %profile.id, cause = %error, "clé du profil liée à une autre adresse");
                    routes.push(ProviderRoute::unavailable(profile)?);
                    continue;
                }
                Err(error) => return Err(AiError::Configuration(error.to_string())),
            };
            let adapter = ProviderAdapter::new(profile.clone(), credential)?;
            routes.push(ProviderRoute::available(profile, Box::new(adapter))?);
        }
        let fallback =
            FallbackProvider::new_with_runtime_manager(routes, self.runtime_manager.clone())?;
        Ok(Box::new(fallback))
    }

    /// Construit la route structurée d'une capacité (profil primaire, fallbacks
    /// configurés, quotas, retries et cooldown partagés) pour un consommateur qui
    /// pilote encore lui-même ses appels. Le profil renvoyé est celui de la route
    /// primaire, ajustements et réglages communs appliqués.
    pub fn structured_route(&self, request: AiRouteRequest) -> Result<AiStructuredRoute, AiError> {
        let mut profile =
            self.select_profile(request.capability, &request.selection, &request.adjustment)?;
        request.every_route.apply(&mut profile)?;
        let provider = self.build_structured_provider(
            request.capability,
            &profile,
            &request.every_route,
            request.use_fallbacks,
        )?;
        Ok(AiStructuredRoute { profile, provider, execution: self.execution.clone() })
    }

    /// Exécute une opération métier de bout en bout : sélection du profil,
    /// construction des routes, budgets, runtime, checkpoints, usage et événements.
    pub fn execute(
        &self,
        request: AiOperationRequest<'_>,
    ) -> Result<(Value, AiExecutionReport), AiError> {
        let capability = request.strategy.capability();
        let profile = self.select_profile(capability, &request.profile, &request.adjustment)?;
        let provider = self.build_structured_provider(
            capability,
            &profile,
            &AiRouteOverrides::default(),
            true,
        )?;
        self.execution.execute(AiExecutionRequest {
            vault: request.vault,
            operation_id: request.operation_id,
            profile: &profile,
            provider: provider.as_ref(),
            strategy: request.strategy,
            input: request.input,
            events: request.events,
            cancellation: request.cancellation,
            run: request.run,
        })
    }
}

impl AiEngine {
    /// Transcrit un audio avec le profil résolu pour la capacité `transcription`
    /// (profil nommé ou défaut de la capacité), via le runtime partagé, les
    /// retries du profil et le catalogue d'usage. Aucune route fallback n'est
    /// utilisée : un profil incompatible ou sans identifiant échoue avant tout
    /// appel réseau.
    pub fn transcribe(
        &self,
        input: AiTranscriptionInput<'_>,
    ) -> Result<crate::AiTranscriptionOutcome, AiError> {
        let AiTranscriptionInput {
            profile: selection,
            audio,
            language_codes,
            vocabulary,
            word_timestamps,
            cancellation,
        } = input;
        let explicit = match &selection {
            AiProfileSelection::Default => None,
            AiProfileSelection::Named(id) => Some(id.as_str()),
        };
        let profile = self.resolve_profile(AiCapability::Transcription, explicit)?.profile.clone();
        if !profile.kind.supports_audio_transcription() {
            return Err(AiError::Configuration(format!(
                "le profil `{}` utilise le protocole `{}`, qui ne propose pas de transcription audio dans Nemo",
                profile.id,
                profile.kind.as_str()
            )));
        }
        let credential = match self.credentials.resolve(&profile) {
            Ok(secret) => secret,
            Err(
                crate::ProviderConfigError::MissingCredential(_)
                | crate::ProviderConfigError::MissingProviderCredential(_)
                | crate::ProviderConfigError::CredentialStore(_)
                | crate::ProviderConfigError::CredentialBoundElsewhere { .. },
            ) => {
                return Err(AiError::Provider(crate::LlmError::MissingCredential {
                    profile_id: profile.id.clone(),
                }));
            }
            Err(error) => return Err(AiError::Configuration(error.to_string())),
        };
        let adapter = ProviderAdapter::new(profile.clone(), credential)?;
        let request = crate::AudioTranscriptionRequest {
            model: profile.model.clone(),
            audio,
            language_codes,
            vocabulary,
            word_timestamps,
        };
        self.execution.transcribe(&profile, &adapter, &request, cancellation)
    }
}

/// Demande de transcription audio adressée à [`AiEngine::transcribe`].
#[derive(Debug, Clone)]
pub struct AiTranscriptionInput<'a> {
    pub profile: AiProfileSelection,
    pub audio: crate::AudioPayload,
    /// Langues attendues (BCP 47) ; vide pour la détection automatique.
    pub language_codes: Vec<String>,
    /// Termes à favoriser (noms propres, jargon du cours).
    pub vocabulary: Vec<String>,
    pub word_timestamps: bool,
    pub cancellation: Option<&'a AiCancellation>,
}

/// Composants explicites d'un [`AiEngine`].
pub struct AiEngineParts {
    pub config: AiConfig,
    pub credentials: Arc<dyn CredentialResolver>,
    pub runtime_manager: ProviderRuntimeManager,
    pub usage_store: Arc<AiUsageStore>,
}

/// Choix du profil primaire d'une opération.
#[derive(Debug, Clone, Default)]
pub enum AiProfileSelection {
    /// Profil par défaut configuré pour la capacité de la stratégie.
    #[default]
    Default,
    /// Profil enregistré désigné explicitement.
    Named(String),
}

/// Ajustements ponctuels autorisés sur le profil sélectionné : modèle et
/// calibration uniquement. Les champs de sécurité et de coût (endpoint, HTTP non
/// sécurisé, identifiants, quotas, retries, fallbacks) ne sont pas ajustables.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AiProfileAdjustment {
    pub model: Option<String>,
    pub temperature: Option<f32>,
    pub max_context_tokens: Option<u32>,
    pub max_input_tokens: Option<u32>,
    pub max_supported_output_tokens: Option<u32>,
    pub model_contract: Option<ProviderModelContract>,
    pub token_budget_ratios: Option<ProviderTokenBudgetRatios>,
}

impl AiProfileAdjustment {
    fn apply(&self, profile: &mut ProviderProfile) {
        if let Some(model) = &self.model
            && *model != profile.model
        {
            profile.model.clone_from(model);
            // Le tarif configuré vaut pour le modèle enregistré : un autre modèle
            // n'a pas de coût connu.
            profile.pricing = None;
        }
        if let Some(temperature) = self.temperature {
            profile.temperature = temperature;
        }
        if self.max_context_tokens.is_some() {
            profile.max_context_tokens = self.max_context_tokens;
        }
        if self.max_input_tokens.is_some() {
            profile.max_input_tokens = self.max_input_tokens;
        }
        if self.max_supported_output_tokens.is_some() {
            profile.max_supported_output_tokens = self.max_supported_output_tokens;
        }
        if let Some(contract) = &self.model_contract {
            profile.model_contract = contract.clone();
        }
        if let Some(ratios) = &self.token_budget_ratios {
            profile.token_budget_ratios = ratios.clone();
        }
    }
}

/// Réglages opérationnels appliqués à chaque route (primaire et fallbacks),
/// sans jamais changer le modèle propre d'une route.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AiRouteOverrides {
    pub temperature: Option<f32>,
    pub timeout_seconds: Option<u64>,
}

impl AiRouteOverrides {
    fn apply(&self, profile: &mut ProviderProfile) -> Result<(), AiError> {
        if let Some(temperature) = self.temperature {
            profile.temperature = temperature;
        }
        if let Some(timeout_seconds) = self.timeout_seconds {
            profile.timeout_seconds = timeout_seconds;
        }
        profile.validate().map_err(|error| AiError::Configuration(error.to_string()))
    }
}

/// Demande de construction d'une route structurée par [`AiEngine::structured_route`].
#[derive(Debug, Clone)]
pub struct AiRouteRequest {
    pub capability: AiCapability,
    pub selection: AiProfileSelection,
    /// Ajustements de modèle/calibration du seul profil primaire.
    pub adjustment: AiProfileAdjustment,
    /// Réglages communs à toutes les routes.
    pub every_route: AiRouteOverrides,
    /// `false` limite la route au profil primaire.
    pub use_fallbacks: bool,
}

/// Route prête à l'emploi : profil primaire effectif, fournisseur composé et
/// moteur d'exécution partageant le runtime et l'usage de l'[`AiEngine`].
pub struct AiStructuredRoute {
    pub profile: ProviderProfile,
    pub provider: Box<dyn LlmProvider>,
    pub execution: AiExecutionEngine,
}

impl AiStructuredRoute {
    /// Vue empruntée de la route, pour exécuter des opérations métier.
    #[must_use]
    pub fn as_route(&self) -> crate::AiRoute<'_> {
        crate::AiRoute {
            profile: &self.profile,
            provider: self.provider.as_ref(),
            execution: &self.execution,
        }
    }
}

/// Demande d'exécution d'une opération métier par [`AiEngine`].
pub struct AiOperationRequest<'a> {
    pub vault: &'a Vault,
    /// Identifiant à réutiliser pour reprendre une opération ; `None` en crée un.
    pub operation_id: Option<&'a str>,
    pub profile: AiProfileSelection,
    /// Ajustements de modèle/calibration ; `AiProfileAdjustment::default()` n'en fait aucun.
    pub adjustment: AiProfileAdjustment,
    pub strategy: &'a dyn AiOperationStrategy,
    pub input: &'a Value,
    pub events: &'a dyn AiEventSink,
    pub cancellation: Option<&'a AiCancellation>,
    /// Retrouver, reprendre ou recalculer une opération existante.
    pub run: crate::AiRunOptions<'a>,
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{Arc, Mutex},
        thread::{self, JoinHandle},
        time::Duration,
    };

    use serde_json::Value;

    use super::{
        AiEngine, AiEngineParts, AiOperationRequest, AiProfileAdjustment, AiProfileSelection,
        AiRouteOverrides, AiRouteRequest,
    };
    use crate::{
        AiCapability, AiConfig, AiError, AiOperationStrategy, AiPromptTemplate, AiStageResult,
        AiUsageQuery, AiUsageStore, AiWorkItem, CredentialResolver, NoopAiEventSink,
        ProviderConfigError, ProviderKind, ProviderProfile, ProviderRuntimeManager,
        StructuredRequest,
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Serveur Ollama simulé qui répond `responses` fois et capture les requêtes.
    struct MockServer {
        base_url: String,
        requests: Arc<Mutex<Vec<String>>>,
        handle: JoinHandle<()>,
    }

    fn spawn_ollama(responses: usize) -> Result<MockServer, Box<dyn std::error::Error>> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let base_url = format!("http://{}", listener.local_addr()?);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&requests);
        let handle = thread::spawn(move || {
            for _ in 0..responses {
                let Ok((mut stream, _)) = listener.accept() else { return };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut bytes = Vec::new();
                let mut buffer = [0_u8; 8192];
                while let Ok(read) = stream.read(&mut buffer) {
                    if read == 0 {
                        break;
                    }
                    bytes.extend_from_slice(&buffer[..read]);
                    let text = String::from_utf8_lossy(&bytes);
                    if let Some((head, body)) = text.split_once("\r\n\r\n") {
                        let length = head
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or_default();
                        if body.len() >= length {
                            break;
                        }
                    }
                }
                if let Ok(mut all) = captured.lock() {
                    all.push(String::from_utf8_lossy(&bytes).into_owned());
                }
                let body = r#"{"message":{"content":"{\"final\":true}"},"done_reason":"stop","prompt_eval_count":10,"eval_count":5}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        Ok(MockServer { base_url, requests, handle })
    }

    impl MockServer {
        fn finish(self) -> Result<Vec<String>, Box<dyn std::error::Error>> {
            self.handle.join().map_err(|_| "thread HTTP de test paniqué")?;
            Ok(self.requests.lock().map_err(|_| "mutex")?.clone())
        }
    }

    /// Variable qui simule un trousseau injoignable pour le profil qui la déclare.
    const UNREACHABLE_KEYRING: &str = "NEMO_TEST_UNREACHABLE_KEYRING";

    /// Aucun secret disponible : un profil qui en exige un est indisponible.
    struct NoSecrets;

    impl CredentialResolver for NoSecrets {
        fn resolve(
            &self,
            profile: &ProviderProfile,
        ) -> Result<Option<String>, ProviderConfigError> {
            match profile.credential_env.as_deref() {
                Some(UNREACHABLE_KEYRING) => {
                    Err(ProviderConfigError::CredentialStore(crate::SecretStoreError::new(
                        crate::SecretStoreFailure::Unavailable,
                        "trousseau de test injoignable",
                    )))
                }
                Some(variable) => Err(ProviderConfigError::MissingCredential(variable.to_owned())),
                None => Ok(None),
            }
        }
    }

    struct OneShot(AiCapability);

    impl AiOperationStrategy for OneShot {
        fn operation_type(&self) -> &'static str {
            "engine_facade_test"
        }
        fn capability(&self) -> AiCapability {
            self.0
        }
        fn semantic_version(&self) -> &'static str {
            "engine-facade-v1"
        }
        fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
            Ok(AiPromptTemplate {
                prompt_version: "engine-facade-v1".to_owned(),
                system_prompt: "Return a JSON object.".to_owned(),
                user_prompt: "Return final true.".to_owned(),
                response_schema: serde_json::json!({"type": "object"}),
                output_estimation_input: None,
                temperature: 0.0,
            })
        }
        fn map_items(&self, _input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
            Ok(Vec::new())
        }
        fn build_map(&self, _items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
            self.build_one_shot(&Value::Null)
        }
        fn build_reduce(&self, _children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
            self.build_one_shot(&Value::Null)
        }
        fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
            Ok(root.value)
        }
    }

    fn local_profile(
        id: &str,
        base_url: &str,
    ) -> Result<ProviderProfile, Box<dyn std::error::Error>> {
        let mut profile =
            ProviderProfile::new(id.to_owned(), ProviderKind::Ollama, "local-model".to_owned());
        profile.base_url = Some(base_url.to_owned());
        profile.max_context_tokens = Some(16_384);
        profile.max_input_tokens = Some(16_384);
        profile.max_supported_output_tokens = Some(4_096);
        profile.retry_policy.max_attempts = 1;
        profile.pricing = Some(crate::ProviderPricing {
            version: "2026-12".to_owned(),
            currency: "EUR".to_owned(),
            input_per_million: 1.0,
            output_per_million: 1.0,
        });
        profile.validate()?;
        Ok(profile)
    }

    fn engine(
        profiles: Vec<ProviderProfile>,
        default: &str,
    ) -> Result<(AiEngine, Arc<AiUsageStore>), Box<dyn std::error::Error>> {
        let mut config = AiConfig::default();
        for profile in profiles {
            config.providers.upsert(profile)?;
        }
        config.providers.set_default_for(AiCapability::TextGeneration, default)?;
        let usage_store = Arc::new(AiUsageStore::open_in_memory()?);
        let engine = AiEngine::from_parts(AiEngineParts {
            config,
            credentials: Arc::new(NoSecrets),
            runtime_manager: ProviderRuntimeManager::new(),
            usage_store: Arc::clone(&usage_store),
        })?;
        Ok((engine, usage_store))
    }

    fn run(
        engine: &AiEngine,
        vault: &nemo_vault::Vault,
        strategy: &OneShot,
        profile: AiProfileSelection,
        adjustment: AiProfileAdjustment,
    ) -> Result<(Value, crate::AiExecutionReport), AiError> {
        engine.execute(AiOperationRequest {
            vault,
            operation_id: None,
            profile,
            adjustment,
            strategy,
            input: &serde_json::json!({}),
            events: &NoopAiEventSink,
            cancellation: None,
            run: crate::AiRunOptions::default(),
        })
    }

    #[test]
    fn executes_end_to_end_over_http_with_usage_and_pricing() -> TestResult {
        let server = spawn_ollama(1)?;
        let (engine, usage) = engine(vec![local_profile("local", &server.base_url)?], "local")?;
        let directory = tempfile::tempdir()?;
        let vault = nemo_vault::Vault::initialize(directory.path().join("vault"), "UTC")?;
        let (result, report) = run(
            &engine,
            &vault,
            &OneShot(AiCapability::TextGeneration),
            AiProfileSelection::Default,
            AiProfileAdjustment::default(),
        )?;
        assert_eq!(result["final"], true);
        assert_eq!(report.served_profile_ids, ["local"]);
        let requests = server.finish()?;
        assert_eq!(requests.len(), 1);
        assert!(requests[0].starts_with("POST /api/chat HTTP/1.1"));
        assert!(requests[0].contains("\"model\":\"local-model\""));
        let rows = usage.list(&AiUsageQuery::default(), 10)?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].provider_profile_id, "local");
        assert!(rows[0].cost.is_some(), "tarif configuré appliqué");
        Ok(())
    }

    #[test]
    fn adjustment_changes_only_model_and_calibration_and_drops_unknown_pricing() -> TestResult {
        let server = spawn_ollama(1)?;
        let (engine, usage) = engine(vec![local_profile("local", &server.base_url)?], "local")?;
        let directory = tempfile::tempdir()?;
        let vault = nemo_vault::Vault::initialize(directory.path().join("vault"), "UTC")?;
        run(
            &engine,
            &vault,
            &OneShot(AiCapability::TextGeneration),
            AiProfileSelection::Named("local".to_owned()),
            AiProfileAdjustment {
                model: Some("other-model".to_owned()),
                max_context_tokens: Some(8_192),
                max_input_tokens: Some(8_192),
                ..AiProfileAdjustment::default()
            },
        )?;
        let requests = server.finish()?;
        // Endpoint inchangé (le serveur simulé a bien reçu l'appel) et modèle ajusté.
        assert!(requests[0].contains("\"model\":\"other-model\""));
        let rows = usage.list(&AiUsageQuery::default(), 10)?;
        assert_eq!(rows[0].model, "other-model");
        assert_eq!(
            rows[0].cost, None,
            "le tarif du modèle enregistré ne s'applique pas à un autre modèle"
        );
        Ok(())
    }

    #[test]
    fn unavailable_credentials_fall_back_to_the_next_configured_route() -> TestResult {
        for variable in ["NEMO_TEST_ABSENT_KEY", UNREACHABLE_KEYRING] {
            fall_back_when_the_key_cannot_be_read(variable)?;
        }
        Ok(())
    }

    fn fall_back_when_the_key_cannot_be_read(variable: &str) -> TestResult {
        let server = spawn_ollama(1)?;
        let mut cloud = local_profile("cloud", "https://cloud.example.invalid")?;
        cloud.credential_env = Some(variable.to_owned());
        cloud.fallback_profiles = vec!["local".to_owned()];
        let (engine, _) = engine(vec![local_profile("local", &server.base_url)?, cloud], "cloud")?;
        let directory = tempfile::tempdir()?;
        let vault = nemo_vault::Vault::initialize(directory.path().join("vault"), "UTC")?;
        let (_, report) = run(
            &engine,
            &vault,
            &OneShot(AiCapability::TextGeneration),
            AiProfileSelection::Default,
            AiProfileAdjustment::default(),
        )?;
        assert_eq!(report.provider_profile_id, "cloud");
        assert_eq!(report.served_profile_ids, ["local"]);
        assert_eq!(server.finish()?.len(), 1);
        Ok(())
    }

    #[test]
    fn rejects_unknown_profiles_and_unsupported_capabilities_before_any_network_call() -> TestResult
    {
        let (engine, usage) = engine(vec![local_profile("local", "http://127.0.0.1:9")?], "local")?;
        let directory = tempfile::tempdir()?;
        let vault = nemo_vault::Vault::initialize(directory.path().join("vault"), "UTC")?;
        let unknown = run(
            &engine,
            &vault,
            &OneShot(AiCapability::TextGeneration),
            AiProfileSelection::Named("absent".to_owned()),
            AiProfileAdjustment::default(),
        );
        match unknown {
            Err(error @ AiError::UnknownProfile(_)) => {
                let text = error.to_string();
                assert!(!text.contains("configuration IA invalide"), "{text}");
                assert!(text.contains("`nemo config providers list`"), "{text}");
            }
            other => panic!("profil inconnu attendu : {other:?}"),
        }
        let transcription = run(
            &engine,
            &vault,
            &OneShot(AiCapability::Transcription),
            AiProfileSelection::Default,
            AiProfileAdjustment::default(),
        );
        assert!(matches!(transcription, Err(AiError::Configuration(_))));
        let invalid = run(
            &engine,
            &vault,
            &OneShot(AiCapability::TextGeneration),
            AiProfileSelection::Default,
            AiProfileAdjustment { max_context_tokens: Some(0), ..AiProfileAdjustment::default() },
        );
        assert!(matches!(invalid, Err(AiError::Configuration(_))));
        assert!(usage.list(&AiUsageQuery::default(), 10)?.is_empty());
        Ok(())
    }

    #[test]
    fn structured_route_applies_common_settings_to_every_route_and_can_skip_fallbacks() -> TestResult
    {
        let server = spawn_ollama(1)?;
        let mut cloud = local_profile("cloud", "https://cloud.example.invalid")?;
        cloud.credential_env = Some("NEMO_TEST_ABSENT_KEY".to_owned());
        cloud.fallback_profiles = vec!["local".to_owned()];
        let (engine, _) = engine(vec![local_profile("local", &server.base_url)?, cloud], "cloud")?;
        let request = AiRouteRequest {
            capability: AiCapability::TextGeneration,
            selection: AiProfileSelection::Default,
            adjustment: AiProfileAdjustment::default(),
            every_route: AiRouteOverrides { temperature: Some(0.4), timeout_seconds: Some(42) },
            use_fallbacks: true,
        };
        let route = engine.structured_route(request.clone())?;
        assert_eq!(route.profile.id, "cloud");
        assert_eq!(route.profile.timeout_seconds, 42);
        let call = StructuredRequest {
            model: route.profile.model.clone(),
            prompt_version: "route-test-v1".to_owned(),
            system_prompt: "system".to_owned(),
            user_prompt: "{}".to_owned(),
            response_schema: serde_json::json!({"type": "object"}),
            temperature: route.profile.temperature,
            max_output_tokens: 64,
        };
        // La route primaire n'a pas d'identifiant : le fallback local répond.
        let response = route.provider.generate_structured(&call)?;
        assert_eq!(response.provider_profile_id.as_deref(), Some("local"));
        assert_eq!(server.finish()?.len(), 1);

        let primary_only =
            engine.structured_route(AiRouteRequest { use_fallbacks: false, ..request })?;
        assert!(primary_only.provider.generate_structured(&call).is_err());

        let invalid = engine.structured_route(AiRouteRequest {
            capability: AiCapability::TextGeneration,
            selection: AiProfileSelection::Default,
            adjustment: AiProfileAdjustment::default(),
            every_route: AiRouteOverrides { temperature: None, timeout_seconds: Some(0) },
            use_fallbacks: true,
        });
        assert!(matches!(invalid, Err(AiError::Configuration(_))));
        Ok(())
    }
}
