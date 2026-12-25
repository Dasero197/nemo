use super::*;
use std::collections::HashSet;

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
        if let (Some(start), Some(end)) = (start_date, end_date)
            && start > end
        {
            return Err(DomainError::InvalidDateRange);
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

    /// Segment de chemin portable d'un libellé : le libellé replié par la règle commune
    /// de Nemo (`nemo_search::normalize` : casse, accents, ligatures, formes de
    /// compatibilité), réduit aux lettres et chiffres ASCII ; tout le reste devient un
    /// séparateur unique. `None` quand il ne reste rien (libellé non latin ou fait de
    /// symboles). Deux libellés de même segment partageraient le même dossier.
    #[must_use]
    pub fn folder_key(label: &str) -> Option<String> {
        let mut output = String::new();
        let mut separator = false;
        for character in nemo_search::normalize(label).chars() {
            if character.is_ascii_alphanumeric() {
                if separator && !output.is_empty() {
                    output.push('-');
                }
                separator = false;
                output.push(character);
            } else {
                separator = true;
            }
        }
        (!output.is_empty()).then_some(output)
    }

    /// Vrai quand deux libellés ne peuvent pas coexister : même nom pour la règle commune
    /// ([`nemo_search::same_term`], celle de la résolution `year show`), ou de même
    /// [`Self::folder_key`] (`2025/2026` et `2025-2026`).
    #[must_use]
    pub fn labels_collide(left: &str, right: &str) -> bool {
        if nemo_search::same_term(left, right) {
            return true;
        }
        let key = Self::folder_key(left);
        key.is_some() && key == Self::folder_key(right)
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
    /// Cours en cours : sources et traitements autorisés.
    Active,
    /// Cours terminé : sources et séances figées ; traitements, lecture et quiz
    /// toujours possibles. Réversible.
    Ended,
    /// Cours archivé : lecture seule, quiz compris possibles. Réversible.
    Archived,
}

impl CourseStatus {
    /// Valeur stable utilisée dans SQLite.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Ended => "ended",
            Self::Archived => "archived",
        }
    }

    /// Libellé lisible.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Active => "en cours",
            Self::Ended => "terminé",
            Self::Archived => "archivé",
        }
    }

    /// Les sources (import, lien, retrait, portion de pages) et les séances (création,
    /// archivage) ne changent qu'en cours.
    #[must_use]
    pub const fn accepts_source_changes(self) -> bool {
        matches!(self, Self::Active)
    }

    /// Les traitements (transcription, extraction, digest…) restent possibles tant
    /// que le cours n'est pas archivé. Les quiz, eux, restent toujours possibles.
    #[must_use]
    pub const fn accepts_operations(self) -> bool {
        !matches!(self, Self::Archived)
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
            "ended" => Ok(Self::Ended),
            "archived" => Ok(Self::Archived),
            _ => Err(DomainError::invalid_field("course.status", v)),
        }
    }
}

/// Profil durable de transcription propre à un cours.
///
/// Whisper.cpp accepte un seul code de langue par exécution. Le profil conserve
/// donc une langue prioritaire unique ; `None` signifie que le cours hérite de
/// la configuration globale de Nemo.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CourseTranscriptionProfile {
    /// Langue prioritaire du cours (`auto` ou code ISO court), facultative.
    pub language: Option<String>,
    /// Contexte permanent transmis au prompt initial de Whisper.
    pub initial_prompt: Option<String>,
    /// Termes propres à la matière, ajoutés au lexique d'une exécution.
    pub lexicon_terms: Vec<String>,
}

impl CourseTranscriptionProfile {
    /// Valide et normalise le profil avant sa persistance.
    pub fn validate(mut self) -> Result<Self, DomainError> {
        self.language = self
            .language
            .take()
            .map(|value| value.trim().to_ascii_lowercase())
            .filter(|value| !value.is_empty());
        if let Some(language) = self.language.as_deref()
            && language != "auto"
            && (!(2..=3).contains(&language.len())
                || !language.bytes().all(|byte| byte.is_ascii_alphabetic()))
        {
            return Err(DomainError::invalid_field(
                "course.transcription_profile.language",
                "`auto` ou un code de langue de deux ou trois lettres est attendu",
            ));
        }

        self.initial_prompt = self
            .initial_prompt
            .take()
            .map(|value| value.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|value| !value.is_empty());
        if let Some(prompt) = self.initial_prompt.as_deref() {
            if prompt.chars().count() > 400 {
                return Err(DomainError::invalid_field(
                    "course.transcription_profile.initial_prompt",
                    "le prompt dépasse 400 caractères",
                ));
            }
            if prompt.chars().any(|character| character.is_control() && !character.is_whitespace())
            {
                return Err(DomainError::invalid_field(
                    "course.transcription_profile.initial_prompt",
                    "le prompt contient un caractère de contrôle interdit",
                ));
            }
        }

        let mut unique = Vec::new();
        let mut seen = HashSet::new();
        for value in self.lexicon_terms {
            if value.chars().any(|character| character.is_control() && !character.is_whitespace()) {
                return Err(DomainError::invalid_field(
                    "course.transcription_profile.lexicon_terms",
                    "un terme contient un caractère de contrôle interdit",
                ));
            }
            let term = crate::text::clean_lexicon_term(&value);
            if !crate::text::is_usable_lexicon_term(&term)
                || !seen.insert(crate::text::lexicon_key(&term))
            {
                continue;
            }
            if term.chars().count() > crate::text::MAX_LEXICON_TERM_CHARS {
                return Err(DomainError::invalid_field(
                    "course.transcription_profile.lexicon_terms",
                    "un terme dépasse 64 caractères",
                ));
            }
            unique.push(term);
        }
        if unique.len() > 32 {
            return Err(DomainError::invalid_field(
                "course.transcription_profile.lexicon_terms",
                "le lexique dépasse 32 termes distincts",
            ));
        }
        self.lexicon_terms = unique;
        Ok(self)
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
    /// Paramètres ASR persistants propres à cette matière.
    #[serde(default)]
    pub transcription_profile: CourseTranscriptionProfile,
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
            transcription_profile: CourseTranscriptionProfile::default(),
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

    /// Marque le cours terminé (depuis en cours, ou en le désarchivant) : sa liste
    /// de sources et de séances est figée.
    pub fn end(&mut self) -> Result<(), DomainError> {
        self.transition(CourseStatus::Ended, &[CourseStatus::Active, CourseStatus::Archived])
    }

    /// Remet le cours en cours, qu'il soit terminé ou archivé.
    pub fn reopen(&mut self) -> Result<(), DomainError> {
        self.transition(CourseStatus::Active, &[CourseStatus::Ended, CourseStatus::Archived])
    }

    /// Archive le cours (lecture seule), qu'il soit en cours ou terminé.
    pub fn archive(&mut self) -> Result<(), DomainError> {
        self.transition(CourseStatus::Archived, &[CourseStatus::Active, CourseStatus::Ended])
    }

    fn transition(
        &mut self,
        target: CourseStatus,
        allowed_from: &[CourseStatus],
    ) -> Result<(), DomainError> {
        if !allowed_from.contains(&self.status) {
            return Err(DomainError::InvalidTransition {
                entity: "cours",
                from: self.status.label().to_owned(),
                to: target.label().to_owned(),
            });
        }
        self.status = target;
        self.updated_at = Utc::now();
        Ok(())
    }

    /// Remplace le profil ASR du cours après validation.
    pub fn set_transcription_profile(
        &mut self,
        profile: CourseTranscriptionProfile,
    ) -> Result<(), DomainError> {
        self.transcription_profile = profile.validate()?;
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

    /// Libellé lisible.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::New => "nouvelle",
            Self::SourcesAdded => "sources ajoutées",
            Self::Processing => "en traitement",
            Self::NeedsReview => "à relire",
            Self::ReadyForRevision => "prête pour la révision",
            Self::Archived => "archivée",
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

    /// Archive la séance ; ses ressources restent conservées.
    pub fn archive(&mut self) {
        if self.status != SessionStatus::Archived {
            self.status = SessionStatus::Archived;
            self.updated_at = Utc::now();
        }
    }

    /// Désarchive la séance. Son état est recalculé depuis ses sources actives,
    /// seule information qui le détermine : `sources_added` si elle en a, `new` sinon.
    pub fn unarchive(&mut self, has_active_sources: bool) {
        if self.status == SessionStatus::Archived {
            self.status =
                if has_active_sources { SessionStatus::SourcesAdded } else { SessionStatus::New };
            self.updated_at = Utc::now();
        }
    }
}

#[cfg(test)]
mod transcription_profile_tests {
    use super::CourseTranscriptionProfile;

    #[test]
    fn profile_lexicon_follows_the_shared_cleaning_rule() -> Result<(), crate::DomainError> {
        let profile = CourseTranscriptionProfile {
            lexicon_terms: vec![
                "\u{feff}Réseau\u{200b} de neurones".to_owned(),
                "---".to_owned(),
                "réseau de neurones".to_owned(),
            ],
            ..CourseTranscriptionProfile::default()
        }
        .validate()?;
        assert_eq!(profile.lexicon_terms, ["Réseau de neurones"]);
        Ok(())
    }
}

#[cfg(test)]
mod year_label_tests {
    use super::AcademicYear;

    #[test]
    fn folder_keys_fold_accents_and_compatibility_forms() {
        assert_eq!(AcademicYear::folder_key("Année").as_deref(), Some("annee"));
        assert_eq!(AcademicYear::folder_key("Étudiant 1").as_deref(), Some("etudiant-1"));
        assert_eq!(AcademicYear::folder_key("Tiếng Việt").as_deref(), Some("tieng-viet"));
        assert_eq!(AcademicYear::folder_key("ﬂux").as_deref(), Some("flux"));
        assert_eq!(AcademicYear::folder_key("Ｆlux").as_deref(), Some("flux"));
        assert_eq!(AcademicYear::folder_key("Straße").as_deref(), Some("strasse"));
        assert_eq!(AcademicYear::folder_key("2025/2026").as_deref(), Some("2025-2026"));
        assert_eq!(AcademicYear::folder_key("日本"), None);
    }

    #[test]
    fn labels_collide_only_when_they_name_the_same_year() {
        assert!(AcademicYear::labels_collide("Année", "Annee"));
        assert!(AcademicYear::labels_collide("Année", "ANNÉE"));
        assert!(AcademicYear::labels_collide("2025/2026", "2025-2026"));
        assert!(AcademicYear::labels_collide("Étudiant 1", "Etudiant\u{200b} 1"));
        // Des libellés sans rapport ne se confondent plus à cause d'une lettre accentuée.
        assert!(!AcademicYear::labels_collide("Étudiant 1", "Tudiant 1"));
        assert!(!AcademicYear::labels_collide("Été", "Ôté"));
        assert!(!AcademicYear::labels_collide("日本語", "中文"));
    }
}
