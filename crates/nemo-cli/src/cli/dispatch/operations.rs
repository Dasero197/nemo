//! Dispatch des commandes operations de Nemo.
use super::*;

/// Catalogue et rétention des sauvegardes, utilisables sans ouvrir la base du vault.
pub(super) fn run_backup_catalog(
    root: &Path,
    cli: &DispatchOptions,
    args: BackupArgs,
) -> Result<()> {
    if args.exclude_media || args.exclude_sensitive || args.verify {
        bail!(
            "--exclude-media, --exclude-sensitive et --verify ne s'appliquent qu'à `nemo backup` sans sous-commande"
        );
    }
    match args.command {
        Some(BackupCommand::Verify { reference }) => {
            let verification =
                run_with_cli_operation_events("backup.verify", cli.json, |_progress| {
                    NemoApp::verify_backup_reference_at(root, &reference)
                })
                .map_err(|error| {
                    match error.downcast::<nemo_app::AppError>() {
                        Ok(error) => open_vault_error(root, error),
                        Err(other) => other,
                    }
                })?;
            emit_backup_verification(cli.json, &verification)
        }
        Some(BackupCommand::Prune { keep }) => {
            let report = run_with_cli_operation_events("backup.prune", cli.json, |_progress| {
                NemoApp::prune_backups_at(root, usize::from(keep), cli.yes)
            })?;
            emit(cli.json, &report)
        }
        Some(BackupCommand::Remove { reference }) => {
            let removed = run_with_cli_operation_events("backup.remove", cli.json, |_progress| {
                NemoApp::remove_backup_at(root, &reference, cli.yes)
            })?;
            emit(cli.json, &removed)
        }
        _ => {
            let backups =
                NemoApp::list_backups_at(root).map_err(|error| open_vault_error(root, error))?;
            emit_backups_list(cli.json, &backups)
        }
    }
}

pub(super) fn dispatch(
    app: &NemoApp,
    cli: &DispatchOptions,
    command: Command,
) -> Result<Option<Command>> {
    match command {
        Command::Jobs { command } => {
            match command {
                JobsCommand::List(args) => {
                    emit_jobs_list(
                        cli.json,
                        &app.list_processing_jobs_use_case(&ListProcessingJobsInput {
                            state: args.state,
                            limit: args.limit,
                        })?
                        .data,
                    )?;
                }
                JobsCommand::Show { reference } => {
                    emit_job_details(
                        cli.json,
                        &app.show_processing_job_use_case(&ShowProcessingJobInput { reference })?
                            .data,
                    )?;
                }
                JobsCommand::Retry { references } => {
                    batch::for_each(cli, "Relance de job", &references, |reference| {
                        emit_job_card(
                            cli.json,
                            "Traitement relancé",
                            &app.retry_processing_job_use_case(&RetryProcessingJobInput {
                                reference: reference.to_owned(),
                            })?
                            .data,
                            Vec::new(),
                        )
                    })?;
                }
                JobsCommand::Cancel { references } => {
                    batch::for_each(cli, "Annulation de job", &references, |reference| {
                        emit_job_card(
                            cli.json,
                            "Traitement annulé",
                            &app.cancel_processing_job_use_case(&CancelProcessingJobInput {
                                reference: reference.to_owned(),
                            })?
                            .data,
                            Vec::new(),
                        )
                    })?;
                }
            };
            Ok(None)
        }
        Command::Backup(args) => {
            match args.command {
                Some(BackupCommand::List) => {
                    if args.exclude_media || args.exclude_sensitive || args.verify {
                        bail!(
                            "--exclude-media, --exclude-sensitive et --verify ne s'appliquent qu'à `nemo backup` sans sous-commande"
                        );
                    }
                    let backups = app.list_backups_use_case(&ListBackupsInput {})?.data;
                    emit_backups_list(cli.json, &backups)?;
                }
                Some(BackupCommand::Verify { reference }) => {
                    if args.exclude_media || args.exclude_sensitive || args.verify {
                        bail!(
                            "--exclude-media, --exclude-sensitive et --verify ne s'appliquent qu'à `nemo backup` sans sous-commande"
                        );
                    }
                    let verification =
                        run_with_cli_operation_events("backup.verify", cli.json, |_progress| {
                            app.verify_backup_use_case(&VerifyBackupInput { reference })
                                .map(|result| result.data)
                        })?;
                    emit_backup_verification(cli.json, &verification)?;
                }
                Some(BackupCommand::Prune { .. } | BackupCommand::Remove { .. }) => {
                    bail!("cette commande doit être traitée depuis le catalogue de sauvegardes")
                }
                None => {
                    let summary =
                        run_with_cli_operation_events("backup.create", cli.json, |_progress| {
                            app.create_backup_use_case(&CreateBackupInput {
                                exclude_media: args.exclude_media,
                                exclude_sensitive: args.exclude_sensitive,
                            })
                            .map(|result| result.data)
                        })?;
                    let verification = if args.verify {
                        Some(run_with_cli_operation_events(
                            "backup.verify",
                            cli.json,
                            |_progress| {
                                app.verify_backup_path_use_case(&VerifyBackupPathInput {
                                    path: summary.path.clone(),
                                })
                                .map(|result| result.data)
                            },
                        )?)
                    } else {
                        None
                    };
                    emit_backup_created(cli.json, &summary, verification.as_ref())?;
                }
            };
            Ok(None)
        }
        Command::Today => {
            emit_today(cli.json, &app.today_use_case(&TodayInput {})?.data)?;
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}
