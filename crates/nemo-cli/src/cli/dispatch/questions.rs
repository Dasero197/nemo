//! Dispatch des commandes questions de Nemo.
use super::*;

pub(super) fn dispatch(
    app: &NemoApp,
    cli: &DispatchOptions,
    command: Command,
) -> Result<Option<Command>> {
    match command {
        Command::Questions { command } => {
            match command {
                QuestionsCommand::Generate(args) => {
                    let registry = load_provider_registry(&provider_config_path()?)?;
                    let defaults = load_defaults(&defaults_config_path()?)?;
                    let max_questions = args.max_questions.unwrap_or(
                        effective_default_value(&defaults, "question_generation.max_questions")?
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
                    apply_digest_profile_defaults(&mut profile, args.model.as_deref(), &defaults)?;
                    if !args.no_fallback
                        && !stored_profile.fallback_profiles.is_empty()
                        && profile.model != stored_profile.model
                    {
                        bail!(
                            "le modèle a été remplacé pour cette génération, mais la chaîne fallback est liée aux limites de contexte du modèle enregistré ; modifie le profil avec `nemo config providers add` avant d'utiliser un autre modèle"
                        );
                    }
                    let route_profiles = resolve_provider_route_profiles(
                        &registry,
                        &profile,
                        args.no_fallback,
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
                    let outcome = run_with_cli_operation_events(
                        "questions.generate",
                        cli.json,
                        |progress| {
                            app.generate_question_drafts_for_digest_use_case(
                                &GenerateQuestionDraftsInput {
                                    run_reference: args.run.clone(),
                                    topic_references: args.topics.clone(),
                                    max_questions,
                                },
                                &profile,
                                provider_owner.as_ref(),
                                progress,
                            )
                            .map(|result| result.data)
                        },
                    )?;
                    emit_questions_generated_outcome(cli.json, &outcome)?;
                }
                QuestionsCommand::Compare { course, limit } => emit(
                    cli.json,
                    &app.compare_question_formulations_use_case(
                        &CompareQuestionFormulationsInput { course_reference: course, limit },
                    )?
                    .data,
                )?,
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
                    let questions = app
                        .list_questions_use_case(&ListQuestionsInput {
                            course_reference: args.course.clone(),
                            state,
                            limit: args.limit,
                        })?
                        .data;
                    emit_question_list(cli.json, &questions)?;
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
                QuestionsCommand::Archive { reference, course } => {
                    if !cli.yes {
                        if cli.json || cli.no_interactive || !io::stdin().is_terminal() {
                            bail!("l'archivage exige une confirmation interactive ou --yes");
                        }
                        if !prompt_yes_no("Archiver cette question et toutes ses versions ?")? {
                            let mut model = PresentationModel::with_title("Archivage annulé")
                                .with_badge(PresentationBadge::muted("ANNULÉ"));
                            model
                                .add_paragraph("Archivage annulé ; aucune modification effectuée.");
                            emit_presentation(false, &model)?;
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
            };
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}
