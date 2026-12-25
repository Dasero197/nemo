//! Résultats et manifestes des captures et traitements audio.

use super::*;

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
    pub(super) session: Option<Box<dyn AudioCaptureSession>>,
    pub(super) manifest: AudioCaptureManifest,
    /// Signale à `nemo-shutdown` qu'une capture tourne : un arrêt demandé laisse
    /// l'appelant finaliser le WAV au lieu de couper le processus.
    pub(super) _activity: nemo_shutdown::Activity,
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
    /// Vrai tant que le processus Nemo qui a créé la capture tourne encore.
    pub creator_alive: bool,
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
pub(super) struct AudioCaptureManifest {
    pub(super) schema_version: u32,
    pub(super) artifact_kind: String,
    pub(super) capture_id: String,
    pub(super) state: String,
    pub(super) session_id: String,
    pub(super) session_title: String,
    pub(super) course_id: String,
    pub(super) source_kind: String,
    /// La ressource à importer après la capture doit rester confidentielle, même en reprise.
    #[serde(default)]
    pub(super) sensitive: bool,
    pub(super) started_at: String,
    pub(super) updated_at: String,
    pub(super) process_id: u32,
    pub(super) job_id: String,
    pub(super) run_id: String,
    pub(super) device_id: Option<String>,
    pub(super) device_name: String,
    pub(super) sample_rate_hz: u32,
    pub(super) channels: u16,
    pub(super) input_sample_format: String,
    /// Preambule de bruit conservé dans le fichier ; None si absent.
    #[serde(default)]
    pub(super) noise_sample_duration_ms: Option<u64>,
    /// Vrai uniquement après enregistrement complet du préambule demandé.
    #[serde(default)]
    pub(super) noise_sample_completed: bool,
    pub(super) partial_path: String,
    pub(super) ready_path: String,
    pub(super) manifest_path: String,
    pub(super) frames_written: u64,
    pub(super) duration_ms: Option<u64>,
    pub(super) size_bytes: Option<u64>,
    pub(super) sha256: Option<String>,
    pub(super) material_id: Option<String>,
    pub(super) material_path: Option<String>,
    pub(super) failure: Option<String>,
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

#[derive(Debug, Clone, Copy)]
pub(super) struct RecoveryWavInfo {
    pub(super) sample_rate_hz: u32,
    pub(super) channels: u16,
    pub(super) frames: u64,
    pub(super) checkpoint_size: u64,
}
