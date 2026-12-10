//! Infrastructure IA partagée de Nemo.
//!
//! Cette crate possède les providers, les contrats, le routage, les budgets,
//! l'exécution générique, le runtime, les opérations, les checkpoints et l'usage.
//! Les stratégies métier implémentent [`AiOperationStrategy`] ; elles ne gèrent
//! jamais les choix techniques du moteur.
#![forbid(unsafe_code)]

mod capability;
mod checkpoints;
mod config;
mod engine;
mod errors;
mod events;
mod execution;
mod operations;
mod usage;

pub mod adapters;
pub mod adaptive;
pub mod providers;
pub mod retry;
pub mod runtime;

mod contracts;
mod fallback;
mod outcome;
mod security;

pub use capability::AiCapability;
pub use checkpoints::{AiCheckpoint, AiCheckpointStore, fingerprint};
pub use config::{AiConfig, AiConfigStore};
pub use engine::AiEngine;
pub use events::{AiEvent, AiEventKind, AiEventSink, NoopAiEventSink};
pub use errors::AiStorageError;
pub use execution::{
    AiError, AiExecutionEngine, AiExecutionMode, AiExecutionReport, AiExecutionRequest,
    AiOperationStrategy, AiPromptTemplate, AiStageResult, AiWorkItem,
};
pub use operations::{
    AiOperationAttempt, AiOperationCorrectionArtifact, AiOperationError,
    AiOperationEvaluation, AiOperationEvaluationInspection, AiOperationInspection,
    AiOperationIdentity, AiOperationIntermediateArtifact, AiOperationRecord, AiOperationState,
    AiOperationStore,
};
pub use usage::{AiUsageEvent, AiUsageStore, AiUsageSummary};

pub use adapters::ProviderAdapter;
pub use adaptive::{
    AdaptiveUsageRecord, BudgetEngine, CanonicalPrompt, LocalTokenizer, PercentileStats,
    PromptComponentAccounting, TokenCount, TokenPrecision, UsableBudgets,
    account_structured_request, estimate_utf8, percentile_stats,
};
pub use contracts::{
    LlmError, LlmProvider, ProviderCapabilities, StructuredRequest, StructuredResponse, TokenUsage,
};
pub use fallback::{FallbackProvider, ProviderRoute};
pub use outcome::{
    MODEL_OUTCOME_SCHEMA_VERSION, ModelOutcomeIssue, ModelOutcomeIssueKind, model_outcome_schema,
    unwrap_model_outcome,
};
pub use providers::{
    CredentialKeyringStatus, CredentialResolver, CredentialSource, EnvironmentCredentialResolver,
    KeyringCredentialResolver, ProviderConfigError, ProviderContextAccounting,
    ProviderKind, ProviderModelContract, ProviderMultimodalAccounting, ProviderOutputEstimation,
    ProviderProfile, ProviderProtocol, ProviderRegistry, ProviderRequestAccounting,
    ProviderStructuredOutputMode,
    ProviderRuntimeConfig, ProviderTokenBudgetRatios, ProviderTokenBudgets,
    ProviderTokenCountingScope, ProviderTokenizerBackend, ProviderTokenizerConfig,
    ResolvedDefault, ResolvedProvider, DefaultSource, delete_provider_credential,
    inspect_provider_credential, store_provider_credential,
};
pub use retry::{RetryPolicy, RetrySleeper, RetryStats, RetryingProvider};
pub use runtime::{ManagedProvider, ProviderRuntimeManager, QuotaManagedProvider};

/// Terminologie générique proposée aux nouveaux consommateurs.
pub use contracts::{LlmError as AiProviderError, LlmProvider as AiStructuredProvider};
pub use contracts::{StructuredRequest as AiStructuredRequest, StructuredResponse as AiStructuredResponse};

#[cfg(test)]
mod tests;
