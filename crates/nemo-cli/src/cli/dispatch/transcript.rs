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
                    let editor_document = serde_json::json!({
                        "instructions": concat!(
                            "Modifie les segments : corrige texte, horodatages, intervenants ",
                            "et confiance ; ",
                            "ajoute, supprime, fusionne, divise ou réordonne les blocs. ",
                            "Supprime un bloc en l'omettant ou en vidant son texte. ",
                            "Pour récupérer un segment mis en quarantaine, copie son texte ",
                            "depuis diagnostics vers segments avec des horodatages vérifiés. ",
                            "Les débuts doivent rester chronologiques, les intervalles ",
                            "positifs et les fins dans audio_duration_ms si renseigné. ",
                            "Les diagnostics sont informatifs et en lecture seule."
                        ),
                        "audio_duration_ms": draft.audio_duration_ms,
                        "segments": &draft.segments,
                        "diagnostics": &draft.diagnostics,
                    });
                    serde_json::to_writer_pretty(&mut file, &editor_document)?;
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
                    let edited_bytes = read_bounded_transcript_edit_file(&temp_path)?;
                    let edited_value: serde_json::Value = serde_json::from_slice(&edited_bytes)
                        .context("le fichier édité doit être un JSON valide")?;
                    let edited_segments: Vec<nemo_app::TranscriptionSegmentEdit> =
                        match &edited_value {
                            serde_json::Value::Array(_) => serde_json::from_value(edited_value),
                            serde_json::Value::Object(_) => serde_json::from_value(
                                edited_value.get("segments").cloned().ok_or_else(|| {
                                    anyhow::anyhow!(
                                        "le document édité doit contenir un tableau `segments`"
                                    )
                                })?,
                            ),
                            _ => bail!(concat!(
                                "le fichier édité doit contenir un tableau de segments ou un ",
                                "objet avec `segments`"
                            )),
                        }
                        .context("le champ `segments` doit contenir des segments valides")?;
                    Ok(app
                        .save_transcription_revision_use_case(&SaveTranscriptionRevisionInput {
                            draft: draft.clone(),
                            edits: edited_segments,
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

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{read_bounded_transcript_edit_file, read_bounded_transcript_edit_file_with_limit};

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
}
