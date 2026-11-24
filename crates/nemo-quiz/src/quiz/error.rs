use super::*;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum QuizError {
    #[error("requête de quiz invalide : {0}")]
    InvalidRequest(String),
    #[error("candidat de quiz invalide : {0}")]
    InvalidCandidate(String),
    #[error("historique de quiz invalide : {0}")]
    InvalidHistory(String),
    #[error("proposition de quiz invalide : {0}")]
    InvalidProposal(String),
    #[error("réponse invalide : {0}")]
    InvalidAnswer(String),
    #[error(
        "la version de réponse pour {question_id} ne correspond pas au plan : attendue {expected}, reçue {received}"
    )]
    VersionMismatch {
        question_id: QuestionId,
        expected: QuestionVersionId,
        received: QuestionVersionId,
    },
}
