//! Protocoles, modes de sortie structurée et familles de fournisseurs.
use super::*;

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

    /// Indique si Nemo sait transcrire de l'audio avec ce protocole. Seule l'API
    /// Interactions de Gemini est prise en charge à ce jour.
    #[must_use]
    pub const fn supports_audio_transcription(self) -> bool {
        matches!(self, Self::Gemini)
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
