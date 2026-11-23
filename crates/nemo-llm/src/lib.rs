//! Contrats indépendants des fournisseurs LLM et validation des digests.
//!
//! Les adaptateurs réseau et les secrets sont volontairement séparés de ces types.
//! Un fournisseur ne reçoit que les paramètres de génération explicites et ne doit
//! jamais sérialiser ses identifiants dans un `StructuredRequest` ou une réponse.
#![forbid(unsafe_code)]

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use serde::{Deserialize, Serialize};

pub mod adapters;
pub mod adaptive;
mod digest_fragment;
mod fallback;
pub mod providers;
mod question_generation;
mod retry;
mod runtime;
pub use adapters::ProviderAdapter;
pub use adaptive::{
    AdaptiveUsageRecord, BudgetEngine, CanonicalPrompt, LocalTokenizer, PercentileStats,
    PromptComponentAccounting, TokenCount, TokenPrecision, UsableBudgets,
    account_structured_request, estimate_utf8, percentile_stats,
};
pub use digest_fragment::{
    DIGEST_FRAGMENT_ARTIFACT_SCHEMA_VERSION, DIGEST_FRAGMENT_LEGACY_PROMPT_VERSION,
    DIGEST_FRAGMENT_PROMPT_VERSION, DIGEST_FRAGMENT_SCHEMA_VERSION, DigestFragment,
    DigestFragmentArtifact, DigestFragmentEvidence, DigestFragmentItem,
    DigestFragmentProcessingMetadata, digest_fragment_artifact_schema, digest_fragment_schema,
    supports_digest_fragment_prompt_version,
};
pub use fallback::{FallbackProvider, ProviderRoute};
pub use providers::{
    CredentialKeyringStatus, CredentialResolver, CredentialSource, DefaultSource, DefaultsRegistry,
    EnvironmentCredentialResolver, KeyringCredentialResolver, ProviderConfigError,
    ProviderContextAccounting, ProviderCredentialInspection, ProviderDigestBudgetRatios,
    ProviderDigestTokenBudgets, ProviderKind, ProviderModelContract, ProviderMultimodalAccounting,
    ProviderOutputEstimation, ProviderProfile, ProviderProtocol, ProviderRegistry,
    ProviderRequestAccounting, ProviderRuntimeConfig, ProviderTokenCountingScope,
    ProviderTokenizerBackend, ProviderTokenizerConfig, ResolvedDefault, delete_provider_credential,
    inspect_provider_credential, store_provider_credential,
};
pub use question_generation::{
    MAX_SUPPORTED_QUESTION_DRAFTS, QuestionDraftBatch, QuestionDraftOption, QuestionDraftProposal,
    question_draft_generation_prompt, question_draft_generation_schema,
};
pub use retry::{RetryPolicy, RetrySleeper, RetryStats, RetryingProvider};
pub use runtime::{ManagedProvider, ProviderRuntimeManager, QuotaManagedProvider};
use serde_json::Value;
use thiserror::Error;

/// Version du schéma de digest et du contrat de validation.
pub const DIGEST_SCHEMA_VERSION: u32 = 2;
/// Versions de digest encore lisibles ; v1 reste supportée pour les runs historiques.
pub const LEGACY_DIGEST_SCHEMA_VERSION: u32 = 1;

/// Indique si Nemo sait lire une version de digest persistée.
#[must_use]
pub const fn supports_digest_schema_version(version: u32) -> bool {
    matches!(version, LEGACY_DIGEST_SCHEMA_VERSION | DIGEST_SCHEMA_VERSION)
}
/// Version du contrat des suggestions de topics.
pub const TOPIC_SUGGESTION_SCHEMA_VERSION: u32 = 1;
/// Version immuable du prompt de suggestion de topics.
pub const TOPIC_SUGGESTION_PROMPT_VERSION: &str = "topic-assistant-v1";
/// Version du contrat des questions générées depuis un digest.
pub const QUESTION_DRAFT_GENERATION_SCHEMA_VERSION: u32 = 1;
/// Version immuable du prompt de génération des questions.
pub const QUESTION_DRAFT_GENERATION_PROMPT_VERSION: &str = "question-drafts-v2";
/// Version immuable du prompt système livré avec ce crate.
pub const DIGEST_PROMPT_VERSION: &str = "digest-v3";
const MAX_MODEL_ID_CHARS: usize = 256;
const MAX_DIGEST_ITEMS: usize = 500;
const MAX_ITEM_ID_CHARS: usize = 128;
const MAX_ITEM_CONTENT_CHARS: usize = 20_000;
const MAX_TOPIC_IDS: usize = 32;
const MAX_EVIDENCE_PER_ITEM: usize = 32;
const MAX_EVIDENCE_QUOTE_CHARS: usize = 4_000;
const MAX_DIGEST_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const MAX_RAW_PROVIDER_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_TOPIC_SUGGESTIONS: usize = 100;
const MAX_TOPIC_SUGGESTION_REASON_CHARS: usize = 1_000;
const MAX_TOPIC_SUGGESTION_LABEL_CHARS: usize = 120;
const MAX_TOPIC_SUGGESTION_EVIDENCE: usize = 16;

/// Schéma JSON versionné utilisé pour les requêtes à sortie contrainte.
pub fn digest_schema() -> Result<Value, LlmError> {
    serde_json::from_str(include_str!("../../../schemas/digest.schema.json")).map_err(|error| {
        LlmError::InvalidResponse(format!("schéma digest embarqué invalide : {error}"))
    })
}

/// Schéma JSON versionné des propositions de rattachement aux topics.
pub fn topic_suggestion_schema() -> Result<Value, LlmError> {
    serde_json::from_str(include_str!("../../../schemas/topic-suggestions.schema.json")).map_err(
        |error| {
            LlmError::InvalidResponse(format!(
                "schéma de suggestions topics embarqué invalide : {error}"
            ))
        },
    )
}

/// Prompt système versionné embarqué dans le binaire.
#[must_use]
pub const fn digest_system_prompt() -> &'static str {
    include_str!("../../../prompts/digest-v3.md")
}

/// Prompt système versionné pour les propositions de topics.
#[must_use]
pub const fn topic_suggestion_system_prompt() -> &'static str {
    include_str!("../../../prompts/topic-assistant-v1.md")
}

/// Capacités réellement annoncées par un adaptateur, pas supposées par Nemo.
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
        if self.output_text.trim().is_empty() || self.output_text.len() > MAX_DIGEST_RESPONSE_BYTES
        {
            return Err(LlmError::InvalidResponse(format!(
                "sortie vide ou supérieure à la limite de {MAX_DIGEST_RESPONSE_BYTES} octets"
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

    /// Exécute une génération structurée sans modifier ni persister la requête.
    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError>;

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
    #[error("HTTP {status} — {message}")]
    ProviderHttpStatus { status: u16, retry_after: Option<Duration>, message: String },
    #[error("réponse du fournisseur invalide : {0}")]
    InvalidResponse(String),
    #[error("échec de tous les profils fournisseur admissibles : {summary}")]
    ProviderFallbackExhausted { summary: String },
    #[error(
        "profil fournisseur `{profile_id}` en cooldown (réessayer dans environ {retry_after_ms} ms)"
    )]
    ProviderCoolingDown { profile_id: String, retry_after_ms: u64 },
    #[error("quota fournisseur {quota} insuffisant : {requested} requis, limite {limit}")]
    ProviderQuotaExceeded { quota: &'static str, requested: u64, limit: u64 },
    #[error("digest invalide : {0}")]
    InvalidDigest(String),
}

impl LlmError {
    /// Indique uniquement les défaillances reconnues comme transitoires.
    #[must_use]
    pub const fn is_retryable(&self) -> bool {
        match self {
            Self::Timeout | Self::Transport(_) => true,
            Self::ProviderHttpStatus { status, .. } => {
                matches!(*status, 408 | 425 | 429 | 500 | 502 | 503 | 504)
            }
            Self::InvalidRequest(_)
            | Self::Unsupported(_)
            | Self::Provider(_)
            | Self::ProviderFallbackExhausted { .. }
            | Self::ProviderCoolingDown { .. }
            | Self::ProviderQuotaExceeded { .. }
            | Self::InvalidResponse(_)
            | Self::InvalidDigest(_) => false,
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
            | Self::ProviderQuotaExceeded { .. } => true,
            Self::ProviderHttpStatus { status, .. } => {
                matches!(*status, 401 | 403 | 408 | 425 | 429 | 500 | 502 | 503 | 504)
            }
            Self::InvalidRequest(_)
            | Self::Unsupported(_)
            | Self::Provider(_)
            | Self::ProviderFallbackExhausted { .. }
            | Self::InvalidResponse(_)
            | Self::InvalidDigest(_) => false,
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
            Self::ProviderHttpStatus { .. } => "HTTP non admissible",
            Self::InvalidRequest(_) => "requête invalide",
            Self::Unsupported(_) => "capacité non prise en charge",
            Self::Provider(_) => "erreur fournisseur non classée",
            Self::ProviderFallbackExhausted { .. } => "chaîne fallback épuisée",
            Self::ProviderCoolingDown { .. } => "cooldown actif",
            Self::ProviderQuotaExceeded { quota, .. } if *quota == "RPM" => "quota RPM atteint",
            Self::ProviderQuotaExceeded { .. } => "quota TPM atteint",
            Self::InvalidResponse(_) => "réponse invalide",
            Self::InvalidDigest(_) => "digest invalide",
        }
    }
}

/// Types de contenu prévus par le contrat Nemo Digest v2.
/// Les valeurs historiques de v1 restent désérialisables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestItemKind {
    CourseOutline,
    Section,
    Summary,
    Definition,
    Formula,
    Example,
    Exercise,
    ProfessorEmphasis,
    Uncertainty,
    GlossaryEntry,
    FlashcardDraft,
    QuestionDraft,
    EssentialPoint,
    ComprehensionQuestion,
    Application,
    KeyCommand,
    Comparison,
    ExamGuidance,
    RevisionChecklist,
}

/// Finalité pédagogique d'un élément du digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestPurpose {
    Memorize,
    Understand,
    Apply,
    Revise,
    PrepareExam,
}

/// Importance pédagogique, distincte du niveau de détail à l'export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestImportance {
    Essential,
    Important,
    Supplementary,
}

/// Reformulations facultatives d'un contenu canonique.
/// Elles ne remplacent jamais `DigestItem::content` et doivent rester fidèles aux preuves.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestItemPresentation {
    #[serde(default)]
    pub compact: Option<String>,
    #[serde(default)]
    pub detailed: Option<String>,
}

/// Un élément généré reste obligatoirement en attente de revue humaine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestReviewState {
    NeedsReview,
    Unsupported,
}

/// Intervalle réel couvert par un extrait de transcription.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DigestTimeRange {
    pub start_ms: u64,
    pub end_ms: u64,
}

/// Bornes de provenance réellement disponibles dans le paquet préparé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestEvidenceSource {
    pub resource_id: String,
    pub session_id: Option<String>,
    pub page_numbers: Vec<u32>,
    pub time_ranges: Vec<DigestTimeRange>,
    /// Extraits autorisés pour vérifier les citations de fichiers texte non paginés.
    pub text_chunks: Vec<String>,
    /// Autorise une citation au niveau de la ressource pour les fichiers texte sans pagination.
    pub allow_resource_only: bool,
}

/// Référence de provenance produite par le modèle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestEvidence {
    pub resource_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_number: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote_or_excerpt: Option<String>,
}

/// Élément de digest non approuvé.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestItem {
    pub id: String,
    pub kind: DigestItemKind,
    pub content: String,
    pub review_state: DigestReviewState,
    pub topic_ids: Vec<String>,
    pub evidence: Vec<DigestEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explanation: Option<String>,
    /// Intentions pédagogiques ; absent dans les digests historiques v1.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub purposes: Vec<DigestPurpose>,
    /// Importance documentée ; absente dans les digests historiques v1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub importance: Option<DigestImportance>,
    /// Variantes de détail facultatives ; absentes dans les digests historiques v1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<DigestItemPresentation>,
}

/// Sortie sémantique proposée par le LLM, jamais adoptée directement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestDraft {
    pub schema_version: u32,
    pub items: Vec<DigestItem>,
}

impl DigestDraft {
    /// Parse le JSON strict et refuse toute preuve absente du paquet de contexte.
    pub fn parse_and_validate(
        raw_json: &str,
        sources: &[DigestEvidenceSource],
    ) -> Result<Self, LlmError> {
        if raw_json.len() > MAX_DIGEST_RESPONSE_BYTES {
            return Err(LlmError::InvalidDigest(format!(
                "la réponse dépasse la limite de {MAX_DIGEST_RESPONSE_BYTES} octets"
            )));
        }
        let draft: Self = serde_json::from_str(raw_json).map_err(|error| {
            LlmError::InvalidDigest(format!("JSON non conforme au contrat : {error}"))
        })?;
        draft.validate(sources)?;
        Ok(draft)
    }

    /// Valide les limites, les états de revue et la provenance des éléments.
    pub fn validate(&self, sources: &[DigestEvidenceSource]) -> Result<(), LlmError> {
        if !supports_digest_schema_version(self.schema_version) {
            return Err(LlmError::InvalidDigest(format!(
                "schema_version {} non prise en charge (versions prises en charge : {}, {})",
                self.schema_version, LEGACY_DIGEST_SCHEMA_VERSION, DIGEST_SCHEMA_VERSION
            )));
        }
        if self.items.is_empty() || self.items.len() > MAX_DIGEST_ITEMS {
            return Err(LlmError::InvalidDigest(format!(
                "le nombre d'éléments doit être compris entre 1 et {MAX_DIGEST_ITEMS}"
            )));
        }

        let source_map = build_source_map(sources)?;
        let mut item_ids = HashSet::with_capacity(self.items.len());
        for item in &self.items {
            validate_item(item, &source_map, &mut item_ids)?;
            if self.schema_version == DIGEST_SCHEMA_VERSION {
                validate_v2_pedagogy(item)?;
            }
        }
        Ok(())
    }
}

/// Proposition de rattachement ou de création d'un topic, jamais appliquée automatiquement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopicSuggestionProposal {
    /// Identifiant UUID d'un topic existant autorisé dans le contexte, ou `None`.
    #[serde(default)]
    pub topic_id: Option<String>,
    /// Nouveau label proposé, ou `None` lorsque `topic_id` est renseigné.
    #[serde(default)]
    pub new_topic_label: Option<String>,
    pub confidence: f64,
    pub reason: String,
    pub evidence: Vec<DigestEvidence>,
}

/// Ensemble de propositions renvoyé par le modèle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopicSuggestionDraft {
    pub schema_version: u32,
    pub suggestions: Vec<TopicSuggestionProposal>,
}

impl TopicSuggestionDraft {
    /// Parse une réponse stricte et vérifie topics autorisés et preuves présentes dans le paquet.
    pub fn parse_and_validate(
        raw_json: &str,
        sources: &[DigestEvidenceSource],
        allowed_topic_ids: &[String],
    ) -> Result<Self, LlmError> {
        if raw_json.len() > MAX_DIGEST_RESPONSE_BYTES {
            return Err(LlmError::InvalidResponse(
                "réponse de suggestions supérieure à la limite autorisée".to_owned(),
            ));
        }
        let draft: Self = serde_json::from_str(raw_json).map_err(|error| {
            LlmError::InvalidResponse(format!("JSON de suggestions non conforme : {error}"))
        })?;
        draft.validate(sources, allowed_topic_ids)?;
        Ok(draft)
    }

    pub fn validate(
        &self,
        sources: &[DigestEvidenceSource],
        allowed_topic_ids: &[String],
    ) -> Result<(), LlmError> {
        if self.schema_version != TOPIC_SUGGESTION_SCHEMA_VERSION {
            return Err(LlmError::InvalidResponse(format!(
                "schema_version topics {} non pris en charge (attendu {})",
                self.schema_version, TOPIC_SUGGESTION_SCHEMA_VERSION
            )));
        }
        if self.suggestions.is_empty() || self.suggestions.len() > MAX_TOPIC_SUGGESTIONS {
            return Err(LlmError::InvalidResponse(format!(
                "le nombre de suggestions doit être compris entre 1 et {MAX_TOPIC_SUGGESTIONS}"
            )));
        }
        let source_map = build_source_map(sources)?;
        let allowed = allowed_topic_ids.iter().map(String::as_str).collect::<HashSet<_>>();
        let mut unique_targets = HashSet::with_capacity(self.suggestions.len());
        for (index, suggestion) in self.suggestions.iter().enumerate() {
            if suggestion.topic_id.is_some() == suggestion.new_topic_label.is_some() {
                return Err(LlmError::InvalidResponse(format!(
                    "la suggestion {} doit désigner un topic existant ou un nouveau label",
                    index + 1
                )));
            }
            if let Some(topic_id) = suggestion.topic_id.as_deref() {
                if !allowed.contains(topic_id) {
                    return Err(LlmError::InvalidResponse(format!(
                        "la suggestion {} référence un topic hors du cours autorisé",
                        index + 1
                    )));
                }
                if !unique_targets.insert(format!("id:{topic_id}")) {
                    return Err(LlmError::InvalidResponse(format!(
                        "topic proposé plusieurs fois : `{topic_id}`"
                    )));
                }
            }
            if let Some(label) = suggestion.new_topic_label.as_deref() {
                if label.trim().is_empty()
                    || label.chars().count() > MAX_TOPIC_SUGGESTION_LABEL_CHARS
                    || label.chars().any(char::is_control)
                {
                    return Err(LlmError::InvalidResponse(format!(
                        "label invalide dans la suggestion {}",
                        index + 1
                    )));
                }
                if !unique_targets.insert(format!("label:{}", label.trim().to_lowercase())) {
                    return Err(LlmError::InvalidResponse(format!(
                        "nouveau label proposé plusieurs fois : `{label}`"
                    )));
                }
            }
            if !suggestion.confidence.is_finite() || !(0.0..=1.0).contains(&suggestion.confidence) {
                return Err(LlmError::InvalidResponse(format!(
                    "confiance invalide dans la suggestion {}",
                    index + 1
                )));
            }
            if suggestion.reason.trim().is_empty()
                || suggestion.reason.chars().count() > MAX_TOPIC_SUGGESTION_REASON_CHARS
                || suggestion.reason.chars().any(|character| {
                    character.is_control() && !matches!(character, '\n' | '\r' | '\t')
                })
            {
                return Err(LlmError::InvalidResponse(format!(
                    "raison vide ou trop longue dans la suggestion {}",
                    index + 1
                )));
            }
            if suggestion.evidence.is_empty()
                || suggestion.evidence.len() > MAX_TOPIC_SUGGESTION_EVIDENCE
            {
                return Err(LlmError::InvalidResponse(format!(
                    "la suggestion {} doit avoir entre 1 et {MAX_TOPIC_SUGGESTION_EVIDENCE} preuves",
                    index + 1
                )));
            }
            for evidence in &suggestion.evidence {
                validate_evidence(
                    &format!("topic-suggestion-{}", index + 1),
                    evidence,
                    &source_map,
                )?;
            }
        }
        Ok(())
    }
}

fn build_source_map(
    sources: &[DigestEvidenceSource],
) -> Result<HashMap<&str, &DigestEvidenceSource>, LlmError> {
    let mut result = HashMap::with_capacity(sources.len());
    for source in sources {
        if source.resource_id.trim().is_empty() {
            return Err(LlmError::InvalidDigest(
                "le paquet contient un identifiant de ressource vide".to_owned(),
            ));
        }
        if source.page_numbers.contains(&0)
            || source.time_ranges.iter().any(|range| range.start_ms >= range.end_ms)
            || (source.allow_resource_only != !source.text_chunks.is_empty())
        {
            return Err(LlmError::InvalidDigest(format!(
                "les bornes de provenance de `{}` sont invalides",
                source.resource_id
            )));
        }
        if let Some(existing) = result.insert(source.resource_id.as_str(), source) {
            if existing != source {
                return Err(LlmError::InvalidDigest(format!(
                    "les bornes de provenance de `{}` sont incohérentes",
                    source.resource_id
                )));
            }
        }
    }
    Ok(result)
}

fn validate_item(
    item: &DigestItem,
    sources: &HashMap<&str, &DigestEvidenceSource>,
    item_ids: &mut HashSet<String>,
) -> Result<(), LlmError> {
    if item.id.trim().is_empty()
        || item.id.chars().count() > MAX_ITEM_ID_CHARS
        || !item_ids.insert(item.id.clone())
    {
        return Err(LlmError::InvalidDigest(format!(
            "identifiant d'élément vide, trop long ou dupliqué : `{}`",
            item.id
        )));
    }
    if item.content.trim().is_empty() || item.content.chars().count() > MAX_ITEM_CONTENT_CHARS {
        return Err(LlmError::InvalidDigest(format!(
            "contenu vide ou trop long pour l'élément `{}`",
            item.id
        )));
    }
    if item.topic_ids.len() > MAX_TOPIC_IDS {
        return Err(LlmError::InvalidDigest(format!(
            "trop de topics pour l'élément `{}`",
            item.id
        )));
    }
    let mut topics = HashSet::with_capacity(item.topic_ids.len());
    for topic in &item.topic_ids {
        if topic.trim().is_empty()
            || topic.chars().count() > MAX_ITEM_ID_CHARS
            || !topics.insert(topic)
        {
            return Err(LlmError::InvalidDigest(format!(
                "topic vide ou dupliqué pour l'élément `{}`",
                item.id
            )));
        }
    }
    if item.evidence.len() > MAX_EVIDENCE_PER_ITEM {
        return Err(LlmError::InvalidDigest(format!(
            "trop de preuves pour l'élément `{}`",
            item.id
        )));
    }
    if item.kind == DigestItemKind::Formula
        && (item.latex.as_deref().is_none_or(|value| value.trim().is_empty())
            || item.explanation.as_deref().is_none_or(|value| value.trim().is_empty()))
    {
        return Err(LlmError::InvalidDigest(format!(
            "la formule `{}` exige latex et explanation",
            item.id
        )));
    }

    for evidence in &item.evidence {
        validate_evidence(&item.id, evidence, sources)?;
    }
    Ok(())
}

fn validate_v2_pedagogy(item: &DigestItem) -> Result<(), LlmError> {
    if item.purposes.is_empty() || item.purposes.len() > 5 {
        return Err(LlmError::InvalidDigest(format!(
            "l'élément `{}` doit déclarer entre 1 et 5 finalités pédagogiques",
            item.id
        )));
    }
    let mut purposes = HashSet::with_capacity(item.purposes.len());
    if item.purposes.iter().any(|purpose| !purposes.insert(*purpose)) {
        return Err(LlmError::InvalidDigest(format!(
            "finalité pédagogique dupliquée pour l'élément `{}`",
            item.id
        )));
    }
    if item.importance.is_none() {
        return Err(LlmError::InvalidDigest(format!(
            "importance pédagogique absente pour l'élément `{}`",
            item.id
        )));
    }
    let presentation = item.presentation.as_ref().ok_or_else(|| {
        LlmError::InvalidDigest(format!("objet presentation absent pour l'élément `{}`", item.id))
    })?;
    for (field, value, max_chars) in [
        ("compact", presentation.compact.as_deref(), 4_000_usize),
        ("detailed", presentation.detailed.as_deref(), MAX_ITEM_CONTENT_CHARS),
    ] {
        if let Some(value) = value {
            if value.trim().is_empty()
                || value.chars().count() > max_chars
                || value.chars().any(|character| {
                    character.is_control() && !matches!(character, '\n' | '\r' | '\t')
                })
            {
                return Err(LlmError::InvalidDigest(format!(
                    "représentation {field} vide, trop longue ou contenant des caractères de contrôle pour `{}`",
                    item.id
                )));
            }
        }
    }
    Ok(())
}

fn validate_evidence(
    item_id: &str,
    evidence: &DigestEvidence,
    sources: &HashMap<&str, &DigestEvidenceSource>,
) -> Result<(), LlmError> {
    let source = sources.get(evidence.resource_id.as_str()).ok_or_else(|| {
        LlmError::InvalidDigest(format!(
            "l'élément `{item_id}` référence une ressource absente : `{}`",
            evidence.resource_id
        ))
    })?;
    if evidence
        .session_id
        .as_deref()
        .is_some_and(|expected| source.session_id.as_deref() != Some(expected))
    {
        return Err(LlmError::InvalidDigest(format!(
            "la séance de la preuve de `{item_id}` ne correspond pas à la source"
        )));
    }
    if evidence.resource_id.trim().is_empty() {
        return Err(LlmError::InvalidDigest(format!(
            "identifiant de ressource vide dans `{item_id}`"
        )));
    }
    if evidence
        .quote_or_excerpt
        .as_ref()
        .is_some_and(|quote| quote.chars().count() > MAX_EVIDENCE_QUOTE_CHARS)
    {
        return Err(LlmError::InvalidDigest(format!(
            "extrait trop long dans la preuve de `{item_id}`"
        )));
    }

    match (evidence.page_number, evidence.start_ms, evidence.end_ms) {
        (Some(page), None, None) if page > 0 && source.page_numbers.contains(&page) => Ok(()),
        (None, Some(start), Some(end))
            if start < end
                && source
                    .time_ranges
                    .iter()
                    .any(|range| start >= range.start_ms && end <= range.end_ms) =>
        {
            Ok(())
        }
        (Some(0), None, None) => Err(LlmError::InvalidDigest(format!(
            "numéro de page nul dans la preuve de `{item_id}`"
        ))),
        (Some(page), None, None) => Err(LlmError::InvalidDigest(format!(
            "page {page} absente de la ressource `{}`",
            evidence.resource_id
        ))),
        (None, Some(start), Some(end)) if start >= end => Err(LlmError::InvalidDigest(format!(
            "intervalle temporel invalide dans la preuve de `{item_id}`"
        ))),
        (None, Some(_), Some(_)) => Err(LlmError::InvalidDigest(format!(
            "intervalle temporel hors source dans la preuve de `{item_id}`"
        ))),
        (None, None, None)
            if source.allow_resource_only
                && evidence.quote_or_excerpt.as_deref().is_some_and(|quote| {
                    !quote.trim().is_empty()
                        && source.text_chunks.iter().any(|chunk| chunk.contains(quote))
                }) =>
        {
            Ok(())
        }
        _ => Err(LlmError::InvalidDigest(format!(
            "la preuve de `{item_id}` doit contenir une page, un intervalle temporel ou un extrait d'une source texte non paginée"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> DigestEvidenceSource {
        DigestEvidenceSource {
            resource_id: "material-1".to_owned(),
            session_id: Some("session-1".to_owned()),
            page_numbers: vec![1, 2],
            time_ranges: vec![DigestTimeRange { start_ms: 1_000, end_ms: 8_000 }],
            text_chunks: Vec::new(),
            allow_resource_only: false,
        }
    }

    fn valid_json() -> String {
        serde_json::json!({
            "schema_version": 1,
            "items": [{
                "id": "definition-1",
                "kind": "definition",
                "content": "Une définition issue du support.",
                "review_state": "needs_review",
                "topic_ids": ["topic-regression"],
                "evidence": [{
                    "resource_id": "material-1",
                    "session_id": "session-1",
                    "page_number": 2,
                    "quote_or_excerpt": "Définition"
                }]
            }]
        })
        .to_string()
    }

    #[test]
    fn accepts_a_page_evidence_from_the_prepared_packet() {
        let parsed = DigestDraft::parse_and_validate(&valid_json(), &[source()]);
        assert!(parsed.is_ok());
    }

    #[test]
    fn accepts_resource_only_quote_for_non_paginated_text() -> Result<(), LlmError> {
        let mut text_source = source();
        text_source.page_numbers.clear();
        text_source.time_ranges.clear();
        text_source.allow_resource_only = true;
        text_source.text_chunks = vec!["un extrait exact du fichier texte".to_owned()];
        let mut value: Value = serde_json::from_str(&valid_json())
            .map_err(|error| LlmError::InvalidDigest(error.to_string()))?;
        let evidence = value["items"][0]["evidence"][0]
            .as_object_mut()
            .ok_or_else(|| LlmError::InvalidDigest("preuve de test absente".to_owned()))?;
        evidence.remove("page_number");
        evidence.insert("quote_or_excerpt".to_owned(), Value::String("extrait exact".to_owned()));
        let draft = DigestDraft::parse_and_validate(&value.to_string(), &[text_source])?;
        assert_eq!(draft.items.len(), 1);
        Ok(())
    }

    #[test]
    fn rejects_non_matching_resource_only_quote() -> Result<(), LlmError> {
        let mut text_source = source();
        text_source.page_numbers.clear();
        text_source.time_ranges.clear();
        text_source.allow_resource_only = true;
        text_source.text_chunks = vec!["contenu réellement présent".to_owned()];
        let mut value: Value = serde_json::from_str(&valid_json())
            .map_err(|error| LlmError::InvalidDigest(error.to_string()))?;
        let evidence = value["items"][0]["evidence"][0]
            .as_object_mut()
            .ok_or_else(|| LlmError::InvalidDigest("preuve de test absente".to_owned()))?;
        evidence.remove("page_number");
        evidence
            .insert("quote_or_excerpt".to_owned(), Value::String("citation inventée".to_owned()));
        assert!(DigestDraft::parse_and_validate(&value.to_string(), &[text_source]).is_err());
        Ok(())
    }

    #[test]
    fn rejects_resource_only_quote_for_paged_sources() -> Result<(), LlmError> {
        let mut value: Value = serde_json::from_str(&valid_json())
            .map_err(|error| LlmError::InvalidDigest(error.to_string()))?;
        let evidence = value["items"][0]["evidence"][0]
            .as_object_mut()
            .ok_or_else(|| LlmError::InvalidDigest("preuve de test absente".to_owned()))?;
        evidence.remove("page_number");
        evidence
            .insert("quote_or_excerpt".to_owned(), Value::String("extrait sans page".to_owned()));
        assert!(DigestDraft::parse_and_validate(&value.to_string(), &[source()]).is_err());
        Ok(())
    }

    #[test]
    fn accepts_a_transcript_time_range_inside_the_source_chunk() {
        let raw = serde_json::json!({
            "schema_version": 1,
            "items": [{
                "id": "summary-1",
                "kind": "summary",
                "content": "Une explication orale.",
                "review_state": "needs_review",
                "topic_ids": [],
                "evidence": [{
                    "resource_id": "material-1",
                    "session_id": "session-1",
                    "start_ms": 2_000,
                    "end_ms": 4_000
                }]
            }]
        })
        .to_string();
        assert!(DigestDraft::parse_and_validate(&raw, &[source()]).is_ok());
    }

    #[test]
    fn rejects_references_to_unknown_resources_or_pages() {
        let unknown = valid_json().replace("material-1", "unknown-material");
        assert!(DigestDraft::parse_and_validate(&unknown, &[source()]).is_err());
        let missing_page = valid_json().replace("\"page_number\":2", "\"page_number\":9");
        assert!(DigestDraft::parse_and_validate(&missing_page, &[source()]).is_err());
    }

    #[test]
    fn rejects_invalid_time_ranges_and_unlocated_evidence() -> Result<(), Box<dyn std::error::Error>>
    {
        let invalid = serde_json::json!({
            "schema_version": 1,
            "items": [{
                "id": "summary-1",
                "kind": "summary",
                "content": "Texte",
                "review_state": "needs_review",
                "topic_ids": [],
                "evidence": [{
                    "resource_id": "material-1",
                    "start_ms": 7_000,
                    "end_ms": 9_000
                }]
            }]
        })
        .to_string();
        assert!(DigestDraft::parse_and_validate(&invalid, &[source()]).is_err());
        let mut no_location: Value = serde_json::from_str(&valid_json())?;
        let evidence = no_location["items"]
            .as_array_mut()
            .and_then(|items| items.first_mut())
            .and_then(|item| item["evidence"].as_array_mut())
            .and_then(|items| items.first_mut())
            .and_then(Value::as_object_mut)
            .ok_or_else(|| std::io::Error::other("preuve de test introuvable"))?;
        let _ = evidence.remove("page_number");
        assert!(DigestDraft::parse_and_validate(&no_location.to_string(), &[source()]).is_err());
        Ok(())
    }

    #[test]
    fn legacy_v1_digest_remains_readable_without_v2_metadata() {
        let parsed = DigestDraft::parse_and_validate(&valid_json(), &[source()]);
        assert!(parsed.is_ok());
        let draft = parsed.ok();
        assert_eq!(draft.as_ref().map(|value| value.schema_version), Some(1));
        assert!(draft.as_ref().is_some_and(|value| value.items[0].purposes.is_empty()));
        assert!(draft.as_ref().is_some_and(|value| value.items[0].importance.is_none()));
        assert!(draft.as_ref().is_some_and(|value| value.items[0].presentation.is_none()));
    }

    fn v2_json() -> String {
        let mut value: Value = serde_json::from_str(&valid_json()).unwrap_or(Value::Null);
        value["schema_version"] = Value::from(2);
        let item = &mut value["items"][0];
        item["purposes"] = serde_json::json!(["understand", "revise"]);
        item["importance"] = serde_json::json!("essential");
        item["presentation"] = serde_json::json!({
            "compact": "Définition condensée.",
            "detailed": null
        });
        value.to_string()
    }

    #[test]
    fn v2_digest_accepts_pedagogical_metadata_and_optional_variants() {
        let parsed = DigestDraft::parse_and_validate(&v2_json(), &[source()]);
        assert!(parsed.is_ok());
        let draft = parsed.ok();
        assert_eq!(draft.as_ref().map(|value| value.schema_version), Some(2));
        assert_eq!(draft.as_ref().map(|value| value.items[0].purposes.len()), Some(2));
        assert_eq!(
            draft.as_ref().and_then(|value| value.items[0].importance),
            Some(DigestImportance::Essential)
        );
        assert_eq!(
            draft
                .as_ref()
                .and_then(|value| value.items[0].presentation.as_ref())
                .and_then(|value| value.compact.as_deref()),
            Some("Définition condensée.")
        );
        assert_eq!(
            draft.as_ref().map(|value| value.items[0].content.as_str()),
            Some("Une définition issue du support.")
        );
        let serialized = draft.as_ref().and_then(|value| serde_json::to_value(value).ok());
        assert_eq!(
            serialized
                .as_ref()
                .and_then(|value| value["items"][0]["presentation"]["detailed"].as_str()),
            None
        );
        assert!(serialized.as_ref().is_some_and(|value| {
            value["items"][0]["presentation"].get("detailed").is_some_and(Value::is_null)
        }));
    }

    #[test]
    fn v2_digest_requires_non_empty_unique_purposes_importance_and_presentation() {
        let mut missing_purpose: Value = serde_json::from_str(&v2_json()).unwrap_or(Value::Null);
        missing_purpose["items"][0]["purposes"] = serde_json::json!([]);
        assert!(
            DigestDraft::parse_and_validate(&missing_purpose.to_string(), &[source()]).is_err()
        );

        let mut duplicate_purpose: Value = serde_json::from_str(&v2_json()).unwrap_or(Value::Null);
        duplicate_purpose["items"][0]["purposes"] = serde_json::json!(["apply", "apply"]);
        assert!(
            DigestDraft::parse_and_validate(&duplicate_purpose.to_string(), &[source()]).is_err()
        );

        let mut missing_importance: Value = serde_json::from_str(&v2_json()).unwrap_or(Value::Null);
        let _ = missing_importance["items"][0]
            .as_object_mut()
            .and_then(|item| item.remove("importance"));
        assert!(
            DigestDraft::parse_and_validate(&missing_importance.to_string(), &[source()]).is_err()
        );

        let mut missing_presentation: Value =
            serde_json::from_str(&v2_json()).unwrap_or(Value::Null);
        let _ = missing_presentation["items"][0]
            .as_object_mut()
            .and_then(|item| item.remove("presentation"));
        assert!(
            DigestDraft::parse_and_validate(&missing_presentation.to_string(), &[source()])
                .is_err()
        );

        let mut empty_variant: Value = serde_json::from_str(&v2_json()).unwrap_or(Value::Null);
        empty_variant["items"][0]["presentation"]["compact"] = serde_json::json!("  ");
        assert!(DigestDraft::parse_and_validate(&empty_variant.to_string(), &[source()]).is_err());
    }

    #[test]
    fn v2_digest_rejects_invalid_importance_and_oversized_variants() {
        let mut invalid_importance: Value = serde_json::from_str(&v2_json()).unwrap_or(Value::Null);
        invalid_importance["items"][0]["importance"] = serde_json::json!("critical");
        assert!(
            DigestDraft::parse_and_validate(&invalid_importance.to_string(), &[source()]).is_err()
        );

        let mut oversized_compact: Value = serde_json::from_str(&v2_json()).unwrap_or(Value::Null);
        oversized_compact["items"][0]["presentation"]["compact"] =
            serde_json::json!("x".repeat(4_001));
        assert!(
            DigestDraft::parse_and_validate(&oversized_compact.to_string(), &[source()]).is_err()
        );

        let mut unknown_presentation_field: Value =
            serde_json::from_str(&v2_json()).unwrap_or(Value::Null);
        unknown_presentation_field["items"][0]["presentation"]["font_size"] = serde_json::json!(12);
        assert!(
            DigestDraft::parse_and_validate(&unknown_presentation_field.to_string(), &[source()])
                .is_err()
        );
    }

    #[test]
    fn v2_digest_supports_new_pedagogical_element_kinds() {
        let mut value: Value = serde_json::from_str(&v2_json()).unwrap_or(Value::Null);
        for kind in [
            "essential_point",
            "comprehension_question",
            "application",
            "key_command",
            "comparison",
            "exam_guidance",
            "revision_checklist",
        ] {
            value["items"][0]["kind"] = serde_json::json!(kind);
            assert!(
                DigestDraft::parse_and_validate(&value.to_string(), &[source()]).is_ok(),
                "kind invalide : {kind}"
            );
        }
        value["items"][0]["kind"] = serde_json::json!("unknown_element");
        assert!(DigestDraft::parse_and_validate(&value.to_string(), &[source()]).is_err());
    }

    #[test]
    fn formula_requires_latex_and_explanation() -> Result<(), Box<dyn std::error::Error>> {
        let raw = serde_json::json!({
            "schema_version": 1,
            "items": [{
                "id": "formula-1",
                "kind": "formula",
                "content": "Relation mathématique",
                "review_state": "needs_review",
                "topic_ids": [],
                "evidence": [],
                "latex": "y = ax + b",
                "explanation": "Une relation affine."
            }]
        })
        .to_string();
        assert!(DigestDraft::parse_and_validate(&raw, &[source()]).is_ok());
        let mut invalid: Value = serde_json::from_str(&raw)?;
        let item = invalid["items"]
            .as_array_mut()
            .and_then(|items| items.first_mut())
            .and_then(Value::as_object_mut)
            .ok_or_else(|| std::io::Error::other("élément de formule introuvable"))?;
        let _ = item.remove("explanation");
        assert!(DigestDraft::parse_and_validate(&invalid.to_string(), &[source()]).is_err());
        Ok(())
    }

    #[test]
    fn rejects_approved_state_and_unknown_fields_from_the_model() {
        let approved = valid_json().replace("needs_review", "approved");
        assert!(DigestDraft::parse_and_validate(&approved, &[source()]).is_err());
        let unknown =
            valid_json().replace("\"schema_version\":1", "\"schema_version\":1,\"accepted\":true");
        assert!(DigestDraft::parse_and_validate(&unknown, &[source()]).is_err());
    }

    #[test]
    fn digest_schema_version_support_is_backward_compatible_but_bounded() {
        assert!(supports_digest_schema_version(LEGACY_DIGEST_SCHEMA_VERSION));
        assert!(supports_digest_schema_version(DIGEST_SCHEMA_VERSION));
        assert!(!supports_digest_schema_version(0));
        assert!(!supports_digest_schema_version(3));
    }

    #[test]
    fn embedded_digest_prompt_and_schema_are_versioned_and_parseable() {
        assert_eq!(DIGEST_SCHEMA_VERSION, 2);
        assert!(digest_system_prompt().contains("Nemo"));
        assert!(digest_system_prompt().contains("purposes"));
        let schema = digest_schema();
        assert!(schema.is_ok());
        let schema = schema.ok();
        assert_eq!(
            schema
                .as_ref()
                .and_then(|value| value["properties"]["schema_version"]["const"].as_u64()),
            Some(2)
        );
        assert_eq!(
            schema.as_ref().and_then(|value| {
                value["$defs"]["item"]["properties"]["purposes"]["minItems"].as_u64()
            }),
            Some(1)
        );
        assert_eq!(
            schema.as_ref().and_then(|value| value["$defs"]["item"]["properties"]["presentation"]
                ["required"][0]
                .as_str()),
            Some("compact")
        );
    }

    #[test]
    fn structured_response_without_profile_id_remains_backward_compatible() {
        let raw = r#"{"provider_id":"openai","model":"model-a","output_text":"{}","raw_response":null,"usage":null}"#;
        let parsed = serde_json::from_str::<StructuredResponse>(raw);
        assert!(parsed.as_ref().is_ok_and(|response| response.provider_profile_id.is_none()));
        assert!(parsed.is_ok_and(|response| response.validate_for("openai", "model-a").is_ok()));
    }

    #[test]
    fn provider_response_must_match_requested_identity_and_size() {
        let response = StructuredResponse {
            provider_id: "ollama".to_owned(),
            provider_profile_id: None,
            model: "gemma-local".to_owned(),
            output_text: "{}".to_owned(),
            raw_response: None,
            usage: None,
            finish_reason: None,
        };
        assert!(response.validate_for("ollama", "gemma-local").is_ok());
        assert!(response.validate_for("other", "gemma-local").is_err());
    }

    #[test]
    fn structured_request_rejects_invalid_bounds() {
        let request = StructuredRequest {
            model: "model-a".to_owned(),
            prompt_version: DIGEST_PROMPT_VERSION.to_owned(),
            system_prompt: "system".to_owned(),
            user_prompt: "user".to_owned(),
            response_schema: serde_json::json!({"type": "object"}),
            temperature: 0.2,
            max_output_tokens: 4_096,
        };
        assert!(request.validate().is_ok());
        let mut invalid = request;
        invalid.temperature = f32::NAN;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn topic_suggestion_schema_and_prompt_are_versioned() {
        assert_eq!(TOPIC_SUGGESTION_SCHEMA_VERSION, 1);
        assert!(topic_suggestion_system_prompt().contains("Nemo"));
        let schema = topic_suggestion_schema();
        assert!(schema.is_ok());
    }

    #[test]
    fn generated_questions_must_use_unique_digest_items_topics_and_evidence()
    -> Result<(), Box<dyn std::error::Error>> {
        let item: DigestItem = serde_json::from_value(serde_json::json!({
            "id": "definition-1",
            "kind": "definition",
            "content": "Une base distribuée répartit les données entre plusieurs sites.",
            "review_state": "needs_review",
            "topic_ids": [],
            "evidence": [{
                "resource_id": "material-1",
                "session_id": "session-1",
                "page_number": 2
            }]
        }))?;
        let items = [item];
        let valid = serde_json::json!({
            "schema_version": 1,
            "questions": [{
                "source_item_ids": ["definition-1"],
                "question_type": "single_choice",
                "prompt": "Que répartit une base distribuée ?",
                "options": [
                    {"key": "a", "text": "Les données entre plusieurs sites", "is_correct": true},
                    {"key": "b", "text": "Les utilisateurs entre plusieurs cours", "is_correct": false}
                ],
                "explanation": "Le digest précise que les données sont réparties entre plusieurs sites.",
                "topic_ids": ["topic-distributed-database"],
                "evidence": [{
                    "resource_id": "material-1",
                    "session_id": "session-1",
                    "page_number": 2
                }]
            }]
        })
        .to_string();
        let allowed_topics = vec!["topic-distributed-database".to_owned()];
        assert!(
            QuestionDraftBatch::parse_and_validate(&valid, &items, &allowed_topics, 10).is_ok()
        );

        let mut malformed_keys: Value = serde_json::from_str(&valid)?;
        malformed_keys["questions"][0]["options"][0]["key"] = serde_json::json!("A");
        malformed_keys["questions"][0]["options"][1]["key"] = serde_json::json!("A");
        let normalized = QuestionDraftBatch::parse_and_validate(
            &malformed_keys.to_string(),
            &items,
            &allowed_topics,
            10,
        )?;
        assert_eq!(normalized.questions[0].options[0].key, "a");
        assert_eq!(normalized.questions[0].options[1].key, "b");

        let mut localized_true_false: Value = serde_json::from_str(&valid)?;
        localized_true_false["questions"][0]["question_type"] = serde_json::json!("true_false");
        localized_true_false["questions"][0]["options"][0]["key"] = serde_json::json!("Vrai");
        localized_true_false["questions"][0]["options"][1]["key"] = serde_json::json!("Faux");
        let normalized = QuestionDraftBatch::parse_and_validate(
            &localized_true_false.to_string(),
            &items,
            &allowed_topics,
            10,
        )?;
        assert_eq!(normalized.questions[0].options[0].key, "true");
        assert_eq!(normalized.questions[0].options[1].key, "false");

        let fabricated_evidence = valid.replace("\"page_number\":2", "\"page_number\":9");
        assert!(
            QuestionDraftBatch::parse_and_validate(
                &fabricated_evidence,
                &items,
                &allowed_topics,
                10,
            )
            .is_err()
        );

        let unknown_topic = valid.replace("topic-distributed-database", "unknown-topic");
        assert!(
            QuestionDraftBatch::parse_and_validate(&unknown_topic, &items, &allowed_topics, 10)
                .is_err()
        );

        let mut duplicate_source_item: Value = serde_json::from_str(&valid)?;
        let mut repeated_question = duplicate_source_item["questions"][0].clone();
        repeated_question["prompt"] =
            serde_json::json!("Pourquoi les données sont-elles réparties ?");
        duplicate_source_item["questions"]
            .as_array_mut()
            .ok_or("questions doit être un tableau")?
            .push(repeated_question);
        assert!(
            QuestionDraftBatch::parse_and_validate(
                &duplicate_source_item.to_string(),
                &items,
                &allowed_topics,
                10,
            )
            .is_err()
        );

        let empty = r#"{"schema_version":1,"questions":[]}"#;
        assert!(QuestionDraftBatch::parse_and_validate(empty, &items, &allowed_topics, 10).is_ok());
        Ok(())
    }

    #[test]
    fn question_draft_schema_and_prompt_are_versioned() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(QUESTION_DRAFT_GENERATION_SCHEMA_VERSION, 1);
        assert_eq!(QUESTION_DRAFT_GENERATION_PROMPT_VERSION, "question-drafts-v2");
        assert!(question_draft_generation_prompt().contains("Nemo"));
        assert!(question_draft_generation_prompt().contains("clés uniques"));
        assert_eq!(
            question_draft_generation_schema(12)?["properties"]["questions"]["maxItems"],
            12
        );
        assert_eq!(
            question_draft_generation_schema(12)?["$defs"]["question"]["properties"]["options"]["maxItems"],
            8
        );
        assert!(question_draft_generation_schema(0).is_err());
        Ok(())
    }

    #[test]
    fn topic_suggestions_reject_unknown_topics_and_unsupported_evidence() {
        let sources = [DigestEvidenceSource {
            resource_id: "material-1".to_owned(),
            session_id: Some("session-1".to_owned()),
            page_numbers: Vec::new(),
            time_ranges: Vec::new(),
            text_chunks: vec!["La régularisation L2 réduit le surapprentissage.".to_owned()],
            allow_resource_only: true,
        }];
        let allowed = vec!["topic-1".to_owned()];
        let valid = serde_json::json!({
            "schema_version": 1,
            "suggestions": [{
                "topic_id": "topic-1",
                "new_topic_label": null,
                "confidence": 0.87,
                "reason": "La notion est explicitement traitée.",
                "evidence": [{
                    "resource_id": "material-1",
                    "session_id": "session-1",
                    "quote_or_excerpt": "régularisation L2 réduit le surapprentissage"
                }]
            }]
        })
        .to_string();
        assert!(TopicSuggestionDraft::parse_and_validate(&valid, &sources, &allowed).is_ok());
        let unknown = valid.replace("topic-1", "topic-unknown");
        assert!(TopicSuggestionDraft::parse_and_validate(&unknown, &sources, &allowed).is_err());
        let fabricated_quote =
            valid.replace("régularisation L2 réduit le surapprentissage", "texte inventé");
        assert!(
            TopicSuggestionDraft::parse_and_validate(&fabricated_quote, &sources, &allowed)
                .is_err()
        );
    }

    #[test]
    fn topic_suggestion_validator_rejects_duplicate_targets_and_invalid_target_shapes() {
        let sources = [DigestEvidenceSource {
            resource_id: "material-1".to_owned(),
            session_id: Some("session-1".to_owned()),
            page_numbers: Vec::new(),
            time_ranges: Vec::new(),
            text_chunks: vec!["La régularisation L2 limite le surapprentissage.".to_owned()],
            allow_resource_only: true,
        }];
        let evidence = serde_json::json!([{
            "resource_id": "material-1",
            "session_id": "session-1",
            "quote_or_excerpt": "régularisation L2 limite le surapprentissage"
        }]);
        let duplicate = serde_json::json!({
            "schema_version": 1,
            "suggestions": [
                {"topic_id": null, "new_topic_label": "Régularisation L2", "confidence": 0.8, "reason": "Première proposition.", "evidence": evidence.clone()},
                {"topic_id": null, "new_topic_label": "régularisation l2", "confidence": 0.7, "reason": "Doublon.", "evidence": evidence}
            ]
        }).to_string();
        assert!(TopicSuggestionDraft::parse_and_validate(&duplicate, &sources, &[]).is_err());

        let both_targets = serde_json::json!({
            "schema_version": 1,
            "suggestions": [{
                "topic_id": "topic-1", "new_topic_label": "Autre notion", "confidence": 0.8,
                "reason": "Cible ambiguë.", "evidence": evidence
            }]
        })
        .to_string();
        assert!(
            TopicSuggestionDraft::parse_and_validate(
                &both_targets,
                &sources,
                &["topic-1".to_owned()],
            )
            .is_err()
        );
    }
}
