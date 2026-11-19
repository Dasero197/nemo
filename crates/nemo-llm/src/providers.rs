//! Configuration non secrète et sélection des fournisseurs LLM.
//!
//! Les profils peuvent décrire les API natives Anthropic/Gemini, les API compatibles
//! OpenAI et les runtimes locaux Ollama/llama.cpp. Aucun secret n'est stocké ici.
use std::{collections::{BTreeMap, HashSet}, env, str::FromStr};

use serde::{Deserialize, Serialize};
use thiserror::Error;

const MAX_PROVIDER_ID_CHARS: usize = 64;
const MAX_MODEL_ID_CHARS: usize = 256;
const MAX_TIMEOUT_SECONDS: u64 = 600;
const MAX_OUTPUT_TOKENS: u32 = 32_768;

/// Protocole d'adaptation vers lequel le profil sera routé.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderProtocol {
    AnthropicMessages,
    GeminiGenerateContent,
    OpenAiChatCompletions,
    OllamaChat,
}

/// Famille d'API ou runtime sélectionnable sans exposer ses types au domaine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderKind {
    Anthropic,
    Gemini,
    #[serde(rename = "openai")]
    OpenAi,
    #[serde(rename = "openai-compatible")]
    OpenAiCompatible,
    Ollama,
    LlamaCpp,
}

impl ProviderKind {
    /// Indique si le protocole impose une clé API avant tout appel.
    #[must_use]
    pub const fn requires_api_credential(self) -> bool {
        matches!(self, Self::Anthropic | Self::Gemini | Self::OpenAi)
    }

    /// Protocole HTTP à utiliser par l'adaptateur correspondant.
    #[must_use]
    pub const fn protocol(self) -> ProviderProtocol {
        match self {
            Self::Anthropic => ProviderProtocol::AnthropicMessages,
            Self::Gemini => ProviderProtocol::GeminiGenerateContent,
            Self::OpenAi | Self::OpenAiCompatible | Self::LlamaCpp => ProviderProtocol::OpenAiChatCompletions,
            Self::Ollama => ProviderProtocol::OllamaChat,
        }
    }

    /// Endpoint racine proposé si le profil ne précise pas de surcharge.
    #[must_use]
    pub const fn default_base_url(self) -> &'static str {
        match self {
            Self::Anthropic => "https://api.anthropic.com",
            Self::Gemini => "https://generativelanguage.googleapis.com/v1beta",
            Self::OpenAi | Self::OpenAiCompatible => "https://api.openai.com/v1",
            Self::Ollama => "http://127.0.0.1:11434",
            Self::LlamaCpp => "http://127.0.0.1:8080",
        }
    }

    /// Identifiant stable destiné à la CLI.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::OpenAi => "openai",
            Self::OpenAiCompatible => "openai-compatible",
            Self::Ollama => "ollama",
            Self::LlamaCpp => "llama-cpp",
        }
    }
}

impl FromStr for ProviderKind {
    type Err = ProviderConfigError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "anthropic" | "claude" => Ok(Self::Anthropic),
            "gemini" | "google" => Ok(Self::Gemini),
            "openai" => Ok(Self::OpenAi),
            "openai-compatible" | "compatible" => Ok(Self::OpenAiCompatible),
            "ollama" => Ok(Self::Ollama),
            "llama-cpp" | "llamacpp" | "llama.cpp" => Ok(Self::LlamaCpp),
            other => Err(ProviderConfigError::Invalid(format!(
                "type de fournisseur inconnu `{other}` ; valeurs : anthropic, gemini, openai, openai-compatible, ollama, llama-cpp"
            ))),
        }
    }
}

/// Profil non secret d'un endpoint et d'un modèle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderProfile {
    /// Identifiant local stable choisi par l'utilisateur (ex. `gemini-cours`).
    pub id: String,
    pub kind: ProviderKind,
    pub model: String,
    /// URL racine ; `None` signifie que l'URL par défaut du type est utilisée.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Nom d'une variable d'environnement contenant le secret ; jamais le secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_env: Option<String>,
    #[serde(default = "default_timeout_seconds")]
    pub timeout_seconds: u64,
    #[serde(default = "default_max_output_tokens")]
    pub max_output_tokens: u32,
    #[serde(default = "default_temperature")]
    pub temperature: f32,
}

impl ProviderProfile {
    /// Construit le profil minimal avec les valeurs de génération prudentes.
    #[must_use]
    pub fn new(id: String, kind: ProviderKind, model: String) -> Self {
        Self {
            id,
            kind,
            model,
            base_url: None,
            credential_env: None,
            timeout_seconds: default_timeout_seconds(),
            max_output_tokens: default_max_output_tokens(),
            temperature: default_temperature(),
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
        if !valid_provider_id(&self.id) {
            return Err(ProviderConfigError::Invalid(
                "id fournisseur invalide : utiliser 1 à 64 caractères ASCII minuscules, chiffres ou tirets, avec une lettre initiale".to_owned(),
            ));
        }
        let invalid_model = self.model.trim().is_empty()
            || self.model.chars().count() > MAX_MODEL_ID_CHARS
            || self.model.chars().any(char::is_control);
        let invalid_gemini_model = self.kind == ProviderKind::Gemini
            && !self.model.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':')
            });
        if invalid_model || invalid_gemini_model {
            return Err(ProviderConfigError::Invalid(
                "nom de modèle vide, trop long ou contenant des caractères interdits".to_owned(),
            ));
        }
        if !(1..=MAX_TIMEOUT_SECONDS).contains(&self.timeout_seconds) {
            return Err(ProviderConfigError::Invalid(format!(
                "timeout_seconds doit être compris entre 1 et {MAX_TIMEOUT_SECONDS}"
            )));
        }
        if self.max_output_tokens == 0 || self.max_output_tokens > MAX_OUTPUT_TOKENS {
            return Err(ProviderConfigError::Invalid(format!(
                "max_output_tokens doit être compris entre 1 et {MAX_OUTPUT_TOKENS}"
            )));
        }
        if !self.temperature.is_finite() || !(0.0..=2.0).contains(&self.temperature) {
            return Err(ProviderConfigError::Invalid(
                "temperature doit être comprise entre 0 et 2".to_owned(),
            ));
        }
        if let Some(variable) = &self.credential_env {
            if !valid_environment_name(variable) {
                return Err(ProviderConfigError::Invalid(
                    "credential_env doit être un nom de variable d'environnement valide (ex. GEMINI_API_KEY), pas la clé API elle-même".to_owned(),
                ));
            }
        }
        validate_base_url(self.effective_base_url())?;
        Ok(())
    }
}

/// Registre séparé du vault ; les profils ne contiennent que des réglages non secrets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderRegistry {
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_provider: Option<String>,
    #[serde(default)]
    pub providers: Vec<ProviderProfile>,
}

impl Default for ProviderRegistry {
    fn default() -> Self {
        Self { schema_version: Self::CURRENT_SCHEMA_VERSION, default_provider: None, providers: Vec::new() }
    }
}

impl ProviderRegistry {
    pub const CURRENT_SCHEMA_VERSION: u32 = 1;

    /// Valide l'ensemble du registre, y compris l'unicité des identifiants.
    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        if self.schema_version != Self::CURRENT_SCHEMA_VERSION {
            return Err(ProviderConfigError::Invalid(format!(
                "version du registre {} non prise en charge (attendue {})",
                self.schema_version,
                Self::CURRENT_SCHEMA_VERSION
            )));
        }
        let mut ids = HashSet::with_capacity(self.providers.len());
        for profile in &self.providers {
            profile.validate()?;
            if !ids.insert(profile.id.as_str()) {
                return Err(ProviderConfigError::Invalid(format!(
                    "identifiant fournisseur dupliqué : `{}`",
                    profile.id
                )));
            }
        }
        if let Some(default_id) = &self.default_provider {
            if !self.providers.iter().any(|profile| profile.id == *default_id) {
                return Err(ProviderConfigError::Invalid(format!(
                    "le fournisseur par défaut `{default_id}` n'existe pas"
                )));
            }
        }
        Ok(())
    }

    /// Ajoute ou remplace un profil après validation ; aucune sélection implicite si plusieurs profils existent.
    pub fn upsert(&mut self, profile: ProviderProfile) -> Result<(), ProviderConfigError> {
        profile.validate()?;
        if let Some(existing) = self.providers.iter_mut().find(|item| item.id == profile.id) {
            *existing = profile;
        } else {
            self.providers.push(profile);
        }
        self.validate()
    }

    /// Supprime un profil sans toucher au coffre d'identifiants du système.
    pub fn remove(&mut self, id: &str) -> Result<(), ProviderConfigError> {
        let Some(index) = self.providers.iter().position(|profile| profile.id == id) else {
            return Err(ProviderConfigError::NotFound(id.to_owned()));
        };
        self.providers.remove(index);
        if self.default_provider.as_deref() == Some(id) {
            self.default_provider = None;
        }
        self.validate()
    }

    /// Définit explicitement le fournisseur par défaut.
    pub fn set_default(&mut self, id: &str) -> Result<(), ProviderConfigError> {
        if !self.providers.iter().any(|profile| profile.id == id) {
            return Err(ProviderConfigError::NotFound(id.to_owned()));
        }
        self.default_provider = Some(id.to_owned());
        self.validate()
    }

    /// Supprime la sélection legacy sans toucher aux profils configurés.
    pub fn clear_default(&mut self) {
        self.default_provider = None;
    }

    /// Recherche un profil par son identifiant local.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&ProviderProfile> {
        self.providers.iter().find(|profile| profile.id == id)
    }

    /// Retourne le profil par défaut s'il est configuré.
    #[must_use]
    pub fn default_profile(&self) -> Option<&ProviderProfile> {
        self.default_provider.as_deref().and_then(|id| self.get(id))
    }
}

/// Valeurs par défaut transversales de la CLI, séparées du contexte académique.
/// Les valeurs sont des références ou paramètres non secrets ; aucun token API n'y est admis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefaultsRegistry {
    pub schema_version: u32,
    #[serde(default)]
    pub values: BTreeMap<String, String>,
}

impl Default for DefaultsRegistry {
    fn default() -> Self {
        Self { schema_version: Self::CURRENT_SCHEMA_VERSION, values: BTreeMap::new() }
    }
}

impl DefaultsRegistry {
    pub const CURRENT_SCHEMA_VERSION: u32 = 1;

    /// Clés actuellement appliquées par la CLI. La liste s'étend avec les fonctionnalités.
    pub const SUPPORTED_KEYS: &'static [&'static str] = &[
        "vault.path",
        "digest.provider",
        "digest.model",
        "digest.temperature",
        "digest.max_output_tokens",
        "digest.timeout_seconds",
        "transcription.model",
        "transcription.language",
        "transcription.threads",
        "extract.ocr",
        "extract.ocr_languages",
    ];

    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        if self.schema_version != Self::CURRENT_SCHEMA_VERSION {
            return Err(ProviderConfigError::Invalid(format!(
                "version des defaults {} non prise en charge (attendue {})",
                self.schema_version, Self::CURRENT_SCHEMA_VERSION
            )));
        }
        for (key, value) in &self.values {
            if !Self::SUPPORTED_KEYS.contains(&key.as_str()) {
                return Err(ProviderConfigError::Invalid(format!(
                    "clé de default inconnue `{key}` ; clés disponibles : {}",
                    Self::SUPPORTED_KEYS.join(", ")
                )));
            }
            if value.trim().is_empty() || value.chars().count() > 2_048 || value.chars().any(char::is_control) {
                return Err(ProviderConfigError::Invalid(format!(
                    "valeur de default vide, trop longue ou invalide pour `{key}`"
                )));
            }
            match key.as_str() {
                "extract.ocr" if !matches!(value.as_str(), "true" | "false") => {
                    return Err(ProviderConfigError::Invalid("extract.ocr doit valoir true ou false".to_owned()));
                }
                "extract.ocr_languages" if !matches!(value.as_str(), "fra" | "eng" | "fra+eng") => {
                    return Err(ProviderConfigError::Invalid("extract.ocr_languages doit valoir fra, eng ou fra+eng".to_owned()));
                }
                "digest.temperature" => {
                    let temperature = value.parse::<f32>().map_err(|_| ProviderConfigError::Invalid(
                        "digest.temperature doit être un nombre".to_owned()
                    ))?;
                    if !temperature.is_finite() || !(0.0..=2.0).contains(&temperature) {
                        return Err(ProviderConfigError::Invalid("digest.temperature doit être comprise entre 0 et 2".to_owned()));
                    }
                }
                "digest.max_output_tokens" => {
                    let tokens = value.parse::<u32>().map_err(|_| ProviderConfigError::Invalid(
                        "digest.max_output_tokens doit être un entier".to_owned()
                    ))?;
                    if !(1..=32_768).contains(&tokens) {
                        return Err(ProviderConfigError::Invalid("digest.max_output_tokens doit être compris entre 1 et 32768".to_owned()));
                    }
                }
                "digest.timeout_seconds" => {
                    let seconds = value.parse::<u64>().map_err(|_| ProviderConfigError::Invalid(
                        "digest.timeout_seconds doit être un entier".to_owned()
                    ))?;
                    if !(1..=600).contains(&seconds) {
                        return Err(ProviderConfigError::Invalid("digest.timeout_seconds doit être compris entre 1 et 600".to_owned()));
                    }
                }
                "transcription.threads" => {
                    let threads = value.parse::<usize>().map_err(|_| ProviderConfigError::Invalid(
                        "transcription.threads doit être un entier".to_owned()
                    ))?;
                    if !(1..=64).contains(&threads) {
                        return Err(ProviderConfigError::Invalid("transcription.threads doit être compris entre 1 et 64".to_owned()));
                    }
                }
                "transcription.language"
                    if value != "auto" && (value.len() < 2 || value.len() > 16
                        || !value.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')) =>
                {
                    return Err(ProviderConfigError::Invalid("transcription.language doit être auto ou un code de langue court".to_owned()));
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn set(&mut self, key: &str, value: &str) -> Result<(), ProviderConfigError> {
        let key = key.trim();
        let value = value.trim();
        if !Self::SUPPORTED_KEYS.contains(&key) {
            return Err(ProviderConfigError::Invalid(format!(
                "clé de default inconnue `{key}` ; clés disponibles : {}",
                Self::SUPPORTED_KEYS.join(", ")
            )));
        }
        if value.is_empty() || value.chars().count() > 2_048 || value.chars().any(char::is_control) {
            return Err(ProviderConfigError::Invalid("valeur de default vide ou invalide".to_owned()));
        }
        let previous = self.values.insert(key.to_owned(), value.to_owned());
        if let Err(error) = self.validate() {
            match previous {
                Some(previous) => { self.values.insert(key.to_owned(), previous); }
                None => { self.values.remove(key); }
            }
            return Err(error);
        }
        Ok(())
    }

    pub fn reset(&mut self, key: Option<&str>) -> Result<(), ProviderConfigError> {
        match key {
            Some(key) => {
                if !Self::SUPPORTED_KEYS.contains(&key) {
                    return Err(ProviderConfigError::Invalid(format!("clé de default inconnue `{key}`")));
                }
                self.values.remove(key);
            }
            None => self.values.clear(),
        }
        self.validate()
    }

    /// Résolution sans deviner : explicite > defaults configurés > ancien default provider > option unique.
    pub fn resolve(
        &self,
        key: &str,
        explicit: Option<&str>,
        legacy_default: Option<&str>,
        available: &[String],
    ) -> Result<ResolvedDefault, ProviderConfigError> {
        self.validate()?;
        if !Self::SUPPORTED_KEYS.contains(&key) {
            return Err(ProviderConfigError::Invalid(format!("clé de default inconnue `{key}`")));
        }
        let (candidate, source) = if let Some(value) = explicit {
            (Some(value), DefaultSource::Explicit)
        } else if let Some(value) = self.values.get(key).map(String::as_str) {
            (Some(value), DefaultSource::Configured)
        } else if let Some(value) = legacy_default {
            (Some(value), DefaultSource::LegacyProviderDefault)
        } else if available.len() == 1 {
            (available.first().map(String::as_str), DefaultSource::UniqueOption)
        } else {
            (None, DefaultSource::None)
        };

        if let Some(value) = candidate {
            if !available.iter().any(|option| option.as_str() == value) {
                return Err(ProviderConfigError::NotFound(format!(
                    "`{value}` (sélection pour `{key}`)"
                )));
            }
            return Ok(ResolvedDefault { value: value.to_owned(), source });
        }
        if available.is_empty() {
            return Err(ProviderConfigError::NotFound(format!("aucune option disponible pour `{key}`")));
        }
        Err(ProviderConfigError::Invalid(format!(
            "plusieurs options sont disponibles pour `{key}` ({}); configure `nemo config defaults set {key} <ref>`",
            available.join(", ")
        )))
    }

    /// Retire une référence des defaults lorsqu'un profil ciblé est supprimé.
    pub fn remove_value(&mut self, key: &str, value: &str) {
        if self.values.get(key).is_some_and(|current| current == value) {
            self.values.remove(key);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultSource {
    Explicit,
    Configured,
    LegacyProviderDefault,
    UniqueOption,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedDefault {
    pub value: String,
    pub source: DefaultSource,
}

/// Résolution d'identifiants : les adaptateurs ne lisent jamais de secret dans le profil.
pub trait CredentialResolver: Send + Sync {
    fn resolve(&self, profile: &ProviderProfile) -> Result<Option<String>, ProviderConfigError>;
}

/// Résolveur de repli par variable d'environnement (aucune clé en argument CLI ou TOML).
#[derive(Debug, Clone, Copy, Default)]
pub struct EnvironmentCredentialResolver;

impl CredentialResolver for EnvironmentCredentialResolver {
    fn resolve(&self, profile: &ProviderProfile) -> Result<Option<String>, ProviderConfigError> {
        let Some(variable) = profile.credential_env.as_deref() else {
            return Ok(None);
        };
        match env::var(variable) {
            Ok(value) if !value.trim().is_empty() => Ok(Some(value)),
            Ok(_) => Err(ProviderConfigError::MissingCredential(variable.to_owned())),
            Err(env::VarError::NotPresent) => Err(ProviderConfigError::MissingCredential(variable.to_owned())),
            Err(env::VarError::NotUnicode(_)) => Err(ProviderConfigError::Invalid(format!(
                "la variable d'identifiant `{variable}` n'est pas une chaîne UTF-8"
            ))),
        }
    }
}

/// Résout les identifiants depuis le coffre système, puis depuis l'environnement.
#[derive(Debug, Clone, Copy, Default)]
pub struct KeyringCredentialResolver;

impl CredentialResolver for KeyringCredentialResolver {
    fn resolve(&self, profile: &ProviderProfile) -> Result<Option<String>, ProviderConfigError> {
        let entry_result = provider_credential_entry(&profile.id);
        let keyring_result = entry_result.map_err(|error| error.to_string()).and_then(|entry| {
            match entry.get_password() {
                Ok(value) if !value.trim().is_empty() => Ok(Some(value)),
                Ok(_) | Err(keyring::Error::NoEntry) => Ok(None),
                Err(error) => Err(error.to_string()),
            }
        });
        match keyring_result {
            Ok(Some(value)) if !value.trim().is_empty() => Ok(Some(value)),
            keyring_result => {
                let environment = optional_environment_credential(profile)?;
                resolve_credential_sources(profile, keyring_result, environment)
            }
        }
    }
}

/// Enregistre un identifiant sans le placer dans la configuration Nemo.
pub fn store_provider_credential(profile_id: &str, credential: &str) -> Result<(), ProviderConfigError> {
    if credential.trim().is_empty() {
        return Err(ProviderConfigError::Invalid("l'identifiant ne peut pas être vide".to_owned()));
    }
    provider_credential_entry(profile_id)?
        .set_password(credential)
        .map_err(|error| ProviderConfigError::CredentialStore(error.to_string()))
}

/// Supprime l'identifiant d'un profil. Retourne `false` si aucun identifiant n'existait.
pub fn delete_provider_credential(profile_id: &str) -> Result<bool, ProviderConfigError> {
    match provider_credential_entry(profile_id)?.delete_credential() {
        Ok(()) => Ok(true),
        Err(keyring::Error::NoEntry) => Ok(false),
        Err(error) => Err(ProviderConfigError::CredentialStore(error.to_string())),
    }
}

const KEYRING_SERVICE: &str = "nemo";

fn provider_credential_entry(profile_id: &str) -> Result<keyring::Entry, ProviderConfigError> {
    if !valid_provider_id(profile_id) {
        return Err(ProviderConfigError::Invalid("id fournisseur invalide".to_owned()));
    }
    keyring::Entry::new(KEYRING_SERVICE, &format!("provider:{profile_id}"))
        .map_err(|error| ProviderConfigError::CredentialStore(error.to_string()))
}

fn optional_environment_credential(
    profile: &ProviderProfile,
) -> Result<Option<String>, ProviderConfigError> {
    let Some(variable) = profile.credential_env.as_deref() else {
        return Ok(None);
    };
    match env::var(variable) {
        Ok(value) if !value.trim().is_empty() => Ok(Some(value)),
        Ok(_) | Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(ProviderConfigError::Invalid(format!(
            "la variable d'identifiant `{variable}` n'est pas une chaîne UTF-8"
        ))),
    }
}

fn resolve_credential_sources(
    profile: &ProviderProfile,
    keyring: Result<Option<String>, String>,
    environment: Option<String>,
) -> Result<Option<String>, ProviderConfigError> {
    match keyring {
        Ok(Some(value)) if !value.trim().is_empty() => Ok(Some(value)),
        Ok(_) => match environment {
            Some(value) => Ok(Some(value)),
            None => match profile.credential_env.as_deref() {
                Some(variable) => Err(ProviderConfigError::MissingCredential(variable.to_owned())),
                None if profile.kind.requires_api_credential() => {
                    Err(ProviderConfigError::MissingProviderCredential(profile.id.clone()))
                }
                None => Ok(None),
            },
        },
        Err(error) => match environment {
            Some(value) => Ok(Some(value)),
            None if profile.kind.requires_api_credential() => {
                Err(ProviderConfigError::CredentialStore(error))
            }
            None if profile.credential_env.is_some() => {
                Err(ProviderConfigError::CredentialStore(error))
            }
            None => Ok(None),
        },
    }
}

/// Erreurs de configuration indépendantes du transport HTTP.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProviderConfigError {
    #[error("configuration fournisseur invalide : {0}")]
    Invalid(String),
    #[error("fournisseur `{0}` introuvable")]
    NotFound(String),
    #[error("identifiant absent ; définir la variable d'environnement `{0}`")]
    MissingCredential(String),
    #[error("identifiant absent pour le profil `{0}` ; exécute `nemo config providers set-credential {0}` ou configure sa variable d'environnement")]
    MissingProviderCredential(String),
    #[error("coffre système indisponible : {0}")]
    CredentialStore(String),
}

fn default_timeout_seconds() -> u64 { 120 }
fn default_max_output_tokens() -> u32 { 4_096 }
fn default_temperature() -> f32 { 0.2 }

fn valid_provider_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_PROVIDER_ID_CHARS
        && value.as_bytes()[0].is_ascii_lowercase()
        && value.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn valid_environment_name(value: &str) -> bool {
    let mut bytes = value.bytes();
    matches!(bytes.next(), Some(first) if first.is_ascii_uppercase() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

fn validate_base_url(value: &str) -> Result<(), ProviderConfigError> {
    if value.is_empty() || value.len() > 2_048 || value.chars().any(char::is_whitespace) {
        return Err(ProviderConfigError::Invalid("base_url vide ou invalide".to_owned()));
    }
    if value.contains('#') || value.contains('?') || value.contains('@') {
        return Err(ProviderConfigError::Invalid(
            "base_url ne doit contenir ni fragment, ni query string, ni identifiants intégrés".to_owned(),
        ));
    }
    let Some((scheme, remainder)) = value.split_once("://") else {
        return Err(ProviderConfigError::Invalid("base_url doit commencer par https:// (ou http:// pour localhost)".to_owned()));
    };
    let authority = remainder.split('/').next().unwrap_or_default();
    if authority.is_empty() || authority.starts_with(':') || authority.ends_with(':') {
        return Err(ProviderConfigError::Invalid("hôte ou port de base_url invalide".to_owned()));
    }
    let (host, port) = if authority.starts_with('[') {
        let (bracketed_host, suffix) = authority.split_once(']').ok_or_else(|| {
            ProviderConfigError::Invalid("adresse IPv6 de base_url invalide".to_owned())
        })?;
        let port = if suffix.is_empty() {
            None
        } else if let Some(value) = suffix.strip_prefix(':') {
            Some(value)
        } else {
            return Err(ProviderConfigError::Invalid("suffixe d'hôte de base_url invalide".to_owned()));
        };
        (bracketed_host.trim_start_matches('['), port)
    } else if let Some((host, port)) = authority.rsplit_once(':') {
        if host.contains(':') {
            return Err(ProviderConfigError::Invalid(
                "les adresses IPv6 doivent être entourées de crochets".to_owned(),
            ));
        }
        (host, Some(port))
    } else {
        (authority, None)
    };
    if host.is_empty() {
        return Err(ProviderConfigError::Invalid("hôte de base_url vide".to_owned()));
    }
    if host.contains(':') {
        if host.parse::<std::net::Ipv6Addr>().is_err() {
            return Err(ProviderConfigError::Invalid("adresse IPv6 de base_url invalide".to_owned()));
        }
    } else if !host.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-') {
        return Err(ProviderConfigError::Invalid("nom d'hôte de base_url invalide".to_owned()));
    }
    if let Some(port) = port {
        if port.is_empty() || port.parse::<u16>().ok().is_none_or(|value| value == 0) {
            return Err(ProviderConfigError::Invalid("port de base_url invalide".to_owned()));
        }
    }
    if scheme == "https" {
        return Ok(());
    }
    let normalized_host = host.to_ascii_lowercase();
    let loopback = normalized_host == "localhost"
        || normalized_host.ends_with(".localhost")
        || normalized_host == "127.0.0.1"
        || normalized_host == "::1";
    if scheme == "http" && loopback {
        return Ok(());
    }
    Err(ProviderConfigError::Invalid(
        "les endpoints distants doivent utiliser HTTPS ; HTTP est réservé à localhost/loopback".to_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(id: &str, kind: ProviderKind) -> ProviderProfile {
        ProviderProfile::new(id.to_owned(), kind, "test-model".to_owned())
    }

    #[test]
    fn credential_resolution_prefers_keyring_then_uses_environment_fallback() {
        let mut profile = profile("openai-main", ProviderKind::OpenAi);
        profile.credential_env = Some("OPENAI_API_KEY".to_owned());

        assert_eq!(
            resolve_credential_sources(
                &profile,
                Ok(Some("keyring-secret".to_owned())),
                Some("environment-secret".to_owned()),
            ),
            Ok(Some("keyring-secret".to_owned())),
        );
        assert_eq!(
            resolve_credential_sources(&profile, Ok(None), Some("environment-secret".to_owned())),
            Ok(Some("environment-secret".to_owned())),
        );
        assert_eq!(
            resolve_credential_sources(
                &profile,
                Err("keyring inaccessible".to_owned()),
                Some("environment-secret".to_owned()),
            ),
            Ok(Some("environment-secret".to_owned())),
        );
    }

    #[test]
    fn missing_keyring_and_environment_credential_is_reported_without_accessing_a_store() {
        let profile = profile("openai-main", ProviderKind::OpenAi);
        assert_eq!(
            resolve_credential_sources(&profile, Ok(None), None),
            Err(ProviderConfigError::MissingProviderCredential("openai-main".to_owned())),
        );
        assert_eq!(
            resolve_credential_sources(&profile, Err("keyring inaccessible".to_owned()), None),
            Err(ProviderConfigError::CredentialStore("keyring inaccessible".to_owned())),
        );
    }

    #[test]
    fn optional_credentials_do_not_break_local_providers_when_keyring_is_unavailable() {
        let local = profile("ollama-local", ProviderKind::Ollama);
        assert_eq!(resolve_credential_sources(&local, Ok(None), None), Ok(None));
        assert_eq!(
            resolve_credential_sources(&local, Err("keyring inaccessible".to_owned()), None),
            Ok(None),
        );
    }

    #[test]
    fn protocol_mapping_keeps_native_and_compatible_providers_distinct() {
        assert_eq!(ProviderKind::Anthropic.protocol(), ProviderProtocol::AnthropicMessages);
        assert_eq!(ProviderKind::Gemini.protocol(), ProviderProtocol::GeminiGenerateContent);
        assert_eq!(ProviderKind::OpenAi.protocol(), ProviderProtocol::OpenAiChatCompletions);
        assert_eq!(ProviderKind::OpenAiCompatible.protocol(), ProviderProtocol::OpenAiChatCompletions);
        assert_eq!(ProviderKind::LlamaCpp.protocol(), ProviderProtocol::OpenAiChatCompletions);
        assert_eq!(ProviderKind::Ollama.protocol(), ProviderProtocol::OllamaChat);
    }

    #[test]
    fn provider_kind_serializes_with_the_cli_identifier() -> Result<(), Box<dyn std::error::Error>> {
        let serialized = serde_json::to_string(&ProviderKind::OpenAiCompatible)?;
        assert_eq!(serialized, "\"openai-compatible\"");
        let parsed: ProviderKind = serde_json::from_str(&serialized)?;
        assert_eq!(parsed, ProviderKind::OpenAiCompatible);
        assert_eq!(serde_json::to_string(&ProviderKind::OpenAi)?, "\"openai\"");
        Ok(())
    }

    #[test]
    fn provider_kind_parser_accepts_common_aliases() -> Result<(), ProviderConfigError> {
        assert_eq!("claude".parse::<ProviderKind>()?, ProviderKind::Anthropic);
        assert_eq!("google".parse::<ProviderKind>()?, ProviderKind::Gemini);
        assert_eq!("openai".parse::<ProviderKind>()?, ProviderKind::OpenAi);
        assert_eq!("compatible".parse::<ProviderKind>()?, ProviderKind::OpenAiCompatible);
        assert_eq!("llama.cpp".parse::<ProviderKind>()?, ProviderKind::LlamaCpp);
        assert!("unknown".parse::<ProviderKind>().is_err());
        Ok(())
    }

    #[test]
    fn registry_add_update_default_and_remove_are_consistent() -> Result<(), ProviderConfigError> {
        let mut registry = ProviderRegistry::default();
        registry.upsert(profile("openai-main", ProviderKind::OpenAiCompatible))?;
        assert_eq!(registry.default_provider, None);
        registry.upsert(profile("gemini-main", ProviderKind::Gemini))?;
        registry.set_default("gemini-main")?;
        assert_eq!(registry.default_profile().map(|item| item.kind), Some(ProviderKind::Gemini));
        registry.remove("gemini-main")?;
        assert_eq!(registry.default_provider, None);
        assert!(registry.validate().is_ok());
        Ok(())
    }

    #[test]
    fn registry_rejects_duplicates_and_missing_default() {
        let duplicate = ProviderRegistry {
            schema_version: ProviderRegistry::CURRENT_SCHEMA_VERSION,
            default_provider: Some("same".to_owned()),
            providers: vec![profile("same", ProviderKind::Gemini), profile("same", ProviderKind::Anthropic)],
        };
        assert!(duplicate.validate().is_err());
        let missing = ProviderRegistry {
            schema_version: ProviderRegistry::CURRENT_SCHEMA_VERSION,
            default_provider: Some("missing".to_owned()),
            providers: Vec::new(),
        };
        assert!(missing.validate().is_err());
    }

    #[test]
    fn defaults_resolve_explicit_configured_legacy_and_unique_in_order() -> Result<(), ProviderConfigError> {
        let mut defaults = DefaultsRegistry::default();
        let choices = vec!["claude".to_owned(), "gemini".to_owned()];
        assert_eq!(defaults.resolve("digest.provider", None, None, &["only".to_owned()])?.source, DefaultSource::UniqueOption);
        assert!(defaults.resolve("digest.provider", None, None, &choices).is_err());
        assert_eq!(defaults.resolve("digest.provider", None, Some("claude"), &choices)?.source, DefaultSource::LegacyProviderDefault);
        defaults.set("digest.provider", "gemini")?;
        assert_eq!(defaults.resolve("digest.provider", None, Some("claude"), &choices)?.value, "gemini");
        assert_eq!(defaults.resolve("digest.provider", Some("claude"), None, &choices)?.source, DefaultSource::Explicit);
        assert!(defaults.resolve("digest.provider", None, None, &choices).is_ok());
        Ok(())
    }

    #[test]
    fn digest_generation_defaults_validate_numeric_bounds() -> Result<(), ProviderConfigError> {
        let mut defaults = DefaultsRegistry::default();
        defaults.set("digest.temperature", "0.7")?;
        defaults.set("digest.max_output_tokens", "8192")?;
        defaults.set("digest.timeout_seconds", "240")?;
        assert!(defaults.set("digest.temperature", "NaN").is_err());
        assert_eq!(defaults.values.get("digest.temperature").map(String::as_str), Some("0.7"));
        assert!(defaults.set("digest.temperature", "2.1").is_err());
        assert!(defaults.set("digest.max_output_tokens", "0").is_err());
        assert!(defaults.set("digest.timeout_seconds", "601").is_err());
        Ok(())
    }

    #[test]
    fn defaults_reject_unknown_keys_and_empty_values() {
        let mut defaults = DefaultsRegistry::default();
        assert!(defaults.set("api_key", "secret").is_err());
        assert!(defaults.set("digest.provider", " ").is_err());
        assert!(defaults.set("digest.provider", "claude").is_ok());
        assert!(defaults.reset(Some("unsupported.key")).is_err());
    }

    #[test]
    fn profiles_never_serialize_secret_values() -> Result<(), Box<dyn std::error::Error>> {
        let mut value = profile("claude", ProviderKind::Anthropic);
        value.credential_env = Some("ANTHROPIC_API_KEY".to_owned());
        let serialized = serde_json::to_string(&value)?;
        assert!(serialized.contains("ANTHROPIC_API_KEY"));
        assert!(!serialized.contains("sk-secret"));
        Ok(())
    }

    #[test]
    fn rejects_remote_plain_http_but_allows_local_runtimes() {
        let mut remote = profile("openai", ProviderKind::OpenAiCompatible);
        remote.base_url = Some("http://api.example.com/v1".to_owned());
        assert!(remote.validate().is_err());
        let mut local = profile("ollama", ProviderKind::Ollama);
        local.base_url = Some("http://127.0.0.1:11434".to_owned());
        assert!(local.validate().is_ok());
        let mut https_local = profile("local-https", ProviderKind::LlamaCpp);
        https_local.base_url = Some("https://llm.lan.example/v1".to_owned());
        assert!(https_local.validate().is_ok());
        let mut invalid_port = profile("invalid-port", ProviderKind::LlamaCpp);
        invalid_port.base_url = Some("http://127.0.0.1:not-a-port".to_owned());
        assert!(invalid_port.validate().is_err());
        let mut invalid_ipv6 = profile("invalid-ipv6", ProviderKind::LlamaCpp);
        invalid_ipv6.base_url = Some("http://[not-ipv6]:8080".to_owned());
        assert!(invalid_ipv6.validate().is_err());
        let mut compatible_local = profile("compatible-local", ProviderKind::OpenAiCompatible);
        compatible_local.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
        assert!(compatible_local.validate().is_ok());
    }

    #[test]
    fn rejects_invalid_ids_secret_names_and_generation_bounds() {
        assert!(profile("OpenAI", ProviderKind::OpenAiCompatible).validate().is_err());
        let mut invalid = profile("openai", ProviderKind::OpenAiCompatible);
        invalid.credential_env = Some("OPENAI-KEY".to_owned());
        assert_eq!(
            invalid.validate(),
            Err(ProviderConfigError::Invalid(
                "credential_env doit être un nom de variable d'environnement valide (ex. GEMINI_API_KEY), pas la clé API elle-même".to_owned(),
            )),
        );
        let mut invalid_tokens = profile("openai", ProviderKind::OpenAiCompatible);
        invalid_tokens.max_output_tokens = MAX_OUTPUT_TOKENS + 1;
        assert!(invalid_tokens.validate().is_err());
    }
}
