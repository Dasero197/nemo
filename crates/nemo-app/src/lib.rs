//! Cas d'usage de Nemo : cette couche orchestre les ports et les adaptateurs.
#![forbid(unsafe_code)]

mod ai_operations;
mod backup;
mod digest;
mod error;
mod operations;
mod resource_lifecycle;
mod service;
mod use_cases;
pub use ai_operations::{
    AiOperationAttempt, AiOperationCorrectionArtifact, AiOperationError, AiOperationEvaluation,
    AiOperationEvaluationInspection, AiOperationInspection, AiOperationIntermediateArtifact,
    AiOperationRecord, AiOperationState,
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
pub use operations::{
    OperationActionCallback, OperationContext, OperationJournalRunError, run_with_events,
    run_with_interaction_events, run_with_operation_events, run_with_operation_journal,
};
pub use service::{
    AccumulatedQuestionEntry, AccumulatedQuestionsOutcome, AccumulatedTopicEntry,
    AccumulatedTopicsOutcome, ActiveAudioCapture, AnkiExportCard, AsrPreflight,
    AudioCaptureOutcome, AudioCaptureRecoveryCandidate, AudioCaptureRecoveryIssue,
    AudioCaptureRecoveryOutcome, AudioCaptureRecoveryReport, AudioCaptureStarted,
    AudioInspectOutcome, AudioNormalizationOutcome, AudioResourceSummary, CheckStatus,
    CourseDetails, DigestContextChunk, DigestEvidenceCountDelta, DigestExportCatalog,
    DigestItemChange, DigestNotesAdoptionOutcome, DigestOmittedMaterial, DigestPlanningReport,
    DigestPreparedPacket, DigestResumableRunSummary, DigestReviewDecision, DigestReviewDraft,
    DigestReviewItem, DigestReviewOutcome, DigestRunDiffOutcome, DigestRunOutcome,
    DigestRunSummary, DigestSourceCoverageDiff, DigestSourceCoverageSnapshot, DoctorCheck,
    DoctorReport, IngestOutcome, MAX_FORCED_DIGEST_JOB_ATTEMPTS, NemoApp, PdfExtractionOutcome,
    ProcessingJobDetails, QuestionDetails, QuestionDraftGenerationOutcome, QuestionListEntry,
    QuizStatistics, TodaySummary, TopicSuggestionRunOutcome, TranscriptionAutomaticRepair,
    TranscriptionEditDraft, TranscriptionOutcome, TranscriptionQuarantineReconciliationOutcome,
    TranscriptionRecoveryReport, TranscriptionRevisionOutcome, TranscriptionSegmentEdit,
    default_timezone,
};
pub use use_cases::{
    // Quiz — mutations
    AbandonQuizInput,
    // Runs, diagnostics, rapprochements et exports
    AccumulateQuestionsInput,
    AccumulateTopicsInput,
    AdoptDigestNotesInput,
    AnswerQuizInput,
    // Cycle de vie académique et contexte
    ArchiveCourseInput,
    // Listes / consultations
    ArchiveQuestionInput,
    ArchiveSessionInput,
    ArchiveYearInput,
    // Topics — mutations
    AttachTopicToMaterialInput,
    AttachTopicToSessionInput,
    BuildDigestExportDocumentInput,
    CancelProcessingJobInput,
    // Itérations de revue
    ChooseAllReviewItemsInput,
    ChooseReviewItemInput,
    ClearCurrentContextInput,
    CompareQuestionFormulationsInput,
    CompareTopicFormulationsInput,
    CorrectAiOperationInput,
    CorrectReviewItemInput,
    CreateBackupInput,
    CreateCourseInput,
    CreateQuestionDraftInput,
    CreateSessionInput,
    CreateTopicInput,
    CreateYearInput,
    CurrentContextInput,
    CurrentReviewIterationInput,
    DecideTopicSuggestionInput,
    DetachTopicFromMaterialInput,
    DetachTopicFromSessionInput,
    DiffDigestRunsInput,
    DigestReviewAction,
    DigestRunDiagnosticsInput,
    // Captures et corrections de transcription
    DiscardAudioCaptureInput,
    DoctorInput,
    EditDigestItemInput,
    ExportAnkiCardsInput,
    ExtractPdfInput,
    FindInput,
    FinishQuizInput,
    GenerateQuestionDraftsInput,
    // Ingestion, recherche, traitements et diagnostics
    IngestAddInput,
    InspectAudioInput,
    InspectDigestPlanInput,
    // Ressources — mutations
    LinkMaterialInput,
    ListAiOperationsInput,
    ListArchivedMaterialsInput,
    ListAudioCaptureRecoveriesInput,
    ListAudioInputDevicesInput,
    // Audio
    ListAudioResourcesInput,
    ListBackupsInput,
    ListCoursesInput,
    ListMaterialsInput,
    ListProcessingJobsInput,
    ListQuestionVersionsInput,
    ListQuestionsInput,
    ListQuizSessionsInput,
    ListResumableDigestRunsInput,
    ListReviewIterationHistoryInput,
    ListSessionsInput,
    ListTopicRelationsInput,
    ListTopicSuggestionsInput,
    ListTopicsInput,
    ListYearsInput,
    LoadDigestExportCatalogInput,
    LoadDigestReviewInput,
    LoadTranscriptionEditDraftInput,
    MAX_DIGEST_USER_INSTRUCTIONS_BYTES,
    MergeTopicsInput,
    NormalizeAudioInput,
    PrepareDigestContextInput,
    QuizStatisticsInput,
    RebuildSearchIndexInput,
    ReconcileTranscriptionQuarantineInput,
    RecoverAudioCaptureInput,
    RecoverTranscriptionInput,
    RelateTopicsInput,
    RemoveMaterialInput,
    RenameCourseInput,
    RenameSessionInput,
    RenameTopicInput,
    RenameYearInput,
    ReopenReviewIterationInput,
    ResolveCourseForContextInput,
    ResolveSessionForContextInput,
    ResolveTranscriptionForMaterialInput,
    RespondReviewItemInput,
    RestoreBackupInput,
    ResumeDigestRunInput,
    RetryAiOperationInput,
    RetryProcessingJobInput,
    ReviewDigestItemInput,
    ReviseQuestionInput,
    RunDigestInput,
    SaveTranscriptionRevisionInput,
    SelectDigestRunInput,
    SetCourseTranscriptionProfileInput,
    ShowAiOperationInput,
    ShowCourseDetailsInput,
    ShowCourseInput,
    ShowMaterialInput,
    ShowProcessingJobInput,
    ShowQuestionInput,
    ShowQuizSessionInput,
    ShowSessionInput,
    ShowYearInput,
    StartDigestReviewIterationInput,
    StartQuestionReviewIterationInput,
    StartQuizInput,
    StartTopicSuggestionReviewInput,
    SuggestTopicsForSessionInput,
    TodayInput,
    TopicSuggestionDecision,
    TranscribeAudioInput,
    UnlinkMaterialInput,
    UseReferenceInput,
    UseYearInput,
    VerifyBackupInput,
    VerifyBackupPathInput,
};
