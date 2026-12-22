//! Entrées des cas d'usage académiques : années, cours, séances et contexte courant.

use chrono::NaiveDate;
use nemo_domain::CourseTranscriptionProfile;
use serde::{Deserialize, Serialize};

/// Entrée du cas d'usage de liste des cours.
///
/// Le champ est une référence lisible (libellé ou référence courte/UUID), conformément
/// au contrat historique de `NemoApp::list_courses`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListCoursesInput {
    pub year_reference: Option<String>,
}

/// Entrée du cas d'usage de liste des années académiques.
///
/// La liste est déterminée par le vault ; aucun filtre implicite n'est appliqué.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListYearsInput {}

/// Entrée de création d'une année académique.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateYearInput {
    pub label: String,
    pub start_date: Option<NaiveDate>,
    pub end_date: Option<NaiveDate>,
    pub timezone: Option<String>,
}

/// Entrée d'activation d'une année académique.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UseYearInput {
    pub year_reference: String,
}

/// Entrée de consultation d'une année académique.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowYearInput {
    pub year_reference: String,
}

/// Entrée de renommage d'une année académique.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameYearInput {
    pub year_reference: String,
    pub label: String,
}

/// Entrée d'archivage d'une année académique.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveYearInput {
    pub year_reference: String,
}

/// Entrée de création d'un cours dans une année explicite ou active.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateCourseInput {
    pub name: String,
    pub year_reference: Option<String>,
}

/// Entrée de consultation détaillée d'un cours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowCourseDetailsInput {
    pub course_reference: String,
}

/// Entrée de résolution d'un cours explicite ou du contexte académique courant.
///
/// Sans référence, le cours sélectionné est prioritaire. À défaut, une seule
/// matière active dans l'année courante/active peut être inférée ; plusieurs
/// correspondances produisent une erreur d'ambiguïté sans mutation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolveCourseForContextInput {
    pub course_reference: Option<String>,
}

/// Entrée de résolution d'un cours sans calcul des statistiques de séances.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowCourseInput {
    pub course_reference: String,
}

/// Entrée de renommage d'un cours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameCourseInput {
    pub course_reference: String,
    pub name: String,
}

/// Entrée de remplacement du profil ASR persistant d'un cours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetCourseTranscriptionProfileInput {
    pub course_reference: String,
    pub profile: CourseTranscriptionProfile,
}

/// Entrée d'archivage d'un cours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveCourseInput {
    pub course_reference: String,
    /// Sort des traitements en attente ou en cours du cours.
    #[serde(default)]
    pub active_jobs: ActiveJobsOnArchive,
}

/// Sort des traitements actifs lors de l'archivage d'un cours.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActiveJobsOnArchive {
    /// Refuse l'archivage tant qu'un traitement est actif.
    #[default]
    Refuse,
    /// Annule les traitements actifs.
    Cancel,
    /// Interrompt les traitements en cours (un digest se relance) et
    /// annule ceux qui n'ont pas démarré.
    Interrupt,
}

/// Entrée de fin d'un cours : sa liste de sources est figée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndCourseInput {
    pub course_reference: String,
}

/// Entrée de réouverture d'un cours terminé.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReopenCourseInput {
    pub course_reference: String,
}

/// Entrée de création d'une séance dans le contexte explicite ou actif.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateSessionInput {
    pub course_reference: Option<String>,
    pub date: Option<NaiveDate>,
    pub title: Option<String>,
}

/// Entrée de renommage d'une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameSessionInput {
    pub session_reference: String,
    pub title: String,
}

/// Entrée d'archivage d'une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveSessionInput {
    pub session_reference: String,
}

/// Entrée de désarchivage d'une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnarchiveSessionInput {
    pub session_reference: String,
}

/// Entrée de sélection d'un cours ou d'une séance dans le contexte courant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UseReferenceInput {
    pub reference: String,
}

/// Entrée de sélection groupée de l'année, du cours et de la séance courants.
///
/// Les trois références sont résolues et vérifiées ensemble avant toute écriture.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetContextInput {
    pub year_reference: Option<String>,
    pub course_reference: Option<String>,
    pub session_reference: Option<String>,
}

/// Entrée vide de lecture du contexte courant.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurrentContextInput {}

/// Entrée vide d'effacement du contexte courant.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClearCurrentContextInput {}

/// Entrée vide du résumé de la journée.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TodayInput {}

/// Entrée du cas d'usage de liste des séances.
///
/// Sans référence de cours, le cas d'usage conserve la règle historique : utiliser
/// le cours du contexte actif, ou l'ensemble des séances si aucun cours n'est actif.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListSessionsInput {
    pub course_reference: Option<String>,
}

/// Entrée de consultation d'une séance par référence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowSessionInput {
    pub session_reference: String,
}

/// Entrée de résolution d'une séance explicite ou du contexte courant.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolveSessionForContextInput {
    pub session_reference: Option<String>,
}
