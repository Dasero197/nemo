//! Pont entre les callbacks historiques de progression et le contrat d'opération commun.

use nemo_core::{
    ApplicationFailure, ApplicationResult, ExecutionProgress, ExecutionProgressKind,
    InteractionRequest, OperationEvent, OperationEventCallback, OperationEventJournal,
    OperationEventJournalError, OperationEventKind, ProgressCallback,
};
use serde::Serialize;
use uuid::Uuid;

use crate::AppError;

/// Callback hôte qui fournit une action en réponse à une demande d'interaction.
/// Une action absente ou invalide est traitée comme une interaction non résolue.
pub type OperationActionCallback<'a> =
    dyn FnMut(&InteractionRequest) -> Option<nemo_core::OperationAction> + 'a;

/// Contexte de cas d'usage exposant progression et interactions typées.
/// Il permet à une interface CLI, Web ou GUI de répondre au même contrat applicatif.
pub struct OperationContext<'a> {
    progress: Box<dyn FnMut(ExecutionProgress) + 'a>,
    action_callback: Box<OperationActionCallback<'a>>,
}

impl OperationContext<'_> {
    /// Publie un événement de progression ou d'information typé.
    pub fn report_progress(&mut self, event: ExecutionProgress) {
        (self.progress)(event);
    }

    /// Demande une action à l'interface hôte et valide son type, son identifiant et son choix.
    /// Retourne `None` si l'hôte annule, ne répond pas ou fournit une action non autorisée.
    pub fn request_interaction(
        &mut self,
        request: InteractionRequest,
    ) -> Option<nemo_core::OperationAction> {
        (self.progress)(ExecutionProgress::interaction_requested(request.clone()));
        let action = (self.action_callback)(&request)?;
        request.accepts_action(&action).then_some(action)
    }
}

/// Exécute un cas d'usage avec aller-retour d'interaction, tout en conservant les événements
/// d'opération et les diagnostics natifs de `AppError`.
pub fn run_with_interaction_events<T, F>(
    operation_name: impl AsRef<str>,
    run_id: Option<String>,
    event_callback: &mut OperationEventCallback<'_>,
    action_callback: &mut OperationActionCallback<'_>,
    execute: F,
) -> Result<T, AppError>
where
    F: FnOnce(&mut OperationContext<'_>) -> Result<T, AppError>,
{
    run_with_operation_events(operation_name, run_id, event_callback, |progress| {
        let mut context = OperationContext {
            progress: Box::new(progress),
            action_callback: Box::new(|request| action_callback(request)),
        };
        execute(&mut context)
    })
}

/// Exécute un cas d'usage en exposant ses événements tout en préservant l'erreur applicative.
///
/// Cette variante est destinée aux adaptateurs de confiance (notamment la CLI) qui doivent
/// conserver les diagnostics natifs de `AppError`. Les événements `Error` sont des diagnostics
/// non terminaux ; un échec final est transmis séparément via `Failed`, avec un code et un message
/// applicatifs normalisés qui ne divulguent pas les détails internes.
pub fn run_with_operation_events<T, F>(
    operation_name: impl AsRef<str>,
    run_id: Option<String>,
    callback: &mut OperationEventCallback<'_>,
    execute: F,
) -> Result<T, AppError>
where
    F: FnOnce(&mut ProgressCallback<'_>) -> Result<T, AppError>,
{
    let operation_id = format!("{}:{}", operation_name.as_ref(), Uuid::now_v7());
    run_with_operation_events_with_id(operation_id, run_id, callback, execute)
}

/// Erreur du runner qui conserve le flux d'événements d'une opération.
#[derive(Debug, thiserror::Error)]
pub enum OperationJournalRunError {
    #[error(transparent)]
    Application(#[from] AppError),
    #[error(transparent)]
    Journal(#[from] OperationEventJournalError),
}

/// Exécute un cas d'usage en enregistrant son flux dans le journal borné.
/// La réservation est effectuée avant le traitement : si le journal est saturé par des
/// opérations actives, aucun effet métier n'est déclenché. Le même identifiant permet aux
/// interfaces de consulter le snapshot et de reprendre le flux avec `events_after`.
pub fn run_with_operation_journal<T, F>(
    operation_id: impl Into<String>,
    run_id: Option<String>,
    journal: &OperationEventJournal,
    execute: F,
) -> Result<T, OperationJournalRunError>
where
    F: FnOnce(&mut ProgressCallback<'_>) -> Result<T, AppError>,
{
    let operation_id = operation_id.into();
    journal.prepare(operation_id.clone())?;

    let mut journal_error = None;
    let mut callback = |event: OperationEvent| {
        if journal_error.is_none() {
            journal_error = journal.record(event).err();
        }
    };
    let result = run_with_operation_events_with_id(operation_id, run_id, &mut callback, execute);
    if let Some(error) = journal_error {
        return Err(OperationJournalRunError::Journal(error));
    }
    result.map_err(OperationJournalRunError::Application)
}

/// Exécute un cas d'usage existant en exposant une séquence d'événements indépendante du terminal.
///
/// Le traitement continue de retourner `AppError` à l'intérieur de l'application ; l'adaptateur
/// reçoit une erreur normalisée et non sensible. Le callback est synchrone et appelé depuis le
/// thread qui orchestre le cas d'usage.
pub fn run_with_events<T, F>(
    operation_id: impl Into<String>,
    run_id: Option<String>,
    callback: &mut OperationEventCallback<'_>,
    execute: F,
) -> Result<ApplicationResult<T>, ApplicationFailure>
where
    T: Serialize,
    F: FnOnce(&mut ProgressCallback<'_>) -> Result<T, AppError>,
{
    run_with_operation_events_with_id(operation_id.into(), run_id, callback, execute)
        .map(ApplicationResult::ok)
        .map_err(|error| error.application_failure())
}

fn run_with_operation_events_with_id<T, F>(
    operation_id: String,
    run_id: Option<String>,
    callback: &mut OperationEventCallback<'_>,
    execute: F,
) -> Result<T, AppError>
where
    F: FnOnce(&mut ProgressCallback<'_>) -> Result<T, AppError>,
{
    let mut correlated_run_id = run_id;
    let mut correlated_ai_operation_id = None;
    let mut event_sequence = 0_u64;
    // L'identifiant d'opération sert aussi de corrélation transversale : il est
    // partagé par les événements applicatifs et tous les spans enfants.
    let operation_name =
        operation_id.split_once(':').map_or("operation", |(name, _)| name).to_owned();
    let mut correlation = nemo_core::CorrelationContext {
        correlation_id: operation_id.clone(),
        operation: operation_name,
        target: correlated_run_id.clone(),
    };
    let span = tracing::info_span!(
        "operation",
        correlation_id = %correlation.correlation_id,
        operation = %correlation.operation,
        target = tracing::field::Empty,
        operation_id = %operation_id,
        run_id = tracing::field::Empty,
        ai_operation_id = tracing::field::Empty,
    );
    if let Some(target) = correlation.target.as_deref() {
        span.record("target", tracing::field::display(target));
        span.record("run_id", tracing::field::display(target));
    }
    let _enter = span.enter();

    tracing::info!("démarrage de l'opération");
    event_sequence = event_sequence.saturating_add(1);
    callback(OperationEvent::new(
        operation_id.clone(),
        correlated_ai_operation_id.clone(),
        correlated_run_id.clone(),
        event_sequence,
        OperationEventKind::Started,
    ));

    let result = {
        let mut report_progress = |progress: ExecutionProgress| {
            let safe_message = nemo_core::redact_secrets(&progress.message);
            if let Some(run_id) = progress.run_id.as_deref() {
                correlated_run_id = Some(run_id.to_owned());
                correlation.target = Some(run_id.to_owned());
                span.record("target", tracing::field::display(run_id));
                span.record("run_id", tracing::field::display(run_id));
            }
            if let Some(ai_operation_id) = progress.ai_operation_id.as_deref() {
                correlated_ai_operation_id = Some(ai_operation_id.to_owned());
                span.record("ai_operation_id", tracing::field::display(ai_operation_id));
            }
            tracing::debug!(
                percent = ?progress.percent,
                run_id = progress.run_id.as_deref().unwrap_or("none"),
                message = %safe_message,
                "progression de l'opération"
            );
            let kind = match progress.kind {
                ExecutionProgressKind::Activity => OperationEventKind::Progress {
                    percent: progress.percent,
                    message: safe_message,
                },
                ExecutionProgressKind::StepStarted => {
                    OperationEventKind::StepStarted { step: safe_message }
                }
                ExecutionProgressKind::Informational => {
                    OperationEventKind::Informational { message: safe_message }
                }
                ExecutionProgressKind::Warning => {
                    OperationEventKind::Warning { message: safe_message }
                }
                ExecutionProgressKind::Error => OperationEventKind::Error { message: safe_message },
                ExecutionProgressKind::IntermediateResult { name } => {
                    OperationEventKind::IntermediateResult {
                        name: nemo_core::redact_secrets(&name),
                    }
                }
                ExecutionProgressKind::InteractionRequested(request) => {
                    OperationEventKind::InteractionRequested(InteractionRequest {
                        id: request.id,
                        kind: request.kind,
                        prompt: nemo_core::redact_secrets(&request.prompt),
                        options: request
                            .options
                            .iter()
                            .map(|option| nemo_core::redact_secrets(option))
                            .collect(),
                    })
                }
            };
            event_sequence = event_sequence.saturating_add(1);
            callback(OperationEvent::new(
                operation_id.clone(),
                correlated_ai_operation_id.clone(),
                correlated_run_id.clone(),
                event_sequence,
                kind,
            ));
        };
        execute(&mut report_progress)
    };

    match result {
        Ok(data) => {
            tracing::info!("opération terminée avec succès");
            event_sequence = event_sequence.saturating_add(1);
            callback(OperationEvent::new(
                operation_id,
                correlated_ai_operation_id,
                correlated_run_id,
                event_sequence,
                OperationEventKind::Completed,
            ));
            Ok(data)
        }
        Err(error) => {
            let failure = error.application_failure();
            tracing::warn!(
                code = %failure.code,
                message = %failure.message,
                "échec de l'opération"
            );
            event_sequence = event_sequence.saturating_add(1);
            callback(OperationEvent::new(
                operation_id,
                correlated_ai_operation_id,
                correlated_run_id,
                event_sequence,
                OperationEventKind::Failed { failure },
            ));
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::run_with_operation_events;
    use crate::AppError;
    use nemo_core::{CoreError, ExecutionProgress, OperationEvent, OperationEventKind};

    #[test]
    fn journaled_operation_runner_records_replayable_terminal_history()
    -> Result<(), Box<dyn std::error::Error>> {
        use nemo_core::{OperationEventJournal, OperationEventKind, OperationProgressStatus};

        let journal = OperationEventJournal::with_limits(2, 8)?;
        let operation_id = "audio.inspect:journaled";
        let result = super::run_with_operation_journal(
            operation_id,
            Some("run-1".to_owned()),
            &journal,
            |progress| {
                progress(ExecutionProgress::step_started("Inspection"));
                progress(ExecutionProgress::percentage(75, "Analyse en cours"));
                Ok("inspection terminée")
            },
        )?;

        assert_eq!(result, "inspection terminée");
        let batch = journal.events_after(operation_id, 0)?;
        assert_eq!(batch.snapshot.status, OperationProgressStatus::Completed);
        assert_eq!(batch.snapshot.run_id.as_deref(), Some("run-1"));
        assert!(matches!(
            batch.events.first().map(|event| &event.kind),
            Some(OperationEventKind::Started)
        ));
        assert!(matches!(
            batch.events.last().map(|event| &event.kind),
            Some(OperationEventKind::Completed)
        ));
        assert!(!batch.history_gap);
        Ok(())
    }

    #[test]
    fn journaled_operation_runner_records_normalized_terminal_failure()
    -> Result<(), Box<dyn std::error::Error>> {
        use nemo_core::{OperationEventJournal, OperationProgressStatus};

        let journal = OperationEventJournal::with_limits(2, 8)?;
        let operation_id = "digest.run:journaled-failure";
        let result: Result<(), super::OperationJournalRunError> =
            super::run_with_operation_journal(operation_id, None, &journal, |_progress| {
                Err(AppError::Core(CoreError::Conflict(
                    "/private/vault/provider-secret.json".to_owned(),
                )))
            });
        assert!(matches!(
            result,
            Err(super::OperationJournalRunError::Application(AppError::Core(_)))
        ));

        let batch = journal.events_after(operation_id, 0)?;
        assert_eq!(batch.snapshot.status, OperationProgressStatus::Failed);
        let failure = batch.snapshot.failure.as_ref();
        assert!(failure.is_some());
        assert!(failure.is_some_and(|value| value.code == "core_error"));
        let encoded = serde_json::to_string(&batch)?;
        assert!(!encoded.contains("/private/vault/provider-secret.json"));
        Ok(())
    }

    #[test]
    fn journal_capacity_is_reserved_before_use_case_execution()
    -> Result<(), Box<dyn std::error::Error>> {
        use nemo_core::{OperationEventJournal, OperationEventKind};

        let journal = OperationEventJournal::with_limits(1, 4)?;
        journal.record(OperationEvent::new(
            "already-running",
            None,
            None,
            1,
            OperationEventKind::Started,
        ))?;
        let mut executed = false;
        let result =
            super::run_with_operation_journal("must-not-start", None, &journal, |_progress| {
                executed = true;
                Ok(())
            });

        assert!(matches!(
            result,
            Err(super::OperationJournalRunError::Journal(
                nemo_core::OperationEventJournalError::CapacityReached
            ))
        ));
        assert!(!executed);
        Ok(())
    }

    #[test]
    fn operation_runner_bridges_progress_and_terminal_events() -> Result<(), AppError> {
        let mut events = Vec::new();
        let result = run_with_operation_events(
            "audio.inspect",
            None,
            &mut |event| events.push(event),
            |progress| {
                progress(ExecutionProgress::percentage(37, "Inspection en cours"));
                Ok("inspection terminée")
            },
        )?;

        assert_eq!(result, "inspection terminée");
        assert!(matches!(
            events.first().map(|event| &event.kind),
            Some(OperationEventKind::Started)
        ));
        assert!(events.iter().any(|event| matches!(
            &event.kind,
            OperationEventKind::Progress { percent: Some(37), message }
                if message == "Inspection en cours"
        )));
        assert!(matches!(
            events.last().map(|event| &event.kind),
            Some(OperationEventKind::Completed)
        ));
        assert!(events.iter().all(|event| event.operation_id == events[0].operation_id));
        assert!(events.windows(2).all(|pair| pair[0].sequence < pair[1].sequence));
        assert!(events.iter().all(|event| event.occurred_at_unix_ms > 0));
        assert!(events[0].operation_id.starts_with("audio.inspect:"));
        Ok(())
    }

    #[test]
    fn operation_runner_propagates_processing_run_id_to_progress_and_terminal_events() {
        let mut events = Vec::new();
        let result = run_with_operation_events(
            "digest.run",
            None,
            &mut |event| events.push(event),
            |progress| {
                progress(
                    ExecutionProgress::activity("Tentative de génération démarrée")
                        .with_ai_operation_id("01a21523-6a0e-7249-85e6-a9c5b181699c")
                        .with_run_id("01a21523-6a0e-7249-85e6-a9c5b181699d"),
                );
                Ok(())
            },
        );

        assert!(result.is_ok());
        let expected_run_id = "01a21523-6a0e-7249-85e6-a9c5b181699d";
        let expected_ai_operation_id = "01a21523-6a0e-7249-85e6-a9c5b181699c";
        assert_eq!(events.get(1).and_then(|event| event.run_id.as_deref()), Some(expected_run_id));
        assert_eq!(
            events.get(1).and_then(|event| event.ai_operation_id.as_deref()),
            Some(expected_ai_operation_id)
        );
        assert_eq!(events.last().and_then(|event| event.run_id.as_deref()), Some(expected_run_id));
        assert_eq!(
            events.last().and_then(|event| event.ai_operation_id.as_deref()),
            Some(expected_ai_operation_id)
        );
    }

    #[test]
    fn operation_runner_redacts_secrets_in_progress_events() {
        let mut events = Vec::new();
        let result = run_with_operation_events(
            "provider.request",
            None,
            &mut |event| events.push(event),
            |progress| {
                progress(ExecutionProgress::activity(
                    "appel fournisseur avec x-api-key: secret_provider_token_123456 et password=password_secret_123456",
                ));
                Ok(())
            },
        );

        assert!(result.is_ok());
        let message = events.iter().find_map(|event| match &event.kind {
            OperationEventKind::Progress { message, .. } => Some(message),
            _ => None,
        });
        assert!(message.is_some());
        assert!(!message.is_some_and(|value| {
            value.contains("secret_provider_token_123456")
                || value.contains("password_secret_123456")
        }));
        assert!(
            message.is_some_and(|value| {
                value.contains("sec***456") && value.contains("pas***456")
            })
        );
    }

    #[test]
    fn operation_runner_preserves_native_error_but_redacts_event() {
        let mut events = Vec::new();
        let result: Result<(), AppError> = run_with_operation_events(
            "digest.run",
            None,
            &mut |event| events.push(event),
            |_progress| {
                Err(AppError::Core(CoreError::Conflict(
                    "/private/vault/provider-secret.json".to_owned(),
                )))
            },
        );

        assert!(matches!(
            result,
            Err(AppError::Core(CoreError::Conflict(message)))
                if message.contains("/private/vault/provider-secret.json")
        ));
        let terminal_failure = events.iter().find_map(|event| match &event.kind {
            OperationEventKind::Failed { failure } => Some(failure),
            _ => None,
        });
        assert!(terminal_failure.is_some());
        assert!(terminal_failure.is_some_and(|failure| {
            failure.code == "core_error"
                && !failure.message.contains("/private/vault/provider-secret.json")
        }));
        assert!(events.last().is_some_and(|event| event.kind.is_terminal()));
    }

    #[test]
    fn operation_runner_forwards_typed_steps_warnings_results_and_interactions() {
        use nemo_core::{InteractionKind, InteractionRequest};

        let request = InteractionRequest {
            id: "review-choice-1".to_owned(),
            kind: InteractionKind::Choice,
            prompt: "Choisir une action".to_owned(),
            options: vec!["Approuver".to_owned(), "Reporter".to_owned()],
        };
        let mut events = Vec::new();
        let result = run_with_operation_events(
            "review.apply",
            None,
            &mut |event| events.push(event),
            |progress| {
                progress(ExecutionProgress::step_started("Validation"));
                progress(ExecutionProgress::informational("Préparation terminée"));
                progress(ExecutionProgress::warning("Une preuve manque"));
                progress(ExecutionProgress::error("Erreur de validation non bloquante"));
                progress(ExecutionProgress::intermediate_result("review-snapshot-1"));
                progress(ExecutionProgress::interaction_requested(request.clone()));
                Ok(())
            },
        );
        assert!(result.is_ok());
        assert!(events.iter().any(|event| matches!(
            &event.kind,
            OperationEventKind::StepStarted { step } if step == "Validation"
        )));
        assert!(events.iter().any(|event| matches!(
            &event.kind,
            OperationEventKind::Informational { message } if message == "Préparation terminée"
        )));
        assert!(events.iter().any(|event| matches!(
            &event.kind,
            OperationEventKind::Warning { message } if message == "Une preuve manque"
        )));
        assert!(events.iter().any(|event| matches!(
            &event.kind,
            OperationEventKind::Error { message } if message == "Erreur de validation non bloquante"
        )));
        assert!(events.iter().any(|event| matches!(
            &event.kind,
            OperationEventKind::IntermediateResult { name } if name == "review-snapshot-1"
        )));
        assert!(events.iter().any(|event| matches!(
            &event.kind,
            OperationEventKind::InteractionRequested(actual) if actual == &request
        )));
        let diagnostic = events.iter().find(|event| matches!(
            &event.kind,
            OperationEventKind::Error { message } if message == "Erreur de validation non bloquante"
        ));
        assert!(diagnostic.is_some_and(|event| !event.kind.is_terminal()));
        assert!(events.last().is_some_and(|event| {
            matches!(&event.kind, OperationEventKind::Completed) && event.kind.is_terminal()
        }));
    }

    #[test]
    fn operation_runner_redacts_secrets_in_interaction_requests() {
        use nemo_core::{InteractionKind, InteractionRequest};

        let request = InteractionRequest {
            id: "provider-review-1".to_owned(),
            kind: InteractionKind::Text,
            prompt: "Credential x-api-key: secret_interaction_token_123456".to_owned(),
            options: vec!["x-api-key: secret_password_123456".to_owned()],
        };
        let mut events = Vec::new();
        let result = run_with_operation_events(
            "provider.review",
            None,
            &mut |event| events.push(event),
            |progress| {
                progress(ExecutionProgress::interaction_requested(request));
                Ok(())
            },
        );
        assert!(result.is_ok());
        let event_request = events.iter().find_map(|event| match &event.kind {
            OperationEventKind::InteractionRequested(request) => Some(request),
            _ => None,
        });
        assert!(event_request.is_some());
        if let Some(event_request) = event_request {
            assert!(!event_request.prompt.contains("secret_interaction_token_123456"));
            assert!(event_request.options.first().is_some_and(|option| {
                !option.contains("secret_password_123456") && option.contains("sec***456")
            }));
            assert!(event_request.prompt.contains("sec***456"));
        }
    }

    #[test]
    fn interactive_operation_context_returns_only_matching_typed_actions() {
        use super::run_with_interaction_events;
        use nemo_core::{InteractionKind, InteractionRequest, OperationAction};

        let request = InteractionRequest {
            id: "topic-review-7".to_owned(),
            kind: InteractionKind::Choice,
            prompt: "Décision pour la suggestion".to_owned(),
            options: vec!["Accepter".to_owned(), "Reporter".to_owned()],
        };
        let mut events = Vec::new();
        let expected_request_id = request.id.clone();
        let mut valid_action = |received: &InteractionRequest| {
            assert_eq!(received.id, expected_request_id);
            Some(OperationAction::Choose {
                request_id: received.id.clone(),
                selected: "Accepter".to_owned(),
            })
        };
        let accepted = run_with_interaction_events(
            "topics.review",
            None,
            &mut |event| events.push(event),
            &mut valid_action,
            |context| Ok(context.request_interaction(request.clone())),
        );
        assert!(matches!(
            accepted,
            Ok(Some(OperationAction::Choose { selected, .. })) if selected == "Accepter"
        ));
        assert!(events.iter().any(|event| matches!(
            &event.kind,
            OperationEventKind::InteractionRequested(actual) if actual == &request
        )));

        let mut invalid_action = |received: &InteractionRequest| {
            Some(OperationAction::Choose {
                request_id: received.id.clone(),
                selected: "Supprimer".to_owned(),
            })
        };
        let rejected = run_with_interaction_events(
            "topics.review",
            None,
            &mut |event| events.push(event),
            &mut invalid_action,
            |context| Ok(context.request_interaction(request)),
        );
        assert!(matches!(rejected, Ok(None)));
    }
}
