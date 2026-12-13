//! Entrées des cas d'usage sur les questions : lecture, révision, génération et cumul.

use nemo_domain::{QuestionPayload, QuestionState};
use serde::{Deserialize, Serialize};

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

/// Entrée pour accumuler les questions validées depuis plusieurs runs d'une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccumulateQuestionsInput {
    pub session_reference: String,
    /// Si vide, utilise tous les runs de la séance.
    pub run_references: Vec<String>,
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

/// Entrée de démarrage d'une itération de revue pour les versions de questions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartQuestionReviewIterationInput {
    pub course_reference: Option<String>,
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

/// Entrée de comparaison locale des formulations de questions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompareQuestionFormulationsInput {
    pub course_reference: Option<String>,
    pub limit: usize,
}
