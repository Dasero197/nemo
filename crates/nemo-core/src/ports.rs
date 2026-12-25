use crate::CoreResult;
use nemo_domain::{
    AcademicYear, Course, CourseId, JobId, JobState, Material, MaterialId, PageRanges,
    PageSelection, ProcessingJob, ProcessingJobType, ProcessingRun, ProcessingTarget, QuestionId,
    QuestionPayload, QuestionState, QuestionVersion, QuestionVersionId,
    QuestionVersionReviewAction, QuestionVersionState, QuizPlanId, QuizQuestion, QuizSessionId,
    ReviewIteration, ReviewIterationId, Session, SessionId, Topic, TopicId, TopicRelation,
    TopicRelationKind, TopicSuggestion, TopicSuggestionId, TopicSuggestionReviewAction,
    TopicSuggestionState, YearId,
};
use nemo_quiz::{
    GradedAnswer, QuizAnswer, QuizHistorySnapshot, QuizPlanRecord, QuizSession, QuizSessionDetails,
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
    fn update_year(&self, year: &AcademicYear) -> CoreResult<()>;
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
    /// Efface le contexte actif sans supprimer l'historique des sélections récentes.
    fn clear_current_context(&self) -> CoreResult<()>;
    fn record_selection(&self, selected: SelectedReference) -> CoreResult<()>;
    fn recent_selections(&self, limit: usize) -> CoreResult<Vec<SelectedReference>>;
}

/// Résultat déterministe de l'enregistrement d'une ressource et de son lien initial.
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialRegistration {
    pub material: Material,
    /// `true` si la ressource devient active pour la première fois ou après restauration.
    pub created: bool,
    /// `true` uniquement si le lien vers la séance a été créé pendant cette opération.
    pub session_linked: bool,
    /// `true` si un lien existant a reçu une nouvelle portion de pages.
    pub session_pages_updated: bool,
}

/// Effet d'une liaison ressource ↔ séances.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct MaterialLinkChanges {
    /// Liens créés.
    pub created: usize,
    /// Liens existants dont la portion de pages a changé.
    pub pages_updated: usize,
}

/// Port de persistance des ressources et de leurs associations aux séances.
pub trait MaterialRepository: Send + Sync {
    /// Recherche aussi les ressources archivées afin qu'un réimport puisse réactiver leur identité.
    fn find_material_by_hash(
        &self,
        course_id: CourseId,
        sha256: &str,
    ) -> CoreResult<Option<Material>>;
    fn get_material(&self, id: MaterialId) -> CoreResult<Option<Material>>;
    fn list_materials(&self, course_id: Option<CourseId>) -> CoreResult<Vec<Material>>;
    /// Liste les ressources archivées, éventuellement filtrées par cours ou séance.
    fn list_archived_materials(
        &self,
        course_id: Option<CourseId>,
        session_id: Option<SessionId>,
    ) -> CoreResult<Vec<Material>>;
    fn list_session_materials(&self, session_id: SessionId) -> CoreResult<Vec<Material>>;
    /// Portions de pages des ressources liées à une séance ; une ressource absente
    /// de la liste est consommée en entier.
    fn list_session_material_page_ranges(
        &self,
        session_id: SessionId,
    ) -> CoreResult<Vec<(MaterialId, PageRanges)>>;
    /// Portion retenue par chaque séance non archivée liée à la ressource ; `None`
    /// pour une séance qui utilise tout le document.
    fn list_material_session_page_ranges(
        &self,
        material_id: MaterialId,
    ) -> CoreResult<Vec<(SessionId, Option<PageRanges>)>>;
    /// Enregistre une ressource et, si une séance est fournie, la lie avec la portion
    /// demandée (`None` : document entier pour un nouveau lien, portion inchangée sinon).
    fn register_material(
        &self,
        material: &Material,
        session_id: Option<SessionId>,
        pages: Option<&PageSelection>,
    ) -> CoreResult<MaterialRegistration>;
    /// Met à jour l'étiquette sensible de tous les exemplaires du même contenu.
    fn set_material_sensitive(&self, id: MaterialId, sensitive: bool) -> CoreResult<bool>;
    /// Enregistre l'absence voulue de l'original après son retrait physique.
    fn set_material_original_removed(&self, id: MaterialId, removed: bool) -> CoreResult<bool>;
    /// Lie une ressource à des séances. `pages` fixe la portion de chaque lien ;
    /// `None` laisse la portion des liens existants inchangée.
    fn link_material_to_sessions(
        &self,
        material_id: MaterialId,
        session_ids: &[SessionId],
        pages: Option<&PageSelection>,
    ) -> CoreResult<MaterialLinkChanges>;
    fn unlink_material_from_session(
        &self,
        material_id: MaterialId,
        session_id: SessionId,
    ) -> CoreResult<()>;
    /// Enregistre la nouvelle empreinte d'un original modifié à la main et retire de
    /// l'index le texte des extractions faites sur l'ancien contenu. Refuse si un
    /// traitement est en cours, ou si un autre document du cours a déjà cette empreinte.
    fn refresh_material_fingerprint(
        &self,
        material_id: MaterialId,
        sha256: &str,
        size_bytes: u64,
    ) -> CoreResult<()>;
    /// Retire une ressource du catalogue actif sans effacer ses preuves ni son historique de runs.
    fn archive_material(
        &self,
        material_id: MaterialId,
        archived_at: &chrono::DateTime<chrono::Utc>,
    ) -> CoreResult<bool>;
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
    /// Ressource dont provient le texte : la cible elle-même pour `material`, la cible du
    /// traitement pour `extraction` et `transcript`. Absent si elle n'est pas connue.
    pub material_id: Option<String>,
}

/// Nombre maximal d'extraits renvoyés par une recherche plein texte.
pub const MAX_SEARCH_HITS: usize = 500;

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

    /// Indexe le texte d'un traitement (`extraction` ou `transcript`) sous son run, et retire
    /// de l'index les textes des runs précédents du même type pour la même ressource :
    /// seul le plus récent reste cherchable.
    fn replace_run_documents(
        &self,
        target_type: &str,
        material_id: &str,
        run_id: &str,
        title: &str,
        content: &str,
    ) -> CoreResult<()>;

    /// Recherche tous les termes fournis, sans interpréter de syntaxe FTS venant de l'utilisateur.
    /// `limit` est compris entre 1 et [`MAX_SEARCH_HITS`].
    fn search_documents(&self, query: &str, limit: usize) -> CoreResult<Vec<SearchHit>>;

    /// Lit le contenu canonique d'une ressource indexée, sans les mots techniques de repli.
    fn material_content(&self, material_id: &str) -> CoreResult<Option<String>>;

    /// Reconstruit l'index FTS5 depuis la table canonique `search_documents`.
    fn rebuild_search_index(&self) -> CoreResult<usize>;
}

/// Port de gestion de la taxonomie canonique et des associations de topics.
pub trait TopicRepository: Send + Sync {
    fn create_topic(&self, topic: &Topic) -> CoreResult<()>;
    fn get_topic(&self, id: TopicId) -> CoreResult<Option<Topic>>;
    fn list_topics(&self, course_id: CourseId) -> CoreResult<Vec<Topic>>;
    fn update_topic(&self, topic: &Topic) -> CoreResult<()>;
    /// Fusionne `source` dans `target` de manière atomique en préservant les liens.
    fn merge_topics(&self, source: TopicId, target: TopicId) -> CoreResult<Topic>;
    fn create_topic_relation(&self, relation: &TopicRelation) -> CoreResult<()>;
    fn list_topic_relations(&self, topic_id: TopicId) -> CoreResult<Vec<TopicRelation>>;
    /// Retire la relation `source` → `target` du type donné ; introuvable est une erreur.
    fn delete_topic_relation(
        &self,
        source: TopicId,
        target: TopicId,
        kind: TopicRelationKind,
    ) -> CoreResult<()>;
    fn attach_topic_to_session(&self, topic_id: TopicId, session_id: SessionId) -> CoreResult<()>;
    fn detach_topic_from_session(&self, topic_id: TopicId, session_id: SessionId)
    -> CoreResult<()>;
    fn attach_topic_to_material(
        &self,
        topic_id: TopicId,
        material_id: MaterialId,
    ) -> CoreResult<()>;
    fn detach_topic_from_material(
        &self,
        topic_id: TopicId,
        material_id: MaterialId,
    ) -> CoreResult<()>;
    /// Persiste un run d'assistance et ses propositions validées dans une transaction.
    /// Une proposition qui vise la même cible qu'une suggestion en attente de la
    /// séance la remplace sur place ; renvoie les suggestions telles que persistées.
    #[allow(clippy::too_many_arguments)]
    fn create_topic_suggestion_run(
        &self,
        run_id: &str,
        provider: &str,
        model: &str,
        input_manifest_path: &str,
        output_path: Option<&str>,
        validation_state: &str,
        created_at: &str,
        suggestions: &[TopicSuggestion],
    ) -> CoreResult<Vec<TopicSuggestion>>;
    /// Liste les propositions du cours, éventuellement filtrées par état.
    fn list_topic_suggestions(
        &self,
        course_id: Option<CourseId>,
        state: Option<TopicSuggestionState>,
    ) -> CoreResult<Vec<TopicSuggestion>>;
    fn get_topic_suggestion(&self, id: TopicSuggestionId) -> CoreResult<Option<TopicSuggestion>>;
    /// Accepte une proposition et crée/associe la notion atomiquement.
    fn accept_topic_suggestion(
        &self,
        id: TopicSuggestionId,
        proposed_topic: Option<&Topic>,
    ) -> CoreResult<TopicSuggestion>;
    fn reject_topic_suggestion(&self, id: TopicSuggestionId) -> CoreResult<TopicSuggestion>;
    /// Applique une série de décisions de revue dans une seule transaction.
    fn apply_topic_suggestion_review_actions(
        &self,
        actions: &[TopicSuggestionReviewAction],
    ) -> CoreResult<Vec<TopicSuggestion>>;
}

/// Port de persistance des questions et de leurs versions immuables.
pub trait QuestionRepository: Send + Sync {
    /// Crée une question en brouillon et sa première version dans une transaction.
    fn create_question_draft(
        &self,
        course_id: CourseId,
        payload: &QuestionPayload,
    ) -> CoreResult<(QuizQuestion, QuestionVersion)>;
    fn get_question(&self, id: QuestionId) -> CoreResult<Option<QuizQuestion>>;
    fn list_questions(
        &self,
        course_id: Option<CourseId>,
        state: Option<QuestionState>,
        limit: usize,
    ) -> CoreResult<Vec<QuizQuestion>>;
    /// Lit une page stable de questions pour les traitements devant parcourir tout l'historique.
    fn list_questions_page(
        &self,
        course_id: Option<CourseId>,
        state: Option<QuestionState>,
        offset: usize,
        limit: usize,
    ) -> CoreResult<Vec<QuizQuestion>>;
    fn get_question_version(&self, id: QuestionVersionId) -> CoreResult<Option<QuestionVersion>>;
    fn list_question_versions(&self, question_id: QuestionId) -> CoreResult<Vec<QuestionVersion>>;
    /// Crée une nouvelle version sans modifier les précédentes.
    fn create_question_revision(
        &self,
        question_id: QuestionId,
        payload: &QuestionPayload,
    ) -> CoreResult<QuestionVersion>;
    /// Applique une transition contrôlée ; l'approbation active la version atomiquement.
    fn transition_question_version(
        &self,
        version_id: QuestionVersionId,
        next_state: QuestionVersionState,
    ) -> CoreResult<QuestionVersion>;
    /// Applique les décisions humaines approve/reject d'une itération dans une transaction unique.
    fn apply_question_version_review_actions(
        &self,
        actions: &[QuestionVersionReviewAction],
    ) -> CoreResult<Vec<QuestionVersion>>;
    /// Archive une question et toutes ses versions dans une transaction unique.
    fn archive_question(&self, question_id: QuestionId) -> CoreResult<QuizQuestion>;
}

/// Port de persistance des plans immuables, sessions et réponses de quiz.
pub trait QuizRepository: Send + Sync {
    /// Enregistre un plan avec ses versions de questions exactes ; rejouer le même ID est idempotent.
    fn create_quiz_plan(&self, record: &QuizPlanRecord) -> CoreResult<()>;
    fn get_quiz_plan(&self, id: QuizPlanId) -> CoreResult<Option<QuizPlanRecord>>;
    /// Démarre une session liée à un plan enregistré ; rejouer le même ID est idempotent.
    fn create_quiz_session(&self, session: &QuizSession) -> CoreResult<QuizSessionDetails>;
    fn get_quiz_session(&self, id: QuizSessionId) -> CoreResult<Option<QuizSessionDetails>>;
    /// Enregistre une réponse une seule fois et la corrige depuis la version figée du plan.
    fn record_quiz_answer(
        &self,
        session_id: QuizSessionId,
        answer: &QuizAnswer,
    ) -> CoreResult<GradedAnswer>;
    /// Termine atomiquement la session après réception de toutes les réponses.
    fn complete_quiz_session(&self, id: QuizSessionId) -> CoreResult<QuizSessionDetails>;
    /// Abandonne une session en cours sans l'inclure dans les statistiques de performance.
    fn abandon_quiz_session(&self, id: QuizSessionId) -> CoreResult<QuizSession>;
    fn list_quiz_sessions(
        &self,
        course_id: Option<CourseId>,
        limit: usize,
    ) -> CoreResult<Vec<QuizSession>>;
    /// Identifiants de toutes les sessions de quiz, sans limite, pour résoudre une
    /// référence courte quelle que soit l'ancienneté de la session.
    fn list_quiz_session_ids(&self) -> CoreResult<Vec<QuizSessionId>>;
    /// Reconstruit les agrégats uniquement depuis les réponses des sessions terminées.
    fn quiz_history(&self, course_id: CourseId) -> CoreResult<QuizHistorySnapshot>;
}

/// Port générique de persistance des itérations de revue humaine.
pub trait ReviewIterationRepository: Send + Sync {
    /// Crée une itération ; un index SQL interdit une deuxième itération ouverte.
    fn create_review_iteration(&self, iteration: &ReviewIteration) -> CoreResult<()>;
    fn get_review_iteration(&self, id: ReviewIterationId) -> CoreResult<Option<ReviewIteration>>;
    /// Retourne l'unique itération active, suspendue ou en attente de confirmation.
    fn current_review_iteration(&self) -> CoreResult<Option<ReviewIteration>>;
    /// Liste les itérations les plus récentes, y compris terminées et annulées.
    fn list_review_iterations(&self, limit: usize) -> CoreResult<Vec<ReviewIteration>>;
    /// Sauvegarde une révision avec contrôle optimiste de la révision précédente.
    fn save_review_iteration(&self, iteration: &ReviewIteration) -> CoreResult<ReviewIteration>;
}

/// Contrat agrégé consommé par les cas d'usage.
pub trait NemoRepository:
    AcademicRepository
    + ContextRepository
    + MaterialRepository
    + TopicRepository
    + QuestionRepository
    + QuizRepository
    + ReviewIterationRepository
    + ProcessingJobRepository
{
}
impl<T> NemoRepository for T where
    T: AcademicRepository
        + ContextRepository
        + MaterialRepository
        + TopicRepository
        + QuestionRepository
        + QuizRepository
        + ReviewIterationRepository
        + ProcessingJobRepository
{
}

/// Port de persistance des jobs et de leurs tentatives immuables.
pub trait ProcessingJobRepository: Send + Sync {
    /// Enregistre un nouveau job en attente.
    fn create_processing_job(&self, job: &ProcessingJob) -> CoreResult<()>;

    /// Récupère un job par son identifiant complet.
    fn get_processing_job(&self, id: JobId) -> CoreResult<Option<ProcessingJob>>;

    /// Résout un identifiant complet ou un préfixe court non ambigu.
    fn find_processing_jobs_by_prefix(&self, prefix: &str) -> CoreResult<Vec<ProcessingJob>>;

    /// Liste les jobs les plus récents, éventuellement filtrés par état.
    fn list_processing_jobs(
        &self,
        state: Option<JobState>,
        limit: usize,
    ) -> CoreResult<Vec<ProcessingJob>>;

    /// Jobs en attente ou en cours visant une séance ou une ressource du cours.
    fn list_active_processing_jobs_for_course(
        &self,
        course_id: CourseId,
    ) -> CoreResult<Vec<ProcessingJob>>;

    /// Liste les jobs d'une cible et d'une famille, du plus récent au plus ancien.
    fn list_processing_jobs_for_target(
        &self,
        target: ProcessingTarget,
        job_type: ProcessingJobType,
        limit: usize,
    ) -> CoreResult<Vec<ProcessingJob>> {
        Ok(self
            .list_processing_jobs(None, limit)?
            .into_iter()
            .filter(|job| job.target == target && job.job_type == job_type)
            .collect())
    }

    /// Retourne les runs d'un job dans l'ordre des tentatives.
    fn list_processing_runs(&self, job_id: JobId) -> CoreResult<Vec<ProcessingRun>>;

    /// Démarre une tentative et crée son run dans une seule transaction.
    fn start_processing_attempt(&self, job: &ProcessingJob, run: &ProcessingRun) -> CoreResult<()>;

    /// Augmente explicitement le plafond d'un job échoué/interrompu après contrôle
    /// optimiste de son état, de son compteur et de son ancien plafond.
    fn extend_processing_job_attempt_limit(
        &self,
        job_id: JobId,
        expected_state: JobState,
        expected_attempt_count: u32,
        expected_max_attempts: u32,
        new_max_attempts: u32,
    ) -> CoreResult<()>;

    /// Persiste une transition/progression ; si un run est fourni, sa finalisation
    /// et celle du job sont atomiques.
    fn persist_processing_job(
        &self,
        job: &ProcessingJob,
        expected_state: JobState,
        finalized_run: Option<&ProcessingRun>,
    ) -> CoreResult<()>;
}
