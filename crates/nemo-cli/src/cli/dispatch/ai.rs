//! Dispatch des commandes `nemo ai` : opérations et usage du moteur nemo-ai.
use super::*;

pub(super) fn dispatch(
    app: &NemoApp,
    cli: &DispatchOptions,
    command: Command,
) -> Result<Option<Command>> {
    match command {
        Command::Ai { command } => {
            match command {
                AiCommand::List { operation_type, limit } => emit(
                    cli.json,
                    &app.list_ai_runs_use_case(&ListAiRunsInput { operation_type, limit })?.data,
                )?,
                AiCommand::Show { operation_id } => emit(
                    cli.json,
                    &app.show_ai_run_use_case(&ShowAiRunInput { operation_id })?.data,
                )?,
                AiCommand::Usage(args) => emit(cli.json, &ai_usage_report(&args)?)?,
            };
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}

/// Totaux d'usage et, si demandé, agrégats regroupés.
#[derive(Debug, Serialize)]
struct AiUsageReport {
    since: Option<chrono::DateTime<chrono::Utc>>,
    total: nemo_ai::AiUsageSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    grouped_by: Option<nemo_ai::AiUsageGrouping>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    groups: Vec<nemo_ai::AiUsageAggregate>,
}

fn ai_usage_report(args: &AiUsageArgs) -> Result<AiUsageReport> {
    let engine = AiEngine::load(&provider_config_store()?).context("chargement du moteur IA")?;
    let since = args.days.map(|days| chrono::Utc::now() - chrono::Duration::days(i64::from(days)));
    let query = nemo_ai::AiUsageQuery {
        since,
        until: None,
        provider_profile_id: args.provider.clone(),
        model: args.model.clone(),
        capability: None,
        operation_type: args.operation_type.clone(),
        operation_id: args.operation.clone(),
        provider_kind: None,
    };
    let usage = engine.usage_store();
    let total = usage.summary(&query).context("lecture de l'usage IA")?;
    let grouped_by = args.by.map(|by| match by {
        AiUsageBy::Profile => nemo_ai::AiUsageGrouping::ProviderProfile,
        AiUsageBy::Kind => nemo_ai::AiUsageGrouping::ProviderKind,
        AiUsageBy::Model => nemo_ai::AiUsageGrouping::Model,
        AiUsageBy::Capability => nemo_ai::AiUsageGrouping::Capability,
        AiUsageBy::Operation => nemo_ai::AiUsageGrouping::OperationType,
        AiUsageBy::Day => nemo_ai::AiUsageGrouping::Day,
    });
    let groups = match grouped_by {
        Some(grouping) => usage.aggregate(&query, grouping).context("agrégation de l'usage IA")?,
        None => Vec::new(),
    };
    Ok(AiUsageReport { since, total, grouped_by, groups })
}
