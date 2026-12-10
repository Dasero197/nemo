//! Façade de résolution des providers et d'exécution des opérations IA.
use std::sync::Arc;

use crate::{
    AiCapability, AiConfig, AiConfigStore, AiError, AiExecutionEngine, AiExecutionReport,
    AiExecutionRequest,
    AiEventSink, AiOperationStrategy, CredentialResolver, FallbackProvider,
    KeyringCredentialResolver, LlmProvider, ProviderAdapter, ProviderRegistry,
    ProviderRoute, ProviderRuntimeManager, AiUsageStore,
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
    pub fn with_credential_resolver(
        config: AiConfig,
        credentials: Arc<dyn CredentialResolver>,
    ) -> Result<Self, AiError> {
        config
            .validate()
            .map_err(|error| AiError::Configuration(error.to_string()))?;
        let runtime_manager = ProviderRuntimeManager::global();
        let data_root = nemo_config::user_data_directory()
            .map_err(|error| AiError::Configuration(error.to_string()))?;
        let usage_store = Arc::new(
            AiUsageStore::open(data_root.join("ai").join("usage.sqlite3"))
                .map_err(AiError::Storage)?,
        );
        let execution = AiExecutionEngine::new(runtime_manager.clone())
            .with_usage_store(Arc::clone(&usage_store));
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
    pub fn usage_store(&self) -> &AiUsageStore { &self.usage_store }

    #[must_use]
    pub fn registry(&self) -> &ProviderRegistry { &self.registry }

    pub fn resolve_profile(
        &self,
        capability: AiCapability,
        explicit_profile: Option<&str>,
    ) -> Result<crate::ResolvedProvider<'_>, AiError> {
        self.registry.resolve_for(capability, explicit_profile)
            .map_err(|error| AiError::Configuration(error.to_string()))
    }

    /// Construit la chaîne d'adaptateurs pour une capacité structurée.
    /// Les profils sans credentials sont conservés comme routes indisponibles,
    /// afin qu'un fallback configuré puisse être utilisé sans exposer de secrets.
    fn build_structured_provider(
        &self,
        capability: AiCapability,
        explicit_profile: Option<&str>,
    ) -> Result<Box<dyn LlmProvider>, AiError> {
        if !matches!(capability, AiCapability::TextGeneration | AiCapability::Decision) {
            return Err(AiError::Configuration(format!(
                "la capacité `{capability}` ne possède pas encore d'adaptateur de génération JSON"
            )));
        }
        let selected = self.resolve_profile(capability, explicit_profile)?;
        let chain = self
            .registry
            .fallback_chain_for(&selected.profile.id, capability)
            .map_err(|error| AiError::Configuration(error.to_string()))?;
        let mut routes = Vec::with_capacity(chain.len());
        for profile in chain {
            let credential = match self.credentials.resolve(&profile) {
                Ok(secret) => secret,
                Err(crate::ProviderConfigError::MissingCredential(_)
                    | crate::ProviderConfigError::MissingProviderCredential(_)) => {
                        routes.push(ProviderRoute::unavailable(profile)?);
                        continue;
                    }
                Err(error) => return Err(AiError::Configuration(error.to_string())),
            };
            let adapter = ProviderAdapter::new(profile.clone(), credential)?;
            routes.push(ProviderRoute::available(profile, Box::new(adapter))?);
        }
        let fallback = FallbackProvider::new_with_runtime_manager(routes, self.runtime_manager.clone())?;
        Ok(Box::new(fallback))
    }

    pub fn execute(
        &self,
        vault: &Vault,
        operation_id: Option<&str>,
        explicit_profile: Option<&str>,
        strategy: &dyn AiOperationStrategy,
        input: &Value,
        events: &dyn AiEventSink,
    ) -> Result<(Value, AiExecutionReport), AiError> {
        let capability = strategy.capability();
        let resolved = self.resolve_profile(capability, explicit_profile)?;
        let profile = resolved.profile.clone();
        let provider = self.build_structured_provider(capability, Some(&profile.id))?;
        self.execution.execute(AiExecutionRequest {
            vault,
            operation_id,
            profile: &profile,
            provider: provider.as_ref(),
            strategy,
            input,
            events,
        })
    }
}
