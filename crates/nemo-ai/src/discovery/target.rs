//! Cible d'une découverte : où et avec quelle clé interroger un fournisseur.

use std::fmt;

use super::DiscoveryError;
use crate::{
    CredentialResolver, ProviderConfigError, ProviderConnection, ProviderKind, ProviderProfile,
    StoredCredentialResolver,
    providers::{credentials::environment_value, valid_environment_name},
};

/// Adresse, type et clé d'un fournisseur. La clé n'est conservée qu'en mémoire ;
/// cette structure n'est ni sérialisable ni affichable avec sa clé.
#[derive(Clone)]
pub struct DiscoveryTarget {
    kind: ProviderKind,
    base_url: String,
    allow_insecure_http: bool,
    credential: Option<String>,
    owner: String,
}

impl fmt::Debug for DiscoveryTarget {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DiscoveryTarget")
            .field("kind", &self.kind)
            .field("base_url", &self.base_url)
            .field("owner", &self.owner)
            .field("credential", &self.credential.as_ref().map(|_| "<masquée>"))
            .finish()
    }
}

impl DiscoveryTarget {
    /// Cible d'une connexion partagée : sa clé vient du coffre, si elle a été
    /// saisie pour cette adresse, puis de sa variable.
    pub fn from_connection(
        resolver: &StoredCredentialResolver,
        connection: &ProviderConnection,
    ) -> Result<Self, DiscoveryError> {
        connection.validate().map_err(config_error)?;
        let credential = resolver.resolve_connection(connection).map_err(credential_error)?;
        Self::checked(
            connection.kind,
            connection.effective_base_url().to_owned(),
            connection.allow_insecure_http,
            credential,
            connection.id.clone(),
        )
    }

    /// Cible d'un profil : même adresse et même clé que ses appels.
    pub fn from_profile(
        profile: &ProviderProfile,
        resolver: &dyn CredentialResolver,
    ) -> Result<Self, DiscoveryError> {
        let credential = resolver.resolve(profile).map_err(credential_error)?;
        Self::checked(
            profile.kind,
            profile.effective_base_url().to_owned(),
            profile.allow_insecure_http,
            credential,
            profile.connection.clone().unwrap_or_else(|| profile.id.clone()),
        )
    }

    /// Cible explicite, par exemple une clé saisie avant d'enregistrer quoi que ce soit.
    pub fn with_credential(
        kind: ProviderKind,
        base_url: Option<String>,
        allow_insecure_http: bool,
        credential: Option<String>,
    ) -> Result<Self, DiscoveryError> {
        let mut connection = ProviderConnection::new("discovery".to_owned(), kind);
        connection.base_url = base_url;
        connection.allow_insecure_http = allow_insecure_http;
        connection.validate().map_err(config_error)?;
        Self::checked(
            kind,
            connection.effective_base_url().to_owned(),
            allow_insecure_http,
            credential,
            kind.as_str().to_owned(),
        )
    }

    /// Cible explicite dont la clé vient de la variable d'environnement `variable`.
    /// Un nom invalide n'est jamais recopié dans l'erreur : c'est souvent la clé
    /// elle-même, collée à la place du nom.
    pub fn from_environment(
        kind: ProviderKind,
        base_url: Option<String>,
        allow_insecure_http: bool,
        variable: &str,
    ) -> Result<Self, DiscoveryError> {
        if !valid_environment_name(variable) {
            return Err(DiscoveryError::InvalidVariableName);
        }
        let credential = environment_value(Some(variable))
            .map_err(|error| DiscoveryError::Invalid(error.to_string()))?
            .ok_or_else(|| DiscoveryError::MissingVariable(variable.to_owned()))?;
        Self::with_credential(kind, base_url, allow_insecure_http, Some(credential))
    }

    fn checked(
        kind: ProviderKind,
        base_url: String,
        allow_insecure_http: bool,
        credential: Option<String>,
        owner: String,
    ) -> Result<Self, DiscoveryError> {
        let credential = credential.map(|value| value.trim().to_owned());
        if credential.as_ref().is_some_and(|value| {
            value.is_empty() || value.len() > 8_192 || value.chars().any(char::is_control)
        }) {
            return Err(DiscoveryError::Invalid(
                "clé vide, trop longue ou contenant des caractères de contrôle".to_owned(),
            ));
        }
        if kind.requires_api_credential() && credential.is_none() {
            return Err(DiscoveryError::MissingCredential(owner));
        }
        Ok(Self { kind, base_url, allow_insecure_http, credential, owner })
    }

    #[must_use]
    pub const fn kind(&self) -> ProviderKind {
        self.kind
    }

    /// URL racine effective, sans slash terminal.
    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    #[must_use]
    pub const fn allow_insecure_http(&self) -> bool {
        self.allow_insecure_http
    }

    pub(crate) fn credential(&self) -> Option<&str> {
        self.credential.as_deref()
    }

    /// Même compte : même type, même adresse et même clé. Sert à ne lister qu'une
    /// fois les modèles de profils qui partagent un compte sans connexion.
    #[must_use]
    pub fn same_account(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.base_url == other.base_url
            && self.credential == other.credential
    }

    /// Connexion ou profil nommé dans les messages d'erreur.
    #[must_use]
    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// Racine du serveur sans le suffixe `/v1` d'une API compatible OpenAI.
    pub(super) fn server_root(&self) -> &str {
        self.base_url.strip_suffix("/v1").unwrap_or(&self.base_url)
    }

    /// Base des routes `/v1/...` d'un serveur compatible OpenAI (llama.cpp).
    pub(super) fn openai_v1_base(&self) -> String {
        format!("{}/v1", self.server_root())
    }
}

fn config_error(error: ProviderConfigError) -> DiscoveryError {
    match error {
        ProviderConfigError::InsecureHttp => DiscoveryError::InsecureHttp,
        other => DiscoveryError::Invalid(other.to_string()),
    }
}

fn credential_error(error: ProviderConfigError) -> DiscoveryError {
    match error {
        ProviderConfigError::MissingProviderCredential(owner) => {
            DiscoveryError::MissingCredential(owner)
        }
        ProviderConfigError::CredentialStore(error) => DiscoveryError::CredentialStore(error),
        ProviderConfigError::CredentialBoundElsewhere { owner, bound_url, live_url } => {
            DiscoveryError::CredentialBoundElsewhere { owner, bound_url, live_url }
        }
        other => DiscoveryError::Invalid(other.to_string()),
    }
}
