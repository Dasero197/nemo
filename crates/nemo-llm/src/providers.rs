//! Configuration non secrète et sélection des fournisseurs LLM.
//!
//! Les profils peuvent décrire les API natives Anthropic/Gemini, les API compatibles
//! OpenAI et les runtimes locaux Ollama/llama.cpp. Aucun secret n'est stocké ici.

mod credentials;
mod model;
mod profile;
mod registry;

#[cfg(test)]
mod tests;

pub use credentials::{
    CredentialKeyringStatus, CredentialResolver, CredentialSource, EnvironmentCredentialResolver,
    KeyringCredentialResolver, ProviderCredentialInspection, delete_provider_credential,
    inspect_provider_credential, store_provider_credential,
};
pub(super) use model::percent_of;
pub use model::{
    ProviderContextAccounting, ProviderDigestBudgetRatios, ProviderDigestTokenBudgets,
    ProviderModelContract, ProviderMultimodalAccounting, ProviderOutputEstimation,
    ProviderRequestAccounting, ProviderRuntimeConfig, ProviderTokenCountingScope,
    ProviderTokenizerBackend, ProviderTokenizerConfig,
};
pub use profile::{ProviderKind, ProviderProfile, ProviderProtocol};
pub use registry::{DefaultSource, DefaultsRegistry, ProviderRegistry, ResolvedDefault};

use thiserror::Error;

pub(super) const MAX_FALLBACK_PROFILES: usize = 8;

/// Erreurs de configuration indépendantes du transport HTTP.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProviderConfigError {
    #[error("configuration fournisseur invalide : {0}")]
    Invalid(String),
    #[error("fournisseur `{0}` introuvable")]
    NotFound(String),
    #[error("identifiant absent ; définir la variable d'environnement `{0}`")]
    MissingCredential(String),
    #[error(
        "identifiant absent pour le profil `{0}` ; exécute `nemo config providers set-credential {0}` ou configure sa variable d'environnement"
    )]
    MissingProviderCredential(String),
    #[error("coffre système indisponible : {0}")]
    CredentialStore(String),
}
