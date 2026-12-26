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
                AiCommand::List { operation_type, limit } => {
                    let runs =
                        app.list_ai_runs_use_case(&ListAiRunsInput { operation_type, limit })?.data;
                    emit_presentation(
                        cli.json,
                        &super::handlers::ai_views::ai_runs_model(presentation_data_value(&runs)?),
                    )?;
                }
                AiCommand::Show { operation_id } => {
                    let run = app.show_ai_run_use_case(&ShowAiRunInput { operation_id })?.data;
                    emit_presentation(
                        cli.json,
                        &super::handlers::ai_views::ai_run_model(presentation_data_value(&run)?),
                    )?;
                }
                global @ (AiCommand::Usage(_) | AiCommand::Cooldowns { .. }) => {
                    run_global(global, cli.json, None)?;
                }
            };
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}

/// Commandes `nemo ai` communes à tous les vaults : usage et cooldowns.
///
/// `vault_path` sert uniquement à résoudre une référence courte donnée à
/// `--operation` ; l'usage lui-même est lu dans le magasin commun.
pub(super) fn run_global(
    command: AiCommand,
    json: bool,
    vault_path: Option<&std::path::Path>,
) -> Result<()> {
    match command {
        AiCommand::Usage(mut args) => {
            args.operation = args
                .operation
                .take()
                .map(|reference| resolve_usage_operation(&reference, vault_path))
                .transpose()?;
            emit_presentation(
                json,
                &super::handlers::ai_views::ai_usage_model(&ai_usage_report(&args)?)?,
            )?;
        }
        AiCommand::Cooldowns { command } => {
            let engine =
                AiEngine::load(&provider_config_store()?).context("chargement du moteur IA")?;
            match command.unwrap_or(AiCooldownCommand::List) {
                AiCooldownCommand::List => {
                    let cooldowns = engine
                        .active_cooldowns()
                        .context("lecture des cooldowns IA")?
                        .into_iter()
                        .map(|entry| {
                            let until = chrono::DateTime::from_timestamp_millis(entry.until_ms);
                            let until_local = until.map(|until| {
                                until
                                    .with_timezone(&chrono::Local)
                                    .format("%d/%m %H:%M:%S")
                                    .to_string()
                            });
                            let until = until.map(|until| until.to_rfc3339());
                            let seconds = entry.remaining_ms.div_ceil(1_000);
                            serde_json::json!({
                                "profiles": entry.profile_ids,
                                "quota_key": entry.quota_key,
                                "until": until,
                                "until_local": until_local,
                                "remaining": format!("{} min {:02} s", seconds / 60, seconds % 60),
                                "remaining_ms": entry.remaining_ms,
                                "consecutive_failures": entry.consecutive_failures,
                            })
                        })
                        .collect::<Vec<_>>();
                    emit_presentation(
                        json,
                        &super::handlers::ai_views::ai_cooldowns_model(serde_json::json!({
                            "cooldowns": cooldowns
                        })),
                    )?;
                }
                AiCooldownCommand::Clear { profile, all: _ } => {
                    let cleared = engine
                        .clear_cooldowns(profile.as_deref())
                        .context("levée des cooldowns IA")?;
                    emit_presentation(
                        json,
                        &super::handlers::ai_views::ai_cooldowns_cleared_model(
                            serde_json::json!({
                                "status": "cooldowns_cleared",
                                "profile": profile,
                                "cleared": cleared,
                            }),
                            profile.as_deref(),
                            cleared,
                        ),
                    )?;
                }
            }
        }
        AiCommand::List { .. } | AiCommand::Show { .. } => {
            bail!("commande `nemo ai` liée à un vault")
        }
    }
    Ok(())
}

/// Identifiant complet de l'opération désignée par `--operation`, comme
/// `nemo ai show` : un identifiant complet passe tel quel, une référence
/// courte est résolue dans le vault (une référence inconnue ou ambiguë est
/// une erreur, jamais un rapport vide).
fn resolve_usage_operation(
    reference: &str,
    vault_path: Option<&std::path::Path>,
) -> Result<String> {
    let reference = reference.trim();
    if NemoApp::is_full_ai_run_id(reference) {
        return Ok(reference.to_owned());
    }
    let vault_path = vault_path.context(
        "impossible de résoudre une référence courte sans vault ; passe l'identifiant complet ou --vault PATH",
    )?;
    let app = super::open_vault(vault_path)?;
    Ok(app.resolve_ai_run_reference(reference)?)
}

/// Début de la fenêtre des `days` derniers jours, ou une erreur si la date
/// sortirait du calendrier représentable.
fn usage_window_start(days: u32) -> Result<chrono::DateTime<chrono::Utc>> {
    chrono::Duration::try_days(i64::from(days))
        .and_then(|window| chrono::Utc::now().checked_sub_signed(window))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "`--days {days}` remonte avant la plus ancienne date que Nemo sait représenter ; indique une durée plus courte (par exemple `nemo ai usage --days 365`)"
            )
        })
}

fn ai_usage_report(args: &AiUsageArgs) -> Result<super::handlers::ai_views::AiUsageReport> {
    let engine = AiEngine::load(&provider_config_store()?).context("chargement du moteur IA")?;
    let since = args.days.map(usage_window_start).transpose()?;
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
    Ok(super::handlers::ai_views::AiUsageReport { since, total, grouped_by, groups })
}
