//! Dispatch des commandes topics de Nemo.
use super::*;
use crate::cli::handlers::WorkloadOperation;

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
                    emit_topics_list(cli.json, &result.data)?;
                }
                TopicsCommand::Compare { course } => emit_similarities(
                    cli.json,
                    "Notions proches",
                    "Aucune paire de notions proches ou identiques.",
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
                    emit_topic_card(
                        cli.json,
                        "Notion créée",
                        &topic,
                        &names_of(app, &topic)?,
                        Vec::new(),
                    )?;
                }
                TopicsCommand::Rename { reference, name, course } => {
                    let result = app.rename_topic_use_case(&RenameTopicInput {
                        topic_reference: reference,
                        name,
                        course_reference: course,
                    })?;
                    emit_topic_card(
                        cli.json,
                        "Notion renommée",
                        &result.data,
                        &names_of(app, &result.data)?,
                        Vec::new(),
                    )?;
                    emit_warning_notices(cli.json, "Alias retirés", &result.warnings)?;
                }
                TopicsCommand::Merge { source, target, course } => {
                    let result = app.merge_topics_use_case(&MergeTopicsInput {
                        source_reference: source.clone(),
                        target_reference: target,
                        course_reference: course,
                    })?;
                    emit_topic_card(
                        cli.json,
                        "Notions fusionnées",
                        &result.data,
                        &names_of(app, &result.data)?,
                        vec![format!(
                            "`{source}` a été fusionnée dans `{}` : son nom devient un alias et ses rattachements sont repris.",
                            result.data.name
                        )],
                    )?;
                    emit_warning_notices(cli.json, "Alias retirés", &result.warnings)?;
                }
                TopicsCommand::Relate { source, target, kind, course } => {
                    let relation_kind = kind.parse::<nemo_domain::TopicRelationKind>()?;
                    let relation = app
                        .relate_topics_use_case(&RelateTopicsInput {
                            source_reference: source,
                            target_reference: target,
                            relation_kind,
                            course_reference: course.clone(),
                        })?
                        .data;
                    let topics = app
                        .list_topics_use_case(&ListTopicsInput { course_reference: course })?
                        .data;
                    let names: TopicNames = topics
                        .into_iter()
                        .map(|topic| (topic.id.to_string(), topic.name))
                        .collect();
                    emit_topic_relation(cli.json, &relation, &names)?;
                }
                TopicsCommand::Unrelate { source, target, kind, course } => {
                    let relation_kind = kind.parse::<nemo_domain::TopicRelationKind>()?;
                    app.unrelate_topics_use_case(&UnrelateTopicsInput {
                        source_reference: source.clone(),
                        target_reference: target.clone(),
                        relation_kind,
                        course_reference: course,
                    })?;
                    emit_topic_unrelated(cli.json, &source, &target, relation_kind)?;
                }
                TopicsCommand::Alias { command } => match command {
                    TopicAliasCommand::Add { reference, alias, course } => {
                        let topic = app
                            .add_topic_alias_use_case(&AddTopicAliasInput {
                                topic_reference: reference,
                                alias,
                                course_reference: course,
                            })?
                            .data;
                        emit_topic_card(
                            cli.json,
                            "Alias ajouté",
                            &topic,
                            &names_of(app, &topic)?,
                            Vec::new(),
                        )?;
                    }
                    TopicAliasCommand::Remove { reference, alias, course } => {
                        let topic = app
                            .remove_topic_alias_use_case(&RemoveTopicAliasInput {
                                topic_reference: reference,
                                alias,
                                course_reference: course,
                            })?
                            .data;
                        emit_topic_card(
                            cli.json,
                            "Alias retiré",
                            &topic,
                            &names_of(app, &topic)?,
                            Vec::new(),
                        )?;
                    }
                },
                TopicsCommand::Relations { reference, course } => {
                    let topics = app
                        .list_topics_use_case(&ListTopicsInput {
                            course_reference: course.clone(),
                        })?
                        .data;
                    let relations = app
                        .list_topic_relations_use_case(&ListTopicRelationsInput {
                            topic_reference: reference,
                            course_reference: course,
                        })?
                        .data;
                    emit_topic_relations(cli.json, &topics, &relations)?;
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
                    let target = match (args.session.as_deref(), args.material.as_deref()) {
                        (None, Some(material)) => format!("la ressource `{material}`"),
                        (Some(session), _) => format!("la séance `{session}`"),
                        (None, None) => "la séance courante".to_owned(),
                    };
                    emit_topic_card(
                        cli.json,
                        "Notion rattachée",
                        &topic,
                        &names_of(app, &topic)?,
                        vec![format!("La notion est maintenant rattachée à {target}.")],
                    )?;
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
                    let target = match (args.session.as_deref(), args.material.as_deref()) {
                        (None, Some(material)) => format!("la ressource `{material}`"),
                        (Some(session), _) => format!("la séance `{session}`"),
                        (None, None) => "la séance courante".to_owned(),
                    };
                    emit_topic_card(
                        cli.json,
                        "Notion détachée",
                        &topic,
                        &names_of(app, &topic)?,
                        vec![format!("La notion est détachée de {target}.")],
                    )?;
                }
                TopicsCommand::Suggest { session, provider, model, recompute } => {
                    let session = app
                        .resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                            session_reference: session.clone(),
                        })?
                        .data;
                    let session_reference = session.id.to_string();
                    // Les suggestions passent par le runtime partagé (quotas, retries,
                    // fallbacks) et déclarent `text_generation`.
                    let route = resolve_ai_route(
                        &provider_config_store()?,
                        &AiRouteChoice {
                            capability: AiCapability::TextGeneration,
                            explicit_provider: provider.as_deref(),
                            explicit_model: model.as_deref(),
                            every_route: AiRouteOverrides::default(),
                            no_fallback: false,
                        },
                    )?;
                    // Mesure sans appel : avertit, demande l'accord ou refuse un plan très gros.
                    let thresholds =
                        resolve_workload_thresholds(&load_defaults(&defaults_config_path()?)?)?;
                    if let Some(workload) = app
                        .inspect_topic_suggestions_workload(
                            &session_reference,
                            recompute,
                            route.as_route(),
                        )
                        .ok()
                        .flatten()
                        && !super::workload::guard_single_plan(
                            cli,
                            &workload,
                            &thresholds,
                            &super::workload::notice_context(
                                WorkloadOperation::TopicSuggestions,
                                &session.id.short_ref(),
                                hints::topics_suggest_yes(&session.id.short_ref()).to_string(),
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
                        super::shutdown::ExitHold::arm("Annonce de la reprise des thèmes");
                    let outcome = match run_with_cli_operation_events(
                        "topics.suggest",
                        cli.json,
                        |progress| {
                            app.suggest_topics_for_session_use_case(
                                &SuggestTopicsForSessionInput {
                                    session_reference: session_reference.clone(),
                                    recompute,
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
                                    "Suggestion des thèmes",
                                    &hints::topics_suggest(&session_reference).to_string(),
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
                                &hints::topics_suggest(&session_reference).to_string(),
                            )?;
                            return Err(error);
                        }
                    };
                    let names = topic_names(app, Some(session.course_id.to_string()))?;
                    emit_topic_suggestions_outcome(cli.json, &outcome, &names)?;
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
                            course_reference: course.clone(),
                            state,
                        })?
                        .data;
                    let names = topic_names(app, course)?;
                    emit_topic_suggestions_list(cli.json, &suggestions, &names)?;
                }
                TopicsCommand::Accept { references } => {
                    decide_topic_suggestions(
                        app,
                        cli,
                        &references,
                        TopicSuggestionDecision::Accept,
                    )?;
                }
                TopicsCommand::Reject { references } => {
                    decide_topic_suggestions(
                        app,
                        cli,
                        &references,
                        TopicSuggestionDecision::Reject,
                    )?;
                }
            };
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}

/// Noms des notions du cours, pour nommer la notion existante qu'une suggestion vise.
fn topic_names(app: &NemoApp, course_reference: Option<String>) -> Result<TopicNames> {
    Ok(app
        .list_topics_use_case(&ListTopicsInput { course_reference })?
        .data
        .into_iter()
        .map(|topic| (topic.id.to_string(), topic.name))
        .collect())
}

/// Noms des notions du cours de `topic`, pour nommer sa notion parente.
fn names_of(app: &NemoApp, topic: &nemo_domain::Topic) -> Result<TopicNames> {
    topic_names(app, Some(topic.course_id.to_string()))
}

/// Accepte ou rejette chaque suggestion désignée.
fn decide_topic_suggestions(
    app: &NemoApp,
    cli: &DispatchOptions,
    references: &[String],
    decision: TopicSuggestionDecision,
) -> Result<()> {
    let action = match decision {
        TopicSuggestionDecision::Accept => "Acceptation de suggestion",
        TopicSuggestionDecision::Reject => "Rejet de suggestion",
    };
    batch::for_each(cli, action, references, |reference| {
        let suggestion = app
            .decide_topic_suggestion_use_case(&DecideTopicSuggestionInput {
                suggestion_reference: reference.to_owned(),
                decision,
            })?
            .data;
        let session = app
            .resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                session_reference: Some(suggestion.target_session_id.to_string()),
            })?
            .data;
        let names = topic_names(app, Some(session.course_id.to_string()))?;
        emit_topic_suggestion_decision(cli.json, &suggestion, &names)
    })
}
