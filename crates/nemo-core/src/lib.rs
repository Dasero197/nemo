//! Ports et contrats indépendants des adaptateurs d'infrastructure.
#![forbid(unsafe_code)]

mod audio;
mod audio_capture;
mod error;
mod ports;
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
pub use error::{CoreError, CoreResult};
pub use ports::{
    AcademicRepository, ContextRepository, CurrentContext, MaterialRegistration,
    MaterialRepository, NemoRepository, ProcessingJobRepository, QuestionRepository,
    QuizRepository, ReviewIterationRepository, SearchHit, SearchRepository, SelectedReference,
    TopicRepository,
};
pub use progress::{ExecutionProgress, ProgressCallback};
pub use transcription::{
    TranscriptionEngine, TranscriptionOptions, TranscriptionOutput, TranscriptionSegment,
};
