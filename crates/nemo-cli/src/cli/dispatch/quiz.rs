//! Dispatch des commandes quiz de Nemo.
use super::*;

/// Quiz : `quiz web` remet l'application au serveur, d'où le passage par valeur.
pub(super) fn dispatch(
    app: NemoApp,
    cli: &DispatchOptions,
    command: Command,
) -> Result<Option<Command>> {
    match command {
        Command::Quiz(args) => {
            // --answer ne sert qu'à répondre : au démarrage d'un quiz et à sa reprise. Une
            // sous-commande qui l'ignorerait en silence (web, show, sessions…) le refuse.
            if !args.answers.is_empty()
                && !matches!(args.action, None | Some(QuizCommand::Resume { .. }))
            {
                let browser = if matches!(args.action, Some(QuizCommand::Web { .. })) {
                    " ; avec `quiz web`, les réponses se donnent dans le navigateur"
                } else {
                    ""
                };
                bail!(
                    "--answer ne s'utilise que pour répondre à un quiz (`nemo quiz --answer <réponse>` ou `nemo quiz resume <session> --answer <réponse>`){browser}"
                );
            }
            match args.action {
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
                            resource_references: args.resources.clone(),
                            count,
                            minimum_repeat_interval_days: repeat_after_days,
                        })?
                        .data;
                    select_deduced_quiz_course(&app);
                    check_new_session_answers(&app, &details, &args.answers)?;
                    run_quiz_flow(&app, details, &args.answers, interactive, cli.json)?;
                }
                Some(QuizCommand::Web { lan, ttl }) => {
                    let defaults = load_defaults(&defaults_config_path()?)?;
                    let (count, repeat_after_days) = resolve_quiz_settings(&args, &defaults)?;
                    if !(1..=nemo_web::MAX_WEB_TTL_MINUTES).contains(&ttl) {
                        bail!(
                            "--ttl doit être compris entre 1 et {}",
                            crate::cli::handlers::count_noun(
                                nemo_web::MAX_WEB_TTL_MINUTES,
                                "minute",
                                "minutes"
                            )
                        );
                    }
                    let details = app
                        .start_quiz_use_case(&StartQuizInput {
                            course_reference: args.course.clone(),
                            topic_references: args.topics.clone(),
                            resource_references: args.resources.clone(),
                            count,
                            minimum_repeat_interval_days: repeat_after_days,
                        })?
                        .data;
                    select_deduced_quiz_course(&app);
                    let session_reference = details.session.id.short_ref();
                    let vault_root = app.vault().root().to_path_buf();
                    let server_ready = std::cell::Cell::new(false);
                    // L'activité couvre toute la commande, message de fin compris : sans
                    // elle, un Ctrl+C confirmé terminerait le processus dès l'arrêt du
                    // serveur, avant que « quiz non terminé » ne soit affiché.
                    let web_quiz_activity = nemo_shutdown::activity("quiz web");
                    let served = nemo_web::run_quiz_web(
                        app,
                        &session_reference,
                        nemo_web::WebQuizOptions { lan, ttl_minutes: ttl },
                        |ready| {
                            server_ready.set(true);
                            let mut model = nemo_core::PresentationModel::with_title(format!(
                                "Quiz web — session {}",
                                ready.session_reference
                            ));
                            let mut details =
                                nemo_core::KeyValueGroup::with_title("Serveur de quiz");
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
                    );
                    let finished = finish_web_quiz(
                        &vault_root,
                        &session_reference,
                        server_ready.get(),
                        served,
                        cli.json,
                    );
                    drop(web_quiz_activity);
                    finished?;
                }
                Some(QuizCommand::Resume { reference, answers }) => {
                    // `--answer` placé avant ou après `resume` compte de la même façon.
                    let answers: Vec<String> =
                        args.answers.iter().chain(answers.iter()).cloned().collect();
                    if !args.resources.is_empty() {
                        bail!("--resource ne s'utilise qu'au démarrage d'un quiz");
                    }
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
                        && answers.is_empty()
                        && details.session.state == nemo_app::QuizSessionState::InProgress
                    {
                        let mut model = presentation_from_data(
                            format!("Session {} en cours", details.session.id.short_ref()),
                            &details,
                        )?;
                        model.add_paragraph(format!(
                            "Session {} toujours en cours ; utilise --answer ou reprends-la dans un terminal.",
                            details.session.id.short_ref()
                        ));
                        emit_presentation(cli.json, &model)?;
                    } else {
                        run_quiz_flow(&app, details, &answers, interactive, cli.json)?;
                    }
                }
                Some(QuizCommand::Abandon { references }) => {
                    if !args.resources.is_empty() {
                        bail!("--resource ne s'utilise qu'au démarrage d'un quiz");
                    }
                    batch::for_each(cli, "Abandon de quiz", &references, |reference| {
                        let session = app
                            .abandon_quiz_use_case(&AbandonQuizInput {
                                session_reference: reference.to_owned(),
                            })?
                            .data;
                        let mut model = presentation_from_data(
                            format!("Session {} abandonnée", session.id.short_ref()),
                            &session,
                        )?
                        .with_badge(PresentationBadge::warning("ABANDONNÉE"));
                        model.add_paragraph(format!(
                            "Session {} abandonnée ; ses réponses ne seront pas comptées dans les statistiques.",
                            session.id.short_ref()
                        ));
                        emit_presentation(cli.json, &model)
                    })?;
                }
                Some(QuizCommand::Show { reference }) => {
                    if !args.resources.is_empty() {
                        bail!("--resource ne s'utilise qu'au démarrage d'un quiz");
                    }
                    let details = app
                        .show_quiz_session_use_case(&ShowQuizSessionInput {
                            session_reference: reference.clone(),
                        })?
                        .data;
                    emit_quiz_session(cli.json, &details)?;
                }
                Some(QuizCommand::Sessions { course, limit }) => {
                    if !args.resources.is_empty() {
                        bail!("--resource ne s'utilise qu'au démarrage d'un quiz");
                    }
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
                Some(QuizCommand::ExportAnki(anki_args)) => {
                    if !args.resources.is_empty() {
                        bail!("--resource ne s'utilise qu'au démarrage d'un quiz");
                    }
                    if anki_args.output.extension().and_then(|value| value.to_str()) != Some("tsv")
                    {
                        bail!("le fichier d'export Anki doit porter l'extension .tsv");
                    }
                    let cards = app
                        .anki_export_cards_use_case(&ExportAnkiCardsInput {
                            course_reference: anki_args.course.clone(),
                            topic_references: anki_args.topics.clone(),
                        })?
                        .data;
                    if cards.is_empty() {
                        bail!(
                            "aucune question active approuvée ne correspond au périmètre demandé"
                        );
                    }
                    write_anki_export(&anki_args.output, &cards)?;
                    emit_anki_exported(cli.json, cards.len(), &anki_args.output)?;
                }
            };
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}

/// Statistiques et revue itérative : elles empruntent l'application, comme les
/// autres familles, pour que le contexte puisse suivre la commande terminée.
pub(super) fn dispatch_stats_and_iterations(
    app: &NemoApp,
    cli: &DispatchOptions,
    command: Command,
) -> Result<Option<Command>> {
    match command {
        Command::Stats(args) => {
            {
                let statistics = app
                    .quiz_statistics_use_case(&QuizStatisticsInput {
                        course_reference: args.course.clone(),
                        topic_references: args.topics.clone(),
                    })?
                    .data;
                emit_quiz_statistics(cli.json, &statistics, args.sessions)?;
            };
            Ok(None)
        }
        Command::Iter { command } => {
            match command {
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
                        run_review_iteration_interactive(app)?;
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
                                &StartQuestionReviewIterationInput { course_reference: course },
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
                                anyhow::anyhow!("`nemo iter start digest` exige --run <run-ref>")
                            })?;
                            app.start_digest_review_iteration_use_case(
                                &StartDigestReviewIterationInput { run_reference: run.to_owned() },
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
                        run_review_iteration_interactive(app)?;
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
                    let iteration = if current.state == nemo_app::ReviewIterationState::Suspended {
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
                        run_review_iteration_interactive(app)?;
                    }
                }
                Some(IterCommand::Pause) => {
                    let iteration = app.suspend_review_iteration_use_case()?.data;
                    let mut model = presentation_from_data("Itération suspendue", &iteration)?;
                    model.add_paragraph(format!(
                        "Itération suspendue : {} · position {}/{}",
                        iteration.id.short_ref(),
                        iteration.cursor.saturating_add(1).min(iteration.items.len()),
                        iteration.items.len()
                    ));
                    emit_presentation(cli.json, &model)?;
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
                    if !cli.yes && (cli.json || cli.no_interactive || !io::stdin().is_terminal()) {
                        anyhow::bail!("la confirmation non interactive exige --yes");
                    }
                    let iteration = if cli.yes {
                        Some(app.confirm_review_iteration_use_case()?.data)
                    } else {
                        run_with_cli_interaction_events("review.confirm", |context| {
                            app.confirm_review_iteration_with_interaction_use_case(context)
                                .map(|result| result.data)
                        })?
                    };
                    if let Some(iteration) = iteration {
                        let mut model = presentation_from_data("Revue confirmée", &iteration)?
                            .with_badge(PresentationBadge::success("CONFIRMÉE"));
                        model.add_paragraph(format!(
                            "Revue confirmée : {} · {}.",
                            iteration.id.short_ref(),
                            crate::cli::handlers::count_noun(
                                iteration.items.len() as u64,
                                "élément traité",
                                "éléments traités"
                            )
                        ));
                        emit_presentation(cli.json, &model)?;
                    } else {
                        let mut model = PresentationModel::with_title("Confirmation annulée")
                            .with_badge(PresentationBadge::muted("EN ATTENTE"));
                        model.add_paragraph("Confirmation annulée ; l'itération reste en attente.");
                        emit_presentation(cli.json, &model)?;
                    }
                }
                Some(IterCommand::Cancel) => {
                    let iteration = app.cancel_review_iteration_use_case()?.data;
                    let mut model = presentation_from_data("Itération annulée", &iteration)?
                        .with_badge(PresentationBadge::warning("ANNULÉE"));
                    model.add_paragraph(format!(
                        "Itération annulée : {}. Aucun élément métier n'a été modifié.",
                        iteration.id.short_ref()
                    ));
                    emit_presentation(cli.json, &model)?;
                }
            };
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}

/// Après le serveur de quiz web : une session créée pour un serveur qui n'a jamais démarré
/// est abandonnée (elle ne contient aucune réponse) ; sinon l'issue est rappelée, avec la
/// commande de reprise si le quiz n'est pas terminé.
fn finish_web_quiz(
    vault_root: &Path,
    session_reference: &str,
    server_ready: bool,
    served: Result<(), nemo_web::WebQuizError>,
    json: bool,
) -> Result<()> {
    let app = NemoApp::open(vault_root)
        .with_context(|| format!("réouverture du vault {}", vault_root.display()))?;
    if !server_ready {
        let abandoned = app.abandon_quiz_use_case(&nemo_app::AbandonQuizInput {
            session_reference: session_reference.to_owned(),
        });
        let error = served.err().map_or_else(
            || anyhow::anyhow!("le serveur de quiz web s'est arrêté avant d'être prêt"),
            anyhow::Error::from,
        );
        return Err(match abandoned {
            Ok(_) => error.context(format!(
                "le serveur de quiz web n'a pas démarré ; la session {session_reference} a été abandonnée"
            )),
            Err(abandon_error) => error.context(format!(
                "le serveur de quiz web n'a pas démarré ; la session {session_reference} reste ouverte ({abandon_error:#}) : `{}`",
                crate::cli::hints::quiz_abandon(session_reference)
            )),
        });
    }
    let details = app
        .show_quiz_session_use_case(&ShowQuizSessionInput {
            session_reference: session_reference.to_owned(),
        })?
        .data;
    let completed = details.session.state != nemo_app::QuizSessionState::InProgress;
    if !json {
        let mut model = nemo_core::PresentationModel::with_title(format!(
            "Quiz web — session {session_reference}"
        ));
        match details.session.grade.as_ref() {
            Some(grade) => model.add_paragraph(format!(
                "Score : {}/{} ({}).",
                grade.correct_count,
                grade.total_count,
                format_percent(grade.percentage())
            )),
            None if details.session.state == nemo_app::QuizSessionState::Abandoned => {
                model.add_paragraph("Session abandonnée.")
            }
            None if completed => model.add_paragraph("Session terminée sans note."),
            None => model.add_paragraph(format!(
                "Quiz non terminé : reprends-le avec `{}`.",
                crate::cli::hints::quiz_resume(session_reference)
            )),
        };
        crate::cli::output::emit_model_to_stderr(false, &model)?;
    }
    served.map_err(anyhow::Error::from)
}

/// Le quiz passe hors du circuit commun de fin de commande (`quiz web` remet
/// l'application au serveur) : un cours déduit au-delà du contexte est
/// sélectionné dès que le quiz a démarré, comme pour les autres commandes.
fn select_deduced_quiz_course(app: &NemoApp) {
    if let Some(selected) = app.take_implicit_context_selection()
        && let Err(error) = app.apply_context_selection(selected)
    {
        tracing::warn!(%error, "contexte non mis à jour après le démarrage du quiz");
    }
}
