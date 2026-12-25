//! Connexions partagées : un type de fournisseur, une adresse et une clé communes
//! à plusieurs profils.
//!
//! Une connexion décrit *où* et *avec quelle clé* joindre un fournisseur ; un profil
//! décrit *quel modèle* y utiliser. Plusieurs profils d'un même compte partagent ainsi
//! une seule clé, enregistrée une fois dans le trousseau sous `connection:<id>`.
//! Un profil rattaché recopie l'adresse, l'autorisation HTTP et la variable
//! d'environnement de sa connexion : le transport lit toujours le profil, et le
//! registre refuse toute divergence entre les deux.

use serde::{Deserialize, Serialize};

use super::{
    ProviderConfigError, ProviderKind, ProviderProfile,
    profile::{valid_environment_name, valid_provider_id, validate_base_url},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConnection {
    /// Identifiant local stable (ex. `google`, `ollama-local`).
    pub id: String,
    pub kind: ProviderKind,
    /// URL racine ; `None` signifie l'URL par défaut du type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Autorise explicitement HTTP pour un endpoint non-loopback de confiance.
    #[serde(default)]
    pub allow_insecure_http: bool,
    /// Nom d'une variable d'environnement contenant la clé ; jamais la clé.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_env: Option<String>,
}

impl ProviderConnection {
    #[must_use]
    pub const fn new(id: String, kind: ProviderKind) -> Self {
        Self { id, kind, base_url: None, allow_insecure_http: false, credential_env: None }
    }

    /// URL racine effective sans slash terminal.
    #[must_use]
    pub fn effective_base_url(&self) -> &str {
        self.base_url
            .as_deref()
            .unwrap_or_else(|| self.kind.default_base_url())
            .trim_end_matches('/')
    }

    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        if !valid_provider_id(&self.id) {
            return Err(ProviderConfigError::Invalid(
                "id de connexion invalide : utiliser 1 à 64 caractères ASCII minuscules, chiffres ou tirets, avec une lettre initiale".to_owned(),
            ));
        }
        if self.kind == ProviderKind::OpenAiCompatible && self.base_url.is_none() {
            return Err(ProviderConfigError::Invalid(
                "une connexion compatible OpenAI exige une URL racine ; sans elle la clé partirait vers api.openai.com".to_owned(),
            ));
        }
        if let Some(variable) = &self.credential_env
            && !valid_environment_name(variable)
        {
            return Err(ProviderConfigError::Invalid(
                    "le nom de la variable d'environnement de la clé (--api-key-env) doit être un nom de variable valide (ex. GEMINI_API_KEY), pas la clé elle-même".to_owned(),
                ));
        }
        validate_base_url(self.effective_base_url(), self.allow_insecure_http)
    }

    /// Recopie dans le profil les champs portés par la connexion et l'y rattache.
    pub fn apply_to(&self, profile: &mut ProviderProfile) {
        profile.connection = Some(self.id.clone());
        profile.base_url = self.base_url.clone();
        profile.allow_insecure_http = self.allow_insecure_http;
        profile.credential_env = self.credential_env.clone();
    }

    /// Indique si le profil reflète exactement la cible et la clé de la connexion.
    #[must_use]
    pub fn is_reflected_by(&self, profile: &ProviderProfile) -> bool {
        profile.kind == self.kind
            && profile.effective_base_url() == self.effective_base_url()
            && profile.allow_insecure_http == self.allow_insecure_http
            && profile.credential_env == self.credential_env
    }
}
