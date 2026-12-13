//! Demandes d'interaction et actions utilisateur typées des opérations.

use serde::{Deserialize, Serialize};

/// Demande d'interaction que toute interface peut rendre avec ses propres composants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InteractionRequest {
    pub id: String,
    pub kind: InteractionKind,
    pub prompt: String,
    pub options: Vec<String>,
}

impl InteractionRequest {
    /// Vérifie qu'une réponse correspond à cette demande et à ses choix autorisés.
    #[must_use]
    pub fn accepts_action(&self, action: &OperationAction) -> bool {
        match (&self.kind, action) {
            (InteractionKind::Confirmation, OperationAction::Confirm { request_id, .. }) => {
                request_id == &self.id
            }
            (InteractionKind::Choice, OperationAction::Choose { request_id, selected }) => {
                request_id == &self.id && self.options.iter().any(|option| option == selected)
            }
            (InteractionKind::Text, OperationAction::Text { request_id, .. }) => {
                request_id == &self.id
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InteractionKind {
    Confirmation,
    Choice,
    Text,
}

/// Actions utilisateur typées retournées par une interface à une opération active.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationAction {
    Confirm { request_id: String, accepted: bool },
    Choose { request_id: String, selected: String },
    Text { request_id: String, value: String },
    Pause,
    Resume,
    Cancel,
}
