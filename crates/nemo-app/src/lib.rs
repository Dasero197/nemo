//! Cas d'usage de Nemo : cette couche orchestre les ports et les adaptateurs.
#![forbid(unsafe_code)]

mod error;
mod service;

pub use error::AppError;
pub use nemo_domain::{JobState, short_ref_from_str};
pub use nemo_core::{AudioInputConfiguration, AudioInputDevice};
pub use service::{
    ActiveAudioCapture, AudioCaptureOutcome, AudioCaptureRecoveryCandidate,
    AudioCaptureRecoveryIssue, AudioCaptureRecoveryOutcome, AudioCaptureRecoveryReport,
    AudioCaptureStarted, AudioInspectOutcome,
    AudioNormalizationOutcome, CheckStatus, DEFAULT_TIMEZONE, DoctorCheck, DoctorReport,
    IngestOutcome, NemoApp, ProcessingJobDetails, TodaySummary, TranscriptionEditDraft,
    TranscriptionOutcome, TranscriptionRevisionOutcome, TranscriptionSegmentEdit,
};
