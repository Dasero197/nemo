//! Entrées des cas d'usage audio et des corrections de transcription.

use serde::{Deserialize, Serialize};

/// Entrée de liste des ressources audio avec filtres académiques optionnels.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListAudioResourcesInput {
    pub session_reference: Option<String>,
    pub course_reference: Option<String>,
    pub year_reference: Option<String>,
}

/// Entrée vide de découverte des périphériques audio d'entrée.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListAudioInputDevicesInput {}

/// Entrée de découverte des captures nécessitant une récupération.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListAudioCaptureRecoveriesInput {
    pub session_reference: Option<String>,
}

/// Entrée d'inspection technique d'une ressource audio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InspectAudioInput {
    pub material_reference: String,
}

/// Entrée de normalisation audio non destructive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NormalizeAudioInput {
    pub material_reference: String,
    pub options: nemo_core::AudioNormalizationOptions,
}

/// Entrée de transcription ASR. Le plan complet est résolu avant toute normalisation audio.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscribeAudioInput {
    pub material_reference: String,
    /// Snapshot prévalidé du moteur, du modèle et du profil technique retenus.
    pub preflight: crate::AsrPreflight,
    pub options: nemo_core::TranscriptionOptions,
    /// Run FFmpeg préparé et validé avant l'inférence, si la CLI a proposé un aperçu.
    #[serde(default)]
    pub normalization_run_reference: Option<String>,
    /// Consentement ponctuel à l'envoi d'un document confidentiel au moteur distant.
    #[serde(default)]
    pub allow_sensitive_remote: bool,
}

/// Entrée de récupération locale d'un JSON Whisper brut depuis un job échoué.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoverTranscriptionInput {
    pub job_reference: String,
}

/// Entrée de suppression explicite d'une capture audio en staging.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscardAudioCaptureInput {
    pub capture_id: String,
}

/// Entrée d'import d'une capture audio récupérable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoverAudioCaptureInput {
    pub capture_id: String,
}

/// Entrée de résolution d'une transcription source associée à une ressource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolveTranscriptionForMaterialInput {
    pub material_reference: String,
}

/// Entrée de chargement d'un brouillon de correction de transcription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoadTranscriptionEditDraftInput {
    pub job_reference: String,
    pub run_reference: String,
}

/// Entrée de sauvegarde d'une révision humaine immuable de transcription.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveTranscriptionRevisionInput {
    pub draft: crate::TranscriptionEditDraft,
    pub edits: Vec<crate::TranscriptionSegmentEdit>,
    /// L'utilisateur a confirmé que les segments retirés en attente de
    /// décision restent hors de la révision.
    #[serde(default)]
    pub leave_pending_removals_out: bool,
}

/// Entrée de réconciliation d'un document de quarantaine de transcription édité.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReconcileTranscriptionQuarantineInput {
    pub draft: crate::TranscriptionEditDraft,
    pub main_segments: Vec<crate::TranscriptionSegmentEdit>,
    pub quarantine: serde_json::Value,
}
