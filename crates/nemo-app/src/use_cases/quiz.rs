//! Entrées des cas d'usage de quiz et d'export Anki.

use serde::{Deserialize, Serialize};

/// Entrée de consultation de l'historique des sessions de quiz.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListQuizSessionsInput {
    pub course_reference: Option<String>,
    pub limit: usize,
}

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
