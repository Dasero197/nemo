use std::{fmt, str::FromStr};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::text::{non_empty, non_empty_multiline, non_empty_name};
use crate::{DomainError, JobId, MaterialId, RunId, SessionId};

/// Cible métier sur laquelle porte un traitement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "id", rename_all = "snake_case")]
pub enum ProcessingTarget {
    Session(SessionId),
    Material(MaterialId),
}

impl ProcessingTarget {
    /// Type canonique persisté dans `processing_jobs.target_type`.
    #[must_use]
    pub const fn target_type(self) -> &'static str {
        match self {
            Self::Session(_) => "session",
            Self::Material(_) => "material",
        }
    }

    /// Identifiant canonique persisté dans `processing_jobs.target_id`.
    #[must_use]
    pub fn target_id(self) -> String {
        match self {
            Self::Session(id) => id.to_string(),
            Self::Material(id) => id.to_string(),
        }
    }

    /// Reconstruit une cible depuis les deux colonnes canoniques de SQLite.
    pub fn from_parts(target_type: &str, target_id: &str) -> Result<Self, DomainError> {
        match target_type {
            "session" => Ok(Self::Session(target_id.parse()?)),
            "material" | "resource" => Ok(Self::Material(target_id.parse()?)),
            _ => Err(DomainError::invalid_field("processing_job.target_type", target_type)),
        }
    }
}

/// Famille de traitement demandée par l'application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessingJobType {
    AudioCapture,
    Transcription,
    Extraction,
    Digest,
    Denoising,
    Pipeline,
    Export,
}

impl ProcessingJobType {
    /// Valeur stable utilisée dans SQLite et les journaux.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AudioCapture => "audio_capture",
            Self::Transcription => "transcription",
            Self::Extraction => "extraction",
            Self::Digest => "digest",
            Self::Denoising => "denoising",
            Self::Pipeline => "pipeline",
            Self::Export => "export",
        }
    }

    /// Libellé français du type de traitement.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::AudioCapture => "capture audio",
            Self::Transcription => "transcription",
            Self::Extraction => "extraction",
            Self::Digest => "digest",
            Self::Denoising => "débruitage",
            Self::Pipeline => "chaîne de traitement",
            Self::Export => "export",
        }
    }
}

impl fmt::Display for ProcessingJobType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for ProcessingJobType {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "audio_capture" => Ok(Self::AudioCapture),
            "transcription" => Ok(Self::Transcription),
            "extraction" => Ok(Self::Extraction),
            "digest" => Ok(Self::Digest),
            "denoising" => Ok(Self::Denoising),
            "pipeline" => Ok(Self::Pipeline),
            "export" => Ok(Self::Export),
            _ => Err(DomainError::invalid_field("processing_job.job_type", value)),
        }
    }
}

/// Étape courante d'un pipeline de traitement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessingStage {
    Capture,
    Inspect,
    Normalize,
    Denoise,
    Vad,
    Transcribe,
    Extract,
    Prepare,
    Generate,
    Validate,
    Review,
    Export,
}

impl ProcessingStage {
    /// Valeur stable utilisée dans SQLite.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Capture => "capture",
            Self::Inspect => "inspect",
            Self::Normalize => "normalize",
            Self::Denoise => "denoise",
            Self::Vad => "vad",
            Self::Transcribe => "transcribe",
            Self::Extract => "extract",
            Self::Prepare => "prepare",
            Self::Generate => "generate",
            Self::Validate => "validate",
            Self::Review => "review",
            Self::Export => "export",
        }
    }

    /// Libellé français de l'étape.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Capture => "capture",
            Self::Inspect => "inspection",
            Self::Normalize => "normalisation",
            Self::Denoise => "débruitage",
            Self::Vad => "détection de la parole",
            Self::Transcribe => "transcription",
            Self::Extract => "extraction",
            Self::Prepare => "préparation",
            Self::Generate => "génération",
            Self::Validate => "validation",
            Self::Review => "revue",
            Self::Export => "export",
        }
    }
}

impl fmt::Display for ProcessingStage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for ProcessingStage {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "capture" => Ok(Self::Capture),
            "inspect" => Ok(Self::Inspect),
            "normalize" => Ok(Self::Normalize),
            "denoise" => Ok(Self::Denoise),
            "vad" => Ok(Self::Vad),
            "transcribe" => Ok(Self::Transcribe),
            "extract" => Ok(Self::Extract),
            "prepare" => Ok(Self::Prepare),
            "generate" => Ok(Self::Generate),
            "validate" => Ok(Self::Validate),
            "review" => Ok(Self::Review),
            "export" => Ok(Self::Export),
            _ => Err(DomainError::invalid_field("processing_job.stage", value)),
        }
    }
}

/// État d'une tentative, y compris un historique dont l'issue est inconnue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessingRunState {
    /// État des runs préexistants dont l'ancien schéma n'enregistrait pas l'issue.
    Unknown,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
}

impl ProcessingRunState {
    /// Valeur stable utilisée dans SQLite.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }
}

impl fmt::Display for ProcessingRunState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for ProcessingRunState {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "unknown" => Ok(Self::Unknown),
            "running" => Ok(Self::Running),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            "interrupted" => Ok(Self::Interrupted),
            _ => Err(DomainError::invalid_field("processing_run.state", value)),
        }
    }
}

/// État de validation d'une sortie produite par un run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunValidationState {
    Pending,
    Valid,
    Invalid,
    NotRequired,
}

impl RunValidationState {
    /// Valeur stable utilisée dans SQLite.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Valid => "valid",
            Self::Invalid => "invalid",
            Self::NotRequired => "not_required",
        }
    }
}

impl fmt::Display for RunValidationState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for RunValidationState {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "pending" => Ok(Self::Pending),
            "valid" => Ok(Self::Valid),
            "invalid" => Ok(Self::Invalid),
            "not_required" => Ok(Self::NotRequired),
            _ => Err(DomainError::invalid_field("processing_run.validation_state", value)),
        }
    }
}

/// Erreur d'exécution normalisée, indépendante du moteur externe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessingFailure {
    pub code: String,
    pub message: String,
}

impl ProcessingFailure {
    /// Construit une erreur persistable sans détails techniques vides ou démesurés.
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Result<Self, DomainError> {
        Ok(Self {
            code: non_empty("processing_failure.code", code.into(), 64)?,
            message: non_empty_multiline(
                "processing_failure.message",
                sanitize_system_message(&message.into()),
                2048,
            )?,
        })
    }
}

/// Paramètres reproductibles d'une tentative ; aucun type de moteur externe n'est exposé.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunMetadata {
    pub engine: String,
    pub engine_version: Option<String>,
    pub model_id: Option<String>,
    pub options: Value,
    pub prompt_version: Option<String>,
    pub input_manifest_path: String,
    pub schema_version: Option<String>,
}

impl RunMetadata {
    /// Construit les métadonnées indépendantes du fournisseur ou du moteur choisi.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        engine: impl Into<String>,
        engine_version: Option<String>,
        model_id: Option<String>,
        options: Value,
        prompt_version: Option<String>,
        input_manifest_path: impl Into<String>,
        schema_version: Option<String>,
    ) -> Result<Self, DomainError> {
        if !options.is_object() {
            return Err(DomainError::invalid_field(
                "processing_run.options",
                "un objet JSON est attendu",
            ));
        }
        Ok(Self {
            engine: non_empty("processing_run.engine", engine.into(), 128)?,
            engine_version: optional_non_empty(
                "processing_run.engine_version",
                engine_version,
                128,
            )?,
            model_id: optional_non_empty("processing_run.model_id", model_id, 256)?,
            options,
            prompt_version: optional_non_empty(
                "processing_run.prompt_version",
                prompt_version,
                128,
            )?,
            input_manifest_path: non_empty_name(
                "processing_run.input_manifest_path",
                input_manifest_path.into(),
                2048,
            )?,
            schema_version: optional_non_empty(
                "processing_run.schema_version",
                schema_version,
                128,
            )?,
        })
    }
}

/// Exécution immuable d'un traitement, à raison d'un run par tentative.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProcessingRun {
    pub id: RunId,
    pub job_id: JobId,
    pub attempt_number: u32,
    pub engine: String,
    pub engine_version: Option<String>,
    pub model_id: Option<String>,
    pub options: Value,
    pub prompt_version: Option<String>,
    pub input_manifest_path: String,
    /// Empreinte persistée du manifeste d'entrée au moment de la réussite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_manifest_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_manifest_size_bytes: Option<u64>,
    pub output_path: Option<String>,
    /// Empreinte persistée de la sortie au moment de la réussite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_size_bytes: Option<u64>,
    pub schema_version: Option<String>,
    pub validation_state: RunValidationState,
    pub state: ProcessingRunState,
    pub failure: Option<ProcessingFailure>,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

impl ProcessingRun {
    fn new(job_id: JobId, attempt_number: u32, metadata: RunMetadata) -> Self {
        Self {
            id: RunId::new(),
            job_id,
            attempt_number,
            engine: metadata.engine,
            engine_version: metadata.engine_version,
            model_id: metadata.model_id,
            options: metadata.options,
            prompt_version: metadata.prompt_version,
            input_manifest_path: metadata.input_manifest_path,
            input_manifest_sha256: None,
            input_manifest_size_bytes: None,
            output_path: None,
            output_sha256: None,
            output_size_bytes: None,
            schema_version: metadata.schema_version,
            validation_state: RunValidationState::Pending,
            state: ProcessingRunState::Running,
            failure: None,
            created_at: Utc::now(),
            finished_at: None,
        }
    }

    /// Finalise le run après une sortie complète.
    pub fn mark_succeeded(
        &mut self,
        output_path: Option<String>,
        validation_state: RunValidationState,
    ) -> Result<(), DomainError> {
        self.ensure_running(ProcessingRunState::Succeeded)?;
        if matches!(validation_state, RunValidationState::Pending | RunValidationState::Invalid) {
            return Err(DomainError::invalid_field(
                "processing_run.validation_state",
                "un run réussi doit être validé ou explicitement exempté de validation",
            ));
        }
        self.output_path = output_path
            .map(|path| non_empty_name("processing_run.output_path", path, 2048))
            .transpose()?;
        self.validation_state = validation_state;
        self.state = ProcessingRunState::Succeeded;
        self.finished_at = Some(Utc::now());
        self.failure = None;
        Ok(())
    }

    /// Finalise le run en échec sans effacer ses métadonnées d'entrée.
    pub fn mark_failed(&mut self, failure: ProcessingFailure) -> Result<(), DomainError> {
        self.ensure_running(ProcessingRunState::Failed)?;
        self.state = ProcessingRunState::Failed;
        self.finished_at = Some(Utc::now());
        self.failure = Some(failure);
        Ok(())
    }

    /// Finalise le run après une annulation explicite.
    pub fn mark_cancelled(&mut self) -> Result<(), DomainError> {
        self.ensure_running(ProcessingRunState::Cancelled)?;
        self.state = ProcessingRunState::Cancelled;
        self.finished_at = Some(Utc::now());
        Ok(())
    }

    /// Finalise le run après une interruption non planifiée.
    pub fn mark_interrupted(
        &mut self,
        failure: Option<ProcessingFailure>,
    ) -> Result<(), DomainError> {
        self.ensure_running(ProcessingRunState::Interrupted)?;
        self.state = ProcessingRunState::Interrupted;
        self.finished_at = Some(Utc::now());
        self.failure = failure;
        Ok(())
    }

    fn ensure_running(&self, next: ProcessingRunState) -> Result<(), DomainError> {
        if self.state != ProcessingRunState::Running {
            return Err(DomainError::InvalidTransition {
                entity: "processing_run",
                from: self.state.to_string(),
                to: next.to_string(),
            });
        }
        Ok(())
    }
}

/// État complet d'un traitement, indépendant du statut résumé de sa séance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProcessingJob {
    pub id: JobId,
    pub target: ProcessingTarget,
    pub job_type: ProcessingJobType,
    pub state: crate::JobState,
    pub progress: f64,
    pub stage: Option<ProcessingStage>,
    pub attempt_count: u32,
    pub max_attempts: u32,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub failure: Option<ProcessingFailure>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl ProcessingJob {
    /// Crée un job avec une limite de tentatives explicite.
    pub fn with_max_attempts(
        target: ProcessingTarget,
        job_type: ProcessingJobType,
        max_attempts: u32,
    ) -> Result<Self, DomainError> {
        if max_attempts == 0 {
            return Err(DomainError::invalid_field(
                "processing_job.max_attempts",
                "doit être supérieur à zéro",
            ));
        }
        let now = Utc::now();
        Ok(Self {
            id: JobId::new(),
            target,
            job_type,
            state: crate::JobState::Queued,
            progress: 0.0,
            stage: None,
            attempt_count: 0,
            max_attempts,
            started_at: None,
            finished_at: None,
            failure: None,
            created_at: now,
            updated_at: now,
        })
    }

    /// Démarre une tentative et retourne son run immuable.
    pub fn start_attempt(&mut self, metadata: RunMetadata) -> Result<ProcessingRun, DomainError> {
        if self.state != crate::JobState::Queued {
            return Err(DomainError::InvalidTransition {
                entity: "processing_job",
                from: self.state.to_string(),
                to: crate::JobState::Running.to_string(),
            });
        }
        if self.attempt_count >= self.max_attempts {
            return Err(DomainError::AttemptsExhausted {
                attempts: self.attempt_count,
                maximum: self.max_attempts,
            });
        }
        let attempt_number = self.attempt_count + 1;
        let run = ProcessingRun::new(self.id, attempt_number, metadata);
        let now = Utc::now();
        self.state = crate::JobState::Running;
        self.progress = 0.0;
        self.stage = None;
        self.attempt_count = attempt_number;
        self.started_at = Some(now);
        self.finished_at = None;
        self.failure = None;
        self.updated_at = now;
        Ok(run)
    }

    /// Met à jour la progression ; elle ne peut pas régresser dans une tentative.
    pub fn update_progress(
        &mut self,
        stage: ProcessingStage,
        progress: f64,
    ) -> Result<(), DomainError> {
        self.ensure_running(crate::JobState::Running)?;
        if !progress.is_finite() || !(0.0..=1.0).contains(&progress) {
            return Err(DomainError::InvalidProgress(progress));
        }
        if progress < self.progress {
            return Err(DomainError::ProgressRegression {
                previous: self.progress,
                next: progress,
            });
        }
        self.stage = Some(stage);
        self.progress = progress;
        self.updated_at = Utc::now();
        Ok(())
    }

    /// Termine le job avec succès.
    pub fn mark_succeeded(&mut self) -> Result<(), DomainError> {
        self.ensure_running(crate::JobState::Succeeded)?;
        self.state = crate::JobState::Succeeded;
        self.progress = 1.0;
        self.finished_at = Some(Utc::now());
        self.failure = None;
        self.updated_at = Utc::now();
        Ok(())
    }

    /// Termine le job en échec en conservant un code et un message structurés.
    pub fn mark_failed(&mut self, failure: ProcessingFailure) -> Result<(), DomainError> {
        self.ensure_running(crate::JobState::Failed)?;
        self.state = crate::JobState::Failed;
        self.finished_at = Some(Utc::now());
        self.failure = Some(failure);
        self.updated_at = Utc::now();
        Ok(())
    }

    /// Termine le job en interruption non planifiée.
    pub fn mark_interrupted(
        &mut self,
        failure: Option<ProcessingFailure>,
    ) -> Result<(), DomainError> {
        self.ensure_running(crate::JobState::Interrupted)?;
        self.state = crate::JobState::Interrupted;
        self.finished_at = Some(Utc::now());
        self.failure = failure;
        self.updated_at = Utc::now();
        Ok(())
    }

    /// Annule un job en attente ou en cours, ou abandonne un job échoué ou
    /// interrompu : il ne sera plus repris.
    pub fn mark_cancelled(&mut self) -> Result<(), DomainError> {
        if !matches!(
            self.state,
            crate::JobState::Queued
                | crate::JobState::Running
                | crate::JobState::Failed
                | crate::JobState::Interrupted
        ) {
            return Err(DomainError::InvalidTransition {
                entity: "processing_job",
                from: self.state.to_string(),
                to: crate::JobState::Cancelled.to_string(),
            });
        }
        self.state = crate::JobState::Cancelled;
        self.finished_at = Some(Utc::now());
        self.updated_at = Utc::now();
        Ok(())
    }

    /// Remet un job échoué/interrompu en attente, sans effacer les runs précédents.
    pub fn retry(&mut self) -> Result<(), DomainError> {
        if !matches!(self.state, crate::JobState::Failed | crate::JobState::Interrupted) {
            return Err(DomainError::InvalidTransition {
                entity: "processing_job",
                from: self.state.to_string(),
                to: crate::JobState::Queued.to_string(),
            });
        }
        if self.attempt_count >= self.max_attempts {
            return Err(DomainError::AttemptsExhausted {
                attempts: self.attempt_count,
                maximum: self.max_attempts,
            });
        }
        self.state = crate::JobState::Queued;
        self.progress = 0.0;
        self.stage = None;
        self.started_at = None;
        self.finished_at = None;
        self.failure = None;
        self.updated_at = Utc::now();
        Ok(())
    }

    fn ensure_running(&self, next: crate::JobState) -> Result<(), DomainError> {
        if self.state != crate::JobState::Running {
            return Err(DomainError::InvalidTransition {
                entity: "processing_job",
                from: self.state.to_string(),
                to: next.to_string(),
            });
        }
        Ok(())
    }
}

/// Un message d'échec vient d'un outil ou du système, pas de l'utilisateur : ses
/// caractères de contrôle et invisibles sont remplacés plutôt que de faire perdre l'échec.
fn sanitize_system_message(message: &str) -> String {
    message
        .chars()
        .map(|character| {
            if crate::has_disallowed_text_char(&character.to_string(), true) {
                ' '
            } else {
                character
            }
        })
        .collect()
}

fn optional_non_empty(
    field: &'static str,
    value: Option<String>,
    max_chars: usize,
) -> Result<Option<String>, DomainError> {
    value.map(|item| non_empty(field, item, max_chars)).transpose()
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use std::str::FromStr;

    use crate::{
        JobState, MaterialId, ProcessingJob, ProcessingJobType, ProcessingRunState,
        ProcessingStage, ProcessingTarget, RunMetadata, RunValidationState,
    };

    fn metadata() -> Result<RunMetadata, crate::DomainError> {
        RunMetadata::new(
            "whisper-cli",
            Some("1.0".to_owned()),
            Some("small".to_owned()),
            json!({"threads": 4}),
            None,
            "manifests/input.json",
            None,
        )
    }

    #[test]
    fn job_attempt_lifecycle_preserves_runs_and_bounds_retries()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut job = ProcessingJob::with_max_attempts(
            ProcessingTarget::Material(MaterialId::new()),
            ProcessingJobType::Transcription,
            2,
        )?;
        let mut first_run = job.start_attempt(metadata()?)?;
        assert_eq!(job.state, JobState::Running);
        assert_eq!(job.attempt_count, 1);
        assert_eq!(first_run.attempt_number, 1);

        job.update_progress(ProcessingStage::Transcribe, 0.4)?;
        assert!(job.update_progress(ProcessingStage::Transcribe, 0.2).is_err());
        let failure = crate::ProcessingFailure::new("engine_failed", "moteur indisponible")?;
        job.mark_failed(failure.clone())?;
        first_run.mark_failed(failure)?;

        job.retry()?;
        assert_eq!(job.state, JobState::Queued);
        assert_eq!(job.attempt_count, 1);
        assert_eq!(first_run.state, ProcessingRunState::Failed);

        let mut second_run = job.start_attempt(metadata()?)?;
        assert_eq!(second_run.attempt_number, 2);
        job.mark_succeeded()?;
        second_run.mark_succeeded(
            Some("outputs/transcript.json".to_owned()),
            RunValidationState::Valid,
        )?;
        assert_eq!(job.progress, 1.0);
        assert!(job.retry().is_err());
        assert!(job.start_attempt(metadata()?).is_err());
        Ok(())
    }

    #[test]
    fn failed_job_can_be_abandoned_but_not_cancelled_twice()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut job = ProcessingJob::with_max_attempts(
            ProcessingTarget::Material(MaterialId::new()),
            ProcessingJobType::Extraction,
            3,
        )?;
        job.start_attempt(metadata()?)?;
        job.mark_failed(crate::ProcessingFailure::new("engine_failed", "moteur indisponible")?)?;
        assert!(crate::JobState::Failed.can_transition_to(crate::JobState::Cancelled));
        assert!(crate::JobState::Interrupted.can_transition_to(crate::JobState::Cancelled));
        job.mark_cancelled()?;
        assert_eq!(job.state, crate::JobState::Cancelled);
        assert!(job.mark_cancelled().is_err());
        assert!(job.retry().is_err());
        Ok(())
    }

    #[test]
    fn job_rejects_invalid_limits_progress_and_transitions()
    -> Result<(), Box<dyn std::error::Error>> {
        assert!(
            ProcessingJob::with_max_attempts(
                ProcessingTarget::Material(MaterialId::new()),
                ProcessingJobType::Extraction,
                0,
            )
            .is_err()
        );
        let mut job = ProcessingJob::with_max_attempts(
            ProcessingTarget::Material(MaterialId::new()),
            ProcessingJobType::Extraction,
            3,
        )?;
        assert!(job.update_progress(ProcessingStage::Extract, f64::NAN).is_err());
        assert!(job.mark_succeeded().is_err());
        assert!(job.mark_cancelled().is_ok());
        assert!(job.retry().is_err());
        Ok(())
    }

    #[test]
    fn audio_capture_job_and_stage_have_stable_persisted_names()
    -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(ProcessingJobType::AudioCapture.as_str(), "audio_capture");
        assert_eq!(ProcessingJobType::from_str("audio_capture")?, ProcessingJobType::AudioCapture);
        assert_eq!(ProcessingStage::Capture.as_str(), "capture");
        assert_eq!(ProcessingStage::from_str("capture")?, ProcessingStage::Capture);
        Ok(())
    }

    #[test]
    fn run_metadata_requires_object_options_and_manifest() {
        assert!(
            RunMetadata::new("engine", None, None, json!([]), None, "manifest.json", None).is_err()
        );
        assert!(RunMetadata::new(" ", None, None, json!({}), None, "manifest.json", None).is_err());
        assert!(RunMetadata::new("engine", None, None, json!({}), None, " ", None).is_err());
    }

    #[test]
    fn successful_run_requires_a_completed_validation_state()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut job = ProcessingJob::with_max_attempts(
            ProcessingTarget::Material(MaterialId::new()),
            ProcessingJobType::Extraction,
            3,
        )?;
        let mut run = job.start_attempt(metadata()?)?;
        assert!(run.mark_succeeded(None, RunValidationState::Pending).is_err());
        assert_eq!(run.state, ProcessingRunState::Running);
        run.mark_succeeded(None, RunValidationState::NotRequired)?;
        assert_eq!(run.state, ProcessingRunState::Succeeded);
        Ok(())
    }
}
