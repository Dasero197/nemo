mod events;
mod interaction;
mod journal;
mod result;
mod snapshot;

pub use events::{OperationEvent, OperationEventCallback, OperationEventKind};
pub use interaction::{InteractionKind, InteractionRequest, OperationAction};
pub use journal::{
    DEFAULT_OPERATION_JOURNAL_EVENTS_PER_OPERATION, DEFAULT_OPERATION_JOURNAL_MAX_OPERATIONS,
    OperationEventBatch, OperationEventJournal, OperationEventJournalError,
};
pub use result::{ApplicationFailure, ApplicationResult, CommandSuggestion};
pub use snapshot::{OperationProgressSnapshot, OperationProgressStatus, OperationSnapshotError};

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
