use crate::CoreResult;
use nemo_domain::{AcademicYear, Course, CourseId, Session, SessionId, YearId};
use serde::Serialize;

/// Référence typée enregistrée dans l'historique de navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "type", content = "id", rename_all = "snake_case")]
pub enum SelectedReference {
    Course(CourseId),
    Session(SessionId),
}

/// Contexte courant explicite du vault.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct CurrentContext {
    pub academic_year_id: Option<YearId>,
    pub course_id: Option<CourseId>,
    pub session_id: Option<SessionId>,
}

/// Port de persistance des entités académiques.
pub trait AcademicRepository: Send + Sync {
    fn create_year(&self, year: &AcademicYear) -> CoreResult<()>;
    fn list_years(&self) -> CoreResult<Vec<AcademicYear>>;
    fn get_year(&self, id: YearId) -> CoreResult<Option<AcademicYear>>;
    fn active_year(&self) -> CoreResult<Option<AcademicYear>>;
    fn set_active_year(&self, id: YearId) -> CoreResult<()>;
    fn create_course(&self, course: &Course) -> CoreResult<()>;
    fn update_course(&self, course: &Course) -> CoreResult<()>;
    fn list_courses(&self, year_id: Option<YearId>) -> CoreResult<Vec<Course>>;
    fn get_course(&self, id: CourseId) -> CoreResult<Option<Course>>;
    fn create_session(&self, session: &Session) -> CoreResult<()>;
    fn update_session(&self, session: &Session) -> CoreResult<()>;
    fn list_sessions(&self, course_id: Option<CourseId>) -> CoreResult<Vec<Session>>;
    fn get_session(&self, id: SessionId) -> CoreResult<Option<Session>>;
}

/// Port de sélection courante et d'historique de navigation.
pub trait ContextRepository: Send + Sync {
    fn current_context(&self) -> CoreResult<CurrentContext>;
    fn set_current_course(&self, id: CourseId) -> CoreResult<()>;
    fn set_current_session(&self, id: SessionId) -> CoreResult<()>;
    fn record_selection(&self, selected: SelectedReference) -> CoreResult<()>;
    fn recent_selections(&self, limit: usize) -> CoreResult<Vec<SelectedReference>>;
}

/// Contrat agrégé consommé par les cas d'usage.
pub trait NemoRepository: AcademicRepository + ContextRepository {}
impl<T> NemoRepository for T where T: AcademicRepository + ContextRepository {}
