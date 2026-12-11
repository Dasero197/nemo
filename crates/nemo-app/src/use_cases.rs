//! Entrées stables des cas d'usage exposés aux différents adaptateurs.

use std::path::PathBuf;

use chrono::NaiveDate;
use nemo_domain::{
    CourseTranscriptionProfile, JobState, QuestionPayload, QuestionState, TopicRelationKind,
    TopicSuggestionState,
};
use serde::{Deserialize, Serialize};

use crate::DigestDetailLevel;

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

/// Entrée de sélection d'un cours ou d'une séance dans le contexte courant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UseReferenceInput {
    pub reference: String,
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

/// Entrée de consultation des ressources globales, d'un cours ou d'une séance.
/// Les deux filtres ne peuvent pas être fournis simultanément.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListMaterialsInput {
    pub course_reference: Option<String>,
    pub session_reference: Option<String>,
}

/// Entrée de consultation des ressources archivées, filtrées par cours ou séance.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListArchivedMaterialsInput {
    pub course_reference: Option<String>,
    pub session_reference: Option<String>,
}

/// Entrée de consultation d'une ressource par référence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowMaterialInput {
    pub material_reference: String,
}

/// Entrée de consultation des notions canoniques d'un cours.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListTopicsInput {
    pub course_reference: Option<String>,
}

/// Entrée de consultation des relations d'un topic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListTopicRelationsInput {
    pub topic_reference: String,
    pub course_reference: Option<String>,
}

/// Entrée de consultation des suggestions de rattachement d'un cours.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListTopicSuggestionsInput {
    pub course_reference: Option<String>,
    pub state: Option<TopicSuggestionState>,
}

/// Entrée de consultation de la banque de questions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListQuestionsInput {
    pub course_reference: Option<String>,
    pub state: Option<QuestionState>,
    pub limit: usize,
}

/// Entrée de consultation détaillée d'une question et de ses versions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowQuestionInput {
    pub question_reference: String,
    pub course_reference: Option<String>,
}

/// Entrée de consultation de l'historique versionné d'une question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListQuestionVersionsInput {
    pub question_reference: String,
    pub course_reference: Option<String>,
}

/// Entrée pour la sélection d'un run de digest de référence pour une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectDigestRunInput {
    pub session_reference: String,
    /// Si absent, sélectionne le dernier run valide.
    pub run_reference: Option<String>,
}

/// Entrée pour accumuler les topics validés depuis plusieurs runs d'une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccumulateTopicsInput {
    pub session_reference: String,
    /// Si vide, utilise tous les runs de la séance.
    pub run_references: Vec<String>,
}

/// Entrée pour accumuler les questions validées depuis plusieurs runs d'une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccumulateQuestionsInput {
    pub session_reference: String,
    /// Si vide, utilise tous les runs de la séance.
    pub run_references: Vec<String>,
}

/// Entrée de consultation de l'historique des sessions de quiz.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListQuizSessionsInput {
    pub course_reference: Option<String>,
    pub limit: usize,
}

/// Entrée de lecture d'une revue Digest identifiée par son run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoadDigestReviewInput {
    pub run_reference: String,
}

/// Entrée de comparaison d'un run Digest au précédent run valide ou à une base antérieure explicite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiffDigestRunsInput {
    /// Run cible dont le résultat doit être comparé.
    pub run_reference: String,
    /// Run de base explicite ; absent, Nemo choisit le précédent run valide de la séance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub against_run_reference: Option<String>,
}

/// Décision explicite à appliquer à une suggestion de rattachement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicSuggestionDecision {
    Accept,
    Reject,
}

/// Entrée de décision humaine sur une suggestion de topic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecideTopicSuggestionInput {
    pub suggestion_reference: String,
    pub decision: TopicSuggestionDecision,
}

/// Entrée de création d'une question brouillon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateQuestionDraftInput {
    pub payload: QuestionPayload,
    pub course_reference: Option<String>,
}

/// Entrée de création d'une nouvelle version brouillon d'une question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviseQuestionInput {
    pub question_reference: String,
    pub payload: QuestionPayload,
    pub course_reference: Option<String>,
}

/// Entrée d'archivage d'une question sans suppression de son historique.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveQuestionInput {
    pub question_reference: String,
    pub course_reference: Option<String>,
}

/// Décision humaine sur un élément d'un digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestReviewAction {
    Approve,
    Reject,
}

/// Entrée de décision humaine sur un élément d'un digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewDigestItemInput {
    pub run_reference: String,
    pub item_id: String,
    pub decision: DigestReviewAction,
    pub reason: Option<String>,
}

/// Entrée de correction versionnée d'un élément d'un digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditDigestItemInput {
    pub run_reference: String,
    pub item_id: String,
    pub content: Option<String>,
    pub latex: Option<String>,
    pub explanation: Option<String>,
}

// ─── Quiz ────────────────────────────────────────────────────────────────────

/// Entrée de démarrage d'une session de quiz.
///
/// `topic_references` est une liste vide pour un quiz couvrant l'ensemble du cours.
/// `minimum_repeat_interval_days` protège la mémoire en évitant de répéter des
/// questions trop récemment posées.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartQuizInput {
    pub course_reference: Option<String>,
    pub topic_references: Vec<String>,
    /// Ressources inclusives : une question doit citer au moins une ressource sélectionnée.
    #[serde(default)]
    pub resource_references: Vec<String>,
    pub count: usize,
    pub minimum_repeat_interval_days: u32,
}

/// Entrée de résolution d'une session de quiz par référence (UUID ou préfixe court).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowQuizSessionInput {
    pub session_reference: String,
}

/// Réponse d'un utilisateur à une question d'une session de quiz active.
///
/// `question_id` et `version_id` identifient la question dans le plan de la session.
/// `selected_option_ids` contient les clés des options choisies (une seule pour `SingleChoice`,
/// plusieurs pour `MultiSelect`, vide pour passer la question).
/// `elapsed_ms` est optionnel ; s'il est fourni, il est utilisé pour les statistiques de vitesse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerQuizInput {
    pub session_reference: String,
    pub question_id: String,
    pub version_id: String,
    pub selected_option_ids: Vec<String>,
    pub elapsed_ms: Option<u64>,
}

/// Entrée de terminaison d'une session de quiz après toutes les réponses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FinishQuizInput {
    pub session_reference: String,
}

/// Entrée d'abandon explicite d'une session de quiz.
///
/// Les réponses enregistrées ne contribuent pas aux statistiques de performance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AbandonQuizInput {
    pub session_reference: String,
}

// ─── Itérations de revue ─────────────────────────────────────────────────────

/// Entrée de démarrage d'une itération de revue pour les suggestions de topics.
///
/// Sans `session_reference`, l'itération couvre toutes les suggestions en attente du cours.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartTopicSuggestionReviewInput {
    pub session_reference: Option<String>,
    pub course_reference: Option<String>,
}

/// Entrée de démarrage d'une itération de revue pour les versions de questions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartQuestionReviewIterationInput {
    pub course_reference: Option<String>,
}

/// Entrée de lecture de l'itération de revue actuellement ouverte.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurrentReviewIterationInput {}

/// Entrée de consultation de l'historique des itérations de revue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListReviewIterationHistoryInput {
    pub limit: usize,
}

/// Entrée de démarrage d'une itération de revue pour les éléments d'un Digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartDigestReviewIterationInput {
    pub run_reference: String,
}

/// Entrée de choix provisoire sur un élément d'une itération de revue.
///
/// `option_key` doit correspondre à l'une des options déclarées dans l'itération.
/// `payload` est un objet JSON libre permettant de transmettre des corrections ou commentaires.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChooseReviewItemInput {
    pub item_reference: String,
    pub option_key: String,
    pub payload: Option<serde_json::Value>,
}

/// Entrée de réponse libre sur un élément d'une itération de revue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RespondReviewItemInput {
    pub item_reference: String,
    pub response: String,
}

/// Entrée de correction structurée d'un élément de revue.
///
/// Au moins un des champs `content`, `latex` ou `explanation` doit être renseigné.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrectReviewItemInput {
    pub item_reference: String,
    pub content: Option<String>,
    pub latex: Option<String>,
    pub explanation: Option<String>,
}

/// Entrée d'application du même choix à tous les éléments d'une itération.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChooseAllReviewItemsInput {
    pub option_key: String,
}

/// Entrée de réouverture d'une itération en récapitulatif.
///
/// `item_reference` repositionne le curseur sur un élément précis si renseigné.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReopenReviewIterationInput {
    pub item_reference: Option<String>,
}

// ─── Topics — mutations ───────────────────────────────────────────────────────

/// Entrée de création d'une notion canonique dans la taxonomie d'un cours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateTopicInput {
    pub name: String,
    pub course_reference: Option<String>,
    pub parent_reference: Option<String>,
    pub aliases: Vec<String>,
    pub description: Option<String>,
}

/// Entrée de renommage d'une notion (l'ancien nom est conservé comme alias).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameTopicInput {
    pub topic_reference: String,
    pub name: String,
    pub course_reference: Option<String>,
}

/// Entrée de fusion de deux notions (le topic source est absorbé par le target).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeTopicsInput {
    pub source_reference: String,
    pub target_reference: String,
    pub course_reference: Option<String>,
}

/// Entrée de création d'une relation entre deux notions du même cours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelateTopicsInput {
    pub source_reference: String,
    pub target_reference: String,
    pub relation_kind: TopicRelationKind,
    pub course_reference: Option<String>,
}

/// Entrée d'association manuelle d'une notion à une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachTopicToSessionInput {
    pub topic_reference: String,
    pub session_reference: String,
}

/// Entrée de retrait de l'association d'une notion à une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetachTopicFromSessionInput {
    pub topic_reference: String,
    pub session_reference: String,
}

/// Entrée d'association manuelle d'une notion à une ressource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachTopicToMaterialInput {
    pub topic_reference: String,
    pub material_reference: String,
}

/// Entrée de retrait de l'association d'une notion à une ressource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetachTopicFromMaterialInput {
    pub topic_reference: String,
    pub material_reference: String,
}

// ─── Ressources — mutations ───────────────────────────────────────────────────

/// Entrée de liaison d'une ressource existante à une ou plusieurs séances.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkMaterialInput {
    pub material_reference: String,
    pub session_references: Vec<String>,
}

/// Entrée de retrait d'une association ressource ↔ séance (sans suppression de la ressource).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnlinkMaterialInput {
    pub material_reference: String,
    pub session_reference: String,
}

/// Entrée de retrait d'une ressource du catalogue actif, sans destruction de son historique.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveMaterialInput {
    pub material_reference: String,
}

/// Entrée de génération initiale d'un Digest à partir d'un paquet préparé.
pub const MAX_DIGEST_USER_INSTRUCTIONS_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunDigestInput {
    pub session_reference: String,
    pub packet_reference: Option<String>,
    pub detail_level: DigestDetailLevel,
    #[serde(default)]
    pub user_instructions: Option<String>,
    /// Décision face aux runs existants de la séance ; `auto` par défaut.
    #[serde(default)]
    pub mode: crate::DigestRunMode,
    /// Enrichissement pédagogique hors sources, activé explicitement.
    #[serde(default)]
    pub enrich: bool,
}

/// Entrée de reprise d'un run Digest avec son niveau de détail explicite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResumeDigestRunInput {
    pub run_reference: String,
    pub detail_level: DigestDetailLevel,
}

/// Entrée de génération de suggestions de topics pour une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuggestTopicsForSessionInput {
    pub session_reference: String,
    /// Recalcule même si les entrées sont identiques, puis fusionne avec les
    /// suggestions en attente ; sinon le résultat précédent est renvoyé.
    #[serde(default)]
    pub recompute: bool,
}

/// Entrée de génération de questions candidates à partir d'un Digest revu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerateQuestionDraftsInput {
    pub run_reference: String,
    pub topic_references: Vec<String>,
    pub max_questions: usize,
    /// Recalcule même si les entrées sont identiques ; les questions déjà
    /// présentes (même énoncé) ne sont pas recréées.
    #[serde(default)]
    pub recompute: bool,
}

// ─── Ingestion, recherche et traitements ─────────────────────────────────────

/// Entrée d'import d'une ressource dans le vault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IngestAddInput {
    pub source_path: PathBuf,
    pub source_kind: String,
    pub course_reference: Option<String>,
    pub session_reference: Option<String>,
    /// Préambule de bruit ambiant au début d'un fichier audio importé, conservé dans l'audio.
    #[serde(default)]
    pub noise_sample_duration_ms: Option<u64>,
}

/// Entrée de recherche : métadonnées des éléments du vault et texte des documents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchInput {
    /// Termes libres ; tous doivent correspondre.
    pub query: String,
    /// Types cherchés ; vide = tous les types.
    #[serde(default)]
    pub kinds: Vec<crate::SearchKind>,
    /// Page demandée, à partir de 1.
    pub page: usize,
    /// Nombre de résultats par page (1 à 100).
    pub limit: usize,
}

/// Entrée vide de reconstruction de l'index de recherche.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RebuildSearchIndexInput {}

/// Entrée d'extraction PDF avec paramètres OCR explicites.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtractPdfInput {
    pub material_reference: String,
    pub ocr: bool,
    pub ocr_languages: String,
}

/// Entrée de consultation des jobs de traitement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListProcessingJobsInput {
    pub state: Option<JobState>,
    pub limit: usize,
}

/// Entrée de consultation détaillée d'un job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowProcessingJobInput {
    pub reference: String,
}

/// Entrée de relance d'un job échoué ou interrompu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetryProcessingJobInput {
    pub reference: String,
}

/// Entrée d'annulation d'un job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelProcessingJobInput {
    pub reference: String,
}

/// Entrée de consultation des opérations du moteur `nemo-ai`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListAiRunsInput {
    /// Type d'opération (`digest`, `question_drafts`…) ; `None` pour tous.
    #[serde(default)]
    pub operation_type: Option<String>,
    pub limit: usize,
}

/// Entrée de consultation d'une opération du moteur `nemo-ai`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowAiRunInput {
    pub operation_id: String,
}

/// Entrée de consultation du catalogue des sauvegardes locales.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListBackupsInput {}

/// Entrée de création d'une sauvegarde cohérente du vault.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateBackupInput {
    pub exclude_media: bool,
}

/// Entrée de vérification d'une sauvegarde locale par référence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyBackupInput {
    pub reference: String,
}

/// Entrée de vérification d'une sauvegarde externe par chemin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyBackupPathInput {
    pub path: PathBuf,
}

/// Entrée de prévalidation ou restauration d'une sauvegarde vers un nouveau dossier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreBackupInput {
    pub backup_path: PathBuf,
    pub destination: PathBuf,
    pub dry_run: bool,
}

/// Entrée des diagnostics locaux du vault et de son environnement.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoctorInput {
    pub full: bool,
}

/// Entrée de préparation déterministe du contexte Digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrepareDigestContextInput {
    pub session_reference: String,
    pub ocr: bool,
    pub ocr_languages: String,
    pub excluded_material_references: Vec<String>,
}

// ─── Ressources audio ────────────────────────────────────────────────────────

/// Entrée de liste des ressources audio avec filtres académiques optionnels.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListAudioResourcesInput {
    pub session_reference: Option<String>,
    pub course_reference: Option<String>,
    pub year_reference: Option<String>,
}

/// Entrée vide de découverte des périphériques audio d'entrée.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListAudioInputDevicesInput {}

/// Entrée de découverte des captures nécessitant une récupération.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListAudioCaptureRecoveriesInput {
    pub session_reference: Option<String>,
}

/// Entrée d'inspection technique d'une ressource audio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InspectAudioInput {
    pub material_reference: String,
}

/// Entrée de normalisation audio non destructive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NormalizeAudioInput {
    pub material_reference: String,
    pub options: nemo_core::AudioNormalizationOptions,
}

/// Entrée de transcription ASR. Le plan complet est résolu avant toute normalisation audio.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscribeAudioInput {
    pub material_reference: String,
    /// Snapshot prévalidé du moteur, du modèle et du Transcribe Set retenus.
    pub preflight: crate::AsrPreflight,
    pub options: nemo_core::TranscriptionOptions,
    /// Run FFmpeg préparé et validé avant l'inférence, si la CLI a proposé un aperçu.
    #[serde(default)]
    pub normalization_run_reference: Option<String>,
}

/// Entrée de récupération locale d'un JSON Whisper brut depuis un job échoué.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoverTranscriptionInput {
    pub job_reference: String,
}

/// Entrée de suppression explicite d'une capture audio en staging.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscardAudioCaptureInput {
    pub capture_id: String,
}

/// Entrée d'import d'une capture audio récupérable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoverAudioCaptureInput {
    pub capture_id: String,
}

/// Entrée de consultation des runs Digest pouvant être repris localement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListResumableDigestRunsInput {
    pub limit: usize,
}

/// Entrée d'inspection locale du plan de génération Digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InspectDigestPlanInput {
    pub session_reference: String,
    pub packet_reference: Option<String>,
    #[serde(default)]
    pub user_instructions: Option<String>,
    /// Niveau de détail planifié ; le plan dépend du prompt réellement rendu.
    #[serde(default)]
    pub detail_level: DigestDetailLevel,
    /// Enrichissement activé : il entre dans l'empreinte métier du run.
    #[serde(default)]
    pub enrich: bool,
}

/// Entrée de diagnostic des artefacts et budgets d'un run Digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestRunDiagnosticsInput {
    pub run_reference: String,
}

/// Entrée d'adoption versionnée des notes approuvées d'un run Digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdoptDigestNotesInput {
    pub run_reference: String,
}

/// Entrée de comparaison locale des formulations de topics.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompareTopicFormulationsInput {
    pub course_reference: Option<String>,
}

/// Entrée de comparaison locale des formulations de questions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompareQuestionFormulationsInput {
    pub course_reference: Option<String>,
    pub limit: usize,
}

/// Entrée de consultation des statistiques et performances de quiz.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuizStatisticsInput {
    pub course_reference: Option<String>,
    pub topic_references: Vec<String>,
}

/// Entrée de génération des cartes Anki approuvées.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportAnkiCardsInput {
    pub course_reference: Option<String>,
    pub topic_references: Vec<String>,
}

/// Entrée de résolution d'une transcription source associée à une ressource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolveTranscriptionForMaterialInput {
    pub material_reference: String,
}

/// Entrée de chargement d'un brouillon de correction de transcription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoadTranscriptionEditDraftInput {
    pub job_reference: String,
    pub run_reference: String,
}

/// Entrée de sauvegarde d'une révision humaine immuable de transcription.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveTranscriptionRevisionInput {
    pub draft: crate::TranscriptionEditDraft,
    pub edits: Vec<crate::TranscriptionSegmentEdit>,
}

/// Entrée de réconciliation d'un document de quarantaine de transcription édité.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReconcileTranscriptionQuarantineInput {
    pub draft: crate::TranscriptionEditDraft,
    pub main_segments: Vec<crate::TranscriptionSegmentEdit>,
    pub quarantine: serde_json::Value,
}

/// Entrée de diagnostic de planification d'un export Digest PDF.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildDigestExportDocumentInput {
    pub session_reference: String,
    /// Run explicite ; absent, le dernier run valide de la séance est utilisé.
    #[serde(default)]
    pub run_reference: Option<String>,
    /// Ressources inclusives à conserver dans le document ; vide signifie toutes les sources du run.
    #[serde(default)]
    pub resource_references: Vec<String>,
    pub options: nemo_export::SelectionOptions,
}

/// Entrée de consultation du catalogue exportable d'une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoadDigestExportCatalogInput {
    pub session_reference: String,
    /// Run explicite ; absent, le dernier run valide de la séance est utilisé.
    #[serde(default)]
    pub run_reference: Option<String>,
    /// Ressources inclusives à utiliser pour construire le catalogue ; vide signifie toutes.
    #[serde(default)]
    pub resource_references: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::{
        AbandonQuizInput, AdoptDigestNotesInput, AnswerQuizInput, ArchiveQuestionInput,
        AttachTopicToMaterialInput, AttachTopicToSessionInput, BuildDigestExportDocumentInput,
        CancelProcessingJobInput, ChooseAllReviewItemsInput, ChooseReviewItemInput,
        CompareQuestionFormulationsInput, CompareTopicFormulationsInput, CorrectReviewItemInput,
        CreateBackupInput, CreateCourseInput, CreateQuestionDraftInput, CreateSessionInput,
        CreateTopicInput, CreateYearInput, CurrentReviewIterationInput, DecideTopicSuggestionInput,
        DetachTopicFromMaterialInput, DetachTopicFromSessionInput, DiffDigestRunsInput,
        DigestReviewAction, DigestRunDiagnosticsInput, DiscardAudioCaptureInput, DoctorInput,
        EditDigestItemInput, ExportAnkiCardsInput, ExtractPdfInput, FinishQuizInput,
        GenerateQuestionDraftsInput, IngestAddInput, InspectAudioInput, InspectDigestPlanInput,
        LinkMaterialInput, ListAiRunsInput, ListAudioCaptureRecoveriesInput,
        ListAudioInputDevicesInput, ListAudioResourcesInput, ListBackupsInput, ListCoursesInput,
        ListProcessingJobsInput, ListQuestionsInput, ListQuizSessionsInput,
        ListResumableDigestRunsInput, ListReviewIterationHistoryInput, ListSessionsInput,
        ListTopicSuggestionsInput, ListTopicsInput, ListYearsInput, LoadDigestExportCatalogInput,
        LoadDigestReviewInput, LoadTranscriptionEditDraftInput, MergeTopicsInput,
        NormalizeAudioInput, PrepareDigestContextInput, QuizStatisticsInput,
        RebuildSearchIndexInput, RecoverAudioCaptureInput, RecoverTranscriptionInput,
        RelateTopicsInput, RemoveMaterialInput, RenameTopicInput, ReopenReviewIterationInput,
        ResolveCourseForContextInput, ResolveSessionForContextInput,
        ResolveTranscriptionForMaterialInput, RespondReviewItemInput, RestoreBackupInput,
        ResumeDigestRunInput, RetryProcessingJobInput, ReviewDigestItemInput, ReviseQuestionInput,
        RunDigestInput, SaveTranscriptionRevisionInput, SearchInput, ShowAiRunInput,
        ShowCourseInput, ShowProcessingJobInput, ShowQuizSessionInput,
        StartDigestReviewIterationInput, StartQuestionReviewIterationInput, StartQuizInput,
        StartTopicSuggestionReviewInput, SuggestTopicsForSessionInput, TodayInput,
        TopicSuggestionDecision, TranscribeAudioInput, UnlinkMaterialInput, UseReferenceInput,
        UseYearInput, VerifyBackupInput, VerifyBackupPathInput,
    };
    use std::path::PathBuf;

    use nemo_domain::{
        MaterialId, QuestionEvidence, QuestionOption, QuestionPayload, QuestionState, QuestionType,
        TopicId, TopicRelationKind, TopicSuggestionState,
    };

    #[test]
    fn operational_inputs_reject_unknown_fields() -> Result<(), serde_json::Error> {
        assert!(
            serde_json::from_str::<SearchInput>(
                r#"{"query":"algo","page":1,"limit":5,"extra":true}"#
            )
            .is_err()
        );
        assert!(serde_json::from_str::<RebuildSearchIndexInput>(r#"{"extra":true}"#).is_err());
        assert!(
            serde_json::from_str::<ExtractPdfInput>(
                r#"{"material_reference":"m1","ocr":false,"ocr_languages":"fra","extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ListProcessingJobsInput>(
                r#"{"state":null,"limit":10,"extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ShowProcessingJobInput>(r#"{"reference":"job-1","extra":true}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<RetryProcessingJobInput>(
                r#"{"reference":"job-1","extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<CancelProcessingJobInput>(
                r#"{"reference":"job-1","extra":true}"#
            )
            .is_err()
        );
        assert!(serde_json::from_str::<ListAiRunsInput>(r#"{"limit":1,"extra":true}"#).is_err());
        assert!(
            serde_json::from_str::<ShowAiRunInput>(r#"{"operation_id":"op-1","extra":true}"#)
                .is_err()
        );
        assert!(serde_json::from_str::<DoctorInput>(r#"{"full":false,"extra":true}"#).is_err());
        assert!(serde_json::from_str::<ListBackupsInput>(r#"{"extra":true}"#).is_err());
        assert!(
            serde_json::from_str::<CreateBackupInput>(r#"{"exclude_media":false,"extra":true}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<VerifyBackupInput>(r#"{"reference":"backup-1","extra":true}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<VerifyBackupPathInput>(r#"{"path":"/tmp/backup","extra":true}"#)
                .is_err()
        );
        assert!(serde_json::from_str::<RestoreBackupInput>(r#"{"backup_path":"/tmp/backup","destination":"/tmp/restore","dry_run":true,"extra":true}"#).is_err());

        let restore = RestoreBackupInput {
            backup_path: PathBuf::from("/tmp/backup"),
            destination: PathBuf::from("/tmp/restore"),
            dry_run: true,
        };
        let encoded = serde_json::to_vec(&restore)?;
        let decoded: RestoreBackupInput = serde_json::from_slice(&encoded)?;
        assert_eq!(decoded, restore);
        assert!(serde_json::from_str::<PrepareDigestContextInput>(r#"{"session_reference":"s1","ocr":false,"ocr_languages":"fra","excluded_material_references":[],"extra":true}"#).is_err());
        assert!(serde_json::from_str::<ListAudioResourcesInput>(r#"{"session_reference":null,"course_reference":null,"year_reference":null,"extra":true}"#).is_err());
        assert!(serde_json::from_str::<ListAudioInputDevicesInput>(r#"{"extra":true}"#).is_err());
        assert!(
            serde_json::from_str::<ListAudioCaptureRecoveriesInput>(
                r#"{"session_reference":null,"extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<InspectAudioInput>(
                r#"{"material_reference":"audio-1","extra":true}"#
            )
            .is_err()
        );
        assert!(serde_json::from_str::<NormalizeAudioInput>(r#"{"material_reference":"audio-1","options":{"sample_rate_hz":16000,"channels":1,"enhancement":"passthrough"},"extra":true}"#).is_err());
        assert!(serde_json::from_str::<TranscribeAudioInput>(r#"{"material_reference":"audio-1","model_path":"model.bin","options":{"language":"auto","threads":2,"initial_prompt":null,"lexicon_terms":[]},"extra":true}"#).is_err());
        assert!(
            serde_json::from_str::<DiscardAudioCaptureInput>(
                r#"{"capture_id":"capture-1","extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<RecoverAudioCaptureInput>(
                r#"{"capture_id":"capture-1","extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<RecoverTranscriptionInput>(
                r#"{"job_reference":"job-1","extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ListResumableDigestRunsInput>(r#"{"limit":10,"extra":true}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<InspectDigestPlanInput>(
                r#"{"session_reference":"s1","packet_reference":null,"extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<DigestRunDiagnosticsInput>(
                r#"{"run_reference":"r1","extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<AdoptDigestNotesInput>(r#"{"run_reference":"r1","extra":true}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<CompareTopicFormulationsInput>(
                r#"{"course_reference":null,"extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<CompareQuestionFormulationsInput>(
                r#"{"course_reference":null,"limit":20,"extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<QuizStatisticsInput>(
                r#"{"course_reference":null,"topic_references":[],"extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ExportAnkiCardsInput>(
                r#"{"course_reference":null,"topic_references":[],"extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ResolveTranscriptionForMaterialInput>(
                r#"{"material_reference":"m1","extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<LoadTranscriptionEditDraftInput>(
                r#"{"job_reference":"j1","run_reference":"r1","extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<LoadDigestExportCatalogInput>(
                r#"{"session_reference":"s1","extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<LoadDigestExportCatalogInput>(r#"{"session_reference":"s1"}"#)
                .is_ok()
        );
        assert!(serde_json::from_str::<LoadDigestExportCatalogInput>(r#"{"session_reference":"s1","run_reference":"run-1","resource_references":["material-1"]}"#).is_ok());
        assert!(serde_json::from_str::<BuildDigestExportDocumentInput>(r#"{"session_reference":"s1","run_reference":"run-1","options":{"profile":"essential","include":null,"exclude":null,"detail_level":"standard"}}"#).is_ok());
        assert!(serde_json::from_str::<BuildDigestExportDocumentInput>(r#"{"session_reference":"s1","options":{"profile":"essential","include":null,"exclude":null,"detail_level":"standard"}}"#).is_ok());
        assert!(serde_json::from_str::<StartQuizInput>(r#"{"course_reference":null,"topic_references":[],"count":5,"minimum_repeat_interval_days":7}"#).is_ok());
        assert!(serde_json::from_str::<BuildDigestExportDocumentInput>(r#"{"session_reference":"s1","resource_references":[],"options":{"profile":"essential","include":null,"exclude":null,"detail_level":"standard"},"extra":true}"#).is_err());
        assert!(serde_json::from_str::<SaveTranscriptionRevisionInput>(r#"{"draft":{"job_reference":"j1","run_reference":"r1","run_id":"run-id","material_id":"material-id","transcript_path":".nemo/transcripts/source.json","transcript_sha256":"abc","parent_revision_id":null,"detected_language":null,"segments":[]},"edits":[],"extra":true}"#).is_err());
        assert!(
            serde_json::from_str::<ResolveSessionForContextInput>(
                r#"{"session_reference":null,"extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ResolveCourseForContextInput>(r#"{"course_reference":null}"#)
                .is_ok()
        );
        assert!(
            serde_json::from_str::<ResolveCourseForContextInput>(
                r#"{"course_reference":null,"extra":true}"#
            )
            .is_err()
        );
        assert!(serde_json::from_str::<RunDigestInput>(r#"{"session_reference":"s1","packet_reference":null,"detail_level":"detailed","extra":true}"#).is_err());
        assert!(
            serde_json::from_str::<ResumeDigestRunInput>(
                r#"{"run_reference":"r1","force":false,"detail_level":"detailed","extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<SuggestTopicsForSessionInput>(
                r#"{"session_reference":"s1","extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<GenerateQuestionDraftsInput>(
                r#"{"run_reference":"r1","topic_references":[],"max_questions":4,"extra":true}"#
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn operational_inputs_round_trip() -> Result<(), serde_json::Error> {
        let ingest = IngestAddInput {
            source_path: std::path::PathBuf::from("cours.pdf"),
            source_kind: "professor_material".to_owned(),
            course_reference: Some("course-1".to_owned()),
            session_reference: None,
            noise_sample_duration_ms: None,
        };
        let encoded = serde_json::to_vec(&ingest)?;
        let decoded: IngestAddInput = serde_json::from_slice(&encoded)?;
        assert_eq!(decoded, ingest);

        let runs = ListAiRunsInput { operation_type: Some("digest".to_owned()), limit: 5 };
        let encoded = serde_json::to_vec(&runs)?;
        let decoded: ListAiRunsInput = serde_json::from_slice(&encoded)?;
        assert_eq!(decoded, runs);
        Ok(())
    }

    #[test]
    fn academic_lifecycle_inputs_reject_unknown_fields() {
        assert!(
            serde_json::from_str::<CreateYearInput>(r#"{"label":"2026-2027","unexpected":true}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<UseYearInput>(
                r#"{"year_reference":"2026-2027","unexpected":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<CreateCourseInput>(
                r#"{"name":"IA","year_reference":null,"unexpected":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<CreateSessionInput>(
                r#"{"course_reference":null,"date":null,"title":null,"unexpected":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ShowCourseInput>(
                r#"{"course_reference":"course-1","unexpected":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<UseReferenceInput>(r#"{"reference":"last","unexpected":true}"#)
                .is_err()
        );
        assert!(serde_json::from_str::<TodayInput>(r#"{"unexpected":true}"#).is_err());
    }

    #[test]
    fn academic_listing_inputs_reject_unknown_fields() {
        assert!(serde_json::from_str::<ListYearsInput>(r#"{"unexpected":true}"#).is_err());
        assert!(
            serde_json::from_str::<ListCoursesInput>(
                r#"{"year_reference":null,"unexpected":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ListSessionsInput>(
                r#"{"course_reference":null,"unexpected":true}"#
            )
            .is_err()
        );
    }

    #[test]
    fn academic_listing_inputs_round_trip() -> Result<(), serde_json::Error> {
        let years = ListYearsInput {};
        let encoded_years = serde_json::to_vec(&years)?;
        let decoded_years: ListYearsInput = serde_json::from_slice(&encoded_years)?;
        assert_eq!(decoded_years, years);

        let sessions = ListSessionsInput { course_reference: Some("course-123".to_owned()) };
        let encoded = serde_json::to_vec(&sessions)?;
        let decoded: ListSessionsInput = serde_json::from_slice(&encoded)?;
        assert_eq!(decoded, sessions);
        Ok(())
    }

    #[test]
    fn domain_listing_and_digest_inputs_round_trip_and_reject_unknown_fields()
    -> Result<(), Box<dyn std::error::Error>> {
        let topics = ListTopicsInput { course_reference: Some("course-1".to_owned()) };
        let suggestions = ListTopicSuggestionsInput {
            course_reference: Some("course-1".to_owned()),
            state: Some(TopicSuggestionState::Pending),
        };
        let questions = ListQuestionsInput {
            course_reference: Some("course-1".to_owned()),
            state: Some(QuestionState::Draft),
            limit: 50,
        };
        let quiz_sessions =
            ListQuizSessionsInput { course_reference: Some("course-1".to_owned()), limit: 25 };
        let review = LoadDigestReviewInput { run_reference: "run-1".to_owned() };
        let diff = DiffDigestRunsInput {
            run_reference: "run-1".to_owned(),
            against_run_reference: Some("run-0".to_owned()),
        };

        macro_rules! round_trip {
            ($value:expr, $ty:ty) => {{
                let encoded = serde_json::to_vec(&$value)?;
                let decoded: $ty = serde_json::from_slice(&encoded)?;
                assert_eq!(decoded, $value);
            }};
        }
        round_trip!(topics, ListTopicsInput);
        round_trip!(suggestions, ListTopicSuggestionsInput);
        round_trip!(questions, ListQuestionsInput);
        round_trip!(quiz_sessions, ListQuizSessionsInput);
        round_trip!(review, LoadDigestReviewInput);
        round_trip!(diff, DiffDigestRunsInput);
        let legacy_diff: DiffDigestRunsInput =
            serde_json::from_str(r#"{"run_reference":"run-1"}"#)?;
        assert_eq!(legacy_diff.against_run_reference, None);

        assert!(
            serde_json::from_str::<ListTopicsInput>(
                r#"{"course_reference":null,"unexpected":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ListQuestionsInput>(
                r#"{"course_reference":null,"state":"draft","limit":10,"unexpected":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<LoadDigestReviewInput>(
                r#"{"run_reference":"run-1","unexpected":true}"#
            )
            .is_err()
        );

        let accept = DecideTopicSuggestionInput {
            suggestion_reference: "suggestion-1".to_owned(),
            decision: TopicSuggestionDecision::Accept,
        };
        let review = ReviewDigestItemInput {
            run_reference: "run-1".to_owned(),
            item_id: "item-1".to_owned(),
            decision: DigestReviewAction::Reject,
            reason: Some("preuve insuffisante".to_owned()),
        };
        let edit = EditDigestItemInput {
            run_reference: "run-1".to_owned(),
            item_id: "item-1".to_owned(),
            content: Some("contenu corrigé".to_owned()),
            latex: None,
            explanation: None,
        };
        let archive = ArchiveQuestionInput {
            question_reference: "question-1".to_owned(),
            course_reference: Some("course-1".to_owned()),
        };

        macro_rules! strict_round_trip {
            ($value:expr, $ty:ty) => {{
                let encoded = serde_json::to_vec(&$value)?;
                let decoded: $ty = serde_json::from_slice(&encoded)?;
                assert_eq!(decoded, $value);
            }};
        }
        strict_round_trip!(accept, DecideTopicSuggestionInput);
        strict_round_trip!(review, ReviewDigestItemInput);
        strict_round_trip!(edit, EditDigestItemInput);
        strict_round_trip!(archive, ArchiveQuestionInput);

        assert!(
            serde_json::from_str::<DecideTopicSuggestionInput>(
                r#"{"suggestion_reference":"s-1","decision":"accept","extra":true}"#
            )
            .is_err()
        );
        assert!(serde_json::from_str::<ReviewDigestItemInput>(
            r#"{"run_reference":"r-1","item_id":"i-1","decision":"approve","reason":null,"extra":true}"#
        )
        .is_err());
        assert!(serde_json::from_str::<EditDigestItemInput>(
            r#"{"run_reference":"r-1","item_id":"i-1","content":null,"latex":null,"explanation":null,"extra":true}"#
        )
        .is_err());
        assert!(
            serde_json::from_str::<ArchiveQuestionInput>(
                r#"{"question_reference":"q-1","course_reference":null,"extra":true}"#
            )
            .is_err()
        );
        let payload = QuestionPayload::new(
            QuestionType::TrueFalse,
            "La terre tourne autour du soleil ?",
            vec![
                QuestionOption::new("true", "Vrai", true)?,
                QuestionOption::new("false", "Faux", false)?,
            ],
            "La Terre orbite autour du Soleil.",
            vec![TopicId::new()],
            vec![QuestionEvidence::new(MaterialId::new(), Some(1), None, None, None)?],
        )?;
        let create = CreateQuestionDraftInput {
            payload: payload.clone(),
            course_reference: Some("course-1".to_owned()),
        };
        let revise = ReviseQuestionInput {
            question_reference: "question-1".to_owned(),
            payload,
            course_reference: Some("course-1".to_owned()),
        };
        strict_round_trip!(create, CreateQuestionDraftInput);
        strict_round_trip!(revise, ReviseQuestionInput);

        let mut create_with_unknown = serde_json::to_value(&create)?;
        create_with_unknown["unexpected"] = serde_json::Value::Bool(true);
        assert!(serde_json::from_value::<CreateQuestionDraftInput>(create_with_unknown).is_err());
        let mut revise_with_unknown = serde_json::to_value(&revise)?;
        revise_with_unknown["unexpected"] = serde_json::Value::Bool(true);
        assert!(serde_json::from_value::<ReviseQuestionInput>(revise_with_unknown).is_err());

        // Quiz inputs test
        let start_quiz = StartQuizInput {
            course_reference: Some("course-1".to_owned()),
            topic_references: vec!["topic-1".to_owned()],
            resource_references: vec!["material-1".to_owned()],
            count: 5,
            minimum_repeat_interval_days: 7,
        };
        let show_quiz = ShowQuizSessionInput { session_reference: "quiz-session-1".to_owned() };
        let answer_quiz = AnswerQuizInput {
            session_reference: "quiz-session-1".to_owned(),
            question_id: "q-1".to_owned(),
            version_id: "v-1".to_owned(),
            selected_option_ids: vec!["opt-1".to_owned()],
            elapsed_ms: Some(1500),
        };
        let finish_quiz = FinishQuizInput { session_reference: "quiz-session-1".to_owned() };
        let abandon_quiz = AbandonQuizInput { session_reference: "quiz-session-1".to_owned() };
        strict_round_trip!(start_quiz, StartQuizInput);
        strict_round_trip!(show_quiz, ShowQuizSessionInput);
        strict_round_trip!(answer_quiz, AnswerQuizInput);
        strict_round_trip!(finish_quiz, FinishQuizInput);
        strict_round_trip!(abandon_quiz, AbandonQuizInput);

        assert!(serde_json::from_str::<StartQuizInput>(
            r#"{"course_reference":null,"topic_references":[],"count":5,"minimum_repeat_interval_days":7,"unexpected":true}"#
        ).is_err());
        assert!(serde_json::from_str::<AnswerQuizInput>(
            r#"{"session_reference":"s","question_id":"q","version_id":"v","selected_option_ids":[],"elapsed_ms":null,"extra":1}"#
        ).is_err());

        // Review iteration inputs test
        let start_topic_rev = StartTopicSuggestionReviewInput {
            session_reference: Some("session-1".to_owned()),
            course_reference: None,
        };
        let start_digest_rev =
            StartDigestReviewIterationInput { run_reference: "run-1".to_owned() };
        let choose_item = ChooseReviewItemInput {
            item_reference: "item-1".to_owned(),
            option_key: "approve".to_owned(),
            payload: Some(serde_json::json!({"note": "ok"})),
        };
        let respond_item = RespondReviewItemInput {
            item_reference: "item-1".to_owned(),
            response: "comment".to_owned(),
        };
        let correct_item = CorrectReviewItemInput {
            item_reference: "item-1".to_owned(),
            content: Some("new text".to_owned()),
            latex: None,
            explanation: None,
        };
        let choose_all = ChooseAllReviewItemsInput { option_key: "approve".to_owned() };
        let reopen_rev = ReopenReviewIterationInput { item_reference: Some("item-1".to_owned()) };
        strict_round_trip!(start_topic_rev, StartTopicSuggestionReviewInput);
        strict_round_trip!(start_digest_rev, StartDigestReviewIterationInput);
        strict_round_trip!(choose_item, ChooseReviewItemInput);
        strict_round_trip!(respond_item, RespondReviewItemInput);
        strict_round_trip!(correct_item, CorrectReviewItemInput);
        strict_round_trip!(choose_all, ChooseAllReviewItemsInput);
        strict_round_trip!(reopen_rev, ReopenReviewIterationInput);

        assert!(
            serde_json::from_str::<StartDigestReviewIterationInput>(
                r#"{"run_reference":"r","extra":true}"#
            )
            .is_err()
        );

        // Topics and Materials mutation inputs test
        let create_topic = CreateTopicInput {
            name: "Topic A".to_owned(),
            course_reference: Some("course-1".to_owned()),
            parent_reference: None,
            aliases: vec!["A".to_owned()],
            description: Some("desc".to_owned()),
        };
        let rename_topic = RenameTopicInput {
            topic_reference: "topic-1".to_owned(),
            name: "New Name".to_owned(),
            course_reference: None,
        };
        let merge_topics = MergeTopicsInput {
            source_reference: "topic-src".to_owned(),
            target_reference: "topic-dst".to_owned(),
            course_reference: None,
        };
        let relate_topics = RelateTopicsInput {
            source_reference: "topic-src".to_owned(),
            target_reference: "topic-dst".to_owned(),
            relation_kind: TopicRelationKind::PrerequisiteOf,
            course_reference: None,
        };
        let attach_topic_session = AttachTopicToSessionInput {
            topic_reference: "topic-1".to_owned(),
            session_reference: "session-1".to_owned(),
        };
        let detach_topic_session = DetachTopicFromSessionInput {
            topic_reference: "topic-1".to_owned(),
            session_reference: "session-1".to_owned(),
        };
        let attach_topic_material = AttachTopicToMaterialInput {
            topic_reference: "topic-1".to_owned(),
            material_reference: "mat-1".to_owned(),
        };
        let detach_topic_material = DetachTopicFromMaterialInput {
            topic_reference: "topic-1".to_owned(),
            material_reference: "mat-1".to_owned(),
        };
        let link_material = LinkMaterialInput {
            material_reference: "mat-1".to_owned(),
            session_references: vec!["s-1".to_owned()],
        };
        let unlink_material = UnlinkMaterialInput {
            material_reference: "mat-1".to_owned(),
            session_reference: "s-1".to_owned(),
        };
        let remove_material = RemoveMaterialInput { material_reference: "mat-1".to_owned() };
        strict_round_trip!(create_topic, CreateTopicInput);
        strict_round_trip!(rename_topic, RenameTopicInput);
        strict_round_trip!(merge_topics, MergeTopicsInput);
        strict_round_trip!(relate_topics, RelateTopicsInput);
        strict_round_trip!(attach_topic_session, AttachTopicToSessionInput);
        strict_round_trip!(detach_topic_session, DetachTopicFromSessionInput);
        strict_round_trip!(attach_topic_material, AttachTopicToMaterialInput);
        strict_round_trip!(detach_topic_material, DetachTopicFromMaterialInput);
        strict_round_trip!(link_material, LinkMaterialInput);
        strict_round_trip!(unlink_material, UnlinkMaterialInput);
        strict_round_trip!(remove_material, RemoveMaterialInput);

        assert!(serde_json::from_str::<CreateTopicInput>(
            r#"{"name":"T","course_reference":null,"parent_reference":null,"aliases":[],"description":null,"unexpected":1}"#
        ).is_err());
        assert!(serde_json::from_str::<RelateTopicsInput>(
            r#"{"source_reference":"s","target_reference":"t","relation_kind":"prerequisite","course_reference":null,"extra":1}"#
        ).is_err());
        assert!(
            serde_json::from_str::<LinkMaterialInput>(
                r#"{"material_reference":"m","session_references":[],"extra":1}"#
            )
            .is_err()
        );

        Ok(())
    }

    #[test]
    fn review_iteration_inputs_are_strict_and_round_trip() -> Result<(), serde_json::Error> {
        let start_questions =
            StartQuestionReviewIterationInput { course_reference: Some("course-1".to_owned()) };
        let current = CurrentReviewIterationInput {};
        let history = ListReviewIterationHistoryInput { limit: 25 };

        let encoded = serde_json::to_vec(&start_questions)?;
        let decoded: StartQuestionReviewIterationInput = serde_json::from_slice(&encoded)?;
        assert_eq!(decoded, start_questions);

        let encoded = serde_json::to_vec(&current)?;
        let decoded: CurrentReviewIterationInput = serde_json::from_slice(&encoded)?;
        assert_eq!(decoded, current);

        let encoded = serde_json::to_vec(&history)?;
        let decoded: ListReviewIterationHistoryInput = serde_json::from_slice(&encoded)?;
        assert_eq!(decoded, history);

        assert!(
            serde_json::from_str::<StartQuestionReviewIterationInput>(
                r#"{"course_reference":null,"extra":true}"#
            )
            .is_err()
        );
        assert!(serde_json::from_str::<CurrentReviewIterationInput>(r#"{"extra":true}"#).is_err());
        assert!(
            serde_json::from_str::<ListReviewIterationHistoryInput>(r#"{"limit":25,"extra":true}"#)
                .is_err()
        );
        Ok(())
    }
}
#[cfg(test)]
mod read_contract_tests {
    use super::*;

    #[test]
    fn academic_resource_and_question_read_inputs_are_strict_and_round_trip()
    -> Result<(), serde_json::Error> {
        let session = ShowSessionInput { session_reference: "session-1".to_owned() };
        let materials = ListMaterialsInput {
            course_reference: Some("course-1".to_owned()),
            session_reference: None,
        };
        let archived_materials = ListArchivedMaterialsInput {
            course_reference: None,
            session_reference: Some("session-1".to_owned()),
        };
        let material = ShowMaterialInput { material_reference: "material-1".to_owned() };
        let relations = ListTopicRelationsInput {
            topic_reference: "topic-1".to_owned(),
            course_reference: None,
        };
        let question = ShowQuestionInput {
            question_reference: "question-1".to_owned(),
            course_reference: Some("course-1".to_owned()),
        };
        let versions = ListQuestionVersionsInput {
            question_reference: "question-1".to_owned(),
            course_reference: None,
        };

        macro_rules! round_trip {
            ($value:expr, $ty:ty) => {{
                let encoded = serde_json::to_vec(&$value)?;
                let decoded: $ty = serde_json::from_slice(&encoded)?;
                assert_eq!(decoded, $value);
            }};
        }

        round_trip!(session, ShowSessionInput);
        round_trip!(materials, ListMaterialsInput);
        round_trip!(archived_materials, ListArchivedMaterialsInput);
        round_trip!(material, ShowMaterialInput);
        round_trip!(relations, ListTopicRelationsInput);
        round_trip!(question, ShowQuestionInput);
        round_trip!(versions, ListQuestionVersionsInput);

        assert!(
            serde_json::from_str::<ListMaterialsInput>(
                r#"{"course_reference":null,"session_reference":null,"unexpected":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ListArchivedMaterialsInput>(
                r#"{"course_reference":null,"session_reference":null,"unexpected":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ShowMaterialInput>(
                r#"{"material_reference":"m-1","unexpected":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ListTopicRelationsInput>(
                r#"{"topic_reference":"t-1","course_reference":null,"unexpected":true}"#
            )
            .is_err()
        );
        Ok(())
    }
}
