use super::*;

pub(crate) fn print_recovery_report(report: &nemo_app::AudioCaptureRecoveryReport) {
    if report.candidates.is_empty() {
        println!("{}", pretty::status_label("Aucune capture récupérable détectée."));
    }
    for candidate in &report.candidates {
        println!();
        print!("{}", pretty::heading(&format!("Capture {}", candidate.capture_id)));
        print!(
            "{}",
            pretty::label_value(
                "Manifeste / artefact",
                &format!("{} · {}", candidate.manifest_state, candidate.artifact_kind),
            )
        );
        print!(
            "{}",
            pretty::label_value(
                "Séance",
                &format!("{} · {}", candidate.session_title, candidate.session_id),
            )
        );
        print!(
            "{}",
            pretty::label_value(
                "Démarrée / périphérique",
                &format!("{} · {}", candidate.started_at, candidate.device_name),
            )
        );
        print!(
            "{}",
            pretty::label_value(
                "Audio récupérable",
                &format!(
                    "{} Hz · {} canal(aux) · {} frames · {} ms",
                    candidate.sample_rate_hz,
                    candidate.channels,
                    candidate.frames_recoverable,
                    candidate.duration_ms
                ),
            )
        );
        print!(
            "{}",
            pretty::label_value(
                "Taille / job",
                &format!(
                    "{} octets · {} ({})",
                    candidate.size_bytes,
                    candidate.job_reference,
                    candidate.job_state.as_deref().unwrap_or("introuvable")
                ),
            )
        );
        print!(
            "{}",
            pretty::label_value(
                "Import",
                if candidate.recoverable {
                    "possible après confirmation explicite"
                } else {
                    "indisponible"
                },
            )
        );
        if let Some(warning) = &candidate.warning {
            print!("{}", pretty::label_value("Attention", warning));
        }
    }
    for issue in &report.issues {
        eprintln!(
            "{}",
            pretty::status_label(&format!("Capture {} : {}", issue.capture_id, issue.message))
        );
    }
}

pub(crate) fn print_recovery_outcome(outcome: &nemo_app::AudioCaptureRecoveryOutcome) {
    print!("{}", pretty::heading("Capture récupérée et importée"));
    print!("{}", pretty::label_value("Capture", &outcome.capture_id));
    print!(
        "{}",
        pretty::label_value(
            "Origine",
            if outcome.recovered_from_partial { "partial" } else { "ready" },
        )
    );
    print!(
        "{}",
        pretty::label_value(
            "Frames / durée",
            &format!("{} · {} ms", outcome.frames_recovered, outcome.duration_ms),
        )
    );
    print!("{}", pretty::label_value("Ressource", &outcome.ingest.material.id.short_ref()));
    print!("{}", pretty::label_value("Stockage", &outcome.ingest.material.stored_path));
}

pub(crate) fn render_transcript(
    draft: &nemo_app::TranscriptionEditDraft,
    format: TranscriptFormat,
) -> Result<String> {
    let mut output = String::new();
    match format {
        TranscriptFormat::Json => return Ok(serde_json::to_string_pretty(draft)? + "\n"),
        TranscriptFormat::Text => {
            writeln!(&mut output, "TRANSCRIPTION NEMO")?;
            writeln!(&mut output, "Ressource : {}", draft.material_id)?;
            writeln!(&mut output, "Job / run : {} / {}", draft.job_reference, draft.run_reference,)?;
            writeln!(
                &mut output,
                "Langue : {}\n",
                draft.detected_language.as_deref().unwrap_or("inconnue"),
            )?;
            if draft.segments.is_empty() {
                writeln!(&mut output, "Aucun segment vocal détecté.")?;
            }
            for segment in &draft.segments {
                let speaker = segment
                    .speaker_label
                    .as_deref()
                    .map(clean_transcript_field)
                    .filter(|value| !value.is_empty())
                    .map(|value| format!("[{value}] "))
                    .unwrap_or_default();
                let text = clean_transcript_field(&segment.text);
                writeln!(
                    &mut output,
                    "[{} → {}] {}{}",
                    format_transcript_timestamp(segment.start_ms, '.'),
                    format_transcript_timestamp(segment.end_ms, '.'),
                    speaker,
                    text,
                )?;
            }
        }
        TranscriptFormat::Srt => {
            for (index, segment) in draft.segments.iter().enumerate() {
                let speaker = segment
                    .speaker_label
                    .as_deref()
                    .map(clean_transcript_field)
                    .filter(|value| !value.is_empty())
                    .map(|value| format!("[{value}] "))
                    .unwrap_or_default();
                writeln!(&mut output, "{}", index + 1)?;
                writeln!(
                    &mut output,
                    "{} --> {}",
                    format_transcript_timestamp(segment.start_ms, ','),
                    format_transcript_timestamp(segment.end_ms, ','),
                )?;
                writeln!(&mut output, "{}{}\n", speaker, clean_transcript_field(&segment.text))?;
            }
        }
        TranscriptFormat::Vtt => {
            output.push_str("WEBVTT\n\n");
            for segment in &draft.segments {
                let speaker = segment
                    .speaker_label
                    .as_deref()
                    .map(clean_transcript_field)
                    .filter(|value| !value.is_empty())
                    .map(|value| format!("[{value}] "))
                    .unwrap_or_default();
                writeln!(
                    &mut output,
                    "{} --> {}",
                    format_transcript_timestamp(segment.start_ms, '.'),
                    format_transcript_timestamp(segment.end_ms, '.'),
                )?;
                writeln!(&mut output, "{}{}\n", speaker, clean_transcript_field(&segment.text))?;
            }
        }
    }
    Ok(output)
}

pub(crate) fn format_transcript_timestamp(milliseconds: u64, decimal_separator: char) -> String {
    let hours = milliseconds / 3_600_000;
    let minutes = (milliseconds / 60_000) % 60;
    let seconds = (milliseconds / 1_000) % 60;
    let millis = milliseconds % 1_000;
    format!("{hours:02}:{minutes:02}:{seconds:02}{decimal_separator}{millis:03}")
}

pub(crate) fn clean_transcript_field(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn write_new_export(path: &Path, contents: &[u8]) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).with_context(|| {
        format!(
            "création du fichier d'export {} (un fichier existant ne sera pas écrasé)",
            path.display()
        )
    })?;
    if let Err(error) = file.write_all(contents).and_then(|()| file.sync_all()) {
        drop(file);
        let _remove_incomplete_export = fs::remove_file(path);
        return Err(error).with_context(|| format!("écriture de l'export {}", path.display()));
    }
    Ok(())
}

pub(crate) fn resolve_transcript_references(
    app: &NemoApp,
    reference: &str,
    legacy_run_reference: Option<&str>,
) -> Result<(String, String)> {
    if let Some(run_reference) = legacy_run_reference {
        Ok((reference.to_owned(), run_reference.to_owned()))
    } else {
        app.resolve_transcription_for_material(reference).map_err(Into::into)
    }
}

pub(crate) fn print_transcription_summary(outcome: &TranscriptionOutcome) {
    let language = outcome.transcription.detected_language.as_deref().unwrap_or("inconnue");
    print!("{}", pretty::heading("Transcription terminée"));
    print!("{}", pretty::label_value("Ressource", &outcome.material_id.short_ref()));
    print!(
        "{}",
        pretty::label_value(
            "Job",
            &format!("{} · {}", outcome.job.id.short_ref(), outcome.job.state),
        )
    );
    print!(
        "{}",
        pretty::label_value(
            "Run",
            &format!("{} · {}", outcome.run.id.short_ref(), outcome.run.state),
        )
    );
    print!("{}", pretty::label_value("Langue détectée", language));
    print!(
        "{}",
        pretty::label_value("Segments", &outcome.transcription.segments.len().to_string())
    );
    print!("{}", pretty::label_value("Durée audio", &format!("{} ms", outcome.audio_duration_ms)));
    print!("{}", pretty::label_value("Transcript", &outcome.transcript_path));
    print!("{}", pretty::label_value("JSON Whisper brut", &outcome.raw_output_path));
    println!(
        "Écouter : nemo audio play {} | dérivée : nemo audio play {} --normalized",
        outcome.material_id.short_ref(),
        outcome.material_id.short_ref()
    );
    print!("{}", pretty::heading("Validation humaine"));
    println!("La transcription est produite mais n'est pas encore approuvée.");
    println!("Prochaine commande : nemo transcript edit {}", outcome.material_id.short_ref());
    println!(
        "Après correction, l'action approuve la révision et la rend utilisable par les digests."
    );
}

pub(crate) fn print_transcription_next_actions(app: &NemoApp, material_id: &nemo_domain::MaterialId) {
    let context = app.current_context().ok();
    if let Some(context) = context {
        if let Some(session_id) = context.session_id {
            let session_reference = session_id.short_ref();
            if let Ok(materials) = app.list_materials(None, Some(&session_id.to_string())) {
                let remaining = materials
                    .iter()
                    .filter(|material| material.id != *material_id)
                    .filter(|material| material.media_kind == MediaKind::Audio)
                    .collect::<Vec<_>>();
                if !remaining.is_empty() {
                    println!("\nAutres audios à transcrire dans la séance {session_reference} :");
                    for material in remaining.iter().take(5) {
                        println!("  nemo transcribe {}", material.id.short_ref());
                    }
                }
            }
            println!(
                "\nAprès validation, préparer le digest : nemo digest prepare {session_reference}"
            );
        }
    }
}
