//! Contrats indépendants des fournisseurs LLM et validation des digests.
//!
//! Les adaptateurs réseau et les secrets sont volontairement séparés de ces types.
//! Un fournisseur ne reçoit que les paramètres de génération explicites et ne doit
//! jamais sérialiser ses identifiants dans un `StructuredRequest` ou une réponse.
#![forbid(unsafe_code)]

pub mod adapters;
pub mod adaptive;
mod contracts;
mod digest;
mod digest_enrichment;
mod digest_fragment;
mod fallback;
mod outcome;
mod provenance;
pub mod providers;
mod question_generation;
mod retry;
mod runtime;
mod schema;
mod source_questions;
mod topic_suggestions;

pub use adapters::ProviderAdapter;
pub use adaptive::{
    AdaptiveUsageRecord, BudgetEngine, CanonicalPrompt, LocalTokenizer, PercentileStats,
    PromptComponentAccounting, TokenCount, TokenPrecision, UsableBudgets,
    account_structured_request, estimate_utf8, percentile_stats,
};
pub use contracts::{
    LlmError, LlmProvider, ProviderCapabilities, StructuredRequest, StructuredResponse, TokenUsage,
};
pub use digest::{
    DigestDraft, DigestImportance, DigestItem, DigestItemKind, DigestItemOrigin,
    DigestItemPresentation, DigestOriginType, DigestPurpose, DigestReviewState,
};
pub use digest_enrichment::{DigestEnrichmentBatch, DigestEnrichmentItem};
pub use digest_fragment::{
    DIGEST_FRAGMENT_ARTIFACT_SCHEMA_VERSION, DIGEST_FRAGMENT_LEGACY_PROMPT_VERSION,
    DIGEST_FRAGMENT_LEGACY_SCHEMA_VERSION, DIGEST_FRAGMENT_PROMPT_VERSION,
    DIGEST_FRAGMENT_SCHEMA_VERSION, DIGEST_FRAGMENT_V2_PROMPT_VERSION,
    DIGEST_FRAGMENT_V3_PROMPT_VERSION, DigestFragment, DigestFragmentArtifact,
    DigestFragmentEvidence, DigestFragmentItem, DigestFragmentProcessingMetadata,
    digest_fragment_artifact_schema, digest_fragment_schema,
    supports_digest_fragment_prompt_version, supports_digest_fragment_schema_version,
};
pub use fallback::{FallbackProvider, ProviderRoute};
pub use outcome::{
    MODEL_OUTCOME_SCHEMA_VERSION, ModelOutcomeIssue, ModelOutcomeIssueKind, model_outcome_schema,
    unwrap_model_outcome,
};
pub use provenance::{DigestEvidence, DigestEvidenceSource, DigestTimeRange};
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
pub use schema::{
    DIGEST_ENRICHMENT_PROMPT_VERSION, DIGEST_ENRICHMENT_SCHEMA_VERSION, DIGEST_PROMPT_VERSION,
    DIGEST_SCHEMA_VERSION, LEGACY_DIGEST_SCHEMA_VERSION, LEGACY_DIGEST_V2_SCHEMA_VERSION,
    LEGACY_DIGEST_V3_PROMPT_VERSION, QUESTION_DRAFT_GENERATION_PROMPT_VERSION,
    QUESTION_DRAFT_GENERATION_SCHEMA_VERSION, SOURCE_QUESTIONS_PROMPT_VERSION,
    SOURCE_QUESTIONS_SCHEMA_VERSION, TOPIC_SUGGESTION_PROMPT_VERSION,
    TOPIC_SUGGESTION_SCHEMA_VERSION, digest_enrichment_schema, digest_enrichment_system_prompt,
    digest_generation_schema, digest_schema, digest_system_prompt, digest_v2_schema,
    source_questions_schema, source_questions_system_prompt, supports_digest_schema_version,
    topic_suggestion_schema, topic_suggestion_system_prompt,
};
pub use source_questions::{
    ExtractedAnswerStatus, SourceQuestionBatch, SourceQuestionOption, SourceQuestionProposal,
};
pub use topic_suggestions::{TopicSuggestionDraft, TopicSuggestionProposal};

#[cfg(test)]
mod tests;
