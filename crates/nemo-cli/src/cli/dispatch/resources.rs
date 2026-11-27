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
                let result = run_ingest_add(app, &args, cli.json)?;
                if let Some(reference) = args.session.as_deref().or(args.course.as_deref()) {
                    app.use_reference_use_case(&UseReferenceInput {
                        reference: reference.to_owned(),
                    })?;
                }
                emit(cli.json, &result)?;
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
        Command::Ingest { command: IngestCommand::Discard { capture_id } } => {
            {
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
                let discarded = app
                    .discard_audio_capture_use_case(&DiscardAudioCaptureInput {
                        capture_id: capture_id.clone(),
                    })?
                    .data;
                emit(
                    cli.json,
                    &serde_json::json!({
                        "status": if discarded { "discarded" } else { "not_found" },
                        "capture_id": capture_id,
                    }),
                )?;
            };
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
                if let Some(session_reference) = args.session.as_deref() {
                    if selected_session.is_none() {
                        anyhow::bail!(
                            "la capture `{capture_id}` n'appartient pas à la séance `{session_reference}` ou n'est pas récupérable"
                        );
                    }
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
                if !cli.json
                    && !cli.no_interactive
                    && io::stdin().is_terminal()
                    && io::stdout().is_terminal()
                    && report.candidates.iter().any(|candidate| candidate.recoverable)
                {
                    let mut prompt =
                        PresentationModel::with_title("Importer une capture récupérable");
                    prompt.add_paragraph(
                        "Saisis l'identifiant exact ; Entrée seule conserve les artefacts.",
                    );
                    emit_presentation(false, &prompt)?;
                    let selected = prompt_line("Identifiant de capture > ")?;
                    if !selected.is_empty() {
                        if let Some(session_reference) = args.session.as_deref() {
                            let scoped = app
                                .list_audio_capture_recoveries_use_case(
                                    &ListAudioCaptureRecoveriesInput {
                                        session_reference: Some(session_reference.to_owned()),
                                    },
                                )?
                                .data;
                            if !scoped.candidates.iter().any(|candidate| {
                                candidate.capture_id == selected && candidate.recoverable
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
                            |progress| {
                                app.recover_audio_capture_use_case(
                                    &RecoverAudioCaptureInput { capture_id: selected.to_owned() },
                                    progress,
                                )
                                .map(|result| result.data)
                            },
                        )?;
                        if let Some(session_reference) = selected_session.as_deref() {
                            app.use_reference_use_case(&UseReferenceInput {
                                reference: session_reference.to_owned(),
                            })?;
                        }
                        emit_recovery_outcome(app, cli.json, &outcome)?;
                    }
                }
            }
            Ok(None)
        }
        Command::Doc { command } => {
            match command {
                DocCommand::Add(args) => {
                    let result = run_ingest_add(app, &args, cli.json)?;
                    if let Some(reference) = args.session.as_deref().or(args.course.as_deref()) {
                        app.use_reference_use_case(&UseReferenceInput {
                            reference: reference.to_owned(),
                        })?;
                    }
                    emit(cli.json, &result)?;
                    if !cli.json {
                        emit_ingest_next_actions(app, &result.material)?;
                    }
                }
                DocCommand::List(args) => {
                    let entries = list_doc_entries(app, &args)?;
                    emit_doc_list(cli.json, app, &entries, args.archived)?;
                }
                DocCommand::Show { reference } => {
                    let material = app
                        .show_material_use_case(&ShowMaterialInput {
                            material_reference: reference,
                        })?
                        .data;
                    emit(cli.json, &material)?
                }
                DocCommand::Open { reference } => {
                    let material = app
                        .show_material_use_case(&ShowMaterialInput {
                            material_reference: reference,
                        })?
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
                    let session = app
                        .resolve_session_for_context_use_case(&ResolveSessionForContextInput {
                            session_reference: session.clone(),
                        })?
                        .data;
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
                            bail!("le retrait de ressource exige --yes en mode non interactif");
                        }
                        if !prompt_yes_no(&format!(
                            "Retirer `{reference}` du catalogue et supprimer son fichier source ? Les preuves et runs seront conservés."
                        ))? {
                            bail!("retrait de ressource annulé");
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
                            "status": "archived",
                            "resource": material.id,
                            "original_name": material.original_name,
                            "stored_path": material.stored_path,
                            "archived_at": material.archived_at,
                            "history_preserved": true,
                        }),
                    )?;
                }
            };
            Ok(None)
        }
        Command::Find(args) => {
            emit(
                cli.json,
                &app.find_use_case(&FindInput { query: args.query, limit: args.limit })?.data,
            )?;
            Ok(None)
        }
        Command::Index { command: IndexCommand::Rebuild } => {
            {
                let indexed =
                    run_with_cli_operation_events("search.rebuild", cli.json, |progress| {
                        app.rebuild_search_index_use_case_with_progress(
                            &RebuildSearchIndexInput {},
                            progress,
                        )
                        .map(|result| result.data)
                    })?;
                emit(cli.json, &serde_json::json!({"status":"rebuilt", "documents":indexed}))?;
            };
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}
