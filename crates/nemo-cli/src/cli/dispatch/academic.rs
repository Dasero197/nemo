//! Dispatch des commandes academic de Nemo.
use super::*;

pub(super) fn dispatch(
    app: &NemoApp,
    cli: &DispatchOptions,
    command: Command,
) -> Result<Option<Command>> {
    match command {
        Command::Year { command } => {
            match command {
                YearCommand::New { label, start, end, timezone } => {
                    let year = app
                        .create_year_use_case(&CreateYearInput {
                            label,
                            start_date: start,
                            end_date: end,
                            timezone,
                        })?
                        .data;
                    // L'année créée devient l'année active : on affiche son état après activation.
                    let active = app
                        .use_year_use_case(&UseYearInput { year_reference: year.id.to_string() })?
                        .data;
                    emit_year(cli.json, &active)?;
                }
                YearCommand::List => {
                    let result = app.list_years_use_case(&ListYearsInput {})?;
                    emit_years(cli.json, &result.data)?;
                }
                YearCommand::Use { reference } => emit_year(
                    cli.json,
                    &app.use_year_use_case(&UseYearInput { year_reference: reference })?.data,
                )?,
                YearCommand::Show { reference } => emit_year(
                    cli.json,
                    &app.show_year_use_case(&ShowYearInput { year_reference: reference })?.data,
                )?,
                YearCommand::Rename { reference, label } => emit_year(
                    cli.json,
                    &app.rename_year_use_case(&RenameYearInput {
                        year_reference: reference,
                        label,
                    })?
                    .data,
                )?,
                YearCommand::Archive { references } => {
                    batch::for_each(cli, "Archivage d'année", &references, |reference| {
                        emit_year(
                            cli.json,
                            &app.archive_year_use_case(&ArchiveYearInput {
                                year_reference: reference.to_owned(),
                            })?
                            .data,
                        )
                    })?;
                }
            };
            Ok(None)
        }
        Command::Config {
            command: ConfigCommand::Asr { command: AsrConfigCommand::CourseProfile { command } },
        } => {
            run_course_profile(app, cli, command)?;
            Ok(None)
        }
        Command::Course { command } => {
            match command {
                CourseCommand::New { name, year } => {
                    let course = app
                        .create_course_use_case(&CreateCourseInput { name, year_reference: year })?
                        .data;
                    app.use_reference_use_case(&UseReferenceInput {
                        reference: course.id.to_string(),
                    })?;
                    emit_course_change(app, cli.json, &course)?;
                }
                CourseCommand::List { year } => {
                    let input = ListCoursesInput { year_reference: year };
                    let result = app.list_courses_use_case(&input)?;
                    let years = app.list_years_use_case(&ListYearsInput {})?.data;
                    emit_courses(cli.json, &result.data, |course| {
                        years
                            .iter()
                            .find(|year| year.id == course.academic_year_id)
                            .map(|year| year.label.clone())
                    })?;
                }
                CourseCommand::Show { reference } => {
                    let details = app
                        .show_course_details_use_case(&ShowCourseDetailsInput {
                            course_reference: reference,
                        })?
                        .data;
                    emit_course(
                        cli.json,
                        &details,
                        &details.course,
                        year_label(app, &details.course)?,
                        Some(details.active_session_count),
                    )?;
                }
                CourseCommand::Rename { reference, name } => emit_course_change(
                    app,
                    cli.json,
                    &app.rename_course_use_case(&RenameCourseInput {
                        course_reference: reference,
                        name,
                    })?
                    .data,
                )?,
                // Routées par `moved::of` avant l'ouverture du vault ; gardées ici
                // par exhaustivité.
                CourseCommand::TranscriptionProfileSet(moved) => {
                    return Err(super::super::moved::Moved::CourseTranscriptionProfileSet
                        .error(&moved.args));
                }
                CourseCommand::TranscriptionProfileReset(moved) => {
                    return Err(super::super::moved::Moved::CourseTranscriptionProfileReset
                        .error(&moved.args));
                }
                CourseCommand::End { references } => {
                    batch::for_each(cli, "Fin de cours", &references, |reference| {
                        emit_course_change(
                            app,
                            cli.json,
                            &app.end_course_use_case(&EndCourseInput {
                                course_reference: reference.to_owned(),
                            })?
                            .data,
                        )
                    })?;
                }
                CourseCommand::Reopen { references } => {
                    batch::for_each(cli, "Réouverture de cours", &references, |reference| {
                        emit_course_change(
                            app,
                            cli.json,
                            &app.reopen_course_use_case(&ReopenCourseInput {
                                course_reference: reference.to_owned(),
                            })?
                            .data,
                        )
                    })?;
                }
                CourseCommand::Archive { references, jobs } => {
                    let active_jobs = match jobs {
                        Some(ArchiveJobsArg::Cancel) => nemo_app::ActiveJobsOnArchive::Cancel,
                        Some(ArchiveJobsArg::Interrupt) => nemo_app::ActiveJobsOnArchive::Interrupt,
                        None => nemo_app::ActiveJobsOnArchive::Refuse,
                    };
                    batch::for_each(cli, "Archivage de cours", &references, |reference| {
                        let outcome = app
                            .archive_course_use_case(&ArchiveCourseInput {
                                course_reference: reference.to_owned(),
                                active_jobs,
                            })?
                            .data;
                        emit_course(
                            cli.json,
                            &outcome,
                            &outcome.course,
                            year_label(app, &outcome.course)?,
                            None,
                        )
                    })?;
                }
            };
            Ok(None)
        }
        Command::Session { command } => {
            match command {
                SessionCommand::New { course, date, title } => {
                    let created = app.create_session_use_case(&CreateSessionInput {
                        course_reference: course,
                        date,
                        title,
                    })?;
                    let session = created.data;
                    app.use_reference_use_case(&UseReferenceInput {
                        reference: session.id.to_string(),
                    })?;
                    emit_session_view(app, cli.json, &session)?;
                    emit_warning_notices(cli.json, "Séance créée", &created.warnings)?;
                }
                SessionCommand::List { course } => {
                    let input = ListSessionsInput { course_reference: course };
                    let result = app.list_sessions_use_case(&input)?;
                    emit_sessions(cli.json, &result.data)?;
                }
                SessionCommand::Show { reference } => {
                    let session = app
                        .show_session_use_case(&ShowSessionInput { session_reference: reference })?
                        .data;
                    emit_session_view(app, cli.json, &session)?
                }
                SessionCommand::Rename { reference, title } => emit_session_view(
                    app,
                    cli.json,
                    &app.rename_session_use_case(&RenameSessionInput {
                        session_reference: reference,
                        title,
                    })?
                    .data,
                )?,
                SessionCommand::Archive { references } => {
                    batch::for_each(cli, "Archivage de séance", &references, |reference| {
                        emit_session_view(
                            app,
                            cli.json,
                            &app.archive_session_use_case(&ArchiveSessionInput {
                                session_reference: reference.to_owned(),
                            })?
                            .data,
                        )
                    })?;
                }
                SessionCommand::Unarchive { references } => {
                    batch::for_each(cli, "Désarchivage de séance", &references, |reference| {
                        emit_session_view(
                            app,
                            cli.json,
                            &app.unarchive_session_use_case(&UnarchiveSessionInput {
                                session_reference: reference.to_owned(),
                            })?
                            .data,
                        )
                    })?;
                }
            };
            Ok(None)
        }
        Command::Context { command } => {
            match command {
                ContextCommand::Clear => {
                    app.clear_current_context_use_case(&ClearCurrentContextInput {})?;
                    emit_context_changed(
                        cli.json,
                        "Contexte effacé",
                        "Le contexte courant est vide ; l'historique est conservé.",
                        &app.today_use_case(&TodayInput {})?.data,
                        &serde_json::json!({
                            "status":"cleared",
                            "history_preserved": true,
                            "context":app.current_context_use_case(&CurrentContextInput {})?.data,
                        }),
                    )?;
                }
                ContextCommand::Set(set) => {
                    if set.year.is_none() && set.course.is_none() && set.session.is_none() {
                        bail!(
                            "`nemo context set` exige au moins `--year`, `--course` ou `--session`"
                        );
                    }
                    app.set_context_use_case(&SetContextInput {
                        year_reference: set.year,
                        course_reference: set.course,
                        session_reference: set.session,
                    })?;
                    emit_context_changed(
                        cli.json,
                        "Contexte mis à jour",
                        "Les commandes suivantes utilisent ce contexte sans qu'il soit répété.",
                        &app.today_use_case(&TodayInput {})?.data,
                        &serde_json::json!({
                            "status":"selected",
                            "context":app.current_context_use_case(&CurrentContextInput {})?.data,
                        }),
                    )?;
                }
                ContextCommand::Use { reference } => {
                    let selected =
                        app.use_reference_use_case(&UseReferenceInput { reference })?.data;
                    let result = match selected {
                        SelectedReference::Course(id) => {
                            serde_json::json!({"type":"course", "id":id})
                        }
                        SelectedReference::Session(id) => {
                            serde_json::json!({"type":"session", "id":id})
                        }
                    };
                    let sentence = match selected {
                        SelectedReference::Course(_) => "Le cours est maintenant le cours courant.",
                        SelectedReference::Session(_) => {
                            "La séance est maintenant la séance courante."
                        }
                    };
                    emit_context_changed(
                        cli.json,
                        "Contexte mis à jour",
                        sentence,
                        &app.today_use_case(&TodayInput {})?.data,
                        &result,
                    )?;
                }
                ContextCommand::Show(args) => {
                    let today = app.today_use_case(&TodayInput {})?.data;
                    let course = args
                        .course
                        .map(|reference| {
                            app.show_course_use_case(&ShowCourseInput {
                                course_reference: reference,
                            })
                            .map(|res| res.data)
                        })
                        .transpose()?;
                    emit_context_show(cli.json, &today, course.as_ref())?;
                }
            };
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}

/// Libellé de l'année d'un cours, pour l'affichage.
fn year_label(app: &NemoApp, course: &nemo_domain::Course) -> Result<Option<String>> {
    let year = app
        .show_year_use_case(&ShowYearInput { year_reference: course.academic_year_id.to_string() })?
        .data;
    Ok(Some(year.label))
}

fn emit_course_change(app: &NemoApp, json: bool, course: &nemo_domain::Course) -> Result<()> {
    emit_course(json, course, course, year_label(app, course)?, None)
}

fn emit_session_view(app: &NemoApp, json: bool, session: &nemo_domain::Session) -> Result<()> {
    let course = app
        .show_course_details_use_case(&ShowCourseDetailsInput {
            course_reference: session.course_id.to_string(),
        })?
        .data
        .course;
    emit_session(json, session, Some(&course))
}

/// `nemo config asr course-profile` : profil ASR persistant d'un cours.
fn run_course_profile(
    app: &NemoApp,
    cli: &DispatchOptions,
    command: CourseProfileCommand,
) -> Result<()> {
    match command {
        CourseProfileCommand::Set {
            reference,
            language,
            clear_language,
            prompt,
            clear_prompt,
            lexicon,
            clear_lexicon,
        } => {
            if language.is_none()
                && !clear_language
                && prompt.is_none()
                && !clear_prompt
                && lexicon.is_none()
                && !clear_lexicon
            {
                bail!(
                    "spécifie au moins un champ à modifier ; utilise `nemo config asr course-profile reset` pour effacer tout le profil"
                );
            }
            let current = app
                .resolve_course_for_context_use_case(&ResolveCourseForContextInput {
                    course_reference: reference,
                })?
                .data;
            let course_reference = current.id.to_string();
            let mut profile = current.transcription_profile;
            if let Some(language) = language {
                profile.language = Some(language);
            } else if clear_language {
                profile.language = None;
            }
            if let Some(prompt) = prompt {
                profile.initial_prompt = Some(prompt);
            } else if clear_prompt {
                profile.initial_prompt = None;
            }
            if let Some(path) = lexicon.as_deref() {
                profile.lexicon_terms = read_lexicon_file(path)?;
            } else if clear_lexicon {
                profile.lexicon_terms.clear();
            }
            let course =
                app.set_course_transcription_profile_use_case(
                    &SetCourseTranscriptionProfileInput { course_reference, profile },
                )?
                .data;
            emit_course_change(app, cli.json, &course)?;
            // Un prompt enregistré mais sans effet doit se voir tout de suite.
            if let Some(note) =
                crate::cli::configuration::course_prompt_note(&course.transcription_profile)
            {
                if note.warning {
                    crate::nemo_eprintln!("Avertissement : {}", note.message);
                } else {
                    crate::nemo_eprintln!("{}", note.message);
                }
            }
        }
        CourseProfileCommand::Reset { reference } => {
            let current = app
                .resolve_course_for_context_use_case(&ResolveCourseForContextInput {
                    course_reference: reference,
                })?
                .data;
            let course = app
                .set_course_transcription_profile_use_case(&SetCourseTranscriptionProfileInput {
                    course_reference: current.id.to_string(),
                    profile: nemo_domain::CourseTranscriptionProfile::default(),
                })?
                .data;
            emit_course_change(app, cli.json, &course)?;
        }
    }
    Ok(())
}
