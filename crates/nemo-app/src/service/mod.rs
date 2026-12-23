use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    str::FromStr,
    sync::Arc,
};

use fs2::FileExt;

use crate::ai_contracts::{
    DIGEST_PROMPT_VERSION, ExtractedAnswerStatus, QUESTION_DRAFT_GENERATION_PROMPT_VERSION,
    QUESTION_DRAFT_GENERATION_SCHEMA_VERSION, QuestionDraftBatch, SOURCE_QUESTIONS_PROMPT_VERSION,
    SourceQuestionBatch, SourceQuestionProposal, TOPIC_SUGGESTION_PROMPT_VERSION,
    TOPIC_SUGGESTION_SCHEMA_VERSION, digest_generation_schema, digest_system_prompt,
    question_draft_generation_schema,
};
use chrono::{DateTime, NaiveDate, Utc};
use nemo_ai::LlmProvider;
#[cfg(test)]
use nemo_ai::ProviderProfile;
#[cfg(test)]
use nemo_asr::WhisperCliEngine;
use nemo_asr::{AsrEngineFactory, AsrModelLock, TranscribeSet, TranscribeSetStore, artifact_for};
#[cfg(test)]
use nemo_core::SearchHit;
use nemo_core::SearchRepository;
use nemo_core::{
    ApplicationResult, AsrEngineId, AsrModelId, AsrPreferences, AudioCaptureEngine,
    AudioCaptureOptions, AudioCaptureResult, AudioCaptureSession, AudioEngine, AudioInputDevice,
    AudioInspection, AudioNormalizationOptions, AudioNormalizationResult, AudioToolchainVersion,
    CoreError, CurrentContext, ExecutionProgress, MaterialLinkChanges, MaterialRegistration,
    NemoRepository, ProgressCallback, SelectedReference, TranscriptionDiagnostic,
    TranscriptionEngine, TranscriptionOptions, TranscriptionOutput, TranscriptionSegment,
};
use nemo_domain::digest::{
    DIGEST_SCHEMA_VERSION, DigestDraft, DigestEvidenceSource, DigestItem, DigestTimeRange,
    supports_digest_schema_version,
};
use nemo_domain::{
    AcademicYear, Course, CourseId, CourseStatus, JobId, JobState, Material, MaterialId, MediaKind,
    PageRanges, PageSelection, ProcessingFailure, ProcessingJob, ProcessingJobType, ProcessingRun,
    ProcessingRunState, ProcessingStage, ProcessingTarget, QuestionAnswerStatus, QuestionEvidence,
    QuestionId, QuestionOption, QuestionOrigin, QuestionPayload, QuestionState, QuestionType,
    QuestionVersion, QuestionVersionId, QuestionVersionReviewAction,
    QuestionVersionReviewActionKind, QuestionVersionState, QuizQuestion, QuizSessionId,
    ReviewIteration, ReviewIterationItem, ReviewIterationState, ReviewOption, RunId, RunMetadata,
    RunValidationState, Session, SessionId, SessionStatus, SourceKind, Topic, TopicRelation,
    TopicRelationKind, TopicRelationOrigin, TopicSuggestion, TopicSuggestionEvidence,
    TopicSuggestionReviewAction, TopicSuggestionReviewActionKind, TopicSuggestionState,
};
use nemo_export::{ElementCatalog, ReviewState as ExportReviewState, ReviewedDigestItem};
use nemo_media::{CpalAudioCaptureEngine, FfmpegAudioEngine};
use nemo_quiz::{
    GradedAnswer, MAX_MATERIAL_FILTER_SIZE, QuizAnswer, QuizCandidate, QuizHistorySnapshot,
    QuizPlanRecord, QuizSelectionRequest, QuizSession, QuizSessionDetails,
    build_deterministic_plan,
};
use nemo_store::SqliteStore;
use nemo_vault::{FileKind, Vault, VaultConfig};
use serde::{Deserialize, Serialize};
use sha2::{Digest as Sha2Digest, Sha256};
use uuid::Uuid;

#[cfg(test)]
use crate::digest::split_semantic_text_by_chars;
use crate::{AppError, ResourceSimilarity, digest::DigestDetailLevel};

mod academic;
mod ai;
mod ai_engine_call;
mod approved_transcript;
mod assistance_runs;
#[cfg(feature = "test-support")]
pub mod test_support;
pub use ai::{AiRunCheckpointSummary, AiRunInspection};
pub use search::{
    SearchContext, SearchIndexRebuild, SearchKind, SearchResultItem, SearchResults, SearchSelection,
};
mod audio;
mod audio_capture;
mod compaction;
mod context_targets;
pub use compaction::{
    ChunkCompaction, CompactionChecks, CompactionMode, CompactionRecord, CompactionRejection,
    CompactionSelection, SourceCompactionEntry, SourceCompactionOutcome, SourceCompactionStatus,
    UnusableCompaction,
};
mod diagnostics;
mod digest_artifact_io;
mod digest_context;
mod digest_enrichment;
mod digest_generation;
mod digest_input;
mod digest_packet_store;
mod digest_preflight;
mod digest_resume;
mod digest_review;
mod digest_review_iterations;
mod digest_review_store;
mod digest_run;
mod digest_run_location;
mod digest_source_questions;
mod digest_sources;
pub(crate) mod digest_strategy;
mod enrichment_strategy;
mod exchange;
mod pdf_extraction_reuse;
pub use exchange::{
    DocumentsExportFormat, ExchangeScope, ExportCompression, ExportDocumentsInput,
    ExportDocumentsReport, ExportPackageInput, ExportPackageReport, ImportConflict, ImportOutcome,
    ImportPackageOptions, ImportPlanReport, ImportTargetInput, PackageInspection,
    PackageOutlineNode, PreviousImport, check_export_output, documents_by_folder, human_bytes,
};
mod ingest;
mod lifecycle;
mod materials;
mod pdf_extraction;
mod processing;
mod question_accumulation;
mod question_drafts_strategy;
mod question_generation;
mod questions;
mod quiz;
mod resolvers;
mod review_iterations;
mod search;
mod sessions;
mod source_questions_strategy;
mod strategy_error;
mod topic_suggestions;
mod topic_suggestions_strategy;
mod topics;

// Helpers transversaux extraits de la façade historique du service.
mod audio_recovery;
mod audio_types;
mod diagnostic_helpers;
mod digest_prompt;
mod digest_review_support;
mod digest_storage;
mod digest_types;
mod fs_guard;
mod ingest_types;
mod question_types;
mod resource_helpers;
mod topic_types;
mod transcription_revision;
mod transcription_types;
mod workspace_types;

pub use audio_types::{
    ActiveAudioCapture, AudioCaptureOutcome, AudioCaptureRecoveryCandidate,
    AudioCaptureRecoveryIssue, AudioCaptureRecoveryOutcome, AudioCaptureRecoveryReport,
    AudioCaptureStarted, AudioInspectOutcome, AudioNormalizationOutcome, AudioResourceSummary,
};
use audio_types::{AudioCaptureManifest, RecoveryWavInfo};
pub use context_targets::{ContextNotice, ContextTarget};
#[cfg(test)]
use digest_types::TranscriptContextChunk;
use digest_types::{
    ApprovedTranscriptContext, DEFAULT_DIGEST_REVIEW_REJECTION_REASON,
    DIGEST_REVIEW_FULL_SNAPSHOT_EVERY, DigestResumeContext, DigestRunLocation,
    LoadedDigestReviewSnapshot, MAX_ADOPTED_NOTES_BYTES, MAX_DIGEST_LEXICON_TERMS,
    MAX_DIGEST_RESUME_JOB_SCAN, MAX_DIGEST_REVIEW_ARTIFACT_BYTES, MAX_DIGEST_REVIEW_CONTENT_CHARS,
    MAX_DIGEST_REVIEW_REASON_CHARS, MAX_DIGEST_RUN_DIRECTORIES, MAX_DIGEST_TEXT_SOURCE_BYTES,
    MAX_DIGEST_TRANSCRIPT_BYTES, MAX_PREPARED_PACKET_BYTES, MAX_PREPARED_PACKET_FILES,
    MAX_PREPARED_PACKET_SCAN_BYTES, PreparedDigestPacketCandidate, StoredDigestReviewDelta,
    StoredDigestReviewItem, StoredDigestReviewSnapshot,
};
pub use digest_types::{
    DigestContextChunk, DigestEvidenceCountDelta, DigestExistingRun, DigestExportCatalog,
    DigestItemChange, DigestNotesAdoptionOutcome, DigestOmittedMaterial, DigestPlanningReport,
    DigestPreparation, DigestPreparedPacket, DigestResumableRunSummary, DigestReviewDecision,
    DigestReviewDraft, DigestReviewItem, DigestReviewOutcome, DigestRunAssessment,
    DigestRunDiffOutcome, DigestRunDisposition, DigestRunMode, DigestRunOutcome,
    DigestRunPlanDecision, DigestRunPreflight, DigestRunReplacement, DigestRunSummary,
    DigestSourceCoverageDiff, DigestSourceCoverageSnapshot,
};
use fs_guard::{
    OriginalUse, changed_original_error, inspect_original, read_regular_file_limited,
    verify_material_fingerprint,
};
pub use ingest_types::{IngestOutcome, MaterialRefresh, PdfExtractionOutcome};
pub use question_types::{
    AccumulatedQuestionEntry, AccumulatedQuestionsOutcome, AnkiExportCard,
    GeneratedQuestionDraftSummary, QuestionDetails, QuestionDraftGenerationOutcome,
    QuestionListEntry, QuizStatistics,
};
pub use topic_types::{AccumulatedTopicEntry, AccumulatedTopicsOutcome, TopicSuggestionRunOutcome};
pub use transcription_types::{
    AsrModelRequirement, AsrPreflight, ExistingTranscription, PendingTranscriptionRemovals,
    TranscriptionAutomaticRepair, TranscriptionEditDraft, TranscriptionOutcome,
    TranscriptionQuarantineReconciliationOutcome, TranscriptionRecoveryReport,
    TranscriptionRevisionOutcome, TranscriptionSegmentEdit,
};
use transcription_types::{
    MAX_TRANSCRIPTION_ARTIFACT_BYTES, MAX_TRANSCRIPTION_REVISION_BYTES, StoredTranscriptionRevision,
};
pub use workspace_types::{
    CheckStatus, CourseArchiveOutcome, CourseDetails, DoctorCheck, DoctorReport,
    ProcessingJobDetails, TodaySummary,
};

use audio_recovery::{
    RecordedCleanupContext, apply_transcription_audio_bounds,
    build_transcription_quarantine_artifact, build_transcription_recovery_report,
    capture_process_is_running_nemo, find_matching_audio_capture_run, inspect_recovery_pcm16_wav,
    parse_asr_output_for_recovery, safe_regular_file_exists, validate_pcm_capture_wav,
};
use diagnostic_helpers::{error_check, ok_check};
#[cfg(test)]
use digest_prompt::split_transcription_context;
use digest_prompt::{
    build_digest_user_prompt_with_instructions, json_string_option, normalize_question_prompt,
    parts_is_empty_text, resolve_digest_chunk_evidence, validate_digest_user_instructions,
};
use digest_review_support::{
    diff_digest_items, diff_digest_source_coverage, digest_evidence_sources, digest_origin_label,
    digest_run_summary, export_reviewed_items, render_approved_digest_markdown,
    validate_digest_correction_fields, validate_digest_review_reason, validate_digest_topics,
    validate_fragment_topics, validate_review_item_ids, validate_stored_review_items,
};
use digest_storage::{DIGEST_RUN_BUSY_REASON, acquire_digest_run_lock, is_digest_run_busy};
#[cfg(test)]
use resource_helpers::split_context_text;
use resource_helpers::{
    ensure_course_accepts_operations, ensure_course_accepts_sessions,
    ensure_course_accepts_sources, ensure_pages_within, ensure_paginated, id_matches,
    ingest_outcome, material_storage_path, prefer_closest_name, safe_path_segment, slugify,
    truncate_failure_message,
};
use transcription_revision::{
    acquire_transcription_revision_lock, apply_transcription_segment_edits,
    ensure_transcription_edit_draft_is_current, load_latest_transcription_revision,
    validate_stored_transcription_revision,
};

/// Fuseau de départ du contrat, toujours configurable dans le vault.
/// Fuseau horaire livré par le fichier central des valeurs par défaut.
#[must_use]
pub fn default_timezone() -> &'static str {
    &nemo_config::defaults().app.timezone
}

/// Composition des adaptateurs et des cas d'usage.
pub struct NemoApp {
    vault: Vault,
    store: Arc<SqliteStore>,
    repository: Arc<dyn NemoRepository>,
    search_repository: Arc<dyn SearchRepository>,
    audio_engine: Arc<dyn AudioEngine>,
    audio_capture_engine: Arc<dyn AudioCaptureEngine>,
    /// Runtime ASR, résolu à la première utilisation : une commande qui ne transcrit pas
    /// (recherche, quiz, export…) n'échoue pas sur une configuration ASR invalide.
    asr_runtime: std::sync::OnceLock<AsrRuntime>,
    /// Cache utilisateur, d'où dérive la racine des modèles ASR.
    user_cache_directory: PathBuf,
    /// Configuration utilisateur, où vivent les profils techniques.
    user_config_directory: PathBuf,
    /// Empêche le rejeu ou la fabrication d'un snapshot ASR depuis une autre instance.
    asr_preflight_token: Uuid,
    /// Emplois du contexte annoncés et cible déduite pendant la commande.
    context_usage: std::sync::Mutex<context_targets::ContextUsage>,
    /// Observateur des emplois du contexte (ligne « Contexte : … » du CLI).
    context_observer: std::sync::Mutex<Option<context_targets::ContextObserver>>,
    /// Compte les pages d'un PDF (`pdfinfo`) pour valider `--pages` à l'import ;
    /// remplaçable dans les tests, qui ne disposent pas toujours de Poppler.
    pdf_page_counter: PdfPageCounter,
    /// Restes d'un arrêt brutal retirés à l'ouverture du vault (`nemo doctor` les signale).
    swept_crash_leftovers: nemo_fs::scratch::SweepReport,
    /// Hésitations retirées des transcriptions d'oral (réglage `transcript.hesitations`,
    /// posé par la CLI) : triées, en minuscules, sans doublon.
    spoken_hesitations: std::sync::RwLock<Vec<String>>,
}

/// Compteur de pages d'un PDF.
pub(crate) type PdfPageCounter = Arc<dyn Fn(&Path) -> Result<u32, AppError> + Send + Sync>;

pub(crate) fn poppler_page_counter() -> PdfPageCounter {
    Arc::new(|path: &Path| Ok(nemo_docs::pdf_page_count(path)?))
}

/// Préférences, moteur et racine des modèles ASR d'une instance.
struct AsrRuntime {
    preferences: AsrPreferences,
    /// Instance unique du moteur sélectionné au chargement des préférences.
    /// La prévalidation et l'inférence utilisent exactement le même adaptateur et le même
    /// chemin d'exécutable ; les tests peuvent injecter un faux moteur.
    engine: Arc<dyn TranscriptionEngine>,
    model_cache_root: PathBuf,
    /// Magasin des profils techniques, ouvert avec le runtime : seules les
    /// commandes ASR mettent à niveau les anciens sets.
    transcribe_sets: TranscribeSetStore,
    /// Bilan de cette mise à niveau, annoncé une fois par le premier préflight.
    set_upgrades: nemo_asr::LegacySetUpgradeReport,
    set_upgrades_announced: std::sync::atomic::AtomicBool,
}

/// Toute génération IA de l'application passe par une route nemo-ai
/// (`AiEngine::structured_route` ou moteur d'exécution) : quotas, retries,
/// cooldown et fallbacks y sont appliqués. Un adaptateur brut les contournerait,
/// il est donc refusé au lieu d'être réenveloppé ici.
fn ensure_nemo_ai_route(provider: &dyn LlmProvider) -> Result<(), AppError> {
    if provider.manages_retry_policy() {
        return Ok(());
    }
    Err(nemo_ai::LlmError::InvalidRequest(
        "le fournisseur doit être une route nemo-ai (quotas, retries et fallbacks gérés)"
            .to_owned(),
    )
    .into())
}

fn take_one<T>(mut values: Vec<T>, reference: &str, entity: &'static str) -> Result<T, CoreError> {
    if values.len() != 1 {
        return Err(CoreError::NotFound { entity, reference: reference.to_owned() });
    }
    values.pop().ok_or_else(|| CoreError::NotFound { entity, reference: reference.to_owned() })
}

#[cfg(test)]
mod digest_context_tests;
#[cfg(test)]
pub(crate) mod schema_check;
#[cfg(test)]
mod tests;
