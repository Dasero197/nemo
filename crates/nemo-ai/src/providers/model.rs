//! Contrats de capacité, de comptage et de budget des modèles LLM.

use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::ProviderConfigError;

/// Lit une valeur énumérée des defaults Nemo. `nemo-config` valide déjà ces
/// chaînes au chargement et un test garantit que chacune se lit ici ; le repli
/// documenté n'est donc qu'une défense en profondeur, signalée en erreur.
fn parse_default_enum<T>(value: &str, key: &str, fallback: T) -> T
where
    T: FromStr,
    T::Err: std::fmt::Display,
{
    match value.parse() {
        Ok(parsed) => parsed,
        Err(error) => {
            tracing::error!(key, %error, "valeur par défaut invalide ; repli sur la valeur intégrée");
            fallback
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

impl FromStr for ProviderMultimodalAccounting {
    type Err = ProviderConfigError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "unsupported" => Ok(Self::Unsupported),
            "provider-reported" | "provider_reported" => Ok(Self::ProviderReported),
            "configured-estimate" | "configured_estimate" => Ok(Self::ConfiguredEstimate),
            other => Err(ProviderConfigError::Invalid(format!(
                "multimodal_accounting inconnu `{other}` ; valeurs : unsupported, provider-reported, configured-estimate"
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
    /// Requêtes admises sur une fenêtre glissante de 24 heures, si le compte en impose.
    pub max_requests_per_day: Option<u32>,
    /// Tokens admis sur une fenêtre glissante de 24 heures, si le compte en impose.
    pub max_tokens_per_day: Option<u64>,
    /// Attente maximale acceptée sur une limite locale avant d'abandonner la route
    /// (la chaîne fallback essaie alors la suivante). `None` : attente illimitée.
    pub max_quota_wait_seconds: Option<u64>,
    /// Groupe de quotas partagé : les profils d'un même compte fournisseur
    /// déclarent le même groupe et partagent leurs compteurs. Par défaut, le
    /// groupe est l'identifiant du profil.
    pub quota_group: Option<String>,
}

impl Default for ProviderRuntimeConfig {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().ai.runtime;
        Self {
            max_requests_per_minute: defaults.max_requests_per_minute,
            max_tokens_per_minute: defaults.max_tokens_per_minute,
            max_concurrent_requests: defaults.max_concurrent_requests,
            cooldown_base_seconds: defaults.cooldown_base_seconds,
            cooldown_max_seconds: defaults.cooldown_max_seconds,
            max_requests_per_day: defaults.max_requests_per_day,
            max_tokens_per_day: defaults.max_tokens_per_day,
            max_quota_wait_seconds: defaults.max_quota_wait_seconds,
            quota_group: None,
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

/// Traitement des coûts de contenu multimodal non représentables comme texte simple.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderMultimodalAccounting {
    /// Le profil ne prend pas en charge ce type de contenu.
    Unsupported,
    /// Le fournisseur calcule ces coûts ; Nemo les lit dans l'usage retourné.
    ProviderReported,
    /// Un estimateur configuré dans le profil calcule un coût conservateur.
    ConfiguredEstimate,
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
                "llm.tokenizer.backend",
                ProviderTokenizerBackend::ProviderEstimate,
            ),
            encoding: defaults.encoding.clone(),
            tokenizer_file: defaults.tokenizer_file.clone(),
            revision: defaults.revision.clone(),
            sha256: defaults.sha256.clone(),
            counting_scope: parse_default_enum(
                &defaults.counting_scope,
                "llm.tokenizer.counting_scope",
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
        if let Some(hash) = &self.sha256 {
            if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(ProviderConfigError::Invalid(
                    "tokenizer.sha256 doit contenir 64 caractères hexadécimaux".to_owned(),
                ));
            }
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

/// Overheads de requête non textuels et politique de comptage multimodal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderRequestAccounting {
    pub fixed_overhead_tokens: u32,
    pub per_message_overhead_tokens: u32,
    pub per_tool_overhead_tokens: u32,
    pub multimodal_accounting: ProviderMultimodalAccounting,
}

impl Default for ProviderRequestAccounting {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().ai.request_accounting;
        Self {
            fixed_overhead_tokens: defaults.fixed_overhead_tokens,
            per_message_overhead_tokens: defaults.per_message_overhead_tokens,
            per_tool_overhead_tokens: defaults.per_tool_overhead_tokens,
            multimodal_accounting: parse_default_enum(
                &defaults.multimodal_accounting,
                "llm.request_accounting.multimodal_accounting",
                ProviderMultimodalAccounting::Unsupported,
            ),
        }
    }
}

/// Contrat de calcul et de comptage du modèle, stocké dans chaque profil.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderModelContract {
    pub schema_version: u32,
    pub context_accounting: ProviderContextAccounting,
    /// Pourcentage maximal de la capacité d'entrée utilisable par le planificateur.
    pub context_utilization_percent: u8,
    /// Pourcentage maximal de la capacité de sortie utilisable par le planificateur.
    pub output_utilization_percent: u8,
    /// Incertitude maximale acceptée pour les estimations non exactes.
    pub max_estimation_error_percent: u8,
    /// Réserve fixe non allouable dans la fenêtre partagée ou l'entrée.
    pub context_safety_reserve_tokens: u32,
    /// Réserve fixe non allouable dans la capacité de sortie.
    pub output_safety_reserve_tokens: u32,
    pub tokenizer: ProviderTokenizerConfig,
    pub request_accounting: ProviderRequestAccounting,
    pub output_estimation: ProviderOutputEstimation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderOutputEstimation {
    pub single_shot_output_percent: u8,
    pub map_output_percent: u8,
    pub reduce_output_percent: u8,
    pub expected_output_percent_of_input: u8,
    /// Ancien réglage Digest conservé pour le round-trip des profils historiques.
    /// Le moteur générique délègue l'overlap à la stratégie, qui encode ce contexte
    /// dans les unités sémantiques réellement utilisées par `build_map`.
    pub map_overlap_percent: u8,
    pub output_escalation_multiplier: u32,
    pub reduce_group_shrink_percent: u8,
}

impl Default for ProviderOutputEstimation {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().ai.output_estimation;
        Self {
            single_shot_output_percent: defaults.single_shot_output_percent,
            map_output_percent: defaults.map_output_percent,
            reduce_output_percent: defaults.reduce_output_percent,
            expected_output_percent_of_input: defaults.expected_output_percent_of_input,
            map_overlap_percent: defaults.map_overlap_percent,
            output_escalation_multiplier: defaults.output_escalation_multiplier,
            reduce_group_shrink_percent: defaults.reduce_group_shrink_percent,
        }
    }
}

impl Default for ProviderModelContract {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().ai.model_contract;
        Self {
            schema_version: defaults.schema_version,
            context_accounting: parse_default_enum(
                &defaults.context_accounting,
                "llm.model_contract.context_accounting",
                ProviderContextAccounting::SharedWindow,
            ),
            context_utilization_percent: defaults.context_utilization_percent,
            output_utilization_percent: defaults.output_utilization_percent,
            max_estimation_error_percent: defaults.max_estimation_error_percent,
            context_safety_reserve_tokens: defaults.context_safety_reserve_tokens,
            output_safety_reserve_tokens: defaults.output_safety_reserve_tokens,
            tokenizer: ProviderTokenizerConfig::default(),
            request_accounting: ProviderRequestAccounting::default(),
            output_estimation: ProviderOutputEstimation::default(),
        }
    }
}

impl ProviderModelContract {
    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        if self.schema_version != 1 {
            return Err(ProviderConfigError::Invalid(format!(
                "version du contrat de modèle {} non prise en charge",
                self.schema_version
            )));
        }
        if !(1..=100).contains(&self.context_utilization_percent)
            || !(1..=100).contains(&self.output_utilization_percent)
            || self.max_estimation_error_percent > 100
        {
            return Err(ProviderConfigError::Invalid(
                "les pourcentages d'utilisation doivent être compris entre 1 et 100 et l'incertitude entre 0 et 100".to_owned(),
            ));
        }
        self.tokenizer.validate()?;
        let estimation = &self.output_estimation;
        if [
            estimation.single_shot_output_percent,
            estimation.map_output_percent,
            estimation.reduce_output_percent,
            estimation.map_overlap_percent,
            estimation.expected_output_percent_of_input,
            estimation.reduce_group_shrink_percent,
        ]
        .into_iter()
        .any(|value| value > 100)
            || estimation.output_escalation_multiplier <= 1
        {
            return Err(ProviderConfigError::Invalid(
                "politiques d'estimation des sorties hors limites".to_owned(),
            ));
        }
        if (self.tokenizer.backend == ProviderTokenizerBackend::ProviderEstimate
            || self.tokenizer.allow_estimator_fallback)
            && self.tokenizer.uncertainty_percent > self.max_estimation_error_percent
        {
            return Err(ProviderConfigError::Invalid(
                "tokenizer.uncertainty_percent ne peut pas dépasser max_estimation_error_percent"
                    .to_owned(),
            ));
        }
        Ok(())
    }
}

impl ProviderRuntimeConfig {
    /// Clé des compteurs partagés : le groupe déclaré ou, à défaut, le profil.
    #[must_use]
    pub fn quota_key<'a>(&'a self, profile_id: &'a str) -> &'a str {
        self.quota_group.as_deref().unwrap_or(profile_id)
    }

    /// Valide les limites sans supposer les quotas réels du fournisseur.
    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        if self.max_requests_per_minute == Some(0)
            || self.max_tokens_per_minute == Some(0)
            || self.max_requests_per_day == Some(0)
            || self.max_tokens_per_day == Some(0)
            || self.max_quota_wait_seconds == Some(0)
        {
            return Err(ProviderConfigError::Invalid(
                "les quotas et l'attente maximale doivent être positifs lorsqu'ils sont configurés"
                    .to_owned(),
            ));
        }
        if let Some(group) = &self.quota_group
            && (group.trim().is_empty()
                || group.len() > 64
                || !group
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')))
        {
            return Err(ProviderConfigError::Invalid(
                "runtime.quota_group doit contenir 1 à 64 caractères ASCII (lettres, chiffres, - _ .)"
                    .to_owned(),
            ));
        }
        if self.max_concurrent_requests == 0 {
            return Err(ProviderConfigError::Invalid(
                "runtime.max_concurrent_requests doit être strictement positif".to_owned(),
            ));
        }
        if self.cooldown_base_seconds == 0 || self.cooldown_max_seconds < self.cooldown_base_seconds
        {
            return Err(ProviderConfigError::Invalid(
                "runtime.cooldown doit être positif et son maximum supérieur ou égal à sa base"
                    .to_owned(),
            ));
        }
        Ok(())
    }
}

/// Ratios génériques de calcul des budgets de tokens propres à un profil fournisseur.
///
/// Les valeurs par défaut proviennent d'un fichier de configuration embarqué ;
/// elles sont sérialisées dans chaque profil puis peuvent être modifiées par CLI.
/// Aucune capacité de modèle ni budget absolu n'est défini ici.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProviderTokenBudgetRatios {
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
    /// Ratio historique conservé pour lire les profils existants.
    /// Le moteur générique ne fabrique pas d'overlap à partir d'un ratio technique :
    /// les stratégies ajoutent tout contexte sémantique nécessaire à leurs unités.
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
    /// Ancien champ conservé pour le round-trip des profils ; le multiplicateur actif
    /// est `model_contract.output_estimation.output_escalation_multiplier`.
    pub output_escalation_multiplier: u32,
    /// Numérateur du ratio tokens estimés par octet UTF-8.
    pub tokens_per_byte_numerator: u32,
    /// Dénominateur du ratio tokens estimés par octet UTF-8.
    pub tokens_per_byte_denominator: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderTokenBudgetRatiosOverrides {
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

impl Default for ProviderTokenBudgetRatios {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().ai.token_budget;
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

impl<'de> Deserialize<'de> for ProviderTokenBudgetRatios {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let overrides = ProviderTokenBudgetRatiosOverrides::deserialize(deserializer)?;
        let mut ratios = Self::default();
        if let Some(value) = overrides.context_overhead_divisor {
            ratios.context_overhead_divisor = value;
        }
        if let Some(value) = overrides.single_shot_input_context_divisor {
            ratios.single_shot_input_context_divisor = value;
        }
        if let Some(value) = overrides.single_shot_output_capacity_divisor {
            ratios.single_shot_output_capacity_divisor = value;
        }
        if let Some(value) = overrides.single_shot_output_compression_divisor {
            ratios.single_shot_output_compression_divisor = value;
        }
        if let Some(value) = overrides.map_input_context_divisor {
            ratios.map_input_context_divisor = value;
        }
        if let Some(value) = overrides.map_overlap_divisor {
            ratios.map_overlap_divisor = value;
        }
        if let Some(value) = overrides.map_output_capacity_divisor {
            ratios.map_output_capacity_divisor = value;
        }
        if let Some(value) = overrides.reduce_input_context_divisor {
            ratios.reduce_input_context_divisor = value;
        }
        if let Some(value) = overrides.reduce_output_capacity_divisor {
            ratios.reduce_output_capacity_divisor = value;
        }
        if let Some(value) = overrides.reduce_output_group_balance_divisor {
            ratios.reduce_output_group_balance_divisor = value;
        }
        if let Some(value) = overrides.reduce_fan_in_divisor {
            ratios.reduce_fan_in_divisor = value;
        }
        if let Some(value) = overrides.output_escalation_multiplier {
            ratios.output_escalation_multiplier = value;
        }
        if let Some(value) = overrides.tokens_per_byte_numerator {
            ratios.tokens_per_byte_numerator = value;
        }
        if let Some(value) = overrides.tokens_per_byte_denominator {
            ratios.tokens_per_byte_denominator = value;
        }
        Ok(ratios)
    }
}

impl ProviderTokenBudgetRatios {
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
                "les ratios de tokens et le ratio de tokenisation doivent être strictement positifs ; le multiplicateur d'escalade doit être supérieur à 1".to_owned(),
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

/// Budgets dérivés exclusivement des capacités, garde-fous d'utilisation et ratios du profil actif.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderTokenBudgets {
    pub single_shot_input_tokens: u32,
    pub single_shot_output_tokens: u32,
    pub single_shot_output_retry_cap: u32,
    pub map_input_tokens: u32,
    pub map_output_tokens: u32,
    pub reduce_input_tokens: u32,
    pub reduce_output_tokens: u32,
    pub max_supported_output_tokens: u32,
    pub map_output_retry_cap: u32,
    pub reduce_output_retry_cap: u32,
    /// Fan-in initial théorique Reduce, toujours supérieur ou égal à deux.
    pub reduce_max_children: u32,
    pub output_escalation_multiplier: u32,
}

pub(crate) fn percent_of(value: u32, percent: u8) -> u32 {
    (u64::from(value) * u64::from(percent) / 100) as u32
}
