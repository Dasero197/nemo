//! Dispatch des commandes topics de Nemo.
use super::*;

pub(super) fn dispatch(
    app: &NemoApp,
    cli: &DispatchOptions,
    command: Command,
) -> Result<Option<Command>> {
    match command {
        Command::Topics { command } => {
            match command {
                TopicsCommand::List { course } => {
                    let result =
                        app.list_topics_use_case(&ListTopicsInput { course_reference: course })?;
                    emit(cli.json, &result.data)?;
                }
                TopicsCommand::Compare { course } => emit(
                    cli.json,
                    &app.compare_topic_formulations_use_case(&CompareTopicFormulationsInput {
                        course_reference: course,
                    })?
                    .data,
                )?,
                TopicsCommand::Accumulate { session, runs } => {
                    let resolved = app
                        .resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                            session_reference: session,
                        })?
                        .data;
                    let outcome = app
                        .accumulate_topics_from_runs_use_case(&AccumulateTopicsInput {
                            session_reference: resolved.id.to_string(),
                            run_references: runs,
                        })?
                        .data;
                    emit_accumulated_topics(cli.json, &outcome)?;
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
                        (Some(session), None) => {
                            app.attach_topic_to_session_use_case(&AttachTopicToSessionInput {
                                topic_reference: args.topic.clone(),
                                session_reference: session.to_owned(),
                            })?
                            .data
                        }
                        (None, Some(material)) => {
                            app.attach_topic_to_material_use_case(&AttachTopicToMaterialInput {
                                topic_reference: args.topic.clone(),
                                material_reference: material.to_owned(),
                            })?
                            .data
                        }
                        (None, None) => {
                            let session = app
                                .resolve_session_for_context_use_case(
                                    &ResolveSessionForContextInput { session_reference: None },
                                )?
                                .data;
                            app.attach_topic_to_session_use_case(&AttachTopicToSessionInput {
                                topic_reference: args.topic.clone(),
                                session_reference: session.id.to_string(),
                            })?
                            .data
                        }
                        (Some(_), Some(_)) => {
                            anyhow::bail!("indique exactement une cible : --session ou --material")
                        }
                    };
                    emit(cli.json, &topic)?;
                }
                TopicsCommand::Detach(args) => {
                    let topic = match (args.session.as_deref(), args.material.as_deref()) {
                        (Some(session), None) => {
                            app.detach_topic_from_session_use_case(&DetachTopicFromSessionInput {
                                topic_reference: args.topic.clone(),
                                session_reference: session.to_owned(),
                            })?
                            .data
                        }
                        (None, Some(material)) => {
                            app.detach_topic_from_material_use_case(
                                &DetachTopicFromMaterialInput {
                                    topic_reference: args.topic.clone(),
                                    material_reference: material.to_owned(),
                                },
                            )?
                            .data
                        }
                        (None, None) => {
                            let session = app
                                .resolve_session_for_context_use_case(
                                    &ResolveSessionForContextInput { session_reference: None },
                                )?
                                .data;
                            app.detach_topic_from_session_use_case(&DetachTopicFromSessionInput {
                                topic_reference: args.topic.clone(),
                                session_reference: session.id.to_string(),
                            })?
                            .data
                        }
                        (Some(_), Some(_)) => {
                            anyhow::bail!("indique exactement une cible : --session ou --material")
                        }
                    };
                    emit(cli.json, &topic)?;
                }
                TopicsCommand::Suggest { session, provider, model } => {
                    let session = app
                        .resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                            session_reference: session.clone(),
                        })?
                        .data;
                    let session_reference = session.id.to_string();
                    let registry = load_provider_registry(&provider_config_path()?)?;
                    let defaults = load_defaults(&defaults_config_path()?)?;
                    let available = registry
                        .providers
                        .iter()
                        .map(|profile| profile.id.clone())
                        .collect::<Vec<_>>();
                    let resolved_provider = defaults
                        .resolve(
                            "digest.provider",
                            provider.as_deref(),
                            registry.default_provider.as_deref(),
                            &available,
                        )
                        .context(
                            "impossible de choisir le fournisseur LLM pour les suggestions topics",
                        )?;
                    let mut profile =
                        registry.get(&resolved_provider.value).cloned().with_context(|| {
                            format!("profil fournisseur `{}` introuvable", resolved_provider.value)
                        })?;
                    apply_digest_profile_defaults(&mut profile, model.as_deref(), &defaults)?;
                    let adapter =
                        ProviderAdapter::from_profile(profile.clone(), &KeyringCredentialResolver)?;
                    let outcome = run_with_cli_operation_events(
                        "topics.suggest",
                        cli.json,
                        |progress| {
                            app.suggest_topics_for_session_use_case(
                                &SuggestTopicsForSessionInput {
                                    session_reference: session_reference.clone(),
                                },
                                &profile,
                                &adapter,
                                progress,
                            )
                            .map(|result| result.data)
                        },
                    )?;
                    emit_topic_suggestions_outcome(cli.json, &outcome)?;
                }
                TopicsCommand::Suggestions { course, state } => {
                    let state = state
                        .map(|value| value.parse::<TopicSuggestionState>())
                        .transpose()
                        .context(
                            "état de suggestion invalide ; valeurs : pending, accepted, rejected",
                        )?;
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
            };
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}
