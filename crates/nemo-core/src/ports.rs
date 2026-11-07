use crate::CoreResult;
use nemo_domain::{
    AcademicYear, Course, CourseId, Material, MaterialId, Session, SessionId, YearId,
};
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

/// Résultat déterministe de l'enregistrement d'une ressource et de son lien initial.
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialRegistration {
    pub material: Material,
    /// `true` uniquement si une nouvelle ligne `materials` a été créée.
    pub created: bool,
    /// `true` uniquement si le lien vers la séance a été créé pendant cette opération.
    pub session_linked: bool,
}

/// Port de persistance des ressources et de leurs associations aux séances.
pub trait MaterialRepository: Send + Sync {
    fn find_material_by_hash(
        &self,
        course_id: CourseId,
        sha256: &str,
    ) -> CoreResult<Option<Material>>;
    fn get_material(&self, id: MaterialId) -> CoreResult<Option<Material>>;
    fn list_materials(&self, course_id: Option<CourseId>) -> CoreResult<Vec<Material>>;
    fn list_session_materials(&self, session_id: SessionId) -> CoreResult<Vec<Material>>;
    fn register_material(
        &self,
        material: &Material,
        session_id: Option<SessionId>,
    ) -> CoreResult<MaterialRegistration>;
    fn link_material_to_sessions(
        &self,
        material_id: MaterialId,
        session_ids: &[SessionId],
    ) -> CoreResult<usize>;
    fn unlink_material_from_session(
        &self,
        material_id: MaterialId,
        session_id: SessionId,
    ) -> CoreResult<()>;
}

/// Résultat de recherche plein texte dans le vault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SearchHit {
    /// Identifiant stable de la cible (UUID complet).
    pub id: String,
    /// Type de cible indexée (`material` dans cet incrément).
    pub target_type: String,
    /// Nom lisible de la cible.
    pub title: String,
    /// Extrait contenant les marqueurs `[terme]` renvoyés par FTS5.
    pub snippet: String,
}

/// Port d'indexation et de recherche locale plein texte.
pub trait SearchRepository: Send + Sync {
    /// Crée ou remplace le contenu indexé d'une cible.
    fn index_document(
        &self,
        target_type: &str,
        target_id: &str,
        title: &str,
        content: &str,
    ) -> CoreResult<()>;

    /// Recherche tous les termes fournis, sans interpréter de syntaxe FTS venant de l'utilisateur.
    fn search_documents(&self, query: &str, limit: usize) -> CoreResult<Vec<SearchHit>>;

    /// Reconstruit l'index FTS5 depuis la table canonique `search_documents`.
    fn rebuild_search_index(&self) -> CoreResult<usize>;
}

/// Contrat agrégé consommé par les cas d'usage.
pub trait NemoRepository: AcademicRepository + ContextRepository + MaterialRepository {}
impl<T> NemoRepository for T where T: AcademicRepository + ContextRepository + MaterialRepository {}
