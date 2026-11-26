use super::*;

pub(super) fn run() -> Result<ExitCode> {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            let displays_help = matches!(
                error.kind(),
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
            );
            let mut model = nemo_core::PresentationModel::with_title(if displays_help {
                "Nemo"
            } else {
                "Arguments invalides"
            });
            model.add_paragraph(error.to_string().trim_end().to_owned());
            if displays_help {
                super::output::emit_model(false, &model)?;
            } else {
                super::output::emit_model_to_stderr(false, &model)?;
            }
            return Ok(ExitCode::from(u8::try_from(error.exit_code()).unwrap_or(2)));
        }
    };
    nemo_config::initialize().context("chargement des valeurs par défaut de Nemo")?;
    let vault_path = resolve_vault_path(cli.vault.clone())?;
    super::logging::initialize(&cli, vault_path.as_deref())?;

    match cli.command {
        Command::Setup(args) => {
            run_setup(args, cli.no_interactive, cli.json, vault_path)?;
        }
        Command::Discover(args) => {
            let discovery = discover_cli_tree(args.command.as_deref());
            let model = discovery_presentation_model(&discovery);
            emit_presentation(cli.json, &model)?;
        }
        Command::Open { target } => {
            let (path, resource_id) = resolve_open_target(&target, vault_path.as_deref())?;
            let opened_path = open_in_system_app(&path)?;
            emit(
                cli.json,
                &serde_json::json!({
                    "status": "opened",
                    "resource": resource_id,
                    "path": opened_path.display().to_string(),
                }),
            )?;
        }
        Command::Restore(args) => {
            let restore_input = RestoreBackupInput {
                backup_path: args.backup_path.clone(),
                destination: args.destination.clone(),
                dry_run: args.dry_run,
            };
            let report = run_with_cli_operation_events(
                "backup.restore",
                cli.json,
                |_progress| NemoApp::restore_backup_use_case(&restore_input).map(|result| result.data),
            )?;
            if cli.json {
                emit(true, &report)?;
            } else if report.dry_run {
                crate::nemo_print!("{}", presentation::heading_text("Prévalidation de restauration réussie"));
                crate::nemo_print!("{}", presentation::key_value_text("Sauvegarde", &report.backup_id));
                crate::nemo_print!(
                    "{}",
                    presentation::key_value_text(
                        "Destination disponible",
                        &report.destination.display().to_string()
                    )
                );
                crate::nemo_print!(
                    "{}",
                    presentation::key_value_text(
                        "Fichiers",
                        &format!("{} · {} octets", report.files_count, report.total_bytes),
                    )
                );
                crate::nemo_print!(
                    "{}",
                    presentation::key_value_text(
                        "Médias",
                        if report.media_included { "inclus" } else { "exclus" },
                    )
                );
                crate::nemo_print!(
                    "{}",
                    presentation::key_value_text(
                        "SQLite",
                        &format!(
                            "migrations jusqu'à {} · {} document(s) FTS5 reconstruisible(s)",
                            report.database_migration_version, report.search_documents_reindexed
                        ),
                    )
                );
                crate::nemo_println!("Aucun fichier n'a été restauré ; la destination n'a pas été créée.");
            } else {
                crate::nemo_print!("{}", presentation::heading_text("Restauration terminée"));
                crate::nemo_print!(
                    "{}",
                    presentation::key_value_text("Destination", &report.destination.display().to_string())
                );
                crate::nemo_print!(
                    "{}",
                    presentation::key_value_text(
                        "Sauvegarde",
                        &format!(
                            "{} · {} fichier(s) vérifié(s)",
                            report.backup_id, report.files_count
                        ),
                    )
                );
                crate::nemo_print!(
                    "{}",
                    presentation::key_value_text(
                        "SQLite",
                        &format!(
                            "migrations jusqu'à {} · {} document(s) FTS5 reconstruits",
                            report.database_migration_version, report.search_documents_reindexed
                        ),
                    )
                );
            }
        }
        Command::History(args) => {
            let vault_path = vault_path.context(
                "impossible de déterminer le répertoire utilisateur ; passe --vault PATH",
            )?;
            let app = NemoApp::open(&vault_path).with_context(|| {
                format!(
                    "ouverture du vault {}; exécute `nemo init --vault {}`",
                    vault_path.display(),
                    vault_path.display()
                )
            })?;
            if let Some(command) = args.command {
                return history::run(
                    app.vault().root(),
                    command,
                    cli.json,
                    cli.no_interactive,
                    cli.yes,
                );
            }
            if args.git_args.is_empty() {
                bail!(
                    "utilise `nemo history status|log|diff|checkpoint|sync|restore` ou `nemo history -- <arguments Git>`"
                );
            }
            if cli.json {
                bail!(
                    "--json n'est pas compatible avec `nemo history --` : la sortie de Git est relayée sans modification"
                );
            }
            return run_git_history(app.vault().root(), &args.git_args);
        }
        Command::Init(args) => {
            let path = vault_path.clone().context(
                "impossible de déterminer le répertoire utilisateur ; passe --vault PATH",
            )?;
            let app = NemoApp::initialize(&path, args.timezone.as_deref())
                .with_context(|| format!("initialisation de {}", path.display()))?;
            let absolute_path = path
                .canonicalize()
                .with_context(|| format!("résolution du chemin du vault {}", path.display()))?;
            let defaults_path = defaults_config_path()?;
            let mut defaults = load_defaults(&defaults_path)?;
            defaults.set("vault.path", &absolute_path.to_string_lossy())?;
            save_defaults(&defaults_path, &defaults)?;
            emit(
                cli.json,
                &serde_json::json!({
                    "status": "initialized",
                    "vault": app.vault().root().display().to_string(),
                    "timezone": app.config().timezone,
                    "database": app.vault().database_path().display().to_string(),
                }),
            )?;
        }
        Command::Doctor(args) => {
            let vault_path = vault_path.clone().context(
                "impossible de déterminer le répertoire utilisateur ; passe --vault PATH",
            )?;
            let app = NemoApp::open(&vault_path).with_context(|| {
                format!(
                    "ouverture du vault {}; exécute `nemo init` si nécessaire",
                    vault_path.display()
                )
            })?;
            let report = app.doctor_use_case(&DoctorInput { full: args.full }).data;
            if cli.json {
                emit(cli.json, &report)?;
            } else {
                crate::nemo_print!(
                    "{}",
                    presentation::heading_text(&format!(
                        "Nemo {} — doctor {}",
                        report.version,
                        if report.full { "--full" } else { "" }
                    ))
                );
                for check in &report.checks {
                    let marker = match check.status {
                        nemo_app::CheckStatus::Ok => "OK",
                        nemo_app::CheckStatus::OptionalMissing => "OPTIONNEL",
                        nemo_app::CheckStatus::Warning => "ATTENTION",
                        nemo_app::CheckStatus::Error => "ERREUR",
                    };
                    crate::nemo_println!(
                        "{} {}",
                        presentation::status_text(marker),
                        presentation::key_value_text(&check.name, &check.detail).trim_end()
                    );
                }
            }
            if report.has_errors() {
                anyhow::bail!("doctor a détecté au moins une erreur bloquante");
            }
        }
        Command::Questions { command: QuestionsCommand::New(args) } if args.example => {
            if args.input.is_some() || args.course.is_some() {
                bail!("--example ne s'utilise pas avec --input ou --course");
            }
            emit(cli.json, &question_input_examples())?;
        }
        Command::Questions { command: QuestionsCommand::Revise(args) } if args.example => {
            if args.input.is_some() || args.reference.is_some() || args.course.is_some() {
                bail!("--example ne s'utilise pas avec une référence, --input ou --course");
            }
            emit(cli.json, &question_input_examples())?;
        }
        Command::Config { command: ConfigCommand::Providers { command } } => {
            run_provider_config(command, cli.json)?;
        }
        Command::Config { command: ConfigCommand::Defaults { command } } => {
            run_defaults_config(command, cli.json)?;
        }
        Command::Pdf { command } => run_pdf_theme_command(command, cli.json)?,
        command => {
            let vault_path = vault_path.context(
                "impossible de déterminer le répertoire utilisateur ; passe --vault PATH",
            )?;
            let app = NemoApp::open(&vault_path).with_context(|| {
                format!(
                    "ouverture du vault {}; exécute `nemo init --vault {}`",
                    vault_path.display(),
                    vault_path.display()
                )
            })?;
            match command {
                Command::Discover(_) => {
                    bail!("la commande discover doit être traitée avant l'ouverture du vault")
                }
                Command::Config { command: ConfigCommand::Show } => emit(cli.json, app.config())?,
                Command::Config { command: ConfigCommand::Providers { .. } }
                | Command::Config { command: ConfigCommand::Defaults { .. } } => {
                    anyhow::bail!("la configuration utilisateur ne doit pas ouvrir le vault")
                }
                Command::Year { command } => match command {
                    YearCommand::New { label, start, end, timezone } => {
                        let year = app.create_year_use_case(&CreateYearInput {
                            label,
                            start_date: start,
                            end_date: end,
                            timezone,
                        })?.data;
                        app.use_year_use_case(&UseYearInput {
                            year_reference: year.id.to_string(),
                        })?;
                        emit(cli.json, &year)?;
                    }
                    YearCommand::List => {
                        let result = app.list_years_use_case(&ListYearsInput {})?;
                        emit(cli.json, &result.data)?;
                    }
                    YearCommand::Use { reference } => emit(
                        cli.json,
                        &app.use_year_use_case(&UseYearInput { year_reference: reference })?.data,
                    )?,
                    YearCommand::Show { reference } => emit(
                        cli.json,
                        &app.show_year_use_case(&ShowYearInput { year_reference: reference })?.data,
                    )?,
                    YearCommand::Rename { reference, label } => emit(
                        cli.json,
                        &app.rename_year_use_case(&RenameYearInput {
                            year_reference: reference,
                            label,
                        })?.data,
                    )?,
                    YearCommand::Archive { reference } => emit(
                        cli.json,
                        &app.archive_year_use_case(&ArchiveYearInput { year_reference: reference })?.data,
                    )?,
                },
                Command::Course { command } => match command {
                    CourseCommand::New { name, year } => {
                        let course = app.create_course_use_case(&CreateCourseInput {
                            name,
                            year_reference: year,
                        })?.data;
                        app.use_reference_use_case(&UseReferenceInput {
                            reference: course.id.to_string(),
                        })?;
                        emit(cli.json, &course)?;
                    }
                    CourseCommand::List { year } => {
                        let input = ListCoursesInput { year_reference: year };
                        let result = app.list_courses_use_case(&input)?;
                        // Le contrat applicatif est partagé ; la CLI conserve son format historique.
                        emit(cli.json, &result.data)?;
                    }
                    CourseCommand::Show { reference } => emit(
                        cli.json,
                        &app.show_course_details_use_case(&ShowCourseDetailsInput {
                            course_reference: reference,
                        })?.data,
                    )?,
                    CourseCommand::Rename { reference, name } => emit(
                        cli.json,
                        &app.rename_course_use_case(&RenameCourseInput {
                            course_reference: reference,
                            name,
                        })?.data,
                    )?,
                    CourseCommand::Archive { reference } => emit(
                        cli.json,
                        &app.archive_course_use_case(&ArchiveCourseInput { course_reference: reference })?.data,
                    )?,
                },
                Command::Session { command } => match command {
                    SessionCommand::New { course, date, title } => {
                        let session = app.create_session_use_case(&CreateSessionInput {
                            course_reference: course,
                            date,
                            title,
                        })?.data;
                        app.use_reference_use_case(&UseReferenceInput {
                        reference: session.id.to_string(),
                    })?;
                        emit(cli.json, &session)?;
                    }
                    SessionCommand::List { course } => {
                        let input = ListSessionsInput { course_reference: course };
                        let result = app.list_sessions_use_case(&input)?;
                        emit(cli.json, &result.data)?;
                    }
                    SessionCommand::Show { reference } => {
                        let session = app
                            .show_session_use_case(&ShowSessionInput { session_reference: reference })?
                            .data;
                        emit(cli.json, &session)?
                    }
                    SessionCommand::Rename { reference, title } => emit(
                        cli.json,
                        &app.rename_session_use_case(&RenameSessionInput {
                            session_reference: reference,
                            title,
                        })?.data,
                    )?,
                    SessionCommand::Archive { reference } => emit(
                        cli.json,
                        &app.archive_session_use_case(&ArchiveSessionInput {
                            session_reference: reference,
                        })?.data,
                    )?,
                },
                Command::Ingest { command: IngestCommand::Add(args) } => {
                    let result = run_ingest_add(&app, &args, cli.json)?;
                    if let Some(reference) = args.session.as_deref().or(args.course.as_deref()) {
                        app.use_reference_use_case(&UseReferenceInput {
                            reference: reference.to_owned(),
                        })?;
                    }
                    emit(cli.json, &result)?;
                    if !cli.json {
                        emit_ingest_next_actions(&app, &result.material)?;
                    }
                }
                Command::Ingest { command: IngestCommand::Record(record) } => {
                    run_ingest_record(&app, record, cli.json, cli.no_interactive)?;
                }
                Command::Ingest { command: IngestCommand::Discard { capture_id } } => {
                    if !cli.yes {
                        if cli.no_interactive || !io::stdin().is_terminal() {
                            bail!("la suppression de capture exige --yes en mode non interactif");
                        }
                        if !prompt_yes_no(&format!(
                            "Supprimer définitivement le staging de capture `{capture_id}` ?"
                        ))? {
                            bail!("suppression de capture annulée");
                        }
                    }
                    let discarded = app.discard_audio_capture_use_case(&DiscardAudioCaptureInput {
                        capture_id: capture_id.clone(),
                    })?.data;
                    emit(
                        cli.json,
                        &serde_json::json!({
                            "status": if discarded { "discarded" } else { "not_found" },
                            "capture_id": capture_id,
                        }),
                    )?;
                }
                Command::Ingest { command: IngestCommand::Recover(args) } => {
                    if let Some(capture_id) = args.import.as_deref() {
                        let recoveries =
                            app.list_audio_capture_recoveries_use_case(&ListAudioCaptureRecoveriesInput { session_reference: args.session.clone() })?.data;
                        let selected_session = recoveries
                            .candidates
                            .iter()
                            .find(|candidate| candidate.capture_id == capture_id)
                            .map(|candidate| candidate.session_id.clone());
                        if let Some(session_reference) = args.session.as_deref() {
                            if selected_session.is_none() {
                                anyhow::bail!(
                                    "la capture `{capture_id}` n'appartient pas à la séance `{session_reference}` ou n'est pas récupérable"
                                );
                            }
                        }
                        let outcome = run_with_cli_operation_events(
                            "audio.capture.recover",
                            cli.json,
                            |progress| app.recover_audio_capture_use_case(
                                &RecoverAudioCaptureInput { capture_id: capture_id.to_owned() },
                                progress,
                            ).map(|result| result.data),
                        )?;
                        if let Some(session_reference) = selected_session.as_deref() {
                            app.use_reference_use_case(&UseReferenceInput {
                                reference: session_reference.to_owned(),
                            })?;
                        }
                        if cli.json {
                            emit(true, &outcome)?;
                        } else {
                            emit_recovery_outcome(&outcome)?;
                        }
                    } else {
                        let report = app.list_audio_capture_recoveries_use_case(&ListAudioCaptureRecoveriesInput { session_reference: args.session.clone() })?.data;
                        if cli.json {
                            emit(true, &report)?;
                        } else {
                            emit_recovery_report(&report)?;
                            if !cli.no_interactive
                                && io::stdin().is_terminal()
                                && io::stdout().is_terminal()
                                && report.candidates.iter().any(|candidate| candidate.recoverable)
                            {
                                let mut prompt = PresentationModel::with_title("Importer une capture récupérable");
                                prompt.add_paragraph(
                                    "Saisis l'identifiant exact ; Entrée seule conserve les artefacts.",
                                );
                                emit_presentation(false, &prompt)?;
                                let selected = prompt_line("Identifiant de capture > ")?;
                                if !selected.is_empty() {
                                    if let Some(session_reference) = args.session.as_deref() {
                                        let scoped = app.list_audio_capture_recoveries_use_case(&ListAudioCaptureRecoveriesInput {
                                            session_reference: Some(session_reference.to_owned()),
                                        })?.data;
                                        if !scoped.candidates.iter().any(|candidate| {
                                            candidate.capture_id == selected
                                                && candidate.recoverable
                                        }) {
                                            anyhow::bail!(
                                                "la capture `{selected}` n'est pas récupérable dans la séance `{session_reference}`"
                                            );
                                        }
                                    }
                                    let selected_session = report
                                        .candidates
                                        .iter()
                                        .find(|candidate| candidate.capture_id == selected)
                                        .map(|candidate| candidate.session_id.clone());
                                    let outcome = run_with_cli_operation_events(
                                        "audio.capture.recover",
                                        cli.json,
                                        |progress| app.recover_audio_capture_use_case(
                                            &RecoverAudioCaptureInput { capture_id: selected.to_owned() },
                                            progress,
                                        ).map(|result| result.data),
                                    )?;
                                    if let Some(session_reference) = selected_session.as_deref() {
                                        app.use_reference_use_case(&UseReferenceInput {
                                reference: session_reference.to_owned(),
                            })?;
                                    }
                                    emit_recovery_outcome(&outcome)?;
                                }
                            }
                        }
                    }
                }
                Command::Doc { command } => match command {
                    DocCommand::Add(args) => {
                        let result = run_ingest_add(&app, &args, cli.json)?;
                        if let Some(reference) = args.session.as_deref().or(args.course.as_deref())
                        {
                            app.use_reference_use_case(&UseReferenceInput {
                                reference: reference.to_owned(),
                            })?;
                        }
                        emit(cli.json, &result)?;
                        if !cli.json {
                            emit_ingest_next_actions(&app, &result.material)?;
                        }
                    }
                    DocCommand::List(args) => {
                        let entries = list_doc_entries(&app, &args)?;
                        emit_doc_list(cli.json, &app, &entries)?;
                    }
                    DocCommand::Show { reference } => {
                        let material = app
                            .show_material_use_case(&ShowMaterialInput { material_reference: reference })?
                            .data;
                        emit(cli.json, &material)?
                    }
                    DocCommand::Open { reference } => {
                        let material = app
                            .show_material_use_case(&ShowMaterialInput { material_reference: reference })?
                            .data;
                        let path = app.vault().resolve_relative(&material.stored_path)?;
                        let opened_path = open_in_system_app(&path)?;
                        emit(
                            cli.json,
                            &serde_json::json!({
                                "status": "opened",
                                "resource": material.id,
                                "path": opened_path,
                            }),
                        )?;
                    }
                    DocCommand::Link { resource, sessions } => {
                        let sessions = if sessions.is_empty() {
                            vec![app.resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                                session_reference: None,
                            })?.data.id.to_string()]
                        } else {
                            sessions
                        };
                        let linked = app
                            .link_material_use_case(&LinkMaterialInput {
                                material_reference: resource.clone(),
                                session_references: sessions.clone(),
                            })?
                            .data;
                        if sessions.len() == 1 {
                            if let Some(session_reference) = sessions.first() {
                                app.use_reference_use_case(&UseReferenceInput {
                                reference: session_reference.to_owned(),
                            })?;
                            }
                        }
                        emit(
                            cli.json,
                            &serde_json::json!({"new_links": linked, "requested_sessions": sessions.len()}),
                        )?;
                    }
                    DocCommand::Unlink { resource, session } => {
                        let session = app.resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                            session_reference: session.clone(),
                        })?.data;
                        app.unlink_material_use_case(&UnlinkMaterialInput {
                            material_reference: resource.clone(),
                            session_reference: session.id.to_string(),
                        })?;
                        emit(
                            cli.json,
                            &serde_json::json!({"status":"unlinked", "resource":resource, "session":session.id}),
                        )?;
                    }
                    DocCommand::Remove { reference } => {
                        if !cli.yes {
                            if cli.no_interactive || !io::stdin().is_terminal() {
                                bail!(
                                    "la suppression de ressource exige --yes en mode non interactif"
                                );
                            }
                            if !prompt_yes_no(&format!(
                                "Supprimer définitivement la ressource `{reference}` et ses dérivées ?"
                            ))? {
                                bail!("suppression de ressource annulée");
                            }
                        }
                        let material = app
                            .remove_material_use_case(&RemoveMaterialInput {
                                material_reference: reference,
                            })?
                            .data;
                        emit(
                            cli.json,
                            &serde_json::json!({
                                "status": "removed",
                                "resource": material.id,
                                "original_name": material.original_name,
                                "stored_path": material.stored_path,
                            }),
                        )?;
                    }
                },
                Command::Context { command } => match command {
                    ContextCommand::Clear => {
                        app.clear_current_context_use_case(&ClearCurrentContextInput {})?;
                        emit(
                            cli.json,
                            &serde_json::json!({
                                "status":"cleared",
                                "history_preserved": true,
                                "context":app.current_context_use_case(&CurrentContextInput {})?.data,
                            }),
                        )?;
                    }
                    ContextCommand::Set(set) => {
                        if set.year.is_none() && set.course.is_none() && set.session.is_none() {
                            bail!("nemo context set exige au moins --year, --course ou --session");
                        }
                        if let Some(reference) = set.year.as_deref() {
                            app.use_year_use_case(&UseYearInput { year_reference: reference.to_owned() })?;
                        }
                        if let Some(reference) = set.course.as_deref() {
                            app.use_reference_use_case(&UseReferenceInput {
                                reference: reference.to_owned(),
                            })?;
                        }
                        if let Some(reference) = set.session.as_deref() {
                            app.use_reference_use_case(&UseReferenceInput {
                                reference: reference.to_owned(),
                            })?;
                        }
                        emit(
                            cli.json,
                            &serde_json::json!({
                                "status":"selected",
                                "context":app.current_context_use_case(&CurrentContextInput {})?.data,
                            }),
                        )?;
                    }
                    ContextCommand::Use { reference } => {
                        let selected = app
                            .use_reference_use_case(&UseReferenceInput { reference })?
                            .data;
                        let result = match selected {
                            SelectedReference::Course(id) => {
                                serde_json::json!({"type":"course", "id":id})
                            }
                            SelectedReference::Session(id) => {
                                serde_json::json!({"type":"session", "id":id})
                            }
                        };
                        emit(cli.json, &result)?;
                    }
                    ContextCommand::Show(args) => {
                        let today = app.today_use_case(&TodayInput {})?.data;
                        let course_filter = args.course.is_some();
                        let result = if let Some(reference) = args.course {
                            let course = app
                                .show_course_use_case(&ShowCourseInput {
                                    course_reference: reference,
                                })?
                                .data;
                            serde_json::json!({
                                "date": today.date,
                                "context": today.current_context,
                                "active_year": today.active_year,
                                "course": course
                            })
                        } else {
                            serde_json::to_value(&today)?
                        };
                        if cli.json {
                            emit(true, &result)?;
                        } else if course_filter {
                            emit(false, &result)?;
                        } else {
                            crate::nemo_print!("{}", presentation::heading_text("Contexte courant"));
                            crate::nemo_print!("{}", presentation::key_value_text("Date", &today.date.to_string()));
                            crate::nemo_print!("{}", presentation::key_value_text(
                                "Année",
                                today.active_year.as_deref().unwrap_or("—"),
                            ));
                            crate::nemo_print!("{}", presentation::key_value_text(
                                "Cours",
                                today.current_course.as_deref().unwrap_or("—"),
                            ));
                            crate::nemo_print!("{}", presentation::key_value_text(
                                "Séance",
                                today.current_session.as_deref().unwrap_or("—"),
                            ));
                            crate::nemo_println!("Utilise `nemo context use <référence>` pour changer le contexte ou `nemo context clear` pour l'effacer.");
                        }
                    }
                },
                Command::Ai { command } => match command {
                    AiCommand::List => emit(cli.json, &app.list_ai_operations_use_case(&ListAiOperationsInput {})?.data)?,
                    AiCommand::Show { operation_id } => {
                        emit(cli.json, &app.show_ai_operation_use_case(&ShowAiOperationInput { operation_id })?.data)?
                    }
                    AiCommand::Retry { operation_id } => {
                        emit(cli.json, &app.retry_ai_operation_use_case(&RetryAiOperationInput { operation_id })?.data)?
                    }
                    AiCommand::Repair { operation_id, file } => {
                        let bytes = fs::read(&file).with_context(|| {
                            format!("lecture de la correction {}", file.display())
                        })?;
                        let correction: serde_json::Value =
                            serde_json::from_slice(&bytes).context("JSON de correction invalide")?;
                        app.correct_ai_operation_use_case(&CorrectAiOperationInput { operation_id: operation_id.clone(), correction })?;
                        emit(cli.json, &app.retry_ai_operation_use_case(&RetryAiOperationInput { operation_id })?.data)?;
                    }
                },
                Command::Find(args) => emit(cli.json, &app.find_use_case(&FindInput { query: args.query, limit: args.limit })?.data)?,
                Command::Index { command: IndexCommand::Rebuild } => {
                    let indexed = run_with_cli_operation_events(
                        "search.rebuild",
                        cli.json,
                        |progress| app.rebuild_search_index_use_case_with_progress(
                            &RebuildSearchIndexInput {},
                            progress,
                        ).map(|result| result.data),
                    )?;
                    emit(cli.json, &serde_json::json!({"status":"rebuilt", "documents":indexed}))?;
                }
                Command::Audio { command } => match command {
                    AudioCommand::Devices => {
                        let devices = app.list_audio_input_devices_use_case(&ListAudioInputDevicesInput {})?.data;
                        if cli.json {
                            emit(true, &devices)?;
                        } else if devices.is_empty() {
                            crate::nemo_println!(
                                "{}",
                                presentation::status_text("Aucun périphérique d'entrée audio détecté.")
                            );
                        } else {
                            let rows = devices
                                .iter()
                                .enumerate()
                                .map(|(index, device)| {
                                    let configuration = device.default_config.as_ref().map_or_else(
                                        || {
                                            device
                                                .configuration_error
                                                .clone()
                                                .unwrap_or_else(|| "indisponible".to_owned())
                                        },
                                        |config| {
                                            format!(
                                                "{} Hz · {} canal(aux) · {}",
                                                config.sample_rate_hz,
                                                config.channels,
                                                config.sample_format
                                            )
                                        },
                                    );
                                    vec![
                                        (index + 1).to_string(),
                                        device.name.clone(),
                                        if device.is_default { "Oui" } else { "Non" }.to_owned(),
                                        device
                                            .id
                                            .clone()
                                            .unwrap_or_else(|| "indisponible".to_owned()),
                                        configuration,
                                    ]
                                })
                                .collect::<Vec<_>>();
                            emit_table(cli.json, "Périphériques audio", &["#", "Périphérique", "Défaut", "ID", "Configuration"], &rows, &[])?;
                        }
                    }
                    AudioCommand::List { session, course, year } => {
                        let resources = app.list_audio_resources_use_case(&ListAudioResourcesInput {
                            session_reference: session,
                            course_reference: course,
                            year_reference: year,
                        })?.data;
                        if cli.json {
                            emit(true, &resources)?;
                        } else if resources.is_empty() {
                            crate::nemo_println!("{}", presentation::status_text("Aucune ressource audio trouvée."));
                        } else {
                            let rows = resources
                                .iter()
                                .map(|entry| {
                                    vec![
                                        entry.material.id.short_ref(),
                                        entry.material.original_name.clone(),
                                        entry.material.media_kind.to_string(),
                                        entry.material.stored_path.clone(),
                                        entry.session_ids.len().to_string(),
                                    ]
                                })
                                .collect::<Vec<_>>();
                            emit_table(cli.json, "Ressources audio", &["ID", "Nom", "Format", "Chemin", "Séances"], &rows, &[1])?;
                        }
                    }
                    AudioCommand::Show { audio_id, session, course, year } => {
                        let resources = app.list_audio_resources_use_case(&ListAudioResourcesInput {
                            session_reference: session,
                            course_reference: course,
                            year_reference: year,
                        })?.data;
                        if !resources.iter().any(|entry| {
                            entry.material.id.short_ref() == audio_id
                                || entry.material.id.to_string() == audio_id
                        }) {
                            bail!("ressource audio introuvable : {audio_id}");
                        }
                        let outcome = app.show_audio_resource_use_case(&ShowMaterialInput { material_reference: audio_id })?.data;
                        emit(cli.json, &outcome)?;
                    }
                    AudioCommand::Inspect { reference } => {
                        let input = InspectAudioInput { material_reference: reference };
                        let result = run_with_cli_operation_events(
                            "audio.inspect",
                            cli.json,
                            |progress| app.inspect_audio_use_case(&input, progress).map(|result| result.data),
                        )?;
                        emit(cli.json, &result)?;
                    }
                    AudioCommand::Play { reference, normalized } => {
                        let path = app.resolve_audio_playback_path(&reference, normalized)?;
                        let opened = open_in_system_app(&path)?;
                        emit(
                            cli.json,
                            &serde_json::json!({
                                "status": "opened",
                                "kind": if normalized { "normalized" } else { "original" },
                                "path": opened.display().to_string(),
                            }),
                        )?;
                    }
                    AudioCommand::Normalize { reference, enhance, open } => {
                        let options = AudioNormalizationOptions {
                            enhancement: enhance.into(),
                            ..AudioNormalizationOptions::default()
                        };
                        let input = NormalizeAudioInput {
                            material_reference: reference,
                            options,
                        };
                        let outcome = run_with_cli_operation_events(
                            "audio.normalize",
                            cli.json,
                            |progress| app.normalize_audio_use_case(&input, progress).map(|result| result.data),
                        )?;
                        if open {
                            let path = app.vault().resolve_relative(&outcome.output_path)?;
                            open_in_system_app(&path)?;
                        }
                        emit(cli.json, &outcome)?;
                    }
                },
                Command::Extract(args) => {
                    let defaults = load_defaults(&defaults_config_path()?)?;
                    let ocr = resolve_boolean_option(
                        args.ocr,
                        args.no_ocr,
                        defaults.values.get("extract.ocr").map(String::as_str),
                        nemo_config::defaults().document_extraction.ocr,
                    )?;
                    let requested_languages = args
                        .ocr_languages
                        .or_else(|| defaults.values.get("extract.ocr_languages").cloned())
                        .unwrap_or_else(|| {
                            nemo_config::defaults().document_extraction.ocr_languages.clone()
                        });
                    let languages = validate_ocr_languages(&requested_languages)?;
                    let input = ExtractPdfInput {
                        material_reference: args.reference.clone(),
                        ocr,
                        ocr_languages: languages.to_owned(),
                    };
                    let result = run_with_cli_operation_events("pdf.extract", cli.json, |progress| {
                        app.extract_pdf_use_case(&input, progress).map(|result| result.data)
                    })?;
                    let extraction = &result.extraction;
                    let rendered = extraction
                        .pages
                        .iter()
                        .map(|page| {
                            let blocks = page
                                .blocks
                                .iter()
                                .map(|block| {
                                    let origin = match block.origin {
                                        nemo_docs::ExtractionOrigin::Native => "NATIF",
                                        nemo_docs::ExtractionOrigin::Ocr => "OCR",
                                    };
                                    let image = block
                                        .image_index
                                        .map(|index| format!(" · image {index}"))
                                        .unwrap_or_default();
                                    let overlap = if block.possible_overlap_with_native {
                                        " · chevauchement possible avec le natif"
                                    } else {
                                        ""
                                    };
                                    format!("[{origin}{image}{overlap}]\n{}", block.text)
                                })
                                .collect::<Vec<_>>()
                                .join("\n\n");
                            let content = if page.blocks.is_empty() { &page.text } else { &blocks };
                            format!(
                                "--- Page {} ({:?}) ---\n{}\n",
                                page.page_number, page.extraction_method, content
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    if let Some(path) = args.output.as_deref() {
                        let bytes = if cli.json {
                            serde_json::to_vec_pretty(extraction)?
                        } else {
                            rendered.into_bytes()
                        };
                        write_new_export(path, &bytes)?;
                        if cli.json {
                            emit(
                                true,
                                &serde_json::json!({
                                    "status": "exported",
                                    "path": path.display().to_string(),
                                    "pages": extraction.pages.len(),
                                    "job_reference": result.job.id.short_ref(),
                                    "run_reference": result.run.id.short_ref(),
                                    "artifact_path": result.output_path,
                                }),
                            )?;
                        } else {
                            crate::nemo_println!("Extraction exportée : {}", path.display());
                            crate::nemo_println!(
                                "Pages : {} · avec natif : {} · avec OCR : {} · mixtes : {} · OCR tentées : {} · images détectées : {} · vides : {}",
                                extraction.pages.len(),
                                extraction.native_pages,
                                extraction.ocr_pages,
                                extraction.mixed_pages,
                                extraction.ocr_attempted_pages,
                                extraction.embedded_images_detected,
                                extraction.empty_pages
                            );
                            crate::nemo_println!(
                                "Job / run : {} / {}",
                                result.job.id.short_ref(),
                                result.run.id.short_ref()
                            );
                            crate::nemo_println!("Artefact Nemo : {}", result.output_path);
                            if args.open {
                                open_in_system_app(path)?;
                            }
                        }
                    } else if cli.json {
                        emit(true, &result)?;
                        if args.open {
                            let artifact = app.vault().resolve_relative(&result.output_path)?;
                            open_in_system_app(&artifact)?;
                        }
                    } else {
                        crate::nemo_println!(
                            "Pages : {} · avec natif : {} · avec OCR : {} · mixtes : {} · OCR tentées : {} · images détectées : {} · vides : {}",
                            extraction.pages.len(),
                            extraction.native_pages,
                            extraction.ocr_pages,
                            extraction.mixed_pages,
                            extraction.ocr_attempted_pages,
                            extraction.embedded_images_detected,
                            extraction.empty_pages
                        );
                        crate::nemo_println!(
                            "Job / run : {} / {}",
                            result.job.id.short_ref(),
                            result.run.id.short_ref()
                        );
                        crate::nemo_println!("Artefact Nemo : {}", result.output_path);
                        if args.open {
                            let artifact = app.vault().resolve_relative(&result.output_path)?;
                            open_in_system_app(&artifact)?;
                        } else {
                            crate::nemo_println!(
                                "Le texte complet est conservé dans l’artefact JSON et n’est pas réaffiché dans le terminal."
                            );
                            crate::nemo_println!(
                                "Utilise --output FICHIER pour exporter du texte ou --open pour l’ouvrir."
                            );
                        }
                    }
                }
                Command::Build { command, mut args } => {
                    let list_elements = match command {
                        Some(PdfBuildCommand::ListBuilds { course }) => {
                            if args.session.is_some()
                                || args.open
                                || args.output.is_some()
                                || args.theme.is_some()
                                || args.theme_file.is_some()
                                || args.include.is_some()
                                || args.exclude.is_some()
                            {
                                bail!(
                                    "`build list-builds` n'accepte que --course et les options globales"
                                );
                            }
                            let course = app.show_course_use_case(&ShowCourseInput {
                                course_reference: course.clone(),
                            })?.data;
                            let course_id = course.id.to_string();
                            let records = list_pdf_builds(&app, &course_id)?;
                            emit_pdf_builds(cli.json, &course_id, &course.name, &records)?;
                            return Ok(ExitCode::SUCCESS);
                        }
                        Some(PdfBuildCommand::ListElements {
                            session,
                            profile,
                            include,
                            exclude,
                            detail_level,
                        }) => {
                            args.session = session;
                            if let Some(profile) = profile {
                                args.profile = profile;
                            }
                            args.include = include.or(args.include);
                            args.exclude = exclude.or(args.exclude);
                            if let Some(detail_level) = detail_level {
                                args.detail_level = detail_level;
                            }
                            true
                        }
                        None => false,
                    };
                    if args.open && list_elements {
                        bail!("--open ne s'utilise pas avec `build list-elements`");
                    }
                    let options = SelectionOptions::parse(
                        args.profile.into(),
                        args.include.as_deref(),
                        args.exclude.as_deref(),
                        args.detail_level.into(),
                    )?;
                    let session = app.resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                        session_reference: args.session.clone(),
                    })?.data;
                    if args.session.is_some() {
                        app.use_reference_use_case(&UseReferenceInput {
                        reference: session.id.to_string(),
                    })?;
                    }
                    let detail_level = match args.detail_level {
                        PdfBuildDetailLevel::Compact => "compact",
                        PdfBuildDetailLevel::Standard => "standard",
                        PdfBuildDetailLevel::Detailed => "detailed",
                    };
                    match args.format {
                        PdfBuildFormat::Pdf => {
                            if list_elements {
                                if args.output.is_some()
                                    || args.open
                                    || args.theme.is_some()
                                    || args.theme_file.is_some()
                                {
                                    bail!(
                                        "--output et les options de thème ne s'utilisent pas avec `build list-elements`"
                                    );
                                }
                                let catalog = app.load_digest_export_catalog_use_case(&LoadDigestExportCatalogInput {
                                    session_reference: session.id.to_string(),
                                })?.data;
                                let selected_categories = match options.resolve(&catalog.catalog) {
                                    Ok(categories) => categories,
                                    Err(nemo_export::ExportError::EmptySelection)
                                        if args.include.is_none() && args.exclude.is_none() =>
                                    {
                                        Vec::new()
                                    }
                                    Err(error) => return Err(error.into()),
                                };
                                emit_pdf_export_catalog(
                                    cli.json,
                                    &catalog,
                                    options.profile,
                                    detail_level,
                                    &selected_categories,
                                )?;
                            } else {
                                let theme_bundle = args
                                    .theme
                                    .as_deref()
                                    .map(|name| {
                                        pdf_export::load_theme(&pdf_themes_directory()?, name)
                                    })
                                    .transpose()?;
                                let theme = match (
                                    theme_bundle.as_ref(),
                                    args.theme_file.as_deref(),
                                ) {
                                    (Some(bundle), None) => bundle.theme.clone(),
                                    (None, Some(path)) => read_pdf_theme_file(path)?,
                                    (None, None) => PdfTheme::default(),
                                    (Some(_), Some(_)) => {
                                        bail!(
                                            "--theme et --theme-file sont mutuellement exclusifs"
                                        );
                                    }
                                };
                                let document = app.build_digest_export_document_use_case(&BuildDigestExportDocumentInput {
                                    session_reference: session.id.to_string(),
                                    options: options.clone(),
                                })?.data;
                                let output_path = match args.output.clone() {
                                    Some(path) => path,
                                    None => {
                                        let timestamp = SystemTime::now()
                                            .duration_since(UNIX_EPOCH)
                                            .context("horloge système antérieure à l'époque Unix")?
                                            .as_nanos();
                                        PathBuf::from(format!(
                                            "nemo-{}-r{}-{timestamp}.pdf",
                                            session.id.short_ref(),
                                            document.metadata.review_revision
                                        ))
                                    }
                                };
                                let manifest_path = pdf_export::compile_pdf_document(
                                    &document,
                                    &theme,
                                    theme_bundle.as_ref(),
                                    &output_path,
                                )?;
                                let output_path =
                                    fs::canonicalize(&output_path).with_context(|| {
                                        format!(
                                            "résolution du PDF construit {}",
                                            output_path.display()
                                        )
                                    })?;
                                let manifest_path =
                                    fs::canonicalize(&manifest_path).with_context(|| {
                                        format!(
                                            "résolution du manifeste PDF {}",
                                            manifest_path.display()
                                        )
                                    })?;
                                let build_record_path = record_pdf_build(
                                    &app,
                                    &session,
                                    &document,
                                    "pdf",
                                    &output_path,
                                    Some(&manifest_path),
                                )?;
                                let open_command = open_command(&output_path);
                                if args.open {
                                    open_in_system_app(&output_path)?;
                                }
                                let mut output = serde_json::json!({
                                    "status": "pdf_created",
                                    "format": "pdf",
                                    "path": output_path.display().to_string(),
                                    "manifest_path": manifest_path.display().to_string(),
                                    "run_reference": document.metadata.digest_run_ref,
                                    "session_id": session.id.to_string(),
                                    "review_revision": document.metadata.review_revision,
                                    "profile": document.profile.as_str(),
                                    "detail_level": detail_level,
                                    "selected_categories": document.selected_categories.iter().map(|category| category.as_str()).collect::<Vec<_>>(),
                                    "theme": theme.theme.name,
                                    "open_command": open_command,
                                    "catalog_record": build_record_path.display().to_string(),
                                });
                                if args.open {
                                    output["opened"] = serde_json::Value::Bool(true);
                                }
                                if cli.json {
                                    emit(true, &output)?;
                                } else {
                                    crate::nemo_println!("PDF créé : {}", output_path.display());
                                    crate::nemo_println!("Manifeste : {}", manifest_path.display());
                                    crate::nemo_println!("Ouvrir : {open_command}");
                                    crate::nemo_println!("Catalogue : {}", build_record_path.display());
                                    if args.open {
                                        crate::nemo_println!("Ouvert dans l'application système.");
                                    }
                                    crate::nemo_println!(
                                        "Run {} · révision de revue {} · thème {}",
                                        document.metadata.digest_run_ref,
                                        document.metadata.review_revision,
                                        theme.theme.name
                                    );
                                }
                            }
                        }
                        PdfBuildFormat::Typst => {
                            if list_elements {
                                bail!("`build list-elements` est réservé au format pdf");
                            }
                            if args.theme.is_some() {
                                bail!(
                                    "--theme sélectionne un thème installé pour la compilation PDF ; utilisez --theme-file pour un rendu Typst seul"
                                );
                            }
                            let output_path = args
                                .output
                                .as_deref()
                                .context("--output PATH est requis avec `--format typst`")?;
                            if output_path.extension().and_then(|extension| extension.to_str())
                                != Some("typ")
                            {
                                bail!("le fichier source Typst doit porter l'extension .typ");
                            }
                            let theme = match args.theme_file.as_deref() {
                                Some(path) => read_pdf_theme_file(path)?,
                                None => PdfTheme::default(),
                            };
                            let document = app.build_digest_export_document_use_case(
                                &BuildDigestExportDocumentInput {
                                    session_reference: session.id.to_string(),
                                    options: options.clone(),
                                },
                            )?.data;
                            let source = render_typst_source(&document, &theme)?;
                            write_new_export(output_path, source.as_bytes())?;
                            let output_path = fs::canonicalize(output_path).with_context(|| {
                                format!(
                                    "résolution de la source Typst construite {}",
                                    output_path.display()
                                )
                            })?;
                            let build_record_path = record_pdf_build(
                                &app,
                                &session,
                                &document,
                                "typst",
                                &output_path,
                                None,
                            )?;
                            let open_command = open_command(&output_path);
                            if args.open {
                                open_in_system_app(&output_path)?;
                            }
                            let mut output = serde_json::json!({
                                "status": "typst_source_created",
                                "format": "typst",
                                "path": output_path.display().to_string(),
                                "run_reference": document.metadata.digest_run_ref,
                                "session_id": session.id.to_string(),
                                "review_revision": document.metadata.review_revision,
                                "profile": document.profile.as_str(),
                                "detail_level": detail_level,
                                "selected_categories": document.selected_categories.iter().map(|category| category.as_str()).collect::<Vec<_>>(),
                                "theme": theme.theme.name,
                                "open_command": open_command,
                                "catalog_record": build_record_path.display().to_string(),
                            });
                            if args.open {
                                output["opened"] = serde_json::Value::Bool(true);
                            }
                            if cli.json {
                                emit(true, &output)?;
                            } else {
                                crate::nemo_println!("Source Typst créé : {}", output_path.display());
                                crate::nemo_println!("Ouvrir : {open_command}");
                                crate::nemo_println!("Catalogue : {}", build_record_path.display());
                                if args.open {
                                    crate::nemo_println!("Ouverte dans l'application système.");
                                }
                                crate::nemo_println!(
                                    "Run {} · révision de revue {} · thème {}",
                                    document.metadata.digest_run_ref,
                                    document.metadata.review_revision,
                                    theme.theme.name
                                );
                            }
                        }
                    }
                }
                Command::Transcribe(args) => {
                    let defaults = load_defaults(&defaults_config_path()?)?;
                    let model = args.model
                        .or_else(|| defaults.values.get("transcription.model").map(PathBuf::from))
                        .or_else(|| std::env::var_os("NEMO_WHISPER_MODEL").map(PathBuf::from))
                        .context("modèle Whisper absent ; passe --model PATH ou configure `nemo config defaults set transcription.model PATH`")?;
                    let language = args
                        .language
                        .or_else(|| defaults.values.get("transcription.language").cloned())
                        .unwrap_or_else(|| nemo_config::defaults().transcription.language.clone());
                    let threads = args
                        .threads
                        .or_else(|| {
                            defaults
                                .values
                                .get("transcription.threads")
                                .and_then(|value| value.parse::<usize>().ok())
                        })
                        .unwrap_or(nemo_config::defaults().transcription.threads);
                    if !(1..=64).contains(&threads) {
                        anyhow::bail!("le nombre de threads doit être compris entre 1 et 64");
                    }
                    let lexicon_terms = match args.lexicon.as_deref() {
                        Some(path) => read_lexicon_file(path)?,
                        None => Vec::new(),
                    };
                    let options = TranscriptionOptions {
                        language,
                        threads,
                        initial_prompt: args.prompt,
                        lexicon_terms,
                    };
                    let input = TranscribeAudioInput {
                        material_reference: args.reference,
                        model_path: model,
                        options,
                    };
                    let outcome = run_with_cli_operation_events(
                        "audio.transcribe",
                        cli.json,
                        |progress| app.transcribe_audio_use_case(&input, progress).map(|result| result.data),
                    )?;
                    if cli.json {
                        emit(true, &outcome)?;
                    } else {
                        emit_transcription_summary(&outcome)?;
                        emit_transcription_next_actions(&app, &outcome.material_id)?;
                    }
                }
                Command::Digest { command: DigestCommand::Prepare(args) } => {
                    let defaults = load_defaults(&defaults_config_path()?)?;
                    let session = app.resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                        session_reference: args.session.clone(),
                    })?.data;
                    let ocr = resolve_boolean_option(
                        args.ocr,
                        args.no_ocr,
                        defaults.values.get("extract.ocr").map(String::as_str),
                        nemo_config::defaults().document_extraction.ocr,
                    )?;
                    let requested_languages = args
                        .ocr_languages
                        .or_else(|| defaults.values.get("extract.ocr_languages").cloned())
                        .unwrap_or_else(|| {
                            nemo_config::defaults().document_extraction.ocr_languages.clone()
                        });
                    let languages = validate_ocr_languages(&requested_languages)?;
                    let session_reference = session.id.to_string();
                    let input = PrepareDigestContextInput {
                        session_reference: session_reference.clone(),
                        ocr,
                        ocr_languages: languages.to_owned(),
                        excluded_material_references: args.excluded_materials.clone(),
                    };
                    let packet = run_with_cli_operation_events("digest.prepare", cli.json, |progress| {
                        app.prepare_digest_context_use_case(&input, progress).map(|result| result.data)
                    })?;
                    if args.session.is_some() {
                        app.use_reference_use_case(&UseReferenceInput {
                            reference: session_reference.to_owned(),
                        })?;
                    }
                    let path = format!(
                        ".nemo/digests/prepared/{}/{}.json",
                        packet.session_id, packet.packet_id
                    );
                    let plan_path = format!(
                        ".nemo/digests/plans/{}/{}.json",
                        packet.session_id, packet.packet_id
                    );
                    if cli.json {
                        emit(
                            true,
                            &serde_json::json!({
                                "status": packet.status,
                                "packet_id": packet.packet_id,
                                "session_id": packet.session_id,
                                "session_title": packet.session_title,
                                "chunk_count": packet.chunks.len(),
                                "lexicon_term_count": packet.lexicon_terms.len(),
                                "omitted_material_count": packet.omitted_materials.len(),
                                "omitted_materials": packet.omitted_materials,
                                "path": path,
                                "generation_plan_path": plan_path,
                            }),
                        )?;
                    } else {
                        crate::nemo_print!(
                            "{}",
                            presentation::heading_text("Paquet de contexte préparé — aucun digest IA généré")
                        );
                        crate::nemo_print!(
                            "{}",
                            presentation::key_value_text(
                                "Séance",
                                &format!("{} · {}", packet.session_title, packet.session_id)
                            )
                        );
                        crate::nemo_print!(
                            "{}",
                            presentation::key_value_text(
                                "Contenu",
                                &format!(
                                    "{} extrait(s) · {} terme(s) de lexique · {} ressource(s) ignorée(s)",
                                    packet.chunks.len(),
                                    packet.lexicon_terms.len(),
                                    packet.omitted_materials.len()
                                ),
                            )
                        );
                        crate::nemo_print!("{}", presentation::key_value_text("Fichier", &path));
                        crate::nemo_print!("{}", presentation::key_value_text("Plan de génération", &plan_path));
                        for omitted in packet.omitted_materials {
                            crate::nemo_println!(
                                "{}",
                                presentation::status_text(&format!(
                                    "Ignoré : {} [{}] — {}",
                                    omitted.title, omitted.media_kind, omitted.reason
                                ))
                            );
                        }
                    }
                }
                Command::Digest { command: DigestCommand::Run(args) } => {
                    let registry = load_provider_registry(&provider_config_path()?)?;
                    let defaults = load_defaults(&defaults_config_path()?)?;
                    let detail_level =
                        resolve_digest_detail_level(args.detail_level.as_deref(), &defaults)?;
                    let available = registry
                        .providers
                        .iter()
                        .map(|profile| profile.id.clone())
                        .collect::<Vec<_>>();
                    let resolved_provider = defaults
                        .resolve(
                            "digest.provider",
                            args.provider.as_deref(),
                            registry.default_provider.as_deref(),
                            &available,
                        )
                        .context("impossible de choisir le fournisseur LLM")?;
                    let stored_profile =
                        registry.get(&resolved_provider.value).cloned().with_context(|| {
                            format!("profil fournisseur `{}` introuvable", resolved_provider.value)
                        })?;
                    let mut profile = stored_profile.clone();
                    apply_digest_profile_defaults(&mut profile, args.model.as_deref(), &defaults)?;
                    if !stored_profile.fallback_profiles.is_empty()
                        && profile.model != stored_profile.model
                    {
                        bail!(
                            "le modèle a été remplacé pour ce run, mais la chaîne fallback est liée aux limites de contexte du modèle enregistré ; modifie le profil avec `nemo config providers add` avant d'utiliser un autre modèle"
                        );
                    }
                    let session = app.resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                        session_reference: args.session.clone(),
                    })?.data;
                    let session_reference = session.id.to_string();
                    let route_profiles = registry.fallback_chain(&profile.id).context(
                        "impossible de résoudre la chaîne fallback du fournisseur digest",
                    )?;
                    let provider_owner: Box<dyn LlmProvider> = if route_profiles.len() == 1 {
                        Box::new(ProviderAdapter::from_profile(
                            profile.clone(),
                            &KeyringCredentialResolver,
                        )?)
                    } else {
                        let mut routes = Vec::with_capacity(route_profiles.len());
                        for route_profile in route_profiles {
                            let mut route_profile = if route_profile.id == profile.id {
                                profile.clone()
                            } else {
                                route_profile
                            };
                            if route_profile.id != profile.id {
                                apply_digest_non_model_defaults(&mut route_profile, &defaults)
                                    .context(
                                        "application des paramètres digest au profil fallback",
                                    )?;
                            }
                            match ProviderAdapter::from_profile(
                                route_profile.clone(),
                                &KeyringCredentialResolver,
                            ) {
                                Ok(adapter) => routes.push(ProviderRoute::available(
                                    route_profile,
                                    Box::new(adapter),
                                )?),
                                Err(_) => routes.push(ProviderRoute::unavailable(route_profile)?),
                            }
                        }
                        Box::new(FallbackProvider::new_with_runtime_manager(
                            routes,
                            ProviderRuntimeManager::global(),
                        )?)
                    };
                    let mut progress = DigestProgressReporter::new(cli.json)?;
                    progress.report(ExecutionProgress::activity(format!(
                        "Digest — {} · profil {} · modèle {}",
                        session.title, profile.id, profile.model
                    )));
                    let generation = nemo_app::run_with_operation_events(
                        "digest.run",
                        None,
                        &mut |event| progress.report_operation_event(event),
                        |operation_progress| {
                            app.run_digest_use_case(
                                &RunDigestInput {
                                    session_reference: session_reference.clone(),
                                    packet_reference: args.packet_reference.clone(),
                                    detail_level,
                                },
                                &profile,
                                provider_owner.as_ref(),
                                operation_progress,
                            ).map(|result| result.data)
                        },
                    );
                    progress.finish()?;
                    let outcome = match generation {
                        Ok(outcome) => outcome,
                        Err(error) => {
                            let detail = format!("{error:#}");
                            if !cli.json
                                && (detail.contains("503")
                                    || detail.contains("502")
                                    || detail.contains("504"))
                            {
                                crate::nemo_eprintln!(
                                    "\nLe fournisseur est temporairement indisponible. La préparation et le dernier paquet sont conservés."
                                );
                                crate::nemo_eprintln!(
                                    "Attends quelques instants, puis relance : nemo digest run"
                                );
                            } else if !cli.json && detail.contains("429") {
                                crate::nemo_eprintln!("\nLe quota ou le débit du fournisseur est atteint.");
                                crate::nemo_eprintln!(
                                    "Vérifie le compte Gemini puis relance : nemo digest run"
                                );
                            }
                            return Err(error.into());
                        }
                    };
                    if args.session.is_some() {
                        app.use_reference_use_case(&UseReferenceInput {
                            reference: session_reference.to_owned(),
                        })?;
                    }
                    if cli.json {
                        emit(true, &outcome)?;
                    } else {
                        crate::nemo_print!(
                            "{}",
                            presentation::heading_text("Digest généré et validé — revue humaine requise")
                        );
                        crate::nemo_print!(
                            "{}",
                            presentation::key_value_text(
                                "Séance",
                                &format!("{} · {}", outcome.session_title, outcome.session_id)
                            )
                        );
                        crate::nemo_print!(
                            "{}",
                            presentation::key_value_text(
                                "Fournisseur demandé",
                                &format!(
                                    "{} / {} / {}",
                                    outcome.provider_profile_id,
                                    outcome.provider_kind,
                                    outcome.model
                                ),
                            )
                        );
                        crate::nemo_print!(
                            "{}",
                            presentation::key_value_text(
                                "Profils utilisés",
                                &if outcome.provider_profiles_used.is_empty() {
                                    "aucun".to_owned()
                                } else {
                                    outcome.provider_profiles_used.join(", ")
                                },
                            )
                        );
                        crate::nemo_print!(
                            "{}",
                            presentation::key_value_text(
                                "Éléments / état",
                                &format!("{} · {}", outcome.item_count, outcome.review_state),
                            )
                        );
                        crate::nemo_print!(
                            "{}",
                            presentation::key_value_text(
                                "Job / run",
                                &format!("{} · {}", outcome.job_reference, outcome.run_reference),
                            )
                        );
                        crate::nemo_print!("{}", presentation::key_value_text("Digest", &outcome.digest_path));
                        crate::nemo_print!(
                            "{}",
                            presentation::key_value_text("Réponse brute", &outcome.raw_response_path)
                        );
                    }
                }
                Command::Digest {
                    command: DigestCommand::Inspect { operation_id },
                } => {
                    emit(cli.json, &app.show_ai_operation_use_case(&ShowAiOperationInput { operation_id })?.data)?;
                }
                Command::Digest {
                    command: DigestCommand::Retry { operation_id },
                } => {
                    let inspection = app.retry_ai_operation_use_case(&RetryAiOperationInput {
                        operation_id,
                    })?.data;
                    emit(cli.json, &inspection)?;
                }
                Command::Digest {
                    command: DigestCommand::Repair(DigestRepairArgs {
                        operation_id,
                        file,
                    }),
                } => {
                    let bytes = fs::read(&file).with_context(|| {
                        format!("lecture de la correction {}", file.display())
                    })?;
                    let correction: serde_json::Value =
                        serde_json::from_slice(&bytes).context("JSON de correction invalide")?;
                    app.correct_ai_operation_use_case(&CorrectAiOperationInput { operation_id: operation_id.clone(), correction })?;
                    let inspection = app.retry_ai_operation_use_case(&RetryAiOperationInput {
                        operation_id,
                    })?.data;
                    emit(cli.json, &inspection)?;
                }
                Command::Digest {
                    command: DigestCommand::Runs { command: DigestRunsCommand::List { limit } },
                } => {
                    let runs = app.list_resumable_digest_runs_use_case(&ListResumableDigestRunsInput {
                        limit,
                    })?.data;
                    if cli.json {
                        emit(true, &runs)?;
                    } else if runs.is_empty() {
                        crate::nemo_println!(
                            "Aucun run Map-Reduce avec checkpoints de reprise n'a été trouvé parmi les 100 derniers jobs."
                        );
                    } else {
                        let rows = runs
                            .iter()
                            .map(|run| {
                                vec![
                                    run.run_reference.clone(),
                                    format!("{} / {}", run.job_state, run.run_state),
                                    format!("{} / {}", run.attempt_count, run.max_attempts),
                                    format!("{} / {}", run.map_succeeded_count, run.map_unit_count),
                                    run.map_checkpoint_state.clone(),
                                    run.provider_profile_id.clone(),
                                    if run.can_resume {
                                        "oui".to_owned()
                                    } else {
                                        "non".to_owned()
                                    },
                                ]
                            })
                            .collect::<Vec<_>>();
                        emit_table(cli.json, "Runs Digest reprenables", &[
                                    "Run",
                                    "Job / tentative",
                                    "Essais",
                                    "Map validé",
                                    "Checkpoint Map",
                                    "Profil",
                                    "Reprise"
                                ], &rows, &[1, 2, 3, 6])?;
                        for run in runs.iter().filter(|run| {
                            run.failure_message.is_some() || run.map_unit_error.is_some()
                        }) {
                            crate::nemo_println!("\nDiagnostic du run {} :", run.run_reference);
                            if let Some(code) = run.failure_code.as_deref() {
                                crate::nemo_println!("  Code : {code}");
                            }
                            if let Some(message) = run.failure_message.as_deref() {
                                crate::nemo_println!("  Échec du traitement : {message}");
                            }
                            if let Some(unit_id) = run.failed_map_unit.as_deref() {
                                crate::nemo_println!("  Unité Map : {unit_id}");
                            }
                            if let Some(message) = run.map_unit_error.as_deref() {
                                crate::nemo_println!("  Détail Map : {message}");
                            }
                            crate::nemo_println!("  Détails complets : nemo jobs show {}", run.job_reference);
                        }
                        for run in runs.iter().filter(|run| !run.can_resume) {
                            if let Some(reason) = run.unavailable_reason.as_deref() {
                                crate::nemo_println!("{} : {}", run.run_reference, reason);
                                if reason.starts_with("nombre maximal de tentatives atteint")
                                    && run.max_attempts < MAX_FORCED_DIGEST_JOB_ATTEMPTS
                                {
                                    crate::nemo_println!(
                                        "  Tentative supplémentaire explicite : nemo digest resume {} --force",
                                        run.run_reference,
                                    );
                                }
                            }
                        }
                        crate::nemo_println!("Reprendre : nemo digest resume <run-ref> [--force]");
                    }
                }
                Command::Digest { command: DigestCommand::Plan(args) } => {
                    let registry = load_provider_registry(&provider_config_path()?)?;
                    let defaults = load_defaults(&defaults_config_path()?)?;
                    let available = registry
                        .providers
                        .iter()
                        .map(|profile| profile.id.clone())
                        .collect::<Vec<_>>();
                    let selected = defaults
                        .resolve(
                            "digest.provider",
                            args.provider.as_deref(),
                            registry.default_provider.as_deref(),
                            &available,
                        )
                        .context("impossible de choisir le fournisseur LLM")?;
                    let profile = registry.get(&selected.value).ok_or_else(|| {
                        anyhow::anyhow!("profil fournisseur `{}` introuvable", selected.value)
                    })?;
                    let report =
                        app.inspect_digest_plan_use_case(&InspectDigestPlanInput {
                            session_reference: args.reference.clone(),
                            packet_reference: args.packet.clone(),
                        }, profile)?.data;
                    emit(cli.json, &report)?;
                }
                Command::Digest { command: DigestCommand::Estimate(args) } => {
                    let registry = load_provider_registry(&provider_config_path()?)?;
                    let defaults = load_defaults(&defaults_config_path()?)?;
                    let available = registry
                        .providers
                        .iter()
                        .map(|profile| profile.id.clone())
                        .collect::<Vec<_>>();
                    let selected = defaults
                        .resolve(
                            "digest.provider",
                            args.provider.as_deref(),
                            registry.default_provider.as_deref(),
                            &available,
                        )
                        .context("impossible de choisir le fournisseur LLM")?;
                    let profile = registry.get(&selected.value).ok_or_else(|| {
                        anyhow::anyhow!("profil fournisseur `{}` introuvable", selected.value)
                    })?;
                    let report =
                        app.inspect_digest_plan_use_case(&InspectDigestPlanInput {
                            session_reference: args.reference.clone(),
                            packet_reference: args.packet.clone(),
                        }, profile)?.data;
                    emit(cli.json, &report)?;
                }
                Command::Digest { command: DigestCommand::Usage(args) } => {
                    let report = app.digest_run_diagnostics_use_case(&DigestRunDiagnosticsInput {
                        run_reference: args.run_ref.clone(),
                    })?.data;
                    emit(cli.json, &report)?;
                }
                Command::Digest {
                    command:
                        DigestCommand::Runs { command: DigestRunsCommand::Show { run_ref, budget } },
                } => {
                    let diagnostics = app.digest_run_diagnostics_use_case(&DigestRunDiagnosticsInput {
                        run_reference: run_ref,
                    })?.data;
                    let report = if budget {
                        serde_json::json!({
                            "run_reference": diagnostics["run_reference"],
                            "provider_profile_id": diagnostics["provider_profile_id"],
                            "model": diagnostics["model"],
                            "budgets": diagnostics["budgets"],
                            "request_index": diagnostics["request_index"],
                        })
                    } else {
                        diagnostics
                    };
                    emit(cli.json, &report)?;
                }
                Command::Digest { command: DigestCommand::Resume(args) } => {
                    let candidates = app.list_resumable_digest_runs_use_case(&ListResumableDigestRunsInput {
                        limit: 100,
                    })?.data;
                    let matching = candidates
                        .iter()
                        .filter(|candidate| {
                            candidate.run_reference.eq_ignore_ascii_case(&args.run_reference)
                                || candidate.run_id.eq_ignore_ascii_case(&args.run_reference)
                        })
                        .collect::<Vec<_>>();
                    let candidate = match matching.as_slice() {
                        [candidate] => *candidate,
                        [] => bail!(
                            "run digest reprenable `{}` introuvable dans les 100 derniers jobs ; utilise `nemo digest runs list`",
                            args.run_reference
                        ),
                        _ => bail!(
                            "référence de run ambiguë `{}` ; utilise une référence plus longue",
                            args.run_reference
                        ),
                    };
                    let exhausted_attempts =
                        candidate.unavailable_reason.as_deref().is_some_and(|reason| {
                            reason.starts_with("nombre maximal de tentatives atteint")
                        });
                    if !candidate.can_resume && !(args.force && exhausted_attempts) {
                        bail!(
                            "le run {} n'est pas reprenable : {}",
                            candidate.run_reference,
                            candidate.unavailable_reason.as_deref().unwrap_or("état incompatible")
                        );
                    }
                    let registry = load_provider_registry(&provider_config_path()?)?;
                    let mut profile = registry
                        .get(&candidate.provider_profile_id)
                        .cloned()
                        .with_context(|| {
                            format!(
                                "le profil fournisseur d'origine `{}` n'existe plus",
                                candidate.provider_profile_id
                            )
                        })?;
                    // `digest run` applique les defaults transversaux au profil avant
                    // d'enregistrer les options du run. La reprise doit reconstruire
                    // le même profil effectif ; capacités et ratios peuvent évoluer,
                    // mais l'identité du modèle et de son endpoint reste vérifiée.
                    let defaults = load_defaults(&defaults_config_path()?)?;
                    let detail_level = resolve_digest_detail_level(None, &defaults)?;
                    apply_digest_profile_defaults(
                        &mut profile,
                        Some(candidate.model.as_str()),
                        &defaults,
                    )
                    .context("restauration des paramètres digest du run source")?;
                    let route_profiles = registry.fallback_chain(&profile.id).context(
                        "impossible de résoudre la chaîne fallback du fournisseur d'origine",
                    )?;
                    let provider_owner: Box<dyn LlmProvider> = if route_profiles.len() == 1 {
                        Box::new(ProviderAdapter::from_profile(
                            profile.clone(),
                            &KeyringCredentialResolver,
                        )?)
                    } else {
                        let mut routes = Vec::with_capacity(route_profiles.len());
                        for route_profile in route_profiles {
                            let mut route_profile = if route_profile.id == profile.id {
                                profile.clone()
                            } else {
                                route_profile
                            };
                            if route_profile.id != profile.id {
                                apply_digest_non_model_defaults(&mut route_profile, &defaults)
                                    .context(
                                        "application des paramètres digest au profil fallback",
                                    )?;
                            }
                            match ProviderAdapter::from_profile(
                                route_profile.clone(),
                                &KeyringCredentialResolver,
                            ) {
                                Ok(adapter) => routes.push(ProviderRoute::available(
                                    route_profile,
                                    Box::new(adapter),
                                )?),
                                Err(_) => routes.push(ProviderRoute::unavailable(route_profile)?),
                            }
                        }
                        Box::new(FallbackProvider::new_with_runtime_manager(
                            routes,
                            ProviderRuntimeManager::global(),
                        )?)
                    };
                    let mut progress = DigestProgressReporter::new(cli.json)?;
                    progress.report(ExecutionProgress::activity(format!(
                        "Reprise de {} avec {} / {}",
                        candidate.run_reference, profile.id, profile.model
                    )));
                    let resumed = nemo_app::run_with_operation_events(
                        "digest.resume",
                        Some(candidate.run_reference.clone()),
                        &mut |event| progress.report_operation_event(event),
                        |operation_progress| {
                            app.resume_digest_run_use_case(
                                &ResumeDigestRunInput {
                                    run_reference: candidate.run_reference.clone(),
                                    force: args.force,
                                    detail_level,
                                },
                                &profile,
                                provider_owner.as_ref(),
                                operation_progress,
                            )
                            .map(|result| result.data)
                        },
                    );
                    progress.finish()?;
                    let outcome = resumed?;
                    if args.force
                        && candidate.attempt_count >= candidate.max_attempts
                        && !cli.json
                        && !cli.quiet
                    {
                        crate::nemo_eprintln!(
                            "Option --force appliquée : plafond porté de {} à {} tentatives (maximum absolu : {}).",
                            candidate.max_attempts,
                            candidate.max_attempts.saturating_add(1),
                            MAX_FORCED_DIGEST_JOB_ATTEMPTS,
                        );
                    }
                    if cli.json {
                        emit(true, &outcome)?;
                    } else {
                        crate::nemo_print!(
                            "{}",
                            presentation::heading_text("Digest repris et validé — revue humaine requise")
                        );
                        crate::nemo_print!("{}", presentation::key_value_text("Nouveau run", &outcome.run_reference));
                        crate::nemo_print!("{}", presentation::key_value_text("Job", &outcome.job_reference));
                        crate::nemo_print!("{}", presentation::key_value_text("Profil", &outcome.provider_profile_id));
                        crate::nemo_print!(
                            "{}",
                            presentation::key_value_text("Éléments", &outcome.item_count.to_string())
                        );
                        crate::nemo_print!("{}", presentation::key_value_text("Digest", &outcome.digest_path));
                    }
                }
                Command::Review(args) => match args.action {
                    None => {
                        let review = app
                            .load_digest_review_use_case(&LoadDigestReviewInput {
                                run_reference: args.run_reference.clone(),
                            })?
                            .data;
                        app.use_reference_use_case(&UseReferenceInput {
                            reference: review.session_id.clone(),
                        })?;
                        emit_digest_review(cli.json, &review)?;
                    }
                    Some(ReviewAction::Approve { item_id }) => {
                        let outcome = app
                            .review_digest_item_use_case(&ReviewDigestItemInput {
                                run_reference: args.run_reference.clone(),
                                item_id,
                                decision: DigestReviewAction::Approve,
                                reason: None,
                            })?
                            .data;
                        app.use_reference_use_case(&UseReferenceInput {
                            reference: outcome.session_id.clone(),
                        })?;
                        emit(cli.json, &outcome)?;
                    }
                    Some(ReviewAction::Reject { item_id, reason }) => {
                        let outcome = app
                            .review_digest_item_use_case(&ReviewDigestItemInput {
                                run_reference: args.run_reference.clone(),
                                item_id,
                                decision: DigestReviewAction::Reject,
                                reason,
                            })?
                            .data;
                        app.use_reference_use_case(&UseReferenceInput {
                            reference: outcome.session_id.clone(),
                        })?;
                        emit(cli.json, &outcome)?;
                    }
                    Some(ReviewAction::Edit { item_id, content, latex, explanation }) => {
                        let outcome = app
                            .edit_digest_item_use_case(&EditDigestItemInput {
                                run_reference: args.run_reference.clone(),
                                item_id,
                                content,
                                latex,
                                explanation,
                            })?
                            .data;
                        app.use_reference_use_case(&UseReferenceInput {
                            reference: outcome.session_id.clone(),
                        })?;
                        emit(cli.json, &outcome)?;
                    }
                    Some(ReviewAction::Adopt) => {
                        let outcome = app.adopt_digest_notes_use_case(&AdoptDigestNotesInput {
                            run_reference: args.run_reference.clone(),
                        })?.data;
                        app.use_reference_use_case(&UseReferenceInput {
                            reference: outcome.session_id.clone(),
                        })?;
                        if cli.json {
                            emit(true, &outcome)?;
                        } else {
                            crate::nemo_println!("Notes approuvées adoptées.");
                            crate::nemo_println!(
                                "Run : {} · révision de revue : {}",
                                outcome.run_reference, outcome.review_revision
                            );
                            crate::nemo_println!("Éléments adoptés : {}", outcome.approved_items);
                            crate::nemo_println!("Fichier : {}", outcome.path);
                            crate::nemo_println!("SHA-256 : {}", outcome.sha256);
                        }
                    }
                },
                Command::Runs { command: RunsCommand::Diff { reference } } => {
                    let diff = app
                        .diff_digest_runs_use_case(&DiffDigestRunsInput {
                            run_reference: reference.clone(),
                        })?
                        .data;
                    emit_digest_run_diff(cli.json, &diff)?;
                }
                Command::Topics { command } => match command {
                    TopicsCommand::List { course } => {
                        let result = app.list_topics_use_case(&ListTopicsInput {
                            course_reference: course,
                        })?;
                        emit(cli.json, &result.data)?;
                    }
                    TopicsCommand::Compare { course } => {
                        emit(cli.json, &app.compare_topic_formulations_use_case(&CompareTopicFormulationsInput {
                            course_reference: course,
                        })?.data)?
                    }
                    TopicsCommand::New(args) => {
                        let topic = app
                            .create_topic_use_case(&CreateTopicInput {
                                name: args.name,
                                course_reference: args.course,
                                parent_reference: args.parent,
                                aliases: args.aliases,
                                description: args.description,
                            })?
                            .data;
                        emit(cli.json, &topic)?;
                    }
                    TopicsCommand::Rename { reference, name, course } => {
                        let topic = app
                            .rename_topic_use_case(&RenameTopicInput {
                                topic_reference: reference,
                                name,
                                course_reference: course,
                            })?
                            .data;
                        emit(cli.json, &topic)?;
                    }
                    TopicsCommand::Merge { source, target, course } => {
                        let topic = app
                            .merge_topics_use_case(&MergeTopicsInput {
                                source_reference: source,
                                target_reference: target,
                                course_reference: course,
                            })?
                            .data;
                        emit(cli.json, &topic)?;
                    }
                    TopicsCommand::Relate { source, target, kind, course } => {
                        let relation_kind = kind.parse::<nemo_domain::TopicRelationKind>()?;
                        let relation = app
                            .relate_topics_use_case(&RelateTopicsInput {
                                source_reference: source,
                                target_reference: target,
                                relation_kind,
                                course_reference: course,
                            })?
                            .data;
                        emit(cli.json, &relation)?;
                    }
                    TopicsCommand::Relations { reference, course } => {
                        let relations = app
                            .list_topic_relations_use_case(&ListTopicRelationsInput {
                                topic_reference: reference,
                                course_reference: course,
                            })?
                            .data;
                        emit(cli.json, &relations)?;
                    }
                    TopicsCommand::Attach(args) => {
                        let topic = match (args.session.as_deref(), args.material.as_deref()) {
                            (Some(session), None) => app
                                .attach_topic_to_session_use_case(&AttachTopicToSessionInput {
                                    topic_reference: args.topic.clone(),
                                    session_reference: session.to_owned(),
                                })?
                                .data,
                            (None, Some(material)) => app
                                .attach_topic_to_material_use_case(&AttachTopicToMaterialInput {
                                    topic_reference: args.topic.clone(),
                                    material_reference: material.to_owned(),
                                })?
                                .data,
                            (None, None) => {
                                let session = app.resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                                session_reference: None,
                            })?.data;
                                app.attach_topic_to_session_use_case(&AttachTopicToSessionInput {
                                    topic_reference: args.topic.clone(),
                                    session_reference: session.id.to_string(),
                                })?
                                .data
                            }
                            (Some(_), Some(_)) => anyhow::bail!(
                                "indique exactement une cible : --session ou --material"
                            ),
                        };
                        emit(cli.json, &topic)?;
                    }
                    TopicsCommand::Detach(args) => {
                        let topic = match (args.session.as_deref(), args.material.as_deref()) {
                            (Some(session), None) => app
                                .detach_topic_from_session_use_case(&DetachTopicFromSessionInput {
                                    topic_reference: args.topic.clone(),
                                    session_reference: session.to_owned(),
                                })?
                                .data,
                            (None, Some(material)) => app
                                .detach_topic_from_material_use_case(&DetachTopicFromMaterialInput {
                                    topic_reference: args.topic.clone(),
                                    material_reference: material.to_owned(),
                                })?
                                .data,
                            (None, None) => {
                                let session = app.resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                                session_reference: None,
                            })?.data;
                                app.detach_topic_from_session_use_case(&DetachTopicFromSessionInput {
                                    topic_reference: args.topic.clone(),
                                    session_reference: session.id.to_string(),
                                })?
                                .data
                            }
                            (Some(_), Some(_)) => anyhow::bail!(
                                "indique exactement une cible : --session ou --material"
                            ),
                        };
                        emit(cli.json, &topic)?;
                    }
                    TopicsCommand::Suggest { session, provider, model } => {
                        let session = app.resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                            session_reference: session.clone(),
                        })?.data;
                        let session_reference = session.id.to_string();
                        let registry = load_provider_registry(&provider_config_path()?)?;
                        let defaults = load_defaults(&defaults_config_path()?)?;
                        let available = registry
                            .providers
                            .iter()
                            .map(|profile| profile.id.clone())
                            .collect::<Vec<_>>();
                        let resolved_provider = defaults.resolve(
                            "digest.provider",
                            provider.as_deref(),
                            registry.default_provider.as_deref(),
                            &available,
                        ).context("impossible de choisir le fournisseur LLM pour les suggestions topics")?;
                        let mut profile =
                            registry.get(&resolved_provider.value).cloned().with_context(|| {
                                format!(
                                    "profil fournisseur `{}` introuvable",
                                    resolved_provider.value
                                )
                            })?;
                        apply_digest_profile_defaults(&mut profile, model.as_deref(), &defaults)?;
                        let adapter = ProviderAdapter::from_profile(
                            profile.clone(),
                            &KeyringCredentialResolver,
                        )?;
                        let outcome = run_with_cli_operation_events("topics.suggest", cli.json, |progress| {
                            app.suggest_topics_for_session_use_case(
                                &SuggestTopicsForSessionInput {
                                    session_reference: session_reference.clone(),
                                },
                                &profile,
                                &adapter,
                                progress,
                            ).map(|result| result.data)
                        })?;
                        if cli.json {
                            emit(true, &outcome)?;
                        } else {
                            crate::nemo_print!(
                                "{}",
                                presentation::heading_text(
                                    "Suggestions de notions générées — revue humaine requise"
                                )
                            );
                            crate::nemo_print!(
                                "{}",
                                presentation::key_value_text(
                                    "Séance",
                                    &format!("{} · {}", outcome.session_title, outcome.session_id)
                                )
                            );
                            crate::nemo_print!(
                                "{}",
                                presentation::key_value_text(
                                    "Fournisseur",
                                    &format!(
                                        "{} / {} / {}",
                                        outcome.provider_profile_id,
                                        outcome.provider_kind,
                                        outcome.model
                                    ),
                                )
                            );
                            crate::nemo_print!(
                                "{}",
                                presentation::key_value_text(
                                    "Suggestions / run",
                                    &format!("{} · {}", outcome.suggestion_count, outcome.run_id),
                                )
                            );
                            crate::nemo_print!("{}", presentation::key_value_text("Artefact", &outcome.output_path));
                            let rows = outcome
                                .suggestions
                                .iter()
                                .map(|suggestion| {
                                    vec![
                                        suggestion.id.short_ref(),
                                        suggestion
                                            .suggested_label
                                            .clone()
                                            .unwrap_or_else(|| "notion existante".to_owned()),
                                        format!("{:.0} %", suggestion.confidence * 100.0),
                                        "À relire".to_owned(),
                                    ]
                                })
                                .collect::<Vec<_>>();
                            if !rows.is_empty() {
                                emit_table(cli.json, "Suggestions de topics générées", &["Réf.", "Notion proposée", "Confiance", "État"], &rows, &[3])?;
                            }
                        }
                    }
                    TopicsCommand::Suggestions { course, state } => {
                        let state = state.map(|value| value.parse::<TopicSuggestionState>()).transpose()
                            .context("état de suggestion invalide ; valeurs : pending, accepted, rejected")?;
                        let suggestions = app
                            .list_topic_suggestions_use_case(&ListTopicSuggestionsInput {
                                course_reference: course,
                                state,
                            })?
                            .data;
                        emit(cli.json, &suggestions)?;
                    }
                    TopicsCommand::Accept { reference } => {
                        let suggestion = app
                            .decide_topic_suggestion_use_case(&DecideTopicSuggestionInput {
                                suggestion_reference: reference,
                                decision: TopicSuggestionDecision::Accept,
                            })?
                            .data;
                        emit(cli.json, &suggestion)?;
                    }
                    TopicsCommand::Reject { reference } => {
                        let suggestion = app
                            .decide_topic_suggestion_use_case(&DecideTopicSuggestionInput {
                                suggestion_reference: reference,
                                decision: TopicSuggestionDecision::Reject,
                            })?
                            .data;
                        emit(cli.json, &suggestion)?;
                    }
                },
                Command::Quiz(args) => match args.action {
                    None => {
                        let defaults = load_defaults(&defaults_config_path()?)?;
                        let (count, repeat_after_days) = resolve_quiz_settings(&args, &defaults)?;
                        let _mode = args.mode;
                        let interactive = !cli.json
                            && !cli.no_interactive
                            && io::stdin().is_terminal()
                            && io::stdout().is_terminal();
                        if !interactive && args.answers.is_empty() && cli.no_interactive {
                            bail!(
                                "`nemo quiz --no-interactive` exige au moins un --answer ; sinon lance la commande dans un terminal"
                            );
                        }
                        let details = app
                            .start_quiz_use_case(&StartQuizInput {
                                course_reference: args.course.clone(),
                                topic_references: args.topics.clone(),
                                count,
                                minimum_repeat_interval_days: repeat_after_days,
                            })?
                            .data;
                        run_quiz_flow(&app, details, &args.answers, interactive, cli.json)?;
                    }
                    Some(QuizCommand::Web { lan, ttl }) => {
                        let defaults = load_defaults(&defaults_config_path()?)?;
                        let (count, repeat_after_days) = resolve_quiz_settings(&args, &defaults)?;
                        if !(1..=nemo_web::MAX_WEB_TTL_MINUTES).contains(&ttl) {
                            bail!(
                                "--ttl doit être compris entre 1 et {} minutes",
                                nemo_web::MAX_WEB_TTL_MINUTES
                            );
                        }
                        let details = app
                            .start_quiz_use_case(&StartQuizInput {
                                course_reference: args.course.clone(),
                                topic_references: args.topics.clone(),
                                count,
                                minimum_repeat_interval_days: repeat_after_days,
                            })?
                            .data;
                        let session_reference = details.session.id.short_ref();
                        nemo_web::run_quiz_web(
                            app,
                            &session_reference,
                            nemo_web::WebQuizOptions { lan, ttl_minutes: ttl },
                            |ready| {
                                let mut model = nemo_core::PresentationModel::with_title(
                                    format!("Quiz web — session {}", ready.session_reference),
                                );
                                let mut details = nemo_core::KeyValueGroup::with_title("Serveur de quiz");
                                details
                                    .add("Adresse", ready.access_url.clone())
                                    .add("Réseau local", if ready.lan { "activé" } else { "désactivé" })
                                    .add("Expiration", format!("{} minute(s)", ready.ttl_minutes));
                                model.add_key_values(details);
                                if let Some(qr_code) = ready.qr_code {
                                    model.add_heading("QR code");
                                    model.add_paragraph(qr_code);
                                } else {
                                    model.add_paragraph("Terminal trop étroit pour afficher le QR ; ouvre l'adresse ci-dessus.");
                                }
                                model.add_paragraph("Le serveur s'arrête à la fin du quiz, à l'expiration ou avec Ctrl+C.");
                                model = model.with_data(serde_json::json!({
                                    "status": "running",
                                    "url": ready.access_url,
                                    "lan": ready.lan,
                                    "ttl_minutes": ready.ttl_minutes,
                                    "session": ready.session_reference,
                                }));
                                crate::cli::output::emit_model(cli.json, &model)
                                    .map_err(|error| error.to_string())
                            },
                        )?;
                    }
                    Some(QuizCommand::Resume { reference }) => {
                        let details = app
                            .show_quiz_session_use_case(&ShowQuizSessionInput {
                                session_reference: reference.clone(),
                            })?
                            .data;
                        let interactive = !cli.json
                            && !cli.no_interactive
                            && io::stdin().is_terminal()
                            && io::stdout().is_terminal();
                        if !interactive
                            && args.answers.is_empty()
                            && details.session.state == nemo_app::QuizSessionState::InProgress
                        {
                            if cli.json {
                                emit(true, &details)?;
                            } else {
                                crate::nemo_println!(
                                    "{}",
                                    presentation::status_text(&format!(
                                        "Session {} toujours en cours ; utilise --answer ou reprends-la dans un terminal.",
                                        details.session.id.short_ref()
                                    ))
                                );
                            }
                        } else {
                            run_quiz_flow(&app, details, &args.answers, interactive, cli.json)?;
                        }
                    }
                    Some(QuizCommand::Abandon { reference }) => {
                        let session = app
                            .abandon_quiz_use_case(&AbandonQuizInput {
                                session_reference: reference,
                            })?
                            .data;
                        if cli.json {
                            emit(true, &session)?;
                        } else {
                            crate::nemo_println!(
                                "{}",
                                presentation::status_text(&format!(
                                    "Session {} abandonnée ; ses réponses ne seront pas comptées dans les statistiques.",
                                    session.id.short_ref()
                                ))
                            );
                        }
                    }
                    Some(QuizCommand::Show { reference }) => {
                        let details = app
                            .show_quiz_session_use_case(&ShowQuizSessionInput {
                                session_reference: reference.clone(),
                            })?
                            .data;
                        emit_quiz_session(cli.json, &details)?;
                    }
                    Some(QuizCommand::Sessions { course, limit }) => {
                        if !(1..=500).contains(&limit) {
                            bail!("--limit doit être compris entre 1 et 500");
                        }
                        let sessions = app
                            .list_quiz_sessions_use_case(&ListQuizSessionsInput {
                                course_reference: course,
                                limit,
                            })?
                            .data;
                        emit_quiz_sessions(cli.json, &sessions)?;
                    }
                    Some(QuizCommand::ExportAnki(args)) => {
                        if args.output.extension().and_then(|value| value.to_str()) != Some("tsv") {
                            bail!("le fichier d'export Anki doit porter l'extension .tsv");
                        }
                        let cards = app.anki_export_cards_use_case(&ExportAnkiCardsInput {
                            course_reference: args.course.clone(),
                            topic_references: args.topics.clone(),
                        })?.data;
                        if cards.is_empty() {
                            bail!(
                                "aucune question active approuvée ne correspond au périmètre demandé"
                            );
                        }
                        write_anki_export(&args.output, &cards)?;
                        if cli.json {
                            emit(
                                true,
                                &serde_json::json!({
                                    "status": "exported",
                                    "format": "anki_tsv",
                                    "cards": cards.len(),
                                    "path": args.output,
                                }),
                            )?;
                        } else {
                            crate::nemo_print!("{}", presentation::heading_text("Export Anki créé"));
                            crate::nemo_print!("{}", presentation::key_value_text("Cartes", &cards.len().to_string()));
                            crate::nemo_print!(
                                "{}",
                                presentation::key_value_text("Fichier", &args.output.display().to_string())
                            );
                            crate::nemo_println!(
                                "Importe le fichier dans Anki avec le séparateur tabulation et les champs recto, verso, tags."
                            );
                        }
                    }
                },
                Command::Stats(args) => {
                    let statistics = app.quiz_statistics_use_case(&QuizStatisticsInput {
                        course_reference: args.course.clone(),
                        topic_references: args.topics.clone(),
                    })?.data;
                    emit_quiz_statistics(cli.json, &statistics, args.sessions)?;
                }
                Command::Questions { command } => match command {
                    QuestionsCommand::Generate(args) => {
                        let registry = load_provider_registry(&provider_config_path()?)?;
                        let defaults = load_defaults(&defaults_config_path()?)?;
                        let max_questions = args.max_questions.unwrap_or(
                            effective_default_value(
                                &defaults,
                                "question_generation.max_questions",
                            )?
                            .parse::<usize>()
                            .context("question_generation.max_questions invalide")?,
                        );
                        let available = registry
                            .providers
                            .iter()
                            .map(|profile| profile.id.clone())
                            .collect::<Vec<_>>();
                        let selected = defaults
                            .resolve(
                                "digest.provider",
                                args.provider.as_deref(),
                                registry.default_provider.as_deref(),
                                &available,
                            )
                            .context("impossible de choisir le fournisseur pour les questions")?;
                        let stored_profile =
                            registry.get(&selected.value).cloned().with_context(|| {
                                format!("profil fournisseur `{}` introuvable", selected.value)
                            })?;
                        let mut profile = stored_profile.clone();
                        apply_digest_profile_defaults(
                            &mut profile,
                            args.model.as_deref(),
                            &defaults,
                        )?;
                        if !stored_profile.fallback_profiles.is_empty()
                            && profile.model != stored_profile.model
                        {
                            bail!(
                                "le modèle a été remplacé pour cette génération, mais la chaîne fallback est liée aux limites de contexte du modèle enregistré ; modifie le profil avec `nemo config providers add` avant d'utiliser un autre modèle"
                            );
                        }
                        let route_profiles = registry.fallback_chain(&profile.id).context(
                            "impossible de résoudre la chaîne fallback pour les questions",
                        )?;
                        let provider_owner: Box<dyn LlmProvider> = if route_profiles.len() == 1 {
                            Box::new(ProviderAdapter::from_profile(
                                profile.clone(),
                                &KeyringCredentialResolver,
                            )?)
                        } else {
                            let mut routes = Vec::with_capacity(route_profiles.len());
                            for route_profile in route_profiles {
                                let mut route_profile = if route_profile.id == profile.id {
                                    profile.clone()
                                } else {
                                    route_profile
                                };
                                if route_profile.id != profile.id {
                                    apply_digest_non_model_defaults(&mut route_profile, &defaults)
                                        .context(
                                            "application des paramètres digest au profil fallback",
                                        )?;
                                }
                                match ProviderAdapter::from_profile(
                                    route_profile.clone(),
                                    &KeyringCredentialResolver,
                                ) {
                                    Ok(adapter) => routes.push(ProviderRoute::available(
                                        route_profile,
                                        Box::new(adapter),
                                    )?),
                                    Err(_) => {
                                        routes.push(ProviderRoute::unavailable(route_profile)?);
                                    }
                                }
                            }
                            Box::new(FallbackProvider::new_with_runtime_manager(
                                routes,
                                ProviderRuntimeManager::global(),
                            )?)
                        };
                        let outcome = run_with_cli_operation_events("questions.generate", cli.json, |progress| {
                            app.generate_question_drafts_for_digest_use_case(
                                &GenerateQuestionDraftsInput {
                                    run_reference: args.run.clone(),
                                    topic_references: args.topics.clone(),
                                    max_questions,
                                },
                                &profile,
                                provider_owner.as_ref(),
                                progress,
                            ).map(|result| result.data)
                        })?;
                        if cli.json {
                            emit(true, &outcome)?;
                        } else {
                            crate::nemo_print!(
                                "{}",
                                presentation::heading_text("Questions générées — brouillons à relire")
                            );
                            crate::nemo_print!(
                                "{}",
                                presentation::key_value_text(
                                    "Digest",
                                    &format!(
                                        "{} · {}",
                                        outcome.session_title, outcome.digest_run_reference
                                    ),
                                )
                            );
                            crate::nemo_print!(
                                "{}",
                                presentation::key_value_text(
                                    "Questions / doublons ignorés",
                                    &format!(
                                        "{} / {}",
                                        outcome.generated_count, outcome.duplicate_count
                                    ),
                                )
                            );
                            crate::nemo_print!(
                                "{}",
                                presentation::key_value_text(
                                    "Maximum configuré",
                                    &outcome.max_questions.to_string(),
                                )
                            );
                            crate::nemo_print!(
                                "{}",
                                presentation::key_value_text(
                                    "Fournisseur",
                                    &format!(
                                        "{} / {} / {}",
                                        outcome.provider_profile_id,
                                        outcome.provider_kind,
                                        outcome.model,
                                    ),
                                )
                            );
                            if outcome.questions.is_empty() {
                                crate::nemo_println!(
                                    "{}",
                                    presentation::status_text(
                                        "Aucune nouvelle question distincte et exploitable n'a été créée."
                                    )
                                );
                            } else {
                                let rows = outcome
                                    .questions
                                    .iter()
                                    .map(|question| {
                                        vec![
                                            question.question_reference.clone(),
                                            question.question_type.clone(),
                                            question.prompt.clone(),
                                        ]
                                    })
                                    .collect::<Vec<_>>();
                                emit_table(cli.json, "Questions générées", &["Réf.", "Type", "Question brouillon"], &rows, &[1])?;
                                crate::nemo_println!(
                                    "Revue : `nemo iter start questions --course {}`",
                                    outcome.course_reference
                                );
                            }
                            crate::nemo_print!("{}", presentation::key_value_text("Manifeste", &outcome.manifest_path));
                        }
                    }
                    QuestionsCommand::Compare { course, limit } => {
                        emit(
                            cli.json,
                            &app.compare_question_formulations_use_case(&CompareQuestionFormulationsInput {
                                course_reference: course,
                                limit,
                            })?.data,
                        )?
                    }
                    QuestionsCommand::New(args) => {
                        let input = args.input.as_deref().context("--input est requis")?;
                        let payload = read_question_payload(input)?;
                        let (question, version) = app
                            .create_question_draft_use_case(&CreateQuestionDraftInput {
                                payload,
                                course_reference: args.course,
                            })?
                            .data;
                        if cli.json {
                            emit(
                                true,
                                &serde_json::json!({"question": question, "version": version}),
                            )?;
                        } else {
                            crate::nemo_print!("{}", presentation::heading_text("Question créée"));
                            crate::nemo_print!(
                                "{}",
                                presentation::key_value_text("Référence", &question.id.short_ref())
                            );
                            crate::nemo_print!(
                                "{}",
                                presentation::key_value_text(
                                    "Type / cours",
                                    &format!(
                                        "{} · {}",
                                        question.question_type,
                                        question.course_id.short_ref()
                                    ),
                                )
                            );
                            crate::nemo_print!(
                                "{}",
                                presentation::key_value_text(
                                    &format!("Version v{}", version.version_no),
                                    &format!("{} · brouillon", version.id.short_ref()),
                                )
                            );
                            crate::nemo_println!(
                                "Elle reste en brouillon ; lance `nemo iter start questions --course {}` pour la revue.",
                                question.course_id.short_ref()
                            );
                        }
                    }
                    QuestionsCommand::List(args) => {
                        if !(1..=500).contains(&args.limit) {
                            bail!("--limit doit être compris entre 1 et 500");
                        }
                        let state = args.state.as_deref().map(str::parse::<QuestionState>).transpose()
                            .context("état de question invalide ; valeurs : draft, active, disabled, archived")?;
                        let questions = app
                            .list_questions_use_case(&ListQuestionsInput {
                                course_reference: args.course.clone(),
                                state,
                                limit: args.limit,
                            })?
                            .data;
                        if cli.json {
                            emit(true, &questions)?;
                        } else if questions.is_empty() {
                            crate::nemo_println!(
                                "{}",
                                presentation::status_text(
                                    "Aucune question dans ce cours pour ce filtre."
                                )
                            );
                        } else {
                            let rows = questions
                                .iter()
                                .map(|entry| {
                                    vec![
                                        entry.question.id.short_ref(),
                                        entry.question.question_type.to_string(),
                                        entry.question.state.to_string(),
                                        format!(
                                            "v{} · {}",
                                            entry.latest_version_no.unwrap_or(0),
                                            entry.latest_version_state.map_or_else(
                                                || "sans version".to_owned(),
                                                |value| value.to_string()
                                            )
                                        ),
                                    ]
                                })
                                .collect::<Vec<_>>();
                            emit_table(cli.json, "Banque de questions", &["Réf.", "Type", "État", "Version"], &rows, &[2])?;
                            for entry in &questions {
                                crate::nemo_print!(
                                    "{}",
                                    presentation::key_value_text(
                                        &format!("Énoncé {}", entry.question.id.short_ref()),
                                        entry
                                            .latest_prompt
                                            .as_deref()
                                            .unwrap_or("(aucune version)"),
                                    )
                                );
                            }
                        }
                    }
                    QuestionsCommand::Show { reference, course } => {
                        let details = app
                            .show_question_use_case(&ShowQuestionInput {
                                question_reference: reference,
                                course_reference: course,
                            })?
                            .data;
                        emit_question_details(cli.json, &details)?;
                    }
                    QuestionsCommand::Versions { reference, course } => {
                        let versions = app
                            .list_question_versions_use_case(&ListQuestionVersionsInput {
                                question_reference: reference,
                                course_reference: course,
                            })?
                            .data;
                        emit_question_versions(cli.json, &versions)?;
                    }
                    QuestionsCommand::Revise(args) => {
                        let reference =
                            args.reference.as_deref().context("référence requise")?;
                        let input = args.input.as_deref().context("--input est requis")?;
                        let payload = read_question_payload(input)?;
                        let version = app
                            .revise_question_use_case(&ReviseQuestionInput {
                                question_reference: reference.to_owned(),
                                payload,
                                course_reference: args.course,
                            })?
                            .data;
                        if cli.json {
                            emit(true, &version)?;
                        } else {
                            crate::nemo_print!("{}", presentation::heading_text("Nouvelle version créée"));
                            crate::nemo_print!(
                                "{}",
                                presentation::key_value_text(
                                    "Version",
                                    &format!(
                                        "{} · v{} · brouillon",
                                        version.id.short_ref(),
                                        version.version_no
                                    ),
                                )
                            );
                            crate::nemo_println!(
                                "La version précédente est conservée ; lance `nemo iter start questions --course <course-ref>` pour revoir la dernière version."
                            );
                        }
                    }
                    QuestionsCommand::Archive { reference, course } => {
                        if !cli.yes {
                            if cli.json || cli.no_interactive || !io::stdin().is_terminal() {
                                bail!("l'archivage exige une confirmation interactive ou --yes");
                            }
                            if !prompt_yes_no("Archiver cette question et toutes ses versions ?")? {
                                crate::nemo_println!(
                                    "{}",
                                    presentation::status_text(
                                        "Archivage annulé ; aucune modification effectuée."
                                    )
                                );
                            } else {
                                let question = app
                                    .archive_question_use_case(&ArchiveQuestionInput {
                                        question_reference: reference,
                                        course_reference: course,
                                    })?
                                    .data;
                                emit(false, &question)?;
                            }
                        } else {
                            let question = app
                                .archive_question_use_case(&ArchiveQuestionInput {
                                    question_reference: reference,
                                    course_reference: course,
                                })?
                                .data;
                            emit(cli.json, &question)?;
                        }
                    }
                },
                Command::Iter { command } => match command {
                    None => {
                        let mut iteration = app
                            .current_review_iteration_use_case(&CurrentReviewIterationInput {})?
                            .data
                            .ok_or_else(|| {
                            anyhow::anyhow!("aucune itération courante ; démarrez-en une avec `nemo iter start topics --session <séance>`, `nemo iter start questions --course <cours>` ou `nemo iter start digest --run <run-ref>`")
                        })?;
                        if iteration.state == nemo_app::ReviewIterationState::Suspended {
                            iteration = app.resume_review_iteration_use_case()?.data;
                        }
                        if cli.json
                            || cli.no_interactive
                            || !io::stdin().is_terminal()
                            || !io::stdout().is_terminal()
                        {
                            emit_review_iteration(cli.json, &iteration)?;
                        } else {
                            run_review_iteration_interactive(&app)?;
                        }
                    }
                    Some(IterCommand::Start { kind, session, course, run }) => {
                        let iteration = match kind.as_str() {
                            "topics" => {
                                if run.is_some() {
                                    anyhow::bail!("--run ne s'utilise qu'avec `kind=digest`");
                                }
                                app.start_topic_suggestion_review_use_case(
                                    &StartTopicSuggestionReviewInput {
                                        session_reference: session,
                                        course_reference: course,
                                    },
                                )?
                                .data
                            }
                            "questions" => {
                                if session.is_some() || run.is_some() {
                                    anyhow::bail!(
                                        "`questions` accepte uniquement --course ; --session et --run ne sont pas pris en charge"
                                    );
                                }
                                app.start_question_review_iteration_use_case(
                                    &StartQuestionReviewIterationInput {
                                        course_reference: course,
                                    },
                                )?
                                .data
                            }
                            "digest" => {
                                if session.is_some() || course.is_some() {
                                    anyhow::bail!(
                                        "--session et --course ne s'utilisent pas avec `kind=digest` ; utilise --run"
                                    );
                                }
                                let run = run.as_deref().ok_or_else(|| {
                                    anyhow::anyhow!(
                                        "`nemo iter start digest` exige --run <run-ref>"
                                    )
                                })?;
                                app.start_digest_review_iteration_use_case(
                                    &StartDigestReviewIterationInput {
                                        run_reference: run.to_owned(),
                                    },
                                )?
                                .data
                            }
                            _ => anyhow::bail!(
                                "adaptateur de revue inconnu `{kind}` ; disponibles : topics, questions, digest"
                            ),
                        };
                        if cli.json
                            || cli.no_interactive
                            || !io::stdin().is_terminal()
                            || !io::stdout().is_terminal()
                        {
                            emit_review_iteration(cli.json, &iteration)?;
                        } else {
                            run_review_iteration_interactive(&app)?;
                        }
                    }
                    Some(IterCommand::Show) => {
                        let iteration = app
                            .current_review_iteration_use_case(&CurrentReviewIterationInput {})?
                            .data
                            .ok_or_else(|| anyhow::anyhow!("aucune itération courante"))?;
                        emit_review_iteration(cli.json, &iteration)?;
                    }
                    Some(IterCommand::History { limit }) => {
                        let iterations = app
                            .review_iteration_history_use_case(&ListReviewIterationHistoryInput {
                                limit,
                            })?
                            .data;
                        emit_review_iteration_history(cli.json, &iterations)?;
                    }
                    Some(IterCommand::Resume) => {
                        let current = app
                            .current_review_iteration_use_case(&CurrentReviewIterationInput {})?
                            .data
                            .ok_or_else(|| anyhow::anyhow!("aucune itération courante"))?;
                        let iteration =
                            if current.state == nemo_app::ReviewIterationState::Suspended {
                                app.resume_review_iteration_use_case()?.data
                            } else {
                                current
                            };
                        if cli.json
                            || cli.no_interactive
                            || !io::stdin().is_terminal()
                            || !io::stdout().is_terminal()
                        {
                            emit_review_iteration(cli.json, &iteration)?;
                        } else {
                            run_review_iteration_interactive(&app)?;
                        }
                    }
                    Some(IterCommand::Pause) => {
                        let iteration = app.suspend_review_iteration_use_case()?.data;
                        if cli.json {
                            emit(true, &iteration)?;
                        } else {
                            crate::nemo_println!(
                                "Itération suspendue : {} · position {}/{}",
                                iteration.id.short_ref(),
                                iteration.cursor.saturating_add(1).min(iteration.items.len()),
                                iteration.items.len()
                            );
                        }
                    }
                    Some(IterCommand::Choose { item, option }) => {
                        let iteration = app
                            .choose_review_item_use_case(&ChooseReviewItemInput {
                                item_reference: item,
                                option_key: option,
                                payload: None,
                            })?
                            .data;
                        emit_review_iteration(cli.json, &iteration)?;
                    }
                    Some(IterCommand::Respond { item, text }) => {
                        let iteration = app
                            .respond_review_item_use_case(&RespondReviewItemInput {
                                item_reference: item,
                                response: text,
                            })?
                            .data;
                        emit_review_iteration(cli.json, &iteration)?;
                    }
                    Some(IterCommand::Correct { item, content, latex, explanation }) => {
                        let iteration = app
                            .correct_review_item_use_case(&CorrectReviewItemInput {
                                item_reference: item,
                                content,
                                latex,
                                explanation,
                            })?
                            .data;
                        emit_review_iteration(cli.json, &iteration)?;
                    }
                    Some(IterCommand::All { option }) => {
                        let iteration = app
                            .choose_all_review_items_use_case(&ChooseAllReviewItemsInput {
                                option_key: option,
                            })?
                            .data;
                        emit_review_iteration(cli.json, &iteration)?;
                    }
                    Some(IterCommand::Revise { item }) => {
                        let iteration = app
                            .reopen_review_iteration_use_case(&ReopenReviewIterationInput {
                                item_reference: item,
                            })?
                            .data;
                        emit_review_iteration(cli.json, &iteration)?;
                    }
                    Some(IterCommand::Confirm) => {
                        if !cli.yes {
                            if cli.json || cli.no_interactive || !io::stdin().is_terminal() {
                                anyhow::bail!("la confirmation non interactive exige --yes");
                            }
                            if !prompt_yes_no(
                                "Appliquer définitivement toutes les décisions de ce récapitulatif ?",
                            )? {
                                crate::nemo_println!("Confirmation annulée ; l'itération reste en attente.");
                            } else {
                                let iteration = app.confirm_review_iteration_use_case()?.data;
                                if cli.json {
                                    emit(true, &iteration)?;
                                } else {
                                    crate::nemo_println!(
                                        "Revue confirmée : {} · {} éléments traités.",
                                        iteration.id.short_ref(),
                                        iteration.items.len()
                                    );
                                }
                            }
                        } else {
                            let iteration = app.confirm_review_iteration_use_case()?.data;
                            if cli.json {
                                emit(true, &iteration)?;
                            } else {
                                crate::nemo_println!(
                                    "Revue confirmée : {} · {} éléments traités.",
                                    iteration.id.short_ref(),
                                    iteration.items.len()
                                );
                            }
                        }
                    }
                    Some(IterCommand::Cancel) => {
                        let iteration = app.cancel_review_iteration_use_case()?.data;
                        if cli.json {
                            emit(true, &iteration)?;
                        } else {
                            crate::nemo_println!(
                                "Itération annulée : {}. Aucun élément métier n'a été modifié.",
                                iteration.id.short_ref()
                            );
                        }
                    }
                },
                Command::Transcript { command: TranscriptCommand::Show(args) } => {
                    if args.open && args.output.is_none() {
                        bail!(
                            "--open nécessite --output PATH pour exporter la transcription avant de l'ouvrir"
                        );
                    }
                    let (job_reference, run_reference) = resolve_transcript_references(
                        &app,
                        &args.reference,
                        args.legacy_run_reference.as_deref(),
                    )?;
                    let draft =
                        app.load_transcription_edit_draft_use_case(&LoadTranscriptionEditDraftInput {
                            job_reference: job_reference.clone(),
                            run_reference: run_reference.clone(),
                        })?.data;
                    // Le format demandé ne concerne que le fichier exporté. L'affichage terminal
                    // reste un modèle de présentation, même lorsque --json est activé.
                    if let Some(path) = args.output.as_deref() {
                        let file_format = if cli.json { TranscriptFormat::Json } else { args.format };
                        let rendered = render_transcript(&draft, file_format)?;
                        write_new_export(path, rendered.as_bytes())?;
                        if args.open {
                            open_in_system_app(path)?;
                        }
                        let result = serde_json::json!({
                            "status": "exported",
                            "path": path.display().to_string(),
                            "format": file_format.as_str(),
                            "segments": draft.segments.len(),
                            "run_reference": draft.run_reference,
                            "opened": args.open,
                        });
                        if !cli.json {
                            let mut model = PresentationModel::with_title("Transcription exportée")
                                .with_badge(PresentationBadge::success("Export terminé"));
                            let mut details = KeyValueGroup::new();
                            details
                                .add("Fichier", path.display().to_string())
                                .add("Format", file_format.as_str())
                                .add("Segments", draft.segments.len().to_string());
                            model.add_key_values(details);
                            if args.open {
                                model.add_paragraph("Ouverte dans l'application système.");
                            }
                            emit_presentation(false, &model)?;
                        } else {
                            emit(true, &result)?;
                        }
                    } else {
                        let model = transcript_presentation_model(&draft)?;
                        emit_presentation(cli.json, &model)?;
                    }
                }
                Command::Transcript { command: TranscriptCommand::Edit(args) } => {
                    if cli.no_interactive || !io::stdin().is_terminal() {
                        bail!(
                            "la correction par éditeur nécessite un terminal interactif ; retire --no-interactive"
                        );
                    }
                    let (job_reference, run_reference) = resolve_transcript_references(
                        &app,
                        &args.reference,
                        args.legacy_run_reference.as_deref(),
                    )?;
                    let draft =
                        app.load_transcription_edit_draft_use_case(&LoadTranscriptionEditDraftInput {
                            job_reference: job_reference.clone(),
                            run_reference: run_reference.clone(),
                        })?.data;
                    let editor_command = if let Some(editor_path) = args.editor {
                        Some((editor_path.to_string_lossy().into_owned(), Vec::<String>::new()))
                    } else {
                        std::env::var("VISUAL").or_else(|_| std::env::var("EDITOR")).ok().map(
                            |configured| {
                                let mut words = configured.split_whitespace();
                                let program = words.next().unwrap_or_default().to_owned();
                                let arguments = words.map(str::to_owned).collect::<Vec<_>>();
                                (program, arguments)
                            },
                        )
                    }
                    .filter(|(program, _)| !program.is_empty())
                    .context("éditeur absent ; passe --editor PATH ou définis VISUAL/EDITOR")?;
                    let nonce = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .context("horloge système invalide")?
                        .as_nanos();
                    let temp_path = std::env::temp_dir()
                        .join(format!("nemo-transcript-edit-{}-{nonce}.json", std::process::id(),));
                    let edit_result = (|| -> Result<_> {
                        let mut open_options = OpenOptions::new();
                        open_options.write(true).create_new(true);
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::OpenOptionsExt;
                            open_options.mode(0o600);
                        }
                        let mut file = open_options.open(&temp_path).with_context(|| {
                            format!("création du fichier temporaire {}", temp_path.display())
                        })?;
                        serde_json::to_writer_pretty(&mut file, &draft.segments)?;
                        file.write_all(b"\n")?;
                        file.sync_all()?;
                        drop(file);
                        let status = std::process::Command::new(&editor_command.0)
                            .args(&editor_command.1)
                            .arg(&temp_path)
                            .status()
                            .with_context(|| {
                                format!("lancement de l'éditeur {}", editor_command.0)
                            })?;
                        if !status.success() {
                            bail!("l'éditeur s'est terminé avec le statut {status}");
                        }
                        let edited: Vec<nemo_app::TranscriptionSegmentEdit> =
                            serde_json::from_slice(&fs::read(&temp_path)?).context(
                                "le fichier édité doit rester un tableau JSON de segments",
                            )?;
                        Ok(app.save_transcription_revision_use_case(&SaveTranscriptionRevisionInput {
                            draft: draft.clone(),
                            edits: edited,
                        })?.data)
                    })();
                    let _remove_temp_file = fs::remove_file(&temp_path);
                    emit(cli.json, &edit_result?)?;
                }
                Command::Jobs { command } => match command {
                    JobsCommand::List(args) => {
                        emit(cli.json, &app.list_processing_jobs_use_case(&ListProcessingJobsInput { state: args.state, limit: args.limit })?.data)?;
                    }
                    JobsCommand::Show { reference } => {
                        emit(cli.json, &app.show_processing_job_use_case(&ShowProcessingJobInput { reference })?.data)?;
                    }
                    JobsCommand::Retry { reference } => {
                        emit(cli.json, &app.retry_processing_job_use_case(&RetryProcessingJobInput { reference })?.data)?;
                    }
                    JobsCommand::Cancel { reference } => {
                        emit(cli.json, &app.cancel_processing_job_use_case(&CancelProcessingJobInput { reference })?.data)?;
                    }
                },
                Command::Backup(args) => match args.command {
                    Some(BackupCommand::List) => {
                        if args.exclude_media || args.verify {
                            bail!(
                                "--exclude-media et --verify ne s'appliquent qu'à `nemo backup` sans sous-commande"
                            );
                        }
                        let backups = app.list_backups_use_case(&ListBackupsInput {})?.data;
                        if cli.json {
                            emit(true, &backups)?;
                        } else if backups.is_empty() {
                            crate::nemo_println!(
                                "{}",
                                presentation::status_text("Aucune sauvegarde dans ce vault.")
                            );
                        } else {
                            crate::nemo_print!("{}", presentation::heading_text("Sauvegardes locales"));
                            crate::nemo_println!("Le contenu n'est pas intégralement vérifié par cette liste.");
                            let mut rows = Vec::new();
                            let mut issues = Vec::new();
                            for backup in backups {
                                let status = match backup.manifest_status {
                                    nemo_app::BackupManifestStatus::Valid => "À vérifier",
                                    nemo_app::BackupManifestStatus::Invalid => "Invalide",
                                    nemo_app::BackupManifestStatus::Unsafe => "Dangereux",
                                };
                                let created_at = backup
                                    .created_at
                                    .map(|value| value.to_rfc3339())
                                    .unwrap_or_else(|| "date inconnue".to_owned());
                                let files = backup
                                    .files_count
                                    .map(|value| value.to_string())
                                    .unwrap_or_else(|| "?".to_owned());
                                let bytes = backup
                                    .total_bytes
                                    .map(|value| value.to_string())
                                    .unwrap_or_else(|| "?".to_owned());
                                let media = match backup.media_included {
                                    Some(true) => "médias inclus",
                                    Some(false) => "médias exclus",
                                    None => "médias inconnus",
                                };
                                rows.push(vec![
                                    backup.backup_id.clone(),
                                    created_at,
                                    files,
                                    bytes,
                                    media.to_owned(),
                                    status.to_owned(),
                                ]);
                                if let Some(issue) = backup.issue {
                                    issues.push(format!("{} : {issue}", backup.backup_id));
                                }
                            }
                            emit_table(cli.json, "Sauvegardes locales", &[
                                        "Réf.",
                                        "Créée le",
                                        "Fichiers",
                                        "Octets",
                                        "Médias",
                                        "Manifest"
                                    ], &rows, &[5])?;
                            for issue in issues {
                                crate::nemo_println!("  Détail : {issue}");
                            }
                            crate::nemo_println!(
                                "\nPour contrôler les empreintes : nemo backup verify <BACKUP_REF>"
                            );
                        }
                    }
                    Some(BackupCommand::Verify { reference }) => {
                        if args.exclude_media || args.verify {
                            bail!(
                                "--exclude-media et --verify ne s'appliquent qu'à `nemo backup` sans sous-commande"
                            );
                        }
                        let verification = run_with_cli_operation_events(
                            "backup.verify",
                            cli.json,
                            |_progress| app.verify_backup_use_case(&VerifyBackupInput { reference }).map(|result| result.data),
                        )?;
                        if cli.json {
                            emit(true, &verification)?;
                        } else {
                            crate::nemo_print!("{}", presentation::heading_text("Intégrité de la sauvegarde vérifiée"));
                            crate::nemo_print!("{}", presentation::key_value_text("Référence", &verification.backup_id));
                            crate::nemo_print!(
                                "{}",
                                presentation::key_value_text(
                                    "Fichiers contrôlés",
                                    &format!(
                                        "{} · {} octets",
                                        verification.files_checked, verification.total_bytes
                                    ),
                                )
                            );
                            crate::nemo_print!("{}", presentation::key_value_text("Base SQLite", "présente"));
                        }
                    }
                    None => {
                        let summary = run_with_cli_operation_events(
                            "backup.create",
                            cli.json,
                            |_progress| app.create_backup_use_case(&CreateBackupInput {
                                exclude_media: args.exclude_media,
                            }).map(|result| result.data),
                        )?;
                        let verification = if args.verify {
                            Some(run_with_cli_operation_events(
                                "backup.verify",
                                cli.json,
                                |_progress| app.verify_backup_path_use_case(&VerifyBackupPathInput {
                                    path: summary.path.clone(),
                                }).map(|result| result.data),
                            )?)
                        } else {
                            None
                        };
                        if cli.json {
                            emit(
                                true,
                                &serde_json::json!({
                                    "backup": summary,
                                    "verification": verification,
                                }),
                            )?;
                        } else {
                            crate::nemo_print!("{}", presentation::heading_text("Sauvegarde créée"));
                            crate::nemo_print!(
                                "{}",
                                presentation::key_value_text("Fichier", &summary.path.display().to_string())
                            );
                            crate::nemo_print!("{}", presentation::key_value_text("Identifiant", &summary.backup_id));
                            crate::nemo_print!(
                                "{}",
                                presentation::key_value_text(
                                    "Fichiers",
                                    &format!(
                                        "{} · {} octets",
                                        summary.files_count, summary.total_bytes
                                    ),
                                )
                            );
                            if summary.media_included {
                                crate::nemo_print!(
                                    "{}",
                                    presentation::key_value_text(
                                        "Médias",
                                        "inclus (comportement par défaut)"
                                    )
                                );
                            } else {
                                crate::nemo_print!(
                                    "{}",
                                    presentation::key_value_text(
                                        "Médias exclus",
                                        &format!("{} fichier(s)", summary.excluded_media_count),
                                    )
                                );
                            }
                            if let Some(verification) = verification {
                                crate::nemo_print!(
                                    "{}",
                                    presentation::key_value_text(
                                        "Vérification",
                                        &format!(
                                            "OK · {} fichier(s) contrôlé(s)",
                                            verification.files_checked
                                        ),
                                    )
                                );
                            }
                        }
                    }
                },
                Command::Today => emit(cli.json, &app.today_use_case(&TodayInput {})?.data)?,
                Command::Setup(_)
                | Command::Init(_)
                | Command::Open { .. }
                | Command::Doctor(_)
                | Command::Restore(_)
                | Command::History(_)
                | Command::Pdf { .. } => {
                    anyhow::bail!("commande interne non routée")
                }
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}
