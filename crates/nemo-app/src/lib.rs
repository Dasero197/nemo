//! Cas d'usage de Nemo : cette couche orchestre les ports et les adaptateurs.
#![forbid(unsafe_code)]

mod backup;
mod digest;
mod error;
mod service;
mod ai_operations;
mod resource_lifecycle;
mod operations;
mod use_cases;
pub use ai_operations::{
    AiOperationError, AiOperationInspection, AiOperationRecord, AiOperationState,
    AiOperationAttempt,
};
pub use resource_lifecycle::{ResourceSimilarity, compare_resource_text};

pub use backup::{
    BackupError, BackupListEntry, BackupManifestStatus, BackupOptions, BackupRestoreReport,
    BackupSummary, BackupVerification,
};
pub use digest::{
    DIGEST_PIPELINE_MANIFEST_SCHEMA_VERSION, DIGEST_REDUCE_PLAN_SCHEMA_VERSION,
    DIGEST_REDUCE_PROMPT_VERSION, DIGEST_REDUCE_TOKEN_ESTIMATOR, DIGEST_TOKEN_ESTIMATOR,
    DigestDetailLevel, DigestGenerationPlan, DigestMapExecution, DigestMapUnitStatus,
    DigestPipelineManifest, DigestPipelineStatus, DigestPipelineStore,
    DigestPipelineUnitCheckpoint, DigestPlanConfiguration, DigestReduceChild,
    DigestReduceConfiguration, DigestReduceExecution, DigestReducePlan, DigestReduceWorkUnit,
    DigestWorkUnit, DigestWorkUnitInput, build_digest_map_request, build_digest_reduce_plan,
    build_digest_reduce_request, digest_reduce_plan_schema, execute_digest_map_unit,
    execute_digest_reduce_unit, finalize_digest_fragments,
};
pub use error::AppError;
pub use operations::run_with_events;
pub use use_cases::{
    // Listes / consultations
    ArchiveQuestionInput, CreateQuestionDraftInput, DecideTopicSuggestionInput,
    DigestReviewAction, DiffDigestRunsInput, EditDigestItemInput, ListCoursesInput,
    ListQuestionsInput, ListQuizSessionsInput, ListSessionsInput,
    ListTopicSuggestionsInput, ListTopicsInput, ListYearsInput, LoadDigestReviewInput,
    ReviewDigestItemInput, ReviseQuestionInput, TopicSuggestionDecision,
    // Quiz — mutations
    AbandonQuizInput, AnswerQuizInput, FinishQuizInput, ShowQuizSessionInput, StartQuizInput,
    // Itérations de revue
    ChooseAllReviewItemsInput, ChooseReviewItemInput, CorrectReviewItemInput,
    ReopenReviewIterationInput, RespondReviewItemInput,
    StartDigestReviewIterationInput, StartTopicSuggestionReviewInput,
    // Topics — mutations
    AttachTopicToMaterialInput, AttachTopicToSessionInput, CreateTopicInput,
    DetachTopicFromMaterialInput, DetachTopicFromSessionInput,
    MergeTopicsInput, RelateTopicsInput, RenameTopicInput,
    // Ressources — mutations
    LinkMaterialInput, RemoveMaterialInput, UnlinkMaterialInput,
};
pub use nemo_core::{AudioInputConfiguration, AudioInputDevice};
pub use nemo_domain::{
    JobState, QuestionEvidence, QuestionOption, QuestionPayload, QuestionState, QuestionType,
    QuestionVersion, QuestionVersionState, QuizQuestion, ReviewIteration, ReviewIterationItem,
    ReviewIterationState, ReviewOption, TopicRelation, TopicRelationKind, TopicSuggestionState,
    short_ref_from_str,
};
pub use nemo_quiz::{
    GradedAnswer, QuizAnswer, QuizGrade, QuizHistorySnapshot, QuizSession, QuizSessionDetails,
    QuizSessionState,
};
pub use service::{
    ActiveAudioCapture, AnkiExportCard, AudioCaptureOutcome, AudioCaptureRecoveryCandidate,
    AudioResourceSummary, CourseDetails,
    AudioCaptureRecoveryIssue, AudioCaptureRecoveryOutcome, AudioCaptureRecoveryReport,
    AudioCaptureStarted, AudioInspectOutcome, AudioNormalizationOutcome, CheckStatus,
    default_timezone, DigestContextChunk, DigestEvidenceCountDelta, DigestExportCatalog,
    DigestItemChange, DigestNotesAdoptionOutcome, DigestOmittedMaterial, DigestPlanningReport,
    DigestPreparedPacket, DigestResumableRunSummary, DigestReviewDecision, DigestReviewDraft,
    DigestReviewItem, DigestReviewOutcome, DigestRunDiffOutcome, DigestRunOutcome,
    DigestRunSummary, DigestSourceCoverageDiff, DigestSourceCoverageSnapshot, DoctorCheck,
    DoctorReport, IngestOutcome, MAX_FORCED_DIGEST_JOB_ATTEMPTS, NemoApp, PdfExtractionOutcome,
    ProcessingJobDetails, QuestionDetails, QuestionListEntry, QuizStatistics, TodaySummary,
    TopicSuggestionRunOutcome, TranscriptionEditDraft, TranscriptionOutcome,
    TranscriptionRevisionOutcome, TranscriptionSegmentEdit,
};
