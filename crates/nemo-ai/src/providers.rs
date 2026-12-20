//! Configuration non secrète et sélection des fournisseurs LLM.
//!
//! Les profils peuvent décrire les API natives Anthropic/Gemini, les API compatibles
//! OpenAI et les runtimes locaux Ollama/llama.cpp. Aucun secret n'est stocké ici.

mod connection;
mod credentials;
mod model;
mod profile;
mod registry;

pub use connection::ProviderConnection;
pub use credentials::{
    CredentialKeyringStatus, CredentialResolver, CredentialSource, EnvironmentCredentialResolver,
    KeyringCredentialResolver, ProviderCredentialInspection,
    copy_connection_credential_to_provider, copy_provider_credential_to_connection,
    delete_connection_credential, delete_provider_credential, inspect_connection_credential,
    inspect_provider_credential, provider_has_own_credential, resolve_connection_credential,
    store_connection_credential, store_provider_credential,
};
pub(super) use model::percent_of;
pub use model::{
    ProviderContextAccounting, ProviderModelContract, ProviderOutputEstimation,
    ProviderRequestAccounting, ProviderRuntimeConfig, ProviderTokenBudgetRatios,
    ProviderTokenBudgets, ProviderTokenCountingScope, ProviderTokenizerBackend,
    ProviderTokenizerConfig,
};
pub use profile::{
    MAX_PROVIDER_TIMEOUT_SECONDS, ProviderDiscoveredValues, ProviderKind, ProviderPricing,
    ProviderProfile, ProviderProtocol, ProviderStructuredOutputMode,
};
pub use registry::{
    DefaultSource, ProviderRegistry, ResolvedDefault, ResolvedProvider, RetiredProfile,
};

use thiserror::Error;

/// Erreurs de configuration indépendantes du transport HTTP.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProviderConfigError {
    #[error("configuration fournisseur invalide : {0}")]
    Invalid(String),
    #[error("fournisseur `{0}` introuvable")]
    NotFound(String),
    #[error("identifiant absent ; définir la variable d'environnement `{0}`")]
    MissingCredential(String),
    /// Aucun identifiant pour ce profil (ni trousseau, ni variable d'environnement).
    /// L'interface appelante indique comment l'enregistrer.
    #[error("identifiant absent pour le profil fournisseur `{0}`")]
    MissingProviderCredential(String),
    #[error("coffre système indisponible : {0}")]
    CredentialStore(String),
}

#[cfg(test)]
mod tests;
