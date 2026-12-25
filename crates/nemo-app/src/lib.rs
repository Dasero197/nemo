//! Cas d'usage de Nemo : cette couche orchestre les ports et les adaptateurs.
#![forbid(unsafe_code)]

mod ai_contracts;
mod ai_workload;
mod backup;
mod cleanup;
mod digest;
mod error;
pub mod external_resources;
mod operations;
mod privacy_lock;
mod reference_match;
mod resource_lifecycle;
mod service;
mod storage;
mod use_cases;
pub mod voice_enhancement;
pub use resource_lifecycle::{ResourceSimilarity, compare_resource_text};

pub use ai_workload::{
    AiWorkload, DEFAULT_CONFIRM_AMPLIFICATION, DEFAULT_CONFIRM_CALLS, DEFAULT_WARN_AMPLIFICATION,
    DEFAULT_WARN_CALLS, MIN_CALLS_FOR_AMPLIFICATION, WorkloadAssessment, WorkloadLevel,
    WorkloadReason, WorkloadRecord, WorkloadThresholds,
};
pub use backup::{
    BackupError, BackupListEntry, BackupManifestStatus, BackupOptions, BackupPruneReport,
    BackupRemoveReport, BackupRestoreReport, BackupSummary, BackupVerification,
};
pub use cleanup::{
    apply_audio_normalization_cleanup, apply_audio_normalization_l2,
    audio_normalization_cleanup_inventory, quarantine_paid_ai_result,
    restore_audio_normalization_l2, restore_quarantined_ai_result,
    verify_audio_normalization_reproduction,
};
pub use digest::{DIGEST_REDUCE_PROMPT_VERSION, DigestDetailLevel};
pub use error::AppError;
pub use nemo_core::{AudioInputConfiguration, AudioInputDevice};
pub use nemo_domain::{
    JobState, QuestionEvidence, QuestionOption, QuestionPayload, QuestionState, QuestionType,
    QuestionVersion, QuestionVersionState, QuizQuestion, ReviewIteration, ReviewIterationItem,
    ReviewIterationState, ReviewOption, TopicRelation, TopicRelationKind, TopicSuggestionState,
    short_ref_from_str,
};
pub use nemo_package::{SecretString, is_encrypted as package_is_encrypted};
pub use nemo_quiz::{
    GradedAnswer, QuizAnswer, QuizGrade, QuizHistorySnapshot, QuizSession, QuizSessionDetails,
    QuizSessionState, selection_rule_problem,
};
pub use nemo_search::Proximity as SearchProximity;
pub use nemo_store::AudioNormalizationCleanupRecord;
pub use operations::{
    OperationActionCallback, OperationContext, OperationJournalRunError, run_with_events,
    run_with_interaction_events, run_with_operation_events, run_with_operation_journal,
};
/// Montages hors processus pour les tests des couches supérieures (activés par
/// la fonctionnalité `test-support`, jamais dans le binaire livré).
#[cfg(feature = "test-support")]
pub use service::test_support;
pub use service::{
    AccumulatedQuestionEntry, AccumulatedQuestionsOutcome, AccumulatedTopicEntry,
    AccumulatedTopicsOutcome, ActiveAudioCapture, AiRunCheckpointSummary, AiRunInspection,
    AnkiExportCard, AsrModelRequirement, AsrPreflight, AudioCaptureOutcome,
    AudioCaptureRecoveryCandidate, AudioCaptureRecoveryIssue, AudioCaptureRecoveryOutcome,
    AudioCaptureRecoveryReport, AudioCaptureStarted, AudioInspectOutcome,
    AudioNormalizationOutcome, AudioResourceSummary, CheckStatus, ChunkCompaction,
    CompactionChecks, CompactionMode, CompactionRecord, CompactionRejection, CompactionSelection,
    ContextNotice, ContextTarget, CourseArchiveOutcome, CourseDetails, DigestContextChunk,
    DigestEvidenceCountDelta, DigestExistingRun, DigestExportCatalog, DigestItemChange,
    DigestNotesAdoptionOutcome, DigestOmittedMaterial, DigestPlanningReport, DigestPreparation,
    DigestPreparedPacket, DigestResumableRunSummary, DigestReviewDecision, DigestReviewDraft,
    DigestReviewItem, DigestReviewOutcome, DigestRunAssessment, DigestRunDiffOutcome,
    DigestRunDisposition, DigestRunMode, DigestRunOutcome, DigestRunPlanDecision,
    DigestRunPreflight, DigestRunReplacement, DigestRunSummary, DigestSourceCoverageDiff,
    DigestSourceCoverageSnapshot, DoctorCheck, DoctorReport, DocumentsExportFormat, ExchangeScope,
    ExistingTranscription, ExportCompression, ExportDocumentsInput, ExportDocumentsReport,
    ExportPackageInput, ExportPackageReport, ImportConflict, ImportOutcome, ImportPackageOptions,
    ImportPlanReport, ImportTargetInput, IngestOutcome, MaterialRefresh, NemoApp,
    PackageInspection, PackageOutlineNode, PdfExtractionOutcome, PendingTranscriptionRemovals,
    PreviousImport, ProcessingJobDetails, QuestionDetails, QuestionDraftGenerationOutcome,
    QuestionListEntry, QuizStatistics, SearchContext, SearchIndexRebuild, SearchKind,
    SearchResultItem, SearchResults, SearchSelection, SourceCompactionEntry,
    SourceCompactionOutcome, SourceCompactionStatus, TodaySummary, TopicSuggestionRunOutcome,
    TranscriptionAutomaticRepair, TranscriptionEditDraft, TranscriptionOutcome,
    TranscriptionQuarantineReconciliationOutcome, TranscriptionRecoveryReport,
    TranscriptionRevisionOutcome, TranscriptionSegmentEdit, UnusableCompaction,
    check_export_output, default_timezone, documents_by_folder, human_bytes,
};
pub use storage::{
    StorageCategory, StorageInput, StorageLocation, StorageReport, StorageUsage, StorageVault,
    inspect_storage,
};
pub use use_cases::{
    // Quiz — mutations
    AbandonQuizInput,
    // Runs, diagnostics, rapprochements et exports
    AccumulateQuestionsInput,
    AccumulateTopicsInput,
    ActiveJobsOnArchive,
    AddTopicAliasInput,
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
    CompactSourcesInput,
    CompareQuestionFormulationsInput,
    CompareTopicFormulationsInput,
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
    EndCourseInput,
    ExportAnkiCardsInput,
    ExtractPdfInput,
    FinishQuizInput,
    GenerateQuestionDraftsInput,
    // Ingestion, recherche, traitements et diagnostics
    IngestAddInput,
    InspectAudioInput,
    InspectDigestPlanInput,
    // Ressources — mutations
    LinkMaterialInput,
    ListAiRunsInput,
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
    RefreshMaterialInput,
    RelateTopicsInput,
    RemoveMaterialInput,
    RemoveTopicAliasInput,
    RenameCourseInput,
    RenameSessionInput,
    RenameTopicInput,
    RenameYearInput,
    ReopenCourseInput,
    ReopenReviewIterationInput,
    ResolveCourseForContextInput,
    ResolveSessionForContextInput,
    ResolveTranscriptionForMaterialInput,
    RespondReviewItemInput,
    RestoreBackupInput,
    ResumeDigestRunInput,
    RetryProcessingJobInput,
    ReviewDigestItemInput,
    ReviseQuestionInput,
    RunDigestInput,
    SaveTranscriptionRevisionInput,
    SearchInput,
    SelectDigestRunInput,
    SetContextInput,
    SetCourseTranscriptionProfileInput,
    ShowAiRunInput,
    ShowCourseDetailsInput,
    ShowCourseInput,
    ShowMaterialInput,
    ShowProcessingJobInput,
    ShowQuestionInput,
    ShowQuizSessionInput,
    ShowSessionInput,
    ShowSourceCompactionsInput,
    ShowYearInput,
    StartDigestReviewIterationInput,
    StartQuestionReviewIterationInput,
    StartQuizInput,
    StartTopicSuggestionReviewInput,
    SuggestTopicsForSessionInput,
    TodayInput,
    TopicSuggestionDecision,
    TranscribeAudioInput,
    UnarchiveSessionInput,
    UnlinkMaterialInput,
    UnrelateTopicsInput,
    UseReferenceInput,
    UseYearInput,
    VerifyBackupInput,
    VerifyBackupPathInput,
};
