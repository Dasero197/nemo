//! Journal borné et thread-safe des événements d'opération, avec reprise de flux.

use super::{
    OperationEvent, OperationEventKind, OperationProgressSnapshot, OperationSnapshotError,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
};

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
