//! Ports et contrats indépendants des adaptateurs d'infrastructure.
#![forbid(unsafe_code)]

mod application;
mod asr;
mod audio;
mod audio_capture;
mod audio_preferences;
mod error;
mod exchange;
pub mod logging;
mod ports;
pub mod presentation;
mod progress;
mod publish;
mod transcription;

pub use application::{
    ApplicationFailure, ApplicationResult, CommandSuggestion,
    DEFAULT_OPERATION_JOURNAL_EVENTS_PER_OPERATION, DEFAULT_OPERATION_JOURNAL_MAX_OPERATIONS,
    InteractionKind, InteractionRequest, OperationAction, OperationEvent, OperationEventBatch,
    OperationEventCallback, OperationEventJournal, OperationEventJournalError, OperationEventKind,
    OperationProgressSnapshot, OperationProgressStatus, OperationSnapshotError,
};
pub use asr::{
    AsrEngineId, AsrEngineRequest, AsrIdentifierError, AsrModelId, AsrPreferences,
    ModelArtifactFormat, REMOTE_SEGMENT_SECONDS_RANGE, ResolvedModelArtifact,
    validate_existing_profile_id, validate_language, validate_profile_id,
};
pub use audio::{
    AudioEngine, AudioEnhancementPreset, AudioInspection, AudioNormalizationOptions,
    AudioNormalizationResult, AudioStreamInfo, AudioToolchainVersion, DeepFilterSettings,
    RnnoiseModel, RnnoiseSettings, VoiceEnhancement, VoiceEnhancementMethod, VoiceEnhancementTool,
};
pub use audio_capture::{
    AudioCaptureEngine, AudioCaptureOptions, AudioCaptureResult, AudioCaptureSession,
    AudioInputConfiguration, AudioInputDevice,
};
pub use audio_preferences::{
    AUDIO_DEEP_FILTER_ATTENUATION_KEY, AUDIO_DEEP_FILTER_POST_FILTER_KEY, AUDIO_PROFILE_KEY,
    AUDIO_RNNOISE_MIX_PERCENT_KEY, AUDIO_RNNOISE_MODEL_KEY, AUDIO_VOICE_ENHANCEMENT_KEY,
    AudioPreferences, audio_profile_name, parse_audio_profile, voice_enhancement_name,
};
pub use error::{CURRENT_COURSE_REFERENCE, CURRENT_SESSION_REFERENCE, CoreError, CoreResult};
pub use exchange::{
    EntityOrigin, ExchangeApplied, ExchangeBatch, ExchangeRepository, ExchangeRow, ExchangeTable,
    ImportedPackage, exchange_row_key,
};
pub use logging::{CorrelationContext, Redacted, mask_credential, redact_secrets};
pub use ports::{
    AcademicRepository, ContextRepository, CurrentContext, MAX_SEARCH_HITS, MaterialLinkChanges,
    MaterialRegistration, MaterialRepository, NemoRepository, ProcessingJobRepository,
    QuestionRepository, QuizRepository, ReviewIterationRepository, SearchHit, SearchRepository,
    SelectedReference, TopicRepository,
};
pub use presentation::{
    BadgeTone, JsonRenderer, KeyValueGroup, KeyValuePair, PresentationBadge, PresentationList,
    PresentationModel, PresentationPanel, PresentationRenderer, PresentationSection,
    PresentationTable, PresentationTree, PrettyRenderer, TreeNode, count_noun, format_count,
    format_instant, format_size_bytes,
};
pub use progress::{ExecutionProgress, ExecutionProgressKind, ProgressCallback};
pub use publish::publish_file_new;
pub use transcription::{
    AuxiliaryFile, EngineInvocation, PromptDelivery, RemoteModelIdentity, SegmentDisposition,
    TranscriptCleanupReport, TranscriptionDiagnostic, TranscriptionEngine, TranscriptionOptions,
    TranscriptionOutput, TranscriptionSegment,
};
