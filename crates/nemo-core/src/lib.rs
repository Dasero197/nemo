//! Ports et contrats indépendants des adaptateurs d'infrastructure.
#![forbid(unsafe_code)]

mod application;
mod audio;
mod audio_capture;
mod error;
pub mod logging;
mod ports;
pub mod presentation;
mod progress;
mod transcription;

pub use audio::{
    AudioEngine, AudioEnhancementPreset, AudioInspection, AudioNormalizationOptions,
    AudioNormalizationResult, AudioStreamInfo, AudioToolchainVersion,
};
pub use audio_capture::{
    AudioCaptureEngine, AudioCaptureOptions, AudioCaptureResult, AudioCaptureSession,
    AudioInputConfiguration, AudioInputDevice,
};
pub use application::{
    ApplicationFailure, ApplicationResult, CommandSuggestion, InteractionKind, InteractionRequest, OperationAction,
    OperationEvent, OperationEventBatch, OperationEventJournal, OperationEventJournalError,
    OperationEventKind, OperationEventCallback, OperationProgressSnapshot,
    OperationProgressStatus, OperationSnapshotError, DEFAULT_OPERATION_JOURNAL_EVENTS_PER_OPERATION,
    DEFAULT_OPERATION_JOURNAL_MAX_OPERATIONS,
};
pub use error::{CoreError, CoreResult};
pub use logging::{mask_credential, redact_secrets, CorrelationContext, Redacted};
pub use ports::{
    AcademicRepository, ContextRepository, CurrentContext, MaterialRegistration,
    MaterialRepository, NemoRepository, ProcessingJobRepository, QuestionRepository,
    QuizRepository, ReviewIterationRepository, SearchHit, SearchRepository, SelectedReference,
    TopicRepository,
};
pub use presentation::{
    BadgeTone, JsonRenderer, KeyValueGroup, KeyValuePair, PresentationBadge, PresentationList,
    PresentationModel, PresentationPanel, PresentationRenderer, PresentationSection,
    PresentationTable, PresentationTree, PrettyRenderer, TreeNode,
};
pub use progress::{ExecutionProgress, ExecutionProgressKind, ProgressCallback};
pub use transcription::{
    TranscriptionEngine, TranscriptionOptions, TranscriptionOutput, TranscriptionSegment,
};
