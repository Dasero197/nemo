use std::{fmt, str::FromStr};

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{CourseId, DomainError, MaterialId, SessionId, YearId};

/// Année académique configurable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcademicYear {
    pub id: YearId,
    pub label: String,
    pub start_date: Option<NaiveDate>,
    pub end_date: Option<NaiveDate>,
    pub timezone: String,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
}

impl AcademicYear {
    /// Crée une année sans l'activer implicitement.
    pub fn new(
        label: impl Into<String>,
        start_date: Option<NaiveDate>,
        end_date: Option<NaiveDate>,
        timezone: impl Into<String>,
    ) -> Result<Self, DomainError> {
        let label = non_empty("label", label.into(), 64)?;
        let timezone = non_empty("timezone", timezone.into(), 128)?;
        if let (Some(start), Some(end)) = (start_date, end_date) {
            if start > end {
                return Err(DomainError::InvalidDateRange);
            }
        }
        Ok(Self {
            id: YearId::new(),
            label,
            start_date,
            end_date,
            timezone,
            is_active: false,
            created_at: Utc::now(),
        })
    }
}

/// État d'un cours/matière.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CourseStatus {
    Active,
    Archived,
}

impl CourseStatus {
    /// Valeur stable utilisée dans SQLite.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Archived => "archived",
        }
    }
}
impl fmt::Display for CourseStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
impl FromStr for CourseStatus {
    type Err = DomainError;
    fn from_str(v: &str) -> Result<Self, Self::Err> {
        match v {
            "active" => Ok(Self::Active),
            "archived" => Ok(Self::Archived),
            _ => Err(DomainError::invalid_field("course.status", v)),
        }
    }
}

/// Matière durable appartenant à une année académique.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Course {
    pub id: CourseId,
    pub academic_year_id: YearId,
    pub name: String,
    pub slug: String,
    pub status: CourseStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Course {
    /// Crée un cours actif.
    pub fn new(
        academic_year_id: YearId,
        name: impl Into<String>,
        slug: impl Into<String>,
    ) -> Result<Self, DomainError> {
        let now = Utc::now();
        Ok(Self {
            id: CourseId::new(),
            academic_year_id,
            name: non_empty("course.name", name.into(), 200)?,
            slug: non_empty("course.slug", slug.into(), 120)?,
            status: CourseStatus::Active,
            created_at: now,
            updated_at: now,
        })
    }

    /// Renomme le cours sans changer son identifiant.
    pub fn rename(
        &mut self,
        name: impl Into<String>,
        slug: impl Into<String>,
    ) -> Result<(), DomainError> {
        self.name = non_empty("course.name", name.into(), 200)?;
        self.slug = non_empty("course.slug", slug.into(), 120)?;
        self.updated_at = Utc::now();
        Ok(())
    }
}

/// Statut résumé d'une séance, indépendant des états de jobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    New,
    SourcesAdded,
    Processing,
    NeedsReview,
    ReadyForRevision,
    Archived,
}
impl SessionStatus {
    /// Valeur stable utilisée dans SQLite.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::SourcesAdded => "sources_added",
            Self::Processing => "processing",
            Self::NeedsReview => "needs_review",
            Self::ReadyForRevision => "ready_for_revision",
            Self::Archived => "archived",
        }
    }
}
impl fmt::Display for SessionStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
impl FromStr for SessionStatus {
    type Err = DomainError;
    fn from_str(v: &str) -> Result<Self, Self::Err> {
        match v {
            "new" => Ok(Self::New),
            "sources_added" => Ok(Self::SourcesAdded),
            "processing" => Ok(Self::Processing),
            "needs_review" => Ok(Self::NeedsReview),
            "ready_for_revision" => Ok(Self::ReadyForRevision),
            "archived" => Ok(Self::Archived),
            _ => Err(DomainError::invalid_field("session.status", v)),
        }
    }
}

/// Occurrence datée d'un cours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub id: SessionId,
    pub course_id: CourseId,
    pub session_date: NaiveDate,
    pub title: String,
    pub status: SessionStatus,
    pub summary: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
impl Session {
    /// Crée une séance ; un titre standard est généré si absent.
    pub fn new(
        course_id: CourseId,
        session_date: NaiveDate,
        title: Option<String>,
    ) -> Result<Self, DomainError> {
        let title = match title {
            Some(value) => non_empty("session.title", value, 200)?,
            None => format!("Séance du {session_date}"),
        };
        let now = Utc::now();
        Ok(Self {
            id: SessionId::new(),
            course_id,
            session_date,
            title,
            status: SessionStatus::New,
            summary: None,
            created_at: now,
            updated_at: now,
        })
    }
    /// Renomme la séance en conservant son identifiant.
    pub fn rename(&mut self, title: impl Into<String>) -> Result<(), DomainError> {
        self.title = non_empty("session.title", title.into(), 200)?;
        self.updated_at = Utc::now();
        Ok(())
    }
}

/// Provenance intellectuelle, indépendante du format du fichier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    ProfessorLecture,
    ProfessorMaterial,
    Exercise,
    PersonalNote,
    ExternalReference,
    Other,
}
impl SourceKind {
    /// Valeur stable de persistance.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ProfessorLecture => "professor_lecture",
            Self::ProfessorMaterial => "professor_material",
            Self::Exercise => "exercise",
            Self::PersonalNote => "personal_note",
            Self::ExternalReference => "external_reference",
            Self::Other => "other",
        }
    }
}
impl fmt::Display for SourceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
impl FromStr for SourceKind {
    type Err = DomainError;
    fn from_str(v: &str) -> Result<Self, Self::Err> {
        match v {
            "professor_lecture" => Ok(Self::ProfessorLecture),
            "professor_material" => Ok(Self::ProfessorMaterial),
            "exercise" => Ok(Self::Exercise),
            "personal_note" => Ok(Self::PersonalNote),
            "external_reference" => Ok(Self::ExternalReference),
            "other" => Ok(Self::Other),
            _ => Err(DomainError::invalid_field("material.source_kind", v)),
        }
    }
}

/// Modalité matérielle d'une ressource.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Audio,
    Pdf,
    Image,
    Document,
    Text,
    Other,
}
impl MediaKind {
    /// Valeur stable de persistance.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Audio => "audio",
            Self::Pdf => "pdf",
            Self::Image => "image",
            Self::Document => "document",
            Self::Text => "text",
            Self::Other => "other",
        }
    }
}
impl fmt::Display for MediaKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
impl FromStr for MediaKind {
    type Err = DomainError;
    fn from_str(v: &str) -> Result<Self, Self::Err> {
        match v {
            "audio" => Ok(Self::Audio),
            "pdf" => Ok(Self::Pdf),
            "image" => Ok(Self::Image),
            "document" => Ok(Self::Document),
            "text" => Ok(Self::Text),
            "other" => Ok(Self::Other),
            _ => Err(DomainError::invalid_field("material.media_kind", v)),
        }
    }
}

/// Ressource indépendante des séances, rattachable plusieurs fois sans copie.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Material {
    pub id: MaterialId,
    pub course_id: CourseId,
    pub source_kind: SourceKind,
    pub media_kind: MediaKind,
    pub original_name: String,
    pub stored_path: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub metadata: Value,
    pub created_at: DateTime<Utc>,
}

impl Material {
    /// Construit une ressource importée après validation des métadonnées essentielles.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        course_id: CourseId,
        source_kind: SourceKind,
        media_kind: MediaKind,
        original_name: impl Into<String>,
        stored_path: impl Into<String>,
        sha256: impl Into<String>,
        size_bytes: u64,
        metadata: Value,
    ) -> Result<Self, DomainError> {
        Self::new_with_id(
            MaterialId::new(),
            course_id,
            source_kind,
            media_kind,
            original_name,
            stored_path,
            sha256,
            size_bytes,
            metadata,
        )
    }

    /// Construit une ressource avec un ID préalloué, utile pour préparer son chemin de stockage.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_id(
        id: MaterialId,
        course_id: CourseId,
        source_kind: SourceKind,
        media_kind: MediaKind,
        original_name: impl Into<String>,
        stored_path: impl Into<String>,
        sha256: impl Into<String>,
        size_bytes: u64,
        metadata: Value,
    ) -> Result<Self, DomainError> {
        let original_name = non_empty("material.original_name", original_name.into(), 1024)?;
        let stored_path = non_empty("material.stored_path", stored_path.into(), 2048)?;
        if stored_path.starts_with('/')
            || stored_path.contains('\\')
            || stored_path.split('/').any(|part| part.is_empty() || part == "." || part == "..")
            || stored_path.contains(':')
        {
            return Err(DomainError::invalid_field(
                "material.stored_path",
                "un chemin relatif au vault sans segments spéciaux est attendu",
            ));
        }
        if !metadata.is_object() {
            return Err(DomainError::invalid_field(
                "material.metadata",
                "un objet JSON est attendu",
            ));
        }
        let sha256 = sha256.into().to_ascii_lowercase();
        if sha256.len() != 64 || !sha256.bytes().all(|value| value.is_ascii_hexdigit()) {
            return Err(DomainError::invalid_field(
                "material.sha256",
                "SHA-256 hexadécimal attendu",
            ));
        }
        if size_bytes > i64::MAX as u64 {
            return Err(DomainError::invalid_field(
                "material.size_bytes",
                "taille hors limites SQLite",
            ));
        }
        Ok(Self {
            id,
            course_id,
            source_kind,
            media_kind,
            original_name,
            stored_path,
            sha256,
            size_bytes,
            metadata,
            created_at: Utc::now(),
        })
    }
}

/// État d'un traitement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
}
impl JobState {
    /// Valeur stable utilisée dans SQLite.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }


    /// Vérifie les transitions d'état autorisées.
    #[must_use]
    pub const fn can_transition_to(self, next: Self) -> bool {
        match self {
            Self::Queued => matches!(next, Self::Running | Self::Cancelled | Self::Interrupted),
            Self::Running => {
                matches!(next, Self::Succeeded | Self::Failed | Self::Cancelled | Self::Interrupted)
            }
            Self::Failed | Self::Interrupted => matches!(next, Self::Queued | Self::Running),
            Self::Succeeded | Self::Cancelled => false,
        }
    }
}
impl fmt::Display for JobState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}
impl FromStr for JobState {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            "interrupted" => Ok(Self::Interrupted),
            _ => Err(DomainError::invalid_field("processing_job.state", value)),
        }
    }
}

fn non_empty(field: &'static str, value: String, max_chars: usize) -> Result<String, DomainError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(DomainError::invalid_field(field, "ne peut pas être vide"));
    }
    if trimmed.chars().count() > max_chars {
        return Err(DomainError::invalid_field(field, format!("dépasse {max_chars} caractères")));
    }
    Ok(trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{AcademicYear, Course, JobState, Session};
    use crate::YearId;
    use chrono::NaiveDate;

    #[test]
    fn academic_year_rejects_reversed_dates() {
        let start = NaiveDate::from_ymd_opt(2027, 9, 1);
        let end = NaiveDate::from_ymd_opt(2027, 6, 30);
        assert!(matches!(
            AcademicYear::new("2026-2027", start, end, "Africa/Porto-Novo"),
            Err(crate::DomainError::InvalidDateRange)
        ));
    }

    #[test]
    fn uuidv7_ids_have_stable_short_refs() -> Result<(), Box<dyn std::error::Error>> {
        let id = YearId::new();
        let reference = id.short_ref();
        assert_eq!(reference.len(), 16);
        assert_eq!(id.to_string().parse::<YearId>().ok(), Some(id));
        assert_eq!(id.short_ref(), reference);
        assert_eq!(crate::short_ref_from_str(&id.to_string()), Some(reference));
        assert_eq!(crate::short_ref_from_str("not-a-uuid"), None);
        Ok(())
    }

    #[test]
    fn short_refs_distinguish_ids_with_the_same_timestamp_prefix() {
        let first =
            YearId::from_uuid(uuid::Uuid::from_u128(0x01a1_b4db_686b_7070_bbb2_b163_fd38_5b85));
        let second =
            YearId::from_uuid(uuid::Uuid::from_u128(0x01a1_b4db_686b_7070_bbb2_b163_fd38_5b86));

        let first_ref = first.short_ref();
        let second_ref = second.short_ref();
        assert_eq!(&first_ref[..4], &second_ref[..4]);
        assert_eq!(first_ref, "01a1b163fd385b85");
        assert_eq!(second_ref, "01a1b163fd385b86");
        assert_ne!(first_ref, second_ref);
    }

    #[test]
    fn session_default_title_is_readable() -> Result<(), crate::DomainError> {
        let date = NaiveDate::from_ymd_opt(2026, 11, 6)
            .ok_or_else(|| crate::DomainError::invalid_field("date", "invalide"))?;
        let course = Course::new(YearId::new(), "IA", "ia")?;
        let session = Session::new(course.id, date, None)?;
        assert_eq!(session.title, "Séance du 2026-11-06");
        Ok(())
    }

    #[test]
    fn terminal_job_states_cannot_be_reopened() {
        assert!(!JobState::Succeeded.can_transition_to(JobState::Running));
        assert!(JobState::Failed.can_transition_to(JobState::Queued));
    }

    #[test]
    fn material_rejects_unsafe_paths_and_non_object_metadata() {
        let course_id = crate::CourseId::new();
        let unsafe_path = super::Material::new(
            course_id,
            super::SourceKind::Other,
            super::MediaKind::Other,
            "file.bin",
            "materials/../outside.bin",
            "a".repeat(64),
            1,
            serde_json::json!({}),
        );
        assert!(unsafe_path.is_err());

        let non_object_metadata = super::Material::new(
            course_id,
            super::SourceKind::Other,
            super::MediaKind::Other,
            "file.bin",
            "materials/file.bin",
            "a".repeat(64),
            1,
            serde_json::json!("not-an-object"),
        );
        assert!(non_object_metadata.is_err());
    }

    #[test]
    fn material_rejects_invalid_sha256() {
        let course_id = crate::CourseId::new();
        let result = super::Material::new(
            course_id,
            super::SourceKind::Other,
            super::MediaKind::Other,
            "file.bin",
            "materials/file.bin",
            "not-a-sha256",
            1,
            serde_json::json!({}),
        );
        assert!(result.is_err());
    }
}
