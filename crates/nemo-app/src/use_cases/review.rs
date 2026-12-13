//! Entrées des cas d'usage des itérations de revue génériques.

use serde::{Deserialize, Serialize};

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
