use super::*;

pub(crate) fn emit_recovery_report(report: &nemo_app::AudioCaptureRecoveryReport) -> Result<()> {
    let mut model = PresentationModel::with_title("Captures récupérables");
    if report.candidates.is_empty() {
        model.add_paragraph("Aucune capture récupérable détectée.");
    } else {
        let mut table = PresentationTable::new([
            "Capture",
            "État",
            "Séance",
            "Démarrée / périphérique",
            "Audio récupérable",
            "Taille / job",
            "Import",
        ]);
        for candidate in &report.candidates {
            table.add_row([
                candidate.capture_id.clone(),
                format!("{} / {}", candidate.manifest_state, candidate.artifact_kind),
                format!("{} · {}", candidate.session_title, candidate.session_id),
                format!("{} · {}", candidate.started_at, candidate.device_name),
                format!(
                    "{} Hz · {} canal(aux) · {} frames · {} ms",
                    candidate.sample_rate_hz,
                    candidate.channels,
                    candidate.frames_recoverable,
                    candidate.duration_ms
                ),
                format!(
                    "{} octets · {} ({})",
                    candidate.size_bytes,
                    candidate.job_reference,
                    candidate.job_state.as_deref().unwrap_or("introuvable")
                ),
                if candidate.recoverable { "possible après confirmation" } else { "indisponible" }.to_owned(),
            ]);
            if let Some(warning) = &candidate.warning {
                model.add_paragraph(format!("Capture {} — attention : {warning}", candidate.capture_id));
            }
        }
        model.add_table(table);
    }
    if !report.issues.is_empty() {
        model.add_heading("Anomalies détectées");
        model.add_list(PresentationList::bullet(report.issues.iter().map(|issue| {
            format!("Capture {} : {}", issue.capture_id, issue.message)
        })));
    }
    emit_presentation(false, &model)
}

pub(crate) fn emit_recovery_outcome(outcome: &nemo_app::AudioCaptureRecoveryOutcome) -> Result<()> {
    let mut model = PresentationModel::with_title("Capture récupérée et importée")
        .with_badge(PresentationBadge::success("Import terminé"));
    let mut details = KeyValueGroup::with_title("Résultat");
    details
        .add("Capture", outcome.capture_id.clone())
        .add("Origine", if outcome.recovered_from_partial { "partial" } else { "ready" })
        .add("Frames / durée", format!("{} · {} ms", outcome.frames_recovered, outcome.duration_ms))
        .add("Ressource", outcome.ingest.material.id.short_ref())
        .add("Stockage", outcome.ingest.material.stored_path.clone());
    model.add_key_values(details);
    emit_presentation(false, &model)
}

pub(crate) fn transcript_presentation_model(
    draft: &nemo_app::TranscriptionEditDraft,
) -> Result<PresentationModel> {
    let mut model = presentation_from_data("Transcription NEMO", draft)?;
    let mut metadata = KeyValueGroup::with_title("Métadonnées");
    metadata
        .add("Ressource", draft.material_id.to_string())
        .add("Job / run", format!("{} / {}", draft.job_reference, draft.run_reference))
        .add("Langue", draft.detected_language.as_deref().unwrap_or("inconnue"))
        .add("Segments", draft.segments.len().to_string());
    model.add_key_values(metadata);
    if draft.segments.is_empty() {
        model.add_paragraph("Aucun segment vocal détecté.");
    } else {
        let mut table = PresentationTable::new(["Début", "Fin", "Intervenant", "Transcription"]);
        for segment in &draft.segments {
            table.add_row([
                format_transcript_timestamp(segment.start_ms, '.'),
                format_transcript_timestamp(segment.end_ms, '.'),
                segment.speaker_label.as_deref().map(clean_transcript_field).filter(|value| !value.is_empty()).unwrap_or_else(|| "—".to_owned()),
                clean_transcript_field(&segment.text),
            ]);
        }
        model.add_table(table);
    }
    Ok(model)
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
        app.resolve_transcription_for_material_use_case(&ResolveTranscriptionForMaterialInput {
            material_reference: reference.to_owned(),
        })
        .map(|result| result.data)
        .map_err(Into::into)
    }
}

pub(crate) fn emit_transcription_summary(outcome: &TranscriptionOutcome) -> Result<()> {
    let language = outcome.transcription.detected_language.as_deref().unwrap_or("inconnue");
    let mut model = PresentationModel::with_title("Transcription terminée")
        .with_badge(PresentationBadge::success("Traitement terminé"));
    let mut details = KeyValueGroup::with_title("Résultat");
    details
        .add("Ressource", outcome.material_id.short_ref())
        .add("Job", format!("{} · {}", outcome.job.id.short_ref(), outcome.job.state))
        .add("Run", format!("{} · {}", outcome.run.id.short_ref(), outcome.run.state))
        .add("Langue détectée", language)
        .add("Segments", outcome.transcription.segments.len().to_string())
        .add("Durée audio", format!("{} ms", outcome.audio_duration_ms))
        .add("Transcript", outcome.transcript_path.clone())
        .add("JSON Whisper brut", outcome.raw_output_path.clone());
    model.add_key_values(details);
    model.add_heading("Validation humaine");
    model.add_paragraph("La transcription est produite mais n'est pas encore approuvée.");
    model.add_paragraph(format!(
        "Écouter : nemo audio play {} | dérivée : nemo audio play {} --normalized",
        outcome.material_id.short_ref(),
        outcome.material_id.short_ref()
    ));
    model.add_paragraph(format!(
        "Prochaine commande : nemo transcript edit {}",
        outcome.material_id.short_ref()
    ));
    model.add_paragraph("Après correction, l'action approuve la révision et la rend utilisable par les digests.");
    emit_presentation(false, &model)
}

pub(crate) fn emit_transcription_next_actions(
    app: &NemoApp,
    material_id: &nemo_domain::MaterialId,
) -> Result<()> {
    let context = app.current_context_use_case(&CurrentContextInput {})?.data;
    let Some(session_id) = context.session_id else {
        return Ok(());
    };
    let remaining = app.list_materials_use_case(&ListMaterialsInput {
        course_reference: None,
        session_reference: Some(session_id.to_string()),
    })?.data
    .into_iter()
    .filter(|material| material.id != *material_id && material.media_kind == MediaKind::Audio)
    .map(|material| format!("nemo transcribe {}", material.id.short_ref()))
    .collect::<Vec<_>>();
    if remaining.is_empty() {
        return Ok(());
    }
    let mut model = PresentationModel::with_title("Autres audios à transcrire");
    model.add_list(PresentationList::bullet(remaining));
    model.add_paragraph(format!(
        "Après validation, préparer le digest : nemo digest prepare {}",
        session_id.short_ref()
    ));
    emit_presentation(false, &model)
}
