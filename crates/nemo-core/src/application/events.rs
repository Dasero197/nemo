//! Événements communs des opérations longues et leurs variantes.

use super::{ApplicationFailure, InteractionRequest};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

/// Événement commun pour les opérations longues et les traitements IA.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OperationEvent {
    pub operation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_operation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// Numéro strictement croissant dans le cycle de vie d'une opération (commence à 1).
    #[serde(default)]
    pub sequence: u64,
    /// Horodatage Unix en millisecondes, destiné à l'affichage et à la corrélation inter-adaptateurs.
    #[serde(default)]
    pub occurred_at_unix_ms: u64,
    pub kind: OperationEventKind,
}

impl OperationEvent {
    /// Construit un événement horodaté. Le producteur reste responsable de fournir une
    /// séquence strictement croissante pour une même `operation_id`.
    #[must_use]
    pub fn new(
        operation_id: impl Into<String>,
        ai_operation_id: Option<String>,
        run_id: Option<String>,
        sequence: u64,
        kind: OperationEventKind,
    ) -> Self {
        let occurred_at_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX));
        Self {
            operation_id: operation_id.into(),
            ai_operation_id,
            run_id,
            sequence,
            occurred_at_unix_ms,
            kind,
        }
    }

    /// Retourne une copie dont les champs textuels susceptibles de contenir des secrets sont masqués.
    #[must_use]
    pub fn redacted(&self) -> Self {
        let mut event = self.clone();
        match &mut event.kind {
            OperationEventKind::Started | OperationEventKind::Completed => {}
            OperationEventKind::StepStarted { step } => {
                *step = crate::redact_secrets(step);
            }
            OperationEventKind::Progress { message, .. }
            | OperationEventKind::Informational { message }
            | OperationEventKind::Warning { message }
            | OperationEventKind::Error { message } => {
                *message = crate::redact_secrets(message);
            }
            OperationEventKind::IntermediateResult { name } => {
                *name = crate::redact_secrets(name);
            }
            OperationEventKind::InteractionRequested(request) => {
                request.prompt = crate::redact_secrets(&request.prompt);
                request.options =
                    request.options.iter().map(|option| crate::redact_secrets(option)).collect();
            }
            OperationEventKind::Failed { failure } => {
                failure.message = crate::redact_secrets(&failure.message);
            }
        }
        event
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OperationEventKind {
    Started,
    StepStarted {
        step: String,
    },
    Progress {
        percent: Option<u8>,
        message: String,
    },
    Informational {
        message: String,
    },
    Warning {
        message: String,
    },
    /// Diagnostic non terminal émis pendant l'exécution.
    Error {
        message: String,
    },
    IntermediateResult {
        name: String,
    },
    InteractionRequested(InteractionRequest),
    /// Événement terminal contenant l'échec applicatif public et non sensible.
    Failed {
        failure: ApplicationFailure,
    },
    /// Événement terminal émis uniquement après la réussite du cas d'utilisation.
    Completed,
}

impl OperationEventKind {
    /// Indique si l'événement ferme le cycle de vie de l'opération.
    #[must_use]
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Failed { .. } | Self::Completed)
    }
}

pub type OperationEventCallback<'a> = dyn FnMut(OperationEvent) + 'a;
