//! Projection compacte d'un flux d'événements en instantané de progression.

use super::{ApplicationFailure, InteractionRequest, OperationEvent, OperationEventKind};
use serde::{Deserialize, Serialize};

/// État courant dérivé du flux d'événements d'une opération.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationProgressStatus {
    Pending,
    Running,
    WaitingForInput,
    Completed,
    Failed,
}

impl OperationProgressStatus {
    #[must_use]
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed)
    }
}

/// Erreurs détectées lorsqu'un adaptateur applique un événement à un instantané.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OperationSnapshotError {
    #[error("l'événement appartient à l'opération `{actual}`, pas à `{expected}`")]
    OperationMismatch { expected: String, actual: String },
    #[error("événement hors séquence : dernier={last_sequence}, reçu={received}")]
    OutOfOrder { last_sequence: u64, received: u64 },
    #[error("l'opération est déjà dans un état terminal")]
    AlreadyTerminal,
}

/// Projection compacte d'un flux d'événements pour alimenter une interface en temps réel.
/// Elle conserve la corrélation, l'étape, le pourcentage, l'interaction active et l'état final.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationProgressSnapshot {
    pub operation_id: String,
    pub status: OperationProgressStatus,
    pub sequence: u64,
    pub occurred_at_unix_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_operation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_intermediate_result: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interaction: Option<InteractionRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<ApplicationFailure>,
}

impl OperationProgressSnapshot {
    #[must_use]
    pub fn new(operation_id: impl Into<String>) -> Self {
        Self {
            operation_id: operation_id.into(),
            status: OperationProgressStatus::Pending,
            sequence: 0,
            occurred_at_unix_ms: 0,
            ai_operation_id: None,
            run_id: None,
            step: None,
            percent: None,
            message: None,
            last_intermediate_result: None,
            interaction: None,
            failure: None,
        }
    }

    /// Applique exactement un nouvel événement. Les doublons, événements désordonnés,
    /// événements d'une autre opération et événements post-terminaux sont refusés.
    pub fn apply_event(&mut self, event: &OperationEvent) -> Result<(), OperationSnapshotError> {
        if event.operation_id != self.operation_id {
            return Err(OperationSnapshotError::OperationMismatch {
                expected: self.operation_id.clone(),
                actual: event.operation_id.clone(),
            });
        }
        if self.status.is_terminal() {
            return Err(OperationSnapshotError::AlreadyTerminal);
        }
        if event.sequence <= self.sequence {
            return Err(OperationSnapshotError::OutOfOrder {
                last_sequence: self.sequence,
                received: event.sequence,
            });
        }

        self.sequence = event.sequence;
        self.occurred_at_unix_ms = event.occurred_at_unix_ms;
        if event.ai_operation_id.is_some() {
            self.ai_operation_id.clone_from(&event.ai_operation_id);
        }
        if event.run_id.is_some() {
            self.run_id.clone_from(&event.run_id);
        }
        self.interaction = None;
        self.failure = None;

        match &event.kind {
            OperationEventKind::Started => {
                self.status = OperationProgressStatus::Running;
                self.step = None;
                self.percent = None;
                self.message = Some("Opération démarrée".to_owned());
            }
            OperationEventKind::StepStarted { step } => {
                self.status = OperationProgressStatus::Running;
                self.step = Some(step.clone());
                self.message = Some(step.clone());
            }
            OperationEventKind::Progress { percent, message } => {
                self.status = OperationProgressStatus::Running;
                self.percent = *percent;
                self.message = Some(message.clone());
            }
            OperationEventKind::Informational { message }
            | OperationEventKind::Warning { message }
            | OperationEventKind::Error { message } => {
                self.status = OperationProgressStatus::Running;
                self.message = Some(message.clone());
            }
            OperationEventKind::IntermediateResult { name } => {
                self.status = OperationProgressStatus::Running;
                self.last_intermediate_result = Some(name.clone());
                self.message = Some(format!("Résultat intermédiaire disponible : {name}"));
            }
            OperationEventKind::InteractionRequested(request) => {
                self.status = OperationProgressStatus::WaitingForInput;
                self.message = Some(request.prompt.clone());
                self.interaction = Some(request.clone());
            }
            OperationEventKind::Failed { failure } => {
                self.status = OperationProgressStatus::Failed;
                self.message = Some(failure.message.clone());
                self.failure = Some(failure.clone());
            }
            OperationEventKind::Completed => {
                self.status = OperationProgressStatus::Completed;
                self.message = Some("Opération terminée".to_owned());
            }
        }
        Ok(())
    }
}
