use super::*;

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

    /// Renomme une année sans changer son identifiant ni ses dates.
    pub fn rename(&mut self, label: impl Into<String>) -> Result<(), DomainError> {
        self.label = non_empty("label", label.into(), 64)?;
        Ok(())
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
