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
    LabReport,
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
            Self::LabReport => "lab_report",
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
            "lab_report" => Ok(Self::LabReport),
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

/// État de revue d'un topic canonique.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicReviewState {
    Pending,
    Approved,
    NeedsReview,
}

impl TopicReviewState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::NeedsReview => "needs_review",
        }
    }
}

impl fmt::Display for TopicReviewState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for TopicReviewState {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "pending" => Ok(Self::Pending),
            "approved" => Ok(Self::Approved),
            "needs_review" => Ok(Self::NeedsReview),
            _ => Err(DomainError::invalid_field("topic.review_state", value)),
        }
    }
}

/// Notion canonique appartenant à un cours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Topic {
    pub id: crate::TopicId,
    pub course_id: CourseId,
    pub name: String,
    pub slug: String,
    pub parent_id: Option<crate::TopicId>,
    pub aliases: Vec<String>,
    pub description: Option<String>,
    pub review_state: TopicReviewState,
}

impl Topic {
    /// Crée un topic manuel approuvé dans un cours.
    pub fn new(
        course_id: CourseId,
        name: impl Into<String>,
        slug: impl Into<String>,
        parent_id: Option<crate::TopicId>,
        aliases: Vec<String>,
        description: Option<String>,
    ) -> Result<Self, DomainError> {
        let name = non_empty("topic.name", name.into(), 120)?;
        let slug = validate_topic_slug(slug.into())?;
        let aliases = validate_topic_aliases(aliases, &name)?;
        let description =
            description.map(|value| non_empty("topic.description", value, 2_000)).transpose()?;
        Ok(Self {
            id: crate::TopicId::new(),
            course_id,
            name,
            slug,
            parent_id,
            aliases,
            description,
            review_state: TopicReviewState::Approved,
        })
    }

    /// Renomme le label canonique en conservant l'ancien nom comme alias.
    pub fn rename(
        &mut self,
        name: impl Into<String>,
        slug: impl Into<String>,
    ) -> Result<(), DomainError> {
        let name = non_empty("topic.name", name.into(), 120)?;
        let slug = validate_topic_slug(slug.into())?;
        let mut aliases = self.aliases.clone();
        if !self.name.eq_ignore_ascii_case(&name) {
            aliases.push(self.name.clone());
        }
        if !self.slug.eq_ignore_ascii_case(&slug) {
            aliases.push(self.slug.clone());
        }
        self.aliases = validate_topic_aliases(aliases, &name)?;
        self.name = name;
        self.slug = slug;
        Ok(())
    }

    /// Ajoute un alias sans créer de doublon logique.
    pub fn add_alias(&mut self, alias: impl Into<String>) -> Result<(), DomainError> {
        let alias = non_empty("topic.alias", alias.into(), 120)?;
        if self.name.eq_ignore_ascii_case(&alias)
            || self.aliases.iter().any(|value| value.eq_ignore_ascii_case(&alias))
        {
            return Ok(());
        }
        let mut aliases = self.aliases.clone();
        aliases.push(alias);
        self.aliases = validate_topic_aliases(aliases, &self.name)?;
        Ok(())
    }

    /// Préserve les références et la description d'un topic absorbé sans dépasser les bornes.
    pub fn absorb_aliases_from(&mut self, source: &Self) -> Result<(), DomainError> {
        let mut aliases = self.aliases.clone();
        aliases.extend([source.name.clone(), source.slug.clone()]);
        aliases.extend(source.aliases.iter().cloned());
        let aliases = validate_topic_aliases(aliases, &self.name)?;
        let description = match (&self.description, &source.description) {
            (None, Some(source_description)) => Some(source_description.clone()),
            (Some(target_description), Some(source_description))
                if target_description != source_description =>
            {
                Some(non_empty(
                    "topic.description",
                    format!("{target_description}\n\n{source_description}"),
                    2_000,
                )?)
            }
            (Some(target_description), _) => Some(target_description.clone()),
            (None, None) => None,
        };
        self.aliases = aliases;
        self.description = description;
        Ok(())
    }
}

/// Type d'une relation orientée entre deux topics d'un même cours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicRelationKind {
    RelatedTo,
    PrerequisiteOf,
    PartOf,
    ContrastsWith,
}

impl TopicRelationKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RelatedTo => "related_to",
            Self::PrerequisiteOf => "prerequisite_of",
            Self::PartOf => "part_of",
            Self::ContrastsWith => "contrasts_with",
        }
    }
}

impl fmt::Display for TopicRelationKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for TopicRelationKind {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "related_to" => Ok(Self::RelatedTo),
            "prerequisite_of" => Ok(Self::PrerequisiteOf),
            "part_of" => Ok(Self::PartOf),
            "contrasts_with" => Ok(Self::ContrastsWith),
            _ => Err(DomainError::invalid_field("topic_relation.kind", value)),
        }
    }
}

/// Provenance d'une relation entre notions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicRelationOrigin {
    Manual,
    Assistant,
}

impl TopicRelationOrigin {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Assistant => "assistant",
        }
    }
}

impl fmt::Display for TopicRelationOrigin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for TopicRelationOrigin {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "manual" => Ok(Self::Manual),
            "assistant" => Ok(Self::Assistant),
            _ => Err(DomainError::invalid_field("topic_relation.origin", value)),
        }
    }
}

/// Relation persistée entre deux topics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TopicRelation {
    pub id: crate::TopicRelationId,
    pub source_topic_id: crate::TopicId,
    pub target_topic_id: crate::TopicId,
    pub relation_kind: TopicRelationKind,
    pub origin: TopicRelationOrigin,
    pub confidence: Option<f64>,
    pub approved_at: Option<DateTime<Utc>>,
}

impl TopicRelation {
    pub fn new(
        source_topic_id: crate::TopicId,
        target_topic_id: crate::TopicId,
        relation_kind: TopicRelationKind,
        origin: TopicRelationOrigin,
        confidence: Option<f64>,
    ) -> Result<Self, DomainError> {
        if source_topic_id == target_topic_id {
            return Err(DomainError::invalid_field(
                "topic_relation",
                "une notion ne peut pas être reliée à elle-même",
            ));
        }
        if confidence.is_some_and(|value| !value.is_finite() || !(0.0..=1.0).contains(&value)) {
            return Err(DomainError::invalid_field(
                "topic_relation.confidence",
                "doit être un nombre fini compris entre 0 et 1",
            ));
        }
        Ok(Self {
            id: crate::TopicRelationId::new(),
            source_topic_id,
            target_topic_id,
            relation_kind,
            origin,
            confidence,
            approved_at: (origin == TopicRelationOrigin::Manual).then(Utc::now),
        })
    }
}

/// État d'une proposition de rattachement d'une notion, soumis à décision humaine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicSuggestionState {
    Pending,
    Accepted,
    Rejected,
}

impl TopicSuggestionState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
        }
    }
}

impl fmt::Display for TopicSuggestionState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for TopicSuggestionState {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "pending" => Ok(Self::Pending),
            "accepted" => Ok(Self::Accepted),
            "rejected" => Ok(Self::Rejected),
            _ => Err(DomainError::invalid_field("topic_suggestion.state", value)),
        }
    }
}

/// Preuve d'une proposition de topic, reliée à une ressource et à une position réelle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopicSuggestionEvidence {
    pub resource_id: String,
    pub session_id: Option<String>,
    pub page_number: Option<u32>,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub quote_or_excerpt: Option<String>,
}

/// Proposition de rattachement à une notion existante ou de création d'une notion.
/// Elle n'a aucun effet sur la taxonomie avant une acceptation explicite.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopicSuggestion {
    pub id: crate::TopicSuggestionId,
    pub target_session_id: SessionId,
    pub suggested_topic_id: Option<crate::TopicId>,
    pub suggested_label: Option<String>,
    pub confidence: f64,
    pub evidence: Vec<TopicSuggestionEvidence>,
    pub reason: String,
    pub model_run_id: String,
    pub state: TopicSuggestionState,
    pub created_at: DateTime<Utc>,
}

impl TopicSuggestion {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        target_session_id: SessionId,
        suggested_topic_id: Option<crate::TopicId>,
        suggested_label: Option<String>,
        confidence: f64,
        evidence: Vec<TopicSuggestionEvidence>,
        reason: impl Into<String>,
        model_run_id: impl Into<String>,
    ) -> Result<Self, DomainError> {
        if suggested_topic_id.is_some() == suggested_label.is_some() {
            return Err(DomainError::invalid_field(
                "topic_suggestion.target",
                "un topic existant ou un nouveau label doit être fourni, mais pas les deux",
            ));
        }
        if !confidence.is_finite() || !(0.0..=1.0).contains(&confidence) {
            return Err(DomainError::invalid_field(
                "topic_suggestion.confidence",
                "doit être un nombre fini compris entre 0 et 1",
            ));
        }
        if evidence.is_empty() || evidence.len() > 16 {
            return Err(DomainError::invalid_field(
                "topic_suggestion.evidence",
                "une à seize preuves sont requises",
            ));
        }
        let expected_session_id = target_session_id.to_string();
        for proof in &evidence {
            let invalid_position = match (proof.page_number, proof.start_ms, proof.end_ms) {
                (Some(page), None, None) => page == 0,
                (None, Some(start), Some(end)) => start >= end,
                (None, None, None) => proof.quote_or_excerpt.is_none(),
                _ => true,
            };
            if proof.resource_id.trim().is_empty()
                || proof.resource_id.chars().count() > 128
                || proof.session_id.as_ref().is_some_and(|value| {
                    value.trim().is_empty()
                        || value.chars().count() > 128
                        || value != &expected_session_id
                })
                || proof
                    .quote_or_excerpt
                    .as_ref()
                    .is_some_and(|value| value.trim().is_empty() || value.chars().count() > 4_000)
                || invalid_position
            {
                return Err(DomainError::invalid_field(
                    "topic_suggestion.evidence",
                    "référence de preuve vide ou incohérente",
                ));
            }
        }
        let suggested_label = suggested_label
            .map(|value| non_empty("topic_suggestion.label", value, 120))
            .transpose()?;
        let reason = non_empty("topic_suggestion.reason", reason.into(), 1_000)?;
        let model_run_id = non_empty("topic_suggestion.model_run_id", model_run_id.into(), 64)?;
        Ok(Self {
            id: crate::TopicSuggestionId::new(),
            target_session_id,
            suggested_topic_id,
            suggested_label,
            confidence,
            evidence,
            reason,
            model_run_id,
            state: TopicSuggestionState::Pending,
            created_at: Utc::now(),
        })
    }
}

/// Action humaine à appliquer atomiquement à une suggestion de topic.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopicSuggestionReviewAction {
    pub suggestion_id: crate::TopicSuggestionId,
    pub action: TopicSuggestionReviewActionKind,
    /// Requis uniquement pour une proposition de nouveau topic.
    pub proposed_topic: Option<Topic>,
}

/// Décision métier d'une revue de suggestions de topics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicSuggestionReviewActionKind {
    Accept,
    Reject,
}

/// Type de question autorisé dans le moteur de quiz v1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionType {
    SingleChoice,
    MultiSelect,
    TrueFalse,
}

impl QuestionType {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SingleChoice => "single_choice",
            Self::MultiSelect => "multi_select",
            Self::TrueFalse => "true_false",
        }
    }
}

impl fmt::Display for QuestionType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for QuestionType {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "single_choice" => Ok(Self::SingleChoice),
            "multi_select" => Ok(Self::MultiSelect),
            "true_false" => Ok(Self::TrueFalse),
            _ => Err(DomainError::invalid_field("question.type", value)),
        }
    }
}

/// Option de réponse immuable d'une version de question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionOption {
    pub key: String,
    pub text: String,
    pub is_correct: bool,
}

impl QuestionOption {
    pub fn new(
        key: impl Into<String>,
        text: impl Into<String>,
        is_correct: bool,
    ) -> Result<Self, DomainError> {
        let key = non_empty("question.option.key", key.into(), 24)?;
        if !key.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        }) {
            return Err(DomainError::invalid_field(
                "question.option.key",
                "utilisez des caractères ASCII minuscules, chiffres, _ ou -",
            ));
        }
        let text = non_empty("question.option.text", text.into(), 1_000)?;
        Ok(Self { key, text, is_correct })
    }
}

/// Preuve stable vers une ressource du cours : page PDF ou intervalle audio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionEvidence {
    pub material_id: MaterialId,
    pub page_number: Option<u32>,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub quote_or_excerpt: Option<String>,
}

impl QuestionEvidence {
    pub fn new(
        material_id: MaterialId,
        page_number: Option<u32>,
        start_ms: Option<u64>,
        end_ms: Option<u64>,
        quote_or_excerpt: Option<String>,
    ) -> Result<Self, DomainError> {
        let valid_position = match (page_number, start_ms, end_ms) {
            (Some(page), None, None) => page > 0,
            (None, Some(start), Some(end)) => start < end,
            _ => false,
        };
        let quote_or_excerpt = quote_or_excerpt
            .map(|value| non_empty("question.evidence.quote_or_excerpt", value, 2_000))
            .transpose()?;
        if start_ms.is_some_and(|value| value > i64::MAX as u64)
            || end_ms.is_some_and(|value| value > i64::MAX as u64)
        {
            return Err(DomainError::invalid_field(
                "question.evidence.position",
                "position temporelle hors des limites de stockage",
            ));
        }
        if !valid_position {
            return Err(DomainError::invalid_field(
                "question.evidence.position",
                "une page strictement positive ou un intervalle temporel valide est requis",
            ));
        }
        Ok(Self { material_id, page_number, start_ms, end_ms, quote_or_excerpt })
    }
}

/// Contenu métier validé d'une question ; une version ultérieure crée un nouvel objet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionPayload {
    pub question_type: QuestionType,
    pub prompt: String,
    pub options: Vec<QuestionOption>,
    pub correct_option_ids: Vec<String>,
    pub explanation: String,
    pub topic_ids: Vec<crate::TopicId>,
    pub evidence: Vec<QuestionEvidence>,
}

impl QuestionPayload {
    pub fn new(
        question_type: QuestionType,
        prompt: impl Into<String>,
        options: Vec<QuestionOption>,
        explanation: impl Into<String>,
        topic_ids: Vec<crate::TopicId>,
        evidence: Vec<QuestionEvidence>,
    ) -> Result<Self, DomainError> {
        let prompt = non_empty("question.prompt", prompt.into(), 4_000)?;
        let explanation = non_empty("question.explanation", explanation.into(), 4_000)?;
        if !(2..=8).contains(&options.len()) {
            return Err(DomainError::invalid_field(
                "question.options",
                "deux à huit options sont requises",
            ));
        }
        let mut option_keys = std::collections::HashSet::with_capacity(options.len());
        for option in &options {
            QuestionOption::new(option.key.clone(), option.text.clone(), option.is_correct)?;
            if !option_keys.insert(option.key.to_ascii_lowercase()) {
                return Err(DomainError::invalid_field(
                    "question.options",
                    "les clés d'options doivent être uniques",
                ));
            }
        }
        let correct_count = options.iter().filter(|option| option.is_correct).count();
        match question_type {
            QuestionType::SingleChoice if correct_count != 1 => {
                return Err(DomainError::invalid_field(
                    "question.correct_options",
                    "single_choice exige exactement une bonne réponse",
                ));
            }
            QuestionType::MultiSelect if correct_count == 0 => {
                return Err(DomainError::invalid_field(
                    "question.correct_options",
                    "multi_select exige au moins une bonne réponse",
                ));
            }
            QuestionType::TrueFalse
                if options.len() != 2
                    || correct_count != 1
                    || !option_keys.contains("true")
                    || !option_keys.contains("false") =>
            {
                return Err(DomainError::invalid_field(
                    "question.true_false",
                    "true_false exige les clés true et false avec exactement une bonne réponse",
                ));
            }
            _ => {}
        }
        if evidence.is_empty() || evidence.len() > 16 {
            return Err(DomainError::invalid_field(
                "question.evidence",
                "une à seize preuves sont requises",
            ));
        }
        let mut evidence_keys = std::collections::HashSet::with_capacity(evidence.len());
        for proof in &evidence {
            QuestionEvidence::new(
                proof.material_id,
                proof.page_number,
                proof.start_ms,
                proof.end_ms,
                proof.quote_or_excerpt.clone(),
            )?;
            let key = (proof.material_id, proof.page_number, proof.start_ms, proof.end_ms);
            if !evidence_keys.insert(key) {
                return Err(DomainError::invalid_field(
                    "question.evidence",
                    "une preuve ne peut pas être répétée",
                ));
            }
        }
        if topic_ids.is_empty() || topic_ids.len() > 64 {
            return Err(DomainError::invalid_field(
                "question.topic_ids",
                "une à 64 notions sont requises",
            ));
        }
        let mut unique_topics = std::collections::HashSet::with_capacity(topic_ids.len());
        if topic_ids.iter().any(|topic_id| !unique_topics.insert(*topic_id)) {
            return Err(DomainError::invalid_field(
                "question.topic_ids",
                "les notions doivent être uniques",
            ));
        }
        let correct_option_ids = options
            .iter()
            .filter(|option| option.is_correct)
            .map(|option| option.key.clone())
            .collect();
        Ok(Self {
            question_type,
            prompt,
            options,
            correct_option_ids,
            explanation,
            topic_ids,
            evidence,
        })
    }

    /// Revalide aussi les payloads désérialisés, dont les champs publics peuvent avoir contourné `new`.
    pub fn validate(&self) -> Result<(), DomainError> {
        let rebuilt = Self::new(
            self.question_type,
            self.prompt.clone(),
            self.options.clone(),
            self.explanation.clone(),
            self.topic_ids.clone(),
            self.evidence.clone(),
        )?;
        if rebuilt.correct_option_ids != self.correct_option_ids {
            return Err(DomainError::invalid_field(
                "question.correct_option_ids",
                "ne correspond pas aux options marquées comme correctes",
            ));
        }
        Ok(())
    }
}

/// État global de la question (indépendant de l'état de ses versions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionState {
    Draft,
    Active,
    Disabled,
    Archived,
}

impl QuestionState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Active => "active",
            Self::Disabled => "disabled",
            Self::Archived => "archived",
        }
    }
}

impl fmt::Display for QuestionState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for QuestionState {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "draft" => Ok(Self::Draft),
            "active" => Ok(Self::Active),
            "disabled" => Ok(Self::Disabled),
            "archived" => Ok(Self::Archived),
            _ => Err(DomainError::invalid_field("question.state", value)),
        }
    }
}

/// État de revue d'une version immuable de question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionVersionState {
    Draft,
    PendingReview,
    Approved,
    Rejected,
    Archived,
}

impl QuestionVersionState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::PendingReview => "pending_review",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Archived => "archived",
        }
    }

    #[must_use]
    pub const fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Draft, Self::PendingReview)
                | (Self::Draft, Self::Rejected)
                | (Self::Draft, Self::Archived)
                | (Self::PendingReview, Self::Approved)
                | (Self::PendingReview, Self::Rejected)
                | (Self::PendingReview, Self::Archived)
                | (Self::Approved, Self::Archived)
                | (Self::Rejected, Self::Archived)
        )
    }
}

impl fmt::Display for QuestionVersionState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for QuestionVersionState {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "draft" => Ok(Self::Draft),
            "pending_review" => Ok(Self::PendingReview),
            "approved" => Ok(Self::Approved),
            "rejected" => Ok(Self::Rejected),
            "archived" => Ok(Self::Archived),
            _ => Err(DomainError::invalid_field("question_version.state", value)),
        }
    }
}

/// Question durable, avec un pointeur facultatif vers sa version active.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuizQuestion {
    pub id: crate::QuestionId,
    pub course_id: CourseId,
    pub question_type: QuestionType,
    pub active_version_id: Option<crate::QuestionVersionId>,
    pub state: QuestionState,
    pub created_at: DateTime<Utc>,
}

/// Version immuable du contenu d'une question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionVersion {
    pub id: crate::QuestionVersionId,
    pub question_id: crate::QuestionId,
    pub version_no: u32,
    pub payload: QuestionPayload,
    pub state: QuestionVersionState,
    pub created_at: DateTime<Utc>,
    pub approved_at: Option<DateTime<Utc>>,
}

/// Décision humaine appliquée à une ou plusieurs versions de question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionVersionReviewActionKind {
    Approve,
    Reject,
}

/// Action de revue d'une version ; les décisions groupées sont persistées atomiquement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionVersionReviewAction {
    pub version_id: crate::QuestionVersionId,
    pub action: QuestionVersionReviewActionKind,
}

impl QuestionVersion {
    pub fn draft(
        question_id: crate::QuestionId,
        version_no: u32,
        payload: QuestionPayload,
    ) -> Result<Self, DomainError> {
        if version_no == 0 {
            return Err(DomainError::invalid_field(
                "question_version.version_no",
                "doit être strictement positif",
            ));
        }
        payload.validate()?;
        Ok(Self {
            id: crate::QuestionVersionId::new(),
            question_id,
            version_no,
            payload,
            state: QuestionVersionState::Draft,
            created_at: Utc::now(),
            approved_at: None,
        })
    }

    pub fn transition_to(&mut self, next: QuestionVersionState) -> Result<(), DomainError> {
        if self.state == next {
            return Ok(());
        }
        if !self.state.can_transition_to(next) {
            return Err(DomainError::InvalidTransition {
                entity: "question_version",
                from: self.state.to_string(),
                to: next.to_string(),
            });
        }
        let was_approved = self.state == QuestionVersionState::Approved;
        self.state = next;
        if next == QuestionVersionState::Approved {
            self.approved_at = Some(Utc::now());
        } else if !(was_approved && next == QuestionVersionState::Archived) {
            self.approved_at = None;
        }
        Ok(())
    }
}

fn validate_topic_slug(value: String) -> Result<String, DomainError> {
    let slug = non_empty("topic.slug", value, 120)?;
    if !slug.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        || slug.starts_with('-')
        || slug.ends_with('-')
        || slug.contains("--")
    {
        return Err(DomainError::invalid_field(
            "topic.slug",
            "doit contenir uniquement des minuscules ASCII, chiffres et tirets simples",
        ));
    }
    Ok(slug)
}

fn validate_topic_aliases(
    values: Vec<String>,
    canonical_name: &str,
) -> Result<Vec<String>, DomainError> {
    let mut aliases = Vec::with_capacity(values.len().min(32));
    for value in values {
        let alias = non_empty("topic.alias", value, 120)?;
        if alias.eq_ignore_ascii_case(canonical_name) {
            continue;
        }
        if aliases.iter().any(|existing: &String| existing.eq_ignore_ascii_case(&alias)) {
            continue;
        }
        if aliases.len() == 32 {
            return Err(DomainError::invalid_field("topic.aliases", "32 alias maximum"));
        }
        aliases.push(alias);
    }
    Ok(aliases)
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
    fn topic_rename_preserves_previous_name_as_an_alias() -> Result<(), crate::DomainError> {
        let mut topic = super::Topic::new(
            crate::CourseId::new(),
            "Régularisation",
            "regularisation",
            None,
            vec!["pénalisation".to_owned()],
            Some("Contrôle de la complexité du modèle".to_owned()),
        )?;
        topic.rename("Régularisation L2", "regularisation-l2")?;
        assert_eq!(topic.name, "Régularisation L2");
        assert_eq!(topic.aliases, vec!["pénalisation", "Régularisation", "regularisation"]);
        Ok(())
    }

    #[test]
    fn topic_aliases_are_bounded_and_case_insensitively_unique() -> Result<(), crate::DomainError> {
        let topic = super::Topic::new(
            crate::CourseId::new(),
            "Validation croisée",
            "validation-croisee",
            None,
            vec!["CV".to_owned(), "cv".to_owned(), "Validation croisée".to_owned()],
            None,
        )?;
        assert_eq!(topic.aliases, vec!["CV"]);
        let too_many = (0..33).map(|index| format!("alias-{index}")).collect();
        assert!(
            super::Topic::new(
                topic.course_id,
                "Autre notion",
                "autre-notion",
                None,
                too_many,
                None,
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn topic_merge_preserves_both_descriptions_and_source_slug() -> Result<(), crate::DomainError> {
        let mut target = super::Topic::new(
            crate::CourseId::new(),
            "Régularisation",
            "regularisation",
            None,
            Vec::new(),
            Some("Description cible".to_owned()),
        )?;
        let source = super::Topic::new(
            target.course_id,
            "Pénalité L2",
            "penalite-l2",
            None,
            vec!["ridge".to_owned()],
            Some("Description source".to_owned()),
        )?;
        target.absorb_aliases_from(&source)?;
        assert_eq!(target.description.as_deref(), Some("Description cible\n\nDescription source"),);
        assert!(target.aliases.iter().any(|alias| alias == "Pénalité L2"));
        assert!(target.aliases.iter().any(|alias| alias == "penalite-l2"));
        assert!(target.aliases.iter().any(|alias| alias == "ridge"));
        Ok(())
    }

    #[test]
    fn topic_relation_rejects_self_links_and_invalid_confidence() {
        let topic = crate::TopicId::new();
        assert!(
            super::TopicRelation::new(
                topic,
                topic,
                super::TopicRelationKind::RelatedTo,
                super::TopicRelationOrigin::Manual,
                None,
            )
            .is_err()
        );
        assert!(
            super::TopicRelation::new(
                topic,
                crate::TopicId::new(),
                super::TopicRelationKind::RelatedTo,
                super::TopicRelationOrigin::Assistant,
                Some(1.1),
            )
            .is_err()
        );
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

    #[test]
    fn topic_suggestions_require_grounded_evidence_and_one_target() {
        let session = crate::SessionId::new();
        let topic = crate::TopicId::new();
        let proof = super::TopicSuggestionEvidence {
            resource_id: "material-1".to_owned(),
            session_id: Some(session.to_string()),
            page_number: Some(1),
            start_ms: None,
            end_ms: None,
            quote_or_excerpt: Some("régularisation".to_owned()),
        };
        assert!(
            super::TopicSuggestion::new(
                session,
                Some(topic),
                None,
                0.8,
                vec![proof.clone()],
                "notion liée",
                "run-1",
            )
            .is_ok()
        );
        assert!(
            super::TopicSuggestion::new(
                session,
                None,
                Some("Nouveau thème".to_owned()),
                0.8,
                vec![proof.clone()],
                "nouveau thème",
                "run-1",
            )
            .is_ok()
        );
        assert!(
            super::TopicSuggestion::new(
                session,
                Some(topic),
                Some("les deux".to_owned()),
                0.8,
                vec![proof.clone()],
                "invalid",
                "run-1",
            )
            .is_err()
        );
        assert!(
            super::TopicSuggestion::new(
                session,
                None,
                Some("thème".to_owned()),
                1.2,
                vec![proof.clone()],
                "invalid confidence",
                "run-1",
            )
            .is_err()
        );
        let mismatched_session = super::TopicSuggestionEvidence {
            session_id: Some(crate::SessionId::new().to_string()),
            ..proof
        };
        assert!(
            super::TopicSuggestion::new(
                session,
                None,
                Some("preuve hors séance".to_owned()),
                0.8,
                vec![mismatched_session],
                "session incohérente",
                "run-1",
            )
            .is_err()
        );
    }

    #[test]
    fn question_payload_enforces_answer_rules_and_evidence() -> Result<(), crate::DomainError> {
        let material_id = crate::MaterialId::new();
        let evidence = super::QuestionEvidence::new(
            material_id,
            Some(2),
            None,
            None,
            Some("Formule clé".to_owned()),
        )?;
        let valid = super::QuestionPayload::new(
            super::QuestionType::SingleChoice,
            "Quelle règle s'applique ?",
            vec![
                super::QuestionOption::new("a", "Première règle", true)?,
                super::QuestionOption::new("b", "Deuxième règle", false)?,
            ],
            "La première règle est établie dans le support.",
            vec![crate::TopicId::new()],
            vec![evidence.clone()],
        )?;
        assert_eq!(valid.correct_option_ids, vec!["a"]);
        let mut tampered = valid.clone();
        tampered.correct_option_ids.clear();
        assert!(tampered.validate().is_err());
        assert!(
            super::QuestionPayload::new(
                super::QuestionType::SingleChoice,
                "Question invalide",
                vec![
                    super::QuestionOption::new("a", "A", true)?,
                    super::QuestionOption::new("b", "B", true)?,
                ],
                "Explication",
                vec![crate::TopicId::new()],
                vec![evidence.clone()],
            )
            .is_err()
        );
        assert!(
            super::QuestionPayload::new(
                super::QuestionType::MultiSelect,
                "Question sans bonne réponse",
                vec![
                    super::QuestionOption::new("a", "A", false)?,
                    super::QuestionOption::new("b", "B", false)?,
                ],
                "Explication",
                vec![crate::TopicId::new()],
                vec![evidence],
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn true_false_question_requires_true_false_keys() -> Result<(), crate::DomainError> {
        let evidence = super::QuestionEvidence::new(
            crate::MaterialId::new(),
            None,
            Some(100),
            Some(250),
            None,
        )?;
        let payload = super::QuestionPayload::new(
            super::QuestionType::TrueFalse,
            "La propriété est-elle vraie ?",
            vec![
                super::QuestionOption::new("true", "Vrai", true)?,
                super::QuestionOption::new("false", "Faux", false)?,
            ],
            "Le passage confirme la propriété.",
            vec![crate::TopicId::new()],
            vec![evidence.clone()],
        )?;
        assert_eq!(payload.correct_option_ids, vec!["true"]);
        assert!(
            super::QuestionPayload::new(
                super::QuestionType::TrueFalse,
                "Question invalide",
                vec![
                    super::QuestionOption::new("yes", "Oui", true)?,
                    super::QuestionOption::new("no", "Non", false)?,
                ],
                "Explication",
                vec![crate::TopicId::new()],
                vec![evidence],
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn question_version_state_transitions_are_controlled() -> Result<(), crate::DomainError> {
        let evidence =
            super::QuestionEvidence::new(crate::MaterialId::new(), Some(1), None, None, None)?;
        let payload = super::QuestionPayload::new(
            super::QuestionType::SingleChoice,
            "Question ?",
            vec![
                super::QuestionOption::new("a", "A", true)?,
                super::QuestionOption::new("b", "B", false)?,
            ],
            "Explication.",
            vec![crate::TopicId::new()],
            vec![evidence],
        )?;
        let mut version = super::QuestionVersion::draft(crate::QuestionId::new(), 1, payload)?;
        version.transition_to(super::QuestionVersionState::PendingReview)?;
        version.transition_to(super::QuestionVersionState::Approved)?;
        assert!(version.approved_at.is_some());
        assert!(version.transition_to(super::QuestionVersionState::Draft).is_err());
        Ok(())
    }
}
