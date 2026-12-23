//! Résultats, brouillons et préparation de la transcription.

use super::*;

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
    /// Empreinte du modèle local ; absente pour un moteur distant.
    pub model_sha256: Option<String>,
    pub model_size_bytes: Option<u64>,
    /// Profil et modèle du moteur distant ; absent pour un modèle local.
    pub remote_model: Option<nemo_core::RemoteModelIdentity>,
    pub audio_duration_ms: u64,
    pub transcription: TranscriptionOutput,
    /// Corrections déterministes appliquées par la couche applicative Nemo.
    pub automatic_repairs: Vec<TranscriptionAutomaticRepair>,
    /// Bilan du nettoyage automatique ; absent pour un résultat construit
    /// hors d'un run.
    pub cleanup: Option<nemo_core::TranscriptCleanupReport>,
    /// Présent lorsque Nemo a reconstruit un résultat depuis un job ASR en échec.
    pub recovery_report: Option<TranscriptionRecoveryReport>,
}

/// Modèle qu'exige une transcription prévalidée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AsrModelRequirement {
    /// Artefact du catalogue installé localement, avec son empreinte calculée
    /// avant toute normalisation audio.
    Local { path: PathBuf, sha256: String, size_bytes: u64 },
    /// Profil `nemo-ai` du moteur distant.
    Remote { identity: nemo_core::RemoteModelIdentity },
}

/// Configuration ASR résolue et validée avant toute normalisation audio.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AsrPreflight {
    pub(super) preferences: AsrPreferences,
    pub(super) transcribe_set: TranscribeSet,
    pub(super) engine_options: serde_json::Value,
    pub(super) model: AsrModelRequirement,
    pub(super) engine_version: String,
    /// Fichiers que le moteur lit à côté du modèle (VAD de whisper.cpp),
    /// vérifiés au préflight.
    #[serde(default)]
    pub(super) auxiliary_files: Vec<nemo_core::AuxiliaryFile>,
    /// Jeton privé liant le snapshot à l'instance NemoApp qui l'a prévalidé.
    /// Il n'est pas sérialisé : un snapshot recréé depuis du JSON ne peut pas être rejoué.
    #[serde(skip)]
    pub(super) preflight_token: Uuid,
}

impl AsrPreflight {
    /// Préférences moteur effectivement retenues lors de la prévalidation.
    #[must_use]
    pub const fn preferences(&self) -> &AsrPreferences {
        &self.preferences
    }

    /// Profil technique chargé et validé avant toute transformation audio.
    #[must_use]
    pub const fn transcribe_set(&self) -> &TranscribeSet {
        &self.transcribe_set
    }

    /// Modèle local ou distant retenu lors de la prévalidation.
    #[must_use]
    pub const fn model(&self) -> &AsrModelRequirement {
        &self.model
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

/// Transcription déjà produite pour une ressource audio : la plus récente
/// terminée avec succès. Relancer `transcribe` la recalculerait entièrement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExistingTranscription {
    pub job_reference: String,
    pub run_reference: String,
    pub engine: String,
    pub model: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    /// Une révision de cette transcription a été approuvée ; sinon elle attend
    /// sa validation.
    pub approved: bool,
    /// Une révision a été approuvée sur l'un des runs de la ressource, pas
    /// forcément le plus récent : les digests lisent celle-là.
    pub approved_in_any_run: bool,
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
    /// Entrées laissées en attente de décision (v2, `decision: null`).
    pub pending_decision_count: usize,
    /// Entrées encore en quarantaine : à corriger ou en attente de décision.
    pub remaining_count: usize,
    pub automatic_repairs: Vec<TranscriptionAutomaticRepair>,
}

/// Segments retirés automatiquement qui attendent une décision dans la
/// quarantaine d'une transcription.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PendingTranscriptionRemovals {
    pub total: usize,
    /// Nombre par détecteur (`prompt_echo`, `unexpected_script`, `other`).
    pub by_detector: std::collections::BTreeMap<String, usize>,
}

impl PendingTranscriptionRemovals {
    /// « écho du prompt : 2, écriture inattendue : 1 ».
    #[must_use]
    pub fn summary(&self) -> String {
        self.by_detector
            .iter()
            .map(|(detector, count)| {
                let label = match detector.as_str() {
                    "prompt_echo" => "écho du prompt",
                    "unexpected_script" => "écriture inattendue",
                    _ => "autre",
                };
                format!("{label} : {count}")
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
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
pub(super) struct StoredTranscriptionRevision {
    pub(super) schema_version: u32,
    pub(super) artifact_kind: String,
    pub(super) revision_id: String,
    pub(super) created_at: String,
    pub(super) review_state: String,
    pub(super) source_run_id: String,
    pub(super) source_transcript_path: String,
    pub(super) source_transcript_sha256: String,
    pub(super) material_id: String,
    pub(super) parent_revision_id: Option<String>,
    pub(super) detected_language: Option<String>,
    pub(super) segments: Vec<TranscriptionSegment>,
}

// Les sorties Whisper et les révisions sont bornées à la même taille absolue.
pub(super) const MAX_TRANSCRIPTION_ARTIFACT_BYTES: u64 = 64 * 1024 * 1024;

pub(super) const MAX_TRANSCRIPTION_REVISION_BYTES: u64 = 64 * 1024 * 1024;
