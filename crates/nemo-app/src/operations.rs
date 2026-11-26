//! Pont entre les callbacks historiques de progression et le contrat d'opération commun.

use nemo_core::{
    ApplicationFailure, ApplicationResult, ExecutionProgress, OperationEvent,
    OperationEventCallback, OperationEventKind, ProgressCallback,
};
use serde::Serialize;
use uuid::Uuid;

use crate::AppError;

/// Exécute un cas d'usage en exposant ses événements tout en préservant l'erreur applicative.
///
/// Cette variante est destinée aux adaptateurs de confiance (notamment la CLI) qui doivent
/// conserver les diagnostics natifs de `AppError`. Les événements `Error` restent normalisés
/// et ne divulguent pas les détails internes.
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
    let span = tracing::info_span!(
        "operation",
        operation_id = %operation_id,
        run_id = tracing::field::Empty,
        ai_operation_id = tracing::field::Empty,
    );
    if let Some(run_id) = correlated_run_id.as_deref() {
        span.record("run_id", tracing::field::display(run_id));
    }
    let _enter = span.enter();

    tracing::info!("démarrage de l'opération");
    callback(OperationEvent {
        operation_id: operation_id.clone(),
        ai_operation_id: correlated_ai_operation_id.clone(),
        run_id: correlated_run_id.clone(),
        kind: OperationEventKind::Started,
    });

    let result = {
        let mut report_progress = |progress: ExecutionProgress| {
            let safe_message = nemo_core::redact_secrets(&progress.message);
            if let Some(run_id) = progress.run_id.as_deref() {
                correlated_run_id = Some(run_id.to_owned());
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
            callback(OperationEvent {
                operation_id: operation_id.clone(),
                ai_operation_id: correlated_ai_operation_id.clone(),
                run_id: correlated_run_id.clone(),
                kind: OperationEventKind::Progress {
                    percent: progress.percent,
                    message: safe_message,
                },
            });
        };
        execute(&mut report_progress)
    };

    match result {
        Ok(data) => {
            tracing::info!("opération terminée avec succès");
            callback(OperationEvent {
                operation_id,
                ai_operation_id: correlated_ai_operation_id,
                run_id: correlated_run_id,
                kind: OperationEventKind::Completed,
            });
            Ok(data)
        }
        Err(error) => {
            let failure = error.application_failure();
            tracing::warn!(
                code = %failure.code,
                message = %failure.message,
                "échec de l'opération"
            );
            callback(OperationEvent {
                operation_id,
                ai_operation_id: correlated_ai_operation_id,
                run_id: correlated_run_id,
                kind: OperationEventKind::Error {
                    message: format!("{} ({})", failure.message, failure.code),
                },
            });
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::run_with_operation_events;
    use crate::AppError;
    use nemo_core::{CoreError, ExecutionProgress, OperationEventKind};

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
        assert!(matches!(events.first().map(|event| &event.kind), Some(OperationEventKind::Started)));
        assert!(events.iter().any(|event| matches!(
            &event.kind,
            OperationEventKind::Progress { percent: Some(37), message }
                if message == "Inspection en cours"
        )));
        assert!(matches!(events.last().map(|event| &event.kind), Some(OperationEventKind::Completed)));
        assert!(events.iter().all(|event| event.operation_id == events[0].operation_id));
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
        assert_eq!(events.get(1).and_then(|event| event.ai_operation_id.as_deref()), Some(expected_ai_operation_id));
        assert_eq!(events.last().and_then(|event| event.run_id.as_deref()), Some(expected_run_id));
        assert_eq!(events.last().and_then(|event| event.ai_operation_id.as_deref()), Some(expected_ai_operation_id));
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
                    "appel fournisseur avec x-api-key: secret_provider_token_123456",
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
        assert!(!message.is_some_and(|value| value.contains("secret_provider_token_123456")));
        assert!(message.is_some_and(|value| value.contains("sec***456")));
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
        let event_message = events.iter().find_map(|event| match &event.kind {
            OperationEventKind::Error { message } => Some(message),
            _ => None,
        });
        assert!(event_message.is_some());
        assert!(!event_message.is_some_and(|message| message.contains("/private/vault/provider-secret.json")));
    }
}
