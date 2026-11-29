use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    str::FromStr,
    sync::Arc,
};

use fs2::FileExt;

use chrono::{DateTime, NaiveDate, Utc};
use nemo_asr::WhisperCliEngine;
use nemo_core::{
    ApplicationResult, AudioCaptureEngine, AudioCaptureOptions, AudioCaptureResult,
    AudioCaptureSession, AudioEngine, AudioInputDevice, AudioInspection, AudioNormalizationOptions,
    AudioNormalizationResult, AudioToolchainVersion, CoreError, CurrentContext, ExecutionProgress,
    MaterialRegistration, NemoRepository, ProgressCallback, SelectedReference, TranscriptionEngine,
    TranscriptionOptions, TranscriptionOutput, TranscriptionSegment,
};
use nemo_core::{SearchHit, SearchRepository};
use nemo_domain::{
    AcademicYear, Course, CourseId, CourseStatus, JobId, JobState, Material, MaterialId, MediaKind,
    ProcessingFailure, ProcessingJob, ProcessingJobType, ProcessingRun, ProcessingRunState,
    ProcessingStage, ProcessingTarget, QuestionEvidence, QuestionId, QuestionOption,
    QuestionPayload, QuestionState, QuestionType, QuestionVersion, QuestionVersionId,
    QuestionVersionReviewAction, QuestionVersionReviewActionKind, QuestionVersionState,
    QuizQuestion, QuizSessionId, ReviewIteration, ReviewIterationItem, ReviewIterationState,
    ReviewOption, RunId, RunMetadata, RunValidationState, Session, SessionId, SessionStatus,
    SourceKind, Topic, TopicRelation, TopicRelationKind, TopicRelationOrigin, TopicSuggestion,
    TopicSuggestionEvidence, TopicSuggestionReviewAction, TopicSuggestionReviewActionKind,
    TopicSuggestionState,
};
use nemo_export::{ElementCatalog, ReviewState as ExportReviewState, ReviewedDigestItem};
use nemo_llm::{
    AdaptiveUsageRecord, BudgetEngine, CanonicalPrompt, DIGEST_PROMPT_VERSION,
    DIGEST_SCHEMA_VERSION, DigestDraft, DigestEvidenceSource, DigestItem, DigestTimeRange,
    LlmProvider, ManagedProvider, ProviderProfile, ProviderRuntimeManager,
    QUESTION_DRAFT_GENERATION_PROMPT_VERSION, QUESTION_DRAFT_GENERATION_SCHEMA_VERSION,
    QuestionDraftBatch, StructuredRequest, TOPIC_SUGGESTION_PROMPT_VERSION,
    TOPIC_SUGGESTION_SCHEMA_VERSION, TopicSuggestionDraft, account_structured_request,
    digest_schema, digest_system_prompt, percentile_stats, question_draft_generation_prompt,
    question_draft_generation_schema, supports_digest_schema_version,
};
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
use crate::{
    AppError, ResourceSimilarity,
    ai_operations::{
        AiOperationError, AiOperationInspection, AiOperationRecord, AiOperationState,
        AiOperationStore,
    },
    digest::{
        DIGEST_MAP_REDUCE_ORCHESTRATOR_VERSION, DigestDetailLevel, DigestGenerationMode,
        DigestMapReduceInput, DigestPipelineStore, DigestPlanConfiguration,
        DigestReduceConfiguration, build_digest_generation_plan_for_safe_requests,
        estimate_work_unit_tokens_for_profile, execute_digest_map_reduce,
        is_digest_output_truncation, select_digest_generation_mode,
        validate_existing_digest_reduce_checkpoints,
    },
};

mod academic;
mod ai;
mod audio;
mod audio_capture;
mod diagnostics;
mod digest_artifacts;
mod digest_context;
mod digest_generation;
mod digest_resume;
mod digest_review;
mod ingest;
mod lifecycle;
mod materials;
mod processing;
mod questions;
mod quiz;
mod resolvers;
mod sessions;
mod topics;

// Helpers transversaux extraits de la façade historique du service.
mod audio_recovery;
mod diagnostic_helpers;
mod digest_calibration;
mod digest_prompt;
mod digest_review_support;
mod digest_storage;
mod resource_helpers;
mod transcription_revision;

use audio_recovery::{
    capture_process_is_running_nemo, find_matching_audio_capture_run, inspect_recovery_pcm16_wav,
    safe_regular_file_exists, validate_pcm_capture_wav,
};
use diagnostic_helpers::{error_check, ok_check};
#[cfg(test)]
use digest_calibration::digest_calibration_path;
use digest_calibration::{
    apply_digest_calibration, collect_digest_usage_records, persist_digest_calibration_records,
    read_digest_calibration,
};
#[cfg(test)]
use digest_prompt::split_transcription_context;
use digest_prompt::{
    build_digest_user_prompt, build_digest_user_prompt_with_detail_level,
    build_topic_suggestion_user_prompt, digest_run_options_match, json_string_option,
    normalize_question_prompt, parts_is_empty_text,
};
use digest_review_support::{
    diff_digest_items, diff_digest_source_coverage, digest_evidence_sources, digest_run_summary,
    export_reviewed_items, render_approved_digest_markdown, validate_digest_correction_fields,
    validate_digest_review_reason, validate_digest_topics, validate_review_item_ids,
    validate_stored_review_items,
};
use digest_storage::{acquire_digest_run_lock, copy_digest_pipeline_directory};
#[cfg(test)]
use resource_helpers::split_context_text;
use resource_helpers::{
    id_matches, ingest_outcome, material_storage_path, safe_path_segment, slugify,
    truncate_failure_message,
};
use transcription_revision::{
    apply_transcription_segment_edits, load_latest_transcription_revision,
    validate_stored_transcription_revision,
};

/// Fuseau de départ du contrat, toujours configurable dans le vault.
/// Fuseau horaire livré par le fichier central des valeurs par défaut.
#[must_use]
pub fn default_timezone() -> &'static str {
    &nemo_config::defaults().app.timezone
}

/// Plafond absolu des tentatives d'un job digest, même avec `--force`.
pub const MAX_FORCED_DIGEST_JOB_ATTEMPTS: u32 = 15;

/// Niveau d'un contrôle doctor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Ok,
    /// Le contrôle dépend d'une ressource qui n'a pas encore été configurée.
    NotConfigured,
    OptionalMissing,
    Warning,
    Error,
}

/// Résultat d'un contrôle de diagnostic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DoctorCheck {
    pub name: String,
    pub status: CheckStatus,
    pub detail: String,
}

/// Ensemble des contrôles doctor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DoctorReport {
    pub version: String,
    pub full: bool,
    pub checks: Vec<DoctorCheck>,
}
impl DoctorReport {
    /// Indique si un contrôle bloquant a échoué.
    #[must_use]
    pub fn has_errors(&self) -> bool {
        self.checks.iter().any(|item| item.status == CheckStatus::Error)
    }
}

/// Résultat normalisé d'une génération de digest, quel que soit son mode.
type DigestGenerationResult = (DigestDraft, Option<nemo_llm::TokenUsage>, usize, u32, Vec<String>);

/// Résumé local, sans IA, de la journée.
#[derive(Debug, Clone, Serialize)]
pub struct TodaySummary {
    pub date: NaiveDate,
    pub active_year: Option<String>,
    pub current_context: CurrentContext,
    pub current_course: Option<String>,
    pub current_session: Option<String>,
    pub recent_sessions: Vec<Session>,
}

/// Vue métier complète d'un cours avec ses informations de séances actives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CourseDetails {
    pub course: Course,
    pub active_session_count: usize,
}

/// Résultat d'import d'une ressource sans écrasement de l'original.
#[derive(Debug, Clone, Serialize)]
pub struct IngestOutcome {
    pub material: Material,
    pub created: bool,
    pub session_linked: bool,
}

/// Entrée de liste des ressources audio, indépendante du rendu CLI.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AudioResourceSummary {
    pub material: Material,
    pub session_ids: Vec<SessionId>,
}

/// Résumé de la préparation d'une capture audio locale.
#[derive(Debug, Clone, Serialize)]
pub struct AudioCaptureStarted {
    pub capture_id: String,
    pub job_reference: String,
    pub run_id: String,
    pub course_name: String,
    pub session_title: String,
    pub session_reference: String,
    pub source_kind: String,
    pub device: AudioInputDevice,
    pub manifest_path: String,
}

/// Session de capture active, gardée opaque hors de la couche applicative.
pub struct ActiveAudioCapture {
    session: Option<Box<dyn AudioCaptureSession>>,
    manifest: AudioCaptureManifest,
}

/// Résultat de la finalisation puis de l'import d'une capture audio.
#[derive(Debug, Clone, Serialize)]
pub struct AudioCaptureOutcome {
    pub capture_id: String,
    pub job: ProcessingJob,
    pub run: ProcessingRun,
    pub audio: AudioCaptureResult,
    pub ingest: IngestOutcome,
    pub manifest_path: String,
}

/// Rapport de découverte des artefacts de capture qui nécessitent une décision explicite.
#[derive(Debug, Clone, Serialize)]
pub struct AudioCaptureRecoveryReport {
    pub candidates: Vec<AudioCaptureRecoveryCandidate>,
    pub issues: Vec<AudioCaptureRecoveryIssue>,
}

/// Capture partielle ou finalisée qui peut être inspectée avant import.
#[derive(Debug, Clone, Serialize)]
pub struct AudioCaptureRecoveryCandidate {
    pub capture_id: String,
    pub manifest_state: String,
    pub artifact_kind: String,
    pub artifact_path: String,
    pub session_id: String,
    pub session_title: String,
    pub source_kind: String,
    pub started_at: String,
    pub device_name: String,
    pub sample_rate_hz: u32,
    pub channels: u16,
    pub frames_recoverable: u64,
    pub duration_ms: u64,
    pub size_bytes: u64,
    pub job_reference: String,
    pub job_state: Option<String>,
    pub recoverable: bool,
    pub warning: Option<String>,
}

/// Problème localisé pendant le balayage des répertoires de capture.
#[derive(Debug, Clone, Serialize)]
pub struct AudioCaptureRecoveryIssue {
    pub capture_id: String,
    pub message: String,
}

/// Résultat d'un import explicite d'une capture après récupération.
#[derive(Debug, Clone, Serialize)]
pub struct AudioCaptureRecoveryOutcome {
    pub capture_id: String,
    pub recovered_from_partial: bool,
    pub frames_recovered: u64,
    pub duration_ms: u64,
    pub ingest: IngestOutcome,
    pub manifest_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AudioCaptureManifest {
    schema_version: u32,
    artifact_kind: String,
    capture_id: String,
    state: String,
    session_id: String,
    session_title: String,
    course_id: String,
    source_kind: String,
    started_at: String,
    updated_at: String,
    process_id: u32,
    job_id: String,
    run_id: String,
    device_id: Option<String>,
    device_name: String,
    sample_rate_hz: u32,
    channels: u16,
    input_sample_format: String,
    partial_path: String,
    ready_path: String,
    manifest_path: String,
    frames_written: u64,
    duration_ms: Option<u64>,
    size_bytes: Option<u64>,
    sha256: Option<String>,
    material_id: Option<String>,
    material_path: Option<String>,
    failure: Option<String>,
}

/// Détail d'un job et de l'historique ordonné de ses tentatives.
#[derive(Debug, Clone, Serialize)]
pub struct ProcessingJobDetails {
    pub job: ProcessingJob,
    pub runs: Vec<ProcessingRun>,
}

/// Ligne de consultation de la banque de questions, avec l'état de la version la plus récente.
#[derive(Debug, Clone, Serialize)]
pub struct QuestionListEntry {
    pub question: QuizQuestion,
    pub latest_version_no: Option<u32>,
    pub latest_version_state: Option<QuestionVersionState>,
    pub latest_prompt: Option<String>,
}

/// Résultat de génération de questions candidates depuis un digest revu.
#[derive(Debug, Clone, Serialize)]
pub struct QuestionDraftGenerationOutcome {
    pub generation_id: String,
    pub digest_run_reference: String,
    pub session_id: String,
    pub session_title: String,
    pub course_reference: String,
    pub provider_profile_id: String,
    pub provider_kind: String,
    pub model: String,
    pub max_questions: usize,
    pub generated_count: usize,
    pub duplicate_count: usize,
    pub questions: Vec<GeneratedQuestionDraftSummary>,
    pub manifest_path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct GeneratedQuestionDraftSummary {
    pub question_reference: String,
    pub version_reference: String,
    pub question_type: String,
    pub prompt: String,
}

/// Détail d'une question et de l'intégralité de ses versions immuables (plus récente en premier).
#[derive(Debug, Clone, Serialize)]
pub struct QuestionDetails {
    pub question: QuizQuestion,
    pub versions: Vec<QuestionVersion>,
}

/// Carte dérivée d'une question active approuvée, destinée à l'import TSV Anki.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AnkiExportCard {
    pub front: String,
    pub back: String,
    pub tags: Vec<String>,
}

/// Statistiques déterministes calculées uniquement depuis les sessions terminées.
#[derive(Debug, Clone, Serialize)]
pub struct QuizStatistics {
    pub course_id: CourseId,
    pub course_name: String,
    pub topics: Vec<Topic>,
    pub history: QuizHistorySnapshot,
    pub sessions: Vec<QuizSession>,
}

/// Inspection audio d'une ressource déjà importée dans le vault.
#[derive(Debug, Clone, Serialize)]
pub struct AudioInspectOutcome {
    pub material_id: MaterialId,
    pub original_name: String,
    pub inspection: AudioInspection,
}

/// Résultat d'une normalisation audio reliée à son job et à son run.
#[derive(Debug, Clone, Serialize)]
pub struct AudioNormalizationOutcome {
    pub material_id: MaterialId,
    pub job: ProcessingJob,
    pub run: ProcessingRun,
    pub output_path: String,
    pub output_sha256: String,
    pub output_size_bytes: u64,
    pub audio: AudioNormalizationResult,
}

/// Résultat d'une extraction PDF reliée à son job, son run et à la ressource source.
#[derive(Debug, Clone, Serialize)]
pub struct PdfExtractionOutcome {
    pub material_id: MaterialId,
    pub job: ProcessingJob,
    pub run: ProcessingRun,
    pub output_path: String,
    pub output_sha256: String,
    pub output_size_bytes: u64,
    pub extraction: nemo_docs::ExtractionOutput,
}

/// Résultat d'une transcription reliée à son job, son run et ses sources.
#[derive(Debug, Clone, Serialize)]
pub struct TranscriptionOutcome {
    pub material_id: MaterialId,
    pub job: ProcessingJob,
    pub run: ProcessingRun,
    pub normalized_audio_path: String,
    pub raw_output_path: String,
    pub raw_output_sha256: String,
    pub raw_output_size_bytes: u64,
    pub transcript_path: String,
    pub transcript_sha256: String,
    pub transcript_size_bytes: u64,
    pub model_sha256: String,
    pub model_size_bytes: u64,
    pub audio_duration_ms: u64,
    pub transcription: TranscriptionOutput,
}

/// Données proposées à l'éditeur. Les horodatages sont affichés pour le contexte,
/// mais doivent rester strictement identiques lors de l'enregistrement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptionSegmentEdit {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    pub speaker_label: Option<String>,
    pub confidence: Option<f32>,
}

/// Brouillon chargé depuis le run brut ou sa dernière révision approuvée.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptionEditDraft {
    pub job_reference: String,
    pub run_reference: String,
    pub run_id: String,
    pub material_id: String,
    pub transcript_path: String,
    pub transcript_sha256: String,
    pub parent_revision_id: Option<String>,
    pub detected_language: Option<String>,
    pub segments: Vec<TranscriptionSegmentEdit>,
}

/// Résultat de la création d'une révision de transcription immuable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TranscriptionRevisionOutcome {
    pub revision_id: String,
    pub parent_revision_id: Option<String>,
    pub run_id: String,
    pub revision_path: String,
    pub revision_sha256: String,
    pub revision_size_bytes: u64,
    pub segment_count: usize,
    pub review_state: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct StoredTranscriptionRevision {
    schema_version: u32,
    artifact_kind: String,
    revision_id: String,
    created_at: String,
    review_state: String,
    source_run_id: String,
    source_transcript_path: String,
    source_transcript_sha256: String,
    material_id: String,
    parent_revision_id: Option<String>,
    detected_language: Option<String>,
    segments: Vec<TranscriptionSegment>,
}

/// Extrait de contexte avec provenance et intervalle source explicites.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestContextChunk {
    pub chunk_id: String,
    pub source_id: String,
    pub source_kind: String,
    pub source_title: String,
    pub source_media_kind: String,
    /// `pdf_page`, `text_file` ou `approved_transcript`.
    pub source_format: String,
    pub source_revision_id: Option<String>,
    pub page_number: Option<u32>,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub content: String,
}

/// Paquet déterministe préparé pour une génération IA ultérieure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestPreparedPacket {
    pub schema_version: u32,
    pub packet_id: String,
    pub session_id: String,
    pub session_title: String,
    pub created_at: String,
    pub chunks: Vec<DigestContextChunk>,
    pub lexicon_terms: Vec<String>,
    pub omitted_materials: Vec<DigestOmittedMaterial>,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestOmittedMaterial {
    pub source_id: String,
    pub title: String,
    pub media_kind: String,
    pub reason: String,
    pub explicitly_excluded: bool,
}

#[derive(Debug, Clone)]
struct PreparedDigestPacketCandidate {
    created_at: DateTime<chrono::FixedOffset>,
    packet_id: String,
    relative_path: String,
    sha256: String,
}

/// Résultat d'une génération immuable, toujours proposé à la revue humaine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestRunOutcome {
    pub job_id: String,
    pub job_reference: String,
    pub run_id: String,
    pub run_reference: String,
    pub session_id: String,
    pub session_title: String,
    pub packet_id: String,
    pub provider_profile_id: String,
    pub provider_kind: String,
    pub model: String,
    /// Profils ayant effectivement produit une réponse pendant ce run.
    pub provider_profiles_used: Vec<String>,
    pub item_count: usize,
    pub review_state: String,
    pub digest_path: String,
    pub raw_response_path: String,
    pub request_path: String,
    pub manifest_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestPlanningReport {
    pub packet_id: String,
    pub packet_sha256: String,
    pub provider_profile_id: String,
    pub model: String,
    pub tokenizer_id: String,
    pub tokenizer_uncertainty_percent: u8,
    pub generation_mode: String,
    pub decision_reason: String,
    pub prompt_accounting: nemo_llm::PromptComponentAccounting,
    pub budgets: nemo_llm::ProviderDigestTokenBudgets,
    pub map_plan: crate::DigestGenerationPlan,
    pub reduce_policy: String,
}

/// Résumé d'un run Map-Reduce dont les checkpoints peuvent être repris.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestResumableRunSummary {
    pub job_reference: String,
    pub run_id: String,
    pub run_reference: String,
    pub session_id: String,
    pub job_state: String,
    pub run_state: String,
    pub map_checkpoint_state: String,
    pub provider_profile_id: String,
    pub model: String,
    pub packet_id: String,
    pub map_unit_count: usize,
    pub map_succeeded_count: usize,
    pub attempt_count: u32,
    pub max_attempts: u32,
    pub can_resume: bool,
    pub unavailable_reason: Option<String>,
    /// Diagnostic de l'échec de la dernière tentative, exposé sans corps brut fournisseur.
    pub failure_code: Option<String>,
    pub failure_message: Option<String>,
    /// Première unité Map en échec, si le manifeste reste lisible.
    pub failed_map_unit: Option<String>,
    pub map_unit_error: Option<String>,
}

struct DigestResumeContext {
    job_reference: String,
    expected_options: serde_json::Value,
    expected_prompt_version: Option<String>,
    expected_schema_version: Option<String>,
    source_run_directory: PathBuf,
    source_job_was_running: bool,
    extend_attempt_limit: bool,
    // La possession du verrou empêche deux reprises concurrentes du même run.
    _source_lock: File,
}

/// Résultat immuable d'une passe d'assistance qui propose des rattachements de topics.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TopicSuggestionRunOutcome {
    pub run_id: String,
    pub session_id: String,
    pub session_title: String,
    pub provider_profile_id: String,
    pub provider_kind: String,
    pub model: String,
    pub suggestion_count: usize,
    pub validation_state: String,
    pub suggestions: Vec<TopicSuggestion>,
    pub input_manifest_path: String,
    pub output_path: String,
    pub raw_response_path: String,
    pub manifest_path: String,
}

/// Décision humaine appliquée à un élément de digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DigestReviewDecision {
    Approve,
    Reject,
}

/// Élément du digest fusionné avec son dernier état de revue humain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestReviewItem {
    pub item: DigestItem,
    /// `needs_review`, `unsupported`, `approved` ou `rejected`.
    pub review_state: String,
    pub review_reason: Option<String>,
}

/// Vue de revue d'un run de digest, sans modifier l'artefact IA original.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestReviewDraft {
    pub run_id: String,
    pub run_reference: String,
    pub session_id: String,
    pub session_title: String,
    pub digest_path: String,
    pub review_revision: u64,
    pub review_snapshot_path: Option<String>,
    pub approved_count: usize,
    pub rejected_count: usize,
    pub pending_count: usize,
    pub items: Vec<DigestReviewItem>,
}

/// Résultat d'une décision ou correction d'élément.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestReviewOutcome {
    pub run_reference: String,
    pub session_id: String,
    pub item_id: String,
    pub review_state: String,
    pub review_revision: u64,
    pub snapshot_path: String,
}

/// Résultat de l'adoption versionnée des éléments approuvés en notes Markdown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestNotesAdoptionOutcome {
    pub run_reference: String,
    pub session_id: String,
    pub review_revision: u64,
    pub approved_items: usize,
    pub path: String,
    pub sha256: String,
}

/// Résumé immuable d'un run digest présenté dans une comparaison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestRunSummary {
    pub run_id: String,
    pub run_reference: String,
    pub created_at: String,
    pub provider_profile_id: String,
    pub provider_kind: String,
    pub model: String,
    pub item_count: usize,
}

/// Topic validé issu d'un run d'une séance, avec provenance et indicateur de doublon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccumulatedTopicEntry {
    pub topic_id: String,
    pub topic_name: String,
    pub source_run_id: String,
    pub is_duplicate: bool,
}

/// Résultat d'accumulation multi-runs des topics validés d'une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccumulatedTopicsOutcome {
    pub session_id: String,
    pub total_accumulated: usize,
    pub deduplicated_count: usize,
    pub runs_used: Vec<String>,
    pub topics: Vec<AccumulatedTopicEntry>,
}

/// Question validée issue d'un run d'une séance, avec provenance et indicateur de doublon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccumulatedQuestionEntry {
    pub question_id: String,
    /// Identifiant immuable de la version réellement référencée par le run source.
    pub version_id: String,
    /// Référence courte de cette version, utilisable dans la CLI.
    pub version_reference: String,
    pub question_type: String,
    pub prompt_preview: String,
    pub source_run_id: String,
    pub is_duplicate: bool,
}

/// Résultat d'accumulation multi-runs des questions validées d'une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccumulatedQuestionsOutcome {
    pub session_id: String,
    pub total_accumulated: usize,
    pub deduplicated_count: usize,
    pub runs_used: Vec<String>,
    pub questions: Vec<AccumulatedQuestionEntry>,
}

/// Différences de contenu observées pour un élément portant le même ID dans les deux runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestItemChange {
    pub item_id: String,
    pub changed_fields: Vec<String>,
    pub before: DigestItem,
    pub after: DigestItem,
}

/// Mesure déterministe de l'utilisation des sources disponibles par un digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestSourceCoverageSnapshot {
    pub available_source_ids: Vec<String>,
    pub cited_source_ids: Vec<String>,
    pub uncited_source_ids: Vec<String>,
    pub evidence_reference_count: usize,
    pub coverage_percent: Option<u8>,
}

/// Variation du nombre de preuves attachées à une ressource entre deux runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestEvidenceCountDelta {
    pub resource_id: String,
    pub before_count: usize,
    pub after_count: usize,
    pub delta: i64,
}

/// Comparaison de couverture des sources disponibles et effectivement citées.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestSourceCoverageDiff {
    pub before: DigestSourceCoverageSnapshot,
    pub after: DigestSourceCoverageSnapshot,
    pub added_source_ids: Vec<String>,
    pub removed_source_ids: Vec<String>,
    pub newly_cited_source_ids: Vec<String>,
    pub no_longer_cited_source_ids: Vec<String>,
    pub evidence_count_deltas: Vec<DigestEvidenceCountDelta>,
}

/// Diff déterministe entre un run digest et le run réussi précédent de la même séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestRunDiffOutcome {
    pub session_id: String,
    pub session_title: String,
    pub previous_run: DigestRunSummary,
    pub current_run: DigestRunSummary,
    pub added_items: Vec<DigestItem>,
    pub removed_items: Vec<DigestItem>,
    pub changed_items: Vec<DigestItemChange>,
    pub unchanged_items: usize,
    pub source_coverage: DigestSourceCoverageDiff,
}

/// Catalogue PDF courant calculé depuis le dernier run réussi d'une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestExportCatalog {
    pub run_reference: String,
    pub session_id: String,
    pub session_title: String,
    pub review_revision: u64,
    pub catalog: ElementCatalog,
}

#[derive(Debug, Clone)]
struct DigestRunLocation {
    run_id: RunId,
    session_id: String,
    run_directory: PathBuf,
    digest_path: String,
    digest_sha256: String,
    digest: nemo_llm::DigestDraft,
    created_at: DateTime<chrono::FixedOffset>,
    provider_profile_id: String,
    provider_kind: String,
    model: String,
    source_ids: Vec<String>,
    session: Session,
    course: Course,
    year: AcademicYear,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredDigestReviewItem {
    item_id: String,
    review_state: String,
    content_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    latex_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    explanation_override: Option<String>,
    reason: Option<String>,
    last_action: String,
    updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredDigestReviewSnapshot {
    schema_version: u32,
    artifact_kind: String,
    run_id: String,
    digest_sha256: String,
    revision: u64,
    previous_sha256: Option<String>,
    created_at: String,
    items: Vec<StoredDigestReviewItem>,
}

#[derive(Debug, Clone)]
struct LoadedDigestReviewSnapshot {
    snapshot: StoredDigestReviewSnapshot,
    relative_path: String,
    sha256: String,
}

const MAX_PREPARED_PACKET_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PREPARED_PACKET_FILES: usize = 500;
const MAX_PREPARED_PACKET_SCAN_BYTES: u64 = 512 * 1024 * 1024;
const MAX_DIGEST_REVIEW_SNAPSHOTS: usize = 1_000;
const MAX_DIGEST_REVIEW_SCAN_BYTES: u64 = 64 * 1024 * 1024;
const MAX_DIGEST_REVIEW_ARTIFACT_BYTES: u64 = 8 * 1024 * 1024;
const MAX_DIGEST_REVIEW_CONTENT_CHARS: usize = 20_000;
const MAX_DIGEST_REVIEW_REASON_CHARS: usize = 2_000;
const DEFAULT_DIGEST_REVIEW_REJECTION_REASON: &str = "rejeté lors de la revue humaine";
const MAX_ADOPTED_NOTES_BYTES: usize = 2 * 1024 * 1024 + 16 * 1024;
const MAX_DIGEST_RUN_DIRECTORIES: usize = 20_000;

#[derive(Debug, Clone)]
struct ApprovedTranscriptContext {
    revision: StoredTranscriptionRevision,
    lexicon_terms: Vec<String>,
}

#[cfg(test)]
struct TranscriptContextChunk {
    start_ms: u64,
    end_ms: u64,
    content: String,
}

const MAX_DIGEST_TEXT_SOURCE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_DIGEST_TRANSCRIPT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_DIGEST_REVISION_BYTES: u64 = 32 * 1024 * 1024;
const MAX_DIGEST_LEXICON_TERMS: usize = 128;
const MAX_DIGEST_PIPELINE_COPY_BYTES: u64 = 512 * 1024 * 1024;
const MAX_DIGEST_PIPELINE_COPY_ENTRIES: usize = 100_000;
const MAX_DIGEST_RESUME_JOB_SCAN: usize = 100;

/// Composition des adaptateurs et des cas d'usage.
pub struct NemoApp {
    vault: Vault,
    store: Arc<SqliteStore>,
    repository: Arc<dyn NemoRepository>,
    search_repository: Arc<dyn SearchRepository>,
    audio_engine: Arc<dyn AudioEngine>,
    audio_capture_engine: Arc<dyn AudioCaptureEngine>,
    transcription_engine: Arc<dyn TranscriptionEngine>,
}

const DIGEST_CALIBRATION_SCHEMA_VERSION: u32 = 1;
const MAX_DIGEST_CALIBRATION_RECORDS: usize = 4096;
const MAX_DIGEST_CALIBRATION_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DigestCalibrationArtifact {
    schema_version: u32,
    provider: String,
    model: String,
    tokenizer_version: String,
    records: Vec<AdaptiveUsageRecord>,
}

#[derive(Debug, Clone, Copy)]
struct RecoveryWavInfo {
    sample_rate_hz: u32,
    channels: u16,
    frames: u64,
    checkpoint_size: u64,
}

fn take_one<T>(mut values: Vec<T>, reference: &str, entity: &'static str) -> Result<T, CoreError> {
    if values.len() != 1 {
        return Err(CoreError::NotFound { entity, reference: reference.to_owned() });
    }
    values.pop().ok_or_else(|| CoreError::NotFound { entity, reference: reference.to_owned() })
}
fn verify_material_fingerprint(material: &Material, path: &Path) -> Result<(), AppError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        CoreError::Persistence(format!("inspection de {} : {error}", path.display()))
    })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(CoreError::Conflict(format!(
            "la ressource `{}` n'est plus un fichier régulier",
            material.original_name
        ))
        .into());
    }
    let fingerprint = Vault::fingerprint_file(path)?;
    if fingerprint.sha256 != material.sha256 || fingerprint.size_bytes != material.size_bytes {
        return Err(CoreError::Conflict(format!(
            "la ressource `{}` a changé depuis son import ; le paquet digest est interrompu",
            material.original_name
        ))
        .into());
    }
    Ok(())
}

fn read_regular_file_limited(path: &Path, maximum_bytes: u64) -> nemo_core::CoreResult<Vec<u8>> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        CoreError::Persistence(format!("inspection de {} : {error}", path.display()))
    })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(CoreError::Persistence(format!(
            "un fichier régulier est attendu : {}",
            path.display()
        )));
    }
    if metadata.len() > maximum_bytes {
        return Err(CoreError::Persistence(format!(
            "{} dépasse la limite de {} octets",
            path.display(),
            maximum_bytes
        )));
    }
    let file = fs::File::open(path).map_err(|error| {
        CoreError::Persistence(format!("ouverture de {} : {error}", path.display()))
    })?;
    let opened_metadata = file.metadata().map_err(|error| {
        CoreError::Persistence(format!("inspection du fichier ouvert {} : {error}", path.display()))
    })?;
    if !opened_metadata.is_file() {
        return Err(CoreError::Persistence(format!(
            "un fichier régulier est attendu : {}",
            path.display()
        )));
    }
    if opened_metadata.len() > maximum_bytes {
        return Err(CoreError::Persistence(format!(
            "{} dépasse la limite de {} octets",
            path.display(),
            maximum_bytes
        )));
    }
    let capacity = usize::try_from(opened_metadata.len()).map_err(|_| {
        CoreError::Persistence(format!(
            "la taille de {} n'est pas représentable sur cette plateforme",
            path.display()
        ))
    })?;
    let mut bytes = Vec::with_capacity(capacity);
    file.take(maximum_bytes.saturating_add(1)).read_to_end(&mut bytes).map_err(|error| {
        CoreError::Persistence(format!("lecture de {} : {error}", path.display()))
    })?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > maximum_bytes {
        return Err(CoreError::Persistence(format!(
            "{} a dépassé la limite de {} octets pendant sa lecture",
            path.display(),
            maximum_bytes
        )));
    }
    Ok(bytes)
}

#[cfg(test)]
mod transcription_revision_tests {
    use super::{
        TranscriptionEditDraft, TranscriptionSegmentEdit, apply_transcription_segment_edits,
    };

    fn draft() -> TranscriptionEditDraft {
        TranscriptionEditDraft {
            job_reference: "job-ref".to_owned(),
            run_reference: "run-ref".to_owned(),
            run_id: "run-id".to_owned(),
            material_id: "material-id".to_owned(),
            transcript_path: "materials/transcript.json".to_owned(),
            transcript_sha256: "a".repeat(64),
            parent_revision_id: None,
            detected_language: Some("fr".to_owned()),
            segments: vec![
                TranscriptionSegmentEdit {
                    start_ms: 100,
                    end_ms: 900,
                    text: "Bonjour".to_owned(),
                    speaker_label: Some("A".to_owned()),
                    confidence: Some(0.9),
                },
                TranscriptionSegmentEdit {
                    start_ms: 900,
                    end_ms: 1700,
                    text: "le monde".to_owned(),
                    speaker_label: None,
                    confidence: None,
                },
            ],
        }
    }

    #[test]
    fn edits_change_only_text_and_preserve_segment_timing_and_order() {
        let draft = draft();
        let edits = vec![
            TranscriptionSegmentEdit {
                start_ms: 100,
                end_ms: 900,
                text: "Bonsoir".to_owned(),
                speaker_label: Some("A".to_owned()),
                confidence: Some(0.9),
            },
            TranscriptionSegmentEdit {
                start_ms: 900,
                end_ms: 1700,
                text: "tout le monde".to_owned(),
                speaker_label: None,
                confidence: None,
            },
        ];
        let output = match apply_transcription_segment_edits(&draft, &edits) {
            Ok(output) => output,
            Err(error) => panic!("édition valide: {error}"),
        };
        assert_eq!(output.detected_language.as_deref(), Some("fr"));
        assert_eq!(output.segments[0].start_ms, 100);
        assert_eq!(output.segments[0].end_ms, 900);
        assert_eq!(output.segments[0].text, "Bonsoir");
        assert_eq!(output.segments[0].speaker_label.as_deref(), Some("A"));
        assert_eq!(output.segments[0].confidence, Some(0.9));
        assert_eq!(output.segments[1].start_ms, 900);
        assert_eq!(output.segments[1].end_ms, 1700);
        assert_eq!(output.segments[1].text, "tout le monde");
    }

    #[test]
    fn rejects_timestamp_changes() {
        let draft = draft();
        let edits = vec![
            TranscriptionSegmentEdit {
                start_ms: 101,
                end_ms: 900,
                text: "Bonjour".to_owned(),
                speaker_label: Some("A".to_owned()),
                confidence: Some(0.9),
            },
            draft.segments[1].clone(),
        ];
        let error = match apply_transcription_segment_edits(&draft, &edits) {
            Err(error) => error,
            Ok(_) => panic!("temps protégés"),
        };
        assert!(error.to_string().contains("horodatages"));
    }

    #[test]
    fn rejects_segment_count_changes_and_empty_text() {
        let draft = draft();
        assert!(apply_transcription_segment_edits(&draft, &draft.segments[..1]).is_err());
        let edits = vec![
            TranscriptionSegmentEdit {
                start_ms: 100,
                end_ms: 900,
                text: "  ".to_owned(),
                speaker_label: Some("A".to_owned()),
                confidence: Some(0.9),
            },
            draft.segments[1].clone(),
        ];
        assert!(apply_transcription_segment_edits(&draft, &edits).is_err());
    }
}

#[cfg(test)]
mod digest_context_tests;
#[cfg(test)]
mod tests;
