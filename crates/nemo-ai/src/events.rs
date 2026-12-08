//! Événements d'exécution IA indépendants de la CLI et des interfaces graphiques.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiEventKind {
    OperationStarted,
    StageStarted,
    RequestQueued,
    RequestStarted,
    CheckpointReused,
    CheckpointSaved,
    Progress,
    StageCompleted,
    OperationCompleted,
    OperationInterrupted,
    OperationFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiEvent {
    pub operation_id: String,
    pub kind: AiEventKind,
    pub stage: Option<String>,
    pub unit_id: Option<String>,
    pub completed_units: Option<u64>,
    pub total_units: Option<u64>,
    pub provider_profile_id: Option<String>,
    pub model: Option<String>,
    pub retry_after_ms: Option<u64>,
    pub message: Option<String>,
}

pub trait AiEventSink: Send + Sync {
    fn emit(&self, event: AiEvent);
}

#[derive(Debug, Clone, Copy, Default)]
pub struct NoopAiEventSink;

impl AiEventSink for NoopAiEventSink {
    fn emit(&self, _event: AiEvent) {}
}
