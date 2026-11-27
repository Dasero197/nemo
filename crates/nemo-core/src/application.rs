use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

/// Résultat applicatif stable, indépendant du terminal et des adaptateurs graphiques.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApplicationResult<T>
where
    T: Serialize,
{
    pub data: T,
    pub warnings: Vec<String>,
    pub suggestions: Vec<CommandSuggestion>,
    pub partial_errors: Vec<String>,
}

impl<T> ApplicationResult<T>
where
    T: Serialize,
{
    #[must_use]
    pub fn ok(data: T) -> Self {
        Self { data, warnings: Vec::new(), suggestions: Vec::new(), partial_errors: Vec::new() }
    }

    pub fn with_warning(mut self, warning: impl Into<String>) -> Self {
        self.warnings.push(warning.into());
        self
    }

    pub fn with_suggestion(mut self, suggestion: CommandSuggestion) -> Self {
        self.suggestions.push(suggestion);
        self
    }

    /// Ajoute une erreur non bloquante sans transformer le résultat en échec total.
    pub fn with_partial_error(mut self, error: impl Into<String>) -> Self {
        self.partial_errors.push(error.into());
        self
    }

    /// Indique qu'au moins une partie du traitement n'a pas pu être terminée.
    #[must_use]
    pub fn is_partial(&self) -> bool {
        !self.partial_errors.is_empty()
    }
}

/// Échec applicatif normalisé pour les adaptateurs qui ne consomment pas `AppError`.
///
/// `message` est volontairement générique : les détails internes peuvent contenir des
/// chemins locaux ou des informations de configuration et restent dans l'erreur native.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{message}")]
#[serde(deny_unknown_fields)]
pub struct ApplicationFailure {
    pub code: String,
    pub message: String,
    /// `None` signifie que la possibilité d'une reprise n'a pas été déterminée.
    pub retryable: Option<bool>,
}

impl ApplicationFailure {
    #[must_use]
    pub fn new(
        code: impl Into<String>,
        message: impl Into<String>,
        retryable: Option<bool>,
    ) -> Self {
        Self { code: code.into(), message: message.into(), retryable }
    }
}

/// Suggestion de commande suivante : elle doit être présentée, jamais exécutée automatiquement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandSuggestion {
    pub command: String,
    pub description: String,
}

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

/// Limites par défaut du journal d'événements conservé en mémoire.
pub const DEFAULT_OPERATION_JOURNAL_MAX_OPERATIONS: usize = 128;
pub const DEFAULT_OPERATION_JOURNAL_EVENTS_PER_OPERATION: usize = 256;

/// Lot d'événements retourné lors d'une reprise de flux.
/// `history_gap` indique que le curseur demandé précède le plus ancien événement conservé ;
/// le snapshot courant permet alors de se resynchroniser sans inventer les événements perdus.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationEventBatch {
    pub snapshot: OperationProgressSnapshot,
    pub events: Vec<OperationEvent>,
    pub requested_after_sequence: u64,
    pub oldest_available_sequence: Option<u64>,
    pub latest_sequence: u64,
    pub history_gap: bool,
}

/// Erreurs du journal borné des événements d'opération.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OperationEventJournalError {
    #[error("les limites du journal doivent être strictement positives")]
    InvalidCapacity,
    #[error("l'identifiant d'opération ne peut pas être vide")]
    EmptyOperationId,
    #[error("l'opération `{operation_id}` est déjà enregistrée dans le journal")]
    OperationAlreadyExists { operation_id: String },
    #[error("le premier événement d'une opération doit être Started avec la séquence 1")]
    FirstEventMustBeStarted,
    #[error("séquence d'événement invalide : attendue={expected}, reçue={received}")]
    SequenceGap { expected: u64, received: u64 },
    #[error("le journal est plein et aucune opération terminée ne peut être évincée")]
    CapacityReached,
    #[error("opération inconnue dans le journal : `{operation_id}`")]
    OperationNotFound { operation_id: String },
    #[error("curseur supérieur à la dernière séquence : dernière={latest}, demandée={requested}")]
    CursorAhead { latest: u64, requested: u64 },
    #[error(transparent)]
    Snapshot(#[from] OperationSnapshotError),
    #[error("le verrou du journal est empoisonné")]
    LockPoisoned,
}

#[derive(Debug)]
struct OperationEventHistory {
    snapshot: OperationProgressSnapshot,
    events: VecDeque<OperationEvent>,
}

#[derive(Debug, Default)]
struct OperationEventJournalState {
    operations: BTreeMap<String, OperationEventHistory>,
    insertion_order: VecDeque<String>,
}

/// Journal thread-safe et borné pour reprendre un flux de progression après reconnexion.
///
/// Les événements sont conservés par opération dans l'ordre de séquence. Lorsqu'une nouvelle
/// opération arrive à capacité, seule une opération déjà terminale peut être évincée ; une
/// opération active n'est jamais supprimée pour libérer de la place.
#[derive(Debug, Clone)]
pub struct OperationEventJournal {
    state: Arc<Mutex<OperationEventJournalState>>,
    max_operations: usize,
    max_events_per_operation: usize,
}

impl Default for OperationEventJournal {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(OperationEventJournalState::default())),
            max_operations: DEFAULT_OPERATION_JOURNAL_MAX_OPERATIONS,
            max_events_per_operation: DEFAULT_OPERATION_JOURNAL_EVENTS_PER_OPERATION,
        }
    }
}

impl OperationEventJournal {
    /// Crée un journal avec des limites explicites, toutes deux strictement positives.
    pub fn with_limits(
        max_operations: usize,
        max_events_per_operation: usize,
    ) -> Result<Self, OperationEventJournalError> {
        if max_operations == 0 || max_events_per_operation == 0 {
            return Err(OperationEventJournalError::InvalidCapacity);
        }
        Ok(Self {
            state: Arc::new(Mutex::new(OperationEventJournalState::default())),
            max_operations,
            max_events_per_operation,
        })
    }

    /// Réserve une entrée avant le démarrage d'une opération.
    /// Cette réservation permet à un runner de vérifier la capacité du journal avant tout effet métier.
    pub fn prepare(
        &self,
        operation_id: impl Into<String>,
    ) -> Result<(), OperationEventJournalError> {
        let operation_id = operation_id.into();
        if operation_id.trim().is_empty() {
            return Err(OperationEventJournalError::EmptyOperationId);
        }
        let mut state = self.state.lock().map_err(|_| OperationEventJournalError::LockPoisoned)?;
        Self::reserve_operation(&mut state, operation_id, self.max_operations)
    }

    fn reserve_operation(
        state: &mut OperationEventJournalState,
        operation_id: String,
        max_operations: usize,
    ) -> Result<(), OperationEventJournalError> {
        if state.operations.contains_key(&operation_id) {
            return Err(OperationEventJournalError::OperationAlreadyExists { operation_id });
        }
        if state.operations.len() >= max_operations {
            let evictable = state
                .insertion_order
                .iter()
                .find(|candidate| {
                    state
                        .operations
                        .get(*candidate)
                        .is_some_and(|history| history.snapshot.status.is_terminal())
                })
                .cloned();
            let Some(evictable) = evictable else {
                return Err(OperationEventJournalError::CapacityReached);
            };
            let _ = state.operations.remove(&evictable);
            state.insertion_order.retain(|candidate| candidate != &evictable);
        }

        let _ = state.operations.insert(
            operation_id.clone(),
            OperationEventHistory {
                snapshot: OperationProgressSnapshot::new(operation_id.clone()),
                events: VecDeque::new(),
            },
        );
        state.insertion_order.push_back(operation_id);
        Ok(())
    }

    /// Enregistre un événement et retourne le snapshot mis à jour.
    /// Le premier événement doit être `Started` avec la séquence 1 ; les suivants doivent être
    /// strictement contigus afin que le journal puisse détecter toute perte à l'écriture.
    pub fn record(
        &self,
        event: OperationEvent,
    ) -> Result<OperationProgressSnapshot, OperationEventJournalError> {
        let event = event.redacted();
        if event.operation_id.trim().is_empty() {
            return Err(OperationEventJournalError::EmptyOperationId);
        }

        let mut state = self.state.lock().map_err(|_| OperationEventJournalError::LockPoisoned)?;

        if !state.operations.contains_key(&event.operation_id) {
            if event.sequence != 1 || !matches!(&event.kind, OperationEventKind::Started) {
                return Err(OperationEventJournalError::FirstEventMustBeStarted);
            }
            Self::reserve_operation(&mut state, event.operation_id.clone(), self.max_operations)?;
        }

        let history = state.operations.get_mut(&event.operation_id).ok_or_else(|| {
            OperationEventJournalError::OperationNotFound {
                operation_id: event.operation_id.clone(),
            }
        })?;
        if history.snapshot.sequence == 0
            && (event.sequence != 1 || !matches!(&event.kind, OperationEventKind::Started))
        {
            return Err(OperationEventJournalError::FirstEventMustBeStarted);
        }
        let expected = history.snapshot.sequence.saturating_add(1);
        if event.sequence != expected {
            return Err(OperationEventJournalError::SequenceGap {
                expected,
                received: event.sequence,
            });
        }
        history.snapshot.apply_event(&event)?;
        history.events.push_back(event);
        while history.events.len() > self.max_events_per_operation {
            let _ = history.events.pop_front();
        }
        Ok(history.snapshot.clone())
    }

    /// Retourne le snapshot courant d'une opération connue.
    pub fn snapshot(
        &self,
        operation_id: &str,
    ) -> Result<OperationProgressSnapshot, OperationEventJournalError> {
        let state = self.state.lock().map_err(|_| OperationEventJournalError::LockPoisoned)?;
        state.operations.get(operation_id).map(|history| history.snapshot.clone()).ok_or_else(
            || OperationEventJournalError::OperationNotFound {
                operation_id: operation_id.to_owned(),
            },
        )
    }

    /// Retourne les événements postérieurs au curseur et le snapshot de resynchronisation.
    /// `history_gap` vaut `true` lorsque des événements antérieurs au plus ancien conservé
    /// ont déjà été évincés ; l'appelant doit alors remplacer son état local par `snapshot`.
    pub fn events_after(
        &self,
        operation_id: &str,
        after_sequence: u64,
    ) -> Result<OperationEventBatch, OperationEventJournalError> {
        let state = self.state.lock().map_err(|_| OperationEventJournalError::LockPoisoned)?;
        let history = state.operations.get(operation_id).ok_or_else(|| {
            OperationEventJournalError::OperationNotFound { operation_id: operation_id.to_owned() }
        })?;
        let latest_sequence = history.snapshot.sequence;
        if after_sequence > latest_sequence {
            return Err(OperationEventJournalError::CursorAhead {
                latest: latest_sequence,
                requested: after_sequence,
            });
        }
        let oldest_available_sequence = history.events.front().map(|event| event.sequence);
        let history_gap = oldest_available_sequence
            .is_some_and(|oldest| after_sequence.saturating_add(1) < oldest);
        let events = history
            .events
            .iter()
            .filter(|event| event.sequence > after_sequence)
            .cloned()
            .collect();

        Ok(OperationEventBatch {
            snapshot: history.snapshot.clone(),
            events,
            requested_after_sequence: after_sequence,
            oldest_available_sequence,
            latest_sequence,
            history_gap,
        })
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

#[cfg(test)]
mod tests {
    use super::{
        ApplicationResult, InteractionKind, InteractionRequest, OperationAction, OperationEvent,
        OperationEventKind,
    };

    #[test]
    fn application_result_tracks_partial_failures() {
        let result = ApplicationResult::ok(7_u8).with_partial_error("source indisponible");
        assert!(result.is_partial());
        assert_eq!(result.partial_errors, vec!["source indisponible"]);
    }

    #[test]
    fn choice_interaction_rejects_unknown_request_ids_and_options() {
        let request = InteractionRequest {
            id: "question-1".to_owned(),
            kind: InteractionKind::Choice,
            prompt: "Choisir une réponse".to_owned(),
            options: vec!["A".to_owned(), "B".to_owned()],
        };

        assert!(request.accepts_action(&OperationAction::Choose {
            request_id: "question-1".to_owned(),
            selected: "B".to_owned(),
        }));
        assert!(!request.accepts_action(&OperationAction::Choose {
            request_id: "question-2".to_owned(),
            selected: "B".to_owned(),
        }));
        assert!(!request.accepts_action(&OperationAction::Choose {
            request_id: "question-1".to_owned(),
            selected: "C".to_owned(),
        }));
    }

    #[test]
    fn typed_actions_round_trip_through_json() -> Result<(), serde_json::Error> {
        let action = OperationAction::Choose {
            request_id: "question-1".to_owned(),
            selected: "A".to_owned(),
        };
        let encoded = serde_json::to_vec(&action)?;
        let decoded: OperationAction = serde_json::from_slice(&encoded)?;
        assert_eq!(decoded, action);
        Ok(())
    }

    #[test]
    fn operation_event_serializes_run_and_ai_correlation_without_null_noise()
    -> Result<(), serde_json::Error> {
        let event = OperationEvent::new(
            "digest.run:operation-1",
            Some("ai-operation-1".to_owned()),
            Some("processing-run-1".to_owned()),
            4,
            OperationEventKind::Completed,
        );
        let encoded = serde_json::to_value(&event)?;
        assert_eq!(encoded["operation_id"], "digest.run:operation-1");
        assert_eq!(encoded["ai_operation_id"], "ai-operation-1");
        assert_eq!(encoded["run_id"], "processing-run-1");
        let decoded: OperationEvent = serde_json::from_value(encoded.clone())?;
        assert_eq!(decoded, event);
        assert!(decoded.kind.is_terminal());
        assert_eq!(decoded.sequence, 4);
        assert!(decoded.occurred_at_unix_ms > 0);

        let failed = OperationEvent::new(
            "digest.run:operation-3",
            None,
            Some("processing-run-2".to_owned()),
            7,
            OperationEventKind::Failed {
                failure: super::ApplicationFailure::new(
                    "provider_error",
                    "Le traitement par le fournisseur IA n'a pas pu aboutir.",
                    Some(true),
                ),
            },
        );
        let encoded_failed = serde_json::to_value(&failed)?;
        assert_eq!(encoded_failed["kind"]["type"], "failed");
        let decoded_failed: OperationEvent = serde_json::from_value(encoded_failed)?;
        assert_eq!(decoded_failed, failed);
        assert!(decoded_failed.kind.is_terminal());

        let event_without_correlations = OperationEvent::new(
            "audio.inspect:operation-2",
            None,
            None,
            1,
            OperationEventKind::Started,
        );
        let encoded_without_correlations = serde_json::to_value(&event_without_correlations)?;
        assert!(!event_without_correlations.kind.is_terminal());
        assert!(encoded_without_correlations.get("ai_operation_id").is_none());
        assert!(encoded_without_correlations.get("run_id").is_none());
        Ok(())
    }

    #[test]
    fn progress_snapshot_reduces_typed_events_and_preserves_correlation() {
        use super::{OperationProgressSnapshot, OperationProgressStatus, OperationSnapshotError};

        let mut snapshot = OperationProgressSnapshot::new("digest.run:operation-1");
        let events = [
            OperationEvent::new(
                "digest.run:operation-1",
                None,
                None,
                1,
                OperationEventKind::Started,
            ),
            OperationEvent::new(
                "digest.run:operation-1",
                None,
                None,
                2,
                OperationEventKind::StepStarted { step: "Préparation".to_owned() },
            ),
            OperationEvent::new(
                "digest.run:operation-1",
                Some("ai-operation-1".to_owned()),
                Some("run-1".to_owned()),
                3,
                OperationEventKind::Progress {
                    percent: Some(42),
                    message: "Génération en cours".to_owned(),
                },
            ),
            OperationEvent::new(
                "digest.run:operation-1",
                None,
                None,
                4,
                OperationEventKind::InteractionRequested(InteractionRequest {
                    id: "review-1".to_owned(),
                    kind: InteractionKind::Confirmation,
                    prompt: "Confirmer la revue ?".to_owned(),
                    options: Vec::new(),
                }),
            ),
        ];

        for event in &events {
            assert!(snapshot.apply_event(event).is_ok());
        }
        assert_eq!(snapshot.status, OperationProgressStatus::WaitingForInput);
        assert_eq!(snapshot.sequence, 4);
        assert_eq!(snapshot.percent, Some(42));
        assert_eq!(snapshot.step.as_deref(), Some("Préparation"));
        assert_eq!(snapshot.ai_operation_id.as_deref(), Some("ai-operation-1"));
        assert_eq!(snapshot.run_id.as_deref(), Some("run-1"));
        assert_eq!(
            snapshot.interaction.as_ref().map(|request| request.id.as_str()),
            Some("review-1")
        );

        let completed = OperationEvent::new(
            "digest.run:operation-1",
            None,
            None,
            5,
            OperationEventKind::Completed,
        );
        assert!(snapshot.apply_event(&completed).is_ok());
        assert_eq!(snapshot.status, OperationProgressStatus::Completed);
        assert!(snapshot.interaction.is_none());
        assert!(matches!(
            snapshot.apply_event(&OperationEvent::new(
                "digest.run:operation-1",
                None,
                None,
                6,
                OperationEventKind::Progress { percent: Some(99), message: "Trop tard".to_owned() },
            )),
            Err(OperationSnapshotError::AlreadyTerminal)
        ));
    }

    #[test]
    fn progress_snapshot_exposes_normalized_terminal_failure() {
        use super::{
            ApplicationFailure, OperationProgressSnapshot, OperationProgressStatus,
            OperationSnapshotError,
        };

        let mut snapshot = OperationProgressSnapshot::new("digest.run:operation-failed");
        let started = OperationEvent::new(
            "digest.run:operation-failed",
            None,
            None,
            1,
            OperationEventKind::Started,
        );
        let failed = OperationEvent::new(
            "digest.run:operation-failed",
            Some("ai-operation-failed".to_owned()),
            Some("run-failed".to_owned()),
            2,
            OperationEventKind::Failed {
                failure: ApplicationFailure::new(
                    "provider_error",
                    "Le fournisseur IA n'a pas pu terminer le traitement.",
                    Some(true),
                ),
            },
        );

        assert!(snapshot.apply_event(&started).is_ok());
        assert!(snapshot.apply_event(&failed).is_ok());
        assert_eq!(snapshot.status, OperationProgressStatus::Failed);
        assert!(snapshot.status.is_terminal());
        assert_eq!(
            snapshot.failure.as_ref().map(|failure| failure.code.as_str()),
            Some("provider_error")
        );
        assert_eq!(snapshot.ai_operation_id.as_deref(), Some("ai-operation-failed"));
        assert_eq!(snapshot.run_id.as_deref(), Some("run-failed"));
        assert!(matches!(
            snapshot.apply_event(&OperationEvent::new(
                "digest.run:operation-failed",
                None,
                None,
                3,
                OperationEventKind::Informational { message: "Après échec".to_owned() },
            )),
            Err(OperationSnapshotError::AlreadyTerminal)
        ));
    }

    #[test]
    fn progress_snapshot_rejects_foreign_and_out_of_order_events() {
        use super::{OperationProgressSnapshot, OperationSnapshotError};

        let mut snapshot = OperationProgressSnapshot::new("operation-a");
        let started =
            OperationEvent::new("operation-a", None, None, 1, OperationEventKind::Started);
        assert!(snapshot.apply_event(&started).is_ok());

        let foreign = OperationEvent::new(
            "operation-b",
            None,
            None,
            2,
            OperationEventKind::Progress {
                percent: Some(10),
                message: "Autre opération".to_owned(),
            },
        );
        assert!(matches!(
            snapshot.apply_event(&foreign),
            Err(OperationSnapshotError::OperationMismatch { .. })
        ));

        let duplicate = OperationEvent::new(
            "operation-a",
            None,
            None,
            1,
            OperationEventKind::Progress {
                percent: Some(10),
                message: "Événement dupliqué".to_owned(),
            },
        );
        assert!(matches!(
            snapshot.apply_event(&duplicate),
            Err(OperationSnapshotError::OutOfOrder { last_sequence: 1, received: 1 })
        ));
        assert_eq!(snapshot.sequence, 1);
    }

    #[test]
    fn operation_event_journal_replays_retained_events_and_reports_history_gaps()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::{OperationEventJournal, OperationEventKind, OperationProgressStatus};

        let journal = OperationEventJournal::with_limits(4, 2)?;
        let operation_id = "digest.run:journal-1";
        for event in [
            super::OperationEvent::new(operation_id, None, None, 1, OperationEventKind::Started),
            super::OperationEvent::new(
                operation_id,
                None,
                None,
                2,
                OperationEventKind::StepStarted { step: "Préparation".to_owned() },
            ),
            super::OperationEvent::new(
                operation_id,
                Some("ai-1".to_owned()),
                Some("run-1".to_owned()),
                3,
                OperationEventKind::Progress {
                    percent: Some(65),
                    message: "Génération".to_owned(),
                },
            ),
            super::OperationEvent::new(operation_id, None, None, 4, OperationEventKind::Completed),
        ] {
            journal.record(event)?;
        }

        let batch = journal.events_after(operation_id, 1)?;
        assert!(batch.history_gap);
        assert_eq!(batch.oldest_available_sequence, Some(3));
        assert_eq!(batch.latest_sequence, 4);
        assert_eq!(batch.events.iter().map(|event| event.sequence).collect::<Vec<_>>(), vec![3, 4]);
        assert_eq!(batch.snapshot.status, OperationProgressStatus::Completed);
        assert_eq!(batch.snapshot.percent, Some(65));
        assert_eq!(batch.snapshot.ai_operation_id.as_deref(), Some("ai-1"));
        assert_eq!(batch.snapshot.run_id.as_deref(), Some("run-1"));
        let encoded = serde_json::to_string(&batch)?;
        let decoded: super::OperationEventBatch = serde_json::from_str(&encoded)?;
        assert_eq!(decoded, batch);
        Ok(())
    }

    #[test]
    fn operation_event_journal_redacts_text_before_replay() -> Result<(), Box<dyn std::error::Error>>
    {
        use super::{OperationEventJournal, OperationEventKind};

        let journal = OperationEventJournal::with_limits(2, 4)?;
        let operation_id = "operation-redaction";
        journal.record(super::OperationEvent::new(
            operation_id,
            None,
            None,
            1,
            OperationEventKind::Started,
        ))?;
        journal.record(super::OperationEvent::new(
            operation_id,
            None,
            None,
            2,
            OperationEventKind::Progress {
                percent: Some(50),
                message: "Appel avec Bearer secret-token-value terminé".to_owned(),
            },
        ))?;

        let batch = journal.events_after(operation_id, 1)?;
        let rendered = serde_json::to_string(&batch)?;
        assert!(!rendered.contains("secret-token-value"));
        assert!(rendered.contains("sec***lue"));
        Ok(())
    }

    #[test]
    fn operation_event_journal_can_reserve_before_operation_side_effects()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::{OperationEventJournal, OperationEventJournalError, OperationEventKind};

        let journal = OperationEventJournal::with_limits(1, 4)?;
        journal.prepare("reserved-operation")?;
        assert!(matches!(
            journal.prepare("reserved-operation"),
            Err(OperationEventJournalError::OperationAlreadyExists { .. })
        ));
        let pending = journal.snapshot("reserved-operation")?;
        assert_eq!(pending.sequence, 0);
        assert_eq!(pending.status, super::OperationProgressStatus::Pending);
        journal.record(super::OperationEvent::new(
            "reserved-operation",
            None,
            None,
            1,
            OperationEventKind::Started,
        ))?;
        assert_eq!(journal.snapshot("reserved-operation")?.sequence, 1);
        Ok(())
    }

    #[test]
    fn operation_event_journal_never_evicts_active_operations()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::{OperationEventJournal, OperationEventJournalError, OperationEventKind};

        let journal = OperationEventJournal::with_limits(1, 4)?;
        journal.record(super::OperationEvent::new(
            "operation-active",
            None,
            None,
            1,
            OperationEventKind::Started,
        ))?;
        let result = journal.record(super::OperationEvent::new(
            "operation-next",
            None,
            None,
            1,
            OperationEventKind::Started,
        ));
        assert!(matches!(result, Err(OperationEventJournalError::CapacityReached)));
        assert!(journal.snapshot("operation-active").is_ok());
        Ok(())
    }

    #[test]
    fn operation_event_journal_evicts_oldest_terminal_operation()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::{OperationEventJournal, OperationEventKind};

        let journal = OperationEventJournal::with_limits(1, 4)?;
        journal.record(super::OperationEvent::new(
            "operation-old",
            None,
            None,
            1,
            OperationEventKind::Started,
        ))?;
        journal.record(super::OperationEvent::new(
            "operation-old",
            None,
            None,
            2,
            OperationEventKind::Completed,
        ))?;
        journal.record(super::OperationEvent::new(
            "operation-new",
            None,
            None,
            1,
            OperationEventKind::Started,
        ))?;
        assert!(journal.snapshot("operation-old").is_err());
        assert!(journal.snapshot("operation-new").is_ok());
        Ok(())
    }

    #[test]
    fn operation_event_journal_rejects_invalid_first_events_and_sequence_gaps()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::{OperationEventJournal, OperationEventJournalError, OperationEventKind};

        let journal = OperationEventJournal::with_limits(2, 4)?;
        let first = journal.record(super::OperationEvent::new(
            "operation-sequence",
            None,
            None,
            1,
            OperationEventKind::Started,
        ));
        assert!(first.is_ok());
        let gap = journal.record(super::OperationEvent::new(
            "operation-sequence",
            None,
            None,
            3,
            OperationEventKind::Completed,
        ));
        assert!(matches!(
            gap,
            Err(OperationEventJournalError::SequenceGap { expected: 2, received: 3 })
        ));
        let invalid_first = journal.record(super::OperationEvent::new(
            "operation-invalid",
            None,
            None,
            1,
            OperationEventKind::Completed,
        ));
        assert!(matches!(invalid_first, Err(OperationEventJournalError::FirstEventMustBeStarted)));
        Ok(())
    }

    #[test]
    fn operation_event_journal_rejects_cursor_ahead_and_unknown_operations()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::{OperationEventJournal, OperationEventJournalError, OperationEventKind};

        let journal = OperationEventJournal::with_limits(2, 4)?;
        journal.record(super::OperationEvent::new(
            "operation-cursor",
            None,
            None,
            1,
            OperationEventKind::Started,
        ))?;
        assert!(matches!(
            journal.events_after("operation-cursor", 2),
            Err(OperationEventJournalError::CursorAhead { latest: 1, requested: 2 })
        ));
        assert!(matches!(
            journal.snapshot("unknown"),
            Err(OperationEventJournalError::OperationNotFound { .. })
        ));
        Ok(())
    }

    #[test]
    fn legacy_operation_event_json_defaults_new_metadata() -> Result<(), serde_json::Error> {
        let legacy = serde_json::json!({
            "operation_id": "legacy-operation",
            "kind": { "type": "started" }
        });
        let event: OperationEvent = serde_json::from_value(legacy)?;
        assert_eq!(event.sequence, 0);
        assert_eq!(event.occurred_at_unix_ms, 0);
        Ok(())
    }

    #[test]
    fn interaction_rejects_action_with_wrong_kind() {
        let request = InteractionRequest {
            id: "confirm-1".to_owned(),
            kind: InteractionKind::Confirmation,
            prompt: "Confirmer ?".to_owned(),
            options: Vec::new(),
        };

        assert!(!request.accepts_action(&OperationAction::Text {
            request_id: "confirm-1".to_owned(),
            value: "oui".to_owned(),
        }));
    }
}
