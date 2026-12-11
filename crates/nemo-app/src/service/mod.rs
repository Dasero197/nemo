use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    str::FromStr,
    sync::Arc,
    time::Duration,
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
    CoreError, CurrentContext, ExecutionProgress, MaterialRegistration, NemoRepository,
    ProgressCallback, SelectedReference, TranscriptionDiagnostic, TranscriptionEngine,
    TranscriptionOptions, TranscriptionOutput, TranscriptionSegment,
};
use nemo_domain::digest::{
    DIGEST_SCHEMA_VERSION, DigestDraft, DigestEvidenceSource, DigestItem, DigestTimeRange,
    supports_digest_schema_version,
};
use nemo_domain::{
    AcademicYear, Course, CourseId, CourseStatus, JobId, JobState, Material, MaterialId, MediaKind,
    ProcessingFailure, ProcessingJob, ProcessingJobType, ProcessingRun, ProcessingRunState,
    ProcessingStage, ProcessingTarget, QuestionAnswerStatus, QuestionEvidence, QuestionId,
    QuestionOption, QuestionOrigin, QuestionPayload, QuestionState, QuestionType, QuestionVersion,
    QuestionVersionId, QuestionVersionReviewAction, QuestionVersionReviewActionKind,
    QuestionVersionState, QuizQuestion, QuizSessionId, ReviewIteration, ReviewIterationItem,
    ReviewIterationState, ReviewOption, RunId, RunMetadata, RunValidationState, Session, SessionId,
    SessionStatus, SourceKind, Topic, TopicRelation, TopicRelationKind, TopicRelationOrigin,
    TopicSuggestion, TopicSuggestionEvidence, TopicSuggestionReviewAction,
    TopicSuggestionReviewActionKind, TopicSuggestionState,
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
pub use ai::{AiRunCheckpointSummary, AiRunInspection};
pub use search::{SearchContext, SearchKind, SearchResultItem, SearchResults, SearchSelection};
mod audio;
mod audio_capture;
mod diagnostics;
mod digest_artifacts;
mod digest_context;
mod digest_enrichment;
mod digest_generation;
mod digest_preflight;
mod digest_resume;
mod digest_review;
mod digest_run;
mod digest_source_questions;
mod digest_strategy;
mod enrichment_strategy;
mod exchange;
pub use exchange::{
    ExchangeScope, ExportCompression, ExportPackageInput, ExportPackageReport, ImportConflict,
    ImportPackageOptions,
    ImportOutcome, ImportPlanReport, ImportTargetInput, PackageInspection, PreviousImport,
    human_bytes,
};
mod ingest;
mod lifecycle;
mod materials;
mod processing;
mod question_drafts_strategy;
mod questions;
mod quiz;
mod resolvers;
mod search;
mod sessions;
mod source_questions_strategy;
mod topic_suggestions_strategy;
mod topics;

// Helpers transversaux extraits de la façade historique du service.
mod audio_recovery;
mod diagnostic_helpers;
mod digest_prompt;
mod digest_review_support;
mod digest_storage;
mod resource_helpers;
mod transcription_revision;

use audio_recovery::{
    apply_transcription_audio_bounds, build_transcription_quarantine_artifact,
    build_transcription_recovery_report, capture_process_is_running_nemo,
    find_matching_audio_capture_run, inspect_recovery_pcm16_wav, parse_asr_output_for_recovery,
    safe_regular_file_exists, validate_pcm_capture_wav,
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
    validate_review_item_ids, validate_stored_review_items,
};
use digest_storage::acquire_digest_run_lock;
#[cfg(test)]
use resource_helpers::split_context_text;
use resource_helpers::{
    id_matches, ingest_outcome, material_storage_path, safe_path_segment, slugify,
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
    /// Signale à `nemo-shutdown` qu'une capture tourne : un arrêt demandé laisse
    /// l'appelant finaliser le WAV au lieu de couper le processus.
    _activity: nemo_shutdown::Activity,
}

impl ActiveAudioCapture {
    /// Vrai quand un arrêt du processus a été demandé (Ctrl+C confirmé, SIGTERM,
    /// SIGHUP) : l'appelant doit sortir de sa boucle et appeler
    /// [`NemoApp::stop_audio_capture`] pour finaliser et importer l'enregistrement.
    #[must_use]
    pub fn shutdown_requested(&self) -> bool {
        nemo_shutdown::token().is_requested()
    }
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
    /// Preambule de bruit conservé dans le fichier ; None si absent.
    #[serde(default)]
    noise_sample_duration_ms: Option<u64>,
    /// Vrai uniquement après enregistrement complet du préambule demandé.
    #[serde(default)]
    noise_sample_completed: bool,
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
    /// Vrai lorsque des entrées identiques ont renvoyé la génération précédente, sans appel IA.
    pub reused_existing: bool,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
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
pub struct TranscriptionRecoveryReport {
    /// Indique que le document brut n'était pas un JSON complet à sa lecture.
    pub source_json_truncated: bool,
    /// Index (base 1) du dernier bloc incomplet écarté, si un bloc avait commencé.
    pub discarded_terminal_segment_index: Option<usize>,
    /// Nombre de segments canoniques retenus après validation structurelle.
    pub retained_segment_count: usize,
    /// Durée de l'audio source utilisée pour les mesures de couverture.
    pub audio_duration_ms: u64,
    /// Fin maximale des segments conservés, bornée par la durée audio.
    pub latest_segment_end_ms: Option<u64>,
    /// Union temporelle des intervalles couverts par les segments conservés.
    pub covered_timeline_ms: u64,
    /// Pourcentage de durée audio couvert par ces intervalles ; ce n'est pas une
    /// mesure de complétude linguistique ni de qualité de reconnaissance.
    pub covered_timeline_percent: f64,
}

/// Correction déterministe appliquée par Nemo après l'exécution du moteur ASR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TranscriptionAutomaticRepair {
    /// Index source du segment dans le JSON moteur, ou 0 si la correspondance est inconnue.
    pub source_segment_index: usize,
    /// Champ modifié dans le résultat canonique.
    pub field: String,
    /// Valeur originale en millisecondes.
    pub original_value_ms: u64,
    /// Valeur corrigée en millisecondes.
    pub repaired_value_ms: u64,
    /// Justification de la règle déterministe.
    pub reason: String,
}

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
    /// Artefact indépendant contenant les segments problématiques, absent si la quarantaine est vide.
    pub quarantine_path: Option<String>,
    pub transcript_sha256: String,
    pub transcript_size_bytes: u64,
    pub model_sha256: String,
    pub model_size_bytes: u64,
    pub audio_duration_ms: u64,
    pub transcription: TranscriptionOutput,
    /// Corrections déterministes appliquées par la couche applicative Nemo.
    pub automatic_repairs: Vec<TranscriptionAutomaticRepair>,
    /// Présent lorsque Nemo a reconstruit un résultat depuis un job ASR en échec.
    pub recovery_report: Option<TranscriptionRecoveryReport>,
}

/// Configuration ASR résolue et validée avant toute normalisation audio.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AsrPreflight {
    preferences: AsrPreferences,
    transcribe_set: TranscribeSet,
    engine_options: serde_json::Value,
    model_path: PathBuf,
    /// Empreinte de l'artefact complet calculée avant toute normalisation audio.
    model_sha256: String,
    model_size_bytes: u64,
    engine_version: String,
    /// Jeton privé liant le snapshot à l'instance NemoApp qui l'a prévalidé.
    /// Il n'est pas sérialisé : un snapshot recréé depuis du JSON ne peut pas être rejoué.
    #[serde(skip)]
    preflight_token: Uuid,
}

impl AsrPreflight {
    /// Préférences moteur effectivement retenues lors de la prévalidation.
    #[must_use]
    pub const fn preferences(&self) -> &AsrPreferences {
        &self.preferences
    }

    /// Transcribe Set chargé et validé avant toute transformation audio.
    #[must_use]
    pub const fn transcribe_set(&self) -> &TranscribeSet {
        &self.transcribe_set
    }
}

/// Segment éditable. L'utilisateur peut corriger les horodatages, supprimer un bloc
/// (texte vide), fusionner plusieurs blocs ou en diviser un en plusieurs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
    /// Durée de l'audio source ; absente uniquement pour les anciens artefacts.
    #[serde(default)]
    pub audio_duration_ms: Option<u64>,
    /// Anomalies conservées depuis le JSON moteur pour permettre une récupération manuelle.
    #[serde(default)]
    pub diagnostics: Vec<TranscriptionDiagnostic>,
    pub segments: Vec<TranscriptionSegmentEdit>,
}

/// Résultat de la réévaluation d'un document de quarantaine édité par l'utilisateur.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TranscriptionQuarantineReconciliationOutcome {
    /// Segments principaux après insertion des seuls candidats valides.
    pub segments: Vec<TranscriptionSegmentEdit>,
    /// Document de quarantaine réécrit avec les entrées encore non résolues.
    pub quarantine: serde_json::Value,
    pub imported_count: usize,
    pub discarded_count: usize,
    pub remaining_count: usize,
    pub automatic_repairs: Vec<TranscriptionAutomaticRepair>,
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
#[serde(deny_unknown_fields)]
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
    /// Empreinte sémantique des entrées du paquet (sources, paramètres
    /// d'extraction, extraits, lexique, exclusions). Deux préparations aux
    /// entrées identiques partagent le même paquet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_fingerprint: Option<String>,
}

/// Résultat de `digest prepare` : le paquet actif et le fait qu'il ait été
/// réutilisé parce que rien n'a changé depuis sa préparation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestPreparation {
    pub packet: DigestPreparedPacket,
    pub reused_existing: bool,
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
    pub source_questions_created_count: usize,
    pub source_questions_revised_count: usize,
    pub enriched_item_count: usize,
    pub review_state: String,
    pub digest_path: String,
    pub raw_response_path: String,
    pub request_path: String,
    pub manifest_path: String,
    /// Origine du résultat : génération, reprise ou réutilisation d'un run terminé.
    pub disposition: DigestRunDisposition,
    /// Runs incomplets abandonnés avant cette génération (`--abandon`).
    pub abandoned_run_references: Vec<String>,
}

/// Origine du résultat d'un `digest run`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestRunDisposition {
    /// Nouveau run métier exécuté par le moteur nemo-ai.
    Generated,
    /// Run incomplet repris : seules ses étapes non validées ont été rejouées.
    Resumed,
    /// Run terminé aux mêmes entrées renvoyé tel quel, sans nouveau run ni appel IA.
    ReusedExisting,
}

/// Choix explicite de `digest run` face aux runs existants de la séance.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum DigestRunMode {
    /// Règles par défaut : reprise d'un run incomplet aux mêmes entrées,
    /// réutilisation d'un run terminé aux mêmes entrées, refus si un run
    /// incomplet porte sur d'autres entrées.
    #[default]
    Auto,
    /// Réutilise le run terminé aux mêmes entrées ; refusé s'il n'y en a pas.
    Reuse,
    /// Recalcul complet ; refusé tant qu'un run incomplet attend une décision.
    Recompute,
    /// Abandonne les runs incomplets de la séance puis recalcule.
    Abandon,
    /// Reprend explicitement ce run incomplet, avec ses entrées d'origine.
    Resume { run_reference: String },
}

/// Run Digest existant d'une séance, vu par le préflight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestExistingRun {
    pub session_id: String,
    pub job_reference: String,
    pub run_id: String,
    pub run_reference: String,
    pub provider_profile_id: String,
    pub model: String,
    pub packet_id: String,
    /// Mêmes sources, niveau, consigne, profil, modèle et version sémantique.
    pub same_inputs: bool,
    /// Run créé par l'ancien pipeline : ni reprenable ni bloquant.
    pub legacy_pipeline: bool,
    pub validated_steps: usize,
    pub can_resume: bool,
    pub unavailable_reason: Option<String>,
}

/// État des runs Digest d'une séance avant génération ; aucun appel IA.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestRunPreflight {
    pub session_id: String,
    pub digest_input_fingerprint: String,
    /// Dernier run terminé aux mêmes entrées, encore en attente de revue ou relu.
    pub completed: Option<DigestExistingRun>,
    /// Runs non aboutis de la séance, du plus récent au plus ancien.
    pub incomplete: Vec<DigestExistingRun>,
}

/// Plan Digest calculé par le moteur nemo-ai, sans appel fournisseur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestPlanningReport {
    pub session_id: String,
    pub packet_id: String,
    pub packet_sha256: String,
    pub detail_level: String,
    /// Empreinte métier comparée par le préflight de `digest run`.
    pub digest_input_fingerprint: String,
    /// Mode, budgets, unités Map et estimation Reduce, tels que l'exécution les appliquerait.
    pub plan: nemo_ai::AiExecutionPlan,
}

/// Résumé d'un run Digest non abouti et de son opération nemo-ai.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestResumableRunSummary {
    pub job_reference: String,
    pub run_id: String,
    pub run_reference: String,
    pub session_id: String,
    pub job_state: String,
    pub run_state: String,
    /// Opération nemo-ai du run, si elle a été enregistrée dans son manifeste.
    pub ai_operation_id: Option<String>,
    /// État de l'opération nemo-ai (`running`, `failed`, `interrupted`, `absent`).
    pub ai_operation_state: String,
    /// Nombre d'exécutions de l'opération (première exécution et reprises).
    pub ai_executions: u32,
    /// Étapes déjà validées, qu'une reprise ne rejouera pas.
    pub validated_steps: usize,
    pub provider_profile_id: String,
    pub model: String,
    pub packet_id: String,
    pub attempt_count: u32,
    /// Run créé par l'ancien pipeline Digest, sans opération nemo-ai.
    pub legacy_pipeline: bool,
    /// Empreinte métier des entrées du run (absente pour l'ancien pipeline).
    pub digest_input_fingerprint: Option<String>,
    pub can_resume: bool,
    pub unavailable_reason: Option<String>,
    /// Diagnostic de l'échec de la dernière tentative, exposé sans corps brut fournisseur.
    pub failure_code: Option<String>,
    pub failure_message: Option<String>,
}

struct DigestResumeContext {
    job_reference: String,
    expected_options: serde_json::Value,
    source_run_directory: PathBuf,
    source_job_was_running: bool,
    /// Opération nemo-ai du run source, si elle a été observée.
    ai_operation_id: Option<String>,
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
    /// Opération nemo-ai : requêtes, réponses et usage vivent dans ses checkpoints.
    pub ai_operation_id: String,
    pub manifest_path: String,
    /// Vrai lorsque des entrées identiques ont renvoyé le run précédent, sans appel IA.
    pub reused_existing: bool,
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
    digest: nemo_domain::digest::DigestDraft,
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
    audio_duration_ms: Option<u64>,
}

#[cfg(test)]
struct TranscriptContextChunk {
    start_ms: u64,
    end_ms: u64,
    content: String,
}

const MAX_DIGEST_TEXT_SOURCE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_DIGEST_TRANSCRIPT_BYTES: u64 = 32 * 1024 * 1024;
// Les sorties Whisper et les révisions sont bornées à la même taille absolue.
const MAX_TRANSCRIPTION_ARTIFACT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TRANSCRIPTION_REVISION_BYTES: u64 = 64 * 1024 * 1024;
const MAX_DIGEST_LEXICON_TERMS: usize = 128;
const MAX_DIGEST_RESUME_JOB_SCAN: usize = 100;

/// Composition des adaptateurs et des cas d'usage.
pub struct NemoApp {
    vault: Vault,
    store: Arc<SqliteStore>,
    repository: Arc<dyn NemoRepository>,
    search_repository: Arc<dyn SearchRepository>,
    audio_engine: Arc<dyn AudioEngine>,
    audio_capture_engine: Arc<dyn AudioCaptureEngine>,
    /// Instance unique du moteur sélectionné au chargement des préférences.
    /// La prévalidation et l'inférence utilisent exactement le même adaptateur et le même
    /// chemin d'exécutable ; les tests peuvent injecter un faux moteur.
    transcription_engine: Arc<dyn TranscriptionEngine>,
    asr_preferences: AsrPreferences,
    asr_model_cache_root: PathBuf,
    transcribe_set_store: TranscribeSetStore,
    /// Empêche le rejeu ou la fabrication d'un snapshot ASR depuis une autre instance.
    asr_preflight_token: Uuid,
}

#[derive(Debug, Clone, Copy)]
struct RecoveryWavInfo {
    sample_rate_hz: u32,
    channels: u16,
    frames: u64,
    checkpoint_size: u64,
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
    let metadata_handle = file.try_clone().map_err(|error| {
        CoreError::Persistence(format!(
            "duplication du descripteur de {} : {error}",
            path.display()
        ))
    })?;
    let mut bytes = Vec::with_capacity(capacity);
    file.take(maximum_bytes.saturating_add(1)).read_to_end(&mut bytes).map_err(|error| {
        CoreError::Persistence(format!("lecture de {} : {error}", path.display()))
    })?;
    let actual_size = u64::try_from(bytes.len()).map_err(|error| {
        CoreError::Persistence(format!(
            "taille lue de {} non représentable : {error}",
            path.display()
        ))
    })?;
    let metadata_after_read = metadata_handle.metadata().map_err(|error| {
        CoreError::Persistence(format!(
            "réinspection de {} après lecture : {error}",
            path.display()
        ))
    })?;
    let path_metadata_after_read = fs::symlink_metadata(path).map_err(|error| {
        CoreError::Persistence(format!(
            "réinspection du chemin {} après lecture : {error}",
            path.display()
        ))
    })?;
    if actual_size > maximum_bytes
        || metadata_after_read.len() != actual_size
        || !path_metadata_after_read.is_file()
        || path_metadata_after_read.file_type().is_symlink()
        || path_metadata_after_read.len() != actual_size
    {
        return Err(CoreError::Persistence(format!(
            "{} a changé ou dépassé la limite de {} octets pendant sa lecture",
            path.display(),
            maximum_bytes
        )));
    }
    Ok(bytes)
}

#[cfg(test)]
mod digest_context_tests;
#[cfg(test)]
mod tests;
