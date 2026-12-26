//! Entrées des cas d'usage de maintenance : traitements, runs IA, sauvegardes et diagnostic.

use std::path::PathBuf;

use nemo_domain::JobState;
use serde::{Deserialize, Serialize};

/// Entrée de consultation des jobs de traitement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListProcessingJobsInput {
    pub state: Option<JobState>,
    pub limit: usize,
}

/// Entrée de consultation détaillée d'un job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowProcessingJobInput {
    pub reference: String,
}

/// Entrée de relance d'un job échoué ou interrompu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetryProcessingJobInput {
    pub reference: String,
}

/// Entrée d'annulation d'un job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelProcessingJobInput {
    pub reference: String,
}

/// Entrée de consultation des opérations du moteur `nemo-ai`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListAiRunsInput {
    /// Type d'opération (`digest`, `question_drafts`…) ; `None` pour tous.
    #[serde(default)]
    pub operation_type: Option<String>,
    pub limit: usize,
}

/// Entrée de consultation d'une opération du moteur `nemo-ai`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowAiRunInput {
    pub operation_id: String,
}

/// Entrée de consultation du catalogue des sauvegardes locales.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListBackupsInput {}

/// Entrée de création d'une sauvegarde cohérente du vault.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateBackupInput {
    pub exclude_media: bool,
    #[serde(default)]
    pub exclude_sensitive: bool,
}

/// Entrée de vérification d'une sauvegarde locale par référence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyBackupInput {
    pub reference: String,
}

/// Entrée de vérification d'une sauvegarde externe par chemin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyBackupPathInput {
    pub path: PathBuf,
}

/// Entrée de prévalidation ou restauration d'une sauvegarde vers un nouveau dossier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreBackupInput {
    pub backup_path: PathBuf,
    pub destination: PathBuf,
    pub dry_run: bool,
}

/// Entrée des diagnostics locaux du vault et de son environnement.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoctorInput {
    pub full: bool,
}
