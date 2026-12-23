//! Configuration non secrète et sélection des fournisseurs LLM.
//!
//! Les profils peuvent décrire les API natives Anthropic/Gemini, les API compatibles
//! OpenAI et les runtimes locaux Ollama/llama.cpp. Aucun secret n'est stocké ici.

mod connection;
pub(crate) mod credentials;
mod model;
mod profile;
mod registry;
mod secret_store;

pub use connection::ProviderConnection;
pub use credentials::{
    CredentialKeyringStatus, CredentialResolver, CredentialSource, EnvironmentCredentialResolver,
    ProviderCredentialInspection,
};
pub(super) use model::percent_of;
pub use model::{
    ProviderContextAccounting, ProviderModelContract, ProviderOutputEstimation,
    ProviderRequestAccounting, ProviderRuntimeConfig, ProviderTokenBudgetRatios,
    ProviderTokenBudgets, ProviderTokenCountingScope, ProviderTokenizerBackend,
    ProviderTokenizerConfig,
};
pub(crate) use profile::valid_environment_name;
pub use profile::{
    BaseUrlSecurity, MAX_PROVIDER_TIMEOUT_SECONDS, ModelBoundValue, ModelTarget,
    ProviderDiscoveredValues, ProviderKind, ProviderPricing, ProviderProfile, ProviderProtocol,
    ProviderStructuredOutputMode, TargetChangeReport, base_url_security, is_valid_environment_name,
    validate_base_url, validate_model_id,
};
pub use registry::{
    ConnectionChange, DefaultSource, ProviderRegistry, ResolvedDefault, ResolvedProvider,
    RetiredProfile,
};
#[cfg(any(test, feature = "test-support"))]
pub use secret_store::MemorySecretStore;
pub use secret_store::{KeyringSecretStore, SecretStore, SecretStoreError, SecretStoreFailure};

use thiserror::Error;

/// Erreurs de configuration indépendantes du transport HTTP.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProviderConfigError {
    #[error("configuration fournisseur invalide : {0}")]
    Invalid(String),
    /// HTTP en clair vers un serveur qui n'est pas la machine elle-même, sans
    /// autorisation. Le message ne nomme aucune commande : `nemo-ai` ignore par
    /// où l'utilisateur est passé, c'est l'interface qui dit quoi faire.
    #[error(
        "configuration fournisseur invalide : un serveur distant doit utiliser HTTPS ; HTTP ne chiffre ni la clé ni les textes envoyés et n'est accepté sans autorisation explicite que vers cette machine"
    )]
    InsecureHttp,
    #[error(
        "profil fournisseur `{0}` introuvable ; `nemo config providers list` montre les profils"
    )]
    NotFound(String),
    #[error("connexion `{0}` introuvable ; crée-la avec `nemo config providers connections add`")]
    ConnectionNotFound(String),
    /// Aucun profil ne déclare la capacité demandée et aucun défaut ne la couvre.
    #[error(
        "aucun profil fournisseur ne déclare la capacité `{0}` ; ajoute-en un avec `nemo config providers add <id> --kind <type> --model <modèle> --capability <capacité>`"
    )]
    NoCompatibleProfile(crate::AiCapability),
    /// Une autre commande tient le verrou du registre au-delà de l'attente permise.
    #[error("une autre commande Nemo modifie la configuration IA ; réessaie dans un instant")]
    Busy,
    #[error("identifiant absent ; définir la variable d'environnement `{0}`")]
    MissingCredential(String),
    /// Aucun identifiant pour ce profil (ni trousseau, ni variable d'environnement).
    /// L'interface appelante indique comment l'enregistrer.
    #[error("identifiant absent pour le profil fournisseur `{0}`")]
    MissingProviderCredential(String),
    /// Le coffre des clés a échoué ; le message dit pourquoi, en français.
    #[error("{0}")]
    CredentialStore(SecretStoreError),
    /// La clé enregistrée a été saisie pour une autre adresse que celle que
    /// vise aujourd'hui son propriétaire : elle n'est ni lue ni envoyée.
    #[error(
        "la clé enregistrée pour `{owner}` valait pour {bound_url} ; `{owner}` vise maintenant {live_url} : Nemo ne l'enverra pas à une autre adresse"
    )]
    CredentialBoundElsewhere { owner: String, bound_url: String, live_url: String },
}

impl ProviderConfigError {
    /// Nature de l'échec du coffre, quand l'erreur en vient.
    #[must_use]
    pub const fn credential_store_failure(&self) -> Option<SecretStoreFailure> {
        match self {
            Self::CredentialStore(error) => Some(error.failure()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
