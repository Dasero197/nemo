//! Résultats de diagnostic, de contexte courant et de détail des cours et traitements.

use super::*;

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

/// Détail d'un job et de l'historique ordonné de ses tentatives.
#[derive(Debug, Clone, Serialize)]
pub struct ProcessingJobDetails {
    pub job: ProcessingJob,
    pub runs: Vec<ProcessingRun>,
}
