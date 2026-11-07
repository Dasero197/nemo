use std::{path::Path, process::Command, sync::Arc};

use chrono::{NaiveDate, Utc};
use nemo_core::{CoreError, CurrentContext, NemoRepository, SelectedReference};
use nemo_domain::{AcademicYear, Course, CourseStatus, Session, SessionStatus};
use nemo_store::SqliteStore;
use nemo_vault::{Vault, VaultConfig};
use serde::Serialize;

use crate::AppError;

/// Fuseau de départ du contrat, toujours configurable dans le vault.
pub const DEFAULT_TIMEZONE: &str = "Africa/Porto-Novo";

/// Niveau d'un contrôle doctor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Ok,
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

/// Composition des adaptateurs et des cas d'usage.
pub struct NemoApp {
    vault: Vault,
    store: Arc<SqliteStore>,
    repository: Arc<dyn NemoRepository>,
}

impl NemoApp {
    /// Initialise un vault et sa base sans écraser un vault existant.
    pub fn initialize(path: impl AsRef<Path>, timezone: Option<&str>) -> Result<Self, AppError> {
        let vault = Vault::initialize(path, timezone.unwrap_or(DEFAULT_TIMEZONE))?;
        Self::from_vault(vault)
    }

    /// Ouvre un vault et applique les migrations nécessaires.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AppError> {
        Self::from_vault(Vault::open(path)?)
    }

    fn from_vault(vault: Vault) -> Result<Self, AppError> {
        let store = Arc::new(SqliteStore::open(vault.database_path())?);
        let repository: Arc<dyn NemoRepository> = store.clone();
        Ok(Self { vault, store, repository })
    }

    /// Vault actuellement ouvert.
    #[must_use]
    pub const fn vault(&self) -> &Vault {
        &self.vault
    }

    /// Configuration non secrète du vault.
    #[must_use]
    pub const fn config(&self) -> &VaultConfig {
        self.vault.config()
    }

    /// Crée une année académique sans l'activer implicitement.
    pub fn create_year(
        &self,
        label: &str,
        start_date: Option<NaiveDate>,
        end_date: Option<NaiveDate>,
        timezone: Option<&str>,
    ) -> Result<AcademicYear, AppError> {
        let timezone = timezone.unwrap_or(&self.vault.config().timezone);
        Vault::validate_timezone(timezone)?;
        let year = AcademicYear::new(label, start_date, end_date, timezone)?;
        self.repository.create_year(&year)?;
        Ok(year)
    }

    /// Liste les années.
    pub fn list_years(&self) -> Result<Vec<AcademicYear>, AppError> {
        Ok(self.repository.list_years()?)
    }

    /// Résout une année par libellé ou référence UUID (complète ou préfixe unique).
    pub fn show_year(&self, reference: &str) -> Result<AcademicYear, AppError> {
        self.resolve_year(reference)
    }

    /// Active une année explicitement.
    pub fn use_year(&self, reference: &str) -> Result<AcademicYear, AppError> {
        let year = self.resolve_year(reference)?;
        self.repository.set_active_year(year.id)?;
        self.repository.get_year(year.id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "année académique", reference: reference.to_owned() }
                .into()
        })
    }

    /// Crée un cours dans l'année ciblée ou l'année active.
    pub fn create_course(
        &self,
        name: &str,
        year_reference: Option<&str>,
    ) -> Result<Course, AppError> {
        let year = match year_reference {
            Some(reference) => self.resolve_year(reference)?,
            None => self.repository.active_year()?.ok_or_else(|| CoreError::NotFound {
                entity: "année académique active",
                reference: "aucune année active ; exécute `nemo year use <ref>`".to_owned(),
            })?,
        };
        let course = Course::new(year.id, name, slugify(name))?;
        self.repository.create_course(&course)?;
        Ok(course)
    }

    /// Liste les cours, éventuellement filtrés par année.
    pub fn list_courses(&self, year_reference: Option<&str>) -> Result<Vec<Course>, AppError> {
        let year_id =
            year_reference.map(|value| self.resolve_year(value).map(|year| year.id)).transpose()?;
        Ok(self.repository.list_courses(year_id)?)
    }

    /// Résout un cours sans ambiguïté.
    pub fn show_course(&self, reference: &str) -> Result<Course, AppError> {
        self.resolve_course(reference)
    }

    /// Renomme un cours sans changer son UUID.
    pub fn rename_course(&self, reference: &str, name: &str) -> Result<Course, AppError> {
        let mut course = self.resolve_course(reference)?;
        course.rename(name, slugify(name))?;
        self.repository.update_course(&course)?;
        Ok(course)
    }

    /// Archive un cours sans supprimer son historique.
    pub fn archive_course(&self, reference: &str) -> Result<Course, AppError> {
        let mut course = self.resolve_course(reference)?;
        course.status = CourseStatus::Archived;
        course.updated_at = Utc::now();
        self.repository.update_course(&course)?;
        Ok(course)
    }

    /// Crée une séance dans le cours explicitement référencé.
    pub fn create_session(
        &self,
        course_reference: &str,
        date: Option<NaiveDate>,
        title: Option<String>,
    ) -> Result<Session, AppError> {
        let course = self.resolve_course(course_reference)?;
        let session =
            Session::new(course.id, date.unwrap_or_else(|| self.vault.local_date()), title)?;
        self.repository.create_session(&session)?;
        Ok(session)
    }

    /// Liste les séances, en utilisant le cours courant si aucun filtre n'est donné.
    pub fn list_sessions(&self, course_reference: Option<&str>) -> Result<Vec<Session>, AppError> {
        let course_id = match course_reference {
            Some(reference) => Some(self.resolve_course(reference)?.id),
            None => self.repository.current_context()?.course_id,
        };
        Ok(self.repository.list_sessions(course_id)?)
    }

    /// Résout une séance sans ambiguïté.
    pub fn show_session(&self, reference: &str) -> Result<Session, AppError> {
        self.resolve_session(reference)
    }

    /// Renomme une séance sans changer son UUID.
    pub fn rename_session(&self, reference: &str, title: &str) -> Result<Session, AppError> {
        let mut session = self.resolve_session(reference)?;
        session.rename(title)?;
        self.repository.update_session(&session)?;
        Ok(session)
    }

    /// Archive une séance sans supprimer ses ressources.
    pub fn archive_session(&self, reference: &str) -> Result<Session, AppError> {
        let mut session = self.resolve_session(reference)?;
        session.status = SessionStatus::Archived;
        session.updated_at = Utc::now();
        self.repository.update_session(&session)?;
        Ok(session)
    }

    /// Sélectionne un cours ou une séance : ID, préfixe, nom unique, `last` ou `@N`.
    pub fn use_reference(&self, reference: &str) -> Result<SelectedReference, AppError> {
        let selected = self.resolve_selected_reference(reference)?;
        match selected {
            SelectedReference::Course(id) => self.repository.set_current_course(id)?,
            SelectedReference::Session(id) => self.repository.set_current_session(id)?,
        }
        self.repository.record_selection(selected)?;
        Ok(selected)
    }

    /// Contexte courant persisté.
    pub fn current_context(&self) -> Result<CurrentContext, AppError> {
        Ok(self.repository.current_context()?)
    }

    /// Résumé de la journée construit localement.
    pub fn today(&self) -> Result<TodaySummary, AppError> {
        let context = self.repository.current_context()?;
        let active_year = self.repository.active_year()?;
        let current_course =
            context.course_id.map(|id| self.repository.get_course(id)).transpose()?.flatten();
        let current_session =
            context.session_id.map(|id| self.repository.get_session(id)).transpose()?.flatten();
        let recent_sessions = self.repository.list_sessions(None)?;
        Ok(TodaySummary {
            date: self.vault.local_date(),
            active_year: active_year.map(|year| year.label),
            current_context: context,
            current_course: current_course.map(|course| course.name),
            current_session: current_session.map(|session| session.title),
            recent_sessions: recent_sessions.into_iter().take(5).collect(),
        })
    }

    /// Diagnostics disponibles dans le socle Phase 0.
    pub fn doctor(&self, full: bool) -> DoctorReport {
        let mut checks = vec![
            DoctorCheck {
                name: "nemo".to_owned(),
                status: CheckStatus::Ok,
                detail: format!("version {}", env!("CARGO_PKG_VERSION")),
            },
            DoctorCheck {
                name: "vault".to_owned(),
                status: CheckStatus::Ok,
                detail: self.vault.root().display().to_string(),
            },
        ];
        match self.vault.writable_probe() {
            Ok(()) => checks.push(ok_check("vault_writable", "écriture dans .nemo possible")),
            Err(error) => checks.push(error_check("vault_writable", error.to_string())),
        }
        match self.store.integrity_check() {
            Ok(value) if value.eq_ignore_ascii_case("ok") => {
                checks.push(ok_check("sqlite_integrity", "PRAGMA integrity_check: ok"))
            }
            Ok(value) => checks.push(error_check("sqlite_integrity", value)),
            Err(error) => checks.push(error_check("sqlite_integrity", error.to_string())),
        }
        match self.store.foreign_key_violations() {
            Ok(0) => checks.push(ok_check("sqlite_foreign_keys", "aucune violation")),
            Ok(count) => checks.push(error_check(
                "sqlite_foreign_keys",
                format!("{count} violation(s) détectée(s)"),
            )),
            Err(error) => checks.push(error_check("sqlite_foreign_keys", error.to_string())),
        }
        match self.store.fts5_available() {
            Ok(true) => checks.push(ok_check("sqlite_fts5", "FTS5 disponible")),
            Ok(false) => checks.push(error_check("sqlite_fts5", "FTS5 indisponible")),
            Err(error) => checks.push(error_check("sqlite_fts5", error.to_string())),
        }
        match self.store.migration_version() {
            Ok(version) => checks
                .push(ok_check("sqlite_migrations", format!("migration courante : {version}"))),
            Err(error) => checks.push(error_check("sqlite_migrations", error.to_string())),
        }
        for executable in ["git", "ffmpeg", "ffprobe", "pdftotext", "tesseract", "typst"] {
            checks.push(check_executable(executable));
        }
        if full {
            checks.push(ok_check(
                "full_mode",
                "pas de benchmark ou traitement lourd déclenché en Phase 0",
            ));
        }
        DoctorReport { version: env!("CARGO_PKG_VERSION").to_owned(), full, checks }
    }

    fn resolve_year(&self, reference: &str) -> Result<AcademicYear, AppError> {
        let query = reference.trim();
        let matches = self
            .repository
            .list_years()?
            .into_iter()
            .filter(|year| {
                year.label.eq_ignore_ascii_case(query) || id_matches(&year.id.to_string(), query)
            })
            .collect::<Vec<_>>();
        match matches.len() {
            0 => Err(CoreError::NotFound {
                entity: "année académique",
                reference: query.to_owned(),
            }
            .into()),
            1 => take_one(matches, query, "année académique").map_err(Into::into),
            _ => Err(CoreError::AmbiguousReference {
                reference: query.to_owned(),
                matches: matches.into_iter().map(|year| year.label).collect(),
            }
            .into()),
        }
    }

    fn resolve_course(&self, reference: &str) -> Result<Course, AppError> {
        let query = reference.trim();
        let matches = self
            .repository
            .list_courses(None)?
            .into_iter()
            .filter(|course| {
                course.name.eq_ignore_ascii_case(query) || id_matches(&course.id.to_string(), query)
            })
            .collect::<Vec<_>>();
        match matches.len() {
            0 => Err(CoreError::NotFound { entity: "cours", reference: query.to_owned() }.into()),
            1 => take_one(matches, query, "cours").map_err(Into::into),
            _ => Err(CoreError::AmbiguousReference {
                reference: query.to_owned(),
                matches: matches
                    .into_iter()
                    .map(|course| format!("{} ({})", course.name, course.id.short_ref()))
                    .collect(),
            }
            .into()),
        }
    }

    fn resolve_session(&self, reference: &str) -> Result<Session, AppError> {
        let query = reference.trim();
        let matches = self
            .repository
            .list_sessions(None)?
            .into_iter()
            .filter(|session| {
                session.title.eq_ignore_ascii_case(query)
                    || id_matches(&session.id.to_string(), query)
            })
            .collect::<Vec<_>>();
        match matches.len() {
            0 => Err(CoreError::NotFound { entity: "séance", reference: query.to_owned() }.into()),
            1 => take_one(matches, query, "séance").map_err(Into::into),
            _ => Err(CoreError::AmbiguousReference {
                reference: query.to_owned(),
                matches: matches
                    .into_iter()
                    .map(|session| format!("{} ({})", session.title, session.id.short_ref()))
                    .collect(),
            }
            .into()),
        }
    }

    fn resolve_selected_reference(&self, reference: &str) -> Result<SelectedReference, AppError> {
        let query = reference.trim();
        if query.eq_ignore_ascii_case("last") || query.starts_with('@') {
            let index = if query.eq_ignore_ascii_case("last") {
                0
            } else {
                query[1..].parse::<usize>().ok().and_then(|value| value.checked_sub(1)).ok_or_else(
                    || CoreError::NotFound {
                        entity: "sélection récente",
                        reference: query.to_owned(),
                    },
                )?
            };
            return self
                .repository
                .recent_selections(index.saturating_add(1))?
                .get(index)
                .copied()
                .ok_or_else(|| {
                    CoreError::NotFound {
                        entity: "sélection récente", reference: query.to_owned()
                    }
                    .into()
                });
        }
        let (kind, token) = if let Some(value) = query.strip_prefix("course:") {
            (Some("course"), value.trim())
        } else if let Some(value) = query.strip_prefix("session:") {
            (Some("session"), value.trim())
        } else {
            (None, query)
        };
        let mut matches = Vec::new();
        if kind != Some("session") {
            for course in self.repository.list_courses(None)? {
                if course.name.eq_ignore_ascii_case(token)
                    || id_matches(&course.id.to_string(), token)
                {
                    matches.push((
                        format!("course:{}", course.id.short_ref()),
                        SelectedReference::Course(course.id),
                    ));
                }
            }
        }
        if kind != Some("course") {
            for session in self.repository.list_sessions(None)? {
                if session.title.eq_ignore_ascii_case(token)
                    || id_matches(&session.id.to_string(), token)
                {
                    matches.push((
                        format!("session:{}", session.id.short_ref()),
                        SelectedReference::Session(session.id),
                    ));
                }
            }
        }
        match matches.len() {
            0 => {
                Err(CoreError::NotFound { entity: "cours ou séance", reference: query.to_owned() }
                    .into())
            }
            1 => matches.into_iter().next().map(|(_, value)| value).ok_or_else(|| {
                CoreError::NotFound { entity: "cours ou séance", reference: query.to_owned() }
                    .into()
            }),
            _ => Err(CoreError::AmbiguousReference {
                reference: query.to_owned(),
                matches: matches.into_iter().map(|(label, _)| label).collect(),
            }
            .into()),
        }
    }
}

fn take_one<T>(mut values: Vec<T>, reference: &str, entity: &'static str) -> Result<T, CoreError> {
    if values.len() != 1 {
        return Err(CoreError::NotFound { entity, reference: reference.to_owned() });
    }
    values.pop().ok_or_else(|| CoreError::NotFound { entity, reference: reference.to_owned() })
}
fn id_matches(full_id: &str, query: &str) -> bool {
    let normalized_id = full_id.to_ascii_lowercase().replace('-', "");
    let normalized_query = query.to_ascii_lowercase().replace('-', "");
    if normalized_query.is_empty()
        || !normalized_query.is_ascii()
        || normalized_query.len() > normalized_id.len()
    {
        return false;
    }

    // Les références affichées sont formées des 4 premiers et 12 derniers
    // caractères de l'UUID. On accepte aussi leurs préfixes partiels.
    if normalized_query.len() <= 4 {
        return normalized_id.starts_with(&normalized_query);
    }
    if normalized_query.len() <= 8 {
        // Compatibilité avec les anciennes références (8 premiers caractères).
        return normalized_id.starts_with(&normalized_query)
            || (normalized_id.starts_with(&normalized_query[..4])
                && normalized_id[20..].starts_with(&normalized_query[4..]));
    }
    if normalized_query.len() <= 16 {
        return normalized_id.starts_with(&normalized_query[..4])
            && normalized_id[20..].starts_with(&normalized_query[4..]);
    }

    // Compatibilité avec les UUID complets et leurs préfixes.
    normalized_id.starts_with(&normalized_query)
}
fn slugify(value: &str) -> String {
    let mut slug = String::new();
    let mut separator_pending = false;

    for character in value.trim().chars().flat_map(char::to_lowercase) {
        let replacement = match character {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => Some("a"),
            'æ' => Some("ae"),
            'ç' | 'ć' | 'č' | 'ĉ' | 'ċ' => Some("c"),
            'ď' | 'đ' | 'ð' => Some("d"),
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => Some("e"),
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => Some("g"),
            'ĥ' | 'ħ' => Some("h"),
            'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => Some("i"),
            'ĵ' => Some("j"),
            'ķ' => Some("k"),
            'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => Some("l"),
            'ñ' | 'ń' | 'ņ' | 'ň' | 'ŋ' => Some("n"),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => Some("o"),
            'œ' => Some("oe"),
            'ŕ' | 'ŗ' | 'ř' => Some("r"),
            'ś' | 'ş' | 'š' | 'ŝ' | 'ș' => Some("s"),
            'ß' => Some("ss"),
            'ţ' | 'ť' | 'ŧ' | 'þ' => Some("t"),
            'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => Some("u"),
            'ŵ' => Some("w"),
            'ý' | 'ÿ' | 'ŷ' => Some("y"),
            'ź' | 'ż' | 'ž' => Some("z"),
            'a'..='z' | '0'..='9' => {
                if separator_pending && !slug.is_empty() {
                    slug.push('-');
                }
                separator_pending = false;
                slug.push(character);
                continue;
            }
            // Les marques combinantes suivent la lettre accentuée et ne
            // doivent ni disparaître en séparateur ni couper le slug.
            '\u{0300}'..='\u{036f}' => continue,
            _ => None,
        };

        if let Some(replacement) = replacement {
            if separator_pending && !slug.is_empty() {
                slug.push('-');
            }
            separator_pending = false;
            slug.push_str(replacement);
        } else if !slug.is_empty() {
            separator_pending = true;
        }
    }

    if slug.is_empty() { "cours".to_owned() } else { slug }
}

fn ok_check(name: &str, detail: impl Into<String>) -> DoctorCheck {
    DoctorCheck { name: name.to_owned(), status: CheckStatus::Ok, detail: detail.into() }
}
fn error_check(name: &str, detail: impl Into<String>) -> DoctorCheck {
    DoctorCheck { name: name.to_owned(), status: CheckStatus::Error, detail: detail.into() }
}
fn version_arguments(name: &str) -> &'static [&'static str] {
    match name {
        // FFmpeg/ffprobe et Poppler utilisent un indicateur court pour leur version.
        "ffmpeg" | "ffprobe" => &["-version"],
        "pdftotext" => &["-v"],
        _ => &["--version"],
    }
}

fn check_executable(name: &str) -> DoctorCheck {
    match Command::new(name).args(version_arguments(name)).output() {
        Ok(output) if output.status.success() => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail =
                stdout.lines().next().or_else(|| stderr.lines().next()).unwrap_or("installé");
            ok_check(name, detail.to_owned())
        }
        Ok(_) => DoctorCheck {
            name: name.to_owned(),
            status: CheckStatus::Warning,
            detail: format!(
                "commande présente mais {} a échoué",
                version_arguments(name).join(" ")
            ),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => DoctorCheck {
            name: name.to_owned(),
            status: CheckStatus::OptionalMissing,
            detail: "optionnel pour la Phase 0".to_owned(),
        },
        Err(error) => DoctorCheck {
            name: name.to_owned(),
            status: CheckStatus::Warning,
            detail: error.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::NemoApp;
    use chrono::NaiveDate;
    use nemo_core::SelectedReference;

    #[test]
    fn phase_zero_flow_works_without_ai() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let app = NemoApp::initialize(dir.path().join("vault"), None)?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year("2026-2027")?;
        let course = app.create_course("Apprentissage automatique", None)?;
        let date = NaiveDate::from_ymd_opt(2026, 11, 6).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide")
        })?;
        let session = app.create_session(&course.id.short_ref(), Some(date), None)?;
        assert_eq!(
            app.use_reference(&session.id.short_ref())?,
            SelectedReference::Session(session.id)
        );
        assert_eq!(app.current_context()?.academic_year_id, Some(year.id));
        assert_eq!(app.current_context()?.session_id, Some(session.id));
        assert_eq!(app.list_courses(None)?.len(), 1);
        assert_eq!(app.list_sessions(None)?.len(), 1);
        Ok(())
    }

    #[test]
    fn doctor_uses_supported_version_flags() {
        assert_eq!(super::version_arguments("ffmpeg"), &["-version"]);
        assert_eq!(super::version_arguments("ffprobe"), &["-version"]);
        assert_eq!(super::version_arguments("pdftotext"), &["-v"]);
        assert_eq!(super::version_arguments("tesseract"), &["--version"]);
    }

    #[test]
    fn french_course_names_produce_readable_ascii_slugs() {
        assert_eq!(super::slugify("Réseaux & systèmes distribués"), "reseaux-systemes-distribues");
        assert_eq!(super::slugify("Économie, droit & management"), "economie-droit-management");
        assert_eq!(super::slugify("Déjà vu 2026"), "deja-vu-2026");
        assert_eq!(super::slugify("RÉSEAUX"), "reseaux");
    }

    #[test]
    fn short_reference_resolver_accepts_canonical_and_legacy_refs() {
        let id = "01a1b4db-686b-7070-bbb2-b163fd385b85";
        assert!(super::id_matches(id, "01a1b163fd385b85"));
        assert!(super::id_matches(id, "01a1b163"));
        assert!(super::id_matches(id, "01a1b4db"));
        assert!(super::id_matches(id, "01a1b4db686b7070bbb2b163fd385b85"));
        assert!(!super::id_matches(id, "session:01a1b163fd385b85"));
        assert!(!super::id_matches(id, "réseau"));
    }

    #[test]
    fn last_and_indexed_recent_reference_work() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let app = NemoApp::initialize(dir.path().join("vault"), None)?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let first = app.create_course("Analyse", None)?;
        let second = app.create_course("Statistiques", None)?;
        assert_ne!(first.id.short_ref(), second.id.short_ref());
        app.use_reference(&first.id.short_ref())?;
        app.use_reference(&second.id.short_ref())?;
        assert_eq!(app.use_reference("last")?, SelectedReference::Course(second.id));
        assert_eq!(app.use_reference("@2")?, SelectedReference::Course(first.id));
        Ok(())
    }
}
