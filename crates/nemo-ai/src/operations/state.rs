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

    pub(super) fn transition_to(self, next: Self) -> Result<Self, AiStorageError> {
        if self == next || self.can_transition_to(next) {
            Ok(next)
        } else {
            Err(AiStorageError::Conflict(format!(
                "transition d'état d'opération IA interdite : {self:?} -> {next:?}"
            )))
        }
    }
}
