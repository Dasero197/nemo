//! Types et validation des profils de fournisseurs.

use std::{collections::HashSet, str::FromStr};

use serde::{Deserialize, Serialize};

use crate::{AiCapability, RetryPolicy};

use super::{
    ProviderConfigError,
    model::{
        ProviderContextAccounting, ProviderModelContract, ProviderRuntimeConfig,
        ProviderTokenBudgetRatios, ProviderTokenBudgets, ProviderTokenizerBackend,
    },
    percent_of,
};

mod base_url;
mod budgets;
mod discovered;
mod kind;
mod pricing;
mod target;

pub use discovered::ProviderDiscoveredValues;
pub use kind::{ProviderKind, ProviderProtocol, ProviderStructuredOutputMode};
pub use pricing::ProviderPricing;
pub use target::{ModelBoundValue, ModelTarget, TargetChangeReport};

pub use base_url::{BaseUrlSecurity, base_url_security, validate_base_url};

const MAX_PROVIDER_ID_CHARS: usize = 64;
const MAX_MODEL_ID_CHARS: usize = 256;
/// Nom d'une variable d'environnement : un nom plus long est une clé collée
/// par erreur, pas un nom.
const MAX_ENVIRONMENT_NAME_CHARS: usize = 128;

/// Profil non secret d'un endpoint et d'un modèle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderProfile {
    /// Identifiant local stable choisi par l'utilisateur (ex. `gemini-cours`).
    pub id: String,
    pub kind: ProviderKind,
    pub model: String,
    /// Connexion partagée dont le profil reprend l'adresse et la clé ; sans elle,
    /// le profil porte sa propre clé (`provider:<id>` dans le trousseau).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
    /// Fonctions métier que ce profil est déclaré capable de remplir.
    #[serde(default = "crate::capability::default_capabilities")]
    pub capabilities: Vec<AiCapability>,
    /// Mode de sortie structurée déclaré pour ce modèle et cet endpoint.
    /// `protocol_default` conserve le comportement historique par type de protocole.
    #[serde(default)]
    pub structured_output_mode: ProviderStructuredOutputMode,
    /// URL racine ; `None` signifie que l'URL par défaut du type est utilisée.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Autorise explicitement HTTP pour un endpoint non-loopback de confiance.
    /// Désactivé par défaut : HTTP ne chiffre ni les requêtes ni les identifiants.
    #[serde(default)]
    pub allow_insecure_http: bool,
    /// Nom d'une variable d'environnement contenant le secret ; jamais le secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_env: Option<String>,
    #[serde(default = "default_timeout_seconds")]
    pub timeout_seconds: u64,
    /// Ancien plafond de requête conservé uniquement pour lire les profils historiques.
    /// Réservé à la lecture des profils historiques ; le moteur dérive les budgets des capacités.
    #[serde(default, alias = "max_output_tokens", skip_serializing)]
    pub legacy_max_output_tokens: Option<u32>,
    #[serde(default = "default_temperature")]
    pub temperature: f32,
    /// Politique de retry bornée pour les erreurs transitoires du transport.
    #[serde(default)]
    pub retry_policy: RetryPolicy,
    /// Limite de contexte déclarée par l'utilisateur pour ce modèle précis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_context_tokens: Option<u32>,
    /// Grande fenêtre Ollama confirmée par l'utilisateur : Ollama réserve la
    /// mémoire de toute la fenêtre demandée. La confirmation ne vaut que tant que
    /// `max_context_tokens` garde cette valeur.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub large_context_confirmed: Option<u32>,
    /// Capacité maximale d'entrée déclarée séparément lorsqu'elle diffère de la fenêtre globale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_input_tokens: Option<u32>,
    /// Capacité maximale de sortie déclarée pour ce modèle, et non budget de requête.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_supported_output_tokens: Option<u32>,
    /// Contrat de capacité, comptage et utilisation propre au modèle/provider.
    /// Les profils historiques reçoivent les valeurs externes par défaut à la lecture.
    #[serde(default)]
    pub model_contract: ProviderModelContract,
    /// Ratios génériques du modèle ; l'alias permet de lire les profils historiques.
    #[serde(default, alias = "digest_budget_ratios")]
    pub token_budget_ratios: ProviderTokenBudgetRatios,
    /// Profils alternatifs essayés dans l'ordre après échec admissible.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallback_profiles: Vec<String>,
    /// Limites RPM/TPM, concurrence et cooldown propres à ce profil.
    #[serde(default)]
    pub runtime: ProviderRuntimeConfig,
    /// Tarification explicite et versionnée ; sans elle, aucun coût n'est calculé.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<ProviderPricing>,
    /// Valeurs écrites par le dernier rafraîchissement : une valeur actuelle qui en
    /// diffère a été choisie à la main et n'est plus remplacée.
    #[serde(default, skip_serializing_if = "ProviderDiscoveredValues::is_empty")]
    pub discovered: ProviderDiscoveredValues,
}

impl ProviderProfile {
    /// Construit le profil minimal avec les valeurs de génération prudentes.
    #[must_use]
    pub fn new(id: String, kind: ProviderKind, model: String) -> Self {
        Self {
            id,
            kind,
            model,
            connection: None,
            capabilities: crate::capability::default_capabilities(),
            structured_output_mode: ProviderStructuredOutputMode::ProtocolDefault,
            base_url: None,
            allow_insecure_http: false,
            credential_env: None,
            timeout_seconds: default_timeout_seconds(),
            legacy_max_output_tokens: None,
            temperature: default_temperature(),
            retry_policy: RetryPolicy::default(),
            max_context_tokens: None,
            large_context_confirmed: None,
            max_input_tokens: None,
            max_supported_output_tokens: None,
            model_contract: ProviderModelContract::default(),
            token_budget_ratios: ProviderTokenBudgetRatios::default(),
            fallback_profiles: Vec::new(),
            runtime: ProviderRuntimeConfig::default(),
            pricing: None,
            discovered: ProviderDiscoveredValues::default(),
        }
    }

    /// La fenêtre actuelle est celle que l'utilisateur a confirmée.
    #[must_use]
    pub fn large_context_is_confirmed(&self) -> bool {
        self.max_context_tokens.is_some() && self.large_context_confirmed == self.max_context_tokens
    }

    /// Indique si ce profil peut remplir une fonction donnée.
    #[must_use]
    pub fn supports(&self, capability: AiCapability) -> bool {
        self.capabilities.contains(&capability)
    }

    /// Indique si au moins une capacité du profil utilise les budgets de génération ;
    /// un profil de transcription seule n'en a pas.
    #[must_use]
    pub fn uses_generation_budgets(&self) -> bool {
        self.capabilities.iter().any(|capability| capability.uses_generation_budgets())
    }

    /// Mode de sortie réellement utilisé après résolution du défaut de protocole.
    #[must_use]
    pub const fn effective_structured_output_mode(&self) -> ProviderStructuredOutputMode {
        match self.structured_output_mode {
            ProviderStructuredOutputMode::ProtocolDefault => {
                self.kind.default_structured_output_mode()
            }
            explicit => explicit,
        }
    }

    /// URL racine effective sans slash terminal.
    #[must_use]
    pub fn effective_base_url(&self) -> &str {
        self.base_url
            .as_deref()
            .unwrap_or_else(|| self.kind.default_base_url())
            .trim_end_matches('/')
    }

    /// Valide l'identifiant, les limites de génération, le secret référencé et l'URL.
    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        if self.capabilities.is_empty() {
            return Err(ProviderConfigError::Invalid(
                "un profil doit déclarer au moins une capacité fonctionnelle".to_owned(),
            ));
        }
        if let Some(pricing) = &self.pricing {
            pricing.check().map_err(|reason| {
                ProviderConfigError::Invalid(format!(
                    "la tarification du profil `{}` est invalide : {reason} ; corrige ou supprime le bloc `[providers.providers.pricing]` de ce profil dans `ai/providers.toml`, puis redéclare le tarif si besoin avec `nemo config providers set-pricing`",
                    self.id
                ))
            })?;
        }
        if !self.kind.supports_structured_output_mode(self.structured_output_mode) {
            return Err(ProviderConfigError::Invalid(format!(
                "le protocole `{}` ne prend pas en charge le mode de sortie structurée `{}`",
                self.kind.as_str(),
                match self.structured_output_mode {
                    ProviderStructuredOutputMode::ProtocolDefault => "protocol_default",
                    ProviderStructuredOutputMode::JsonSchema => "json_schema",
                    ProviderStructuredOutputMode::JsonObject => "json_object",
                }
            )));
        }
        let mut unique_capabilities = HashSet::new();
        if self.capabilities.iter().any(|capability| !unique_capabilities.insert(*capability)) {
            return Err(ProviderConfigError::Invalid(
                "un profil ne peut pas déclarer deux fois la même capacité".to_owned(),
            ));
        }
        if self.supports(AiCapability::Transcription) && !self.kind.supports_audio_transcription() {
            return Err(ProviderConfigError::Invalid(format!(
                "le protocole `{}` ne prend pas en charge la transcription audio",
                self.kind.as_str()
            )));
        }
        if !valid_provider_id(&self.id) {
            return Err(ProviderConfigError::Invalid(
                "id fournisseur invalide : utiliser 1 à 64 caractères ASCII minuscules, chiffres ou tirets, avec une lettre initiale".to_owned(),
            ));
        }
        validate_model_id(self.kind, &self.model)?;
        if self.timeout_seconds == 0 || self.timeout_seconds > MAX_PROVIDER_TIMEOUT_SECONDS {
            return Err(ProviderConfigError::Invalid(format!(
                "timeout_seconds doit être compris entre 1 et {MAX_PROVIDER_TIMEOUT_SECONDS}"
            )));
        }
        if self.max_supported_output_tokens == Some(0) {
            return Err(ProviderConfigError::Invalid(
                "--max-output-capacity-tokens (max_supported_output_tokens) doit être strictement positif, reçu 0".to_owned(),
            ));
        }
        if !self.temperature.is_finite() || !(0.0..=2.0).contains(&self.temperature) {
            return Err(ProviderConfigError::Invalid(
                "temperature doit être comprise entre 0 et 2".to_owned(),
            ));
        }
        // L'API Messages d'Anthropic refuse toute température au-delà de 1 (HTTP 400).
        if self.kind == ProviderKind::Anthropic && self.temperature > 1.0 {
            return Err(ProviderConfigError::Invalid(
                "temperature doit être comprise entre 0 et 1 pour un profil anthropic".to_owned(),
            ));
        }
        self.retry_policy.validate().map_err(ProviderConfigError::Invalid)?;
        self.runtime.validate()?;
        self.discovered.validate()?;
        for (option, field, value) in [
            ("--max-context-tokens", "max_context_tokens", self.max_context_tokens),
            ("--max-input-tokens", "max_input_tokens", self.max_input_tokens),
        ] {
            if value == Some(0) {
                return Err(ProviderConfigError::Invalid(format!(
                    "{option} ({field}) doit être strictement positif, reçu 0"
                )));
            }
        }
        if let (Some(input), Some(context)) = (self.max_input_tokens, self.max_context_tokens)
            && input > context
        {
            return Err(ProviderConfigError::Invalid(format!(
                "--max-input-tokens (max_input_tokens) ne peut pas dépasser --max-context-tokens (max_context_tokens) : {input} contre {context}"
            )));
        }
        self.model_contract.validate()?;
        self.token_budget_ratios.validate()?;
        if self.max_context_tokens.is_some() && self.max_supported_output_tokens.is_some() {
            self.token_budgets()?;
        }
        let mut fallback_ids = HashSet::with_capacity(self.fallback_profiles.len());
        for fallback_id in &self.fallback_profiles {
            if !valid_provider_id(fallback_id)
                || fallback_id == &self.id
                || !fallback_ids.insert(fallback_id.as_str())
            {
                return Err(ProviderConfigError::Invalid(
                    "fallback_profiles contient un identifiant invalide, dupliqué ou autoréférent"
                        .to_owned(),
                ));
            }
        }
        if let Some(variable) = &self.credential_env
            && !valid_environment_name(variable)
        {
            return Err(ProviderConfigError::Invalid(
                    "le nom de la variable d'environnement de la clé (--api-key-env) doit être un nom de variable valide (ex. GEMINI_API_KEY), pas la clé elle-même".to_owned(),
                ));
        }
        validate_base_url(self.effective_base_url(), self.allow_insecure_http)?;
        Ok(())
    }
}

/// Durée maximale d'un appel fournisseur. Le bail des réservations runtime est
/// calculé au-dessus de cette borne.
pub const MAX_PROVIDER_TIMEOUT_SECONDS: u64 = 1_800;

fn default_timeout_seconds() -> u64 {
    nemo_config::defaults().ai.generation.timeout_seconds
}
fn default_temperature() -> f32 {
    nemo_config::defaults().ai.generation.temperature
}

pub(super) fn valid_provider_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_PROVIDER_ID_CHARS
        && value.as_bytes()[0].is_ascii_lowercase()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// Vérifie le nom d'un modèle : non vide, 256 caractères au plus, sans
/// caractère de contrôle, et pour Gemini limité aux lettres, chiffres et
/// `- _ . :` (le nom entre dans l'adresse de la requête).
pub fn validate_model_id(kind: ProviderKind, id: &str) -> Result<(), ProviderConfigError> {
    let invalid = id.trim().is_empty()
        || id.chars().count() > MAX_MODEL_ID_CHARS
        || id.chars().any(char::is_control);
    let invalid_gemini = kind == ProviderKind::Gemini
        && !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'));
    if invalid || invalid_gemini {
        return Err(ProviderConfigError::Invalid(
            "nom de modèle vide, trop long ou contenant des caractères interdits".to_owned(),
        ));
    }
    Ok(())
}

/// Nom de variable d'environnement accepté pour une clé : majuscules, chiffres
/// et `_`, 128 caractères au plus, sans chiffre en tête.
pub fn is_valid_environment_name(value: &str) -> bool {
    valid_environment_name(value)
}

pub(crate) fn valid_environment_name(value: &str) -> bool {
    let mut bytes = value.bytes();
    value.len() <= MAX_ENVIRONMENT_NAME_CHARS
        && matches!(bytes.next(), Some(first) if first.is_ascii_uppercase() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}
