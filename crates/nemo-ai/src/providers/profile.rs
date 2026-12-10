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

const MAX_PROVIDER_ID_CHARS: usize = 64;
const MAX_MODEL_ID_CHARS: usize = 256;

/// Protocole d'adaptation vers lequel le profil sera routé.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderProtocol {
    AnthropicMessages,
    GeminiGenerateContent,
    OpenAiChatCompletions,
    OllamaChat,
}

/// Mode de sortie structurée déclaré pour un couple modèle/endpoint.
///
/// `ProtocolDefault` conserve le comportement historique de l'adaptateur. Les
/// deux autres variantes sont des déclarations explicites de compatibilité :
/// Nemo ne sonde pas les modèles distants et ne rétrograde jamais silencieusement
/// de JSON Schema vers JSON mode après une erreur fournisseur.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderStructuredOutputMode {
    #[default]
    ProtocolDefault,
    JsonSchema,
    JsonObject,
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
    pub fn default_base_url(self) -> &'static str {
        let urls = &nemo_config::defaults().ai.base_urls;
        match self {
            Self::Anthropic => &urls.anthropic,
            Self::Gemini => &urls.gemini,
            Self::OpenAi => &urls.openai,
            Self::OpenAiCompatible => &urls.openai_compatible,
            Self::Ollama => &urls.ollama,
            Self::LlamaCpp => &urls.llama_cpp,
        }
    }

    /// Mode structuré historique utilisé lorsque le profil ne surcharge pas le protocole.
    #[must_use]
    pub const fn default_structured_output_mode(self) -> ProviderStructuredOutputMode {
        match self {
            Self::OpenAiCompatible => ProviderStructuredOutputMode::JsonObject,
            Self::Anthropic | Self::Gemini | Self::OpenAi | Self::Ollama | Self::LlamaCpp => {
                ProviderStructuredOutputMode::JsonSchema
            }
        }
    }

    /// Indique si ce protocole sait encoder le mode demandé par l'adaptateur actuel.
    #[must_use]
    pub const fn supports_structured_output_mode(self, mode: ProviderStructuredOutputMode) -> bool {
        match mode {
            ProviderStructuredOutputMode::ProtocolDefault
            | ProviderStructuredOutputMode::JsonSchema => true,
            ProviderStructuredOutputMode::JsonObject => !matches!(self, Self::Anthropic),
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
}

/// Tarif déclaré par l'utilisateur pour un modèle. Nemo ne connaît aucun tarif
/// fournisseur par défaut : un coût n'est calculé que si ce bloc existe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderPricing {
    /// Version libre du barème (ex. `2026-12`), conservée avec chaque coût calculé.
    pub version: String,
    /// Devise ISO 4217 (ex. `EUR`, `USD`).
    pub currency: String,
    /// Prix d'un million de tokens d'entrée.
    pub input_per_million: f64,
    /// Prix d'un million de tokens de sortie.
    pub output_per_million: f64,
}

impl ProviderPricing {
    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        let valid_price = |value: f64| value.is_finite() && value >= 0.0;
        if self.version.trim().is_empty()
            || self.version.len() > 64
            || self.currency.len() != 3
            || !self.currency.bytes().all(|byte| byte.is_ascii_uppercase())
            || !valid_price(self.input_per_million)
            || !valid_price(self.output_per_million)
        {
            return Err(ProviderConfigError::Invalid(
                "pricing exige une version, une devise ISO à trois lettres majuscules et des prix positifs ou nuls".to_owned(),
            ));
        }
        Ok(())
    }

    /// Coût d'une tentative à partir des tokens communiqués par le fournisseur.
    /// `None` si le fournisseur n'a communiqué aucun décompte exploitable.
    #[must_use]
    pub fn cost(&self, usage: Option<crate::TokenUsage>) -> Option<f64> {
        let usage = usage?;
        let input = usage.input_tokens?;
        let output = usage
            .output_tokens
            .or_else(|| usage.total_tokens.map(|total| total.saturating_sub(input)))?;
        let cost = (input as f64 * self.input_per_million
            + output as f64 * self.output_per_million)
            / 1_000_000.0;
        Some(cost)
    }
}

impl ProviderProfile {
    /// Construit le profil minimal avec les valeurs de génération prudentes.
    #[must_use]
    pub fn new(id: String, kind: ProviderKind, model: String) -> Self {
        Self {
            id,
            kind,
            model,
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
            max_input_tokens: None,
            max_supported_output_tokens: None,
            model_contract: ProviderModelContract::default(),
            token_budget_ratios: ProviderTokenBudgetRatios::default(),
            fallback_profiles: Vec::new(),
            runtime: ProviderRuntimeConfig::default(),
            pricing: None,
        }
    }

    /// Indique si ce profil peut remplir une fonction donnée.
    #[must_use]
    pub fn supports(&self, capability: AiCapability) -> bool {
        self.capabilities.contains(&capability)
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

    #[must_use]
    pub fn tokenizer_id(&self) -> String {
        let tokenizer = &self.model_contract.tokenizer;
        match tokenizer.backend {
            ProviderTokenizerBackend::ProviderEstimate
            | ProviderTokenizerBackend::ProviderReported => {
                self.token_budget_ratios.token_estimator_id()
            }
            ProviderTokenizerBackend::Tiktoken => {
                format!("tiktoken_v1:{}", tokenizer.encoding.as_deref().unwrap_or("unknown"))
            }
            ProviderTokenizerBackend::HuggingFace => {
                format!("huggingface_v1:{}", tokenizer.sha256.as_deref().unwrap_or("unknown"))
            }
            ProviderTokenizerBackend::SentencePiece => {
                format!("sentencepiece_v1:{}", tokenizer.sha256.as_deref().unwrap_or("unknown"))
            }
        }
    }

    /// Calcule les budgets de tous les modes depuis les capacités et ratios du profil.
    /// La même fonction est utilisée quel que soit le fournisseur ou protocole.
    pub fn token_budgets(&self) -> Result<ProviderTokenBudgets, ProviderConfigError> {
        self.token_budget_ratios.validate()?;
        self.model_contract.validate()?;
        let context = self.max_context_tokens.ok_or_else(|| {
            ProviderConfigError::Invalid(format!(
                "le profil `{}` doit déclarer max_context_tokens pour utiliser le moteur IA",
                self.id
            ))
        })?;
        let output = self.max_supported_output_tokens.ok_or_else(|| {
            ProviderConfigError::Invalid(format!(
                "le profil `{}` doit déclarer max_supported_output_tokens pour utiliser le token",
                self.id
            ))
        })?;
        let ratios = &self.token_budget_ratios;
        let contract = &self.model_contract;
        let input_capacity = self.max_input_tokens.unwrap_or(context).min(context);
        let context_overhead = context / ratios.context_overhead_divisor;
        let context_window_usable = percent_of(context, contract.context_utilization_percent)
            .saturating_sub(contract.context_safety_reserve_tokens)
            .saturating_sub(context_overhead);
        let input_usable = percent_of(input_capacity, contract.context_utilization_percent)
            .min(context_window_usable);
        let output_usable = percent_of(output, contract.output_utilization_percent)
            .saturating_sub(contract.output_safety_reserve_tokens);
        let accounting = &contract.request_accounting;
        let request_overhead = accounting
            .fixed_overhead_tokens
            .saturating_add(accounting.per_message_overhead_tokens)
            .saturating_add(accounting.per_tool_overhead_tokens);
        let output_policy = &contract.output_estimation;

        // Les pourcentages du contrat modèle et les diviseurs du profil sont deux
        // plafonds indépendants : le budget actif retient toujours le plus prudent.
        let output_budget = |percentage: u8, divisor: u32| {
            percent_of(output_usable, percentage).min(output_usable / divisor).max(1)
        };
        let single_output = output_budget(
            output_policy.single_shot_output_percent,
            ratios.single_shot_output_capacity_divisor,
        );
        let map_output =
            output_budget(output_policy.map_output_percent, ratios.map_output_capacity_divisor);
        let reduce_output = output_budget(
            output_policy.reduce_output_percent,
            ratios.reduce_output_capacity_divisor,
        );

        let shared_context = contract.context_accounting == ProviderContextAccounting::SharedWindow;
        let input_budget = |divisor: u32, reserved_output: u32| {
            let ratio_limit = input_usable.saturating_sub(request_overhead) / divisor;
            if shared_context {
                ratio_limit.min(
                    context_window_usable
                        .saturating_sub(request_overhead)
                        .saturating_sub(reserved_output),
                )
            } else {
                ratio_limit
            }
        };
        let single_input = input_budget(ratios.single_shot_input_context_divisor, single_output);
        let map_input = input_budget(ratios.map_input_context_divisor, map_output);
        let reduce_input = input_budget(ratios.reduce_input_context_divisor, reduce_output);

        if [single_input, single_output, map_input, map_output, reduce_input, reduce_output]
            .into_iter()
            .any(|budget| budget == 0)
        {
            return Err(ProviderConfigError::Invalid(format!(
                "les capacités, pourcentages et ratios de tokens du profil `{}` produisent un budget nul ; ajuste le contrat du modèle ou les ratios du profil",
                self.id
            )));
        }

        // Le plafond de retry est borné par la sortie exploitable et, lorsque
        // entrée/sortie partagent la fenêtre, par le contexte restant après l'entrée.
        let output_retry_cap = |input: u32| {
            if shared_context {
                output_usable.min(
                    context_window_usable.saturating_sub(request_overhead).saturating_sub(input),
                )
            } else {
                output_usable
            }
        };
        let single_shot_output_retry_cap = output_retry_cap(single_input);
        let map_output_retry_cap = output_retry_cap(map_input);
        let reduce_output_retry_cap = output_retry_cap(reduce_input);
        if single_output > single_shot_output_retry_cap
            || map_output > map_output_retry_cap
            || reduce_output > reduce_output_retry_cap
        {
            return Err(ProviderConfigError::Invalid(format!(
                "les capacités du profil `{}` ne permettent pas de respecter les budgets d'entrée et de sortie configurés",
                self.id
            )));
        }
        // Le fan-in théorique compare la profondeur d'entrée Reduce à celle de
        // Map, puis applique les facteurs d'équilibrage configurés. Les ratios
        // sont évalués en u64 pour éviter tout débordement avant conversion.
        let reduce_fan_in = u64::from(ratios.map_input_context_divisor)
            .saturating_mul(u64::from(ratios.reduce_output_group_balance_divisor))
            / u64::from(ratios.reduce_input_context_divisor)
            / u64::from(ratios.reduce_fan_in_divisor);
        let reduce_max_children = u32::try_from(reduce_fan_in).unwrap_or(u32::MAX).max(2);

        Ok(ProviderTokenBudgets {
            single_shot_input_tokens: single_input,
            single_shot_output_tokens: single_output,
            single_shot_output_retry_cap,
            map_input_tokens: map_input,
            map_output_tokens: map_output,
            reduce_input_tokens: reduce_input,
            reduce_output_tokens: reduce_output,
            max_supported_output_tokens: output,
            map_output_retry_cap,
            reduce_output_retry_cap,
            reduce_max_children,
            output_escalation_multiplier: output_policy.output_escalation_multiplier,
        })
    }

    /// Valide l'identifiant, les limites de génération, le secret référencé et l'URL.
    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        if self.capabilities.is_empty() {
            return Err(ProviderConfigError::Invalid(
                "un profil doit déclarer au moins une capacité fonctionnelle".to_owned(),
            ));
        }
        if let Some(pricing) = &self.pricing {
            pricing.validate()?;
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
        if self.timeout_seconds == 0 || self.timeout_seconds > MAX_PROVIDER_TIMEOUT_SECONDS {
            return Err(ProviderConfigError::Invalid(format!(
                "timeout_seconds doit être compris entre 1 et {MAX_PROVIDER_TIMEOUT_SECONDS}"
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
        if self.max_context_tokens == Some(0) || self.max_input_tokens == Some(0) {
            return Err(ProviderConfigError::Invalid(
                "max_context_tokens et max_input_tokens doivent être strictement positifs"
                    .to_owned(),
            ));
        }
        if self
            .max_input_tokens
            .is_some_and(|input| self.max_context_tokens.is_some_and(|context| input > context))
        {
            return Err(ProviderConfigError::Invalid(
                "max_input_tokens ne peut pas dépasser max_context_tokens".to_owned(),
            ));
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
        if let Some(variable) = &self.credential_env {
            if !valid_environment_name(variable) {
                return Err(ProviderConfigError::Invalid(
                    "credential_env doit être un nom de variable d'environnement valide (ex. GEMINI_API_KEY), pas la clé API elle-même".to_owned(),
                ));
            }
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

fn valid_environment_name(value: &str) -> bool {
    let mut bytes = value.bytes();
    matches!(bytes.next(), Some(first) if first.is_ascii_uppercase() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

fn validate_base_url(value: &str, allow_insecure_http: bool) -> Result<(), ProviderConfigError> {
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
    if scheme == "http" && (loopback || allow_insecure_http) {
        return Ok(());
    }
    Err(ProviderConfigError::Invalid(
        "les endpoints distants doivent utiliser HTTPS ; pour autoriser explicitement HTTP sur un endpoint de confiance, ajoute --allow-insecure-http (trafic non chiffré)".to_owned(),
    ))
}
