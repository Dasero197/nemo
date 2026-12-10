//! Façade de résolution des providers et d'exécution des opérations IA.
use std::sync::Arc;

use crate::{
    AiCancellation, AiCapability, AiConfig, AiConfigStore, AiError, AiEventSink, AiExecutionEngine,
    AiExecutionReport, AiExecutionRequest, AiOperationStrategy, AiUsageStore, CredentialResolver,
    FallbackProvider, KeyringCredentialResolver, LlmProvider, ProviderAdapter,
    ProviderModelContract, ProviderProfile, ProviderRegistry, ProviderRoute,
    ProviderRuntimeManager, ProviderTokenBudgetRatios,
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
    pub fn new(config: AiConfig) -> Result<Self, AiError> {
        Self::with_credential_resolver(config, Arc::new(KeyringCredentialResolver))
    }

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

    pub fn load(store: &AiConfigStore) -> Result<Self, AiError> {
        let config = store.load().map_err(|error| AiError::Configuration(error.to_string()))?;
        Self::new(config)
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

    #[must_use]
    pub fn registry(&self) -> &ProviderRegistry {
        &self.registry
    }

    pub fn resolve_profile(
        &self,
        capability: AiCapability,
        explicit_profile: Option<&str>,
    ) -> Result<crate::ResolvedProvider<'_>, AiError> {
        self.registry
            .resolve_for(capability, explicit_profile)
            .map_err(|error| AiError::Configuration(error.to_string()))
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
    ) -> Result<Box<dyn LlmProvider>, AiError> {
        if !matches!(capability, AiCapability::TextGeneration | AiCapability::Decision) {
            return Err(AiError::Configuration(format!(
                "la capacité `{capability}` ne possède pas encore d'adaptateur de génération JSON"
            )));
        }
        let chain = self
            .registry
            .fallback_chain_for(&primary.id, capability)
            .map_err(|error| AiError::Configuration(error.to_string()))?;
        let mut routes = Vec::with_capacity(chain.len());
        for profile in chain {
            let profile = if profile.id == primary.id { primary.clone() } else { profile };
            let credential = match self.credentials.resolve(&profile) {
                Ok(secret) => secret,
                Err(
                    crate::ProviderConfigError::MissingCredential(_)
                    | crate::ProviderConfigError::MissingProviderCredential(_),
                ) => {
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

    /// Exécute une opération métier de bout en bout : sélection du profil,
    /// construction des routes, budgets, runtime, checkpoints, usage et événements.
    pub fn execute(
        &self,
        request: AiOperationRequest<'_>,
    ) -> Result<(Value, AiExecutionReport), AiError> {
        let capability = request.strategy.capability();
        let profile = self.select_profile(capability, &request.profile, &request.adjustment)?;
        let provider = self.build_structured_provider(capability, &profile)?;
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
    };
    use crate::{
        AiCapability, AiConfig, AiError, AiOperationStrategy, AiPromptTemplate, AiStageResult,
        AiUsageQuery, AiUsageStore, AiWorkItem, CredentialResolver, NoopAiEventSink,
        ProviderConfigError, ProviderKind, ProviderProfile, ProviderRuntimeManager,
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

    /// Aucun secret disponible : un profil qui en exige un est indisponible.
    struct NoSecrets;

    impl CredentialResolver for NoSecrets {
        fn resolve(
            &self,
            profile: &ProviderProfile,
        ) -> Result<Option<String>, ProviderConfigError> {
            match &profile.credential_env {
                Some(variable) => Err(ProviderConfigError::MissingCredential(variable.clone())),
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
        let server = spawn_ollama(1)?;
        let mut cloud = local_profile("cloud", "https://cloud.example.invalid")?;
        cloud.credential_env = Some("NEMO_TEST_ABSENT_KEY".to_owned());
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
        assert!(matches!(unknown, Err(AiError::Configuration(_))));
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
}
