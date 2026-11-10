use std::{fs, io::Read, path::Path, process::Command, str::FromStr, sync::Arc};

use chrono::{NaiveDate, Utc};
use nemo_core::{
    AudioCaptureEngine, AudioCaptureOptions, AudioCaptureResult, AudioCaptureSession,
    AudioEngine, AudioInputDevice, AudioInspection,
    AudioNormalizationOptions, AudioNormalizationResult,
    AudioToolchainVersion, CoreError, CurrentContext, ExecutionProgress, MaterialRegistration,
    NemoRepository, ProgressCallback, SelectedReference, TranscriptionEngine,
    TranscriptionOptions, TranscriptionOutput, TranscriptionSegment,
};
use nemo_core::{SearchHit, SearchRepository};
use nemo_domain::{
    AcademicYear, Course, CourseStatus, JobId, JobState, Material, MaterialId, MediaKind,
    ProcessingFailure, ProcessingJob, ProcessingJobType, ProcessingRun, ProcessingRunState,
    ProcessingStage, ProcessingTarget, RunMetadata, RunValidationState, Session, SessionStatus,
    SourceKind,
};
use nemo_store::SqliteStore;
use nemo_asr::WhisperCliEngine;
use nemo_media::{CpalAudioCaptureEngine, FfmpegAudioEngine};
use nemo_vault::{FileKind, Vault, VaultConfig};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::AppError;

/// Fuseau de départ du contrat, toujours configurable dans le vault.
pub const DEFAULT_TIMEZONE: &str = "Africa/Porto-Novo";

/// Niveau d'un contrôle doctor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Ok,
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

/// Résultat d'import d'une ressource sans écrasement de l'original.
#[derive(Debug, Clone, Serialize)]
pub struct IngestOutcome {
    pub material: Material,
    pub created: bool,
    pub session_linked: bool,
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
#[derive(Debug, Clone, PartialEq, Serialize)]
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

impl NemoApp {
    /// Initialise un vault et sa base sans écraser un vault existant.
    pub fn initialize(path: impl AsRef<Path>, timezone: Option<&str>) -> Result<Self, AppError> {
        let vault = Vault::initialize(path, timezone.unwrap_or(DEFAULT_TIMEZONE))?;
        Self::from_vault(vault)
    }

    /// Ouvre un vault et applique les migrations nécessaires.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AppError> {
        Self::from_vault(Vault::open(path)?)
    }

    fn from_vault(vault: Vault) -> Result<Self, AppError> {
        Self::from_vault_with_engines(
            vault,
            Arc::new(FfmpegAudioEngine::new()),
            Arc::new(WhisperCliEngine::new()),
        )
    }

    #[cfg(test)]
    fn from_vault_with_audio_engine(
        vault: Vault,
        audio_engine: Arc<dyn AudioEngine>,
    ) -> Result<Self, AppError> {
        Self::from_vault_with_engines(vault, audio_engine, Arc::new(WhisperCliEngine::new()))
    }

    fn from_vault_with_engines(
        vault: Vault,
        audio_engine: Arc<dyn AudioEngine>,
        transcription_engine: Arc<dyn TranscriptionEngine>,
    ) -> Result<Self, AppError> {
        Self::from_vault_with_all_engines(
            vault,
            audio_engine,
            Arc::new(CpalAudioCaptureEngine::new()),
            transcription_engine,
        )
    }

    fn from_vault_with_all_engines(
        vault: Vault,
        audio_engine: Arc<dyn AudioEngine>,
        audio_capture_engine: Arc<dyn AudioCaptureEngine>,
        transcription_engine: Arc<dyn TranscriptionEngine>,
    ) -> Result<Self, AppError> {
        let store = Arc::new(SqliteStore::open(vault.database_path())?);
        let repository: Arc<dyn NemoRepository> = store.clone();
        let search_repository: Arc<dyn SearchRepository> = store.clone();
        Ok(Self {
            vault,
            store,
            repository,
            search_repository,
            audio_engine,
            audio_capture_engine,
            transcription_engine,
        })
    }

    #[cfg(test)]
    fn from_vault_with_capture_engine(
        vault: Vault,
        audio_capture_engine: Arc<dyn AudioCaptureEngine>,
    ) -> Result<Self, AppError> {
        Self::from_vault_with_all_engines(
            vault,
            Arc::new(FfmpegAudioEngine::new()),
            audio_capture_engine,
            Arc::new(WhisperCliEngine::new()),
        )
    }

    /// Vault actuellement ouvert.
    #[must_use]
    pub const fn vault(&self) -> &Vault {
        &self.vault
    }

    /// Configuration non secrète du vault.
    #[must_use]
    pub const fn config(&self) -> &VaultConfig {
        self.vault.config()
    }

    /// Crée une année académique sans l'activer implicitement.
    pub fn create_year(
        &self,
        label: &str,
        start_date: Option<NaiveDate>,
        end_date: Option<NaiveDate>,
        timezone: Option<&str>,
    ) -> Result<AcademicYear, AppError> {
        let timezone = timezone.unwrap_or(&self.vault.config().timezone);
        Vault::validate_timezone(timezone)?;
        let year = AcademicYear::new(label, start_date, end_date, timezone)?;
        self.repository.create_year(&year)?;
        Ok(year)
    }

    /// Liste les années.
    pub fn list_years(&self) -> Result<Vec<AcademicYear>, AppError> {
        Ok(self.repository.list_years()?)
    }

    /// Résout une année par libellé ou référence UUID (complète ou préfixe unique).
    pub fn show_year(&self, reference: &str) -> Result<AcademicYear, AppError> {
        self.resolve_year(reference)
    }

    /// Active une année explicitement.
    pub fn use_year(&self, reference: &str) -> Result<AcademicYear, AppError> {
        let year = self.resolve_year(reference)?;
        self.repository.set_active_year(year.id)?;
        self.repository.get_year(year.id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "année académique", reference: reference.to_owned() }
                .into()
        })
    }

    /// Crée un cours dans l'année ciblée ou l'année active.
    pub fn create_course(
        &self,
        name: &str,
        year_reference: Option<&str>,
    ) -> Result<Course, AppError> {
        let year = match year_reference {
            Some(reference) => self.resolve_year(reference)?,
            None => self.repository.active_year()?.ok_or_else(|| CoreError::NotFound {
                entity: "année académique active",
                reference: "aucune année active ; exécute `nemo year use <ref>`".to_owned(),
            })?,
        };
        let course = Course::new(year.id, name, slugify(name))?;
        self.repository.create_course(&course)?;
        Ok(course)
    }

    /// Liste les cours, éventuellement filtrés par année.
    pub fn list_courses(&self, year_reference: Option<&str>) -> Result<Vec<Course>, AppError> {
        let year_id =
            year_reference.map(|value| self.resolve_year(value).map(|year| year.id)).transpose()?;
        Ok(self.repository.list_courses(year_id)?)
    }

    /// Résout un cours sans ambiguïté.
    pub fn show_course(&self, reference: &str) -> Result<Course, AppError> {
        self.resolve_course(reference)
    }

    /// Renomme un cours sans changer son UUID.
    pub fn rename_course(&self, reference: &str, name: &str) -> Result<Course, AppError> {
        let mut course = self.resolve_course(reference)?;
        course.rename(name, slugify(name))?;
        self.repository.update_course(&course)?;
        Ok(course)
    }

    /// Archive un cours sans supprimer son historique.
    pub fn archive_course(&self, reference: &str) -> Result<Course, AppError> {
        let mut course = self.resolve_course(reference)?;
        course.status = CourseStatus::Archived;
        course.updated_at = Utc::now();
        self.repository.update_course(&course)?;
        Ok(course)
    }

    /// Crée une séance dans le cours explicitement référencé.
    pub fn create_session(
        &self,
        course_reference: &str,
        date: Option<NaiveDate>,
        title: Option<String>,
    ) -> Result<Session, AppError> {
        let course = self.resolve_course(course_reference)?;
        let session =
            Session::new(course.id, date.unwrap_or_else(|| self.vault.local_date()), title)?;
        self.repository.create_session(&session)?;
        Ok(session)
    }

    /// Liste les séances, en utilisant le cours courant si aucun filtre n'est donné.
    pub fn list_sessions(&self, course_reference: Option<&str>) -> Result<Vec<Session>, AppError> {
        let course_id = match course_reference {
            Some(reference) => Some(self.resolve_course(reference)?.id),
            None => self.repository.current_context()?.course_id,
        };
        Ok(self.repository.list_sessions(course_id)?)
    }

    /// Résout une séance sans ambiguïté.
    pub fn show_session(&self, reference: &str) -> Result<Session, AppError> {
        self.resolve_session(reference)
    }

    /// Renomme une séance sans changer son UUID.
    pub fn rename_session(&self, reference: &str, title: &str) -> Result<Session, AppError> {
        let mut session = self.resolve_session(reference)?;
        session.rename(title)?;
        self.repository.update_session(&session)?;
        Ok(session)
    }

    /// Archive une séance sans supprimer ses ressources.
    pub fn archive_session(&self, reference: &str) -> Result<Session, AppError> {
        let mut session = self.resolve_session(reference)?;
        session.status = SessionStatus::Archived;
        session.updated_at = Utc::now();
        self.repository.update_session(&session)?;
        Ok(session)
    }

    /// Sélectionne un cours ou une séance : ID, préfixe, nom unique, `last` ou `@N`.
    pub fn use_reference(&self, reference: &str) -> Result<SelectedReference, AppError> {
        let selected = self.resolve_selected_reference(reference)?;
        match selected {
            SelectedReference::Course(id) => self.repository.set_current_course(id)?,
            SelectedReference::Session(id) => self.repository.set_current_session(id)?,
        }
        self.repository.record_selection(selected)?;
        Ok(selected)
    }

    /// Contexte courant persisté.
    pub fn current_context(&self) -> Result<CurrentContext, AppError> {
        Ok(self.repository.current_context()?)
    }

    /// Résumé de la journée construit localement.
    pub fn today(&self) -> Result<TodaySummary, AppError> {
        let context = self.repository.current_context()?;
        let active_year = self.repository.active_year()?;
        let current_course =
            context.course_id.map(|id| self.repository.get_course(id)).transpose()?.flatten();
        let current_session =
            context.session_id.map(|id| self.repository.get_session(id)).transpose()?.flatten();
        let recent_sessions = self.repository.list_sessions(None)?;
        Ok(TodaySummary {
            date: self.vault.local_date(),
            active_year: active_year.map(|year| year.label),
            current_context: context,
            current_course: current_course.map(|course| course.name),
            current_session: current_session.map(|session| session.title),
            recent_sessions: recent_sessions.into_iter().take(5).collect(),
        })
    }

    /// Importe un fichier dans la bibliothèque d'un cours et l'associe éventuellement à une séance.
    /// La détection du média vient de la signature ; l'original utilisateur reste inchangé.
    pub fn ingest_add(
        &self,
        source_path: impl AsRef<Path>,
        source_kind: &str,
        course_reference: Option<&str>,
        session_reference: Option<&str>,
    ) -> Result<IngestOutcome, AppError> {
        let source_path = source_path.as_ref();
        let source_kind = SourceKind::from_str(source_kind.trim())?;
        let session =
            session_reference.map(|reference| self.resolve_session(reference)).transpose()?;
        let course = match (course_reference, session.as_ref()) {
            (Some(reference), Some(session)) => {
                let course = self.resolve_course(reference)?;
                if course.id != session.course_id {
                    return Err(CoreError::Conflict(
                        "la séance indiquée n'appartient pas au cours indiqué".to_owned(),
                    )
                    .into());
                }
                course
            }
            (Some(reference), None) => self.resolve_course(reference)?,
            (None, Some(session)) => {
                self.repository.get_course(session.course_id)?.ok_or_else(|| {
                    CoreError::NotFound {
                        entity: "cours",
                        reference: session.course_id.to_string(),
                    }
                })?
            }
            (None, None) => {
                let context = self.repository.current_context()?;
                let course_id = context.course_id.ok_or_else(|| CoreError::NotFound {
                    entity: "cours cible",
                    reference: "précise --course <ref> ou --session <ref> pour importer".to_owned(),
                })?;
                self.repository.get_course(course_id)?.ok_or_else(|| CoreError::NotFound {
                    entity: "cours",
                    reference: course_id.to_string(),
                })?
            }
        };
        if course.status == CourseStatus::Archived {
            return Err(CoreError::Conflict(
                "impossible d'importer dans un cours archivé".to_owned(),
            )
            .into());
        }
        if session.as_ref().is_some_and(|value| value.status == SessionStatus::Archived) {
            return Err(CoreError::Conflict(
                "impossible de lier une ressource à une séance archivée".to_owned(),
            )
            .into());
        }

        let inspection = Vault::inspect_file(source_path)?;
        let fingerprint = Vault::fingerprint_file(source_path)?;
        if let Some(existing) =
            self.repository.find_material_by_hash(course.id, &fingerprint.sha256)?
        {
            let session_linked = if let Some(session) = &session {
                self.repository.link_material_to_sessions(existing.id, &[session.id])? > 0
            } else {
                false
            };
            let existing_path = self.vault.resolve_relative(&existing.stored_path)?;
            self.index_material(&existing, &existing_path)?;
            return Ok(IngestOutcome { material: existing, created: false, session_linked });
        }

        let media_kind = match inspection.kind {
            FileKind::Audio => MediaKind::Audio,
            FileKind::Pdf => MediaKind::Pdf,
            FileKind::Image => MediaKind::Image,
            FileKind::Document => MediaKind::Document,
            FileKind::Text => MediaKind::Text,
            FileKind::Other => MediaKind::Other,
        };
        let year = self.repository.get_year(course.academic_year_id)?.ok_or_else(|| {
            CoreError::NotFound {
                entity: "année académique",
                reference: course.academic_year_id.to_string(),
            }
        })?;
        let material_id = MaterialId::new();
        let relative_path = material_storage_path(
            &year.label,
            &course.slug,
            &course.id.short_ref(),
            &material_id.to_string(),
            inspection.extension,
        );
        let stored_path = relative_path.to_string_lossy().replace('\\', "/");
        let metadata = serde_json::json!({
            "detected_mime_type": inspection.mime_type,
            "detected_signature": inspection.signature,
            "imported_from": "local_file",
        });
        let material = Material::new_with_id(
            material_id,
            course.id,
            source_kind,
            media_kind,
            source_path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "resource".to_owned()),
            stored_path,
            fingerprint.sha256.clone(),
            fingerprint.size_bytes,
            metadata,
        )?;
        let relative_path = Path::new(&material.stored_path);
        let copied_fingerprint = self.vault.copy_file_atomic(source_path, relative_path)?;
        let stored_inspection = Vault::inspect_file(self.vault.root().join(relative_path));
        let signature_matches = stored_inspection.is_ok_and(|stored| {
            stored.kind == inspection.kind
                && stored.mime_type == inspection.mime_type
                && stored.signature == inspection.signature
        });
        if copied_fingerprint != fingerprint || !signature_matches {
            let _cleanup_result = self.vault.remove_file(relative_path);
            return Err(CoreError::Conflict(
                "le fichier source a changé pendant l'import ; aucune ressource n'a été enregistrée".to_owned(),
            )
            .into());
        }

        // Le manifeste suit exactement le schéma versionné du vault. Il est
        // écrit avant l'enregistrement DB ; tout échec nettoie les fichiers
        // préparés afin de ne pas laisser de ressource partielle référencée.
        let material_directory = relative_path.parent().ok_or_else(|| {
            CoreError::Conflict("chemin de stockage de ressource invalide".to_owned())
        })?;
        let manifest_path = material_directory.join("metadata.json");
        let extracted_path = material_directory.join("extracted");
        let manifest = serde_json::json!({
            "schema_version": 1,
            "id": material.id.to_string(),
            "course_id": material.course_id.to_string(),
            "source_kind": material.source_kind.as_str(),
            "media_kind": material.media_kind.as_str(),
            "original_name": material.original_name.as_str(),
            "stored_path": material.stored_path.as_str(),
            "sha256": material.sha256.as_str(),
            "size_bytes": material.size_bytes,
            "metadata": &material.metadata,
            "created_at": material.created_at.to_rfc3339(),
        });
        let manifest_bytes = match serde_json::to_vec_pretty(&manifest) {
            Ok(bytes) => bytes,
            Err(error) => {
                let _ = self.vault.remove_file(relative_path);
                return Err(CoreError::Persistence(error.to_string()).into());
            }
        };
        let file_setup = self
            .vault
            .ensure_directory(&extracted_path)
            .and_then(|_| self.vault.write_atomic(&manifest_path, &manifest_bytes).map(|_| ()));
        if let Err(error) = file_setup {
            let _ = self.vault.remove_file(relative_path);
            let _ = self.vault.remove_file(&manifest_path);
            return Err(error.into());
        }

        let registration = match self
            .repository
            .register_material(&material, session.as_ref().map(|value| value.id))
        {
            Ok(value) => value,
            Err(error) => {
                let _ = self.vault.remove_file(relative_path);
                let _ = self.vault.remove_file(&manifest_path);
                return Err(error.into());
            }
        };
        if !registration.created {
            self.vault.remove_file(relative_path)?;
            self.vault.remove_file(&manifest_path)?;
        }
        let indexed_path = self.vault.resolve_relative(&registration.material.stored_path)?;
        self.index_material(&registration.material, &indexed_path)?;
        Ok(ingest_outcome(registration))
    }

    /// Enregistre un job en attente, prêt à être pris en charge par un moteur.
    pub fn create_processing_job(
        &self,
        target: ProcessingTarget,
        job_type: ProcessingJobType,
    ) -> Result<ProcessingJob, AppError> {
        let job = ProcessingJob::new(target, job_type);
        self.repository.create_processing_job(&job)?;
        Ok(job)
    }

    /// Liste les périphériques d'entrée audio visibles par le système.
    pub fn list_audio_input_devices(&self) -> Result<Vec<AudioInputDevice>, AppError> {
        Ok(self.audio_capture_engine.list_input_devices()?)
    }

    /// Prépare un job/run et démarre une capture liée à une séance explicite.
    pub fn begin_audio_capture(
        &self,
        session_reference: &str,
        source_kind: &str,
        device_id: Option<&str>,
    ) -> Result<(AudioCaptureStarted, ActiveAudioCapture), AppError> {
        let source_kind = SourceKind::from_str(source_kind.trim())?;
        let session = self.resolve_session(session_reference)?;
        if session.status == SessionStatus::Archived {
            return Err(CoreError::Conflict(
                "impossible d'enregistrer dans une séance archivée".to_owned(),
            )
            .into());
        }
        let course = self.repository.get_course(session.course_id)?.ok_or_else(|| {
            CoreError::NotFound {
                entity: "cours",
                reference: session.course_id.to_string(),
            }
        })?;
        if course.status == CourseStatus::Archived {
            return Err(CoreError::Conflict(
                "impossible d'enregistrer dans un cours archivé".to_owned(),
            )
            .into());
        }

        let devices = self.audio_capture_engine.list_input_devices()?;
        let device = match device_id {
            Some(requested) => devices
                .into_iter()
                .find(|device| device.id.as_deref() == Some(requested))
                .ok_or_else(|| {
                    CoreError::NotFound {
                        entity: "périphérique d'entrée audio",
                        reference: requested.to_owned(),
                    }
                })?,
            None => devices.into_iter().find(|device| device.is_default).ok_or_else(|| {
                CoreError::Conflict(
                    "aucun périphérique d'entrée audio par défaut disponible ; indique --device".to_owned(),
                )
            })?,
        };
        let configuration = device.default_config.clone().ok_or_else(|| {
            CoreError::Conflict(format!(
                "configuration d'entrée indisponible pour `{}` : {}",
                device.name,
                device.configuration_error.as_deref().unwrap_or("raison inconnue"),
            ))
        })?;

        let capture_id = Uuid::now_v7().to_string();
        let relative_directory = Path::new(".nemo").join("captures").join(&capture_id);
        self.vault.ensure_directory(&relative_directory)?;
        let partial_relative = relative_directory.join("capture.partial.wav");
        let ready_relative = relative_directory.join("capture.ready.wav");
        let manifest_relative = relative_directory.join("capture.json");
        let partial_path = self.vault.resolve_relative(&partial_relative)?;
        let ready_path = self.vault.resolve_relative(&ready_relative)?;
        let manifest_path = manifest_relative.to_string_lossy().replace('\\', "/");
        let now = Utc::now().to_rfc3339();

        let job = self.create_processing_job(
            ProcessingTarget::Session(session.id),
            ProcessingJobType::AudioCapture,
        )?;
        let job_reference = job.id.short_ref();
        let metadata = RunMetadata::new(
            "cpal",
            Some("0.18.2".to_owned()),
            None,
            serde_json::json!({
                "capture_id": capture_id.clone(),
                "device_id": device.id.clone(),
                "device_name": device.name.clone(),
                "sample_rate_hz": configuration.sample_rate_hz,
                "channels": configuration.channels,
                "input_sample_format": configuration.sample_format.clone(),
                "source_kind": source_kind.as_str(),
            }),
            None,
            manifest_path.clone(),
            Some("1".to_owned()),
        )?;
        let run = self.start_processing_attempt(&job_reference, metadata)?;

        let manifest = AudioCaptureManifest {
            schema_version: 1,
            artifact_kind: "audio_capture".to_owned(),
            capture_id: capture_id.clone(),
            state: "recording".to_owned(),
            session_id: session.id.to_string(),
            session_title: session.title.clone(),
            course_id: course.id.to_string(),
            source_kind: source_kind.as_str().to_owned(),
            started_at: now.clone(),
            updated_at: now,
            process_id: std::process::id(),
            job_id: job.id.to_string(),
            run_id: run.id.to_string(),
            device_id: device.id.clone(),
            device_name: device.name.clone(),
            sample_rate_hz: configuration.sample_rate_hz,
            channels: configuration.channels,
            input_sample_format: configuration.sample_format.clone(),
            partial_path: partial_relative.to_string_lossy().replace('\\', "/"),
            ready_path: ready_relative.to_string_lossy().replace('\\', "/"),
            manifest_path: manifest_path.clone(),
            frames_written: 0,
            duration_ms: None,
            size_bytes: None,
            sha256: None,
            material_id: None,
            material_path: None,
            failure: None,
        };
        if let Err(error) = self.write_audio_capture_manifest(&manifest) {
            let _job_result = self.fail_processing_job(
                &job_reference,
                "audio_capture_manifest_failed",
                &error.to_string(),
            );
            return Err(error);
        }
        if let Err(error) =
            self.update_processing_progress(&job_reference, ProcessingStage::Capture, 0.0)
        {
            let mut failed_manifest = manifest;
            failed_manifest.state = "failed".to_owned();
            failed_manifest.failure = Some(error.to_string());
            failed_manifest.updated_at = Utc::now().to_rfc3339();
            let _manifest_result = self.write_audio_capture_manifest(&failed_manifest);
            let _job_result = self.fail_processing_job(
                &job_reference,
                "audio_capture_initialization_failed",
                &error.to_string(),
            );
            return Err(error);
        }

        let mut options = AudioCaptureOptions::new(partial_path, ready_path);
        options.device_id = device.id.clone();
        let capture_session = match self.audio_capture_engine.start_capture(options) {
            Ok(session) => session,
            Err(error) => {
                let mut failed_manifest = manifest;
                failed_manifest.state = "failed".to_owned();
                failed_manifest.failure = Some(error.to_string());
                failed_manifest.updated_at = Utc::now().to_rfc3339();
                let _manifest_result = self.write_audio_capture_manifest(&failed_manifest);
                self.fail_processing_job(&job_reference, "audio_capture_start_failed", &error.to_string())?;
                return Err(error.into());
            }
        };

        let started = AudioCaptureStarted {
            capture_id,
            job_reference,
            run_id: run.id.to_string(),
            course_name: course.name,
            session_title: session.title,
            session_reference: session.id.short_ref(),
            source_kind: source_kind.as_str().to_owned(),
            device,
            manifest_path,
        };
        Ok((started, ActiveAudioCapture { session: Some(capture_session), manifest }))
    }

    /// Met en pause le flux et synchronise les informations de capture connues.
    pub fn pause_audio_capture(&self, capture: &mut ActiveAudioCapture) -> Result<u64, AppError> {
        let session = capture.session.as_mut().ok_or_else(|| {
            CoreError::Conflict("la capture est déjà terminée".to_owned())
        })?;
        session.check_status()?;
        session.pause()?;
        capture.manifest.state = "paused".to_owned();
        capture.manifest.frames_written = session.frames_written();
        capture.manifest.updated_at = Utc::now().to_rfc3339();
        self.write_audio_capture_manifest(&capture.manifest)?;
        Ok(capture.manifest.frames_written)
    }

    /// Reprend le flux et synchronise les informations de capture connues.
    pub fn resume_audio_capture(&self, capture: &mut ActiveAudioCapture) -> Result<u64, AppError> {
        let session = capture.session.as_mut().ok_or_else(|| {
            CoreError::Conflict("la capture est déjà terminée".to_owned())
        })?;
        session.check_status()?;
        session.resume()?;
        capture.manifest.state = "recording".to_owned();
        capture.manifest.frames_written = session.frames_written();
        capture.manifest.updated_at = Utc::now().to_rfc3339();
        self.write_audio_capture_manifest(&capture.manifest)?;
        Ok(capture.manifest.frames_written)
    }

    /// Renvoie le nombre de frames écrites par le writer, sans inventer de pourcentage.
    pub fn audio_capture_frames_written(
        &self,
        capture: &ActiveAudioCapture,
    ) -> Result<u64, AppError> {
        let session = capture.session.as_ref().ok_or_else(|| {
            CoreError::Conflict("la capture est déjà terminée".to_owned())
        })?;
        session.check_status()?;
        Ok(session.frames_written())
    }

    /// Arrête normalement, valide, importe et lie la capture à sa séance.
    /// En cas d'échec d'import, le fichier `.ready.wav` et le manifeste sont conservés.
    pub fn stop_audio_capture(
        &self,
        mut capture: ActiveAudioCapture,
    ) -> Result<AudioCaptureOutcome, AppError> {
        let session = capture.session.take().ok_or_else(|| {
            CoreError::Conflict("la capture est déjà terminée".to_owned())
        })?;
        let stop_result = match session.check_status() {
            Ok(()) => session.stop(),
            Err(error) => {
                drop(session);
                Err(error)
            }
        };
        let audio = match stop_result {
            Ok(audio) => audio,
            Err(error) => {
                capture.manifest.state = "interrupted".to_owned();
                capture.manifest.failure = Some(error.to_string());
                capture.manifest.updated_at = Utc::now().to_rfc3339();
                let _manifest_result = self.write_audio_capture_manifest(&capture.manifest);
                let failure = ProcessingFailure::new("audio_capture_interrupted", error.to_string())?;
                self.interrupt_processing_job(&capture.manifest.job_id, Some(failure))?;
                return Err(error.into());
            }
        };

        let expected_ready = match self.vault.resolve_relative(&capture.manifest.ready_path) {
            Ok(path) => path,
            Err(error) => {
                let message = format!("chemin de capture finalisé invalide : {error}");
                self.mark_audio_capture_failed(
                    &mut capture.manifest,
                    "audio_capture_invalid_output",
                    &message,
                )?;
                return Err(error.into());
            }
        };
        if audio.output_path != expected_ready {
            let message = "le moteur a publié un fichier hors du répertoire de staging attendu";
            self.mark_audio_capture_failed(
                &mut capture.manifest,
                "audio_capture_invalid_output",
                message,
            )?;
            return Err(CoreError::Conflict(message.to_owned()).into());
        }
        let inspection = match Vault::inspect_file(&expected_ready) {
            Ok(inspection) => inspection,
            Err(error) => {
                let message = format!("impossible de vérifier le fichier de capture finalisé : {error}");
                self.mark_audio_capture_failed(
                    &mut capture.manifest,
                    "audio_capture_invalid_wav",
                    &message,
                )?;
                return Err(error.into());
            }
        };
        if inspection.kind != FileKind::Audio {
            let message = "le fichier finalisé ne possède pas une signature audio reconnue";
            self.mark_audio_capture_failed(
                &mut capture.manifest,
                "audio_capture_invalid_wav",
                message,
            )?;
            return Err(CoreError::Conflict(message.to_owned()).into());
        }
        if let Err(error) = validate_pcm_capture_wav(&expected_ready, &audio) {
            let message = format!("validation du WAV finalisé impossible : {error}");
            self.mark_audio_capture_failed(
                &mut capture.manifest,
                "audio_capture_invalid_wav",
                &message,
            )?;
            return Err(CoreError::Conflict(message).into());
        }
        let fingerprint = match Vault::fingerprint_file(&expected_ready) {
            Ok(fingerprint) => fingerprint,
            Err(error) => {
                let message = format!("impossible de calculer l'empreinte du WAV : {error}");
                self.mark_audio_capture_failed(
                    &mut capture.manifest,
                    "audio_capture_fingerprint_failed",
                    &message,
                )?;
                return Err(error.into());
            }
        };
        if fingerprint.size_bytes != audio.size_bytes || audio.frames_written == 0 {
            let message = "taille ou nombre de frames incohérent dans le fichier de capture";
            self.mark_audio_capture_failed(
                &mut capture.manifest,
                "audio_capture_invalid_output",
                message,
            )?;
            return Err(CoreError::Conflict(message.to_owned()).into());
        }

        capture.manifest.state = "importing".to_owned();
        capture.manifest.device_id = audio.device_id.clone();
        capture.manifest.device_name.clone_from(&audio.device_name);
        capture.manifest.input_sample_format.clone_from(&audio.input_sample_format);
        capture.manifest.sample_rate_hz = audio.sample_rate_hz;
        capture.manifest.channels = audio.channels;
        capture.manifest.frames_written = audio.frames_written;
        capture.manifest.duration_ms = Some(audio.duration_ms);
        capture.manifest.size_bytes = Some(fingerprint.size_bytes);
        capture.manifest.sha256 = Some(fingerprint.sha256.clone());
        capture.manifest.updated_at = Utc::now().to_rfc3339();
        self.write_audio_capture_manifest(&capture.manifest)?;
        self.succeed_processing_job(
            &capture.manifest.job_id,
            Some(capture.manifest.ready_path.clone()),
            RunValidationState::Valid,
        )?;

        let ingest = match self.ingest_add(
            &expected_ready,
            &capture.manifest.source_kind,
            None,
            Some(&capture.manifest.session_id),
        ) {
            Ok(ingest) => ingest,
            Err(error) => {
                capture.manifest.state = "ready".to_owned();
                capture.manifest.process_id = 0;
                capture.manifest.failure = Some(format!("import en attente : {error}"));
                capture.manifest.updated_at = Utc::now().to_rfc3339();
                let _manifest_result = self.write_audio_capture_manifest(&capture.manifest);
                return Err(error);
            }
        };
        capture.manifest.state = "imported".to_owned();
        capture.manifest.process_id = 0;
        capture.manifest.material_id = Some(ingest.material.id.to_string());
        capture.manifest.material_path = Some(ingest.material.stored_path.clone());
        capture.manifest.updated_at = Utc::now().to_rfc3339();
        self.write_audio_capture_manifest(&capture.manifest)?;
        self.vault.remove_file(&capture.manifest.ready_path)?;

        let job_details = self.show_processing_job(&capture.manifest.job_id)?;
        let run = job_details.runs.into_iter().last().ok_or_else(|| {
            CoreError::Persistence("run de capture absent après finalisation".to_owned())
        })?;
        Ok(AudioCaptureOutcome {
            capture_id: capture.manifest.capture_id,
            job: job_details.job,
            run,
            audio,
            ingest,
            manifest_path: capture.manifest.manifest_path,
        })
    }

    /// Découvre les captures partial/ready et remet les opérations orphelines dans un état récupérable.
    /// Aucun fichier n'est importé par cette opération de découverte.
    pub fn list_audio_capture_recoveries(
        &self,
        session_reference: Option<&str>,
    ) -> Result<AudioCaptureRecoveryReport, AppError> {
        let session_filter = session_reference
            .map(|reference| self.resolve_session(reference).map(|session| session.id.to_string()))
            .transpose()?;
        let captures_relative = Path::new(".nemo").join("captures");
        let captures_root = self.vault.resolve_relative(&captures_relative)?;
        if !captures_root.exists() {
            return Ok(AudioCaptureRecoveryReport { candidates: Vec::new(), issues: Vec::new() });
        }
        let root_metadata = fs::symlink_metadata(&captures_root).map_err(|error| CoreError::External {
            component: "audio-capture-recovery",
            operation: "inspect_capture_root",
            message: error.to_string(),
        })?;
        if !root_metadata.is_dir() || root_metadata.file_type().is_symlink() {
            return Err(CoreError::Conflict("le répertoire de capture n'est pas un dossier sûr".to_owned()).into());
        }

        let entries = fs::read_dir(&captures_root).map_err(|error| CoreError::External {
            component: "audio-capture-recovery",
            operation: "read_capture_root",
            message: error.to_string(),
        })?;
        let mut report = AudioCaptureRecoveryReport { candidates: Vec::new(), issues: Vec::new() };

        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    report.issues.push(AudioCaptureRecoveryIssue {
                        capture_id: "<inconnu>".to_owned(),
                        message: format!("lecture d'une entrée de capture impossible : {error}"),
                    });
                    continue;
                }
            };
            let capture_id = entry.file_name().to_string_lossy().into_owned();
            let entry_type = match entry.file_type() {
                Ok(value) => value,
                Err(error) => {
                    report.issues.push(AudioCaptureRecoveryIssue {
                        capture_id,
                        message: format!("type d'entrée illisible : {error}"),
                    });
                    continue;
                }
            };
            if !entry_type.is_dir() || entry_type.is_symlink() || Uuid::parse_str(&capture_id).is_err() {
                continue;
            }

            let directory_relative = captures_relative.join(&capture_id);
            let manifest_relative = directory_relative.join("capture.json");
            let manifest_path = match self.vault.resolve_relative(&manifest_relative) {
                Ok(path) => path,
                Err(error) => {
                    report.issues.push(AudioCaptureRecoveryIssue {
                        capture_id,
                        message: format!("chemin de manifeste non sûr : {error}"),
                    });
                    continue;
                }
            };
            let manifest_bytes = match fs::read(&manifest_path) {
                Ok(bytes) => bytes,
                Err(error) => {
                    report.issues.push(AudioCaptureRecoveryIssue {
                        capture_id,
                        message: format!("lecture du manifeste impossible : {error}"),
                    });
                    continue;
                }
            };
            let mut manifest: AudioCaptureManifest = match serde_json::from_slice(&manifest_bytes) {
                Ok(value) => value,
                Err(error) => {
                    report.issues.push(AudioCaptureRecoveryIssue {
                        capture_id,
                        message: format!("manifeste JSON invalide : {error}"),
                    });
                    continue;
                }
            };
            if manifest.schema_version != 1
                || manifest.artifact_kind != "audio_capture"
                || manifest.capture_id != capture_id
                || manifest.manifest_path != manifest_relative.to_string_lossy().replace('\\', "/")
                || manifest.partial_path != directory_relative.join("capture.partial.wav").to_string_lossy().replace('\\', "/")
                || manifest.ready_path != directory_relative.join("capture.ready.wav").to_string_lossy().replace('\\', "/")
            {
                report.issues.push(AudioCaptureRecoveryIssue {
                    capture_id,
                    message: "version, identité ou chemins du manifeste incohérents".to_owned(),
                });
                continue;
            }
            if manifest.state == "imported" {
                // Une interruption après la persistance du manifeste mais avant le
                // nettoyage du staging ne doit pas laisser un artefact orphelin.
                if let Some(expected_hash) = manifest.sha256.as_deref() {
                    for relative in [&manifest.ready_path, &manifest.partial_path] {
                        let artifact_path = self.vault.resolve_relative(relative)?;
                        if safe_regular_file_exists(&artifact_path) {
                            match Vault::fingerprint_file(&artifact_path) {
                                Ok(fingerprint) if fingerprint.sha256 == expected_hash => {
                                    self.vault.remove_file(relative)?;
                                }
                                Ok(_) => report.issues.push(AudioCaptureRecoveryIssue {
                                    capture_id: capture_id.clone(),
                                    message: "staging déjà importé mais empreinte différente ; fichier conservé".to_owned(),
                                }),
                                Err(error) => report.issues.push(AudioCaptureRecoveryIssue {
                                    capture_id: capture_id.clone(),
                                    message: format!("nettoyage du staging importé impossible : {error}"),
                                }),
                            }
                        }
                    }
                }
                continue;
            }
            if !matches!(manifest.state.as_str(), "recording" | "paused" | "interrupted" | "importing" | "ready" | "failed") {
                report.issues.push(AudioCaptureRecoveryIssue {
                    capture_id,
                    message: format!("état de capture non pris en charge : {}", manifest.state),
                });
                continue;
            }
            if let Some(session_id) = &session_filter {
                if &manifest.session_id != session_id {
                    continue;
                }
            }

            let mut warning = None;
            let creator_is_alive = matches!(manifest.state.as_str(), "recording" | "paused" | "interrupted" | "importing")
                && capture_process_is_running_nemo(manifest.process_id);
            if creator_is_alive {
                warning = Some("le processus Nemo créateur est encore actif ; aucune récupération concurrente n'est autorisée".to_owned());
            } else if matches!(manifest.state.as_str(), "recording" | "paused" | "importing") {
                if manifest.state == "importing" {
                    // L'audio est déjà finalisé ; seul le processus d'import a été interrompu.
                    manifest.state = "ready".to_owned();
                    manifest.process_id = 0;
                    manifest.failure.get_or_insert_with(|| "processus Nemo terminé pendant l'import ; reprise idempotente possible".to_owned());
                } else {
                    manifest.state = "interrupted".to_owned();
                    manifest.failure.get_or_insert_with(|| "processus Nemo terminé avant la finalisation".to_owned());
                }
                manifest.updated_at = Utc::now().to_rfc3339();
                if let Err(error) = self.write_audio_capture_manifest(&manifest) {
                    report.issues.push(AudioCaptureRecoveryIssue {
                        capture_id: capture_id.clone(),
                        message: format!("mise à jour du manifeste interrompu impossible : {error}"),
                    });
                    continue;
                }
            }

            // Le manifeste ne peut pas autoriser l'interruption d'un autre job/run.
            // Un retry peut exister après l'interruption de la tentative référencée.
            let (job_reference, job_state) = match self.show_processing_job(&manifest.job_id) {
                Ok(details) => {
                    let job_reference = details.job.id.short_ref();
                    let job_state = details.job.state.to_string();
                    match find_matching_audio_capture_run(&manifest, &details) {
                        Some(run) => {
                            if run.state == ProcessingRunState::Running && !creator_is_alive {
                                let latest_is_manifest_run = details.runs.last()
                                    .is_some_and(|latest| latest.id == run.id);
                                if details.job.state == JobState::Running && latest_is_manifest_run {
                                    let failure = ProcessingFailure::new(
                                        "audio_capture_process_interrupted",
                                        "le processus ayant ouvert la capture n'est plus actif ; run conservé pour récupération",
                                    )?;
                                    if let Err(error) = self.interrupt_processing_job(&manifest.job_id, Some(failure)) {
                                        warning = Some(format!("run encore actif mais impossible à marquer interrupted : {error}"));
                                    }
                                } else {
                                    warning = Some("le run de capture est encore actif mais n'est pas la tentative courante ; récupération différée".to_owned());
                                }
                            } else if matches!(manifest.state.as_str(), "interrupted")
                                && run.state == ProcessingRunState::Running
                            {
                                warning = Some("le manifeste est interrompu mais le run reste actif ; récupération différée".to_owned());
                            }
                            let current_state = self.show_processing_job(&manifest.job_id)
                                .map(|value| value.job.state.to_string())
                                .unwrap_or(job_state);
                            (job_reference, Some(current_state))
                        }
                        None => {
                            warning = Some("le manifeste ne correspond pas au type, à la séance ou au run du job référencé".to_owned());
                            (job_reference, Some(job_state))
                        }
                    }
                }
                Err(error) => {
                    warning.get_or_insert_with(|| format!("job associé introuvable ou illisible : {error}"));
                    (manifest.job_id.clone(), None)
                }
            };

            if SourceKind::from_str(&manifest.source_kind).is_err() {
                warning.get_or_insert_with(|| "source_kind du manifeste inconnu ; import refusé".to_owned());
            }
            match self.resolve_session(&manifest.session_id) {
                Ok(session) if session.course_id.to_string() == manifest.course_id
                    && session.status != SessionStatus::Archived => {
                    match self.repository.get_course(session.course_id)? {
                        Some(course) if course.status != CourseStatus::Archived => {}
                        _ => {
                            warning.get_or_insert_with(|| "le cours associé est absent ou archivé".to_owned());
                        }
                    }
                }
                Ok(_) => {
                    warning.get_or_insert_with(|| "la séance est archivée ou ne correspond pas au cours du manifeste".to_owned());
                }
                Err(error) => {
                    warning.get_or_insert_with(|| format!("la séance du manifeste est introuvable : {error}"));
                }
            }

            let ready_path = match self.vault.resolve_relative(&manifest.ready_path) {
                Ok(path) => path,
                Err(error) => {
                    report.issues.push(AudioCaptureRecoveryIssue {
                        capture_id: capture_id.clone(),
                        message: format!("chemin ready non sûr : {error}"),
                    });
                    continue;
                }
            };
            let partial_path = match self.vault.resolve_relative(&manifest.partial_path) {
                Ok(path) => path,
                Err(error) => {
                    report.issues.push(AudioCaptureRecoveryIssue {
                        capture_id: capture_id.clone(),
                        message: format!("chemin partial non sûr : {error}"),
                    });
                    continue;
                }
            };
            let artifact = if safe_regular_file_exists(&ready_path) {
                Some(("ready", ready_path, manifest.ready_path.clone()))
            } else if safe_regular_file_exists(&partial_path) {
                Some(("partial", partial_path, manifest.partial_path.clone()))
            } else {
                None
            };
            let Some((artifact_kind, artifact_path, relative_path)) = artifact else {
                report.issues.push(AudioCaptureRecoveryIssue {
                    capture_id,
                    message: "aucun fichier capture.partial.wav ou capture.ready.wav récupérable".to_owned(),
                });
                continue;
            };

            let wav_info = match inspect_recovery_pcm16_wav(&artifact_path, artifact_kind == "partial") {
                Ok(info) => info,
                Err(error) => {
                    report.issues.push(AudioCaptureRecoveryIssue {
                        capture_id,
                        message: format!("WAV non récupérable : {error}"),
                    });
                    continue;
                }
            };


            let expected_manifest_sha = manifest.sha256.as_deref();
            if artifact_kind == "ready" {
                if let Some(expected) = expected_manifest_sha {
                    match Vault::fingerprint_file(&artifact_path) {
                        Ok(fingerprint) if fingerprint.sha256 == expected => {}
                        Ok(_) => {
                            warning.get_or_insert_with(|| "empreinte du fichier ready différente du manifeste".to_owned());
                        }
                        Err(error) => {
                            warning.get_or_insert_with(|| format!("empreinte impossible à vérifier : {error}"));
                        }
                    }
                }
            }
            let recoverable = !creator_is_alive && warning.is_none();
            let duration_ms = wav_info.frames.saturating_mul(1_000) / u64::from(wav_info.sample_rate_hz);
            report.candidates.push(AudioCaptureRecoveryCandidate {
                capture_id,
                manifest_state: manifest.state,
                artifact_kind: artifact_kind.to_owned(),
                artifact_path: relative_path,
                session_id: manifest.session_id,
                session_title: manifest.session_title,
                source_kind: manifest.source_kind,
                started_at: manifest.started_at,
                device_name: manifest.device_name,
                sample_rate_hz: wav_info.sample_rate_hz,
                channels: wav_info.channels,
                frames_recoverable: wav_info.frames,
                duration_ms,
                size_bytes: wav_info.checkpoint_size,
                job_reference,
                job_state,
                recoverable,
                warning,
            });
        }

        report.candidates.sort_by(|left, right| left.started_at.cmp(&right.started_at));
        Ok(report)
    }

    /// Importe explicitement une capture partial/ready après inspection et validation.
    /// Le run d'origine n'est jamais réécrit : un run encore actif est interrompu lors de la découverte.
    pub fn recover_audio_capture(
        &self,
        capture_id: &str,
    ) -> Result<AudioCaptureRecoveryOutcome, AppError> {
        let report = self.list_audio_capture_recoveries(None)?;
        let candidate = report.candidates.into_iter()
            .find(|candidate| candidate.capture_id == capture_id)
            .ok_or_else(|| CoreError::NotFound {
                entity: "capture récupérable",
                reference: capture_id.to_owned(),
            })?;
        if !candidate.recoverable {
            return Err(CoreError::Conflict(candidate.warning.unwrap_or_else(|| {
                "cette capture ne peut pas être importée en l'état".to_owned()
            })).into());
        }

        let directory_relative = Path::new(".nemo").join("captures").join(capture_id);
        let manifest_relative = directory_relative.join("capture.json");
        let manifest_path = self.vault.resolve_relative(&manifest_relative)?;
        let manifest_bytes = fs::read(&manifest_path).map_err(|error| CoreError::External {
            component: "audio-capture-recovery",
            operation: "read_manifest_for_import",
            message: error.to_string(),
        })?;
        let mut manifest: AudioCaptureManifest = serde_json::from_slice(&manifest_bytes)
            .map_err(|error| CoreError::Persistence(format!("manifeste de capture invalide : {error}")))?;
        let expected_directory = Path::new(".nemo").join("captures").join(capture_id);
        let expected_manifest = expected_directory.join("capture.json").to_string_lossy().replace('\\', "/");
        let expected_partial = expected_directory.join("capture.partial.wav").to_string_lossy().replace('\\', "/");
        let expected_ready = expected_directory.join("capture.ready.wav").to_string_lossy().replace('\\', "/");
        if manifest.capture_id != capture_id
            || manifest.schema_version != 1
            || manifest.artifact_kind != "audio_capture"
            || manifest.manifest_path != expected_manifest
            || manifest.partial_path != expected_partial
            || manifest.ready_path != expected_ready
            || !matches!(manifest.state.as_str(), "interrupted" | "ready" | "failed")
        {
            return Err(CoreError::Conflict("identité, version, état ou chemins du manifeste invalides".to_owned()).into());
        }
        SourceKind::from_str(&manifest.source_kind)?;
        let session = self.resolve_session(&manifest.session_id)?;
        if session.course_id.to_string() != manifest.course_id || session.status == SessionStatus::Archived {
            return Err(CoreError::Conflict("la séance du manifeste ne correspond plus au cours ou est archivée".to_owned()).into());
        }
        let course = self.repository.get_course(session.course_id)?.ok_or_else(|| CoreError::NotFound {
            entity: "cours", reference: manifest.course_id.clone(),
        })?;
        if course.status == CourseStatus::Archived {
            return Err(CoreError::Conflict("le cours associé à la capture est archivé".to_owned()).into());
        }
        let job_details = self.show_processing_job(&manifest.job_id)?;
        let matching_run = find_matching_audio_capture_run(&manifest, &job_details)
            .ok_or_else(|| CoreError::Conflict("le manifeste ne correspond pas au type, à la séance ou au run du job référencé".to_owned()))?;
        // Le job peut déjà porter une nouvelle tentative. Seul le run référencé
        // par ce manifeste doit être terminé pour autoriser cette récupération.
        if matching_run.state == ProcessingRunState::Running {
            return Err(CoreError::Conflict("le run de capture référencé est encore actif ; récupération refusée".to_owned()).into());
        }
        if candidate.artifact_path != if candidate.artifact_kind == "partial" { expected_partial } else { expected_ready } {
            return Err(CoreError::Conflict("l'artefact candidat ne correspond pas au manifeste relu".to_owned()).into());
        }
        manifest.state = "importing".to_owned();
        manifest.process_id = std::process::id();
        manifest.updated_at = Utc::now().to_rfc3339();
        self.write_audio_capture_manifest(&manifest)?;

        let recovered_from_partial = candidate.artifact_kind == "partial";
        let source_relative = if recovered_from_partial {
            Path::new(&manifest.partial_path)
        } else {
            Path::new(&manifest.ready_path)
        };
        let source_path = self.vault.resolve_relative(source_relative)?;
        let wav_info = inspect_recovery_pcm16_wav(&source_path, recovered_from_partial)?;
        let ready_relative = Path::new(&manifest.ready_path);
        let ready_path = self.vault.resolve_relative(ready_relative)?;
        if recovered_from_partial {
            if ready_path.exists() {
                return Err(CoreError::Conflict("le fichier ready existe déjà ; aucune récupération ne l'écrasera".to_owned()).into());
            }
            let file = fs::OpenOptions::new().write(true).open(&source_path)
                .map_err(|error| CoreError::External {
                    component: "audio-capture-recovery", operation: "open_partial_for_truncate", message: error.to_string(),
                })?;
            file.set_len(wav_info.checkpoint_size).map_err(|error| CoreError::External {
                component: "audio-capture-recovery", operation: "truncate_uncheckpointed_tail", message: error.to_string(),
            })?;
            file.sync_all().map_err(|error| CoreError::External {
                component: "audio-capture-recovery", operation: "sync_recovered_partial", message: error.to_string(),
            })?;
            fs::hard_link(&source_path, &ready_path).map_err(|error| CoreError::External {
                component: "audio-capture-recovery", operation: "publish_recovered_ready_without_overwrite", message: error.to_string(),
            })?;
            fs::remove_file(&source_path).map_err(|error| CoreError::External {
                component: "audio-capture-recovery", operation: "remove_recovered_partial_link", message: error.to_string(),
            })?;
            if let Some(parent) = ready_path.parent() {
                if let Ok(directory) = fs::File::open(parent) {
                    directory.sync_all().map_err(|error| CoreError::External {
                        component: "audio-capture-recovery", operation: "sync_recovered_directory", message: error.to_string(),
                    })?;
                }
            }
        }

        let wav_info = inspect_recovery_pcm16_wav(&ready_path, false)?;
        let fingerprint = Vault::fingerprint_file(&ready_path)?;
        if !recovered_from_partial {
            if let Some(expected_hash) = manifest.sha256.as_deref() {
                if expected_hash != fingerprint.sha256 {
                    return Err(CoreError::Conflict("empreinte du fichier ready différente de celle du manifeste".to_owned()).into());
                }
            }
        }
        manifest.state = "importing".to_owned();
        manifest.frames_written = wav_info.frames;
        manifest.sample_rate_hz = wav_info.sample_rate_hz;
        manifest.channels = wav_info.channels;
        manifest.duration_ms = Some(wav_info.frames.saturating_mul(1_000) / u64::from(wav_info.sample_rate_hz));
        manifest.size_bytes = Some(fingerprint.size_bytes);
        manifest.sha256 = Some(fingerprint.sha256);
        manifest.updated_at = Utc::now().to_rfc3339();
        self.write_audio_capture_manifest(&manifest)?;

        let ingest = match self.ingest_add(
            &ready_path,
            &manifest.source_kind,
            None,
            Some(&manifest.session_id),
        ) {
            Ok(ingest) => ingest,
            Err(error) => {
                manifest.state = "ready".to_owned();
                manifest.process_id = 0;
                manifest.failure = Some(format!("import de récupération en attente : {error}"));
                manifest.updated_at = Utc::now().to_rfc3339();
                let _manifest_result = self.write_audio_capture_manifest(&manifest);
                return Err(error);
            }
        };
        manifest.state = "imported".to_owned();
        manifest.process_id = 0;
        manifest.failure = None;
        manifest.material_id = Some(ingest.material.id.to_string());
        manifest.material_path = Some(ingest.material.stored_path.clone());
        manifest.updated_at = Utc::now().to_rfc3339();
        self.write_audio_capture_manifest(&manifest)?;
        self.vault.remove_file(&manifest.ready_path)?;
        let partial_path = self.vault.resolve_relative(&manifest.partial_path)?;
        if safe_regular_file_exists(&partial_path)
            && Vault::fingerprint_file(&partial_path)
                .is_ok_and(|partial_fingerprint| Some(partial_fingerprint.sha256.as_str()) == manifest.sha256.as_deref())
        {
            self.vault.remove_file(&manifest.partial_path)?;
        }

        Ok(AudioCaptureRecoveryOutcome {
            capture_id: capture_id.to_owned(),
            recovered_from_partial,
            frames_recovered: wav_info.frames,
            duration_ms: manifest.duration_ms.unwrap_or(0),
            ingest,
            manifest_path: manifest.manifest_path,
        })
    }

    fn mark_audio_capture_failed(
        &self,
        manifest: &mut AudioCaptureManifest,
        code: &str,
        message: &str,
    ) -> Result<(), AppError> {
        manifest.state = "failed".to_owned();
        manifest.failure = Some(message.to_owned());
        manifest.updated_at = Utc::now().to_rfc3339();
        let manifest_result = self.write_audio_capture_manifest(manifest);
        let job_result = self.fail_processing_job(&manifest.job_id, code, message);
        manifest_result?;
        job_result?;
        Ok(())
    }

    fn write_audio_capture_manifest(
        &self,
        manifest: &AudioCaptureManifest,
    ) -> Result<(), AppError> {
        let bytes = serde_json::to_vec_pretty(manifest).map_err(|error| {
            CoreError::Persistence(format!("sérialisation du manifeste de capture : {error}"))
        })?;
        self.vault.write_atomic(&manifest.manifest_path, &bytes)?;
        Ok(())
    }

    /// Inspecte les métadonnées techniques d'une ressource audio importée.
    pub fn inspect_audio(&self, reference: &str) -> Result<AudioInspectOutcome, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.inspect_audio_with_progress(reference, &mut no_progress)
    }

    /// Inspecte une ressource audio en relayant les battements de vie de FFprobe.
    pub fn inspect_audio_with_progress(
        &self,
        reference: &str,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<AudioInspectOutcome, AppError> {
        progress(ExecutionProgress::activity("Préparation de l'inspection audio"));
        let material = self.resolve_audio_material(reference)?;
        let source_path = self.vault.resolve_relative(&material.stored_path)?;
        let fingerprint = Vault::fingerprint_file(&source_path)?;
        if fingerprint.sha256 != material.sha256 || fingerprint.size_bytes != material.size_bytes {
            return Err(CoreError::Conflict(
                "l'original audio ne correspond plus à l'empreinte enregistrée".to_owned(),
            )
            .into());
        }
        progress(ExecutionProgress::activity("Vérification de la ressource audio"));
        let inspection = self.audio_engine.inspect_with_progress(&source_path, progress)?;
        Ok(AudioInspectOutcome {
            material_id: material.id,
            original_name: material.original_name,
            inspection,
        })
    }

    /// Convertit une ressource audio vers WAV PCM signé 16 kHz mono sans toucher à l'original.
    ///
    /// La préparation est tracée par un job de transcription et un run immuable. Le fichier
    /// dérivé est publié atomiquement dans un dossier propre à cette tentative.
    pub fn normalize_audio(&self, reference: &str) -> Result<AudioNormalizationOutcome, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.normalize_audio_with_progress(reference, &mut no_progress)
    }

    /// Normalise une ressource tout en relayant les événements de l'adaptateur audio.
    pub fn normalize_audio_with_progress(
        &self,
        reference: &str,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<AudioNormalizationOutcome, AppError> {
        progress(ExecutionProgress::activity("Préparation de la normalisation audio"));
        let material = self.resolve_audio_material(reference)?;
        let source_path = self.vault.resolve_relative(&material.stored_path)?;
        let input_fingerprint = Vault::fingerprint_file(&source_path)?;
        if input_fingerprint.sha256 != material.sha256
            || input_fingerprint.size_bytes != material.size_bytes
        {
            return Err(CoreError::Conflict(
                "l'original audio ne correspond plus à l'empreinte enregistrée".to_owned(),
            )
            .into());
        }

        let versions: AudioToolchainVersion = self.audio_engine.versions_with_progress(progress)?;
        let options = AudioNormalizationOptions::default().validate()?;
        let material_directory = Path::new(&material.stored_path).parent().ok_or_else(|| {
            CoreError::Conflict("chemin de ressource audio invalide".to_owned())
        })?;
        let input_manifest = material_directory.join("metadata.json");
        let input_manifest_absolute = self.vault.resolve_relative(&input_manifest)?;
        if !input_manifest_absolute.is_file() {
            return Err(CoreError::Conflict(
                "le manifeste de la ressource audio est absent".to_owned(),
            )
            .into());
        }
        let input_manifest_path = input_manifest.to_string_lossy().replace('\\', "/");
        let run_options = serde_json::json!({
            "output_container": "wav",
            "output_codec": "pcm_s16le",
            "sample_rate_hz": options.sample_rate_hz,
            "channels": options.channels,
            "source_sha256": material.sha256.clone(),
            "ffprobe_version": versions.ffprobe.clone(),
        });
        let metadata = RunMetadata::new(
            "ffmpeg",
            Some(versions.ffmpeg.clone()),
            None,
            run_options,
            None,
            input_manifest_path,
            Some("audio-normalization-v1".to_owned()),
        )?;

        let job = self.create_processing_job(
            ProcessingTarget::Material(material.id),
            ProcessingJobType::Transcription,
        )?;
        let job_reference = job.id.short_ref();
        let run = self.start_processing_attempt(&job_reference, metadata)?;
        let run_directory = material_directory
            .join("derived")
            .join("audio")
            .join(format!("run-{}", run.id.short_ref()));
        let output_relative = run_directory.join("normalized.wav");
        let output_manifest_relative = run_directory.join("normalization.json");
        let output_relative_string = output_relative.to_string_lossy().replace('\\', "/");

        let processing_result = (|| -> Result<(AudioNormalizationResult, String, u64), AppError> {
            self.vault.ensure_directory(&run_directory)?;
            self.update_processing_progress(&job_reference, ProcessingStage::Inspect, 0.05)?;
            let source_inspection = self.audio_engine.inspect_with_progress(&source_path, progress)?;
            if source_inspection.audio_streams.is_empty() {
                return Err(CoreError::Conflict("aucun flux audio exploitable dans la ressource".to_owned()).into());
            }
            self.update_processing_progress(&job_reference, ProcessingStage::Normalize, 0.10)?;
            let output_path = self.vault.resolve_relative(&output_relative)?;
            let mut progress_error = None;
            let mut last_percent = 0_u8;
            let normalized = {
                let mut report_audio_progress = |event: ExecutionProgress| {
                    if let Some(percent) = event.percent {
                        if percent > last_percent {
                            let mapped = 0.10 + (f64::from(percent) * 0.80 / 100.0);
                            if let Err(error) = self.update_processing_progress(
                                &job_reference,
                                ProcessingStage::Normalize,
                                mapped.min(0.90),
                            ) {
                                if progress_error.is_none() {
                                    progress_error = Some(error.to_string());
                                }
                            }
                            last_percent = percent;
                        }
                    }
                    progress(event);
                };
                self.audio_engine.normalize_with_progress(
                    &source_path,
                    &output_path,
                    options,
                    &mut report_audio_progress,
                )?
            };
            if let Some(error) = progress_error {
                progress(ExecutionProgress::activity(format!(
                    "Attention : progression FFmpeg non enregistrée en base ({}) ; le traitement continue",
                    truncate_failure_message(&error),
                )));
            }
            self.update_processing_progress(&job_reference, ProcessingStage::Normalize, 0.95)?;

            // Vérifie une seconde fois l'original : un fichier externe modifié pendant
            // la conversion ne doit pas être associé au hash enregistré à l'import.
            let final_source_fingerprint = Vault::fingerprint_file(&source_path)?;
            if final_source_fingerprint.sha256 != material.sha256
                || final_source_fingerprint.size_bytes != material.size_bytes
            {
                return Err(CoreError::Conflict(
                    "l'original audio a changé pendant la normalisation ; la dérivation est rejetée".to_owned(),
                )
                .into());
            }

            let fingerprint = Vault::fingerprint_file(&output_path)?;
            let manifest = serde_json::json!({
                "schema_version": 1,
                "artifact_kind": "normalized_audio",
                "job_id": job.id,
                "run_id": run.id,
                "material_id": material.id,
                "source_path": material.stored_path.clone(),
                "source_sha256": material.sha256.clone(),
                "source_inspection": source_inspection,
                "engine": "ffmpeg",
                "engine_version": versions.ffmpeg.clone(),
                "ffprobe_version": versions.ffprobe.clone(),
                "options": options,
                "output": {
                    "path": output_relative_string.clone(),
                    "sha256": fingerprint.sha256.clone(),
                    "size_bytes": fingerprint.size_bytes,
                    "format_name": normalized.format_name.clone(),
                    "codec_name": normalized.codec_name.clone(),
                    "duration_ms": normalized.duration_ms,
                    "sample_rate_hz": normalized.sample_rate_hz,
                    "channels": normalized.channels,
                },
            });
            let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|error| {
                CoreError::Persistence(format!("sérialisation du manifeste audio : {error}"))
            })?;
            self.vault.write_atomic(&output_manifest_relative, &manifest_bytes)?;
            Ok((normalized, fingerprint.sha256, fingerprint.size_bytes))
        })();

        let (audio, output_sha256, output_size_bytes) = match processing_result {
            Ok(result) => result,
            Err(error) => {
                let _remove_audio = self.vault.remove_file(&output_relative);
                let _remove_manifest = self.vault.remove_file(&output_manifest_relative);
                let failure_message = truncate_failure_message(&error.to_string());
                self.fail_processing_job(&job_reference, "audio_normalization_failed", &failure_message)?;
                return Err(error);
            }
        };

        let completed_job = self.succeed_processing_job(
            &job_reference,
            Some(output_relative_string.clone()),
            RunValidationState::Valid,
        )?;
        let completed_run = self
            .repository
            .list_processing_runs(completed_job.id)?
            .into_iter()
            .last()
            .ok_or_else(|| CoreError::Conflict("run audio introuvable après finalisation".to_owned()))?;

        Ok(AudioNormalizationOutcome {
            material_id: material.id,
            job: completed_job,
            run: completed_run,
            output_path: output_relative_string,
            output_sha256,
            output_size_bytes,
            audio,
        })
    }

    /// Transcrit une ressource audio via l'adaptateur ASR configuré.
    ///
    /// La normalisation et la transcription sont deux jobs distincts : chaque run
    /// conserve ses propres options, ses entrées et ses artefacts immuables.
    pub fn transcribe_audio(
        &self,
        reference: &str,
        model_path: &Path,
        options: TranscriptionOptions,
    ) -> Result<TranscriptionOutcome, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.transcribe_audio_with_progress(reference, model_path, options, &mut no_progress)
    }

    /// Transcrit une ressource et relaie la progression de la normalisation puis de l'ASR.
    pub fn transcribe_audio_with_progress(
        &self,
        reference: &str,
        model_path: &Path,
        options: TranscriptionOptions,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<TranscriptionOutcome, AppError> {
        progress(ExecutionProgress::activity("Préparation de la transcription"));
        let options = options.validate()?;
        let material = self.resolve_audio_material(reference)?;
        let model_metadata = std::fs::symlink_metadata(model_path).map_err(|error| {
            CoreError::External {
                component: "whisper.cpp",
                operation: "validate_model",
                message: format!("accès au modèle {} : {error}", model_path.display()),
            }
        })?;
        if !model_metadata.is_file() || model_metadata.file_type().is_symlink() || model_metadata.len() == 0 {
            return Err(CoreError::Conflict(format!(
                "le modèle Whisper doit être un fichier régulier non vide : {}",
                model_path.display()
            ))
            .into());
        }
        let model_fingerprint = Vault::fingerprint_file(model_path)?;
        let model_name = model_path
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| CoreError::Conflict("nom de fichier du modèle Whisper absent".to_owned()))?;
        let engine_version = self.transcription_engine.version_with_progress(progress)?;

        // Cette opération crée et vérifie le WAV d'interopérabilité en conservant
        // l'original. Son job/run reste séparé du run ASR ci-dessous.
        let normalized = self.normalize_audio_with_progress(reference, progress)?;
        let normalized_audio_absolute = self.vault.resolve_relative(&normalized.output_path)?;
        let normalized_fingerprint = Vault::fingerprint_file(&normalized_audio_absolute)?;
        if normalized_fingerprint.sha256 != normalized.output_sha256
            || normalized_fingerprint.size_bytes != normalized.output_size_bytes
        {
            return Err(CoreError::Conflict(
                "le WAV normalisé ne correspond plus à son empreinte enregistrée".to_owned(),
            )
            .into());
        }

        let normalized_directory = Path::new(&normalized.output_path).parent().ok_or_else(|| {
            CoreError::Conflict("chemin WAV normalisé invalide".to_owned())
        })?;
        let normalization_manifest = normalized_directory.join("normalization.json");
        let normalization_manifest_absolute = self.vault.resolve_relative(&normalization_manifest)?;
        if !normalization_manifest_absolute.is_file() {
            return Err(CoreError::Conflict(
                "le manifeste de normalisation audio est absent".to_owned(),
            )
            .into());
        }
        let normalization_manifest_path = normalization_manifest.to_string_lossy().replace('\\', "/");
        let run_options = serde_json::json!({
            "language": options.language,
            "threads": options.threads,
            "initial_prompt": options.initial_prompt,
            "lexicon_terms": options.lexicon_terms,
            "effective_prompt": options.effective_prompt(),
            "device": "cpu",
            "input_format": "wav_pcm_s16le_16000_mono",
            "model_file": model_name,
            "model_sha256": model_fingerprint.sha256,
            "model_size_bytes": model_fingerprint.size_bytes,
            "normalization_run_id": normalized.run.id,
            "normalized_audio_sha256": normalized.output_sha256,
        });
        let metadata = RunMetadata::new(
            "whisper.cpp",
            Some(engine_version.clone()),
            Some(model_name.clone()),
            run_options,
            None,
            normalization_manifest_path,
            Some("whisper-cli-json-v1".to_owned()),
        )?;
        let job = self.create_processing_job(
            ProcessingTarget::Material(material.id),
            ProcessingJobType::Transcription,
        )?;
        let job_reference = job.id.short_ref();
        let run = self.start_processing_attempt(&job_reference, metadata)?;
        let material_directory = Path::new(&material.stored_path).parent().ok_or_else(|| {
            CoreError::Conflict("chemin de ressource audio invalide".to_owned())
        })?;
        let run_directory = material_directory
            .join("derived")
            .join("transcripts")
            .join(format!("run-{}", run.id.short_ref()));
        let raw_output_relative = run_directory.join("whisper-output.json");
        let transcript_relative = run_directory.join("transcript.json");
        let raw_output_path = raw_output_relative.to_string_lossy().replace('\\', "/");
        let transcript_path = transcript_relative.to_string_lossy().replace('\\', "/");

        let processing_result = (|| -> Result<(TranscriptionOutput, String, u64, String, u64), AppError> {
            self.vault.ensure_directory(&run_directory)?;
            self.update_processing_progress(&job_reference, ProcessingStage::Transcribe, 0.10)?;
            let raw_output_absolute = self.vault.resolve_relative(&raw_output_relative)?;
            let mut progress_error = None;
            let mut last_percent = 0_u8;
            let transcription = {
                let mut report_asr_progress = |event: ExecutionProgress| {
                    if let Some(percent) = event.percent {
                        if percent > last_percent {
                            let mapped = 0.10 + (f64::from(percent) * 0.80 / 100.0);
                            if let Err(error) = self.update_processing_progress(
                                &job_reference,
                                ProcessingStage::Transcribe,
                                mapped.min(0.90),
                            ) {
                                if progress_error.is_none() {
                                    progress_error = Some(error.to_string());
                                }
                            }
                            last_percent = percent;
                        }
                    }
                    progress(event);
                };
                self.transcription_engine.transcribe_with_progress(
                    &normalized_audio_absolute,
                    model_path,
                    &raw_output_absolute,
                    options.clone(),
                    &mut report_asr_progress,
                )?
            };
            if let Some(error) = progress_error {
                progress(ExecutionProgress::activity(format!(
                    "Attention : progression Whisper non enregistrée en base ({}) ; le traitement continue",
                    truncate_failure_message(&error),
                )));
            }
            transcription.validate()?;
            let normalized_after = Vault::fingerprint_file(&normalized_audio_absolute)?;
            if normalized_after.sha256 != normalized_fingerprint.sha256
                || normalized_after.size_bytes != normalized_fingerprint.size_bytes
            {
                return Err(CoreError::Conflict(
                    "le WAV normalisé a été modifié pendant la transcription".to_owned(),
                )
                .into());
            }
            let model_after = Vault::fingerprint_file(model_path)?;
            if model_after.sha256 != model_fingerprint.sha256
                || model_after.size_bytes != model_fingerprint.size_bytes
            {
                return Err(CoreError::Conflict(
                    "le modèle Whisper a été modifié pendant la transcription".to_owned(),
                )
                .into());
            }
            let raw_output_fingerprint = Vault::fingerprint_file(&raw_output_absolute)?;
            if raw_output_fingerprint.size_bytes == 0 {
                return Err(CoreError::Conflict(
                    "whisper-cli a produit un JSON brut vide".to_owned(),
                )
                .into());
            }
            self.update_processing_progress(&job_reference, ProcessingStage::Validate, 0.95)?;

            let artifact = serde_json::json!({
                "schema_version": 1,
                "artifact_kind": "transcription",
                "material_id": material.id,
                "source": {
                    "original_path": material.stored_path,
                    "original_sha256": material.sha256,
                    "normalized_audio_path": normalized.output_path,
                    "normalized_audio_sha256": normalized.output_sha256,
                    "normalization_run_id": normalized.run.id,
                },
                "engine": {
                    "id": "whisper.cpp",
                    "version": engine_version,
                },
                "model_file": model_name,
                "model_sha256": model_fingerprint.sha256,
                "model_size_bytes": model_fingerprint.size_bytes,
                "options": options,
                "raw_output_path": raw_output_path,
                "raw_output_sha256": raw_output_fingerprint.sha256,
                "raw_output_size_bytes": raw_output_fingerprint.size_bytes,
                "audio_duration_ms": normalized.audio.duration_ms,
                "detected_language": transcription.detected_language,
                "segments": transcription.segments,
            });
            let bytes = serde_json::to_vec_pretty(&artifact).map_err(|error| {
                CoreError::Persistence(format!("sérialisation du transcript : {error}"))
            })?;
            self.vault.write_atomic(&transcript_relative, &bytes)?;
            let transcript_absolute = self.vault.resolve_relative(&transcript_relative)?;
            let fingerprint = Vault::fingerprint_file(&transcript_absolute)?;

            // Les transcriptions approuvables restent des artefacts versionnés ;
            // leur texte est aussi indexé localement pour `nemo find`. Comme pour
            // l'indexation des textes importés, les contenus volumineux ne sont
            // pas copiés intégralement dans FTS5.
            const MAX_INDEXED_TRANSCRIPT_BYTES: usize = 2 * 1024 * 1024;
            let transcript_text_bytes = transcription
                .segments
                .iter()
                .fold(0_usize, |total, segment| total.saturating_add(segment.text.len() + 1));
            let transcript_title = format!("Transcription — {}", material.original_name);
            let mut search_content = format!(
                "{}\n{}\n",
                transcript_title,
                material.source_kind.as_str(),
            );
            if transcript_text_bytes <= MAX_INDEXED_TRANSCRIPT_BYTES {
                for segment in &transcription.segments {
                    search_content.push_str(&segment.text);
                    search_content.push('\n');
                }
            } else {
                search_content.push_str("contenu de transcription volumineux non indexé");
            }
            self.search_repository.index_document(
                "transcript",
                &run.id.to_string(),
                &transcript_title,
                &search_content,
            )?;

            Ok((
                transcription,
                fingerprint.sha256,
                fingerprint.size_bytes,
                raw_output_fingerprint.sha256,
                raw_output_fingerprint.size_bytes,
            ))
        })();

        let (
            transcription,
            transcript_sha256,
            transcript_size_bytes,
            raw_output_sha256,
            raw_output_size_bytes,
        ) = match processing_result {
            Ok(result) => result,
            Err(error) => {
                let _remove_raw = self.vault.remove_file(&raw_output_relative);
                let _remove_transcript = self.vault.remove_file(&transcript_relative);
                let failure_message = truncate_failure_message(&error.to_string());
                self.fail_processing_job(&job_reference, "transcription_failed", &failure_message)?;
                return Err(error);
            }
        };

        let completed_job = self.succeed_processing_job(
            &job_reference,
            Some(transcript_path.clone()),
            RunValidationState::Valid,
        )?;
        let completed_run = self
            .repository
            .list_processing_runs(completed_job.id)?
            .into_iter()
            .last()
            .ok_or_else(|| CoreError::Conflict("run de transcription introuvable après finalisation".to_owned()))?;

        Ok(TranscriptionOutcome {
            material_id: material.id,
            job: completed_job,
            run: completed_run,
            normalized_audio_path: normalized.output_path,
            raw_output_path,
            transcript_path,
            transcript_sha256,
            transcript_size_bytes,
            raw_output_sha256,
            raw_output_size_bytes,
            model_sha256: model_fingerprint.sha256,
            model_size_bytes: model_fingerprint.size_bytes,
            audio_duration_ms: normalized.audio.duration_ms,
            transcription,
        })
    }

    /// Charge un run de transcription réussi et sa dernière révision approuvée éventuelle.
    pub fn load_transcription_edit_draft(
        &self,
        job_reference: &str,
        run_reference: &str,
    ) -> Result<TranscriptionEditDraft, AppError> {
        let details = self.show_processing_job(job_reference)?;
        let wanted_run = run_reference.trim();
        if wanted_run.is_empty() {
            return Err(CoreError::Conflict("référence de run vide".to_owned()).into());
        }
        let run = details
            .runs
            .iter()
            .find(|candidate| {
                candidate.id.short_ref().eq_ignore_ascii_case(wanted_run)
                    || candidate.id.to_string().eq_ignore_ascii_case(wanted_run)
            })
            .ok_or_else(|| {
                CoreError::NotFound { entity: "run", reference: wanted_run.to_owned() }
            })?;
        if run.state != ProcessingRunState::Succeeded {
            return Err(CoreError::Conflict(
                "seul un run de transcription terminé avec succès peut être corrigé".to_owned(),
            )
            .into());
        }
        let transcript_path = run.output_path.as_deref().ok_or_else(|| {
            CoreError::Conflict("le run ne référence aucun artefact de transcription".to_owned())
        })?;
        let transcript_relative = Path::new(transcript_path);
        let transcript_absolute = self.vault.resolve_relative(transcript_relative)?;
        let transcript_bytes = fs::read(&transcript_absolute).map_err(|error| {
            CoreError::Persistence(format!("lecture du transcript brut impossible : {error}"))
        })?;
        let fingerprint = Vault::fingerprint_file(&transcript_absolute)?;
        let artifact: serde_json::Value = serde_json::from_slice(&transcript_bytes).map_err(|error| {
            CoreError::Persistence(format!("JSON du transcript brut invalide : {error}"))
        })?;
        if artifact.get("artifact_kind").and_then(serde_json::Value::as_str)
            != Some("transcription")
        {
            return Err(CoreError::Conflict(
                "l'artefact du run n'est pas une transcription brute reconnue".to_owned(),
            )
            .into());
        }
        let material_id = artifact
            .get("material_id")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| CoreError::Persistence("material_id absent du transcript".to_owned()))?
            .to_owned();
        let detected_language: Option<String> = serde_json::from_value(
            artifact.get("detected_language").cloned().unwrap_or(serde_json::Value::Null),
        )
        .map_err(|error| CoreError::Persistence(format!("langue du transcript invalide : {error}")))?;
        let raw_segments: Vec<TranscriptionSegment> = serde_json::from_value(
            artifact.get("segments").cloned().ok_or_else(|| {
                CoreError::Persistence("segments absents du transcript brut".to_owned())
            })?,
        )
        .map_err(|error| CoreError::Persistence(format!("segments du transcript invalides : {error}")))?;
        let raw_transcription = TranscriptionOutput {
            detected_language: detected_language.clone(),
            segments: raw_segments,
        };
        raw_transcription.validate()?;

        let run_id = run.id.to_string();
        let run_short_ref = run.id.short_ref();
        let revisions_relative = transcript_relative
            .parent()
            .ok_or_else(|| CoreError::Conflict("chemin du transcript sans dossier parent".to_owned()))?
            .join("revisions");
        let revisions_absolute = self.vault.resolve_relative(&revisions_relative)?;
        let latest = load_latest_transcription_revision(&revisions_absolute)?;
        let (transcription, parent_revision_id) = match latest {
            Some(revision) => {
                validate_stored_transcription_revision(&revision)?;
                if revision.source_run_id != run_id
                    || revision.source_transcript_path != transcript_path
                    || revision.source_transcript_sha256 != fingerprint.sha256
                    || revision.material_id != material_id
                {
                    return Err(CoreError::Conflict(
                        "la dernière révision ne correspond plus au transcript source de ce run".to_owned(),
                    )
                    .into());
                }
                (
                    TranscriptionOutput {
                        detected_language: revision.detected_language,
                        segments: revision.segments,
                    },
                    Some(revision.revision_id),
                )
            }
            None => (raw_transcription, None),
        };
        transcription.validate()?;

        let segments = transcription
            .segments
            .iter()
            .map(|segment| TranscriptionSegmentEdit {
                start_ms: segment.start_ms,
                end_ms: segment.end_ms,
                text: segment.text.clone(),
                speaker_label: segment.speaker_label.clone(),
                confidence: segment.confidence,
            })
            .collect();
        Ok(TranscriptionEditDraft {
            job_reference: details.job.id.short_ref(),
            run_reference: run_short_ref,
            run_id,
            material_id,
            transcript_path: transcript_path.to_owned(),
            transcript_sha256: fingerprint.sha256,
            parent_revision_id,
            detected_language: transcription.detected_language,
            segments,
        })
    }

    /// Crée une nouvelle révision approuvée sans modifier le transcript brut ni les révisions précédentes.
    pub fn save_transcription_revision(
        &self,
        draft: &TranscriptionEditDraft,
        edits: Vec<TranscriptionSegmentEdit>,
    ) -> Result<TranscriptionRevisionOutcome, AppError> {
        // Relecture pour détecter une modification concurrente depuis l'ouverture de l'éditeur.
        let current = self.load_transcription_edit_draft(&draft.job_reference, &draft.run_reference)?;
        if current.run_id != draft.run_id
            || current.transcript_path != draft.transcript_path
            || current.transcript_sha256 != draft.transcript_sha256
            || current.parent_revision_id != draft.parent_revision_id
        {
            return Err(CoreError::Conflict(
                "le transcript ou sa révision a changé pendant l'édition ; recharge le brouillon".to_owned(),
            )
            .into());
        }
        let mut transcription = apply_transcription_segment_edits(&current, &edits)?;
        transcription.validate()?;

        let revision_id = Uuid::now_v7().to_string();
        let revision = StoredTranscriptionRevision {
            schema_version: 1,
            artifact_kind: "transcription_revision".to_owned(),
            revision_id: revision_id.clone(),
            created_at: Utc::now().to_rfc3339(),
            review_state: "approved".to_owned(),
            source_run_id: current.run_id.clone(),
            source_transcript_path: current.transcript_path.clone(),
            source_transcript_sha256: current.transcript_sha256.clone(),
            material_id: current.material_id.clone(),
            parent_revision_id: current.parent_revision_id.clone(),
            detected_language: transcription.detected_language.clone(),
            segments: std::mem::take(&mut transcription.segments),
        };
        let transcript_relative = Path::new(&current.transcript_path);
        let revision_directory = transcript_relative
            .parent()
            .ok_or_else(|| CoreError::Conflict("chemin du transcript sans dossier parent".to_owned()))?
            .join("revisions");
        self.vault.ensure_directory(&revision_directory)?;
        let revision_relative = revision_directory.join(format!("revision-{revision_id}.json"));
        let revision_absolute = self.vault.resolve_relative(&revision_relative)?;
        if revision_absolute.exists() {
            return Err(CoreError::Conflict(
                "collision d'identifiant de révision ; aucune donnée n'a été remplacée".to_owned(),
            )
            .into());
        }
        let bytes = serde_json::to_vec_pretty(&revision).map_err(|error| {
            CoreError::Persistence(format!("sérialisation de la révision impossible : {error}"))
        })?;
        self.vault.write_atomic(&revision_relative, &bytes)?;
        let fingerprint = Vault::fingerprint_file(&revision_absolute)?;
        let revision_path = revision_relative.to_string_lossy().replace('\\', "/");

        // Le document FTS du run est remplacé par la version humaine approuvée.
        // Le fichier brut et chaque révision restent, eux, conservés séparément.
        let title = format!("Transcription corrigée — {}", current.material_id);
        let mut content = format!("{title}\ntranscription manuelle approuvée\n");
        const MAX_INDEXED_TRANSCRIPT_BYTES: usize = 2 * 1024 * 1024;
        let text_bytes = revision
            .segments
            .iter()
            .fold(0_usize, |total, segment| total.saturating_add(segment.text.len() + 1));
        if text_bytes <= MAX_INDEXED_TRANSCRIPT_BYTES {
            for segment in &revision.segments {
                content.push_str(&segment.text);
                content.push('\n');
            }
        } else {
            content.push_str("contenu de transcription volumineux non indexé");
        }
        self.search_repository.index_document("transcript", &current.run_id, &title, &content)?;

        Ok(TranscriptionRevisionOutcome {
            revision_id,
            parent_revision_id: revision.parent_revision_id,
            run_id: current.run_id,
            revision_path,
            revision_sha256: fingerprint.sha256,
            revision_size_bytes: fingerprint.size_bytes,
            segment_count: revision.segments.len(),
            review_state: revision.review_state,
        })
    }

    fn resolve_audio_material(&self, reference: &str) -> Result<Material, AppError> {
        let material = self.resolve_material(reference)?;
        if material.media_kind != MediaKind::Audio {
            return Err(CoreError::Conflict(format!(
                "la ressource `{}` n'est pas un fichier audio",
                material.original_name
            ))
            .into());
        }
        Ok(material)
    }

    /// Liste les jobs récents, avec un filtre d'état optionnel.
    pub fn list_processing_jobs(
        &self,
        state: Option<JobState>,
        limit: usize,
    ) -> Result<Vec<ProcessingJob>, AppError> {
        Ok(self.repository.list_processing_jobs(state, limit)?)
    }

    /// Affiche un job et l'ensemble de ses tentatives connues.
    pub fn show_processing_job(&self, reference: &str) -> Result<ProcessingJobDetails, AppError> {
        let job = self.resolve_processing_job(reference)?;
        let runs = self.repository.list_processing_runs(job.id)?;
        Ok(ProcessingJobDetails { job, runs })
    }

    /// Démarre une tentative ; l'insert du run et le passage à `running` sont atomiques.
    pub fn start_processing_attempt(
        &self,
        reference: &str,
        metadata: RunMetadata,
    ) -> Result<ProcessingRun, AppError> {
        let mut job = self.resolve_processing_job(reference)?;
        let run = job.start_attempt(metadata)?;
        self.repository.start_processing_attempt(&job, &run)?;
        Ok(run)
    }

    /// Enregistre une étape et une progression monotone dans la tentative courante.
    pub fn update_processing_progress(
        &self,
        reference: &str,
        stage: ProcessingStage,
        progress: f64,
    ) -> Result<ProcessingJob, AppError> {
        let mut job = self.resolve_processing_job(reference)?;
        let expected_state = job.state;
        job.update_progress(stage, progress)?;
        self.repository.persist_processing_job(&job, expected_state, None)?;
        Ok(job)
    }

    /// Finalise le job et son run courant dans une transaction SQLite.
    pub fn succeed_processing_job(
        &self,
        reference: &str,
        output_path: Option<String>,
        validation_state: RunValidationState,
    ) -> Result<ProcessingJob, AppError> {
        let mut job = self.resolve_processing_job(reference)?;
        let mut run = self.current_processing_run(job.id)?;
        let expected_state = job.state;
        run.mark_succeeded(output_path, validation_state)?;
        job.mark_succeeded()?;
        self.repository.persist_processing_job(&job, expected_state, Some(&run))?;
        Ok(job)
    }

    /// Finalise le job et son run en échec avec un code d'erreur stable.
    pub fn fail_processing_job(
        &self,
        reference: &str,
        code: &str,
        message: &str,
    ) -> Result<ProcessingJob, AppError> {
        let mut job = self.resolve_processing_job(reference)?;
        let mut run = self.current_processing_run(job.id)?;
        let expected_state = job.state;
        let failure = ProcessingFailure::new(code, message)?;
        run.mark_failed(failure.clone())?;
        job.mark_failed(failure)?;
        self.repository.persist_processing_job(&job, expected_state, Some(&run))?;
        Ok(job)
    }

    /// Réessaie un job échoué/interrompu sans effacer les runs précédents.
    pub fn retry_processing_job(&self, reference: &str) -> Result<ProcessingJob, AppError> {
        let mut job = self.resolve_processing_job(reference)?;
        let expected_state = job.state;
        job.retry()?;
        self.repository.persist_processing_job(&job, expected_state, None)?;
        Ok(job)
    }

    /// Marque comme interrompus un job actif et son run courant.
    pub fn interrupt_processing_job(
        &self,
        reference: &str,
        failure: Option<ProcessingFailure>,
    ) -> Result<ProcessingJob, AppError> {
        let mut job = self.resolve_processing_job(reference)?;
        let mut run = self.current_processing_run(job.id)?;
        let expected_state = job.state;
        run.mark_interrupted(failure.clone())?;
        job.mark_interrupted(failure)?;
        self.repository.persist_processing_job(&job, expected_state, Some(&run))?;
        Ok(job)
    }

    /// Annule un job en attente ou en cours ; une tentative active est finalisée aussi.
    pub fn cancel_processing_job(&self, reference: &str) -> Result<ProcessingJob, AppError> {
        let mut job = self.resolve_processing_job(reference)?;
        let expected_state = job.state;
        let mut run = if expected_state == JobState::Running {
            Some(self.current_processing_run(job.id)?)
        } else {
            None
        };
        job.mark_cancelled()?;
        if let Some(active_run) = run.as_mut() {
            active_run.mark_cancelled()?;
        }
        self.repository.persist_processing_job(&job, expected_state, run.as_ref())?;
        Ok(job)
    }

    fn current_processing_run(&self, job_id: JobId) -> Result<ProcessingRun, AppError> {
        let runs = self.repository.list_processing_runs(job_id)?;
        let run = runs.into_iter().last().ok_or_else(|| {
            CoreError::Conflict("aucun run n'est associé à la tentative active".to_owned())
        })?;
        if run.state != nemo_domain::ProcessingRunState::Running {
            return Err(CoreError::Conflict(
                "la dernière tentative n'est pas en cours d'exécution".to_owned(),
            )
            .into());
        }
        Ok(run)
    }

    fn resolve_processing_job(&self, reference: &str) -> Result<ProcessingJob, AppError> {
        let query = reference.trim();
        if query.is_empty() {
            return Err(CoreError::Conflict("référence de job vide".to_owned()).into());
        }
        if let Ok(id) = query.parse::<JobId>() {
            return self.repository.get_processing_job(id)?.ok_or_else(|| {
                CoreError::NotFound { entity: "job", reference: query.to_owned() }.into()
            });
        }
        let matches = self.repository.find_processing_jobs_by_prefix(query)?;
        match matches.as_slice() {
            [job] => Ok(job.clone()),
            [] => Err(CoreError::NotFound {
                entity: "job",
                reference: query.to_owned(),
            }
            .into()),
            many => Err(CoreError::AmbiguousReference {
                reference: query.to_owned(),
                matches: many.iter().map(|job| job.id.short_ref()).collect(),
            }
            .into()),
        }
    }

    /// Recherche dans les contenus textuels indexés localement par FTS5.
    pub fn find(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>, AppError> {
        Ok(self.search_repository.search_documents(query, limit)?)
    }

    /// Réindexe les ressources présentes dans le vault, puis reconstruit la projection FTS5.
    /// Cette commande permet aussi d'ajouter à l'index les ressources importées avant la Phase 1.
    pub fn rebuild_search_index(&self) -> Result<usize, AppError> {
        let materials = self.repository.list_materials(None)?;
        for material in &materials {
            let stored_path = self.vault.resolve_relative(&material.stored_path)?;
            self.index_material(material, &stored_path)?;
        }
        Ok(self.search_repository.rebuild_search_index()?)
    }

    fn index_material(&self, material: &Material, stored_path: &Path) -> Result<(), AppError> {
        const MAX_INDEXED_TEXT_BYTES: u64 = 2 * 1024 * 1024;
        let mut content = format!(
            "{}\n{}\n{}",
            material.original_name,
            material.source_kind.as_str(),
            material.media_kind.as_str(),
        );
        if material.media_kind == MediaKind::Text && material.size_bytes <= MAX_INDEXED_TEXT_BYTES {
            let bytes = std::fs::read(stored_path).map_err(|error| {
                CoreError::Persistence(format!("lecture du texte à indexer : {error}"))
            })?;
            if let Ok(text) = std::str::from_utf8(&bytes) {
                content.push('\n');
                content.push_str(text);
            }
        }
        self.search_repository.index_document(
            "material",
            &material.id.to_string(),
            &material.original_name,
            &content,
        )?;
        Ok(())
    }

    /// Liste les ressources globales, d'un cours ou d'une séance.
    pub fn list_materials(
        &self,
        course_reference: Option<&str>,
        session_reference: Option<&str>,
    ) -> Result<Vec<Material>, AppError> {
        match (course_reference, session_reference) {
            (Some(_), Some(_)) => Err(CoreError::Conflict(
                "utilise --course ou --session, pas les deux simultanément".to_owned(),
            )
            .into()),
            (Some(reference), None) => {
                Ok(self.repository.list_materials(Some(self.resolve_course(reference)?.id))?)
            }
            (None, Some(reference)) => {
                Ok(self.repository.list_session_materials(self.resolve_session(reference)?.id)?)
            }
            (None, None) => Ok(self.repository.list_materials(None)?),
        }
    }

    /// Résout une ressource par ID/préfixe ou nom d'origine unique.
    pub fn show_material(&self, reference: &str) -> Result<Material, AppError> {
        self.resolve_material(reference)
    }

    /// Lie une ressource existante à une ou plusieurs séances de son cours.
    pub fn link_material(
        &self,
        material_reference: &str,
        session_references: &[String],
    ) -> Result<usize, AppError> {
        let material = self.resolve_material(material_reference)?;
        let sessions = session_references
            .iter()
            .map(|reference| self.resolve_session(reference).map(|session| session.id))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(self.repository.link_material_to_sessions(material.id, &sessions)?)
    }

    /// Retire une association sans supprimer la ressource ni son fichier original.
    pub fn unlink_material(
        &self,
        material_reference: &str,
        session_reference: &str,
    ) -> Result<(), AppError> {
        let material = self.resolve_material(material_reference)?;
        let session = self.resolve_session(session_reference)?;
        self.repository.unlink_material_from_session(material.id, session.id)?;
        Ok(())
    }

    /// Diagnostics disponibles dans le socle Phase 0.
    pub fn doctor(&self, full: bool) -> DoctorReport {
        let mut checks = vec![
            DoctorCheck {
                name: "nemo".to_owned(),
                status: CheckStatus::Ok,
                detail: format!("version {}", env!("CARGO_PKG_VERSION")),
            },
            DoctorCheck {
                name: "vault".to_owned(),
                status: CheckStatus::Ok,
                detail: self.vault.root().display().to_string(),
            },
        ];
        match self.vault.writable_probe() {
            Ok(()) => checks.push(ok_check("vault_writable", "écriture dans .nemo possible")),
            Err(error) => checks.push(error_check("vault_writable", error.to_string())),
        }
        match self.store.integrity_check() {
            Ok(value) if value.eq_ignore_ascii_case("ok") => {
                checks.push(ok_check("sqlite_integrity", "PRAGMA integrity_check: ok"))
            }
            Ok(value) => checks.push(error_check("sqlite_integrity", value)),
            Err(error) => checks.push(error_check("sqlite_integrity", error.to_string())),
        }
        match self.store.foreign_key_violations() {
            Ok(0) => checks.push(ok_check("sqlite_foreign_keys", "aucune violation")),
            Ok(count) => checks.push(error_check(
                "sqlite_foreign_keys",
                format!("{count} violation(s) détectée(s)"),
            )),
            Err(error) => checks.push(error_check("sqlite_foreign_keys", error.to_string())),
        }
        match self.store.fts5_available() {
            Ok(true) => checks.push(ok_check("sqlite_fts5", "FTS5 disponible")),
            Ok(false) => checks.push(error_check("sqlite_fts5", "FTS5 indisponible")),
            Err(error) => checks.push(error_check("sqlite_fts5", error.to_string())),
        }
        match self.store.migration_version() {
            Ok(version) => checks
                .push(ok_check("sqlite_migrations", format!("migration courante : {version}"))),
            Err(error) => checks.push(error_check("sqlite_migrations", error.to_string())),
        }
        for executable in ["git", "ffmpeg", "ffprobe", "whisper-cli", "pdftotext", "tesseract", "typst"] {
            checks.push(check_executable(executable));
        }
        if full {
            checks.push(ok_check(
                "full_mode",
                "aucun benchmark ou traitement lourd n'est lancé implicitement",
            ));
        }
        DoctorReport { version: env!("CARGO_PKG_VERSION").to_owned(), full, checks }
    }

    fn resolve_year(&self, reference: &str) -> Result<AcademicYear, AppError> {
        let query = reference.trim();
        let matches = self
            .repository
            .list_years()?
            .into_iter()
            .filter(|year| {
                year.label.eq_ignore_ascii_case(query) || id_matches(&year.id.to_string(), query)
            })
            .collect::<Vec<_>>();
        match matches.len() {
            0 => Err(CoreError::NotFound {
                entity: "année académique",
                reference: query.to_owned(),
            }
            .into()),
            1 => take_one(matches, query, "année académique").map_err(Into::into),
            _ => Err(CoreError::AmbiguousReference {
                reference: query.to_owned(),
                matches: matches.into_iter().map(|year| year.label).collect(),
            }
            .into()),
        }
    }

    fn resolve_course(&self, reference: &str) -> Result<Course, AppError> {
        let query = reference.trim();
        let matches = self
            .repository
            .list_courses(None)?
            .into_iter()
            .filter(|course| {
                course.name.eq_ignore_ascii_case(query) || id_matches(&course.id.to_string(), query)
            })
            .collect::<Vec<_>>();
        match matches.len() {
            0 => Err(CoreError::NotFound { entity: "cours", reference: query.to_owned() }.into()),
            1 => take_one(matches, query, "cours").map_err(Into::into),
            _ => Err(CoreError::AmbiguousReference {
                reference: query.to_owned(),
                matches: matches
                    .into_iter()
                    .map(|course| format!("{} ({})", course.name, course.id.short_ref()))
                    .collect(),
            }
            .into()),
        }
    }

    fn resolve_session(&self, reference: &str) -> Result<Session, AppError> {
        let query = reference.trim();
        let matches = self
            .repository
            .list_sessions(None)?
            .into_iter()
            .filter(|session| {
                session.title.eq_ignore_ascii_case(query)
                    || id_matches(&session.id.to_string(), query)
            })
            .collect::<Vec<_>>();
        match matches.len() {
            0 => Err(CoreError::NotFound { entity: "séance", reference: query.to_owned() }.into()),
            1 => take_one(matches, query, "séance").map_err(Into::into),
            _ => Err(CoreError::AmbiguousReference {
                reference: query.to_owned(),
                matches: matches
                    .into_iter()
                    .map(|session| format!("{} ({})", session.title, session.id.short_ref()))
                    .collect(),
            }
            .into()),
        }
    }

    fn resolve_material(&self, reference: &str) -> Result<Material, AppError> {
        let query = reference.trim();
        let token = query.strip_prefix("material:").unwrap_or(query).trim();
        let matches = self
            .repository
            .list_materials(None)?
            .into_iter()
            .filter(|material| {
                material.original_name.eq_ignore_ascii_case(token)
                    || id_matches(&material.id.to_string(), token)
            })
            .collect::<Vec<_>>();
        match matches.len() {
            0 => {
                Err(CoreError::NotFound { entity: "ressource", reference: query.to_owned() }.into())
            }
            1 => take_one(matches, query, "ressource").map_err(Into::into),
            _ => Err(CoreError::AmbiguousReference {
                reference: query.to_owned(),
                matches: matches
                    .into_iter()
                    .map(|item| format!("{} ({})", item.original_name, item.id.short_ref()))
                    .collect(),
            }
            .into()),
        }
    }

    fn resolve_selected_reference(&self, reference: &str) -> Result<SelectedReference, AppError> {
        let query = reference.trim();
        if query.eq_ignore_ascii_case("last") || query.starts_with('@') {
            let index = if query.eq_ignore_ascii_case("last") {
                0
            } else {
                query[1..].parse::<usize>().ok().and_then(|value| value.checked_sub(1)).ok_or_else(
                    || CoreError::NotFound {
                        entity: "sélection récente",
                        reference: query.to_owned(),
                    },
                )?
            };
            return self
                .repository
                .recent_selections(index.saturating_add(1))?
                .get(index)
                .copied()
                .ok_or_else(|| {
                    CoreError::NotFound {
                        entity: "sélection récente", reference: query.to_owned()
                    }
                    .into()
                });
        }
        let (kind, token) = if let Some(value) = query.strip_prefix("course:") {
            (Some("course"), value.trim())
        } else if let Some(value) = query.strip_prefix("session:") {
            (Some("session"), value.trim())
        } else {
            (None, query)
        };
        let mut matches = Vec::new();
        if kind != Some("session") {
            for course in self.repository.list_courses(None)? {
                if course.name.eq_ignore_ascii_case(token)
                    || id_matches(&course.id.to_string(), token)
                {
                    matches.push((
                        format!("course:{}", course.id.short_ref()),
                        SelectedReference::Course(course.id),
                    ));
                }
            }
        }
        if kind != Some("course") {
            for session in self.repository.list_sessions(None)? {
                if session.title.eq_ignore_ascii_case(token)
                    || id_matches(&session.id.to_string(), token)
                {
                    matches.push((
                        format!("session:{}", session.id.short_ref()),
                        SelectedReference::Session(session.id),
                    ));
                }
            }
        }
        match matches.len() {
            0 => {
                Err(CoreError::NotFound { entity: "cours ou séance", reference: query.to_owned() }
                    .into())
            }
            1 => matches.into_iter().next().map(|(_, value)| value).ok_or_else(|| {
                CoreError::NotFound { entity: "cours ou séance", reference: query.to_owned() }
                    .into()
            }),
            _ => Err(CoreError::AmbiguousReference {
                reference: query.to_owned(),
                matches: matches.into_iter().map(|(label, _)| label).collect(),
            }
            .into()),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct RecoveryWavInfo {
    sample_rate_hz: u32,
    channels: u16,
    frames: u64,
    checkpoint_size: u64,
}

fn find_matching_audio_capture_run<'a>(
    manifest: &AudioCaptureManifest,
    details: &'a ProcessingJobDetails,
) -> Option<&'a ProcessingRun> {
    if details.job.id.to_string() != manifest.job_id
        || details.job.job_type != ProcessingJobType::AudioCapture
        || details.job.target.target_type() != "session"
        || details.job.target.target_id() != manifest.session_id
    {
        return None;
    }
    details.runs.iter().find(|run| {
        run.id.to_string() == manifest.run_id
            && run.job_id == details.job.id
            && run.engine == "cpal"
            && run.input_manifest_path == manifest.manifest_path
    })
}

fn safe_regular_file_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file() && !metadata.file_type().is_symlink())
}

fn capture_process_is_running_nemo(process_id: u32) -> bool {
    if process_id == 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        let command_path = format!("/proc/{process_id}/cmdline");
        let Ok(command_line) = fs::read(command_path) else {
            return false;
        };
        let executable = command_line.split(|byte| *byte == 0).next().unwrap_or_default();
        let executable = String::from_utf8_lossy(executable);
        Path::new(executable.as_ref())
            .file_name()
            .is_some_and(|name| name.to_string_lossy() == "nemo")
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        // `kill -0` vérifie l'existence du PID sans envoyer de signal.
        Command::new("/bin/kill")
            .arg("-0")
            .arg(process_id.to_string())
            .status()
            .is_ok_and(|status| status.success())
    }
    #[cfg(windows)]
    {
        let filter = format!("PID eq {process_id}");
        let Ok(output) = Command::new("tasklist")
            .args(["/FI", filter.as_str(), "/FO", "CSV", "/NH"])
            .output()
        else {
            // En cas d'impossibilité de vérifier, bloquer par prudence la récupération.
            return true;
        };
        let expected_pid = process_id.to_string();
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|line| line.split(',').any(|field| field.trim().trim_matches('"') == expected_pid))
    }
    #[cfg(not(any(unix, windows)))]
    {
        // Ne jamais récupérer un fichier tant que la vivacité du créateur est inconnue.
        true
    }
}

/// Lit le dernier checkpoint durable d'un WAV PCM16. Un partiel peut contenir
/// une queue non checkpointée après la longueur annoncée dans son en-tête.
fn inspect_recovery_pcm16_wav(path: &Path, allow_uncheckpointed_tail: bool) -> Result<RecoveryWavInfo, AppError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| CoreError::External {
        component: "audio-capture-recovery", operation: "inspect_wav_metadata", message: error.to_string(),
    })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(CoreError::Conflict("l'artefact de capture n'est pas un fichier régulier".to_owned()).into());
    }
    let mut file = fs::File::open(path).map_err(|error| CoreError::External {
        component: "audio-capture-recovery", operation: "open_wav", message: error.to_string(),
    })?;
    let mut header = [0_u8; 44];
    file.read_exact(&mut header).map_err(|error| CoreError::Conflict(format!("en-tête WAV incomplet : {error}")))?;
    let file_size = metadata.len();
    let channels = u16::from_le_bytes([header[22], header[23]]);
    let sample_rate_hz = u32::from_le_bytes([header[24], header[25], header[26], header[27]]);
    let block_align = u16::from_le_bytes([header[32], header[33]]);
    let data_size = u32::from_le_bytes([header[40], header[41], header[42], header[43]]);
    let checkpoint_size = 44_u64.saturating_add(u64::from(data_size));
    let expected_block_align = channels.saturating_mul(2);
    let header_valid = &header[0..4] == b"RIFF"
        && &header[8..12] == b"WAVE"
        && &header[12..16] == b"fmt "
        && u32::from_le_bytes([header[16], header[17], header[18], header[19]]) == 16
        && u16::from_le_bytes([header[20], header[21]]) == 1
        && channels > 0
        && channels <= 64
        && sample_rate_hz > 0
        && u32::from_le_bytes([header[28], header[29], header[30], header[31]])
            == sample_rate_hz.saturating_mul(u32::from(channels)).saturating_mul(2)
        && block_align == expected_block_align
        && u16::from_le_bytes([header[34], header[35]]) == 16
        && &header[36..40] == b"data"
        && u64::from(u32::from_le_bytes([header[4], header[5], header[6], header[7]])) + 8
            == checkpoint_size
        && data_size > 0
        && data_size % u32::from(expected_block_align) == 0
        && file_size >= checkpoint_size
        && (allow_uncheckpointed_tail || file_size == checkpoint_size);
    if !header_valid {
        return Err(CoreError::Conflict("le WAV n'est pas un PCM16 cohérent au dernier checkpoint".to_owned()).into());
    }
    let frames = u64::from(data_size) / u64::from(expected_block_align);
    Ok(RecoveryWavInfo { sample_rate_hz, channels, frames, checkpoint_size })
}

fn validate_pcm_capture_wav(path: &Path, result: &AudioCaptureResult) -> Result<(), AppError> {
    let mut file = fs::File::open(path).map_err(|error| CoreError::External {
        component: "audio-capture",
        operation: "open_finalized_wav",
        message: error.to_string(),
    })?;
    let mut header = [0_u8; 44];
    file.read_exact(&mut header).map_err(|error| {
        CoreError::Conflict(format!("en-tête WAV de capture incomplet : {error}"))
    })?;
    let file_size = file.metadata().map_err(|error| CoreError::External {
        component: "audio-capture",
        operation: "inspect_finalized_wav",
        message: error.to_string(),
    })?.len();
    let data_size = u32::from_le_bytes([header[40], header[41], header[42], header[43]]);
    let expected_data_size = result
        .frames_written
        .checked_mul(u64::from(result.channels))
        .and_then(|samples| samples.checked_mul(2))
        .ok_or_else(|| CoreError::Conflict("taille WAV de capture hors limites".to_owned()))?;
    let is_pcm16_wav = &header[0..4] == b"RIFF"
        && &header[8..12] == b"WAVE"
        && &header[12..16] == b"fmt "
        && u32::from_le_bytes([header[16], header[17], header[18], header[19]]) == 16
        && u16::from_le_bytes([header[20], header[21]]) == 1
        && u16::from_le_bytes([header[22], header[23]]) == result.channels
        && u32::from_le_bytes([header[24], header[25], header[26], header[27]])
            == result.sample_rate_hz
        && u16::from_le_bytes([header[34], header[35]]) == 16
        && &header[36..40] == b"data";
    let sizes_match = u64::from(data_size) == expected_data_size
        && file_size == 44_u64.saturating_add(u64::from(data_size))
        && u64::from(u32::from_le_bytes([header[4], header[5], header[6], header[7]]))
            == file_size.saturating_sub(8);
    if !is_pcm16_wav || !sizes_match || result.channels == 0 || result.sample_rate_hz == 0 {
        return Err(CoreError::Conflict(
            "le WAV finalisé ne correspond pas au contrat PCM16 ou au nombre de frames déclaré".to_owned(),
        )
        .into());
    }
    Ok(())
}

fn take_one<T>(mut values: Vec<T>, reference: &str, entity: &'static str) -> Result<T, CoreError> {
    if values.len() != 1 {
        return Err(CoreError::NotFound { entity, reference: reference.to_owned() });
    }
    values.pop().ok_or_else(|| CoreError::NotFound { entity, reference: reference.to_owned() })
}
fn id_matches(full_id: &str, query: &str) -> bool {
    let normalized_id = full_id.to_ascii_lowercase().replace('-', "");
    let normalized_query = query.to_ascii_lowercase().replace('-', "");
    if normalized_query.is_empty()
        || !normalized_query.is_ascii()
        || normalized_query.len() > normalized_id.len()
    {
        return false;
    }

    // Les références affichées sont formées des 4 premiers et 12 derniers
    // caractères de l'UUID. On accepte aussi leurs préfixes partiels.
    if normalized_query.len() <= 4 {
        return normalized_id.starts_with(&normalized_query);
    }
    if normalized_query.len() <= 8 {
        // Compatibilité avec les anciennes références (8 premiers caractères).
        return normalized_id.starts_with(&normalized_query)
            || (normalized_id.starts_with(&normalized_query[..4])
                && normalized_id[20..].starts_with(&normalized_query[4..]));
    }
    if normalized_query.len() <= 16 {
        return normalized_id.starts_with(&normalized_query[..4])
            && normalized_id[20..].starts_with(&normalized_query[4..]);
    }

    // Compatibilité avec les UUID complets et leurs préfixes.
    normalized_id.starts_with(&normalized_query)
}
fn ingest_outcome(registration: MaterialRegistration) -> IngestOutcome {
    IngestOutcome {
        material: registration.material,
        created: registration.created,
        session_linked: registration.session_linked,
    }
}

fn material_storage_path(
    year_label: &str,
    course_slug: &str,
    course_reference: &str,
    material_id: &str,
    extension: &str,
) -> std::path::PathBuf {
    let year = safe_path_segment(year_label);
    let course = safe_path_segment(course_slug);
    let extension = if extension.bytes().all(|value| value.is_ascii_alphanumeric()) {
        extension
    } else {
        "bin"
    };
    std::path::PathBuf::from("academic-years")
        .join(year)
        .join("courses")
        .join(format!("{}_{}", course_reference, course))
        .join("materials")
        .join(material_id)
        .join(format!("original.{extension}"))
}

fn safe_path_segment(value: &str) -> String {
    let mut output = String::new();
    let mut separator = false;
    for character in value.chars().flat_map(char::to_lowercase) {
        if character.is_ascii_alphanumeric() {
            if separator && !output.is_empty() {
                output.push('-');
            }
            separator = false;
            output.push(character);
        } else if character.is_ascii() {
            separator = true;
        } else {
            // Labels académiques sont des données, pas des chemins ; les
            // caractères Unicode sont séparés plutôt que recopiés dans le chemin.
            separator = true;
        }
    }
    if output.is_empty() { "item".to_owned() } else { output }
}

fn slugify(value: &str) -> String {
    let mut slug = String::new();
    let mut separator_pending = false;

    for character in value.trim().chars().flat_map(char::to_lowercase) {
        let replacement = match character {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => Some("a"),
            'æ' => Some("ae"),
            'ç' | 'ć' | 'č' | 'ĉ' | 'ċ' => Some("c"),
            'ď' | 'đ' | 'ð' => Some("d"),
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => Some("e"),
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => Some("g"),
            'ĥ' | 'ħ' => Some("h"),
            'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => Some("i"),
            'ĵ' => Some("j"),
            'ķ' => Some("k"),
            'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => Some("l"),
            'ñ' | 'ń' | 'ņ' | 'ň' | 'ŋ' => Some("n"),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => Some("o"),
            'œ' => Some("oe"),
            'ŕ' | 'ŗ' | 'ř' => Some("r"),
            'ś' | 'ş' | 'š' | 'ŝ' | 'ș' => Some("s"),
            'ß' => Some("ss"),
            'ţ' | 'ť' | 'ŧ' | 'þ' => Some("t"),
            'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => Some("u"),
            'ŵ' => Some("w"),
            'ý' | 'ÿ' | 'ŷ' => Some("y"),
            'ź' | 'ż' | 'ž' => Some("z"),
            'a'..='z' | '0'..='9' => {
                if separator_pending && !slug.is_empty() {
                    slug.push('-');
                }
                separator_pending = false;
                slug.push(character);
                continue;
            }
            // Les marques combinantes suivent la lettre accentuée et ne
            // doivent ni disparaître en séparateur ni couper le slug.
            '\u{0300}'..='\u{036f}' => continue,
            _ => None,
        };

        if let Some(replacement) = replacement {
            if separator_pending && !slug.is_empty() {
                slug.push('-');
            }
            separator_pending = false;
            slug.push_str(replacement);
        } else if !slug.is_empty() {
            separator_pending = true;
        }
    }

    if slug.is_empty() { "cours".to_owned() } else { slug }
}

fn truncate_failure_message(message: &str) -> String {
    const MAX_CHARS: usize = 1_800;
    if message.chars().count() <= MAX_CHARS {
        return message.to_owned();
    }
    let truncated = message.chars().take(MAX_CHARS).collect::<String>();
    format!("{truncated}… [message tronqué]")
}

fn ok_check(name: &str, detail: impl Into<String>) -> DoctorCheck {
    DoctorCheck { name: name.to_owned(), status: CheckStatus::Ok, detail: detail.into() }
}
fn error_check(name: &str, detail: impl Into<String>) -> DoctorCheck {
    DoctorCheck { name: name.to_owned(), status: CheckStatus::Error, detail: detail.into() }
}
fn version_arguments(name: &str) -> &'static [&'static str] {
    match name {
        // FFmpeg/ffprobe et Poppler utilisent un indicateur court pour leur version.
        "ffmpeg" | "ffprobe" => &["-version"],
        "pdftotext" => &["-v"],
        "whisper-cli" => &["--version"],
        _ => &["--version"],
    }
}

fn check_executable(name: &str) -> DoctorCheck {
    match Command::new(name).args(version_arguments(name)).output() {
        Ok(output) if output.status.success() => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail =
                stdout.lines().next().or_else(|| stderr.lines().next()).unwrap_or("installé");
            ok_check(name, detail.to_owned())
        }
        Ok(_) => DoctorCheck {
            name: name.to_owned(),
            status: CheckStatus::Warning,
            detail: format!(
                "commande présente mais {} a échoué",
                version_arguments(name).join(" ")
            ),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => DoctorCheck {
            name: name.to_owned(),
            status: CheckStatus::OptionalMissing,
            detail: match name {
                "ffmpeg" | "ffprobe" => "requis pour l'inspection et la normalisation audio".to_owned(),
                "whisper-cli" => "requis pour la transcription audio locale".to_owned(),
                "pdftotext" => "requis pour l'extraction PDF native".to_owned(),
                "tesseract" => "requis uniquement pour l'OCR explicite".to_owned(),
                "typst" => "requis uniquement pour l'export PDF".to_owned(),
                _ => "optionnel pour les fonctions actuellement livrées".to_owned(),
            },
        },
        Err(error) => DoctorCheck {
            name: name.to_owned(),
            status: CheckStatus::Warning,
            detail: error.to_string(),
        },
    }
}

fn load_latest_transcription_revision(
    directory: &Path,
) -> nemo_core::CoreResult<Option<StoredTranscriptionRevision>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(CoreError::Persistence(format!(
                "lecture du dossier des révisions impossible : {error}"
            )));
        }
    };
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            CoreError::Persistence(format!("lecture d'une entrée de révision impossible : {error}"))
        })?;
        let file_type = entry.file_type().map_err(|error| {
            CoreError::Persistence(format!("inspection d'une révision impossible : {error}"))
        })?;
        if file_type.is_symlink() {
            return Err(CoreError::Persistence(
                "un lien symbolique inattendu existe dans le dossier des révisions".to_owned(),
            ));
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if file_type.is_file() && name.starts_with("revision-") && name.ends_with(".json") {
            paths.push(entry.path());
        }
    }
    paths.sort(); // Les identifiants UUIDv7 sont ordonnés par instant de création.
    let Some(path) = paths.pop() else {
        return Ok(None);
    };
    let bytes = fs::read(&path).map_err(|error| {
        CoreError::Persistence(format!("lecture de la dernière révision impossible : {error}"))
    })?;
    let revision: StoredTranscriptionRevision = serde_json::from_slice(&bytes).map_err(|error| {
        CoreError::Persistence(format!("JSON de la dernière révision invalide : {error}"))
    })?;
    let expected_name = format!("revision-{}.json", revision.revision_id);
    if path.file_name().and_then(std::ffi::OsStr::to_str) != Some(expected_name.as_str()) {
        return Err(CoreError::Persistence(
            "l'identifiant de la révision ne correspond pas à son nom de fichier".to_owned(),
        ));
    }
    Ok(Some(revision))
}

fn validate_stored_transcription_revision(
    revision: &StoredTranscriptionRevision,
) -> nemo_core::CoreResult<()> {
    if revision.schema_version != 1
        || revision.artifact_kind != "transcription_revision"
        || revision.review_state != "approved"
        || revision.revision_id.is_empty()
        || revision.source_run_id.is_empty()
        || revision.source_transcript_path.is_empty()
        || revision.source_transcript_sha256.len() != 64
        || revision.material_id.is_empty()
    {
        return Err(CoreError::Persistence(
            "métadonnées de la révision de transcription incohérentes".to_owned(),
        ));
    }
    TranscriptionOutput {
        detected_language: revision.detected_language.clone(),
        segments: revision.segments.clone(),
    }
    .validate()
}

fn apply_transcription_segment_edits(
    draft: &TranscriptionEditDraft,
    edits: &[TranscriptionSegmentEdit],
) -> nemo_core::CoreResult<TranscriptionOutput> {
    if edits.len() != draft.segments.len() {
        return Err(CoreError::Conflict(format!(
            "le nombre de segments a changé ({} attendu(s), {} reçu(s))",
            draft.segments.len(),
            edits.len()
        )));
    }
    let mut segments = draft
        .segments
        .iter()
        .map(|item| TranscriptionSegment {
            start_ms: item.start_ms,
            end_ms: item.end_ms,
            text: item.text.clone(),
            speaker_label: item.speaker_label.clone(),
            confidence: item.confidence,
        })
        .collect::<Vec<_>>();
    for (index, (original, edited)) in draft.segments.iter().zip(edits).enumerate() {
        if edited.start_ms != original.start_ms || edited.end_ms != original.end_ms {
            return Err(CoreError::Conflict(format!(
                "les horodatages du segment {} sont protégés et ne peuvent pas être modifiés",
                index + 1
            )));
        }
        if edited.speaker_label != original.speaker_label || edited.confidence != original.confidence {
            return Err(CoreError::Conflict(format!(
                "les métadonnées du segment {} sont protégées et ne peuvent pas être modifiées",
                index + 1
            )));
        }
        if edited.text.trim().is_empty() {
            return Err(CoreError::Conflict(format!(
                "le texte du segment {} ne peut pas être vide",
                index + 1
            )));
        }
        if edited.text.chars().any(|character| character.is_control() && !character.is_whitespace()) {
            return Err(CoreError::Conflict(format!(
                "le texte du segment {} contient un caractère de contrôle interdit",
                index + 1
            )));
        }
        segments[index].text.clone_from(&edited.text);
    }
    let output = TranscriptionOutput {
        detected_language: draft.detected_language.clone(),
        segments,
    };
    output.validate()?;
    Ok(output)
}

#[cfg(test)]
mod transcription_revision_tests {
    use super::{apply_transcription_segment_edits, TranscriptionEditDraft, TranscriptionSegmentEdit};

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
                TranscriptionSegmentEdit { start_ms: 100, end_ms: 900, text: "Bonjour".to_owned(), speaker_label: Some("A".to_owned()), confidence: Some(0.9) },
                TranscriptionSegmentEdit { start_ms: 900, end_ms: 1700, text: "le monde".to_owned(), speaker_label: None, confidence: None },
            ],
        }
    }

    #[test]
    fn edits_change_only_text_and_preserve_segment_timing_and_order() {
        let draft = draft();
        let edits = vec![
            TranscriptionSegmentEdit { start_ms: 100, end_ms: 900, text: "Bonsoir".to_owned(), speaker_label: Some("A".to_owned()), confidence: Some(0.9) },
            TranscriptionSegmentEdit { start_ms: 900, end_ms: 1700, text: "tout le monde".to_owned(), speaker_label: None, confidence: None },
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
            TranscriptionSegmentEdit { start_ms: 101, end_ms: 900, text: "Bonjour".to_owned(), speaker_label: Some("A".to_owned()), confidence: Some(0.9) },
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
            TranscriptionSegmentEdit { start_ms: 100, end_ms: 900, text: "  ".to_owned(), speaker_label: Some("A".to_owned()), confidence: Some(0.9) },
            draft.segments[1].clone(),
        ];
        assert!(apply_transcription_segment_edits(&draft, &edits).is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::NemoApp;
    use chrono::NaiveDate;
    use nemo_core::{
        AudioCaptureEngine, AudioCaptureOptions, AudioCaptureResult, AudioCaptureSession,
        AudioEngine, AudioInputConfiguration, AudioInputDevice, AudioInspection,
        AudioNormalizationOptions, AudioNormalizationResult, AudioStreamInfo,
        AudioToolchainVersion, CoreError, CoreResult, SelectedReference, TranscriptionEngine,
        TranscriptionOptions, TranscriptionOutput, TranscriptionSegment,
    };
    use nemo_vault::Vault;
    use std::{path::Path, sync::Arc};

    #[derive(Debug)]
    struct FakeAudioEngine;

    impl AudioEngine for FakeAudioEngine {
        fn versions(&self) -> CoreResult<AudioToolchainVersion> {
            Ok(AudioToolchainVersion {
                ffmpeg: "ffmpeg test 1.0".to_owned(),
                ffprobe: "ffprobe test 1.0".to_owned(),
            })
        }

        fn inspect(&self, input: &Path) -> CoreResult<AudioInspection> {
            let metadata = std::fs::metadata(input).map_err(|error| {
                CoreError::External {
                    component: "fake-audio",
                    operation: "inspect",
                    message: error.to_string(),
                }
            })?;
            Ok(AudioInspection {
                format_name: "mov,mp4,m4a".to_owned(),
                duration_ms: 12_000,
                size_bytes: metadata.len(),
                audio_streams: vec![AudioStreamInfo {
                    stream_index: 0,
                    codec_name: "aac".to_owned(),
                    sample_rate_hz: 44_100,
                    channels: 2,
                    channel_layout: Some("stereo".to_owned()),
                    sample_format: Some("fltp".to_owned()),
                    bit_rate_bps: Some(128_000),
                }],
            })
        }

        fn normalize(
            &self,
            _input: &Path,
            output: &Path,
            options: AudioNormalizationOptions,
        ) -> CoreResult<AudioNormalizationResult> {
            std::fs::write(output, b"RIFF0000WAVE normalized fixture").map_err(|error| {
                CoreError::External {
                    component: "fake-audio",
                    operation: "normalize",
                    message: error.to_string(),
                }
            })?;
            let output_metadata = std::fs::metadata(output).map_err(|error| {
                CoreError::External {
                    component: "fake-audio",
                    operation: "inspect_output",
                    message: error.to_string(),
                }
            })?;
            Ok(AudioNormalizationResult {
                format_name: "wav".to_owned(),
                duration_ms: 12_000,
                size_bytes: output_metadata.len(),
                codec_name: "pcm_s16le".to_owned(),
                sample_rate_hz: options.sample_rate_hz,
                channels: options.channels,
            })
        }
    }

    #[derive(Debug)]
    struct FakeAudioCaptureEngine;

    struct FakeAudioCaptureSession {
        partial_path: std::path::PathBuf,
        ready_path: std::path::PathBuf,
    }

    impl AudioCaptureSession for FakeAudioCaptureSession {
        fn check_status(&self) -> CoreResult<()> {
            Ok(())
        }

        fn pause(&mut self) -> CoreResult<()> {
            Ok(())
        }

        fn resume(&mut self) -> CoreResult<()> {
            Ok(())
        }

        fn frames_written(&self) -> u64 {
            16
        }

        fn stop(self: Box<Self>) -> CoreResult<AudioCaptureResult> {
            let wav = tiny_test_wav();
            std::fs::write(&self.ready_path, &wav).map_err(|error| CoreError::External {
                component: "fake-audio-capture",
                operation: "write_ready",
                message: error.to_string(),
            })?;
            let _remove_partial_result = std::fs::remove_file(&self.partial_path);
            Ok(AudioCaptureResult {
                output_path: self.ready_path.clone(),
                device_id: Some("fake:microphone-1".to_owned()),
                device_name: "Microphone de test".to_owned(),
                input_sample_format: "F32".to_owned(),
                sample_rate_hz: 16_000,
                channels: 1,
                frames_written: 16,
                duration_ms: 1,
                size_bytes: wav.len() as u64,
            })
        }
    }

    impl AudioCaptureEngine for FakeAudioCaptureEngine {
        fn list_input_devices(&self) -> CoreResult<Vec<AudioInputDevice>> {
            Ok(vec![AudioInputDevice {
                id: Some("fake:microphone-1".to_owned()),
                name: "Microphone de test".to_owned(),
                is_default: true,
                default_config: Some(AudioInputConfiguration {
                    sample_rate_hz: 16_000,
                    channels: 1,
                    sample_format: "F32".to_owned(),
                }),
                configuration_error: None,
            }])
        }

        fn start_capture(
            &self,
            options: AudioCaptureOptions,
        ) -> CoreResult<Box<dyn AudioCaptureSession>> {
            std::fs::write(&options.partial_path, tiny_test_wav()).map_err(|error| {
                CoreError::External {
                    component: "fake-audio-capture",
                    operation: "create_partial",
                    message: error.to_string(),
                }
            })?;
            Ok(Box::new(FakeAudioCaptureSession {
                partial_path: options.partial_path,
                ready_path: options.ready_path,
            }))
        }
    }

    fn tiny_test_wav() -> Vec<u8> {
        let channels = 1_u16;
        let sample_rate = 16_000_u32;
        let samples = [0_i16; 16];
        let data_size = (samples.len() * 2) as u32;
        let mut wav = Vec::with_capacity(44 + data_size as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_size).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&channels.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&(sample_rate * u32::from(channels) * 2).to_le_bytes());
        wav.extend_from_slice(&(channels * 2).to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_size.to_le_bytes());
        for sample in samples {
            wav.extend_from_slice(&sample.to_le_bytes());
        }
        wav
    }

    #[derive(Debug)]
    struct FakeTranscriptionEngine;

    impl TranscriptionEngine for FakeTranscriptionEngine {
        fn version(&self) -> CoreResult<String> {
            Ok("whisper-cli test 1.0".to_owned())
        }

        fn transcribe(
            &self,
            _input_audio: &Path,
            _model_path: &Path,
            output_json: &Path,
            _options: TranscriptionOptions,
        ) -> CoreResult<TranscriptionOutput> {
            std::fs::write(
                output_json,
                br#"{"result":{"language":"fr"},"transcription":[{"timestamps":{"from":"00:00:00.250","to":"00:00:01.750"},"offsets":{"from":250,"to":1750},"text":" La transcription locale fonctionne."}]}"#,
            )
            .map_err(|error| CoreError::External {
                component: "fake-whisper",
                operation: "write_output",
                message: error.to_string(),
            })?;
            Ok(TranscriptionOutput {
                detected_language: Some("fr".to_owned()),
                segments: vec![TranscriptionSegment {
                    start_ms: 250,
                    end_ms: 1_750,
                    text: "La transcription locale fonctionne.".to_owned(),
                    speaker_label: None,
                    confidence: None,
                }],
            })
        }
    }

    #[test]
    fn phase_zero_flow_works_without_ai() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let app = NemoApp::initialize(dir.path().join("vault"), None)?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year("2026-2027")?;
        let course = app.create_course("Apprentissage automatique", None)?;
        let date = NaiveDate::from_ymd_opt(2026, 11, 6).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide")
        })?;
        let session = app.create_session(&course.id.short_ref(), Some(date), None)?;
        assert_eq!(
            app.use_reference(&session.id.short_ref())?,
            SelectedReference::Session(session.id)
        );
        assert_eq!(app.current_context()?.academic_year_id, Some(year.id));
        assert_eq!(app.current_context()?.session_id, Some(session.id));
        assert_eq!(app.list_courses(None)?.len(), 1);
        assert_eq!(app.list_sessions(None)?.len(), 1);
        Ok(())
    }

    #[test]
    fn audio_capture_creates_job_manifest_and_imports_into_explicit_session()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let vault = Vault::initialize(dir.path().join("vault"), super::DEFAULT_TIMEZONE)?;
        let app = NemoApp::from_vault_with_capture_engine(vault, Arc::new(FakeAudioCaptureEngine))?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Capture", None)?;
        let date = NaiveDate::from_ymd_opt(2026, 11, 9).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide")
        })?;
        let session = app.create_session(&course.id.short_ref(), Some(date), None)?;

        let (started, mut capture) = app.begin_audio_capture(
            &session.id.short_ref(),
            "professor_lecture",
            None,
        )?;
        assert_eq!(started.session_reference, session.id.short_ref());
        assert_eq!(started.device.name, "Microphone de test");
        let active_job = app.show_processing_job(&started.job_reference)?;
        assert_eq!(active_job.job.job_type, nemo_domain::ProcessingJobType::AudioCapture);
        assert_eq!(active_job.job.state, nemo_domain::JobState::Running);
        assert_eq!(active_job.job.stage, Some(nemo_domain::ProcessingStage::Capture));

        assert_eq!(app.pause_audio_capture(&mut capture)?, 16);
        assert_eq!(app.resume_audio_capture(&mut capture)?, 16);
        let outcome = app.stop_audio_capture(capture)?;
        assert_eq!(outcome.job.state, nemo_domain::JobState::Succeeded);
        assert_eq!(outcome.run.state, nemo_domain::ProcessingRunState::Succeeded);
        assert_eq!(outcome.run.validation_state, nemo_domain::RunValidationState::Valid);
        assert_eq!(outcome.ingest.material.media_kind, nemo_domain::MediaKind::Audio);
        assert!(outcome.ingest.created);
        assert!(outcome.ingest.session_linked);

        let stored = app.vault().resolve_relative(&outcome.ingest.material.stored_path)?;
        assert!(stored.is_file());
        let manifest_path = app.vault().resolve_relative(&outcome.manifest_path)?;
        let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(&manifest_path)?)?;
        assert_eq!(manifest["state"].as_str(), Some("imported"));
        let expected_material_id = outcome.ingest.material.id.to_string();
        assert_eq!(manifest["material_id"].as_str(), Some(expected_material_id.as_str()));
        let ready_path = app.vault().resolve_relative(
            format!(".nemo/captures/{}/capture.ready.wav", started.capture_id),
        )?;
        assert!(!ready_path.exists(), "le ready de staging est retiré après import vérifié");
        Ok(())
    }

    #[test]
    fn failed_capture_import_keeps_ready_file_for_explicit_recovery()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let vault = Vault::initialize(dir.path().join("vault"), super::DEFAULT_TIMEZONE)?;
        let app = NemoApp::from_vault_with_capture_engine(vault, Arc::new(FakeAudioCaptureEngine))?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Capture", None)?;
        let session = app.create_session(&course.id.short_ref(), None, None)?;
        let (started, capture) = app.begin_audio_capture(
            &session.id.short_ref(),
            "professor_lecture",
            None,
        )?;
        app.archive_course(&course.id.short_ref())?;

        assert!(app.stop_audio_capture(capture).is_err());
        let ready_path = app.vault().resolve_relative(
            format!(".nemo/captures/{}/capture.ready.wav", started.capture_id),
        )?;
        assert!(ready_path.is_file(), "le ready reste disponible si l'import échoue");
        let manifest_path = app.vault().resolve_relative(&started.manifest_path)?;
        let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest_path)?)?;
        assert_eq!(manifest["state"].as_str(), Some("ready"));
        assert_eq!(
            app.show_processing_job(&started.job_reference)?.job.state,
            nemo_domain::JobState::Succeeded,
        );
        Ok(())
    }

    #[test]
    fn orphaned_partial_capture_is_listed_imported_and_keeps_original_run_interrupted()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let vault = Vault::initialize(dir.path().join("vault"), super::DEFAULT_TIMEZONE)?;
        let app = NemoApp::from_vault_with_capture_engine(vault, Arc::new(FakeAudioCaptureEngine))?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Récupération audio", None)?;
        let session = app.create_session(&course.id.short_ref(), None, None)?;
        let (started, capture) = app.begin_audio_capture(
            &session.id.short_ref(),
            "professor_lecture",
            None,
        )?;
        drop(capture);

        let report = app.list_audio_capture_recoveries(Some(&session.id.short_ref()))?;
        assert!(report.issues.is_empty());
        assert_eq!(report.candidates.len(), 1);
        let candidate = &report.candidates[0];
        assert_eq!(candidate.capture_id, started.capture_id);
        assert_eq!(candidate.artifact_kind, "partial");
        assert_eq!(candidate.frames_recoverable, 16);
        assert_eq!(candidate.manifest_state, "interrupted");
        assert!(candidate.recoverable);

        let before_import = app.show_processing_job(&started.job_reference)?;
        assert_eq!(before_import.job.state, nemo_domain::JobState::Interrupted);
        assert_eq!(before_import.runs[0].state, nemo_domain::ProcessingRunState::Interrupted);

        let recovered = app.recover_audio_capture(&started.capture_id)?;
        assert!(recovered.recovered_from_partial);
        assert_eq!(recovered.frames_recovered, 16);
        assert!(recovered.ingest.created);
        assert!(recovered.ingest.session_linked);
        assert!(app.vault().resolve_relative(&recovered.ingest.material.stored_path)?.is_file());

        let after_import = app.show_processing_job(&started.job_reference)?;
        assert_eq!(after_import.job.state, nemo_domain::JobState::Interrupted);
        assert_eq!(after_import.runs[0].state, nemo_domain::ProcessingRunState::Interrupted);
        let ready = app.vault().resolve_relative(
            format!(".nemo/captures/{}/capture.ready.wav", started.capture_id),
        )?;
        let partial = app.vault().resolve_relative(
            format!(".nemo/captures/{}/capture.partial.wav", started.capture_id),
        )?;
        assert!(!ready.exists());
        assert!(!partial.exists());
        let manifest_path = app.vault().resolve_relative(&recovered.manifest_path)?;
        let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest_path)?)?;
        assert_eq!(manifest["state"].as_str(), Some("imported"));
        let expected_material_id = recovered.ingest.material.id.to_string();
        assert_eq!(manifest["material_id"].as_str(), Some(expected_material_id.as_str()));
        Ok(())
    }

    #[test]
    fn orphaned_paused_capture_is_recoverable_without_reopening_its_run()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let vault = Vault::initialize(dir.path().join("vault"), super::DEFAULT_TIMEZONE)?;
        let app = NemoApp::from_vault_with_capture_engine(vault, Arc::new(FakeAudioCaptureEngine))?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Capture en pause", None)?;
        let session = app.create_session(&course.id.short_ref(), None, None)?;
        let (started, mut capture) = app.begin_audio_capture(
            &session.id.short_ref(),
            "professor_lecture",
            None,
        )?;
        app.pause_audio_capture(&mut capture)?;
        drop(capture);

        let report = app.list_audio_capture_recoveries(Some(&session.id.short_ref()))?;
        assert_eq!(report.candidates.len(), 1);
        assert_eq!(report.candidates[0].manifest_state, "interrupted");
        assert!(report.candidates[0].recoverable);
        let before = app.show_processing_job(&started.job_reference)?;
        assert_eq!(before.job.state, nemo_domain::JobState::Interrupted);
        assert_eq!(before.runs[0].state, nemo_domain::ProcessingRunState::Interrupted);

        let recovered = app.recover_audio_capture(&started.capture_id)?;
        assert!(recovered.ingest.session_linked);
        let after = app.show_processing_job(&started.job_reference)?;
        assert_eq!(after.job.state, nemo_domain::JobState::Interrupted);
        assert_eq!(after.runs[0].state, nemo_domain::ProcessingRunState::Interrupted);
        Ok(())
    }

    #[test]
    fn abandoned_importing_capture_returns_to_ready_and_remains_idempotently_recoverable()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let vault = Vault::initialize(dir.path().join("vault"), super::DEFAULT_TIMEZONE)?;
        let app = NemoApp::from_vault_with_capture_engine(vault, Arc::new(FakeAudioCaptureEngine))?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Import interrompu", None)?;
        let session = app.create_session(&course.id.short_ref(), None, None)?;
        let (started, capture) = app.begin_audio_capture(
            &session.id.short_ref(),
            "professor_lecture",
            None,
        )?;
        drop(capture);

        let manifest_path = app.vault().resolve_relative(&started.manifest_path)?;
        let mut manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(&manifest_path)?)?;
        manifest["state"] = serde_json::Value::String("importing".to_owned());
        manifest["process_id"] = serde_json::Value::from(0_u32);
        std::fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest)?)?;

        let report = app.list_audio_capture_recoveries(Some(&session.id.short_ref()))?;
        assert_eq!(report.candidates.len(), 1);
        assert_eq!(report.candidates[0].manifest_state, "ready");
        assert!(report.candidates[0].recoverable);
        assert_eq!(
            app.show_processing_job(&started.job_reference)?.job.state,
            nemo_domain::JobState::Interrupted,
        );

        let recovered = app.recover_audio_capture(&started.capture_id)?;
        assert!(recovered.ingest.session_linked);
        assert!(recovered.recovered_from_partial);
        let second_report = app.list_audio_capture_recoveries(Some(&session.id.short_ref()))?;
        assert!(second_report.candidates.is_empty());
        let material = app.show_material(&recovered.ingest.material.id.short_ref())?;
        assert_eq!(material.sha256, recovered.ingest.material.sha256);
        Ok(())
    }

    #[test]
    fn processing_job_commands_share_the_persisted_lifecycle()
    -> Result<(), Box<dyn std::error::Error>> {
        use nemo_domain::{ProcessingJobType, ProcessingStage, ProcessingTarget, RunMetadata};

        let dir = tempfile::tempdir()?;
        let app = NemoApp::initialize(dir.path().join("vault"), None)?;
        app.create_year("2026-2027", None, None, None)?;
        app.use_year("2026-2027")?;
        let course = app.create_course("Traitements", None)?;
        let date = NaiveDate::from_ymd_opt(2026, 11, 7).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide")
        })?;
        let session = app.create_session(&course.id.short_ref(), Some(date), None)?;
        let job = app.create_processing_job(
            ProcessingTarget::Session(session.id),
            ProcessingJobType::Extraction,
        )?;
        assert_eq!(app.list_processing_jobs(None, 10)?.len(), 1);

        app.start_processing_attempt(
            &job.id.short_ref(),
            RunMetadata::new(
                "pdftotext",
                Some("24.02".to_owned()),
                None,
                serde_json::json!({"layout": true}),
                None,
                "manifests/material.json",
                None,
            )?,
        )?;
        app.update_processing_progress(&job.id.short_ref(), ProcessingStage::Extract, 0.6)?;
        app.fail_processing_job(&job.id.short_ref(), "extract_failed", "erreur de test")?;

        let details = app.show_processing_job(&job.id.short_ref())?;
        assert_eq!(details.job.state, nemo_domain::JobState::Failed);
        assert_eq!(details.runs.len(), 1);
        assert_eq!(details.runs[0].state, nemo_domain::ProcessingRunState::Failed);

        let retried = app.retry_processing_job(&job.id.short_ref())?;
        assert_eq!(retried.state, nemo_domain::JobState::Queued);
        assert_eq!(retried.attempt_count, 1);
        let cancelled = app.cancel_processing_job(&job.id.short_ref())?;
        assert_eq!(cancelled.state, nemo_domain::JobState::Cancelled);
        assert_eq!(app.show_processing_job(&job.id.short_ref())?.runs.len(), 1);
        Ok(())
    }

    #[test]
    fn audio_normalization_is_traced_and_keeps_the_original_immutable()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let vault = Vault::initialize(dir.path().join("vault"), super::DEFAULT_TIMEZONE)?;
        let app = NemoApp::from_vault_with_audio_engine(vault, Arc::new(FakeAudioEngine))?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Audio", None)?;
        let source = dir.path().join("cours.m4a");
        let original = b"\0\0\0\x18ftypM4A \0\0\0\0 original audio bytes";
        std::fs::write(&source, original)?;
        let imported = app.ingest_add(
            &source,
            "professor_lecture",
            Some(&course.id.short_ref()),
            None,
        )?;
        assert_eq!(imported.material.media_kind, nemo_domain::MediaKind::Audio);

        let inspected = app.inspect_audio(&imported.material.id.short_ref())?;
        assert_eq!(inspected.inspection.audio_streams[0].codec_name, "aac");

        let normalized = app.normalize_audio(&imported.material.id.short_ref())?;
        assert_eq!(normalized.job.state, nemo_domain::JobState::Succeeded);
        assert_eq!(normalized.run.state, nemo_domain::ProcessingRunState::Succeeded);
        assert_eq!(normalized.audio.codec_name, "pcm_s16le");
        assert_eq!(normalized.audio.sample_rate_hz, 16_000);
        assert_eq!(normalized.audio.channels, 1);
        assert_eq!(std::fs::read(&source)?, original);
        let stored_original = app.vault().resolve_relative(&imported.material.stored_path)?;
        assert_eq!(std::fs::read(stored_original)?, original);
        let output = app.vault().resolve_relative(&normalized.output_path)?;
        assert!(output.is_file());
        // `resolve_relative` renvoie un chemin absolu. Pour résoudre un second
        // artefact du vault, conserver le chemin relatif de l'API et dériver
        // le manifeste depuis celui-ci plutôt que depuis `output`.
        let output_parent = Path::new(&normalized.output_path).parent().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "output sans parent")
        })?;
        let manifest = output_parent.join("normalization.json");
        let manifest_path = app.vault().resolve_relative(manifest)?;
        assert!(manifest_path.is_file());
        let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest_path)?)?;
        assert_eq!(
            manifest["source_inspection"]["audio_streams"][0]["codec_name"].as_str(),
            Some("aac"),
        );
        assert_eq!(
            manifest["output"]["sha256"].as_str(),
            Some(normalized.output_sha256.as_str()),
        );
        assert_eq!(manifest["output"]["sample_rate_hz"].as_u64(), Some(16_000));
        assert_eq!(app.list_processing_jobs(None, 10)?.len(), 1);
        Ok(())
    }

    #[test]
    fn transcription_is_traced_and_keeps_original_and_normalized_sources()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let vault = Vault::initialize(dir.path().join("vault"), super::DEFAULT_TIMEZONE)?;
        let app = NemoApp::from_vault_with_engines(
            vault,
            Arc::new(FakeAudioEngine),
            Arc::new(FakeTranscriptionEngine),
        )?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Transcription", None)?;
        let source = dir.path().join("cours.m4a");
        let original = b"\0\0\0\x18ftypM4A \0\0\0\0 immutable source";
        std::fs::write(&source, original)?;
        let imported = app.ingest_add(
            &source,
            "professor_lecture",
            Some(&course.id.short_ref()),
            None,
        )?;
        let model = dir.path().join("ggml-test.bin");
        std::fs::write(&model, b"test model bytes")?;

        let mut progress_events = Vec::new();
        let outcome = {
            let mut progress = |event| progress_events.push(event);
            app.transcribe_audio_with_progress(
                &imported.material.id.short_ref(),
                &model,
                TranscriptionOptions::default(),
                &mut progress,
            )?
        };
        assert!(progress_events.iter().any(|event| event.message.contains("Inspection audio")));
        assert!(progress_events.iter().any(|event| event.message.contains("normalisation audio")
            || event.message.contains("Normalisation audio")));
        assert!(progress_events.iter().any(|event| event.message.contains("moteur de transcription")));
        assert_eq!(outcome.job.state, nemo_domain::JobState::Succeeded);
        assert_eq!(outcome.run.state, nemo_domain::ProcessingRunState::Succeeded);
        assert_eq!(outcome.run.engine, "whisper.cpp");
        assert_eq!(outcome.run.model_id.as_deref(), Some("ggml-test.bin"));
        assert_eq!(outcome.model_size_bytes, b"test model bytes".len() as u64);
        assert_eq!(outcome.transcription.detected_language.as_deref(), Some("fr"));
        assert_eq!(outcome.transcription.segments.len(), 1);
        let raw_output_path = app.vault().resolve_relative(&outcome.raw_output_path)?;
        let raw_output: serde_json::Value = serde_json::from_slice(&std::fs::read(&raw_output_path)?)?;
        assert_eq!(raw_output["transcription"][0]["offsets"]["from"].as_u64(), Some(250));
        assert_eq!(raw_output["transcription"][0]["offsets"]["to"].as_u64(), Some(1_750));
        assert_eq!(std::fs::metadata(raw_output_path)?.len(), outcome.raw_output_size_bytes);

        let transcript_absolute = app.vault().resolve_relative(&outcome.transcript_path)?;
        let raw_transcript_before = std::fs::read(&transcript_absolute)?;
        let transcript: serde_json::Value = serde_json::from_slice(&raw_transcript_before)?;
        assert_eq!(transcript["artifact_kind"].as_str(), Some("transcription"));
        assert_eq!(transcript["source"]["original_sha256"].as_str(), Some(imported.material.sha256.as_str()));
        assert_eq!(transcript["engine"]["version"].as_str(), Some("whisper-cli test 1.0"));
        assert_eq!(transcript["model_sha256"].as_str(), Some(outcome.model_sha256.as_str()));
        assert_eq!(transcript["raw_output_sha256"].as_str(), Some(outcome.raw_output_sha256.as_str()));
        assert_eq!(transcript["segments"][0]["start_ms"].as_u64(), Some(250));
        let search_hits = app.find("transcription locale", 10)?;
        assert!(search_hits.iter().any(|hit| {
            hit.target_type == "transcript" && hit.id == outcome.run.id.to_string()
        }));

        // Vérifier le cycle complet des corrections : persistance, rechargement,
        // chaînage, immutabilité du brut et rejet d'un brouillon devenu obsolète.
        let first_draft = app.load_transcription_edit_draft(
            &outcome.job.id.short_ref(),
            &outcome.run.id.short_ref(),
        )?;
        assert_eq!(first_draft.segments.len(), 1);
        let stale_draft = first_draft.clone();
        let mut first_edits = first_draft.segments.clone();
        first_edits[0].text = "La transcription corrigée fonctionne.".to_owned();
        let first_revision = app.save_transcription_revision(&first_draft, first_edits)?;
        assert_eq!(first_revision.review_state, "approved");
        assert_eq!(first_revision.parent_revision_id, None);
        assert_eq!(first_revision.segment_count, 1);
        let first_revision_path = app.vault().resolve_relative(&first_revision.revision_path)?;
        let first_revision_bytes = std::fs::read(&first_revision_path)?;
        let first_revision_json: serde_json::Value = serde_json::from_slice(&first_revision_bytes)?;
        assert_eq!(first_revision_json["artifact_kind"].as_str(), Some("transcription_revision"));
        assert_eq!(first_revision_json["review_state"].as_str(), Some("approved"));
        assert_eq!(first_revision_json["segments"][0]["text"].as_str(), Some("La transcription corrigée fonctionne."));

        let reloaded_draft = app.load_transcription_edit_draft(
            &outcome.job.id.short_ref(),
            &outcome.run.id.short_ref(),
        )?;
        assert_eq!(reloaded_draft.parent_revision_id.as_deref(), Some(first_revision.revision_id.as_str()));
        assert_eq!(reloaded_draft.segments[0].text, "La transcription corrigée fonctionne.");

        let mut second_edits = reloaded_draft.segments.clone();
        second_edits[0].text = "Deuxième version corrigée.".to_owned();
        let second_revision = app.save_transcription_revision(&reloaded_draft, second_edits)?;
        assert_eq!(second_revision.parent_revision_id.as_deref(), Some(first_revision.revision_id.as_str()));
        assert_eq!(second_revision.review_state, "approved");
        assert_eq!(std::fs::read(&first_revision_path)?, first_revision_bytes);

        let stale_result = app.save_transcription_revision(&stale_draft, stale_draft.segments.clone());
        assert!(stale_result.is_err(), "un brouillon basé sur une ancienne révision doit être refusé");
        let latest_draft = app.load_transcription_edit_draft(
            &outcome.job.id.short_ref(),
            &outcome.run.id.short_ref(),
        )?;
        assert_eq!(latest_draft.parent_revision_id.as_deref(), Some(second_revision.revision_id.as_str()));
        assert_eq!(latest_draft.segments[0].text, "Deuxième version corrigée.");

        let raw_transcript_after = std::fs::read(&transcript_absolute)?;
        assert_eq!(raw_transcript_after, raw_transcript_before, "le transcript brut doit rester immuable");
        let corrected_search_hits = app.find("deuxième version corrigée", 10)?;
        assert!(corrected_search_hits.iter().any(|hit| {
            hit.target_type == "transcript" && hit.id == outcome.run.id.to_string()
        }));

        assert_eq!(std::fs::read(&source)?, original);
        assert_eq!(app.list_processing_jobs(None, 10)?.len(), 2);
        Ok(())
    }

    #[test]
    fn audio_commands_reject_non_audio_materials() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let app = NemoApp::initialize(dir.path().join("vault"), None)?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Documents", None)?;
        let source = dir.path().join("notes.txt");
        std::fs::write(&source, "texte de cours")?;
        let imported = app.ingest_add(
            &source,
            "personal_note",
            Some(&course.id.short_ref()),
            None,
        )?;
        assert!(app.inspect_audio(&imported.material.id.short_ref()).is_err());
        assert!(app.normalize_audio(&imported.material.id.short_ref()).is_err());
        assert!(app.list_processing_jobs(None, 10)?.is_empty());
        Ok(())
    }

    #[test]
    fn doctor_uses_supported_version_flags() {
        assert_eq!(super::version_arguments("ffmpeg"), &["-version"]);
        assert_eq!(super::version_arguments("ffprobe"), &["-version"]);
        assert_eq!(super::version_arguments("pdftotext"), &["-v"]);
        assert_eq!(super::version_arguments("whisper-cli"), &["--version"]);
        assert_eq!(super::version_arguments("tesseract"), &["--version"]);
    }

    #[test]
    fn french_course_names_produce_readable_ascii_slugs() {
        assert_eq!(super::slugify("Réseaux & systèmes distribués"), "reseaux-systemes-distribues");
        assert_eq!(super::slugify("Économie, droit & management"), "economie-droit-management");
        assert_eq!(super::slugify("Déjà vu 2026"), "deja-vu-2026");
        assert_eq!(super::slugify("RÉSEAUX"), "reseaux");
    }

    #[test]
    fn short_reference_resolver_accepts_canonical_and_legacy_refs() {
        let id = "01a1b4db-686b-7070-bbb2-b163fd385b85";
        assert!(super::id_matches(id, "01a1b163fd385b85"));
        assert!(super::id_matches(id, "01a1b163"));
        assert!(super::id_matches(id, "01a1b4db"));
        assert!(super::id_matches(id, "01a1b4db686b7070bbb2b163fd385b85"));
        assert!(!super::id_matches(id, "session:01a1b163fd385b85"));
        assert!(!super::id_matches(id, "réseau"));
    }

    #[test]
    fn last_and_indexed_recent_reference_work() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let app = NemoApp::initialize(dir.path().join("vault"), None)?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let first = app.create_course("Analyse", None)?;
        let second = app.create_course("Statistiques", None)?;
        assert_ne!(first.id.short_ref(), second.id.short_ref());
        app.use_reference(&first.id.short_ref())?;
        app.use_reference(&second.id.short_ref())?;
        assert_eq!(app.use_reference("last")?, SelectedReference::Course(second.id));
        assert_eq!(app.use_reference("@2")?, SelectedReference::Course(first.id));
        Ok(())
    }

    #[test]
    fn ingest_is_signature_based_deduplicated_and_keeps_original_unchanged()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::fs;
        let dir = tempfile::tempdir()?;
        let vault_path = dir.path().join("vault");
        let app = NemoApp::initialize(&vault_path, None)?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Réseaux & systèmes", None)?;
        let session_a = app.create_session(&course.id.short_ref(), None, None)?;
        let session_b = app.create_session(&course.id.short_ref(), None, None)?;
        let source = dir.path().join("support.dat");
        let original = b"%PDF-1.7\nNemo phase 1 fixture";
        fs::write(&source, original)?;

        let first = app.ingest_add(
            &source,
            "professor_material",
            Some(&course.id.short_ref()),
            Some(&session_a.id.short_ref()),
        )?;
        assert!(first.created);
        assert!(first.session_linked);
        assert_eq!(first.material.media_kind, nemo_domain::MediaKind::Pdf);
        assert_eq!(fs::read(&source)?, original);
        let stored = app.vault().resolve_relative(&first.material.stored_path)?;
        assert_eq!(fs::read(stored)?, original);
        let manifest_path = std::path::Path::new(&first.material.stored_path)
            .parent()
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "chemin sans parent")
            })?
            .join("metadata.json");
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(app.vault().resolve_relative(&manifest_path)?)?)?;
        assert_eq!(manifest["schema_version"].as_i64(), Some(1));
        assert_eq!(manifest["sha256"].as_str(), Some(first.material.sha256.as_str()));
        let extracted_path = manifest_path
            .parent()
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "manifest sans parent")
            })?
            .join("extracted");
        assert!(app.vault().resolve_relative(extracted_path)?.is_dir());

        let second = app.ingest_add(
            &source,
            "professor_material",
            Some(&course.id.short_ref()),
            Some(&session_b.id.short_ref()),
        )?;
        assert!(!second.created);
        assert!(second.session_linked);
        assert_eq!(first.material.id, second.material.id);
        assert_eq!(app.list_materials(None, Some(&session_a.id.short_ref()))?.len(), 1);
        assert_eq!(app.list_materials(None, Some(&session_b.id.short_ref()))?.len(), 1);
        assert_eq!(app.list_materials(Some(&course.id.short_ref()), None)?.len(), 1);
        Ok(())
    }

    #[test]
    fn imported_text_is_findable_without_network_or_ai() -> Result<(), Box<dyn std::error::Error>> {
        use std::fs;
        let dir = tempfile::tempdir()?;
        let app = NemoApp::initialize(dir.path().join("vault"), None)?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Apprentissage automatique", None)?;
        let source = dir.path().join("notes.txt");
        fs::write(&source, "La régularisation L2 réduit le surapprentissage.")?;
        app.ingest_add(&source, "personal_note", Some(&course.id.short_ref()), None)?;

        let hits = app.find("regularisation surapprentissage", 10)?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].target_type, "material");
        assert_eq!(hits[0].title, "notes.txt");
        assert!(
            hits[0].snippet.contains("[régularisation]")
                || hits[0].snippet.contains("[régularisation")
        );
        Ok(())
    }

    #[test]
    fn ingest_rejects_cross_course_session_links() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let app = NemoApp::initialize(dir.path().join("vault"), None)?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course_a = app.create_course("Analyse", None)?;
        let course_b = app.create_course("Statistiques", None)?;
        let session_b = app.create_session(&course_b.id.short_ref(), None, None)?;
        let source = dir.path().join("notes.txt");
        std::fs::write(&source, "Quelques notes de cours\n")?;
        assert!(
            app.ingest_add(
                &source,
                "personal_note",
                Some(&course_a.id.short_ref()),
                Some(&session_b.id.short_ref())
            )
            .is_err()
        );
        Ok(())
    }
}
