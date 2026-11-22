//! Configuration non secrète et sélection des fournisseurs LLM.
//!
//! Les profils peuvent décrire les API natives Anthropic/Gemini, les API compatibles
//! OpenAI et les runtimes locaux Ollama/llama.cpp. Aucun secret n'est stocké ici.
use std::{
    collections::{BTreeMap, HashSet},
    env,
    str::FromStr,
};

use serde::{Deserialize, Serialize};

use crate::RetryPolicy;
use thiserror::Error;

const MAX_PROVIDER_ID_CHARS: usize = 64;
const MAX_MODEL_ID_CHARS: usize = 256;
const MAX_TIMEOUT_SECONDS: u64 = 600;
const MAX_FALLBACK_PROFILES: usize = 8;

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
            Self::OpenAi | Self::OpenAiCompatible | Self::LlamaCpp => {
                ProviderProtocol::OpenAiChatCompletions
            }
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

/// Limites d'exécution non secrètes appliquées par le gestionnaire runtime.
///
/// Les quotas RPM/TPM restent optionnels : Nemo ne déduit jamais les limites
/// commerciales d'un fournisseur. La concurrence est bornée à une requête par
/// défaut afin de préserver les profils existants sans présumer de leur quota.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderRuntimeConfig {
    /// Nombre maximal de requêtes admises sur une fenêtre glissante de 60 secondes.
    pub max_requests_per_minute: Option<u32>,
    /// Budget maximal de tokens estimés/confirmés sur une fenêtre glissante de 60 secondes.
    pub max_tokens_per_minute: Option<u64>,
    /// Nombre maximal d'appels simultanés pour ce profil.
    pub max_concurrent_requests: u32,
    /// Cooldown de base après un échec admissible définitif.
    pub cooldown_base_seconds: u64,
    /// Plafond du cooldown exponentiel local.
    pub cooldown_max_seconds: u64,
}

impl Default for ProviderRuntimeConfig {
    fn default() -> Self {
        Self {
            max_requests_per_minute: None,
            max_tokens_per_minute: None,
            max_concurrent_requests: 1,
            cooldown_base_seconds: 30,
            cooldown_max_seconds: 300,
        }
    }
}

impl ProviderRuntimeConfig {
    /// Valide les limites sans supposer les quotas réels du fournisseur.
    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        if self.max_requests_per_minute.is_some_and(|value| !(1..=10_000).contains(&value)) {
            return Err(ProviderConfigError::Invalid(
                "runtime.max_requests_per_minute doit être compris entre 1 et 10000".to_owned(),
            ));
        }
        if self.max_tokens_per_minute.is_some_and(|value| !(1..=1_000_000_000).contains(&value)) {
            return Err(ProviderConfigError::Invalid(
                "runtime.max_tokens_per_minute doit être compris entre 1 et 1000000000".to_owned(),
            ));
        }
        if !(1..=128).contains(&self.max_concurrent_requests) {
            return Err(ProviderConfigError::Invalid(
                "runtime.max_concurrent_requests doit être compris entre 1 et 128".to_owned(),
            ));
        }
        if !(1..=3_600).contains(&self.cooldown_base_seconds)
            || self.cooldown_max_seconds < self.cooldown_base_seconds
            || self.cooldown_max_seconds > 86_400
        {
            return Err(ProviderConfigError::Invalid(
                "runtime.cooldown doit être compris entre 1 seconde et 24 heures, avec un maximum supérieur ou égal à la base".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Ratios de calcul des budgets Digest propres à un profil fournisseur.
///
/// Les valeurs par défaut proviennent d'un fichier de configuration embarqué ;
/// elles sont sérialisées dans chaque profil puis peuvent être modifiées par CLI.
/// Aucune capacité de modèle ni budget absolu n'est défini ici.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProviderDigestBudgetRatios {
    /// Fraction du contexte réservée aux instructions, schémas et métadonnées.
    pub context_overhead_divisor: u32,
    /// Seuil de bascule one-shot : contexte divisé par ce ratio.
    pub single_shot_input_context_divisor: u32,
    /// Fraction de la capacité de sortie réservée au résultat one-shot.
    pub single_shot_output_capacity_divisor: u32,
    /// Estimation de la sortie attendue : contenu d'entrée divisé par ce ratio.
    pub single_shot_output_compression_divisor: u32,
    /// Fraction du contexte allouée au contenu d'une unité Map.
    pub map_input_context_divisor: u32,
    /// Fraction du budget Map réutilisée comme overlap sémantique.
    pub map_overlap_divisor: u32,
    /// Fraction de la capacité de sortie allouée à une réponse Map.
    pub map_output_capacity_divisor: u32,
    /// Fraction du contexte allouée à l'entrée d'un groupe Reduce.
    pub reduce_input_context_divisor: u32,
    /// Fraction de la capacité de sortie allouée à une réponse Reduce initiale.
    pub reduce_output_capacity_divisor: u32,
    /// Diviseur qui réserve une capacité de sortie regroupable dans la prochaine passe Reduce.
    pub reduce_output_group_balance_divisor: u32,
    /// Diviseur du fan-in théorique pour limiter dynamiquement la taille des groupes Reduce.
    pub reduce_fan_in_divisor: u32,
    /// Multiplicateur commun d'escalade de sortie pour one-shot, Map et Reduce.
    pub output_escalation_multiplier: u32,
    /// Numérateur du ratio tokens estimés par octet UTF-8.
    pub tokens_per_byte_numerator: u32,
    /// Dénominateur du ratio tokens estimés par octet UTF-8.
    pub tokens_per_byte_denominator: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderDigestBudgetRatiosDefaults {
    context_overhead_divisor: u32,
    single_shot_input_context_divisor: u32,
    single_shot_output_capacity_divisor: u32,
    single_shot_output_compression_divisor: u32,
    map_input_context_divisor: u32,
    map_overlap_divisor: u32,
    map_output_capacity_divisor: u32,
    reduce_input_context_divisor: u32,
    reduce_output_capacity_divisor: u32,
    reduce_output_group_balance_divisor: u32,
    reduce_fan_in_divisor: u32,
    output_escalation_multiplier: u32,
    tokens_per_byte_numerator: u32,
    tokens_per_byte_denominator: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderDigestBudgetRatiosOverrides {
    #[serde(default)]
    context_overhead_divisor: Option<u32>,
    #[serde(default)]
    single_shot_input_context_divisor: Option<u32>,
    #[serde(default)]
    single_shot_output_capacity_divisor: Option<u32>,
    #[serde(default)]
    single_shot_output_compression_divisor: Option<u32>,
    #[serde(default)]
    map_input_context_divisor: Option<u32>,
    #[serde(default)]
    map_overlap_divisor: Option<u32>,
    #[serde(default)]
    map_output_capacity_divisor: Option<u32>,
    #[serde(default)]
    reduce_input_context_divisor: Option<u32>,
    #[serde(default)]
    reduce_output_capacity_divisor: Option<u32>,
    #[serde(default)]
    reduce_output_group_balance_divisor: Option<u32>,
    #[serde(default)]
    reduce_fan_in_divisor: Option<u32>,
    #[serde(default)]
    output_escalation_multiplier: Option<u32>,
    #[serde(default)]
    tokens_per_byte_numerator: Option<u32>,
    #[serde(default)]
    tokens_per_byte_denominator: Option<u32>,
}

#[allow(clippy::expect_used)]
impl Default for ProviderDigestBudgetRatios {
    fn default() -> Self {
        let defaults: ProviderDigestBudgetRatiosDefaults = serde_json::from_str(include_str!(
            "../../../config/provider-digest-budget-defaults.json"
        ))
        .expect("configuration externe des ratios Digest invalide");
        Self {
            context_overhead_divisor: defaults.context_overhead_divisor,
            single_shot_input_context_divisor: defaults.single_shot_input_context_divisor,
            single_shot_output_capacity_divisor: defaults.single_shot_output_capacity_divisor,
            single_shot_output_compression_divisor: defaults.single_shot_output_compression_divisor,
            map_input_context_divisor: defaults.map_input_context_divisor,
            map_overlap_divisor: defaults.map_overlap_divisor,
            map_output_capacity_divisor: defaults.map_output_capacity_divisor,
            reduce_input_context_divisor: defaults.reduce_input_context_divisor,
            reduce_output_capacity_divisor: defaults.reduce_output_capacity_divisor,
            reduce_output_group_balance_divisor: defaults.reduce_output_group_balance_divisor,
            reduce_fan_in_divisor: defaults.reduce_fan_in_divisor,
            output_escalation_multiplier: defaults.output_escalation_multiplier,
            tokens_per_byte_numerator: defaults.tokens_per_byte_numerator,
            tokens_per_byte_denominator: defaults.tokens_per_byte_denominator,
        }
    }
}

impl<'de> Deserialize<'de> for ProviderDigestBudgetRatios {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let overrides = ProviderDigestBudgetRatiosOverrides::deserialize(deserializer)?;
        let mut ratios = Self::default();
        if let Some(value) = overrides.context_overhead_divisor { ratios.context_overhead_divisor = value; }
        if let Some(value) = overrides.single_shot_input_context_divisor { ratios.single_shot_input_context_divisor = value; }
        if let Some(value) = overrides.single_shot_output_capacity_divisor { ratios.single_shot_output_capacity_divisor = value; }
        if let Some(value) = overrides.single_shot_output_compression_divisor { ratios.single_shot_output_compression_divisor = value; }
        if let Some(value) = overrides.map_input_context_divisor { ratios.map_input_context_divisor = value; }
        if let Some(value) = overrides.map_overlap_divisor { ratios.map_overlap_divisor = value; }
        if let Some(value) = overrides.map_output_capacity_divisor { ratios.map_output_capacity_divisor = value; }
        if let Some(value) = overrides.reduce_input_context_divisor { ratios.reduce_input_context_divisor = value; }
        if let Some(value) = overrides.reduce_output_capacity_divisor { ratios.reduce_output_capacity_divisor = value; }
        if let Some(value) = overrides.reduce_output_group_balance_divisor { ratios.reduce_output_group_balance_divisor = value; }
        if let Some(value) = overrides.reduce_fan_in_divisor { ratios.reduce_fan_in_divisor = value; }
        if let Some(value) = overrides.output_escalation_multiplier { ratios.output_escalation_multiplier = value; }
        if let Some(value) = overrides.tokens_per_byte_numerator { ratios.tokens_per_byte_numerator = value; }
        if let Some(value) = overrides.tokens_per_byte_denominator { ratios.tokens_per_byte_denominator = value; }
        Ok(ratios)
    }
}

impl ProviderDigestBudgetRatios {
    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        if self.context_overhead_divisor == 0
            || self.single_shot_input_context_divisor == 0
            || self.single_shot_output_capacity_divisor == 0
            || self.single_shot_output_compression_divisor == 0
            || self.map_input_context_divisor == 0
            || self.map_overlap_divisor == 0
            || self.map_output_capacity_divisor == 0
            || self.reduce_input_context_divisor == 0
            || self.reduce_output_capacity_divisor == 0
            || self.reduce_output_group_balance_divisor == 0
            || self.reduce_fan_in_divisor == 0
            || self.output_escalation_multiplier <= 1
            || self.tokens_per_byte_numerator == 0
            || self.tokens_per_byte_denominator == 0
        {
            return Err(ProviderConfigError::Invalid(
                "les ratios Digest et le ratio de tokenisation doivent être strictement positifs ; le multiplicateur d'escalade doit être supérieur à 1".to_owned(),
            ));
        }
        Ok(())
    }

    /// Identifiant immuable de l'estimateur, incluant son ratio exact.
    #[must_use]
    pub fn token_estimator_id(&self) -> String {
        format!(
            "utf8_ratio_v1:{}:{}",
            self.tokens_per_byte_numerator, self.tokens_per_byte_denominator
        )
    }

    /// Estimation déterministe partagée par les modes one-shot, Map et Reduce.
    /// Ce ratio est une approximation déclarée par le profil, pas un tokenizer BPE.
    pub fn estimate_tokens_for_bytes(&self, bytes: usize) -> Result<u64, ProviderConfigError> {
        self.validate()?;
        let scaled = u64::try_from(bytes)
            .unwrap_or(u64::MAX)
            .saturating_mul(u64::from(self.tokens_per_byte_numerator));
        Ok(scaled.saturating_add(u64::from(self.tokens_per_byte_denominator) - 1)
            / u64::from(self.tokens_per_byte_denominator))
    }
}

/// Budgets dérivés exclusivement des capacités et ratios du profil actif.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderDigestTokenBudgets {
    pub single_shot_input_tokens: u32,
    pub single_shot_output_tokens: u32,
    pub single_shot_output_retry_cap: u32,
    pub map_input_tokens: u32,
    pub map_overlap_tokens: u32,
    pub map_output_tokens: u32,
    pub reduce_input_tokens: u32,
    pub reduce_output_tokens: u32,
    pub max_supported_output_tokens: u32,
    pub map_output_retry_cap: u32,
    pub reduce_output_retry_cap: u32,
    pub reduce_max_children: u32,
    pub output_escalation_multiplier: u32,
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
    /// Ancien plafond de requête conservé uniquement pour lire les profils historiques.
    /// Le digest ne le consulte jamais : ses budgets sont dérivés des capacités du profil.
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
    /// Capacité maximale de sortie déclarée pour ce modèle, et non budget de requête.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_supported_output_tokens: Option<u32>,
    /// Ratios persistés dans le profil ; les budgets Digest sont calculés à partir des capacités.
    #[serde(default)]
    pub digest_budget_ratios: ProviderDigestBudgetRatios,
    /// Profils alternatifs essayés dans l'ordre après échec admissible.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallback_profiles: Vec<String>,
    /// Limites RPM/TPM, concurrence et cooldown propres à ce profil.
    #[serde(default)]
    pub runtime: ProviderRuntimeConfig,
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
            legacy_max_output_tokens: None,
            temperature: default_temperature(),
            retry_policy: RetryPolicy::default(),
            max_context_tokens: None,
            max_supported_output_tokens: None,
            digest_budget_ratios: ProviderDigestBudgetRatios::default(),
            fallback_profiles: Vec::new(),
            runtime: ProviderRuntimeConfig::default(),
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

    /// Calcule les budgets de tous les modes depuis les capacités et ratios du profil.
    /// La même fonction est utilisée quel que soit le fournisseur ou protocole.
    pub fn digest_token_budgets(&self) -> Result<ProviderDigestTokenBudgets, ProviderConfigError> {
        self.digest_budget_ratios.validate()?;
        let context = self.max_context_tokens.ok_or_else(|| {
            ProviderConfigError::Invalid(format!(
                "le profil `{}` doit déclarer max_context_tokens pour utiliser le digest",
                self.id
            ))
        })?;
        let output = self.max_supported_output_tokens.ok_or_else(|| {
            ProviderConfigError::Invalid(format!(
                "le profil `{}` doit déclarer max_supported_output_tokens pour utiliser le digest",
                self.id
            ))
        })?;
        let ratios = &self.digest_budget_ratios;
        let overhead = context / ratios.context_overhead_divisor;

        let single_output = output / ratios.single_shot_output_capacity_divisor;
        let single_input = (context / ratios.single_shot_input_context_divisor)
            .min(context.saturating_sub(overhead).saturating_sub(single_output));

        let map_output = output / ratios.map_output_capacity_divisor;
        let map_input = (context / ratios.map_input_context_divisor)
            .min(context.saturating_sub(overhead).saturating_sub(map_output));

        let reduce_output = output / ratios.reduce_output_capacity_divisor;
        let reduce_input = (context / ratios.reduce_input_context_divisor)
            .min(context.saturating_sub(overhead).saturating_sub(reduce_output));

        if [single_input, single_output, map_input, map_output, reduce_input, reduce_output]
            .into_iter()
            .any(|budget| budget == 0)
        {
            return Err(ProviderConfigError::Invalid(format!(
                "les capacités et ratios Digest du profil `{}` produisent un budget nul ; ajuste les ratios du profil",
                self.id
            )));
        }

        // Le fan-in découle du rapport entre la taille d'entrée Reduce et la
        // taille de sortie Map estimée ; aucun nombre d'enfants n'est imposé.
        // Les fragments Reduce deviennent les entrées du niveau suivant : le
        // fan-in est donc dérivé de la taille de sortie Reduce, pas de Map.
        let fan_in = (reduce_input / reduce_output) / ratios.reduce_fan_in_divisor;
        let reduce_max_children = fan_in;
        let context_after_overhead = context.saturating_sub(overhead);
        // Les plafonds de retry doivent respecter simultanément la capacité de
        // sortie du modèle, la possibilité de regrouper les fragments suivants
        // et le contexte restant après l'entrée et le surcoût réservé.
        let single_shot_output_retry_cap =
            output.min(context_after_overhead.saturating_sub(single_input));
        let map_output_retry_cap = output
            .min(reduce_input / reduce_max_children.max(1))
            .min(context_after_overhead.saturating_sub(map_input));
        let reduce_output_retry_cap = output
            .min(reduce_input / ratios.reduce_output_group_balance_divisor)
            .min(context_after_overhead.saturating_sub(reduce_input));
        if reduce_max_children < 2 {
            return Err(ProviderConfigError::Invalid(format!(
                "les capacités et ratios du profil `{}` ne permettent pas de regrouper deux fragments ; ajuste reduce_input_context_divisor ou reduce_output_capacity_divisor",
                self.id
            )));
        }
        if single_output > single_shot_output_retry_cap
            || map_output > map_output_retry_cap
            || reduce_output > reduce_output_retry_cap
        {
            return Err(ProviderConfigError::Invalid(format!(
                "les budgets de sortie one-shot/Map/Reduce du profil `{}` dépassent le contexte restant ou la capacité permettant de regrouper les fragments ; ajuste les ratios du profil",
                self.id
            )));
        }
        let map_overlap = map_input / ratios.map_overlap_divisor;
        if map_overlap >= map_input {
            return Err(ProviderConfigError::Invalid(format!(
                "le ratio d'overlap du profil `{}` doit rester inférieur au budget Map",
                self.id
            )));
        }

        Ok(ProviderDigestTokenBudgets {
            single_shot_input_tokens: single_input,
            single_shot_output_tokens: single_output,
            single_shot_output_retry_cap,
            map_input_tokens: map_input,
            map_overlap_tokens: map_overlap,
            map_output_tokens: map_output,
            reduce_input_tokens: reduce_input,
            reduce_output_tokens: reduce_output,
            max_supported_output_tokens: output,
            map_output_retry_cap,
            reduce_output_retry_cap,
            reduce_max_children,
            output_escalation_multiplier: ratios.output_escalation_multiplier,
        })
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
        if self.max_supported_output_tokens == Some(0) {
            return Err(ProviderConfigError::Invalid(
                "max_supported_output_tokens doit être strictement positif".to_owned(),
            ));
        }
        if !self.temperature.is_finite() || !(0.0..=2.0).contains(&self.temperature) {
            return Err(ProviderConfigError::Invalid(
                "temperature doit être comprise entre 0 et 2".to_owned(),
            ));
        }
        self.retry_policy.validate().map_err(ProviderConfigError::Invalid)?;
        self.runtime.validate()?;
        if self.max_context_tokens == Some(0) {
            return Err(ProviderConfigError::Invalid(
                "max_context_tokens doit être strictement positif".to_owned(),
            ));
        }
        self.digest_budget_ratios.validate()?;
        if self.max_context_tokens.is_some() && self.max_supported_output_tokens.is_some() {
            self.digest_token_budgets()?;
        }
        if self.fallback_profiles.len() > MAX_FALLBACK_PROFILES {
            return Err(ProviderConfigError::Invalid(format!(
                "fallback_profiles ne peut pas contenir plus de {MAX_FALLBACK_PROFILES} profils"
            )));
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
        Self {
            schema_version: Self::CURRENT_SCHEMA_VERSION,
            default_provider: None,
            providers: Vec::new(),
        }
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
        for profile in &self.providers {
            for fallback_id in &profile.fallback_profiles {
                if self.get(fallback_id).is_none() {
                    return Err(ProviderConfigError::Invalid(format!(
                        "profil fallback `{fallback_id}` référencé par `{}` introuvable",
                        profile.id
                    )));
                }
            }
            if !profile.fallback_profiles.is_empty() {
                let chain = self.fallback_chain(&profile.id)?;
                // Les profils peuvent être configurés progressivement. Tant qu'une
                // capacité manque dans la chaîne, le registre reste éditable ; la
                // construction effective du FallbackProvider refusera toute route
                // incomplète avant le premier appel réseau.
                let chain_has_complete_capacities = chain.iter().all(|candidate| {
                    candidate.max_context_tokens.is_some()
                        && candidate.max_supported_output_tokens.is_some()
                });
                if chain_has_complete_capacities {
                    let primary_budgets = profile.digest_token_budgets()?;
                    for candidate in chain.iter().skip(1) {
                        let fallback_budgets = candidate.digest_token_budgets()?;
                        if fallback_budgets.single_shot_input_tokens < primary_budgets.single_shot_input_tokens
                            || fallback_budgets.single_shot_output_tokens < primary_budgets.single_shot_output_tokens
                            || fallback_budgets.single_shot_output_retry_cap < primary_budgets.single_shot_output_retry_cap
                            || fallback_budgets.map_input_tokens < primary_budgets.map_input_tokens
                            || fallback_budgets.map_output_tokens < primary_budgets.map_output_tokens
                            || fallback_budgets.map_output_retry_cap < primary_budgets.map_output_retry_cap
                            || fallback_budgets.reduce_input_tokens < primary_budgets.reduce_input_tokens
                            || fallback_budgets.reduce_output_tokens < primary_budgets.reduce_output_tokens
                            || fallback_budgets.reduce_output_retry_cap < primary_budgets.reduce_output_retry_cap
                            || fallback_budgets.reduce_max_children < primary_budgets.reduce_max_children
                        {
                            return Err(ProviderConfigError::Invalid(format!(
                                "le profil fallback `{}` ne peut pas respecter les budgets Digest du profil principal `{}` ; ajuste ses capacités ou ses ratios",
                                candidate.id, profile.id
                            )));
                        }
                    }
                }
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

    /// Résout la chaîne ordonnée sans doublon : primaire, puis ses alternatives
    /// directes et les alternatives de celles-ci. Un cycle est une erreur de configuration.
    pub fn fallback_chain(&self, id: &str) -> Result<Vec<ProviderProfile>, ProviderConfigError> {
        fn visit(
            registry: &ProviderRegistry,
            id: &str,
            visiting: &mut HashSet<String>,
            visited: &mut HashSet<String>,
            output: &mut Vec<ProviderProfile>,
        ) -> Result<(), ProviderConfigError> {
            if visiting.contains(id) {
                return Err(ProviderConfigError::Invalid(
                    "cycle détecté dans les profils fallback".to_owned(),
                ));
            }
            if visited.contains(id) {
                return Ok(());
            }
            if output.len() > MAX_FALLBACK_PROFILES {
                return Err(ProviderConfigError::Invalid(format!(
                    "la chaîne fallback dépasse {} profils",
                    MAX_FALLBACK_PROFILES + 1
                )));
            }
            let profile = registry
                .get(id)
                .cloned()
                .ok_or_else(|| ProviderConfigError::NotFound(id.to_owned()))?;
            visiting.insert(id.to_owned());
            output.push(profile.clone());
            for child in &profile.fallback_profiles {
                visit(registry, child, visiting, visited, output)?;
            }
            visiting.remove(id);
            visited.insert(id.to_owned());
            Ok(())
        }

        let mut visiting = HashSet::new();
        let mut visited = HashSet::new();
        let mut output = Vec::new();
        visit(self, id, &mut visiting, &mut visited, &mut output)?;
        if output.len() > MAX_FALLBACK_PROFILES + 1 {
            return Err(ProviderConfigError::Invalid(format!(
                "la chaîne fallback dépasse {} profils",
                MAX_FALLBACK_PROFILES + 1
            )));
        }
        Ok(output)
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
                self.schema_version,
                Self::CURRENT_SCHEMA_VERSION
            )));
        }
        for (key, value) in &self.values {
            if !Self::SUPPORTED_KEYS.contains(&key.as_str()) {
                return Err(ProviderConfigError::Invalid(format!(
                    "clé de default inconnue `{key}` ; clés disponibles : {}",
                    Self::SUPPORTED_KEYS.join(", ")
                )));
            }
            if value.trim().is_empty()
                || value.chars().count() > 2_048
                || value.chars().any(char::is_control)
            {
                return Err(ProviderConfigError::Invalid(format!(
                    "valeur de default vide, trop longue ou invalide pour `{key}`"
                )));
            }
            match key.as_str() {
                "extract.ocr" if !matches!(value.as_str(), "true" | "false") => {
                    return Err(ProviderConfigError::Invalid(
                        "extract.ocr doit valoir true ou false".to_owned(),
                    ));
                }
                "extract.ocr_languages" if !matches!(value.as_str(), "fra" | "eng" | "fra+eng") => {
                    return Err(ProviderConfigError::Invalid(
                        "extract.ocr_languages doit valoir fra, eng ou fra+eng".to_owned(),
                    ));
                }
                "digest.temperature" => {
                    let temperature = value.parse::<f32>().map_err(|_| {
                        ProviderConfigError::Invalid(
                            "digest.temperature doit être un nombre".to_owned(),
                        )
                    })?;
                    if !temperature.is_finite() || !(0.0..=2.0).contains(&temperature) {
                        return Err(ProviderConfigError::Invalid(
                            "digest.temperature doit être comprise entre 0 et 2".to_owned(),
                        ));
                    }
                }
                "digest.max_output_tokens" => {
                    let tokens = value.parse::<u32>().map_err(|_| {
                        ProviderConfigError::Invalid(
                            "digest.max_output_tokens doit être un entier".to_owned(),
                        )
                    })?;
                    if tokens == 0 {
                        return Err(ProviderConfigError::Invalid(
                            "digest.max_output_tokens historique doit être strictement positif".to_owned(),
                        ));
                    }
                }
                "digest.timeout_seconds" => {
                    let seconds = value.parse::<u64>().map_err(|_| {
                        ProviderConfigError::Invalid(
                            "digest.timeout_seconds doit être un entier".to_owned(),
                        )
                    })?;
                    if !(1..=600).contains(&seconds) {
                        return Err(ProviderConfigError::Invalid(
                            "digest.timeout_seconds doit être compris entre 1 et 600".to_owned(),
                        ));
                    }
                }
                "transcription.threads" => {
                    let threads = value.parse::<usize>().map_err(|_| {
                        ProviderConfigError::Invalid(
                            "transcription.threads doit être un entier".to_owned(),
                        )
                    })?;
                    if !(1..=64).contains(&threads) {
                        return Err(ProviderConfigError::Invalid(
                            "transcription.threads doit être compris entre 1 et 64".to_owned(),
                        ));
                    }
                }
                "transcription.language"
                    if value != "auto"
                        && (value.len() < 2
                            || value.len() > 16
                            || !value
                                .bytes()
                                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')) =>
                {
                    return Err(ProviderConfigError::Invalid(
                        "transcription.language doit être auto ou un code de langue court"
                            .to_owned(),
                    ));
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
        if value.is_empty() || value.chars().count() > 2_048 || value.chars().any(char::is_control)
        {
            return Err(ProviderConfigError::Invalid(
                "valeur de default vide ou invalide".to_owned(),
            ));
        }
        let previous = self.values.insert(key.to_owned(), value.to_owned());
        if let Err(error) = self.validate() {
            match previous {
                Some(previous) => {
                    self.values.insert(key.to_owned(), previous);
                }
                None => {
                    self.values.remove(key);
                }
            }
            return Err(error);
        }
        Ok(())
    }

    pub fn reset(&mut self, key: Option<&str>) -> Result<(), ProviderConfigError> {
        match key {
            Some(key) => {
                if !Self::SUPPORTED_KEYS.contains(&key) {
                    return Err(ProviderConfigError::Invalid(format!(
                        "clé de default inconnue `{key}`"
                    )));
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
            return Err(ProviderConfigError::NotFound(format!(
                "aucune option disponible pour `{key}`"
            )));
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

/// Origine utilisée pour un identifiant, sans jamais exposer sa valeur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialSource {
    SystemKeyring,
    Environment,
    None,
}

/// État observé du backend Secret Service / keyring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialKeyringStatus {
    Present,
    Missing,
    Unavailable,
}

/// Diagnostic de disponibilité qui ne contient jamais le secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProviderCredentialInspection {
    pub source: CredentialSource,
    pub keyring: CredentialKeyringStatus,
    pub environment_variable: Option<String>,
    pub keyring_error: Option<String>,
}

impl ProviderCredentialInspection {
    #[must_use]
    pub const fn is_available(&self) -> bool {
        !matches!(self.source, CredentialSource::None)
    }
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
            Err(env::VarError::NotPresent) => {
                Err(ProviderConfigError::MissingCredential(variable.to_owned()))
            }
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
        let keyring_result = read_provider_credential_from_keyring(&profile.id);
        match keyring_result {
            Ok(Some(value)) if !value.trim().is_empty() => Ok(Some(value)),
            keyring_result => {
                let environment = optional_environment_credential(profile)?;
                resolve_credential_sources(profile, keyring_result, environment)
            }
        }
    }
}

fn read_provider_credential_from_keyring(profile_id: &str) -> Result<Option<String>, String> {
    let entry = provider_credential_entry(profile_id).map_err(|error| error.to_string())?;
    match entry.get_password() {
        Ok(value) if !value.trim().is_empty() => Ok(Some(value)),
        Ok(_) | Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn credential_inspection_from_sources(
    keyring: Result<Option<String>, String>,
    environment_available: bool,
    environment_variable: Option<String>,
) -> ProviderCredentialInspection {
    match keyring {
        Ok(Some(value)) if !value.trim().is_empty() => ProviderCredentialInspection {
            source: CredentialSource::SystemKeyring,
            keyring: CredentialKeyringStatus::Present,
            environment_variable,
            keyring_error: None,
        },
        Ok(_) => ProviderCredentialInspection {
            source: if environment_available {
                CredentialSource::Environment
            } else {
                CredentialSource::None
            },
            keyring: CredentialKeyringStatus::Missing,
            environment_variable,
            keyring_error: None,
        },
        Err(error) => ProviderCredentialInspection {
            source: if environment_available {
                CredentialSource::Environment
            } else {
                CredentialSource::None
            },
            keyring: CredentialKeyringStatus::Unavailable,
            environment_variable,
            keyring_error: Some(error),
        },
    }
}

/// Inspecte les sources d'identifiants sans retourner ni sérialiser la clé API.
#[must_use]
pub fn inspect_provider_credential(profile: &ProviderProfile) -> ProviderCredentialInspection {
    let environment_variable = profile.credential_env.clone();
    let environment_available = environment_variable
        .as_deref()
        .is_some_and(|name| env::var(name).is_ok_and(|value| !value.trim().is_empty()));
    credential_inspection_from_sources(
        read_provider_credential_from_keyring(&profile.id),
        environment_available,
        environment_variable,
    )
}

/// Enregistre puis relit l'identifiant pour vérifier que le backend l'a réellement conservé.
pub fn store_provider_credential(
    profile_id: &str,
    credential: &str,
) -> Result<(), ProviderConfigError> {
    if credential.trim().is_empty() {
        return Err(ProviderConfigError::Invalid("l'identifiant ne peut pas être vide".to_owned()));
    }
    let entry = provider_credential_entry(profile_id)?;
    entry
        .set_password(credential)
        .map_err(|error| ProviderConfigError::CredentialStore(error.to_string()))?;
    let stored = entry.get_password().map_err(|error| {
        ProviderConfigError::CredentialStore(format!(
            "écriture effectuée mais relecture impossible : {error}"
        ))
    })?;
    if stored != credential {
        return Err(ProviderConfigError::CredentialStore(
            "la relecture après enregistrement ne correspond pas à la valeur saisie".to_owned(),
        ));
    }
    Ok(())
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
    #[error(
        "identifiant absent pour le profil `{0}` ; exécute `nemo config providers set-credential {0}` ou configure sa variable d'environnement"
    )]
    MissingProviderCredential(String),
    #[error("coffre système indisponible : {0}")]
    CredentialStore(String),
}

fn default_timeout_seconds() -> u64 {
    120
}
fn default_temperature() -> f32 {
    0.2
}

fn valid_provider_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_PROVIDER_ID_CHARS
        && value.as_bytes()[0].is_ascii_lowercase()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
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
            "base_url ne doit contenir ni fragment, ni query string, ni identifiants intégrés"
                .to_owned(),
        ));
    }
    let Some((scheme, remainder)) = value.split_once("://") else {
        return Err(ProviderConfigError::Invalid(
            "base_url doit commencer par https:// (ou http:// pour localhost)".to_owned(),
        ));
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
            return Err(ProviderConfigError::Invalid(
                "suffixe d'hôte de base_url invalide".to_owned(),
            ));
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
            return Err(ProviderConfigError::Invalid(
                "adresse IPv6 de base_url invalide".to_owned(),
            ));
        }
    } else if !host.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-')
    {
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
        "les endpoints distants doivent utiliser HTTPS ; HTTP est réservé à localhost/loopback"
            .to_owned(),
    ))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;

    fn profile(id: &str, kind: ProviderKind) -> ProviderProfile {
        ProviderProfile::new(id.to_owned(), kind, "test-model".to_owned())
    }

    #[test]
    fn credential_inspection_reports_keyring_environment_and_missing_without_exposing_values() {
        let keyring = credential_inspection_from_sources(
            Ok(Some("private-test-secret".to_owned())),
            true,
            Some("NEMO_TEST_KEY".to_owned()),
        );
        assert_eq!(keyring.source, CredentialSource::SystemKeyring);
        assert_eq!(keyring.keyring, CredentialKeyringStatus::Present);

        let environment =
            credential_inspection_from_sources(Ok(None), true, Some("NEMO_TEST_KEY".to_owned()));
        assert_eq!(environment.source, CredentialSource::Environment);
        assert_eq!(environment.keyring, CredentialKeyringStatus::Missing);

        let unavailable = credential_inspection_from_sources(
            Err("Secret Service unavailable".to_owned()),
            false,
            Some("NEMO_TEST_KEY".to_owned()),
        );
        assert_eq!(unavailable.source, CredentialSource::None);
        assert_eq!(unavailable.keyring, CredentialKeyringStatus::Unavailable);
        assert!(
            unavailable
                .keyring_error
                .as_deref()
                .is_some_and(|message| message.contains("unavailable"))
        );

        let serialized = serde_json::to_string(&keyring).unwrap_or_default();
        assert!(!serialized.contains("private-test-secret"));
        assert!(serialized.contains("system_keyring"));
    }

    #[test]
    fn profiles_without_retry_settings_keep_safe_defaults_and_validate_custom_limits() {
        let raw = r#"{"id":"openai-main","kind":"openai","model":"test-model"}"#;
        let parsed: ProviderProfile = serde_json::from_str(raw)
            .unwrap_or_else(|error| panic!("profil historique valide : {error}"));
        assert_eq!(parsed.retry_policy, RetryPolicy::default());
        assert!(parsed.validate().is_ok());

        let mut invalid = parsed;
        invalid.retry_policy.max_attempts = 0;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn fallback_chain_is_ordered_and_includes_transitive_profiles() {
        let mut primary = profile("primary", ProviderKind::OpenAi);
        primary.max_context_tokens = Some(65_536);
        primary.fallback_profiles = vec!["secondary".to_owned()];
        let mut secondary = profile("secondary", ProviderKind::Gemini);
        secondary.max_context_tokens = Some(32_768);
        secondary.fallback_profiles = vec!["local".to_owned()];
        let mut local = profile("local", ProviderKind::Ollama);
        local.max_context_tokens = Some(16_384);
        let registry = ProviderRegistry {
            schema_version: ProviderRegistry::CURRENT_SCHEMA_VERSION,
            default_provider: Some("primary".to_owned()),
            providers: vec![primary, secondary, local],
        };

        assert!(registry.validate().is_ok());
        let chain = registry.fallback_chain("primary");
        assert!(chain.is_ok());
        let chain = chain.unwrap_or_default();
        assert_eq!(
            chain.iter().map(|profile| profile.id.as_str()).collect::<Vec<_>>(),
            vec!["primary", "secondary", "local"]
        );
    }

    #[test]
    fn fallback_registry_rejects_missing_profiles_and_cycles_but_allows_incomplete_profiles_during_configuration() {
        let mut primary = profile("primary", ProviderKind::OpenAi);
        primary.max_context_tokens = Some(32_768);
        primary.fallback_profiles = vec!["missing".to_owned()];
        let mut registry = ProviderRegistry {
            schema_version: ProviderRegistry::CURRENT_SCHEMA_VERSION,
            default_provider: None,
            providers: vec![primary],
        };
        assert!(registry.validate().is_err());

        let mut primary = profile("primary", ProviderKind::OpenAi);
        primary.max_context_tokens = Some(32_768);
        primary.fallback_profiles = vec!["secondary".to_owned()];
        let mut secondary = profile("secondary", ProviderKind::Gemini);
        secondary.max_context_tokens = Some(32_768);
        secondary.fallback_profiles = vec!["primary".to_owned()];
        registry.providers = vec![primary, secondary];
        assert!(registry.validate().is_err());

        let mut primary = profile("primary", ProviderKind::OpenAi);
        primary.max_context_tokens = Some(32_768);
        primary.fallback_profiles = vec!["secondary".to_owned()];
        let secondary = profile("secondary", ProviderKind::Gemini);
        registry.providers = vec![primary, secondary];
        // Le registre reste modifiable pendant la configuration progressive des profils.
        // La chaîne active refuse les capacités manquantes à sa construction (voir fallback.rs).
        assert!(registry.validate().is_ok());
    }

    #[test]
    fn old_provider_profiles_keep_empty_fallbacks_and_unknown_context() {
        let raw = r#"{"id":"openai-main","kind":"openai","model":"test-model"}"#;
        let parsed = serde_json::from_str::<ProviderProfile>(raw).ok();
        assert!(parsed.as_ref().is_some_and(|profile| profile.fallback_profiles.is_empty()));
        assert!(parsed.as_ref().is_some_and(|profile| profile.max_context_tokens.is_none()));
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
        assert_eq!(
            ProviderKind::OpenAiCompatible.protocol(),
            ProviderProtocol::OpenAiChatCompletions
        );
        assert_eq!(ProviderKind::LlamaCpp.protocol(), ProviderProtocol::OpenAiChatCompletions);
        assert_eq!(ProviderKind::Ollama.protocol(), ProviderProtocol::OllamaChat);
    }

    #[test]
    fn provider_kind_serializes_with_the_cli_identifier() -> Result<(), Box<dyn std::error::Error>>
    {
        let serialized = serde_json::to_string(&ProviderKind::OpenAiCompatible)?;
        assert_eq!(serialized, "\"openai-compatible\"");
        let parsed: ProviderKind = serde_json::from_str(&serialized)?;
        assert_eq!(parsed, ProviderKind::OpenAiCompatible);
        assert_eq!(serde_json::to_string(&ProviderKind::OpenAi)?, "\"openai\"");
        Ok(())
    }

    #[test]
    fn runtime_configuration_defaults_are_backward_compatible_and_validated() {
        let raw = r#"{
            "id":"legacy",
            "kind":"openai-compatible",
            "model":"test-model"
        }"#;
        let profile: ProviderProfile = serde_json::from_str(raw).expect("legacy profile");
        assert_eq!(profile.runtime, super::ProviderRuntimeConfig::default());
        assert!(profile.validate().is_ok());

        let mut invalid = profile.clone();
        invalid.runtime.max_requests_per_minute = Some(0);
        assert!(invalid.validate().is_err());

        let mut invalid = profile.clone();
        invalid.runtime.max_tokens_per_minute = Some(0);
        assert!(invalid.validate().is_err());

        let mut invalid = profile.clone();
        invalid.runtime.max_concurrent_requests = 129;
        assert!(invalid.validate().is_err());

        let mut invalid = profile;
        invalid.runtime.cooldown_max_seconds = 1;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn runtime_configuration_roundtrips_without_secret_values() {
        let mut profile = ProviderProfile::new(
            "runtime-profile".to_owned(),
            ProviderKind::OpenAiCompatible,
            "test-model".to_owned(),
        );
        profile.runtime = super::ProviderRuntimeConfig {
            max_requests_per_minute: Some(60),
            max_tokens_per_minute: Some(90_000),
            max_concurrent_requests: 3,
            cooldown_base_seconds: 20,
            cooldown_max_seconds: 240,
        };
        let serialized = serde_json::to_string(&profile).expect("serialize");
        let parsed: ProviderProfile = serde_json::from_str(&serialized).expect("deserialize");
        assert_eq!(parsed.runtime, profile.runtime);
        assert!(!serialized.contains("api-key-value"));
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
            providers: vec![
                profile("same", ProviderKind::Gemini),
                profile("same", ProviderKind::Anthropic),
            ],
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
    fn defaults_resolve_explicit_configured_legacy_and_unique_in_order()
    -> Result<(), ProviderConfigError> {
        let mut defaults = DefaultsRegistry::default();
        let choices = vec!["claude".to_owned(), "gemini".to_owned()];
        assert_eq!(
            defaults.resolve("digest.provider", None, None, &["only".to_owned()])?.source,
            DefaultSource::UniqueOption
        );
        assert!(defaults.resolve("digest.provider", None, None, &choices).is_err());
        assert_eq!(
            defaults.resolve("digest.provider", None, Some("claude"), &choices)?.source,
            DefaultSource::LegacyProviderDefault
        );
        defaults.set("digest.provider", "gemini")?;
        assert_eq!(
            defaults.resolve("digest.provider", None, Some("claude"), &choices)?.value,
            "gemini"
        );
        assert_eq!(
            defaults.resolve("digest.provider", Some("claude"), None, &choices)?.source,
            DefaultSource::Explicit
        );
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
    fn provider_profile_default_ratios_load_without_recursive_deserialization() {
        let profile = ProviderProfile::new(
            "default-ratios".to_owned(),
            ProviderKind::OpenAiCompatible,
            "arbitrary-model".to_owned(),
        );

        assert_eq!(
            profile.digest_budget_ratios,
            ProviderDigestBudgetRatios::default()
        );
    }

    #[test]
    fn partial_provider_digest_ratios_merge_with_external_defaults() {
        let defaults = ProviderDigestBudgetRatios::default();
        let configured: ProviderDigestBudgetRatios = serde_json::from_str(
            r#"{"map_overlap_divisor":8,"reduce_fan_in_divisor":3}"#,
        )
        .expect("ratios partiels fusionnés avec les defaults externes");

        assert_eq!(configured.map_overlap_divisor, 8);
        assert_eq!(configured.reduce_fan_in_divisor, 3);
        assert_eq!(
            configured.map_input_context_divisor,
            defaults.map_input_context_divisor
        );
        assert_eq!(
            configured.tokens_per_byte_numerator,
            defaults.tokens_per_byte_numerator
        );
    }

    #[test]
    fn digest_budgets_are_profile_driven_and_provider_kind_agnostic() {
        let kinds = [
            ProviderKind::Anthropic,
            ProviderKind::Gemini,
            ProviderKind::OpenAi,
            ProviderKind::OpenAiCompatible,
            ProviderKind::Ollama,
            ProviderKind::LlamaCpp,
        ];
        let expected = {
            let mut configured = profile("reference", ProviderKind::OpenAi);
            configured.model = "arbitrary-model-a".to_owned();
            configured.max_context_tokens = Some(32_768);
            configured.max_supported_output_tokens = Some(4_096);
            configured.digest_token_budgets().expect("budgets dérivés")
        };

        for (index, kind) in kinds.into_iter().enumerate() {
            let mut configured = profile(&format!("provider-{index}"), kind);
            configured.model = "arbitrary-model-b".to_owned();
            configured.max_context_tokens = Some(32_768);
            configured.max_supported_output_tokens = Some(4_096);
            assert_eq!(configured.digest_token_budgets(), Ok(expected));
        }
    }

    #[test]
    fn profile_serializes_capabilities_and_default_ratios_as_provider_configuration() {
        let mut configured = profile("provider", ProviderKind::OpenAiCompatible);
        configured.max_context_tokens = Some(32_768);
        configured.max_supported_output_tokens = Some(4_096);
        let serialized = serde_json::to_value(&configured).expect("profil sérialisé");
        assert_eq!(serialized["max_context_tokens"], 32_768);
        assert_eq!(serialized["max_supported_output_tokens"], 4_096);
        assert!(serialized["digest_budget_ratios"].is_object());
        assert_eq!(serialized["digest_budget_ratios"]["single_shot_output_compression_divisor"], 4);
        assert!(serialized.get("max_output_tokens").is_none());
    }

    #[test]
    fn profiles_without_declared_model_capacities_do_not_guess_them() {
        let configured = profile("provider", ProviderKind::OpenAiCompatible);
        assert!(configured.digest_token_budgets().is_err());
        assert!(configured.max_context_tokens.is_none());
        assert!(configured.max_supported_output_tokens.is_none());
    }

    #[test]
    fn retry_budgets_never_exceed_context_remaining_after_reserved_input() {
        let mut configured = profile("provider", ProviderKind::OpenAiCompatible);
        configured.max_context_tokens = Some(4_096);
        configured.max_supported_output_tokens = Some(512);
        configured.digest_budget_ratios.map_input_context_divisor = 1;
        let budgets = configured.digest_token_budgets().expect("budgets dérivés");
        let overhead = configured
            .max_context_tokens
            .expect("capacité de contexte configurée")
            / configured.digest_budget_ratios.context_overhead_divisor;

        assert_eq!(budgets.map_input_tokens + budgets.map_output_retry_cap + overhead, 4_096);
        assert_eq!(budgets.map_output_retry_cap, 32);
        assert!(budgets.map_input_tokens + budgets.map_output_retry_cap + overhead <= 4_096);
        assert!(budgets.single_shot_input_tokens
            + budgets.single_shot_output_retry_cap
            + overhead <= 4_096);
        assert!(budgets.reduce_input_tokens
            + budgets.reduce_output_retry_cap
            + overhead <= 4_096);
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
        invalid_tokens.max_supported_output_tokens = Some(2_048);
        invalid_tokens.max_context_tokens = Some(32_768);
        invalid_tokens.digest_budget_ratios.reduce_fan_in_divisor = u32::MAX;
        assert!(invalid_tokens.digest_token_budgets().is_err());
    }
}
