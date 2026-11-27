//! Dispatch des commandes ai_operations de Nemo.
use super::*;

pub(super) fn dispatch(
    app: &NemoApp,
    cli: &DispatchOptions,
    command: Command,
) -> Result<Option<Command>> {
    match command {
        Command::Ai { command } => {
            match command {
                AiCommand::List => emit(
                    cli.json,
                    &app.list_ai_operations_use_case(&ListAiOperationsInput {})?.data,
                )?,
                AiCommand::Show { operation_id } => emit(
                    cli.json,
                    &app.show_ai_operation_use_case(&ShowAiOperationInput { operation_id })?.data,
                )?,
                AiCommand::Retry { operation_id } => emit(
                    cli.json,
                    &app.retry_ai_operation_use_case(&RetryAiOperationInput { operation_id })?.data,
                )?,
                AiCommand::Repair { operation_id, file } => {
                    let bytes = fs::read(&file)
                        .with_context(|| format!("lecture de la correction {}", file.display()))?;
                    let correction: serde_json::Value =
                        serde_json::from_slice(&bytes).context("JSON de correction invalide")?;
                    app.correct_ai_operation_use_case(&CorrectAiOperationInput {
                        operation_id: operation_id.clone(),
                        correction,
                    })?;
                    emit(
                        cli.json,
                        &app.retry_ai_operation_use_case(&RetryAiOperationInput { operation_id })?
                            .data,
                    )?;
                }
            };
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}
