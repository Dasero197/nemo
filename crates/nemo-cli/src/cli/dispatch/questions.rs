//! Dispatch des commandes questions de Nemo.
use super::*;
use crate::cli::handlers::WorkloadOperation;

pub(super) fn dispatch(
    app: &NemoApp,
    cli: &DispatchOptions,
    command: Command,
) -> Result<Option<Command>> {
    match command {
        Command::Questions { command } => {
            match command {
                QuestionsCommand::Generate(args) => {
                    let defaults = load_defaults(&defaults_config_path()?)?;
                    let max_questions = args.max_questions.unwrap_or(
                        effective_default_value(&defaults, "question_generation.max_questions")?
                            .parse::<usize>()
                            .context("question_generation.max_questions invalide")?,
                    );
                    // Les questions déclarent `text_generation` : sans `--provider`,
                    // elles reçoivent le défaut de cette capacité.
                    let route = resolve_ai_route(
                        &provider_config_store()?,
                        &AiRouteChoice {
                            capability: AiCapability::TextGeneration,
                            explicit_provider: args.provider.as_deref(),
                            explicit_model: args.model.as_deref(),
                            every_route: AiRouteOverrides::default(),
                            no_fallback: args.no_fallback,
                        },
                    )?;
                    // Mesure sans appel : avertit, demande l'accord ou refuse un plan très gros.
                    let thresholds = resolve_workload_thresholds(&defaults)?;
                    if let Some(workload) = app
                        .inspect_question_drafts_workload(
                            &args.run,
                            &args.topics,
                            max_questions,
                            args.recompute,
                            route.as_route(),
                        )
                        .ok()
                        .flatten()
                        && !super::workload::guard_single_plan(
                            cli,
                            &workload,
                            &thresholds,
                            &super::workload::notice_context(
                                WorkloadOperation::QuestionGeneration,
                                &args.run,
                                hints::questions_generate_yes(&args.run).to_string(),
                                &route.profile,
                                false,
                                None,
                            ),
                        )?
                    {
                        return Ok(None);
                    }
                    // Après un arrêt confirmé, le processus attend que le conseil de reprise
                    // soit affiché avant de quitter.
                    let exit_hold =
                        super::shutdown::ExitHold::arm("Annonce de la reprise des questions");
                    let outcome = match run_with_cli_operation_events(
                        "questions.generate",
                        cli.json,
                        |progress| {
                            app.generate_question_drafts_for_digest_use_case(
                                &GenerateQuestionDraftsInput {
                                    run_reference: args.run.clone(),
                                    topic_references: args.topics.clone(),
                                    max_questions,
                                    recompute: args.recompute,
                                },
                                route.as_route(),
                                progress,
                            )
                            .map(|result| result.data)
                        },
                    ) {
                        Ok(outcome) => outcome,
                        Err(error) => {
                            if is_ai_cancelled(&error) {
                                let advice = emit_cancelled_generation_advice(
                                    cli.json,
                                    "Génération des questions",
                                    &hints::questions_generate(&args.run).to_string(),
                                );
                                exit_hold.release();
                                advice?;
                                return Err(interruption_after_cancellation(&error));
                            }
                            emit_ai_failure_advice(
                                cli.json,
                                &error,
                                FailureContext::Restart,
                                &route.profile.id,
                                &hints::questions_generate(&args.run).to_string(),
                            )?;
                            return Err(error);
                        }
                    };
                    emit_questions_generated_outcome(cli.json, &outcome)?;
                }
                QuestionsCommand::Compare { course, limit } => {
                    let result = app.compare_question_formulations_use_case(
                        &CompareQuestionFormulationsInput { course_reference: course, limit },
                    )?;
                    emit_similarities(
                        cli.json,
                        "Questions proches",
                        "Aucune paire de questions proches ou identiques.",
                        &result.data,
                    )?;
                    emit_warning_notices(cli.json, "Comparaison partielle", &result.warnings)?;
                }
                QuestionsCommand::Accumulate { session, runs } => {
                    let resolved = app
                        .resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                            session_reference: session,
                        })?
                        .data;
                    let outcome = app
                        .accumulate_questions_from_runs_use_case(&AccumulateQuestionsInput {
                            session_reference: resolved.id.to_string(),
                            run_references: runs,
                        })?
                        .data;
                    emit_accumulated_questions(cli.json, &outcome)?;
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
                    emit_question_created(cli.json, &question, &version)?;
                }
                QuestionsCommand::List(args) => {
                    if !(1..=500).contains(&args.limit) {
                        bail!("--limit doit être compris entre 1 et 500");
                    }
                    let state = args.state.as_deref().map(str::parse::<QuestionState>).transpose()
                        .context("état de question invalide ; valeurs : draft, active, disabled, archived")?;
                    let result = app.list_questions_use_case(&ListQuestionsInput {
                        course_reference: args.course.clone(),
                        state,
                        limit: args.limit,
                    })?;
                    emit_question_list(cli.json, &result.data)?;
                    emit_warning_notices(cli.json, "Liste tronquée", &result.warnings)?;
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
                    let reference = args.reference.as_deref().context("référence requise")?;
                    let input = args.input.as_deref().context("--input est requis")?;
                    let payload = read_question_payload(input)?;
                    let version = app
                        .revise_question_use_case(&ReviseQuestionInput {
                            question_reference: reference.to_owned(),
                            payload,
                            course_reference: args.course,
                        })?
                        .data;
                    emit_question_revised(cli.json, &version)?;
                }
                QuestionsCommand::Archive { references, course } => {
                    let references = batch::distinct(&references);
                    if !cli.yes {
                        if !can_ask(cli.json, cli.no_interactive) {
                            bail!("l'archivage exige une confirmation interactive ou --yes");
                        }
                        // Seules les questions qui peuvent vraiment être archivées sont
                        // proposées à la confirmation.
                        let valid = references
                            .iter()
                            .filter(|reference| {
                                app.check_question_archivable(reference, course.as_deref()).is_ok()
                            })
                            .cloned()
                            .collect::<Vec<_>>();
                        let question = match valid.as_slice() {
                            [] => None,
                            [_] => {
                                Some("Archiver cette question et toutes ses versions ?".to_owned())
                            }
                            many => Some(format!(
                                "Archiver {} ({}) et toutes leurs versions ?",
                                crate::cli::handlers::count_noun(
                                    many.len() as u64,
                                    "question",
                                    "questions"
                                ),
                                batch::listed(many)
                            )),
                        };
                        if let Some(question) = question
                            && !prompt_yes_no(&question)?
                        {
                            let mut model = PresentationModel::with_title("Archivage annulé")
                                .with_badge(PresentationBadge::muted("ANNULÉ"));
                            model
                                .add_paragraph("Archivage annulé ; aucune modification effectuée.");
                            emit_presentation(false, &model)?;
                            return Ok(None);
                        }
                    }
                    batch::for_each(cli, "Archivage de question", &references, |reference| {
                        let question = app
                            .archive_question_use_case(&ArchiveQuestionInput {
                                question_reference: reference.to_owned(),
                                course_reference: course.clone(),
                            })?
                            .data;
                        emit_outcome(
                            cli.json,
                            "Question archivée",
                            nemo_core::PresentationBadge::success("ARCHIVÉE"),
                            vec![format!(
                                "La question {} ({}) est archivée ; ses versions restent consultables.",
                                question.id.short_ref(),
                                question.question_type.label()
                            )],
                            &question,
                        )
                    })?;
                }
            };
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}
