//! Ports et contrats indépendants des adaptateurs d'infrastructure.
#![forbid(unsafe_code)]

mod audio;
mod error;
mod ports;
mod progress;
mod transcription;

pub use audio::{
    AudioEngine, AudioInspection, AudioNormalizationOptions, AudioNormalizationResult,
    AudioStreamInfo, AudioToolchainVersion,
};
pub use error::{CoreError, CoreResult};
pub use progress::{ExecutionProgress, ProgressCallback};
pub use transcription::{TranscriptionEngine, TranscriptionOptions, TranscriptionOutput, TranscriptionSegment};
pub use ports::{
    AcademicRepository, ContextRepository, CurrentContext, MaterialRegistration,
    MaterialRepository, NemoRepository, ProcessingJobRepository, SearchHit, SearchRepository,
    SelectedReference,
};
