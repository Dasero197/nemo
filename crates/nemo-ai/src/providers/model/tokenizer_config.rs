//! Comptabilité du contexte et configuration du tokenizer d'un profil.
use super::*;

impl ProviderContextAccounting {
    /// Valeur telle que la commande de configuration la prend.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::SharedWindow => "shared-window",
            Self::SeparateInputOutput => "separate-input-output",
        }
    }
}

impl ProviderTokenizerBackend {
    /// Valeur telle que la commande de configuration la prend.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::ProviderEstimate => "provider-estimate",
            Self::Tiktoken => "tiktoken",
            Self::HuggingFace => "hugging-face",
            Self::SentencePiece => "sentencepiece",
            Self::ProviderReported => "provider-reported",
        }
    }
}

impl ProviderTokenCountingScope {
    /// Valeur telle que la commande de configuration la prend.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::TextOnly => "text-only",
            Self::ChatMessages => "chat-messages",
            Self::ChatMessagesAndTools => "chat-messages-and-tools",
            Self::ProviderSpecific => "provider-specific",
        }
    }
}

impl FromStr for ProviderContextAccounting {
    type Err = ProviderConfigError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "shared-window" | "shared_window" => Ok(Self::SharedWindow),
            "separate-input-output" | "separate_input_output" => Ok(Self::SeparateInputOutput),
            other => Err(ProviderConfigError::Invalid(format!(
                "context_accounting inconnu `{other}` ; valeurs : shared-window, separate-input-output"
            ))),
        }
    }
}

impl FromStr for ProviderTokenizerBackend {
    type Err = ProviderConfigError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "provider-estimate" | "provider_estimate" => Ok(Self::ProviderEstimate),
            "tiktoken" => Ok(Self::Tiktoken),
            "hugging-face" | "hugging_face" => Ok(Self::HuggingFace),
            "sentencepiece" | "sentence_piece" => Ok(Self::SentencePiece),
            "provider-reported" | "provider_reported" => Ok(Self::ProviderReported),
            other => Err(ProviderConfigError::Invalid(format!(
                "backend tokenizer inconnu `{other}` ; valeurs : provider-estimate, tiktoken, hugging-face, sentencepiece, provider-reported"
            ))),
        }
    }
}

impl FromStr for ProviderTokenCountingScope {
    type Err = ProviderConfigError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "text-only" | "text_only" => Ok(Self::TextOnly),
            "chat-messages" | "chat_messages" => Ok(Self::ChatMessages),
            "chat-messages-and-tools" | "chat_messages_and_tools" => Ok(Self::ChatMessagesAndTools),
            "provider-specific" | "provider_specific" => Ok(Self::ProviderSpecific),
            other => {
                Err(ProviderConfigError::Invalid(format!("scope tokenizer inconnu `{other}`")))
            }
        }
    }
}

/// Manière dont le fournisseur applique la fenêtre de contexte à l'entrée et à la sortie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderContextAccounting {
    /// L'entrée et la sortie partagent une même fenêtre de contexte.
    SharedWindow,
    /// Les capacités d'entrée et de sortie sont déclarées séparément.
    SeparateInputOutput,
}

/// Backend de tokenisation déclaré par le profil. L'implémentation locale est ajoutée en phase 035.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderTokenizerBackend {
    /// Estimateur local configuré dans le profil ; toujours approximatif.
    ProviderEstimate,
    /// Encodage compatible avec la famille tiktoken.
    Tiktoken,
    /// Fichier tokenizer.json compatible Hugging Face.
    HuggingFace,
    /// Vocabulaire SentencePiece local.
    SentencePiece,
    /// Comptage officiel fourni par l'API distante, si disponible.
    ProviderReported,
}

/// Partie de la requête couverte par le tokenizer déclaré.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderTokenCountingScope {
    TextOnly,
    ChatMessages,
    ChatMessagesAndTools,
    ProviderSpecific,
}

/// Configuration du tokenizer et de la politique d'estimation d'un modèle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderTokenizerConfig {
    pub backend: ProviderTokenizerBackend,
    pub encoding: Option<String>,
    /// Chemin local du tokenizer ; résolu relativement au répertoire de configuration si relatif.
    pub tokenizer_file: Option<String>,
    pub revision: Option<String>,
    /// Empreinte SHA-256 attendue du fichier de tokenizer, en hexadécimal.
    pub sha256: Option<String>,
    pub counting_scope: ProviderTokenCountingScope,
    /// Autorise l'estimateur local du profil si le tokenizer exact est indisponible.
    pub allow_estimator_fallback: bool,
    /// Incertitude maximale déclarée pour les estimations non exactes.
    pub uncertainty_percent: u8,
}

impl Default for ProviderTokenizerConfig {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().ai.tokenizer;
        Self {
            backend: parse_default_enum(
                &defaults.backend,
                "ai.tokenizer.backend",
                ProviderTokenizerBackend::ProviderEstimate,
            ),
            encoding: defaults.encoding.clone(),
            tokenizer_file: defaults.tokenizer_file.clone(),
            revision: defaults.revision.clone(),
            sha256: defaults.sha256.clone(),
            counting_scope: parse_default_enum(
                &defaults.counting_scope,
                "ai.tokenizer.counting_scope",
                ProviderTokenCountingScope::TextOnly,
            ),
            allow_estimator_fallback: defaults.allow_estimator_fallback,
            uncertainty_percent: defaults.uncertainty_percent,
        }
    }
}

impl ProviderTokenizerConfig {
    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        if self.uncertainty_percent > 100 {
            return Err(ProviderConfigError::Invalid(
                "tokenizer.uncertainty_percent doit être compris entre 0 et 100".to_owned(),
            ));
        }
        for (name, value) in [
            ("tokenizer.encoding", self.encoding.as_deref()),
            ("tokenizer.tokenizer_file", self.tokenizer_file.as_deref()),
            ("tokenizer.revision", self.revision.as_deref()),
        ] {
            if value.is_some_and(|value| {
                value.trim().is_empty() || value.chars().any(char::is_control) || value.len() > 4096
            }) {
                return Err(ProviderConfigError::Invalid(format!("{name} est vide ou invalide")));
            }
        }
        if let Some(hash) = &self.sha256
            && (hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
        {
            return Err(ProviderConfigError::Invalid(
                "tokenizer.sha256 doit contenir 64 caractères hexadécimaux".to_owned(),
            ));
        }
        match self.backend {
            ProviderTokenizerBackend::Tiktoken if self.encoding.is_none() => {
                return Err(ProviderConfigError::Invalid(
                    "tokenizer.encoding est obligatoire avec le backend tiktoken".to_owned(),
                ));
            }
            ProviderTokenizerBackend::HuggingFace | ProviderTokenizerBackend::SentencePiece
                if self.tokenizer_file.is_none() || self.sha256.is_none() =>
            {
                return Err(ProviderConfigError::Invalid(
                    "tokenizer.tokenizer_file et tokenizer.sha256 sont obligatoires pour un tokenizer local fichier".to_owned(),
                ));
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod name_tests {
    use super::*;

    #[test]
    fn displayed_values_are_the_ones_the_configuration_command_accepts() {
        for accounting in [
            ProviderContextAccounting::SharedWindow,
            ProviderContextAccounting::SeparateInputOutput,
        ] {
            assert_eq!(
                accounting.name().parse::<ProviderContextAccounting>().ok(),
                Some(accounting)
            );
        }
        for backend in [
            ProviderTokenizerBackend::ProviderEstimate,
            ProviderTokenizerBackend::Tiktoken,
            ProviderTokenizerBackend::HuggingFace,
            ProviderTokenizerBackend::SentencePiece,
            ProviderTokenizerBackend::ProviderReported,
        ] {
            assert_eq!(backend.name().parse::<ProviderTokenizerBackend>().ok(), Some(backend));
        }
        for scope in [
            ProviderTokenCountingScope::TextOnly,
            ProviderTokenCountingScope::ChatMessages,
            ProviderTokenCountingScope::ChatMessagesAndTools,
            ProviderTokenCountingScope::ProviderSpecific,
        ] {
            assert_eq!(scope.name().parse::<ProviderTokenCountingScope>().ok(), Some(scope));
        }
    }
}
