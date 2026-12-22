//! Contrats génériques d'échange avec un fournisseur LLM.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::ModelOutcomeIssue;
use crate::RetryStats;

const MAX_MODEL_ID_CHARS: usize = 256;
pub(crate) const MAX_STRUCTURED_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const MAX_RAW_PROVIDER_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

/// Capacités techniques actives du fournisseur. Pour un adaptateur direct,
/// `json_schema` indique que le profil utilise le mode JSON Schema natif. Pour un
/// routeur multi-profils, il indique que toutes les routes peuvent le garantir.
/// Cette compatibilité doit être déclarée par profil, elle n'est pas découverte
/// automatiquement auprès des serveurs distants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderCapabilities {
    pub structured_json: bool,
    pub json_schema: bool,
    pub streaming: bool,
    pub max_context_tokens: Option<u32>,
}

/// Requête de génération sans secret ni configuration de transport.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructuredRequest {
    pub model: String,
    pub prompt_version: String,
    pub system_prompt: String,
    pub user_prompt: String,
    pub response_schema: Value,
    pub temperature: f32,
    pub max_output_tokens: u32,
}

impl StructuredRequest {
    /// Vérifie les bornes communes avant tout appel fournisseur.
    pub fn validate(&self) -> Result<(), LlmError> {
        if self.model.trim().is_empty() || self.model.chars().count() > MAX_MODEL_ID_CHARS {
            return Err(LlmError::InvalidRequest(
                "identifiant de modèle vide ou trop long".to_owned(),
            ));
        }
        if self.prompt_version.trim().is_empty() {
            return Err(LlmError::InvalidRequest("version de prompt vide".to_owned()));
        }
        if self.system_prompt.trim().is_empty() || self.user_prompt.trim().is_empty() {
            return Err(LlmError::InvalidRequest("prompt vide".to_owned()));
        }
        if !self.temperature.is_finite() || !(0.0..=2.0).contains(&self.temperature) {
            return Err(LlmError::InvalidRequest(
                "temperature doit être comprise entre 0 et 2".to_owned(),
            ));
        }
        if self.max_output_tokens == 0 {
            return Err(LlmError::InvalidRequest(
                "max_output_tokens doit être strictement positif".to_owned(),
            ));
        }
        if !self.response_schema.is_object() {
            return Err(LlmError::InvalidRequest(
                "le schéma de réponse doit être un objet JSON".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Usage de jetons lorsqu'un fournisseur expose ces compteurs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
}

/// Réponse fournisseur conservée avant validation métier.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructuredResponse {
    pub provider_id: String,
    /// Identifiant du profil local réellement utilisé ; absent dans les anciens artefacts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_profile_id: Option<String>,
    pub model: String,
    /// Texte JSON renvoyé par le modèle, même si son contenu est invalide.
    pub output_text: String,
    /// Corps brut du transport, si l'adaptateur peut le conserver.
    pub raw_response: Option<String>,
    pub usage: Option<TokenUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<String>,
}

impl StructuredResponse {
    /// Vérifie l'identité fournisseur/modèle et les limites avant validation JSON.
    pub fn validate_for(
        &self,
        expected_provider: &str,
        expected_model: &str,
    ) -> Result<(), LlmError> {
        if self.provider_id != expected_provider || self.model != expected_model {
            return Err(LlmError::InvalidResponse(
                "l'identité du fournisseur ou du modèle ne correspond pas à la requête".to_owned(),
            ));
        }
        let output_limit_reached = self.finish_reason.as_deref().is_some_and(|reason| {
            matches!(
                reason.trim().to_ascii_lowercase().as_str(),
                "max_tokens" | "maxtokens" | "max_output_tokens" | "length"
            )
        });
        if (self.output_text.trim().is_empty() && !output_limit_reached)
            || self.output_text.len() > MAX_STRUCTURED_RESPONSE_BYTES
        {
            return Err(LlmError::InvalidResponse(format!(
                "sortie vide ou supérieure à la limite de {MAX_STRUCTURED_RESPONSE_BYTES} octets"
            )));
        }
        if self.raw_response.as_ref().is_some_and(|raw| raw.len() > MAX_RAW_PROVIDER_RESPONSE_BYTES)
        {
            return Err(LlmError::InvalidResponse(format!(
                "réponse brute supérieure à la limite de {MAX_RAW_PROVIDER_RESPONSE_BYTES} octets"
            )));
        }
        Ok(())
    }

    /// Vérifie également le profil local lorsqu'il est présent dans la réponse.
    pub fn validate_for_profile(
        &self,
        expected_provider: &str,
        expected_profile_id: &str,
        expected_model: &str,
    ) -> Result<(), LlmError> {
        self.validate_for(expected_provider, expected_model)?;
        if self
            .provider_profile_id
            .as_deref()
            .is_some_and(|profile_id| profile_id != expected_profile_id)
        {
            return Err(LlmError::InvalidResponse(
                "le profil fournisseur de la réponse ne correspond pas à la route sélectionnée"
                    .to_owned(),
            ));
        }
        Ok(())
    }
}

/// Port synchrone commun aux adaptateurs LLM.
///
/// Les implémentations réseau doivent appliquer leurs propres timeouts et plafonds
/// de réponse. Elles doivent redacter les secrets des erreurs et journaux.
pub trait LlmProvider: Send + Sync {
    /// Identifiant stable, par exemple `ollama` ou `openai_compatible`.
    fn id(&self) -> &'static str;

    /// Capacités déclarées par l'adaptateur sélectionné.
    fn capabilities(&self) -> ProviderCapabilities;

    /// Mode exact utilisé par la route primaire pour la requête initiale. Un
    /// fournisseur multi-routes comme le fallback expose le mode de sa route
    /// primaire ; ses routes secondaires sont validées individuellement à leur
    /// construction. `None` est la valeur de compatibilité pour les implémentations
    /// personnalisées historiques qui ne déclarent pas ce détail.
    fn structured_output_mode(&self) -> Option<crate::ProviderStructuredOutputMode> {
        None
    }

    /// Exécute une génération structurée sans modifier ni persister la requête.
    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError>;

    /// Variante qui transmet la télémétrie (attentes, retries, tentatives HTTP) à
    /// un observateur. Les décorateurs (quotas, retry, fallback) la surchargent
    /// et la propagent ; un adaptateur direct peut garder l'implémentation par défaut.
    fn generate_structured_observed(
        &self,
        request: &StructuredRequest,
        _observer: &dyn AiCallObserver,
    ) -> Result<StructuredResponse, LlmError> {
        self.generate_structured(request)
    }

    /// Valide l'identité de la réponse. Les routeurs multi-profils peuvent
    /// accepter un modèle secondaire après l'avoir vérifié sur sa route exacte.
    fn validate_response(
        &self,
        response: &StructuredResponse,
        requested_model: &str,
    ) -> Result<(), LlmError> {
        response.validate_for(self.id(), requested_model)
    }

    /// Indique que ce fournisseur applique déjà sa politique de retry par route.
    fn manages_retry_policy(&self) -> bool {
        false
    }

    /// Statistiques agrégées des tentatives et bascules exécutées par ce fournisseur.
    fn retry_stats(&self) -> RetryStats {
        RetryStats::default()
    }

    /// Profils qui ont effectivement répondu pendant la durée de vie du routeur.
    fn provider_profiles_used(&self) -> Vec<String> {
        Vec::new()
    }

    /// Signature déterministe de la configuration de routage, sans secret.
    /// Elle est destinée à comparer la chaîne fournisseur lors d'une reprise.
    fn routing_signature(&self) -> Option<String> {
        None
    }
}

/// Début du message d'une réponse coupée par la limite de sortie.
pub(crate) const TRUNCATED_RESPONSE_PREFIX: &str = "réponse tronquée par le fournisseur";

/// Début du message d'une réponse bloquée (filtre de sécurité ou refus du modèle).
pub(crate) const BLOCKED_RESPONSE_PREFIX: &str = "réponse bloquée par le fournisseur";

/// Début du message d'une réponse que l'adaptateur ne sait pas lire (corps non
/// JSON, contenu absent). Les erreurs de validation du contenu n'en font pas partie.
pub(crate) const UNREADABLE_RESPONSE_PREFIX: &str = "réponse illisible du fournisseur";

/// Nature d'un échec fournisseur, assez fine pour proposer une correction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmFailureKind {
    /// Profil en pause après des échecs (cooldown) : `nemo ai cooldowns clear` la lève.
    CoolingDown {
        retry_after_ms: u64,
    },
    /// Limite locale du profil (RPM, TPM, quota journalier, concurrence) dont
    /// l'attente dépasse le maximum configuré ; ce n'est pas un cooldown.
    /// `retry_after_ms` est `None` pour la concurrence, dont la durée est inconnue.
    QuotaWait {
        quota: &'static str,
        retry_after_ms: Option<u64>,
    },
    /// Quota ou débit atteint chez le fournisseur (HTTP 429).
    RateLimited {
        retry_after_ms: Option<u64>,
    },
    /// Fournisseur indisponible ou en erreur interne (HTTP 500, 502, 503, 504, 529).
    Unavailable,
    /// Aucune réponse dans le délai imparti.
    Timeout,
    /// Requête refusée (HTTP 400) ; `context_too_large` si le fournisseur cite la taille.
    RequestRejected {
        context_too_large: bool,
    },
    /// Réponse coupée par la limite de sortie.
    OutputTruncated,
    /// Clé refusée par le fournisseur (HTTP 401 ou 403).
    CredentialRejected,
    /// Modèle ou adresse introuvable chez le fournisseur (HTTP 404).
    ModelNotFound,
    /// Réponse bloquée par le fournisseur (filtre de sécurité ou refus du modèle).
    Blocked,
    /// Réponse que Nemo ne sait pas lire (corps non JSON, contenu absent).
    InvalidResponse,
    /// Connexion au fournisseur impossible ou interrompue.
    Transport,
    Other,
}

/// Échec d'un profil dans une chaîne de repli.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileFailure {
    pub profile_id: String,
    pub kind: LlmFailureKind,
}

/// Erreurs distinguant contrat, transport et réponse du modèle.
#[derive(Debug, Error)]
pub enum LlmError {
    #[error("requête LLM invalide : {0}")]
    InvalidRequest(String),
    #[error("capacité non prise en charge par le fournisseur : {0}")]
    Unsupported(String),
    #[error("échec du transport LLM : {0}")]
    Transport(String),
    #[error("délai d'attente du fournisseur LLM dépassé")]
    Timeout,
    #[error("le fournisseur LLM a refusé la requête : {0}")]
    Provider(String),
    #[error("registre local de l'IA indisponible : {0}")]
    LocalRegistry(String),
    #[error("HTTP {status} — {message}")]
    ProviderHttpStatus { status: u16, retry_after: Option<Duration>, message: String },
    #[error("réponse du fournisseur invalide : {0}")]
    InvalidResponse(String),
    #[error("échec de tous les profils fournisseur admissibles : {summary}")]
    ProviderFallbackExhausted {
        summary: String,
        /// Profils écartés faute d'identifiant local : l'interface peut proposer
        /// de le configurer sans analyser le résumé.
        missing_credential_profiles: Vec<String>,
        /// Cause de l'échec de chaque profil essayé, pour que l'interface
        /// propose la bonne correction sans analyser le résumé.
        failures: Vec<ProfileFailure>,
    },
    #[error(
        "profil fournisseur `{profile_id}` en cooldown (réessayer dans environ {retry_after_ms} ms)"
    )]
    ProviderCoolingDown { profile_id: String, retry_after_ms: u64 },
    #[error("quota fournisseur {quota} insuffisant : {requested} requis, limite {limit}")]
    ProviderQuotaExceeded { quota: &'static str, requested: u64, limit: u64 },
    #[error("résultat métier invalide : {0}")]
    InvalidResult(String),
    #[error("issue métier signalée par le modèle : {0}")]
    ModelOutcomeIssue(ModelOutcomeIssue),
    #[error(
        "limite locale {quota} du profil `{profile_id}` : attente estimée de {retry_after_ms} ms supérieure au maximum configuré"
    )]
    ProviderQuotaWaitExceeded { profile_id: String, quota: &'static str, retry_after_ms: u64 },
    #[error("appel fournisseur annulé")]
    Cancelled,
    /// Le profil exige un identifiant qui n'a pas été fourni à l'adaptateur.
    #[error("identifiant absent ou illisible pour le profil fournisseur `{profile_id}`")]
    MissingCredential { profile_id: String },
}

impl LlmError {
    /// Réponse HTTP que l'adaptateur n'a pas pu lire.
    pub(crate) fn unreadable_response(detail: impl std::fmt::Display) -> Self {
        Self::InvalidResponse(format!("{UNREADABLE_RESPONSE_PREFIX} : {detail}"))
    }

    /// Indique uniquement les défaillances reconnues comme transitoires.
    #[must_use]
    pub const fn is_retryable(&self) -> bool {
        match self {
            Self::Timeout | Self::Transport(_) => true,
            Self::ProviderHttpStatus { status, .. } => {
                matches!(*status, 408 | 425 | 429 | 500 | 502 | 503 | 504 | 529)
            }
            Self::InvalidRequest(_)
            | Self::Unsupported(_)
            | Self::Provider(_)
            | Self::LocalRegistry(_)
            | Self::ProviderFallbackExhausted { .. }
            | Self::ProviderCoolingDown { .. }
            | Self::ProviderQuotaExceeded { .. }
            | Self::InvalidResponse(_)
            | Self::InvalidResult(_)
            | Self::ModelOutcomeIssue(_)
            | Self::ProviderQuotaWaitExceeded { .. }
            | Self::MissingCredential { .. }
            | Self::Cancelled => false,
        }
    }

    /// Nature de l'échec et profil concerné s'il est connu. Pour une chaîne de
    /// repli épuisée, c'est la première cause reconnue.
    #[must_use]
    pub fn failure_kind(&self) -> (Option<&str>, LlmFailureKind) {
        let millis = |duration: Duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
        match self {
            Self::ProviderCoolingDown { profile_id, retry_after_ms }
            | Self::ProviderQuotaWaitExceeded { profile_id, retry_after_ms, quota: "cooldown" } => {
                (Some(profile_id), LlmFailureKind::CoolingDown { retry_after_ms: *retry_after_ms })
            }
            Self::ProviderQuotaWaitExceeded { profile_id, quota, retry_after_ms } => (
                Some(profile_id),
                LlmFailureKind::QuotaWait {
                    quota,
                    retry_after_ms: (*quota != "concurrency").then_some(*retry_after_ms),
                },
            ),
            Self::ProviderQuotaExceeded { .. } => {
                (None, LlmFailureKind::RateLimited { retry_after_ms: None })
            }
            Self::ProviderHttpStatus { status: 429, retry_after, .. } => {
                (None, LlmFailureKind::RateLimited { retry_after_ms: retry_after.map(millis) })
            }
            Self::ProviderHttpStatus { status: 500 | 502 | 503 | 504 | 529, .. } => {
                (None, LlmFailureKind::Unavailable)
            }
            Self::ProviderHttpStatus { status: 400, message, .. } => (
                None,
                LlmFailureKind::RequestRejected {
                    context_too_large: message.contains("context_length_exceeded"),
                },
            ),
            Self::ProviderHttpStatus { status: 401 | 403, .. } => {
                (None, LlmFailureKind::CredentialRejected)
            }
            Self::ProviderHttpStatus { status: 404, .. } => (None, LlmFailureKind::ModelNotFound),
            Self::Timeout => (None, LlmFailureKind::Timeout),
            Self::Transport(_) => (None, LlmFailureKind::Transport),
            Self::InvalidResponse(message) if message.starts_with(TRUNCATED_RESPONSE_PREFIX) => {
                (None, LlmFailureKind::OutputTruncated)
            }
            Self::InvalidResponse(message) if message.starts_with(BLOCKED_RESPONSE_PREFIX) => {
                (None, LlmFailureKind::Blocked)
            }
            Self::InvalidResponse(message) if message.starts_with(UNREADABLE_RESPONSE_PREFIX) => {
                (None, LlmFailureKind::InvalidResponse)
            }
            Self::ProviderFallbackExhausted { failures, .. } => failures
                .iter()
                .find(|failure| failure.kind != LlmFailureKind::Other)
                .map_or((None, LlmFailureKind::Other), |failure| {
                    (Some(failure.profile_id.as_str()), failure.kind)
                }),
            _ => (None, LlmFailureKind::Other),
        }
    }

    /// Délai demandé par le serveur lorsqu'un header Retry-After a été reconnu.
    #[must_use]
    pub const fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::ProviderHttpStatus { retry_after, .. } => *retry_after,
            _ => None,
        }
    }

    /// Erreurs pour lesquelles une autre configuration indépendante peut être essayée.
    #[must_use]
    pub const fn is_fallback_eligible(&self) -> bool {
        match self {
            Self::Timeout
            | Self::Transport(_)
            | Self::ProviderCoolingDown { .. }
            | Self::ProviderQuotaExceeded { .. }
            | Self::ProviderQuotaWaitExceeded { .. }
            // Un profil sans identifiant n'empêche pas d'essayer une route indépendante.
            | Self::MissingCredential { .. } => true,
            Self::ProviderHttpStatus { status, .. } => {
                matches!(*status, 401 | 403 | 408 | 425 | 429 | 500 | 502 | 503 | 504 | 529)
            }
            Self::InvalidRequest(_)
            | Self::Unsupported(_)
            | Self::Provider(_)
            | Self::LocalRegistry(_)
            | Self::ProviderFallbackExhausted { .. }
            | Self::InvalidResponse(_)
            | Self::InvalidResult(_)
            | Self::ModelOutcomeIssue(_)
            | Self::Cancelled => false,
        }
    }

    /// Résumé sans corps HTTP ni secret utilisable dans le journal de failover.
    #[must_use]
    pub fn safe_failure_code(&self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::Transport(_) => "transport",
            Self::ProviderHttpStatus { status: 401, .. } => "HTTP 401",
            Self::ProviderHttpStatus { status: 403, .. } => "HTTP 403",
            Self::ProviderHttpStatus { status: 408, .. } => "HTTP 408",
            Self::ProviderHttpStatus { status: 425, .. } => "HTTP 425",
            Self::ProviderHttpStatus { status: 429, .. } => "HTTP 429",
            Self::ProviderHttpStatus { status: 500, .. } => "HTTP 500",
            Self::ProviderHttpStatus { status: 502, .. } => "HTTP 502",
            Self::ProviderHttpStatus { status: 503, .. } => "HTTP 503",
            Self::ProviderHttpStatus { status: 504, .. } => "HTTP 504",
            Self::ProviderHttpStatus { status: 529, .. } => "HTTP 529",
            Self::ProviderHttpStatus { .. } => "HTTP non admissible",
            Self::InvalidRequest(_) => "requête invalide",
            Self::Unsupported(_) => "capacité non prise en charge",
            Self::Provider(_) => "erreur fournisseur non classée",
            Self::LocalRegistry(_) => "registre local indisponible",
            Self::ProviderFallbackExhausted { .. } => "chaîne fallback épuisée",
            Self::ProviderCoolingDown { .. } => "cooldown actif",
            Self::ProviderQuotaExceeded { quota, .. } => match *quota {
                "RPM" => "quota RPM atteint",
                "TPM" => "quota TPM atteint",
                "RPD" => "quota journalier de requêtes atteint",
                "TPD" => "quota journalier de tokens atteint",
                _ => "quota atteint",
            },
            Self::ProviderQuotaWaitExceeded { .. } => "attente de quota trop longue",
            Self::Cancelled => "annulé",
            Self::MissingCredential { .. } => "identifiant absent ou illisible",
            Self::InvalidResponse(_) => "réponse invalide",
            Self::InvalidResult(_) => "résultat métier invalide",
            Self::ModelOutcomeIssue(_) => "issue métier du modèle",
        }
    }

    #[must_use]
    pub const fn is_model_outcome_issue(&self) -> bool {
        matches!(self, Self::ModelOutcomeIssue(_))
    }
}

/// Limite locale à l'origine d'une attente.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaKind {
    RequestsPerMinute,
    TokensPerMinute,
    RequestsPerDay,
    TokensPerDay,
    Concurrency,
    Cooldown,
}

impl QuotaKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RequestsPerMinute => "rpm",
            Self::TokensPerMinute => "tpm",
            Self::RequestsPerDay => "requests_per_day",
            Self::TokensPerDay => "tokens_per_day",
            Self::Concurrency => "concurrency",
            Self::Cooldown => "cooldown",
        }
    }
}

/// Attente effective imposée par une limite locale avant un appel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaWaitNotice {
    pub profile_id: String,
    pub quota: QuotaKind,
    /// Durée estimée de l'attente ; `None` lorsqu'elle est inconnue (attente
    /// d'une place de concurrence libérée par un autre appel).
    pub wait: Option<Duration>,
}

/// Nouvelle tentative programmée après un échec transitoire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryNotice {
    pub model: String,
    /// Numéro de la tentative qui vient d'échouer (à partir de 1).
    pub failed_attempt: u32,
    pub delay: Duration,
    pub failure_code: &'static str,
}

/// Bascule vers la route suivante d'une chaîne fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FallbackNotice {
    pub from_profile_id: String,
    pub to_profile_id: String,
    /// Modèle de la route suivante.
    pub to_model: String,
    pub failure_code: &'static str,
    /// Durée pendant laquelle le profil abandonné reste écarté (cooldown ou
    /// attente de quota), si elle est connue.
    pub paused_for_ms: Option<u64>,
}

/// Mesure d'une tentative HTTP réellement envoyée à un fournisseur.
#[derive(Debug, Clone, PartialEq)]
pub struct AttemptReport {
    pub profile_id: String,
    pub provider_kind: &'static str,
    pub model: String,
    /// Entrée estimée localement (hors réserve de sortie).
    pub estimated_input_tokens: u64,
    /// Sortie maximale demandée, réservée auprès des quotas.
    pub reserved_output_tokens: u64,
    pub usage: Option<TokenUsage>,
    pub duration: Duration,
    /// Temps passé à attendre les quotas locaux avant cette tentative.
    pub quota_wait: Duration,
    /// `None` en cas de succès HTTP, sinon un code stable sans secret.
    pub failure_code: Option<&'static str>,
    pub finish_reason: Option<String>,
}

/// Observateur de la télémétrie d'un appel, propagé à travers les décorateurs.
/// Toutes les méthodes sont optionnelles et ne doivent pas bloquer.
pub trait AiCallObserver: Send + Sync {
    /// Interrompt les attentes (quota, retry) lorsque l'appelant a annulé.
    fn is_cancelled(&self) -> bool {
        false
    }
    fn quota_wait(&self, _notice: &QuotaWaitNotice) {}
    fn retry_scheduled(&self, _notice: &RetryNotice) {}
    fn fallback_switched(&self, _notice: &FallbackNotice) {}
    fn attempt_finished(&self, _report: &AttemptReport) {}
}

/// Observateur sans effet.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopCallObserver;

impl AiCallObserver for NoopCallObserver {}
