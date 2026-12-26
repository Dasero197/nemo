//! Dispatch des commandes transcript de Nemo.

use super::*;
use crate::cli::{
    editor::resolve_transcript_editor,
    transcript_workspace::{
        MAX_TRANSCRIPT_EDIT_DOCUMENT_BYTES, MAX_TRANSCRIPT_RECONCILIATION_JOURNAL_BYTES,
        ensure_json_document_size, read_bounded_transcript_edit_file,
        read_bounded_transcript_edit_file_with_limit, read_transcript_edit_document,
        transcript_edit_document_value, transcript_reconciliation_journal_path,
        transcript_workspace_document_path, verify_transcript_edit_document_source,
        write_json_atomically, write_json_atomically_with_limit,
    },
};
use nemo_app::{PendingTranscriptionRemovals, TranscriptionRevisionOutcome};
use nemo_fs::ReadablePath;

pub(super) fn dispatch(
    app: &NemoApp,
    cli: &DispatchOptions,
    command: Command,
) -> Result<Option<Command>> {
    match command {
        Command::Transcript { command: TranscriptCommand::Recover(args) } => {
            let input = RecoverTranscriptionInput { job_reference: args.job_reference };
            let outcome =
                run_with_cli_operation_events("transcript.recover", cli.json, |progress| {
                    app.recover_transcription_use_case(&input, progress).map(|result| result.data)
                })?;
            emit_transcription_summary(cli.json, app, &outcome)?;
            Ok(None)
        }
        Command::Transcript { command: TranscriptCommand::Show(args) } => {
            {
                if args.open && args.output.is_none() {
                    bail!(
                        "--open nécessite --output PATH pour exporter la transcription avant de l'ouvrir"
                    );
                }
                let (job_reference, run_reference) = resolve_transcript_references(
                    app,
                    &args.reference,
                    args.legacy_run_reference.as_deref(),
                )?;
                let draft = app
                    .load_transcription_edit_draft_use_case(&LoadTranscriptionEditDraftInput {
                        job_reference: job_reference.clone(),
                        run_reference: run_reference.clone(),
                    })?
                    .data;
                // Le format demandé ne concerne que le fichier exporté ; --json ne change que
                // la sortie du terminal. L'affichage reste un modèle de présentation.
                if let Some(path) = args.output.as_deref() {
                    let file_format = args.format;
                    let rendered = render_transcript(&draft, file_format)?;
                    write_new_export(path, rendered.as_bytes())?;
                    let opened = args.open && try_open_created_file(path, cli.json);
                    let result = serde_json::json!({
                        "status": "exported",
                        "path": path.readable(),
                        "format": file_format.as_str(),
                        "segments": draft.segments.len(),
                        "run_reference": draft.run_reference,
                        "opened": opened,
                    });
                    if !cli.json {
                        let mut model = PresentationModel::with_title("Transcription exportée")
                            .with_badge(PresentationBadge::success("Export terminé"));
                        let mut details = KeyValueGroup::new();
                        details
                            .add("Fichier", path.readable())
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
            };
            Ok(None)
        }
        Command::Transcript { command: TranscriptCommand::Edit(args) } => {
            let (job_reference, run_reference) = resolve_transcript_references(
                app,
                &args.reference,
                args.legacy_run_reference.as_deref(),
            )?;
            let draft = app
                .load_transcription_edit_draft_use_case(&LoadTranscriptionEditDraftInput {
                    job_reference,
                    run_reference,
                })?
                .data;
            let (path, document_kind) = if args.quarantine {
                (ensure_transcript_quarantine_edit_document(app, &draft)?, "quarantaine")
            } else {
                (ensure_transcript_edit_document(app, &draft)?, "transcription principale")
            };

            let editor = resolve_transcript_editor(args.editor, args.editor_args)?;
            let opened = if let Some((program, arguments)) = editor {
                let program = crate::cli::editor::locate_editor_program(&program)?;
                // `OsString` peut contenir des octets non UTF-8 sur Unix ; convertir
                // uniquement pour le message d'erreur, sans altérer l'argument passé au processus.
                let program_display = program.to_string_lossy();
                let mut command = std::process::Command::new(&program);
                command.args(&arguments).arg(&path);
                nemo_shutdown::process::scrub_secrets(&mut command);
                // Au premier plan : l'éditeur garde le terminal et son Ctrl+C.
                match nemo_shutdown::process::foreground_child(
                    format!("éditeur {program_display}"),
                    &mut command,
                )
                .with_context(|| format!("lancement de l'éditeur {program_display}"))?
                {
                    nemo_shutdown::process::ChildOutcome::Success => {}
                    nemo_shutdown::process::ChildOutcome::Interrupted => {
                        return Err(nemo_shutdown::Interrupted.into());
                    }
                    nemo_shutdown::process::ChildOutcome::Failed(code) => {
                        bail!("l'éditeur {program_display} s'est terminé avec le code {code}");
                    }
                }
                true
            } else if !cli.no_interactive && io::stdin().is_terminal() {
                open_in_system_app(&path)?;
                true
            } else {
                false
            };
            // L'éditeur peut avoir enregistré son fichier : ce n'est qu'un document
            // de travail. Aucune révision approuvée n'est créée ici.
            emit_transcript_document_path(cli.json, &path, document_kind, opened)?;
            Ok(None)
        }
        Command::Transcript { command: TranscriptCommand::Path(args) } => {
            let (job_reference, run_reference) = resolve_transcript_references(
                app,
                &args.reference,
                args.legacy_run_reference.as_deref(),
            )?;
            let draft = app
                .load_transcription_edit_draft_use_case(&LoadTranscriptionEditDraftInput {
                    job_reference,
                    run_reference,
                })?
                .data;
            let (path, document_kind) = if args.quarantine {
                (ensure_transcript_quarantine_edit_document(app, &draft)?, "quarantaine")
            } else {
                (ensure_transcript_edit_document(app, &draft)?, "transcription principale")
            };
            emit_transcript_document_path(cli.json, &path, document_kind, false)?;
            Ok(None)
        }
        Command::Transcript { command: TranscriptCommand::Validate(args) } => {
            // Ancienne forme `<job> <run>` : deux références dont la première est un
            // job et non une ressource transcrite. Sinon, c'est un lot de ressources :
            // une ressource inconnue y échoue sans masquer la seconde.
            if let [job, run] = args.references.as_slice()
                && app
                    .resolve_transcription_for_material_use_case(
                        &ResolveTranscriptionForMaterialInput { material_reference: job.clone() },
                    )
                    .is_err()
                && app
                    .show_processing_job_use_case(&ShowProcessingJobInput {
                        reference: job.clone(),
                    })
                    .is_ok()
            {
                validate_transcript(app, cli, job, Some(run), args.document.as_deref())?;
                return Ok(None);
            }
            if args.document.is_some() && batch::distinct(&args.references).len() > 1 {
                bail!("--document n'accepte qu'une ressource");
            }
            batch::for_each(cli, "Validation de transcription", &args.references, |reference| {
                validate_transcript(app, cli, reference, None, args.document.as_deref())
            })?;
            Ok(None)
        }
        Command::Transcript { command: TranscriptCommand::Reconcile(args) } => {
            let (job_reference, run_reference) = resolve_transcript_references(
                app,
                &args.reference,
                args.legacy_run_reference.as_deref(),
            )?;
            let draft = app
                .load_transcription_edit_draft_use_case(&LoadTranscriptionEditDraftInput {
                    job_reference,
                    run_reference,
                })?
                .data;
            let main_path = ensure_transcript_edit_document(app, &draft)?;
            let quarantine_path = ensure_transcript_quarantine_edit_document(app, &draft)?;
            let main_document_bytes = read_bounded_transcript_edit_file(&main_path)?;
            let mut main_document: serde_json::Value = serde_json::from_slice(&main_document_bytes)
                .context("le document principal doit être un JSON valide")?;
            verify_transcript_edit_document_source(&main_document, &draft, &main_path)?;
            let main_segments: Vec<nemo_app::TranscriptionSegmentEdit> = serde_json::from_value(
                main_document
                    .get("segments")
                    .cloned()
                    .context("tableau `segments` absent du document principal")?,
            )
            .context("segments du document principal invalides")?;

            let quarantine_bytes = read_bounded_transcript_edit_file(&quarantine_path)?;
            let mut quarantine: serde_json::Value = serde_json::from_slice(&quarantine_bytes)
                .context("le document de quarantaine doit être un JSON valide")?;
            verify_quarantine_edit_document_source(app, &draft, &quarantine)?;
            record_removed_quarantine_entries(app, &draft, &mut quarantine)?;
            let outcome = app
                .reconcile_transcription_quarantine_use_case(
                    &nemo_app::ReconcileTranscriptionQuarantineInput {
                        draft: draft.clone(),
                        main_segments,
                        quarantine,
                    },
                )?
                .data;

            main_document
                .as_object_mut()
                .context("document principal non objet")?
                .insert("segments".to_owned(), serde_json::to_value(&outcome.segments)?);
            ensure_json_document_size(&main_document, MAX_TRANSCRIPT_EDIT_DOCUMENT_BYTES)?;
            ensure_json_document_size(&outcome.quarantine, MAX_TRANSCRIPT_EDIT_DOCUMENT_BYTES)?;
            let journal_path = transcript_reconciliation_journal_path(app, &draft)?;
            let journal = serde_json::json!({
                "schema_version": 1,
                "artifact_kind": "transcript_reconciliation_commit",
                "main_document": &main_document,
                "quarantine_document": &outcome.quarantine,
            });
            // Le journal permet de terminer la mise à jour des deux documents si le
            // processus s'interrompt entre les remplacements atomiques.
            write_json_atomically_with_limit(
                &journal_path,
                &journal,
                MAX_TRANSCRIPT_RECONCILIATION_JOURNAL_BYTES,
            )?;
            complete_pending_transcript_reconciliation(app, &draft)?;
            let to_correct = outcome.remaining_count.saturating_sub(outcome.pending_decision_count);
            let result = serde_json::json!({
                "status": "reconciled_pending_validation",
                "imported_segments": outcome.imported_count,
                "discarded_segments": outcome.discarded_count,
                "remaining_quarantine_segments": outcome.remaining_count,
                "segments_to_correct": to_correct,
                "pending_decision_segments": outcome.pending_decision_count,
                "automatic_repairs": &outcome.automatic_repairs,
                "main_document": main_path.readable(),
                "quarantine_document": quarantine_path.readable(),
                "validated": false,
            });
            if !cli.json {
                let mut model = PresentationModel::with_title("Quarantaine réconciliée")
                    .with_badge(PresentationBadge::warning("Validation principale en attente"));
                let mut details = KeyValueGroup::new();
                details
                    .add("Segments réintégrés", outcome.imported_count.to_string())
                    .add("Segments supprimés", outcome.discarded_count.to_string())
                    .add("À corriger", to_correct.to_string())
                    .add("En attente de ta décision", outcome.pending_decision_count.to_string())
                    .add("Corrections automatiques", outcome.automatic_repairs.len().to_string())
                    .add("Document principal", main_path.readable())
                    .add("Quarantaine", quarantine_path.readable());
                model.add_key_values(details);
                model.add_paragraph("Les segments valides ont été réintégrés. La transcription n'est pas encore approuvée : vérifie le document puis lance `nemo transcript validate`.");
                if outcome.pending_decision_count > 0 {
                    model.add_paragraph("Une entrée en attente garde `\"decision\": null` : mets `\"reintegrate\"` pour la remettre dans le transcript ou `\"discard\"` pour l'écarter, puis relance `nemo transcript reconcile`.");
                }
                emit_presentation(false, &model)?;
            } else {
                emit(true, &result)?;
            }
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}

fn complete_pending_transcript_reconciliation(
    app: &NemoApp,
    draft: &nemo_app::TranscriptionEditDraft,
) -> Result<()> {
    let journal_path = transcript_reconciliation_journal_path(app, draft)?;
    let journal_metadata = match fs::symlink_metadata(&journal_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error).context("inspection du journal de réconciliation interrompue");
        }
    };
    if !journal_metadata.is_file() || journal_metadata.file_type().is_symlink() {
        bail!("le journal de réconciliation n'est pas un fichier ordinaire");
    }
    let journal_bytes = read_bounded_transcript_edit_file_with_limit(
        &journal_path,
        MAX_TRANSCRIPT_RECONCILIATION_JOURNAL_BYTES,
    )
    .context("lecture du journal de réconciliation interrompue")?;
    let journal: serde_json::Value = serde_json::from_slice(&journal_bytes).context(
        "journal de réconciliation corrompu ; les documents de travail n'ont pas été remplacés",
    )?;
    if journal.get("schema_version").and_then(serde_json::Value::as_u64) != Some(1)
        || journal.get("artifact_kind").and_then(serde_json::Value::as_str)
            != Some("transcript_reconciliation_commit")
    {
        bail!("journal de réconciliation de version inconnue ; intervention manuelle requise");
    }
    let main_document = journal
        .get("main_document")
        .context("document principal absent du journal de réconciliation")?;
    let quarantine_document = journal
        .get("quarantine_document")
        .context("document de quarantaine absent du journal de réconciliation")?;
    let main_path = transcript_workspace_document_path(app, draft)?;
    verify_transcript_edit_document_source(main_document, draft, &main_path)?;
    verify_quarantine_journal_document(app, draft, quarantine_document)?;

    let quarantine_path = main_path
        .parent()
        .context("répertoire du document de travail absent")?
        .join("quarantine.json");
    let canonical_quarantine_path = canonical_transcript_quarantine_path(app, draft)?;
    write_json_atomically(&main_path, main_document)?;
    write_json_atomically(&quarantine_path, quarantine_document)?;
    write_json_atomically(&canonical_quarantine_path, quarantine_document)?;
    fs::remove_file(&journal_path).with_context(|| {
        format!("suppression du journal de réconciliation terminé {}", journal_path.readable())
    })?;
    Ok(())
}

fn canonical_transcript_quarantine_path(
    app: &NemoApp,
    draft: &nemo_app::TranscriptionEditDraft,
) -> Result<PathBuf> {
    let parent = Path::new(&draft.transcript_path)
        .parent()
        .context("chemin du transcript sans dossier parent")?;
    let relative = parent.join("transcript-quarantine.json");
    Ok(app.vault().resolve_relative(&relative)?)
}

fn ensure_transcript_quarantine_edit_document(
    app: &NemoApp,
    draft: &nemo_app::TranscriptionEditDraft,
) -> Result<PathBuf> {
    complete_pending_transcript_reconciliation(app, draft)?;
    let canonical_path = canonical_transcript_quarantine_path(app, draft)?;
    let canonical_bytes =
        read_bounded_transcript_edit_file(&canonical_path).with_context(|| {
            format!("aucun fichier de quarantaine exploitable : {}", canonical_path.readable())
        })?;
    let canonical: serde_json::Value = serde_json::from_slice(&canonical_bytes)
        .context("le fichier de quarantaine source doit être un JSON valide")?;
    if !matches!(canonical.get("schema_version").and_then(serde_json::Value::as_u64), Some(1 | 2))
        || canonical.get("artifact_kind").and_then(serde_json::Value::as_str)
            != Some("transcription_quarantine")
    {
        bail!("le fichier de quarantaine source possède un schéma non pris en charge");
    }

    let main_path = transcript_workspace_document_path(app, draft)?;
    let path = main_path
        .parent()
        .context("répertoire du document de travail absent")?
        .join("quarantine.json");
    match fs::symlink_metadata(&path) {
        Ok(metadata) => {
            if !metadata.is_file() || metadata.file_type().is_symlink() {
                bail!(
                    "le document de quarantaine éditable n'est pas un fichier régulier : {}",
                    path.readable()
                );
            }
            Ok(path)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            write_new_workspace_document(&path, &canonical_bytes)?;
            Ok(path)
        }
        Err(error) => Err(error).with_context(|| {
            format!("inspection du document de quarantaine éditable {}", path.readable())
        }),
    }
}

fn verify_quarantine_edit_document_source(
    app: &NemoApp,
    draft: &nemo_app::TranscriptionEditDraft,
    edited: &serde_json::Value,
) -> Result<()> {
    verify_quarantine_document_identity(app, draft, edited, false)
}

fn verify_quarantine_journal_document(
    app: &NemoApp,
    draft: &nemo_app::TranscriptionEditDraft,
    journal_document: &serde_json::Value,
) -> Result<()> {
    verify_quarantine_document_identity(app, draft, journal_document, true)
}

fn verify_quarantine_document_identity(
    app: &NemoApp,
    draft: &nemo_app::TranscriptionEditDraft,
    edited: &serde_json::Value,
    is_journal: bool,
) -> Result<()> {
    let canonical_path = canonical_transcript_quarantine_path(app, draft)?;
    let canonical_bytes = read_bounded_transcript_edit_file(&canonical_path)?;
    let canonical: serde_json::Value = serde_json::from_slice(&canonical_bytes)
        .context("le fichier de quarantaine source doit rester un JSON valide")?;
    let schema_version = canonical.get("schema_version").and_then(serde_json::Value::as_u64);
    if !matches!(schema_version, Some(1 | 2))
        || edited.get("schema_version").and_then(serde_json::Value::as_u64) != schema_version
        || edited.get("artifact_kind").and_then(serde_json::Value::as_str)
            != Some("transcription_quarantine")
        || edited.get("source_raw_output_sha256") != canonical.get("source_raw_output_sha256")
    {
        bail!("le document édité n'est pas lié à la quarantaine source de ce run");
    }

    // Les champs de provenance et de diagnostic sont en lecture seule.
    for field in
        ["source_raw_output_path", "source_raw_output_sha256", "audio_duration_ms", "global_issues"]
    {
        if edited.get(field) != canonical.get(field) {
            bail!("le champ de provenance/historique `{field}` ne peut pas être modifié");
        }
    }
    if !is_journal && edited.get("resolved_entries") != canonical.get("resolved_entries") {
        bail!("l'historique `resolved_entries` est en lecture seule");
    }

    let mut source_by_id = std::collections::BTreeMap::new();
    for collection_name in ["entries", "resolved_entries"] {
        if let Some(entries) = canonical.get(collection_name).and_then(serde_json::Value::as_array)
        {
            for entry in entries {
                let id = entry
                    .get("quarantine_id")
                    .and_then(serde_json::Value::as_str)
                    .context("identifiant absent d'une entrée canonique de quarantaine")?;
                if source_by_id.insert(id.to_owned(), entry).is_some() {
                    bail!("identifiant dupliqué dans la quarantaine canonique : {id}");
                }
            }
        }
    }

    let mut seen_ids = std::collections::BTreeSet::new();
    let mut verify_collection = |collection_name: &str| -> Result<()> {
        let entries =
            edited.get(collection_name).and_then(serde_json::Value::as_array).with_context(
                || format!("tableau `{collection_name}` absent du document de quarantaine"),
            )?;
        for edited_entry in entries {
            let id = edited_entry
                .get("quarantine_id")
                .and_then(serde_json::Value::as_str)
                .context("identifiant `quarantine_id` absent d'une entrée éditée")?;
            if !seen_ids.insert(id.to_owned()) {
                bail!("identifiant de quarantaine dupliqué : {id}");
            }
            let original = source_by_id
                .get(id)
                .with_context(|| format!("entrée de quarantaine inconnue : {id}"))?;
            verify_quarantine_entry_edit(schema_version, id, edited_entry, original)?;
        }
        Ok(())
    };

    verify_collection("entries")?;
    if is_journal {
        verify_collection("resolved_entries")?;
        drop(verify_collection);
        if seen_ids.len() != source_by_id.len() {
            bail!("le journal de réconciliation ne couvre pas toutes les entrées sources");
        }
    }
    Ok(())
}

/// Contrôle une entrée éditée : ses champs source sont en lecture seule et
/// sa décision appartient à la version du document. v1 : `discard` ou `null`
/// (qui réintègre). v2 : `reintegrate`, `discard` ou `null` (en attente de
/// décision).
fn verify_quarantine_entry_edit(
    schema_version: Option<u64>,
    id: &str,
    edited_entry: &serde_json::Value,
    original: &serde_json::Value,
) -> Result<()> {
    for field in
        ["quarantine_id", "source_segment_index", "repetition", "original", "issues", "proposal"]
    {
        if edited_entry.get(field) != original.get(field) {
            bail!("le champ source `{field}` de l'entrée `{id}` est en lecture seule");
        }
    }
    match (schema_version, edited_entry.get("decision")) {
        (_, None | Some(serde_json::Value::Null)) => Ok(()),
        (_, Some(serde_json::Value::String(decision))) if decision == "discard" => Ok(()),
        (Some(2), Some(serde_json::Value::String(decision))) if decision == "reintegrate" => Ok(()),
        (Some(2), _) => {
            bail!("la décision de l'entrée `{id}` doit être `reintegrate`, `discard` ou `null`")
        }
        _ => bail!("la décision de l'entrée `{id}` doit être `discard` ou `null`"),
    }
}

fn record_removed_quarantine_entries(
    app: &NemoApp,
    draft: &nemo_app::TranscriptionEditDraft,
    edited: &mut serde_json::Value,
) -> Result<()> {
    let canonical_path = canonical_transcript_quarantine_path(app, draft)?;
    let canonical_bytes = read_bounded_transcript_edit_file(&canonical_path)?;
    let canonical: serde_json::Value = serde_json::from_slice(&canonical_bytes)
        .context("lecture de la quarantaine originale pour identifier les blocs retirés")?;
    let original_entries = canonical
        .get("entries")
        .and_then(serde_json::Value::as_array)
        .context("tableau `entries` absent de la quarantaine originale")?;
    let edited_entries = edited
        .get_mut("entries")
        .and_then(serde_json::Value::as_array_mut)
        .context("tableau `entries` absent du document de quarantaine édité")?;
    let edited_ids = edited_entries
        .iter()
        .filter_map(|entry| entry.get("quarantine_id").and_then(serde_json::Value::as_str))
        .map(str::to_owned)
        .collect::<std::collections::BTreeSet<_>>();

    // Retirer un objet du tableau vaut décision explicite de ne pas le réintégrer.
    // Nemo le transforme en décision `discard` afin que l'action soit traçable.
    for original in original_entries {
        let Some(id) = original.get("quarantine_id").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if !edited_ids.contains(id) {
            let mut removed = original.clone();
            if let Some(object) = removed.as_object_mut() {
                object
                    .insert("decision".to_owned(), serde_json::Value::String("discard".to_owned()));
            }
            edited_entries.push(removed);
        }
    }
    Ok(())
}

fn ensure_transcript_edit_document(
    app: &NemoApp,
    draft: &nemo_app::TranscriptionEditDraft,
) -> Result<PathBuf> {
    complete_pending_transcript_reconciliation(app, draft)?;
    let path = transcript_workspace_document_path(app, draft)?;
    match fs::symlink_metadata(&path) {
        Ok(metadata) => {
            if !metadata.is_file() || metadata.file_type().is_symlink() {
                bail!(
                    "le document de travail existe mais n'est pas un fichier régulier : {}",
                    path.readable()
                );
            }
            Ok(path)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let document = transcript_edit_document_value(draft);
            let bytes = serde_json::to_vec_pretty(&document)
                .context("sérialisation du document de travail de transcription")?;
            write_new_workspace_document(&path, &bytes)?;
            Ok(path)
        }
        Err(error) => Err(error)
            .with_context(|| format!("inspection du document de travail {}", path.readable())),
    }
}

fn emit_transcript_document_path(
    json: bool,
    path: &Path,
    document_kind: &str,
    opened: bool,
) -> Result<()> {
    let result = serde_json::json!({
        "status": "editing",
        "document_kind": document_kind,
        "path": path.readable(),
        "opened": opened,
        "validated": false,
    });
    if json {
        emit(true, &result)
    } else {
        let mut model = PresentationModel::with_title("Document de transcription prêt à éditer")
            .with_badge(PresentationBadge::warning("Validation en attente"));
        let mut details = KeyValueGroup::new();
        details.add("Type", document_kind).add("Chemin complet", path.readable());
        model.add_key_values(details);
        model.add_paragraph(if opened {
            "L'éditeur est terminé ou a été lancé. Le document reste un brouillon ; aucun enregistrement ni fermeture ne vaut validation."
        } else {
            "Ouvre ce chemin dans l'éditeur de ton choix. Enregistrer le fichier ne le valide pas."
        });
        model.add_paragraph("Après tes modifications, utilise `nemo transcript validate` ou `nemo transcript reconcile` selon le document.");
        emit_presentation(false, &model)
    }
}

/// Valide la transcription d'une ressource (ou d'un couple job/run) : relit le
/// document de travail et crée une révision approuvée immuable.
fn validate_transcript(
    app: &NemoApp,
    cli: &DispatchOptions,
    reference: &str,
    legacy_run_reference: Option<&String>,
    document: Option<&std::path::Path>,
) -> Result<()> {
    let (revision, path, pending) =
        create_validated_revision(app, cli, reference, legacy_run_reference, document)?;
    if cli.json {
        return emit(true, &validation_json(&revision, &path, &pending));
    }
    emit_presentation(false, &validation_model(&revision, &path, &pending))
}

/// Crée la révision approuvée et rend avec elle le document relu et les
/// segments retirés laissés hors de la révision.
fn create_validated_revision(
    app: &NemoApp,
    cli: &DispatchOptions,
    reference: &str,
    legacy_run_reference: Option<&String>,
    document: Option<&std::path::Path>,
) -> Result<(TranscriptionRevisionOutcome, PathBuf, PendingTranscriptionRemovals)> {
    let (job_reference, run_reference) =
        resolve_transcript_references(app, reference, legacy_run_reference.map(String::as_str))?;
    let draft = app
        .load_transcription_edit_draft_use_case(&LoadTranscriptionEditDraftInput {
            job_reference,
            run_reference,
        })?
        .data;
    let default_path = ensure_transcript_edit_document(app, &draft)?;
    let path = document.map_or(default_path, std::path::Path::to_path_buf);
    let edits = read_transcript_edit_document(&path, &draft)?;
    // Des segments retirés automatiquement attendent une décision : la
    // révision les laisserait de côté. En terminal, demander ; sinon, --yes.
    let pending = app.pending_transcription_removals(&draft)?;
    confirm_pending_removals(cli, reference, &pending)?;
    let revision = app
        .save_transcription_revision_use_case(&SaveTranscriptionRevisionInput {
            draft,
            edits,
            leave_pending_removals_out: pending.total > 0,
        })?
        .data;
    Ok((revision, path, pending))
}

/// Refuse (ou demande confirmation) quand des segments retirés attendent
/// encore une décision : la révision approuvée les laisserait de côté.
fn confirm_pending_removals(
    cli: &DispatchOptions,
    reference: &str,
    pending: &PendingTranscriptionRemovals,
) -> Result<()> {
    if pending.total == 0 {
        return Ok(());
    }
    let situation = format!(
        "{} segment(s) retiré(s) automatiquement attendent ta décision ({}) et ne figureront pas dans la révision approuvée. Décide-les avec `{}` puis `{}`",
        pending.total,
        pending.summary(),
        crate::cli::hints::transcript_quarantine_edit(reference),
        crate::cli::hints::transcript_reconcile(reference),
    );
    batch::confirm(
        cli,
        &format!("{situation}. Valider maintenant sans eux ?"),
        &format!("{situation}, ou valide sans eux avec --yes."),
        "Validation annulée : la révision n'a pas été créée.",
    )
}

fn validation_json(
    revision: &TranscriptionRevisionOutcome,
    path: &std::path::Path,
    pending: &PendingTranscriptionRemovals,
) -> serde_json::Value {
    serde_json::json!({
        "status": "validated",
        "revision": revision,
        "document": path.readable(),
        "pending_removals": pending,
    })
}

fn validation_model(
    revision: &TranscriptionRevisionOutcome,
    path: &std::path::Path,
    pending: &PendingTranscriptionRemovals,
) -> PresentationModel {
    let mut model = PresentationModel::with_title("Transcription validée")
        .with_badge(PresentationBadge::success("Révision approuvée"));
    let mut details = KeyValueGroup::new();
    details
        .add("Révision", revision.revision_id.clone())
        .add("Segments", revision.segment_count.to_string())
        .add("Document", path.readable());
    if pending.total > 0 {
        details.add(
            "Laissés hors de la révision",
            format!("{} en attente de décision ({})", pending.total, pending.summary()),
        );
    }
    model.add_key_values(details);
    model.add_paragraph(
        "Le document de travail est conservé. La validation a créé une nouvelle révision immuable.",
    );
    model
}

#[cfg(test)]
mod tests {
    use super::{
        DispatchOptions, PendingTranscriptionRemovals, TranscriptionRevisionOutcome,
        confirm_pending_removals, create_validated_revision, validation_json, validation_model,
        verify_quarantine_entry_edit,
    };

    fn pending(total: usize) -> PendingTranscriptionRemovals {
        let by_detector = if total == 0 {
            std::collections::BTreeMap::new()
        } else {
            std::collections::BTreeMap::from([("unexpected_script".to_owned(), total)])
        };
        PendingTranscriptionRemovals { total, by_detector }
    }

    fn revision() -> TranscriptionRevisionOutcome {
        TranscriptionRevisionOutcome {
            revision_id: "rev-1".to_owned(),
            parent_revision_id: None,
            run_id: "run-1".to_owned(),
            revision_path: "revisions/rev-1.json".to_owned(),
            revision_sha256: "0".repeat(64),
            revision_size_bytes: 10,
            segment_count: 1,
            review_state: "approved".to_owned(),
        }
    }

    #[test]
    fn validation_with_pending_removals_needs_yes_and_names_the_decision_commands()
    -> Result<(), Box<dyn std::error::Error>> {
        let cli = |yes| DispatchOptions { json: true, no_interactive: true, yes };
        let error = confirm_pending_removals(&cli(false), "01a2c816", &pending(1))
            .err()
            .ok_or("refus attendu sans --yes")?
            .to_string();
        assert!(error.contains("1 segment(s) retiré(s) automatiquement"), "{error}");
        assert!(error.contains("écriture inattendue : 1"), "{error}");
        assert!(error.contains("`nemo transcript edit 01a2c816 --quarantine`"), "{error}");
        assert!(error.contains("`nemo transcript reconcile 01a2c816`"), "{error}");
        assert!(error.contains("--yes"), "{error}");
        assert!(confirm_pending_removals(&cli(true), "01a2c816", &pending(1)).is_ok());
        // Rien n'attend : aucune confirmation n'est demandée.
        assert!(confirm_pending_removals(&cli(false), "01a2c816", &pending(0)).is_ok());
        Ok(())
    }

    #[test]
    fn the_validation_report_says_what_was_left_out() {
        let path = std::path::Path::new("/vault/draft.json");
        let json = validation_json(&revision(), path, &pending(2));
        assert_eq!(json["status"], "validated");
        assert_eq!(json["pending_removals"]["total"], 2, "{json}");
        assert_eq!(json["pending_removals"]["by_detector"]["unexpected_script"], 2, "{json}");
        let json = validation_json(&revision(), path, &pending(0));
        assert_eq!(json["pending_removals"]["total"], 0, "{json}");

        let rendered = |pending: &PendingTranscriptionRemovals| {
            format!("{:?}", validation_model(&revision(), path, pending))
        };
        assert!(rendered(&pending(2)).contains("Laissés hors de la révision"));
        assert!(!rendered(&pending(0)).contains("Laissés hors de la révision"));
    }

    #[test]
    fn a_quarantine_edit_keeps_its_sources_and_the_decisions_of_its_version() {
        let original = serde_json::json!({
            "quarantine_id": "source-segment-2",
            "source_segment_index": 2,
            "original": {"text": " Доверяй, но проверяй."},
            "issues": [{"code": "unexpected_script"}],
            "proposal": {"action": "discard", "detector": "unexpected_script"},
            "decision": null,
        });
        let with = |decision: serde_json::Value| {
            let mut edited = original.clone();
            edited["decision"] = decision;
            edited
        };
        let check = |version, edited: &serde_json::Value| {
            verify_quarantine_entry_edit(Some(version), "source-segment-2", edited, &original)
        };
        for decision in [serde_json::json!("reintegrate"), serde_json::json!("discard")] {
            assert!(check(2, &with(decision)).is_ok());
        }
        assert!(check(2, &with(serde_json::Value::Null)).is_ok());
        assert!(check(2, &with(serde_json::json!("keep"))).is_err());
        // En v1, seul `discard` ou `null` existe.
        assert!(check(1, &with(serde_json::json!("reintegrate"))).is_err());
        // La proposition du détecteur est en lecture seule.
        let mut edited = with(serde_json::json!("discard"));
        edited["proposal"] = serde_json::json!({"action": "reintegrate"});
        let error = check(2, &edited).err().map(|error| error.to_string()).unwrap_or_default();
        assert!(error.contains("`proposal`"), "{error}");
    }

    /// Câblage de bout en bout dans le processus : un segment retiré
    /// automatiquement attend une décision, la validation le refuse sans
    /// `--yes`, nomme les deux commandes de décision, ne crée aucune révision,
    /// puis avec `--yes` crée la révision et rapporte le segment laissé hors.
    #[test]
    fn validating_with_a_quarantined_removal_is_refused_then_confirmed()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let raw = serde_json::json!({"result": {"language": "fr"}, "transcription": [
            {"offsets": {"from": 0, "to": 3000},
             "text": " Le professeur cite un proverbe russe pour illustrer la réplication."},
            {"offsets": {"from": 3000, "to": 5000}, "text": " Доверяй, но проверяй."}
        ]});
        let fixture = nemo_app::test_support::transcribe_raw_json(dir.path(), raw)?;
        let app = &fixture.app;
        let reference = fixture.material_reference.as_str();
        let latest_revision = || -> Result<Option<String>, Box<dyn std::error::Error>> {
            Ok(app
                .load_transcription_edit_draft(&fixture.job_reference, &fixture.run_reference)?
                .parent_revision_id)
        };

        let refusing = DispatchOptions { json: true, no_interactive: true, yes: false };
        let error = create_validated_revision(app, &refusing, reference, None, None)
            .err()
            .ok_or("validation acceptée malgré une décision en attente")?
            .to_string();
        assert!(error.contains("transcript edit"), "{error}");
        assert!(error.contains("transcript reconcile"), "{error}");
        // Le refus nomme les segments en attente et les commandes exactes à lancer.
        assert!(error.contains("1 segment(s) retiré(s) automatiquement"), "{error}");
        assert!(error.contains(&format!("`nemo transcript edit {reference} --quarantine`")));
        assert!(error.contains(&format!("`nemo transcript reconcile {reference}`")), "{error}");
        assert!(error.contains("--yes"), "{error}");
        assert_eq!(latest_revision()?, None, "aucune révision ne devait exister");

        let confirming = DispatchOptions { yes: true, ..refusing };
        let (revision, path, pending) =
            create_validated_revision(app, &confirming, reference, None, None)?;
        assert_eq!(pending.total, 1);
        assert_eq!(revision.segment_count, 1);
        assert_eq!(latest_revision()?, Some(revision.revision_id.clone()));
        let json = validation_json(&revision, &path, &pending);
        assert_eq!(json["pending_removals"]["total"], 1, "{json}");
        assert_eq!(json["status"], "validated", "{json}");
        assert_eq!(json["revision"]["revision_id"], revision.revision_id, "{json}");
        // Rapport en texte : la révision validée et ce qui reste hors d'elle.
        let rendered = format!("{:?}", validation_model(&revision, &path, &pending));
        assert!(rendered.contains("Transcription validée"), "{rendered}");
        assert!(rendered.contains(&revision.revision_id), "{rendered}");
        assert!(rendered.contains("Laissés hors de la révision"), "{rendered}");
        Ok(())
    }
}
