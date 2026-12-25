use super::*;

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
    /// Toutes les provenances, dans l'ordre de déclaration.
    pub const ALL: [Self; 7] = [
        Self::ProfessorLecture,
        Self::ProfessorMaterial,
        Self::Exercise,
        Self::LabReport,
        Self::PersonalNote,
        Self::ExternalReference,
        Self::Other,
    ];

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

    /// Libellé français de la provenance.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::ProfessorLecture => "cours du professeur",
            Self::ProfessorMaterial => "support du professeur",
            Self::Exercise => "exercice",
            Self::LabReport => "compte rendu de TP",
            Self::PersonalNote => "note personnelle",
            Self::ExternalReference => "référence externe",
            Self::Other => "autre",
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

    /// Libellé français du type de média.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Audio => "audio",
            Self::Pdf => "PDF",
            Self::Image => "image",
            Self::Document => "document",
            Self::Text => "texte",
            Self::Other => "autre",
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
    /// Marque explicite de confidentialité, distincte de la provenance.
    #[serde(default)]
    pub sensitive: bool,
    /// L'original a été retiré tandis que les données dérivées restent disponibles.
    #[serde(default)]
    pub original_removed: bool,
    pub created_at: DateTime<Utc>,
    /// Date de retrait du catalogue actif ; les preuves et runs historiques sont conservés.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<DateTime<Utc>>,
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
        let original_name = non_empty_name("material.original_name", original_name.into(), 1024)?;
        let stored_path = non_empty_name("material.stored_path", stored_path.into(), 2048)?;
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
            sensitive: false,
            original_removed: false,
            created_at: Utc::now(),
            archived_at: None,
        })
    }
}
