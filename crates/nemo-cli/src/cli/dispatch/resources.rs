//! Dispatch des commandes resources de Nemo.
use super::*;

pub(super) fn dispatch(
    app: &NemoApp,
    cli: &DispatchOptions,
    command: Command,
) -> Result<Option<Command>> {
    match command {
        Command::Ingest { command: IngestCommand::Add(args) } => {
            {
                let result = run_ingest_add(app, &args, cli.json, cli.no_interactive)?;
                if let Some(reference) = args.session.as_deref().or(args.course.as_deref()) {
                    app.use_reference_use_case(&UseReferenceInput {
                        reference: reference.to_owned(),
                    })?;
                }
                emit_ingest_added(app, cli.json, &result)?;
                emit_text_index_warning(cli.json, &result)?;
                if !cli.json {
                    emit_ingest_next_actions(app, &result.material)?;
                }
            };
            Ok(None)
        }
        Command::Ingest { command: IngestCommand::Record(record) } => {
            {
                run_ingest_record(app, record, cli.json, cli.no_interactive)?;
            };
            Ok(None)
        }
        Command::Ingest { command: IngestCommand::Discard { capture_ids } } => {
            let capture_ids = batch::distinct(&capture_ids);
            let question = match capture_ids.as_slice() {
                [only] => format!("Supprimer définitivement le staging de capture `{only}` ?"),
                ids => format!(
                    "Supprimer définitivement le staging de {} ({}) ?",
                    crate::cli::handlers::count_noun(ids.len() as u64, "capture", "captures"),
                    batch::listed(ids)
                ),
            };
            batch::confirm(
                cli,
                &question,
                "la suppression de capture exige --yes en mode --json ou non interactif",
                "suppression de capture annulée",
            )?;
            batch::for_each(cli, "Suppression de capture", &capture_ids, |capture_id| {
                let discarded = app
                    .discard_audio_capture_use_case(&DiscardAudioCaptureInput {
                        capture_id: capture_id.to_owned(),
                    })?
                    .data;
                let data = serde_json::json!({
                    "status": if discarded { "discarded" } else { "not_found" },
                    "capture_id": capture_id,
                });
                if discarded {
                    emit_outcome(
                        cli.json,
                        "Capture supprimée",
                        nemo_core::PresentationBadge::success("SUPPRIMÉE"),
                        vec![format!("Le staging de la capture `{capture_id}` est supprimé.")],
                        &data,
                    )
                } else {
                    emit_outcome(
                        cli.json,
                        "Capture introuvable",
                        nemo_core::PresentationBadge::warning("INTROUVABLE"),
                        vec![format!(
                            "Aucun staging pour la capture `{capture_id}` : il a peut-être déjà été supprimé."
                        )],
                        &data,
                    )
                }
            })?;
            Ok(None)
        }
        Command::Ingest { command: IngestCommand::Recover(args) } => {
            if let Some(capture_id) = args.import.as_deref() {
                let recoveries = app
                    .list_audio_capture_recoveries_use_case(&ListAudioCaptureRecoveriesInput {
                        session_reference: args.session.clone(),
                    })?
                    .data;
                let selected_session = recoveries
                    .candidates
                    .iter()
                    .find(|candidate| candidate.capture_id == capture_id)
                    .map(|candidate| candidate.session_id.clone());
                if let Some(session_reference) = args.session.as_deref()
                    && selected_session.is_none()
                {
                    anyhow::bail!(
                        "la capture `{capture_id}` n'appartient pas à la séance `{session_reference}` ou n'est pas récupérable"
                    );
                }
                let outcome =
                    run_with_cli_operation_events("audio.capture.recover", cli.json, |progress| {
                        app.recover_audio_capture_use_case(
                            &RecoverAudioCaptureInput { capture_id: capture_id.to_owned() },
                            progress,
                        )
                        .map(|result| result.data)
                    })?;
                if let Some(session_reference) = selected_session.as_deref() {
                    app.use_reference_use_case(&UseReferenceInput {
                        reference: session_reference.to_owned(),
                    })?;
                }
                emit_recovery_outcome(app, cli.json, &outcome)?;
            } else {
                let report = app
                    .list_audio_capture_recoveries_use_case(&ListAudioCaptureRecoveriesInput {
                        session_reference: args.session.clone(),
                    })?
                    .data;
                emit_recovery_report(cli.json, &report)?;
                if can_ask(cli.json, cli.no_interactive) {
                    let candidates = report
                        .candidates
                        .iter()
                        .filter(|candidate| candidate.recoverable)
                        .collect::<Vec<_>>();
                    if !candidates.is_empty() {
                        let mut choices = candidates
                            .iter()
                            .map(|candidate| {
                                format!(
                                    "{} · {} · {} · {}",
                                    candidate.capture_id,
                                    candidate.device_name,
                                    format_duration_ms(candidate.duration_ms),
                                    format_size_bytes(candidate.size_bytes),
                                )
                            })
                            .collect::<Vec<_>>();
                        let skip_index = choices.len();
                        choices.push("Ne rien importer maintenant".to_owned());
                        let selected_index = prompt_function_key_choice(
                            "Importer une capture récupérable",
                            &choices,
                        )?;
                        if selected_index != skip_index {
                            let candidate = candidates
                                .get(selected_index)
                                .context("capture sélectionnée indisponible")?;
                            let selected_session = candidate.session_id.clone();
                            let outcome = run_with_cli_operation_events(
                                "audio.capture.recover",
                                cli.json,
                                |progress| {
                                    app.recover_audio_capture_use_case(
                                        &RecoverAudioCaptureInput {
                                            capture_id: candidate.capture_id.clone(),
                                        },
                                        progress,
                                    )
                                    .map(|result| result.data)
                                },
                            )?;
                            app.use_reference_use_case(&UseReferenceInput {
                                reference: selected_session,
                            })?;
                            emit_recovery_outcome(app, cli.json, &outcome)?;
                        }
                    }
                }
            }
            Ok(None)
        }
        Command::Doc { command } => {
            match command {
                DocCommand::Add(args) => {
                    let result = run_ingest_add(app, &args, cli.json, cli.no_interactive)?;
                    if let Some(reference) = args.session.as_deref().or(args.course.as_deref()) {
                        app.use_reference_use_case(&UseReferenceInput {
                            reference: reference.to_owned(),
                        })?;
                    }
                    emit_ingest_added(app, cli.json, &result)?;
                    emit_text_index_warning(cli.json, &result)?;
                    if !cli.json {
                        emit_ingest_next_actions(app, &result.material)?;
                    }
                }
                DocCommand::List(args) => {
                    let (entries, scope) = list_doc_entries_with_scope(app, &args)?;
                    emit_doc_list(cli.json, app, &entries, args.archived, &scope)?;
                }
                DocCommand::Show { reference } => {
                    let material = app
                        .show_material_use_case(&ShowMaterialInput {
                            material_reference: reference,
                        })?
                        .data;
                    emit_doc_show(app, cli.json, &material)?
                }
                DocCommand::Open { reference } => {
                    let material = app
                        .show_material_use_case(&ShowMaterialInput {
                            material_reference: reference,
                        })?
                        .data;
                    let path = material_original_path(app, &material)?;
                    let opened_path = open_in_system_app(&path)?;
                    emit_outcome(
                        cli.json,
                        "Ressource ouverte",
                        nemo_core::PresentationBadge::success("OUVERTE"),
                        vec![format!(
                            "« {} » est ouverte avec l'application du système.",
                            material.original_name
                        )],
                        &serde_json::json!({
                            "status": "opened",
                            "resource": material.id,
                            "path": opened_path,
                        }),
                    )?;
                }
                DocCommand::Mark { reference, sensitive } => {
                    let material = app.set_material_sensitive(&reference, sensitive)?;
                    emit_outcome(
                        cli.json,
                        "Ressource confidentielle",
                        nemo_core::PresentationBadge::success("CONFIDENTIEL"),
                        vec![format!(
                            "« {} » et ses copies de même empreinte sont marqués confidentiels.",
                            material.original_name
                        )],
                        &serde_json::json!({"status":"sensitive", "resource":material.id, "sensitive":sensitive}),
                    )?;
                }
                DocCommand::Unmark { reference } => {
                    let material = app.set_material_sensitive(&reference, false)?;
                    emit_outcome(
                        cli.json,
                        "Ressource normale",
                        nemo_core::PresentationBadge::success("NORMAL"),
                        vec![format!(
                            "« {} » et ses copies de même empreinte sont marqués comme normaux.",
                            material.original_name
                        )],
                        &serde_json::json!({"status":"normal", "resource":material.id, "sensitive":false}),
                    )?;
                }
                DocCommand::Withhold { reference } => {
                    let material = app
                        .show_material_use_case(&ShowMaterialInput {
                            material_reference: reference.clone(),
                        })?
                        .data;
                    batch::confirm_valid(
                        cli,
                        std::slice::from_ref(&reference),
                        |_| Ok(()),
                        |_| {
                            format!(
                                "Supprimer l'original de « {} » ? Les extraits et résultats pédagogiques seront gardés.",
                                material.original_name
                            )
                        },
                        "le retrait de l'original exige --yes en mode --json ou non interactif",
                        "retrait de l'original annulé",
                    )?;
                    let material = app.withhold_material_original(&reference)?;
                    emit_outcome(
                        cli.json,
                        "Original retiré",
                        nemo_core::PresentationBadge::success("RETIRÉ"),
                        vec![format!(
                            "L'original de « {} » a été retiré ; les données dérivées restent disponibles.",
                            material.original_name
                        )],
                        &serde_json::json!({"status":"withheld", "resource":material.id, "sensitive":material.sensitive, "original_removed":material.original_removed}),
                    )?;
                }
                DocCommand::Link { resources, sessions, pages } => {
                    let pages = combine_page_selections(&pages)?;
                    // Les séances sont résolues une fois pour toutes les ressources.
                    let sessions = if sessions.is_empty() {
                        vec![
                            app.resolve_session_for_context_use_case(
                                &ResolveSessionForContextInput { session_reference: None },
                            )?
                            .data
                            .id
                            .to_string(),
                        ]
                    } else {
                        sessions
                    };
                    batch::for_each(cli, "Liaison de ressource", &resources, |resource| {
                        let linked = app
                            .link_material_use_case(&LinkMaterialInput {
                                material_reference: resource.to_owned(),
                                session_references: sessions.clone(),
                                pages: pages.clone(),
                            })?
                            .data;
                        let data = serde_json::json!({
                            "resource": resource,
                            "new_links": linked.created,
                            "pages_updated": linked.pages_updated,
                            "pages": pages.as_ref().map(|selection| match selection.ranges() {
                                Some(ranges) => ranges.to_string(),
                                None => "all".to_owned(),
                            }),
                            "requested_sessions": sessions.len(),
                        });
                        let mut sentences = vec![format!(
                            "`{resource}` : {} nouveau(x) lien(s) sur {} séance(s) demandée(s).",
                            linked.created,
                            sessions.len()
                        )];
                        if linked.pages_updated > 0 {
                            sentences.push(format!(
                                "Les pages retenues ont été mises à jour pour {} séance(s).",
                                linked.pages_updated
                            ));
                        }
                        emit_outcome(
                            cli.json,
                            "Ressource liée",
                            nemo_core::PresentationBadge::success("LIÉE"),
                            sentences,
                            &data,
                        )
                    })?;
                    if let [session_reference] = sessions.as_slice() {
                        app.use_reference_use_case(&UseReferenceInput {
                            reference: session_reference.to_owned(),
                        })?;
                    }
                }
                DocCommand::Unlink { resources, session } => {
                    let session = app
                        .resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                            session_reference: session.clone(),
                        })?
                        .data;
                    batch::for_each(cli, "Retrait d'association", &resources, |resource| {
                        app.unlink_material_use_case(&UnlinkMaterialInput {
                            material_reference: resource.to_owned(),
                            session_reference: session.id.to_string(),
                        })?;
                        emit_outcome(
                            cli.json,
                            "Ressource détachée",
                            nemo_core::PresentationBadge::success("DÉTACHÉE"),
                            vec![format!(
                                "`{resource}` n'est plus liée à la séance « {} ». La ressource reste dans le cours.",
                                session.title
                            )],
                            &serde_json::json!({"status":"unlinked", "resource":resource, "session":session.id}),
                        )
                    })?;
                }
                DocCommand::Refresh { references } => {
                    let references = batch::distinct(&references);
                    let question = |valid: &[String]| match valid {
                        [only] => format!(
                            "Accepter le contenu actuel de l'original de `{only}` ? Les extractions et digests faits sur l'ancien contenu ne seront plus réutilisés."
                        ),
                        many => format!(
                            "Accepter le contenu actuel des originaux de {} ({}) ? Les extractions et digests faits sur l'ancien contenu ne seront plus réutilisés.",
                            crate::cli::handlers::count_noun(
                                many.len() as u64,
                                "ressource",
                                "ressources"
                            ),
                            batch::listed(many)
                        ),
                    };
                    batch::confirm_valid(
                        cli,
                        &references,
                        |reference| Ok(app.check_material_accepts_changes(reference)?),
                        question,
                        "l'actualisation d'un original exige --yes en mode --json ou non interactif",
                        "actualisation annulée",
                    )?;
                    batch::for_each(cli, "Actualisation d'original", &references, |reference| {
                        let refresh = app
                            .refresh_material_use_case(&RefreshMaterialInput {
                                material_reference: reference.to_owned(),
                            })?
                            .data;
                        emit_material_refresh(cli.json, &refresh)
                    })?;
                }
                DocCommand::Remove { references } => {
                    let references = batch::distinct(&references);
                    let question = |valid: &[String]| match valid {
                        [only] => format!(
                            "Retirer `{only}` du catalogue et supprimer son fichier source ? Les preuves et runs seront conservés."
                        ),
                        many => format!(
                            "Retirer {} ({}) du catalogue et supprimer leurs fichiers sources ? Les preuves et runs seront conservés.",
                            crate::cli::handlers::count_noun(
                                many.len() as u64,
                                "ressource",
                                "ressources"
                            ),
                            batch::listed(many)
                        ),
                    };
                    batch::confirm_valid(
                        cli,
                        &references,
                        |reference| Ok(app.check_material_accepts_changes(reference)?),
                        question,
                        "le retrait de ressource exige --yes en mode --json ou non interactif",
                        "retrait de ressource annulé",
                    )?;
                    batch::for_each(cli, "Retrait de ressource", &references, |reference| {
                        let material = app
                            .remove_material_use_case(&RemoveMaterialInput {
                                material_reference: reference.to_owned(),
                            })?
                            .data;
                        emit_outcome(
                            cli.json,
                            "Ressource retirée",
                            nemo_core::PresentationBadge::success("ARCHIVÉE"),
                            vec![format!(
                                "« {} » est retirée du catalogue et son fichier source est supprimé ; les preuves et les runs sont conservés.",
                                material.original_name
                            )],
                            &serde_json::json!({
                                "status": "archived",
                                "resource": material.id,
                                "original_name": material.original_name,
                                "stored_path": material.stored_path,
                                "archived_at": material.archived_at,
                                "history_preserved": true,
                            }),
                        )
                    })?;
                }
            };
            Ok(None)
        }
        Command::Search(args) => {
            run_search(app, args, cli.json, cli.no_interactive)?;
            Ok(None)
        }
        Command::Index { command: IndexCommand::Rebuild } => {
            {
                let report =
                    run_with_cli_operation_events("search.rebuild", cli.json, |progress| {
                        app.rebuild_search_index_use_case_with_progress(
                            &RebuildSearchIndexInput {},
                            progress,
                        )
                        .map(|result| result.data)
                    })?;
                if report.unindexed.is_empty() && report.text_not_indexed.is_empty() {
                    emit_outcome(
                        cli.json,
                        "Index de recherche reconstruit",
                        nemo_core::PresentationBadge::success("TERMINÉ"),
                        vec![format!("{} document(s) indexé(s).", report.documents)],
                        &serde_json::json!({"status":"rebuilt", "documents":report.documents}),
                    )?;
                } else {
                    let mut sentences = Vec::new();
                    if !report.unindexed.is_empty() {
                        sentences.push(format!(
                            "{} document(s) restent hors de l'index ; vérifie leurs fichiers avec `nemo doctor --full`.",
                            report.unindexed.len()
                        ));
                        sentences.extend(
                            report
                                .unindexed
                                .iter()
                                .map(|document| format!("Non indexé : {document}.")),
                        );
                    }
                    if !report.text_not_indexed.is_empty() {
                        sentences.push(format!(
                            "{} texte(s) ne sont indexés que par leur nom.",
                            report.text_not_indexed.len()
                        ));
                    }
                    sentences.extend(report.text_not_indexed.iter().map(|note| {
                        let mut characters = note.chars();
                        let first = characters.next().map(char::to_uppercase);
                        format!(
                            "{}{}.",
                            first.into_iter().flatten().collect::<String>(),
                            characters.as_str()
                        )
                    }));
                    let (status, title, badge) = if report.unindexed.is_empty() {
                        (
                            "rebuilt",
                            "Index de recherche reconstruit",
                            nemo_core::PresentationBadge::success("Terminé"),
                        )
                    } else {
                        (
                            "rebuilt_with_gaps",
                            "Index de recherche reconstruit en partie",
                            nemo_core::PresentationBadge::warning("INCOMPLET"),
                        )
                    };
                    emit_presentation(
                        cli.json,
                        &outcome_model(
                            title,
                            badge,
                            sentences,
                            &serde_json::json!({
                                "status": status,
                                "documents": report.documents,
                                "unindexed": report.unindexed,
                                "text_not_indexed": report.text_not_indexed,
                            }),
                        )?,
                    )?;
                }
            };
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}
