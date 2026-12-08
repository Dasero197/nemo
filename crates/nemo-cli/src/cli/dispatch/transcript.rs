//! Dispatch des commandes transcript de Nemo.

use std::io::Read;

use super::*;

const MAX_TRANSCRIPT_EDIT_DOCUMENT_BYTES: u64 = 64 * 1024 * 1024;

fn read_bounded_transcript_edit_file(path: &Path) -> Result<Vec<u8>> {
    read_bounded_transcript_edit_file_with_limit(path, MAX_TRANSCRIPT_EDIT_DOCUMENT_BYTES)
}

/// Lit un document d'édition en imposant une limite explicite.
///
/// Le paramètre `max_bytes` permet de tester les bornes sans créer de fichiers de 64 Mio.
/// Le contrôle de taille est effectué avant et pendant la lecture afin de résister à une
/// croissance concurrente du fichier pendant que l'éditeur le modifie.
fn read_bounded_transcript_edit_file_with_limit(path: &Path, max_bytes: u64) -> Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("inspection du document édité {}", path.display()))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        bail!("le document édité doit être un fichier régulier : {}", path.display());
    }
    if metadata.len() > max_bytes {
        bail!("le document édité dépasse la limite autorisée de {max_bytes} octets");
    }

    let file = OpenOptions::new()
        .read(true)
        .open(path)
        .with_context(|| format!("lecture du document édité {}", path.display()))?;
    let opened_metadata = file
        .metadata()
        .with_context(|| format!("inspection du document ouvert {}", path.display()))?;
    if !opened_metadata.is_file() || opened_metadata.len() > max_bytes {
        bail!("le document édité n'est plus un fichier régulier de taille autorisée");
    }

    let metadata_handle =
        file.try_clone().context("duplication du descripteur du document édité")?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .with_context(|| format!("lecture du document édité {}", path.display()))?;
    let actual_size =
        u64::try_from(bytes.len()).context("taille du document édité non représentable")?;
    let metadata_after_read =
        metadata_handle.metadata().context("réinspection du document édité")?;
    let path_metadata_after_read = fs::symlink_metadata(path)
        .with_context(|| format!("réinspection du chemin édité {}", path.display()))?;
    if actual_size > max_bytes
        || metadata_after_read.len() != actual_size
        || !path_metadata_after_read.is_file()
        || path_metadata_after_read.file_type().is_symlink()
        || path_metadata_after_read.len() != actual_size
    {
        bail!("le document édité a changé ou dépasse la limite autorisée de {max_bytes} octets");
    }
    Ok(bytes)
}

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
                // `OsString` peut contenir des octets non UTF-8 sur Unix ; convertir
                // uniquement pour le message d'erreur, sans altérer l'argument passé au processus.
                let program_display = program.to_string_lossy();
                let status = std::process::Command::new(&program)
                    .args(&arguments)
                    .arg(&path)
                    .status()
                    .with_context(|| format!("lancement de l'éditeur {program_display}"))?;
                if !status.success() {
                    bail!("l'éditeur {program_display} s'est terminé avec le statut {status}");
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
            let default_path = ensure_transcript_edit_document(app, &draft)?;
            let path = args.document.as_deref().unwrap_or(default_path.as_path());
            let edits = read_transcript_edit_document(path, &draft)?;
            let revision = app
                .save_transcription_revision_use_case(&SaveTranscriptionRevisionInput {
                    draft,
                    edits,
                })?
                .data;
            let result = serde_json::json!({
                "status": "validated",
                "revision": &revision,
                "document": path.display().to_string(),
            });
            if !cli.json {
                let mut model = PresentationModel::with_title("Transcription validée")
                    .with_badge(PresentationBadge::success("Révision approuvée"));
                let mut details = KeyValueGroup::new();
                details
                    .add("Révision", revision.revision_id.clone())
                    .add("Segments", revision.segment_count.to_string())
                    .add("Document", path.display().to_string());
                model.add_key_values(details);
                model.add_paragraph("Le document de travail est conservé. La validation a créé une nouvelle révision immuable.");
                emit_presentation(false, &model)?;
            } else {
                emit(true, &result)?;
            }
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
            verify_transcript_edit_document_source(&main_document, &draft)?;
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
            let result = serde_json::json!({
                "status": "reconciled_pending_validation",
                "imported_segments": outcome.imported_count,
                "discarded_segments": outcome.discarded_count,
                "remaining_quarantine_segments": outcome.remaining_count,
                "automatic_repairs": &outcome.automatic_repairs,
                "main_document": main_path.display().to_string(),
                "quarantine_document": quarantine_path.display().to_string(),
                "validated": false,
            });
            if !cli.json {
                let mut model = PresentationModel::with_title("Quarantaine réconciliée")
                    .with_badge(PresentationBadge::warning("Validation principale en attente"));
                let mut details = KeyValueGroup::new();
                details
                    .add("Segments réintégrés", outcome.imported_count.to_string())
                    .add("Segments supprimés", outcome.discarded_count.to_string())
                    .add("Encore en quarantaine", outcome.remaining_count.to_string())
                    .add("Corrections automatiques", outcome.automatic_repairs.len().to_string())
                    .add("Document principal", main_path.display().to_string())
                    .add("Quarantaine", quarantine_path.display().to_string());
                model.add_key_values(details);
                model.add_paragraph("Les segments valides ont été réintégrés. La transcription n'est pas encore approuvée : vérifie le document puis lance `nemo transcript validate`.");
                emit_presentation(false, &model)?;
            } else {
                emit(true, &result)?;
            }
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}

const TRANSCRIPT_WORKSPACE_ROOT: &str = ".nemo/transcript-workspaces";
const TRANSCRIPT_RECONCILIATION_JOURNAL: &str = "reconciliation-pending.json";
const MAX_TRANSCRIPT_RECONCILIATION_JOURNAL_BYTES: u64 = 130 * 1024 * 1024;

fn transcript_workspace_document_path(
    app: &NemoApp,
    draft: &nemo_app::TranscriptionEditDraft,
) -> Result<PathBuf> {
    let run_key = draft
        .run_id
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || *character == '-')
        .take(64)
        .collect::<String>();
    if run_key.is_empty() {
        bail!("identifiant de run invalide pour le document de travail");
    }
    let revision_key = draft
        .parent_revision_id
        .as_deref()
        .unwrap_or(&draft.transcript_sha256)
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || *character == '-')
        .take(32)
        .collect::<String>();
    if revision_key.is_empty() {
        bail!("empreinte/révision invalide pour le document de travail");
    }
    let directory = Path::new(TRANSCRIPT_WORKSPACE_ROOT).join(run_key);
    let absolute_directory = app.vault().ensure_directory(&directory)?;
    Ok(absolute_directory.join(format!("draft-{revision_key}.json")))
}

fn transcript_reconciliation_journal_path(
    app: &NemoApp,
    draft: &nemo_app::TranscriptionEditDraft,
) -> Result<PathBuf> {
    let main_path = transcript_workspace_document_path(app, draft)?;
    Ok(main_path
        .parent()
        .context("répertoire du document de travail absent")?
        .join(TRANSCRIPT_RECONCILIATION_JOURNAL))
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
    verify_transcript_edit_document_source(main_document, draft)?;
    verify_quarantine_journal_document(app, draft, quarantine_document)?;

    let main_path = transcript_workspace_document_path(app, draft)?;
    let quarantine_path = main_path
        .parent()
        .context("répertoire du document de travail absent")?
        .join("quarantine.json");
    let canonical_quarantine_path = canonical_transcript_quarantine_path(app, draft)?;
    write_json_atomically(&main_path, main_document)?;
    write_json_atomically(&quarantine_path, quarantine_document)?;
    write_json_atomically(&canonical_quarantine_path, quarantine_document)?;
    fs::remove_file(&journal_path).with_context(|| {
        format!("suppression du journal de réconciliation terminé {}", journal_path.display())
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
            format!("aucun fichier de quarantaine exploitable : {}", canonical_path.display())
        })?;
    let canonical: serde_json::Value = serde_json::from_slice(&canonical_bytes)
        .context("le fichier de quarantaine source doit être un JSON valide")?;
    if canonical.get("schema_version").and_then(serde_json::Value::as_u64) != Some(1)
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
                    path.display()
                );
            }
            Ok(path)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            write_new_export(&path, &canonical_bytes)?;
            Ok(path)
        }
        Err(error) => Err(error).with_context(|| {
            format!("inspection du document de quarantaine éditable {}", path.display())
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
    if edited.get("schema_version").and_then(serde_json::Value::as_u64) != Some(1)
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
            for field in ["quarantine_id", "source_segment_index", "original", "issues"] {
                if edited_entry.get(field) != original.get(field) {
                    bail!("le champ source `{field}` de l'entrée `{id}` est en lecture seule");
                }
            }
            match edited_entry.get("decision") {
                None | Some(serde_json::Value::Null) => {}
                Some(serde_json::Value::String(decision)) if decision == "discard" => {}
                _ => bail!("la décision de l'entrée `{id}` doit être `discard` ou `null`"),
            }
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

fn transcript_edit_document_value(draft: &nemo_app::TranscriptionEditDraft) -> serde_json::Value {
    serde_json::json!({
        "document_schema_version": 1,
        "instructions": concat!(
            "Document de travail Nemo. Modifie uniquement les champs du tableau segments. ",
            "Tu peux ajouter, supprimer, fusionner, diviser ou réordonner les blocs. ",
            "Les horodatages sont en millisecondes. La fin doit être supérieure au début ",
            "et ne pas dépasser audio_duration_ms. Les champs source et diagnostics ",
            "servent à la provenance et ne doivent pas être modifiés. ",
            "Enregistrer ou fermer ce fichier ne valide rien. Utilise ensuite ",
            "nemo transcript validate pour demander une validation explicite."
        ),
        "source": {
            "job_reference": draft.job_reference,
            "run_reference": draft.run_reference,
            "run_id": draft.run_id,
            "material_id": draft.material_id,
            "transcript_path": draft.transcript_path,
            "transcript_sha256": draft.transcript_sha256,
            "parent_revision_id": draft.parent_revision_id,
        },
        "detected_language": draft.detected_language,
        "audio_duration_ms": draft.audio_duration_ms,
        "diagnostics": draft.diagnostics,
        "segments": draft.segments,
    })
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
                    path.display()
                );
            }
            Ok(path)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let document = transcript_edit_document_value(draft);
            let bytes = serde_json::to_vec_pretty(&document)
                .context("sérialisation du document de travail de transcription")?;
            write_new_export(&path, &bytes)?;
            Ok(path)
        }
        Err(error) => Err(error)
            .with_context(|| format!("inspection du document de travail {}", path.display())),
    }
}

fn verify_transcript_edit_document_source(
    document: &serde_json::Value,
    draft: &nemo_app::TranscriptionEditDraft,
) -> Result<()> {
    if document.get("document_schema_version").and_then(serde_json::Value::as_u64) != Some(1) {
        bail!("version du document de travail absente ou non prise en charge");
    }
    let source = document
        .get("source")
        .and_then(serde_json::Value::as_object)
        .context("métadonnées de provenance `source` absentes du document")?;
    let string_matches = |field: &str, expected: &str| {
        source.get(field).and_then(serde_json::Value::as_str) == Some(expected)
    };
    if !string_matches("job_reference", &draft.job_reference)
        || !string_matches("run_reference", &draft.run_reference)
        || !string_matches("run_id", &draft.run_id)
        || !string_matches("material_id", &draft.material_id)
        || !string_matches("transcript_path", &draft.transcript_path)
        || !string_matches("transcript_sha256", &draft.transcript_sha256)
        || source.get("parent_revision_id").and_then(serde_json::Value::as_str)
            != draft.parent_revision_id.as_deref()
    {
        bail!(
            "le document de travail est obsolète ou provient d'un autre run ; crée un nouveau document avec `nemo transcript path`"
        );
    }
    Ok(())
}

fn read_transcript_edit_document(
    path: &Path,
    draft: &nemo_app::TranscriptionEditDraft,
) -> Result<Vec<nemo_app::TranscriptionSegmentEdit>> {
    let bytes = read_bounded_transcript_edit_file(path)?;
    let document: serde_json::Value = serde_json::from_slice(&bytes)
        .context("le document de travail doit être un JSON valide")?;
    verify_transcript_edit_document_source(&document, draft)?;
    serde_json::from_value(
        document
            .get("segments")
            .cloned()
            .context("le document édité doit contenir un tableau `segments`")?,
    )
    .context("le tableau `segments` contient des champs ou des valeurs invalides")
}

fn parse_editor_command(specification: &str) -> Result<Vec<String>> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut started = false;
    for character in specification.chars() {
        if escaped {
            // Dans une variable d'environnement Windows, `C:\Program Files` doit
            // conserver ses antislashs. Seuls `\\` et `\"` sont des échappements
            // dans une chaîne entre guillemets doubles.
            if character != '\\' && character != '"' {
                current.push('\\');
            }
            current.push(character);
            escaped = false;
            started = true;
            continue;
        }
        match character {
            '\\' if quote == Some('"') => {
                escaped = true;
                started = true;
            }
            '\'' | '"' if quote.is_none() => {
                quote = Some(character);
                started = true;
            }
            '\'' | '"' if quote == Some(character) => quote = None,
            character if character.is_whitespace() && quote.is_none() => {
                if started {
                    parts.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            _ => {
                current.push(character);
                started = true;
            }
        }
    }
    if escaped || quote.is_some() {
        bail!("spécification d'éditeur incomplète : guillemet ou échappement non fermé");
    }
    if started {
        parts.push(current);
    }
    if parts.is_empty() || parts[0].trim().is_empty() {
        bail!("spécification d'éditeur vide");
    }
    Ok(parts)
}

fn resolve_transcript_editor(
    explicit_program: Option<PathBuf>,
    explicit_arguments: Vec<String>,
) -> Result<Option<(OsString, Vec<OsString>)>> {
    if let Some(program) = explicit_program {
        return Ok(Some((
            program.into_os_string(),
            explicit_arguments.into_iter().map(OsString::from).collect(),
        )));
    }
    let configured = std::env::var("NEMO_EDITOR")
        .or_else(|_| std::env::var("VISUAL"))
        .or_else(|_| std::env::var("EDITOR"));
    match configured {
        Ok(specification) => {
            let mut parts = parse_editor_command(&specification)?;
            let program = OsString::from(parts.remove(0));
            parts.extend(explicit_arguments);
            Ok(Some((program, parts.into_iter().map(OsString::from).collect())))
        }
        Err(_) if explicit_arguments.is_empty() => Ok(None),
        Err(_) => bail!("--editor-arg nécessite également --editor"),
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
        "path": path.display().to_string(),
        "opened": opened,
        "validated": false,
    });
    if json {
        emit(true, &result)
    } else {
        let mut model = PresentationModel::with_title("Document de transcription prêt à éditer")
            .with_badge(PresentationBadge::warning("Validation en attente"));
        let mut details = KeyValueGroup::new();
        details.add("Type", document_kind).add("Chemin complet", path.display().to_string());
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

fn ensure_json_document_size(value: &serde_json::Value, max_bytes: u64) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(value).context("mesure du document JSON")?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max_bytes {
        bail!("le document JSON dépasse la limite de {max_bytes} octets");
    }
    Ok(())
}

fn write_json_atomically(path: &Path, value: &serde_json::Value) -> Result<()> {
    write_json_atomically_with_limit(path, value, MAX_TRANSCRIPT_EDIT_DOCUMENT_BYTES)
}

fn write_json_atomically_with_limit(
    path: &Path,
    value: &serde_json::Value,
    max_bytes: u64,
) -> Result<()> {
    ensure_json_document_size(value, max_bytes)?;
    let parent = path.parent().context("document JSON sans dossier parent")?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)
        .with_context(|| format!("création d'un fichier temporaire dans {}", parent.display()))?;
    serde_json::to_writer_pretty(temporary.as_file_mut(), value)?;
    temporary.as_file_mut().write_all(b"\n")?;
    temporary.as_file().sync_all()?;
    temporary
        .persist(path)
        .map_err(|error| error.error)
        .with_context(|| format!("remplacement atomique du document {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{
        parse_editor_command, read_bounded_transcript_edit_file,
        read_bounded_transcript_edit_file_with_limit,
    };

    #[test]
    fn reads_a_regular_editor_document_within_the_limit() -> Result<(), Box<dyn std::error::Error>>
    {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("edited.json");
        fs::write(&path, br#"{"segments":[]}"#)?;
        assert_eq!(read_bounded_transcript_edit_file(&path)?, br#"{"segments":[]}"#);
        Ok(())
    }

    #[test]
    fn accepts_a_document_exactly_at_the_configured_limit() -> Result<(), Box<dyn std::error::Error>>
    {
        let directory = tempfile::tempdir()?;
        let file = directory.path().join("edited.json");
        fs::write(&file, b"12345")?;
        assert_eq!(read_bounded_transcript_edit_file_with_limit(&file, 5)?, b"12345");
        Ok(())
    }

    #[test]
    fn rejects_oversized_and_non_regular_editor_documents() -> Result<(), Box<dyn std::error::Error>>
    {
        let directory = tempfile::tempdir()?;
        let file = directory.path().join("edited.json");
        // Six bytes exceed the deliberately small five-byte test limit. This verifies the
        // actual over-limit branch without allocating a 64 MiB fixture for the production cap.
        fs::write(&file, b"123456")?;
        assert!(read_bounded_transcript_edit_file_with_limit(&file, 5).is_err());
        assert!(read_bounded_transcript_edit_file_with_limit(directory.path(), 5).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symbolic_links_returned_by_the_editor() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir()?;
        let target = directory.path().join("target.json");
        let link = directory.path().join("edited.json");
        fs::write(&target, br#"{"segments":[]}"#)?;
        symlink(&target, &link)?;
        assert!(read_bounded_transcript_edit_file(&link).is_err());
        Ok(())
    }
    #[test]
    fn parses_editor_commands_with_quoted_paths_and_wait_arguments()
    -> Result<(), Box<dyn std::error::Error>> {
        let parsed =
            parse_editor_command(r#""C:\Program Files\Microsoft VS Code\Code.exe" --wait"#)?;
        assert_eq!(parsed[0], r#"C:\Program Files\Microsoft VS Code\Code.exe"#);
        assert_eq!(parsed[1], "--wait");
        Ok(())
    }

    #[test]
    fn parses_simple_editor_commands_without_a_shell() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            parse_editor_command("zed --wait")?,
            vec!["zed".to_owned(), "--wait".to_owned()]
        );
        assert_eq!(parse_editor_command("nano")?, vec!["nano".to_owned()]);
        Ok(())
    }
}
