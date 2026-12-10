//! Événements d'exécution IA indépendants de la CLI et des interfaces graphiques.
//!
//! Contrat de compatibilité : `schema_version` change uniquement lors d'une
//! modification incompatible. Les consommateurs doivent ignorer les champs et les
//! types d'événements inconnus ; c'est pourquoi la désérialisation accepte des
//! champs supplémentaires et `kind` dispose d'une variante `Unknown`.
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Version du format sérialisé de [`AiEvent`].
pub const AI_EVENT_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiEventKind {
    OperationStarted,
    StageStarted,
    /// Un appel fournisseur part réellement (quotas réservés).
    RequestStarted,
    /// Attente effective imposée par une limite locale (RPM, TPM, jour,
    /// concurrence ou cooldown). `quota` et `wait_ms` décrivent l'attente.
    QuotaWait,
    /// Une nouvelle tentative est programmée après un échec transitoire.
    RetryScheduled,
    /// Bascule vers la route fournisseur suivante de la chaîne fallback.
    FallbackSwitched,
    CheckpointReused,
    CheckpointSaved,
    Progress,
    StageCompleted,
    OperationCompleted,
    /// Arrêt volontaire (annulation) ; l'opération reste reprenable.
    OperationInterrupted,
    OperationFailed,
    /// Type émis par une version plus récente de Nemo.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiEvent {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// Numéro croissant au sein d'une exécution, à partir de 1. Il repart à 1 à
    /// chaque reprise : le couple (`execution`, `sequence`) ordonne tous les
    /// événements d'une opération.
    #[serde(default)]
    pub sequence: u64,
    /// Numéro de l'exécution de l'opération (1 pour la première, puis reprises).
    #[serde(default)]
    pub execution: Option<u32>,
    pub occurred_at: DateTime<Utc>,
    pub operation_id: String,
    /// Type métier de l'opération (ex. `digest`).
    #[serde(default)]
    pub operation_type: Option<String>,
    pub kind: AiEventKind,
    #[serde(default)]
    pub stage: Option<String>,
    #[serde(default)]
    pub unit_id: Option<String>,
    #[serde(default)]
    pub completed_units: Option<u64>,
    #[serde(default)]
    pub total_units: Option<u64>,
    #[serde(default)]
    pub provider_profile_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// Délai avant la prochaine tentative (`retry_scheduled`) ou durée d'attente
    /// estimée (`quota_wait`).
    #[serde(default)]
    pub retry_after_ms: Option<u64>,
    /// Limite à l'origine d'une attente : `rpm`, `tpm`, `requests_per_day`,
    /// `tokens_per_day`, `concurrency` ou `cooldown`.
    #[serde(default)]
    pub quota: Option<String>,
    /// Code ou message court, jamais de secret ni de corps de réponse fournisseur.
    #[serde(default)]
    pub message: Option<String>,
}

fn default_schema_version() -> u32 {
    AI_EVENT_SCHEMA_VERSION
}

impl AiEvent {
    /// Crée un événement minimal ; les champs optionnels sont renseignés ensuite.
    #[must_use]
    pub fn new(operation_id: impl Into<String>, kind: AiEventKind) -> Self {
        Self {
            schema_version: AI_EVENT_SCHEMA_VERSION,
            sequence: 0,
            execution: None,
            occurred_at: Utc::now(),
            operation_id: operation_id.into(),
            operation_type: None,
            kind,
            stage: None,
            unit_id: None,
            completed_units: None,
            total_units: None,
            provider_profile_id: None,
            model: None,
            retry_after_ms: None,
            quota: None,
            message: None,
        }
    }
}

pub trait AiEventSink: Send + Sync {
    fn emit(&self, event: AiEvent);
}

#[derive(Debug, Clone, Copy, Default)]
pub struct NoopAiEventSink;

impl AiEventSink for NoopAiEventSink {
    fn emit(&self, _event: AiEvent) {}
}

/// Numérote les événements d'une exécution et y ajoute le type d'opération
/// et le numéro d'exécution avant de les transmettre.
pub(crate) struct SequencedEventSink<'a> {
    inner: &'a dyn AiEventSink,
    next: AtomicU64,
    operation_type: &'a str,
    execution: u32,
}

impl<'a> SequencedEventSink<'a> {
    pub(crate) fn new(inner: &'a dyn AiEventSink, operation_type: &'a str, execution: u32) -> Self {
        Self { inner, next: AtomicU64::new(1), operation_type, execution }
    }
}

impl AiEventSink for SequencedEventSink<'_> {
    fn emit(&self, mut event: AiEvent) {
        event.sequence = self.next.fetch_add(1, Ordering::Relaxed);
        event.execution = Some(self.execution);
        event.operation_type = Some(self.operation_type.to_owned());
        self.inner.emit(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Les noms sérialisés forment le contrat des clients : ils ne changent pas.
    #[test]
    fn every_event_kind_has_a_stable_snake_case_name() -> Result<(), serde_json::Error> {
        let expected = [
            (AiEventKind::OperationStarted, "operation_started"),
            (AiEventKind::StageStarted, "stage_started"),
            (AiEventKind::RequestStarted, "request_started"),
            (AiEventKind::QuotaWait, "quota_wait"),
            (AiEventKind::RetryScheduled, "retry_scheduled"),
            (AiEventKind::FallbackSwitched, "fallback_switched"),
            (AiEventKind::CheckpointReused, "checkpoint_reused"),
            (AiEventKind::CheckpointSaved, "checkpoint_saved"),
            (AiEventKind::Progress, "progress"),
            (AiEventKind::StageCompleted, "stage_completed"),
            (AiEventKind::OperationCompleted, "operation_completed"),
            (AiEventKind::OperationInterrupted, "operation_interrupted"),
            (AiEventKind::OperationFailed, "operation_failed"),
        ];
        for (kind, name) in expected {
            assert_eq!(serde_json::to_value(kind)?, serde_json::json!(name));
            assert_eq!(serde_json::from_value::<AiEventKind>(serde_json::json!(name))?, kind);
        }
        Ok(())
    }

    #[test]
    fn events_round_trip_and_tolerate_future_fields_and_kinds() -> Result<(), serde_json::Error> {
        let mut event = AiEvent::new("op", AiEventKind::QuotaWait);
        event.quota = Some("rpm".to_owned());
        event.retry_after_ms = Some(1_500);
        let json = serde_json::to_value(&event)?;
        assert_eq!(json["schema_version"], 1);
        assert_eq!(json["kind"], "quota_wait");
        assert_eq!(serde_json::from_value::<AiEvent>(json)?, event);

        let future = serde_json::json!({
            "schema_version": 1,
            "sequence": 7,
            "occurred_at": "2026-12-10T10:00:00Z",
            "operation_id": "op",
            "kind": "something_new",
            "added_later": true
        });
        let parsed: AiEvent = serde_json::from_value(future)?;
        assert_eq!(parsed.kind, AiEventKind::Unknown);
        assert_eq!(parsed.sequence, 7);
        Ok(())
    }

    #[test]
    fn sequenced_sink_numbers_events_and_tags_type_and_execution() {
        #[derive(Default)]
        struct Collect(std::sync::Mutex<Vec<AiEvent>>);
        impl AiEventSink for Collect {
            fn emit(&self, event: AiEvent) {
                if let Ok(mut events) = self.0.lock() {
                    events.push(event);
                }
            }
        }
        let collect = Collect::default();
        let sink = SequencedEventSink::new(&collect, "digest", 2);
        sink.emit(AiEvent::new("op", AiEventKind::OperationStarted));
        sink.emit(AiEvent::new("op", AiEventKind::OperationCompleted));
        let events = collect.0.lock().map(|values| values.clone()).unwrap_or_default();
        let tags: Vec<_> = events
            .iter()
            .map(|event| (event.sequence, event.execution, event.operation_type.as_deref()))
            .collect();
        assert_eq!(tags, [(1, Some(2), Some("digest")), (2, Some(2), Some("digest"))]);
    }
}
