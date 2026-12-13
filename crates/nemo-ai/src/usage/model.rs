//! Types du catalogue de consommation : événements, requêtes et agrégats.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiUsageRecordKind {
    /// Tentative HTTP mesurée par la couche runtime.
    #[default]
    HttpAttempt,
    /// Appel mesuré au niveau du moteur faute de télémétrie par tentative.
    LogicalCall,
}

impl AiUsageRecordKind {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::HttpAttempt => "http_attempt",
            Self::LogicalCall => "logical_call",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiUsageEvent {
    pub occurred_at: DateTime<Utc>,
    pub operation_id: Option<String>,
    pub operation_type: String,
    pub capability: String,
    pub provider_profile_id: String,
    pub provider_kind: String,
    pub model: String,
    pub status: String,
    pub estimated_input_tokens: u64,
    pub reported_input_tokens: Option<u64>,
    pub reported_output_tokens: Option<u64>,
    pub reported_total_tokens: Option<u64>,
    pub duration_ms: u64,
    pub retry_count: u64,
    #[serde(default)]
    pub record_kind: AiUsageRecordKind,
    #[serde(default)]
    pub stage: Option<String>,
    #[serde(default)]
    pub unit_id: Option<String>,
    /// Rang de la tentative HTTP au sein de l'appel logique (à partir de 1).
    #[serde(default)]
    pub attempt_number: Option<u32>,
    /// Code stable sans secret en cas d'échec.
    #[serde(default)]
    pub failure_code: Option<String>,
    #[serde(default)]
    pub quota_wait_ms: u64,
    #[serde(default)]
    pub finish_reason: Option<String>,
    /// Coût calculé avec la tarification configurée, si elle existe.
    #[serde(default)]
    pub cost: Option<f64>,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default)]
    pub pricing_version: Option<String>,
    /// Sortie maximale réservée pour une tentative HTTP (absente des appels logiques).
    #[serde(default)]
    pub reserved_output_tokens: Option<u64>,
    /// Taille de l'audio envoyé (transcription), en octets.
    #[serde(default)]
    pub input_audio_bytes: Option<u64>,
    /// Durée de l'audio envoyé (transcription), si l'appelant la connaît.
    #[serde(default)]
    pub input_audio_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AiUsageSummary {
    pub request_count: u64,
    pub succeeded_count: u64,
    pub failed_count: u64,
    pub estimated_input_tokens: u64,
    pub reported_input_tokens: u64,
    pub reported_output_tokens: u64,
    pub reported_total_tokens: u64,
    pub duration_ms: u64,
    #[serde(default)]
    pub quota_wait_ms: u64,
    /// Coûts connus, par devise. Les tentatives sans tarification n'y figurent pas.
    #[serde(default)]
    pub cost_by_currency: BTreeMap<String, f64>,
    /// Nombre de tentatives dont le coût est inconnu (aucune tarification configurée).
    #[serde(default)]
    pub uncosted_count: u64,
    /// Tentatives HTTP au-delà de la première d'un appel (retry ou fallback).
    #[serde(default)]
    pub repeated_attempt_count: u64,
    /// Sortie maximale réservée par les tentatives HTTP.
    #[serde(default)]
    pub reserved_output_tokens: u64,
    /// Octets d'audio envoyés par les tentatives de transcription.
    #[serde(default)]
    pub input_audio_bytes: u64,
    /// Durée d'audio envoyée par les tentatives de transcription (lorsqu'elle est connue).
    #[serde(default)]
    pub input_audio_ms: u64,
}

/// Filtres de consultation ; `None` signifie « tous ».
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AiUsageQuery {
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    pub provider_profile_id: Option<String>,
    pub model: Option<String>,
    pub capability: Option<String>,
    pub operation_type: Option<String>,
    /// Une opération précise (toutes ses exécutions et reprises).
    pub operation_id: Option<String>,
    /// Type de fournisseur (`gemini`, `openai`…), tous profils confondus.
    pub provider_kind: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiUsageGrouping {
    ProviderProfile,
    /// Type de fournisseur (`gemini`, `openai`…).
    ProviderKind,
    Model,
    Capability,
    OperationType,
    /// Jour UTC (`AAAA-MM-JJ`).
    Day,
}

impl AiUsageGrouping {
    pub(super) const fn column(self) -> &'static str {
        match self {
            Self::ProviderProfile => "provider_profile_id",
            Self::ProviderKind => "provider_kind",
            Self::Model => "model",
            Self::Capability => "capability",
            Self::OperationType => "operation_type",
            Self::Day => "substr(occurred_at, 1, 10)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiUsageAggregate {
    pub key: String,
    pub summary: AiUsageSummary,
}
