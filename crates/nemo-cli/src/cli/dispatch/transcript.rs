//! Dispatch des commandes transcript de Nemo.
use super::*;

pub(super) fn dispatch(
    app: &NemoApp,
    cli: &DispatchOptions,
    command: Command,
) -> Result<Option<Command>> {
    match command {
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
            {
                if cli.no_interactive || !io::stdin().is_terminal() {
                    bail!(
                        "la correction par éditeur nécessite un terminal interactif ; retire --no-interactive"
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
                let editor_command = if let Some(editor_path) = args.editor {
                    Some((editor_path.to_string_lossy().into_owned(), Vec::<String>::new()))
                } else {
                    std::env::var("VISUAL").or_else(|_| std::env::var("EDITOR")).ok().map(
                        |configured| {
                            let mut words = configured.split_whitespace();
                            let program = words.next().unwrap_or_default().to_owned();
                            let arguments = words.map(str::to_owned).collect::<Vec<_>>();
                            (program, arguments)
                        },
                    )
                }
                .filter(|(program, _)| !program.is_empty())
                .context("éditeur absent ; passe --editor PATH ou définis VISUAL/EDITOR")?;
                let nonce = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .context("horloge système invalide")?
                    .as_nanos();
                let temp_path = std::env::temp_dir()
                    .join(format!("nemo-transcript-edit-{}-{nonce}.json", std::process::id(),));
                let edit_result = (|| -> Result<_> {
                    let mut open_options = OpenOptions::new();
                    open_options.write(true).create_new(true);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::OpenOptionsExt;
                        open_options.mode(0o600);
                    }
                    let mut file = open_options.open(&temp_path).with_context(|| {
                        format!("création du fichier temporaire {}", temp_path.display())
                    })?;
                    serde_json::to_writer_pretty(&mut file, &draft.segments)?;
                    file.write_all(b"\n")?;
                    file.sync_all()?;
                    drop(file);
                    let status = std::process::Command::new(&editor_command.0)
                        .args(&editor_command.1)
                        .arg(&temp_path)
                        .status()
                        .with_context(|| format!("lancement de l'éditeur {}", editor_command.0))?;
                    if !status.success() {
                        bail!("l'éditeur s'est terminé avec le statut {status}");
                    }
                    let edited: Vec<nemo_app::TranscriptionSegmentEdit> =
                        serde_json::from_slice(&fs::read(&temp_path)?)
                            .context("le fichier édité doit rester un tableau JSON de segments")?;
                    Ok(app
                        .save_transcription_revision_use_case(&SaveTranscriptionRevisionInput {
                            draft: draft.clone(),
                            edits: edited,
                        })?
                        .data)
                })();
                let _remove_temp_file = fs::remove_file(&temp_path);
                emit(cli.json, &edit_result?)?;
            };
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}
