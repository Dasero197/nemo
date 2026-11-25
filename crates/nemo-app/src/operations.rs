//! Pont entre les callbacks historiques de progression et le contrat d'opération commun.

use nemo_core::{
    ApplicationFailure, ApplicationResult, ExecutionProgress, OperationEvent,
    OperationEventCallback, OperationEventKind, ProgressCallback,
};
use serde::Serialize;

use crate::AppError;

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
    let operation_id = operation_id.into();
    let span = tracing::info_span!(
        "operation",
        operation_id = %operation_id,
        run_id = run_id.as_deref().unwrap_or("none")
    );
    let _enter = span.enter();

    tracing::info!("démarrage de l'opération");
    callback(OperationEvent {
        operation_id: operation_id.clone(),
        run_id: run_id.clone(),
        kind: OperationEventKind::Started,
    });

    let result = {
        let mut report_progress = |progress: ExecutionProgress| {
            tracing::debug!(
                percent = ?progress.percent,
                message = %progress.message,
                "progression de l'opération"
            );
            callback(OperationEvent {
                operation_id: operation_id.clone(),
                run_id: run_id.clone(),
                kind: OperationEventKind::Progress {
                    percent: progress.percent,
                    message: progress.message,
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
                run_id,
                kind: OperationEventKind::Completed,
            });
            Ok(ApplicationResult::ok(data))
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
                run_id,
                kind: OperationEventKind::Error {
                    message: format!("{} ({})", failure.message, failure.code),
                },
            });
            Err(failure)
        }
    }
}
