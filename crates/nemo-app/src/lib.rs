//! Cas d'usage de Nemo : cette couche orchestre les ports et les adaptateurs.
#![forbid(unsafe_code)]

mod backup;
mod error;
mod service;

pub use backup::{
    BackupError, BackupListEntry, BackupManifestStatus, BackupOptions, BackupSummary,
    BackupRestoreReport, BackupVerification,
};
pub use error::AppError;
pub use nemo_domain::{
    JobState, TopicSuggestionState, ReviewIteration, ReviewIterationItem, ReviewIterationState,
    ReviewOption, short_ref_from_str, QuestionType, QuestionOption, QuestionEvidence,
    QuestionPayload, QuestionState, QuestionVersionState, QuizQuestion, QuestionVersion,
};
pub use nemo_core::{AudioInputConfiguration, AudioInputDevice};
pub use nemo_quiz::{
    GradedAnswer, QuizAnswer, QuizGrade, QuizHistorySnapshot, QuizSession, QuizSessionDetails,
    QuizSessionState,
};
pub use service::{
    ActiveAudioCapture, AnkiExportCard, QuizStatistics, AudioCaptureOutcome, AudioCaptureRecoveryCandidate,
    AudioCaptureRecoveryIssue, AudioCaptureRecoveryOutcome, AudioCaptureRecoveryReport,
    AudioCaptureStarted, AudioInspectOutcome,
    AudioNormalizationOutcome, CheckStatus, DEFAULT_TIMEZONE, DigestContextChunk,
    DigestEvidenceCountDelta, DigestItemChange, DigestNotesAdoptionOutcome, DigestOmittedMaterial,
    DigestExportCatalog, DigestPreparedPacket, DigestReviewDecision, DigestReviewDraft, DigestReviewItem,
    DigestReviewOutcome, DigestRunDiffOutcome, DigestRunOutcome, DigestRunSummary,
    DigestSourceCoverageDiff, DigestSourceCoverageSnapshot, DoctorCheck, DoctorReport,
    IngestOutcome, NemoApp, PdfExtractionOutcome, ProcessingJobDetails, QuestionDetails,
    QuestionListEntry, TodaySummary, TranscriptionEditDraft,
    TranscriptionOutcome, TranscriptionRevisionOutcome, TranscriptionSegmentEdit,
    TopicSuggestionRunOutcome,
};
