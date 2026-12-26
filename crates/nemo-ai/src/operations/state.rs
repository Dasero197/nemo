//! États du cycle de vie d'une opération IA et leurs transitions.

use serde::{Deserialize, Serialize};

use crate::AiStorageError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiOperationState {
    Created,
    Preparing,
    Generating,
    Generated,
    Parsing,
    Validating,
    Validated,
    Completed,
    ValidationFailed,
    Interrupted,
    RepairPending,
    RetryPending,
    Failed,
}

impl AiOperationState {
    pub(super) fn can_transition_to(self, next: Self) -> bool {
        use AiOperationState::{
            Completed, Created, Failed, Generated, Generating, Interrupted, Parsing, Preparing,
            RepairPending, RetryPending, Validated, Validating, ValidationFailed,
        };

        matches!(
            (self, next),
            (Created, Preparing | Failed | Interrupted)
                | (Preparing, Generating | Failed | Interrupted)
                | (Generating, Generated | Failed | Interrupted)
                | (Generated, Parsing | RetryPending | Failed | Interrupted)
                | (Parsing, Validating | ValidationFailed | Failed | Interrupted)
                | (Validating, Validated | ValidationFailed | Failed | Interrupted)
                | (Validated, Completed | RepairPending | RetryPending | Failed)
                | (ValidationFailed, RepairPending | RetryPending | Failed | Interrupted)
                | (Interrupted, Preparing | RetryPending | Failed)
                | (RepairPending, RetryPending | Failed)
                | (
                    RetryPending,
                    Preparing | Generating | Parsing | Validating | Failed | Interrupted
                )
                | (Failed, RetryPending)
        )
    }

    /// Libellé français de l'état, pour les messages destinés à l'utilisateur.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Created => "créée",
            Self::Preparing => "en préparation",
            Self::Generating => "en génération",
            Self::Generated => "générée",
            Self::Parsing => "en lecture de la réponse",
            Self::Validating => "en validation",
            Self::Validated => "validée",
            Self::Completed => "terminée",
            Self::ValidationFailed => "validation échouée",
            Self::Interrupted => "interrompue",
            Self::RepairPending => "réparation en attente",
            Self::RetryPending => "nouvelle tentative en attente",
            Self::Failed => "échouée",
        }
    }

    pub(super) fn transition_to(self, next: Self) -> Result<Self, AiStorageError> {
        if self == next || self.can_transition_to(next) {
            Ok(next)
        } else {
            Err(AiStorageError::Conflict(format!(
                "transition d'état d'opération IA interdite : {} -> {}",
                self.label(),
                next.label()
            )))
        }
    }
}

#[cfg(test)]
mod label_tests {
    use super::AiOperationState;

    #[test]
    fn the_transition_refusal_speaks_french_not_rust_debug() {
        let message = AiOperationState::Completed
            .transition_to(AiOperationState::Generating)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        assert!(message.contains("terminée") && message.contains("en génération"), "{message}");
        assert!(!message.contains("Completed") && !message.contains("Generating"), "{message}");
    }
}
