//! Infrastructure IA partagée de Nemo.
//!
//! Cette crate possède les providers, les contrats, le routage, les budgets,
//! l'exécution générique, le runtime, les opérations, les checkpoints et l'usage.
//! Les stratégies métier implémentent [`AiOperationStrategy`] ; elles ne gèrent
//! jamais les choix techniques du moteur.
#![forbid(unsafe_code)]

mod cancellation;
mod capability;
mod checkpoints;
mod config;
mod engine;
mod errors;
mod events;
mod execution;
mod operations;
mod runs;
mod transcription;
mod usage;

pub mod adapters;
pub mod adaptive;
pub mod discovery;
pub mod providers;
pub mod retry;
pub mod runtime;

mod contracts;
mod fallback;
mod outcome;
mod security;

pub use cancellation::AiCancellation;
pub use capability::AiCapability;
pub use checkpoints::{AiCheckpoint, AiCheckpointStore, fingerprint};
pub use config::{
    AiConfig, AiConfigStore, CredentialCleanup, DetachKey, DetachedCredential, FormerOwnKey,
    KeptKey, KeyInventory, KeySlotOwner, KeyTarget, LedgerReport, LeftKey, Rebinding,
    RegistryBackup, RemovedKey, StoredCredentialResolver, StoredKey, StoredKeyOrigin,
    StoredKeyState, UpdateReport,
};
pub use engine::{
    AiEngine, AiEngineParts, AiOperationRequest, AiProfileAdjustment, AiProfileSelection,
    AiRouteOverrides, AiRouteRequest, AiStructuredRoute, AiTranscriptionInput,
};
pub use errors::AiStorageError;
pub use events::{AI_EVENT_SCHEMA_VERSION, AiEvent, AiEventKind, AiEventSink, NoopAiEventSink};
pub use execution::{
    AiError, AiExecutionEngine, AiExecutionMode, AiExecutionPlan, AiExecutionReport,
    AiExecutionRequest, AiOperationStrategy, AiPlanDecision, AiPlannedMapUnit, AiPlannedReduce,
    AiPlannedRequest, AiPromptTemplate, AiReduction, AiRoute, AiRouteOperation, AiRunOptions,
    AiStageContext, AiStageInput, AiStageKind, AiStageResult, AiWorkItem, failure_code_label,
};
pub use operations::{
    AiOperationAttempt, AiOperationCorrectionArtifact, AiOperationError, AiOperationEvaluation,
    AiOperationEvaluationInspection, AiOperationIdentity, AiOperationInspection,
    AiOperationIntermediateArtifact, AiOperationRecord, AiOperationState, AiOperationStore,
    AiResumePoint,
};
pub use runs::{AI_RUN_SCHEMA_VERSION, AiRunPolicy, AiRunRecord, AiRunState, AiRunStore};
pub use transcription::{
    AUDIO_TRANSCRIPTION_OPERATION_TYPE, AiTranscriptionOutcome, AudioPayload, AudioTranscriber,
    AudioTranscriptionRequest, AudioTranscriptionResponse, TranscribedWord,
};
pub use usage::{
    AiUsageAggregate, AiUsageEvent, AiUsageGrouping, AiUsageQuery, AiUsageRecordKind, AiUsageStore,
    AiUsageSummary,
};

pub use adapters::ProviderAdapter;
pub use adaptive::{
    AdaptiveUsageRecord, BudgetEngine, CanonicalPrompt, LocalTokenizer, PercentileStats,
    PromptComponentAccounting, TokenCount, TokenPrecision, UsableBudgets,
    account_structured_request, estimate_utf8, percentile_stats,
};
pub use contracts::{
    AiCallObserver, AttemptReport, FallbackNotice, LlmError, LlmFailureKind, LlmProvider,
    NoopCallObserver, ProfileFailure, ProviderCapabilities, QuotaKind, QuotaWaitNotice,
    RetryNotice, StructuredRequest, StructuredResponse, TokenUsage,
};
pub use discovery::{
    DiscoveredModel, DiscoveryError, DiscoverySupport, DiscoveryTarget, Evidence, FieldUpdate,
    ManualValue, ModelListing, ModelStatus, ModelSuggestion, ObservedRateLimits,
    PROBE_MAX_OUTPUT_TOKENS, ProbeCost, ProbeOutcome, ProbeReport, ProfileRefresh,
    ProviderDiscovery, QuotaWindow, RateLimitReporting, RefreshApplyError, RefreshField,
    SuggestionReason, Support, TruncationReason, ValueOrigin, ValueSource, apply_refresh,
    plan_profile_refresh, redirect_message, suggest_models,
};
pub use fallback::{FallbackProvider, ProviderRoute};
pub use outcome::{
    MODEL_OUTCOME_SCHEMA_VERSION, ModelOutcomeIssue, ModelOutcomeIssueKind, model_outcome_schema,
    unwrap_model_outcome,
};
#[cfg(any(test, feature = "test-support"))]
pub use providers::MemorySecretStore;
pub use providers::{
    BaseUrlSecurity, ConnectionChange, CredentialKeyringStatus, CredentialResolver,
    CredentialSource, DefaultSource, EnvironmentCredentialResolver, MAX_PROVIDER_TIMEOUT_SECONDS,
    ModelBoundValue, ModelTarget, ProviderConfigError, ProviderConnection,
    ProviderContextAccounting, ProviderCredentialInspection, ProviderDiscoveredValues,
    ProviderKind, ProviderModelContract, ProviderOutputEstimation, ProviderPricing,
    ProviderProfile, ProviderProtocol, ProviderRegistry, ProviderRequestAccounting,
    ProviderRuntimeConfig, ProviderStructuredOutputMode, ProviderTokenBudgetRatios,
    ProviderTokenBudgets, ProviderTokenCountingScope, ProviderTokenizerBackend,
    ProviderTokenizerConfig, ResolvedDefault, ResolvedProvider, RetiredProfile, TargetChangeReport,
    base_url_security, is_valid_environment_name, validate_base_url, validate_model_id,
};
pub use providers::{KeyringSecretStore, SecretStore, SecretStoreError, SecretStoreFailure};
pub use retry::{RetryPolicy, RetrySleeper, RetryStats, RetryingProvider};
pub use runtime::{
    CooldownEntry, CooldownMode, ManagedProvider, PRIMARY_COOLDOWN_WAIT, ProviderRuntimeManager,
    QuotaManagedProvider,
};

/// Terminologie générique proposée aux nouveaux consommateurs.
pub use contracts::{LlmError as AiProviderError, LlmProvider as AiStructuredProvider};
pub use contracts::{
    StructuredRequest as AiStructuredRequest, StructuredResponse as AiStructuredResponse,
};

#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
