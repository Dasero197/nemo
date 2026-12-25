use super::*;
use crate::cli::TranscriptFormat;
use nemo_fs::ReadablePath;

pub(crate) fn emit_recovery_report(
    json: bool,
    report: &nemo_app::AudioCaptureRecoveryReport,
) -> Result<()> {
    let model = recovery_report_presentation_model(report)?;
    emit_presentation(json, &model)
}

fn recovery_report_presentation_model(
    report: &nemo_app::AudioCaptureRecoveryReport,
) -> Result<PresentationModel> {
    let mut model = presentation_from_data("Captures récupérables", report)?;
    if report.candidates.is_empty() {
        model.add_paragraph("Aucune capture récupérable détectée.");
    } else {
        for candidate in &report.candidates {
            model.add_heading(format!("Capture {}", candidate.capture_id));
            let mut details = KeyValueGroup::new();
            details
                .add(
                    "État / artefact",
                    format!("{} / {}", candidate.manifest_state, candidate.artifact_kind),
                )
                .add(
                    "Séance",
                    format!(
                        "{} · {}",
                        candidate.session_title,
                        short_or_full(&candidate.session_id)
                    ),
                )
                .add("Origine", candidate.source_kind.clone())
                .add("Démarrée", super::format_instant_text(&candidate.started_at))
                .add("Périphérique", candidate.device_name.clone())
                .add(
                    "Configuration",
                    format!("{} Hz · {} canal(aux)", candidate.sample_rate_hz, candidate.channels),
                )
                .add(
                    "Audio récupérable",
                    format!(
                        "{} · {}",
                        count_noun(candidate.frames_recoverable, "frame", "frames"),
                        format_duration_ms(candidate.duration_ms)
                    ),
                )
                .add("Taille", format_size_bytes(candidate.size_bytes))
                .add(
                    "Job",
                    format!(
                        "{} · {}",
                        candidate.job_reference,
                        candidate.job_state.as_deref().unwrap_or("introuvable")
                    ),
                )
                .add(
                    "Import",
                    if candidate.recoverable {
                        "possible après confirmation"
                    } else {
                        "indisponible"
                    },
                );
            model.add_key_values(details);
            model.add_paragraph(format!("Artefact : {}", candidate.artifact_path));
            if let Some(warning) = &candidate.warning {
                model.add_paragraph(format!("Attention : {warning}"));
            }
            if candidate.recoverable {
                model.add_paragraph(format!(
                    "Prochaine commande : `{}` · pour l'abandonner : `{}`",
                    crate::cli::hints::ingest_recover_import(&candidate.capture_id),
                    crate::cli::hints::ingest_discard(&candidate.capture_id)
                ));
            } else if candidate.creator_alive && candidate.warning.is_none() {
                model.add_paragraph(format!(
                    "Attends que le processus Nemo qui a créé cette capture se termine, puis lance `{}`",
                    crate::cli::hints::ingest_recover_import(&candidate.capture_id)
                ));
            } else if candidate.creator_alive {
                model.add_paragraph(
                    "Attends que le processus Nemo qui a créé cette capture se termine, puis relance `nemo ingest recover` : l'avertissement ci-dessus bloque l'import",
                );
            } else if looks_like_capture_uuid(&candidate.capture_id) {
                model.add_paragraph(format!(
                    "Pour l'abandonner : `{}`",
                    crate::cli::hints::ingest_discard(&candidate.capture_id)
                ));
            }
        }
    }
    if !report.issues.is_empty() {
        model.add_heading("Anomalies détectées");
        model.add_list(PresentationList::bullet(
            report
                .issues
                .iter()
                .map(|issue| format!("Capture {} : {}", issue.capture_id, issue.message)),
        ));
        let discardable: Vec<String> = report
            .issues
            .iter()
            .filter(|issue| looks_like_capture_uuid(&issue.capture_id))
            .map(|issue| format!("`{}`", crate::cli::hints::ingest_discard(&issue.capture_id)))
            .collect();
        if !discardable.is_empty() {
            model.add_paragraph(format!(
                "Pour supprimer une capture inutilisable : {}",
                discardable.join(" · ")
            ));
        }
    }
    Ok(model)
}

/// Vrai pour un nom de dossier de capture que `nemo ingest discard` accepte (UUID).
fn looks_like_capture_uuid(capture_id: &str) -> bool {
    capture_id.len() == 36
        && capture_id.char_indices().all(|(index, character)| match index {
            8 | 13 | 18 | 23 => character == '-',
            _ => character.is_ascii_hexdigit(),
        })
}

pub(crate) fn emit_recovery_outcome(
    app: &NemoApp,
    json: bool,
    outcome: &nemo_app::AudioCaptureRecoveryOutcome,
) -> Result<()> {
    let mut model = presentation_from_data("Capture récupérée et importée", outcome)?
        .with_badge(PresentationBadge::success("Import terminé"));
    let mut details = KeyValueGroup::with_title("Résultat");
    details
        .add("Capture", outcome.capture_id.clone())
        .add(
            "Origine",
            if outcome.recovered_from_partial {
                "Capture partielle récupérée"
            } else {
                "Fichier prêt importé"
            },
        )
        .add(
            "Frames / durée",
            format!("{} · {}", outcome.frames_recovered, format_duration_ms(outcome.duration_ms)),
        )
        .add("Ressource", outcome.ingest.material.id.short_ref())
        .add("Taille", format_size_bytes(outcome.ingest.material.size_bytes))
        .add("Association séance", if outcome.ingest.session_linked { "liée" } else { "non liée" })
        .add("Stockage", outcome.ingest.material.stored_path.clone());
    model.add_key_values(details);
    emit_presentation(json, &model)?;
    if json { Ok(()) } else { emit_ingest_next_actions(app, &outcome.ingest.material) }
}

pub(crate) fn transcript_presentation_model(
    draft: &nemo_app::TranscriptionEditDraft,
) -> Result<PresentationModel> {
    let mut model = presentation_from_data("Transcription NEMO", draft)?;
    let mut metadata = KeyValueGroup::with_title("Métadonnées");
    metadata
        .add("Ressource", short_or_full(&draft.material_id))
        .add("Job / run", format!("{} / {}", draft.job_reference, draft.run_reference))
        .add("Langue", draft.detected_language.as_deref().unwrap_or("inconnue"))
        .add("Segments", draft.segments.len().to_string());
    metadata.add("Anomalies à examiner", draft.diagnostics.len().to_string());
    model.add_key_values(metadata);
    if !draft.diagnostics.is_empty() {
        model.add_heading("Anomalies conservées pour récupération");
        model.add_list(PresentationList::bullet(draft.diagnostics.iter().map(|diagnostic| {
            let location = if diagnostic.source_segment_index == 0 {
                "sortie globale".to_owned()
            } else if let Some(end) = diagnostic.source_segment_end_index {
                format!("segments {} à {end}", diagnostic.source_segment_index)
            } else {
                format!("segment source {}", diagnostic.source_segment_index)
            };
            let excerpt = diagnostic
                .text
                .as_deref()
                .map(clean_transcript_field)
                .filter(|value| !value.is_empty())
                .map(|value| format!(" · « {} »", truncate_transcript_preview(&value, 120)))
                .unwrap_or_default();
            format!("{location} · {}{excerpt}", diagnostic.message)
        })));
    }
    if draft.segments.is_empty() {
        model.add_paragraph("Aucun segment vocal détecté.");
    } else {
        model.add_heading("Segments transcrits");
        for (index, segment) in draft.segments.iter().enumerate() {
            let speaker = segment
                .speaker_label
                .as_deref()
                .map(clean_transcript_field)
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "intervenant non identifié".to_owned());
            model.add_paragraph(format!(
                "{} · {}–{} · {} · Confiance {}",
                index + 1,
                format_transcript_timestamp(segment.start_ms, '.'),
                format_transcript_timestamp(segment.end_ms, '.'),
                speaker,
                format_transcript_confidence(segment.confidence),
            ));
            model.add_paragraph(clean_transcript_field(&segment.text));
        }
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
                let confidence = segment
                    .confidence
                    .map(|value| format!(" (confiance {:.0} %)", value * 100.0))
                    .unwrap_or_default();
                let text = clean_transcript_field(&segment.text);
                writeln!(
                    &mut output,
                    "[{} → {}] {}{}{}",
                    format_transcript_timestamp(segment.start_ms, '.'),
                    format_transcript_timestamp(segment.end_ms, '.'),
                    speaker,
                    text,
                    confidence,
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

/// Message d'échec de création d'un export, adapté à la cause réelle.
/// `chosen_by_user` vaut `true` pour un chemin que l'utilisateur a donné (`--output`) :
/// le message propose alors d'en choisir un autre. Pour un document de travail rangé
/// dans le coffre, aucune option ne permet de changer d'emplacement : le message
/// renvoie à `nemo doctor`.
pub(crate) fn export_open_error(
    path: &Path,
    error: &std::io::Error,
    chosen_by_user: bool,
) -> anyhow::Error {
    use std::io::ErrorKind;
    let shown = path.readable();
    let parent = || {
        path.parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map_or_else(|| ".".to_owned(), |parent| parent.readable())
    };
    match error.kind() {
        ErrorKind::AlreadyExists if chosen_by_user => anyhow::anyhow!(
            "le fichier d'export {shown} existe déjà et ne sera pas écrasé ; choisis un autre nom avec `--output` ou supprime ce fichier"
        ),
        ErrorKind::AlreadyExists => {
            anyhow::anyhow!("le document de travail {shown} existe déjà ; relance la commande")
        }
        ErrorKind::NotFound if chosen_by_user => anyhow::anyhow!(
            "le dossier {} n'existe pas ; crée-le ou choisis un autre emplacement avec `--output`",
            parent()
        ),
        ErrorKind::NotFound => anyhow::anyhow!(
            "le dossier {} du coffre n'existe pas ; lance `nemo doctor` pour le vérifier",
            parent()
        ),
        ErrorKind::PermissionDenied if chosen_by_user => anyhow::anyhow!(
            "tu n'as pas le droit d'écrire dans {} ; choisis un autre emplacement avec `--output`",
            parent()
        ),
        ErrorKind::PermissionDenied => anyhow::anyhow!(
            "tu n'as pas le droit d'écrire dans {}, le dossier de travail du coffre ; lance `nemo doctor` pour le vérifier",
            parent()
        ),
        _ => anyhow::anyhow!("impossible de créer le fichier {shown} : {error}"),
    }
}

/// Vérifie avant un long traitement que l'export demandé (`--output`) pourra être créé : le
/// fichier n'existe pas et son dossier existe. La création définitive (`write_new_export`)
/// reste exclusive, donc un fichier apparu entre-temps n'est jamais remplacé.
pub(crate) fn check_new_export_target(path: &Path) -> Result<()> {
    if fs::symlink_metadata(path).is_ok() {
        return Err(export_open_error(
            path,
            &std::io::Error::from(std::io::ErrorKind::AlreadyExists),
            true,
        ));
    }
    let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty());
    if let Some(parent) = parent
        && !parent.is_dir()
    {
        return Err(export_open_error(
            path,
            &std::io::Error::from(std::io::ErrorKind::NotFound),
            true,
        ));
    }
    Ok(())
}

/// Crée un export à un chemin donné par l'utilisateur (`--output`), sans écraser.
pub(crate) fn write_new_export(path: &Path, contents: &[u8]) -> Result<()> {
    write_new_file(path, contents, true)
}

/// Crée un document de travail rangé dans le coffre, sans écraser. Aucune option ne
/// permet d'en changer l'emplacement.
pub(crate) fn write_new_workspace_document(path: &Path, contents: &[u8]) -> Result<()> {
    write_new_file(path, contents, false)
}

fn write_new_file(path: &Path, contents: &[u8], chosen_by_user: bool) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file =
        options.open(path).map_err(|error| export_open_error(path, &error, chosen_by_user))?;
    if let Err(error) = file.write_all(contents).and_then(|()| file.sync_all()) {
        drop(file);
        let _remove_incomplete_file = fs::remove_file(path);
        return Err(error).with_context(|| format!("écriture du fichier {}", path.readable()));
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

pub(crate) fn emit_transcription_summary(
    json: bool,
    app: &NemoApp,
    outcome: &TranscriptionOutcome,
) -> Result<()> {
    let mut model = transcription_summary_presentation_model(outcome)?;
    append_transcription_next_actions(app, &outcome.material_id, &mut model)?;
    emit_presentation(json, &model)
}

fn transcription_summary_presentation_model(
    outcome: &TranscriptionOutcome,
) -> Result<PresentationModel> {
    let language = outcome.transcription.detected_language.as_deref().unwrap_or("inconnue");
    let recovered = outcome.run.engine.eq_ignore_ascii_case("nemo-asr-recovery");
    let mut model = if recovered {
        presentation_from_data("Transcription récupérée", outcome)?.with_badge(
            PresentationBadge::warning("Récupération sans nouvelle inférence · révision requise"),
        )
    } else if outcome.transcription.diagnostics.is_empty() {
        presentation_from_data("Transcription terminée", outcome)?
            .with_badge(PresentationBadge::success("Traitement terminé"))
    } else {
        let cleanup = outcome.cleanup.clone().unwrap_or_default();
        let badge = if cleanup.suspended {
            "Nettoyage suspendu · révision requise"
        } else if cleanup.suspect_language {
            "Langue suspecte · révision requise"
        } else if cleanup.pending_decision > 0 {
            "Décisions en attente"
        } else {
            "Révision recommandée"
        };
        presentation_from_data("Transcription terminée avec avertissements", outcome)?
            .with_badge(PresentationBadge::warning(badge))
    };
    let mut details = KeyValueGroup::with_title("Résultat");
    details
        .add("Ressource", outcome.material_id.short_ref())
        .add("Job", format!("{} · {}", outcome.job.id.short_ref(), outcome.job.state))
        .add("Run", format!("{} · {}", outcome.run.id.short_ref(), outcome.run.state))
        .add("Langue détectée", language)
        .add("Segments", outcome.transcription.segments.len().to_string())
        .add("Anomalies ASR", outcome.transcription.diagnostics.len().to_string())
        .add("Intervenants", transcription_speaker_count(&outcome.transcription).to_string())
        .add("Durée audio", format_duration_ms(outcome.audio_duration_ms))
        .add("Corrections automatiques", outcome.automatic_repairs.len().to_string())
        .add("Transcript", outcome.transcript_path.clone())
        .add("JSON Whisper brut", outcome.raw_output_path.clone());
    if let Some(path) = &outcome.quarantine_path {
        details.add("Quarantaine", path.clone());
    }
    if let Some(confidence) = transcription_confidence_summary(&outcome.transcription) {
        details.add("Confiance ASR", confidence);
    }
    if let Some(delivery) = course_prompt_delivery(&outcome.run.options) {
        details.add("Prompt du cours", delivery.label());
    }
    if !outcome.automatic_repairs.is_empty() {
        model.add_heading("Corrections automatiques déterministes");
        model.add_list(PresentationList::bullet(outcome.automatic_repairs.iter().map(|repair| {
            format!(
                "segment {} · {} : {} ms → {} ms · {}",
                repair.source_segment_index,
                repair.field,
                repair.original_value_ms,
                repair.repaired_value_ms,
                repair.reason,
            )
        })));
    }
    if let Some(report) = &outcome.recovery_report {
        details
            .add("JSON tronqué", if report.source_json_truncated { "oui" } else { "non" })
            .add("Segments conservés", report.retained_segment_count.to_string())
            .add(
                "Dernière position",
                report
                    .latest_segment_end_ms
                    .map_or_else(|| "inconnue".to_owned(), format_duration_ms),
            )
            .add(
                "Couverture temporelle",
                format!("{} %", format_decimal(report.covered_timeline_percent)),
            );
        if let Some(index) = report.discarded_terminal_segment_index {
            details.add("Bloc terminal écarté", format!("segment {index}"));
        }
        model.add_heading("Étendue de la récupération");
        model.add_paragraph(format!(
            "Les intervalles des segments récupérés couvrent {} sur {} d'audio ({} %). Cette mesure décrit la couverture temporelle des segments, pas la proportion de paroles reconnues correctement.",
            format_duration_ms(report.covered_timeline_ms),
            format_duration_ms(report.audio_duration_ms),
            format_decimal(report.covered_timeline_percent),
        ));
    }
    model.add_key_values(details);
    let reference = outcome.material_id.short_ref();
    if let Some(group) = outcome.cleanup.as_ref().and_then(cleanup_group) {
        model.add_key_values(group);
    }
    add_diagnostic_summary(&mut model, &outcome.transcription.diagnostics, &reference);
    add_transcription_preview(&mut model, &outcome.transcription);
    model.add_heading("Validation humaine");
    model.add_paragraph("La transcription est produite mais n'est pas encore approuvée.");
    model.add_paragraph(format!(
        "Écouter : `{}` · version préparée : `{}`",
        crate::cli::hints::audio_play(&reference, false),
        crate::cli::hints::audio_play(&reference, true)
    ));
    if outcome.cleanup.as_ref().is_some_and(|report| report.pending_decision > 0) {
        model.add_paragraph(format!(
            "Décider les retraits en attente : `{}` puis `{}`",
            crate::cli::hints::transcript_quarantine_edit(&reference),
            crate::cli::hints::transcript_reconcile(&reference)
        ));
    }
    model.add_paragraph(format!(
        "Prochaine commande : `{}`",
        crate::cli::hints::transcript_edit(&reference)
    ));
    model.add_paragraph(
        "Après correction, l'action approuve la révision et la rend utilisable par les digests.",
    );
    Ok(model)
}

/// Groupe « Nettoyage automatique » : ce que la passe a raccourci, retiré ou
/// laissé en attente, et la part de parole retirée. Absent quand elle n'a
/// rien fait.
fn cleanup_group(report: &nemo_core::TranscriptCleanupReport) -> Option<KeyValueGroup> {
    if report.is_empty() {
        return None;
    }
    let mut group = KeyValueGroup::with_title("Nettoyage automatique");
    group
        .add("Boucles raccourcies", report.loops_shortened.to_string())
        .add("Copies retirées", report.copies_removed.to_string());
    let pending = nemo_core::KeyValuePair::new(
        "En attente de ta décision",
        report.pending_decision.to_string(),
    );
    group.add_pair(if report.pending_decision > 0 {
        pending.with_badge(PresentationBadge::warning("Décisions en attente"))
    } else {
        pending
    });
    let share = if report.transcribed_speech_ms == 0 {
        0.0
    } else {
        report.removed_duration_ms as f64 * 100.0 / report.transcribed_speech_ms as f64
    };
    group.add(
        "Durée retirée",
        format!(
            "{} ({} % de la parole transcrite)",
            minutes_seconds(report.removed_duration_ms),
            format_decimal(share)
        ),
    );
    if report.suspended {
        group.add_pair(
            nemo_core::KeyValuePair::new("Défauts probables laissés", report.flagged.to_string())
                .with_badge(PresentationBadge::warning("Nettoyage suspendu")),
        );
    }
    if report.suspect_language {
        group.add_pair(
            nemo_core::KeyValuePair::new(
                "Langue",
                "suspecte : aucun segment retiré pour son écriture",
            )
            .with_badge(PresentationBadge::warning("Langue suspecte")),
        );
    }
    Some(group)
}

/// Durée en minutes et secondes : « 02:15 ».
fn minutes_seconds(milliseconds: u64) -> String {
    let seconds = (milliseconds + 500) / 1_000;
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

/// Libellé d'un code de diagnostic, pour les compter par nature.
fn diagnostic_label(code: &str) -> &str {
    match code {
        "repeated_segment_sequence" => "Copie retirée",
        "repeated_phrase_in_segment" => "Boucle raccourcie",
        "prompt_echo" => "Écho probable du prompt",
        "unexpected_script" => "Écriture inattendue",
        "cleanup_suspended" => "Nettoyage suspendu",
        "suspect_detected_language" => "Langue suspecte",
        "segment_starts_after_audio_end"
        | "timestamp_out_of_audio_range"
        | "empty_after_audio_bound_repair" => "Hors de la durée audio",
        "invalid_segment_offsets" | "invalid_segment_duration" | "out_of_order_segment" => {
            "Horodatage invalide"
        }
        "empty_segment_text"
        | "missing_segment_text"
        | "invalid_segment_text_type"
        | "invalid_segment_text" => "Texte invalide",
        "truncated_final_segment_discarded" | "truncated_json_containers_closed" => "JSON tronqué",
        "segment_limit_exceeded" => "Limite de segments atteinte",
        "unicode_repaired" => "Unicode réparé",
        "invalid_detected_language" => "Code de langue invalide",
        other => other,
    }
}

/// Anomalies comptées par nature, puis au plus dix extraits, les
/// diagnostics globaux d'abord ; la quarantaine donne la suite.
fn add_diagnostic_summary(
    model: &mut PresentationModel,
    diagnostics: &[nemo_core::TranscriptionDiagnostic],
    reference: &str,
) {
    const MAX_EXCERPTS: usize = 10;
    if diagnostics.is_empty() {
        return;
    }
    let mut counts = Vec::<(&str, usize)>::new();
    for diagnostic in diagnostics {
        let label = diagnostic_label(&diagnostic.code);
        match counts.iter_mut().find(|(known, _)| *known == label) {
            Some((_, count)) => *count += 1,
            None => counts.push((label, 1)),
        }
    }
    model.add_heading("Anomalies à examiner");
    model.add_list(PresentationList::bullet(
        counts.iter().map(|(label, count)| format!("{label} : {count}")),
    ));
    let ordered = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.source_segment_index == 0)
        .chain(diagnostics.iter().filter(|diagnostic| diagnostic.source_segment_index != 0))
        .collect::<Vec<_>>();
    model.add_list(PresentationList::bullet(ordered.iter().take(MAX_EXCERPTS).map(|diagnostic| {
        let location = if diagnostic.source_segment_index == 0 {
            "sortie globale".to_owned()
        } else if let Some(end) = diagnostic.source_segment_end_index {
            format!("segments {} à {end}", diagnostic.source_segment_index)
        } else {
            format!("segment {}", diagnostic.source_segment_index)
        };
        format!("{location} · {}", diagnostic.message)
    })));
    if ordered.len() > MAX_EXCERPTS {
        model.add_paragraph(format!(
            "… et {} : `{}`",
            count_noun((ordered.len() - MAX_EXCERPTS) as u64, "autre", "autres"),
            crate::cli::hints::transcript_quarantine_edit(reference)
        ));
    }
}

/// Sort du prompt du cours consigné par le run, quand un prompt existait.
fn course_prompt_delivery(options: &serde_json::Value) -> Option<nemo_core::PromptDelivery> {
    if options.get("effective_prompt").is_none_or(serde_json::Value::is_null) {
        return None;
    }
    serde_json::from_value(options.get("prompt_delivery")?.clone()).ok()
}

fn append_transcription_next_actions(
    app: &NemoApp,
    material_id: &nemo_domain::MaterialId,
    model: &mut PresentationModel,
) -> Result<()> {
    // La séance de la ressource transcrite, pas celle du contexte : une autre
    // commande (autre terminal) peut l'avoir changé entre-temps.
    let nemo_core::SelectedReference::Session(session_id) =
        app.context_selection_for(&nemo_app::ContextTarget::Material(material_id.to_string()))?
    else {
        return Ok(());
    };
    let remaining = app
        .list_materials_use_case(&ListMaterialsInput {
            course_reference: None,
            session_reference: Some(session_id.to_string()),
        })?
        .data
        .into_iter()
        .filter(|material| material.id != *material_id && material.media_kind == MediaKind::Audio)
        .map(|material| crate::cli::hints::transcribe(&material.id.short_ref()).to_string())
        .collect::<Vec<_>>();
    if !remaining.is_empty() {
        model.add_heading("Autres audios à transcrire");
        model.add_list(PresentationList::bullet(remaining));
    }
    model.add_paragraph(format!(
        "Après validation des transcriptions, préparer le digest : `{}`",
        crate::cli::hints::digest_prepare(&session_id.short_ref())
    ));
    Ok(())
}

fn transcription_speaker_count(transcription: &nemo_core::TranscriptionOutput) -> usize {
    transcription
        .segments
        .iter()
        .filter_map(|segment| segment.speaker_label.as_deref())
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .collect::<std::collections::BTreeSet<_>>()
        .len()
}

fn transcription_confidence_summary(
    transcription: &nemo_core::TranscriptionOutput,
) -> Option<String> {
    let confidences =
        transcription.segments.iter().filter_map(|segment| segment.confidence).collect::<Vec<_>>();
    if confidences.is_empty() {
        return None;
    }
    let average =
        confidences.iter().map(|value| f64::from(*value)).sum::<f64>() / confidences.len() as f64;
    Some(format!(
        "moyenne {:.0} % · renseignée pour {}/{} {}",
        average * 100.0,
        confidences.len(),
        transcription.segments.len(),
        if transcription.segments.len() <= 1 { "segment" } else { "segments" }
    ))
}

fn add_transcription_preview(
    model: &mut PresentationModel,
    transcription: &nemo_core::TranscriptionOutput,
) {
    const PREVIEW_SEGMENTS: usize = 5;
    const PREVIEW_TEXT_CHARS: usize = 220;
    if transcription.segments.is_empty() {
        model.add_paragraph("Aucun segment vocal détecté.");
        return;
    }

    model.add_heading(format!(
        "Aperçu de la transcription ({})",
        if transcription.segments.len().min(PREVIEW_SEGMENTS) <= 1 {
            "premier segment".to_owned()
        } else {
            format!("{} premiers segments", transcription.segments.len().min(PREVIEW_SEGMENTS))
        }
    ));
    let lines = transcription
        .segments
        .iter()
        .take(PREVIEW_SEGMENTS)
        .map(|segment| {
            let speaker = segment
                .speaker_label
                .as_deref()
                .map(clean_transcript_field)
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "intervenant non identifié".to_owned());
            let confidence = segment
                .confidence
                .map(|value| format!(" · {:.0} %", value * 100.0))
                .unwrap_or_default();
            let text = truncate_transcript_preview(&segment.text, PREVIEW_TEXT_CHARS);
            format!(
                "{}–{} · {}{} — {}",
                format_transcript_timestamp(segment.start_ms, '.'),
                format_transcript_timestamp(segment.end_ms, '.'),
                speaker,
                confidence,
                text
            )
        })
        .collect::<Vec<_>>();
    model.add_list(PresentationList::bullet(lines));
    if transcription.segments.len() > PREVIEW_SEGMENTS {
        model.add_paragraph(format!(
            "{} segment(s) supplémentaire(s) disponible(s) avec `nemo transcript show`.",
            transcription.segments.len() - PREVIEW_SEGMENTS
        ));
    }
}

fn truncate_transcript_preview(value: &str, max_chars: usize) -> String {
    let normalized = clean_transcript_field(value);
    let mut characters = normalized.chars();
    let preview = characters.by_ref().take(max_chars).collect::<String>();
    if characters.next().is_some() { format!("{preview}…") } else { preview }
}

fn format_transcript_confidence(confidence: Option<f32>) -> String {
    confidence.map_or_else(|| "—".to_owned(), |value| format!("{:.0} %", value * 100.0))
}

#[cfg(test)]
mod presentation_tests {
    use std::io::Cursor;

    use super::{
        add_transcription_preview, recovery_report_presentation_model, render_transcript,
        transcript_presentation_model, transcription_confidence_summary,
        transcription_speaker_count,
    };
    use crate::cli::TranscriptFormat;
    use nemo_app::{TranscriptionEditDraft, TranscriptionSegmentEdit};
    use nemo_core::{PresentationModel, TranscriptionOutput, TranscriptionSegment};

    fn sample_transcription() -> TranscriptionOutput {
        TranscriptionOutput {
            detected_language: Some("fr".to_owned()),
            diagnostics: Vec::new(),
            segments: (0..6)
                .map(|index| TranscriptionSegment {
                    start_ms: index * 1_000,
                    end_ms: index * 1_000 + 800,
                    text: if index == 0 {
                        format!("{} suite de transcription", "mot ".repeat(60))
                    } else {
                        format!("segment de test {index}")
                    },
                    speaker_label: Some(
                        (if index % 2 == 0 { "Professeur" } else { "Étudiant" }).to_owned(),
                    ),
                    confidence: if index % 2 == 0 { Some(0.92) } else { None },
                })
                .collect(),
        }
    }

    #[test]
    fn recovery_report_uses_one_shared_pretty_and_json_model()
    -> Result<(), Box<dyn std::error::Error>> {
        let report = nemo_app::AudioCaptureRecoveryReport {
            candidates: vec![nemo_app::AudioCaptureRecoveryCandidate {
                capture_id: "capture-preview".to_owned(),
                manifest_state: "ready".to_owned(),
                artifact_kind: "wav".to_owned(),
                artifact_path: "captures/capture-preview.wav".to_owned(),
                session_id: "session-preview".to_owned(),
                session_title: "Cours de démonstration".to_owned(),
                source_kind: "professor_lecture".to_owned(),
                started_at: "2026-11-26T10:00:00Z".to_owned(),
                device_name: "Microphone de test".to_owned(),
                sample_rate_hz: 48_000,
                channels: 1,
                frames_recoverable: 48_000,
                duration_ms: 1_000,
                size_bytes: 96_000,
                job_reference: "job-preview".to_owned(),
                job_state: Some("interrupted".to_owned()),
                recoverable: true,
                creator_alive: false,
                warning: Some("capture finalisée avant arrêt inattendu".to_owned()),
            }],
            issues: vec![nemo_app::AudioCaptureRecoveryIssue {
                capture_id: "11111111-2222-4333-8444-555555555555".to_owned(),
                message: "manifeste illisible".to_owned(),
            }],
        };
        let model = recovery_report_presentation_model(&report)?;

        let mut pretty = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut pretty, false, &model, false)?;
        let pretty = String::from_utf8(pretty.into_inner())?;
        assert!(pretty.contains("capture-preview"));
        assert!(pretty.contains("captures/capture-preview.wav"));
        assert!(pretty.contains("capture finalisée avant arrêt inattendu"));
        assert!(pretty.contains("manifeste illisible"));
        assert!(pretty.contains("nemo ingest recover --import capture-preview"));
        assert!(pretty.contains("nemo ingest discard capture-preview"));
        assert!(pretty.contains("nemo ingest discard 11111111-2222-4333-8444-555555555555"));

        // Une capture non récupérable reçoit quand même une issue de sortie.
        let mut blocked = report.candidates[0].clone();
        blocked.capture_id = "22222222-3333-4444-8555-666666666666".to_owned();
        blocked.recoverable = false;
        blocked.warning = Some("empreinte du fichier ready différente du manifeste".to_owned());
        let blocked_report = nemo_app::AudioCaptureRecoveryReport {
            candidates: vec![blocked.clone()],
            issues: Vec::new(),
        };
        let mut text = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(
            &mut text,
            false,
            &recovery_report_presentation_model(&blocked_report)?,
            false,
        )?;
        let text = String::from_utf8(text.into_inner())?;
        assert!(text.contains("nemo ingest discard 22222222-3333-4444-8555-666666666666"));
        assert!(!text.contains("recover --import"));
        blocked.creator_alive = true;
        let blocked_candidate_without_warning = blocked.clone();
        let alive_report =
            nemo_app::AudioCaptureRecoveryReport { candidates: vec![blocked], issues: Vec::new() };
        let mut text = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(
            &mut text,
            false,
            &recovery_report_presentation_model(&alive_report)?,
            false,
        )?;
        let text = String::from_utf8(text.into_inner())?;
        assert!(text.contains("Attends que le processus Nemo"));
        assert!(text.contains("l'avertissement ci-dessus bloque l'import"));
        assert!(!text.contains("recover --import"));
        assert!(!text.contains("ingest discard"));
        let mut clean = blocked_candidate_without_warning;
        clean.warning = None;
        let clean_report =
            nemo_app::AudioCaptureRecoveryReport { candidates: vec![clean], issues: Vec::new() };
        let mut text = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(
            &mut text,
            false,
            &recovery_report_presentation_model(&clean_report)?,
            false,
        )?;
        let text = String::from_utf8(text.into_inner())?;
        assert!(text.contains("recover --import"), "{text}");

        let mut json_output = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut json_output, true, &model, false)?;
        let json: serde_json::Value = serde_json::from_slice(&json_output.into_inner())?;
        assert_eq!(json["title"], "Captures récupérables");
        assert_eq!(json["data"]["candidates"][0]["artifact_path"], "captures/capture-preview.wav");
        assert_eq!(json["data"]["issues"][0]["message"], "manifeste illisible");
        assert!(json["sections"].as_array().is_some_and(|sections| !sections.is_empty()));
        Ok(())
    }

    /// Résultat de transcription de test, sans nettoyage ni anomalie.
    fn sample_outcome() -> Result<nemo_app::TranscriptionOutcome, Box<dyn std::error::Error>> {
        use nemo_domain::{
            MaterialId, ProcessingJob, ProcessingJobType, ProcessingTarget, RunMetadata,
        };
        use serde_json::json;

        let material_id = MaterialId::new();
        let mut job = ProcessingJob::with_max_attempts(
            ProcessingTarget::Material(material_id),
            ProcessingJobType::Transcription,
            1,
        )?;
        let run = job.start_attempt(RunMetadata::new(
            "whisper",
            Some("1.0".to_owned()),
            Some("model.bin".to_owned()),
            json!({
                "language":"fr",
                "effective_prompt":"Cours de réseaux",
                "prompt_delivery":"not_sent",
            }),
            None,
            "runs/transcription/input.json",
            Some("transcription-v1".to_owned()),
        )?)?;
        let outcome = nemo_app::TranscriptionOutcome {
            material_id,
            job,
            run,
            normalized_audio_path: "audio/normalized.wav".to_owned(),
            raw_output_path: "runs/transcription/raw.json".to_owned(),
            raw_output_sha256: "raw-sha256".to_owned(),
            raw_output_size_bytes: 128,
            transcript_path: "transcripts/current.json".to_owned(),
            quarantine_path: None,
            transcript_sha256: "transcript-sha256".to_owned(),
            transcript_size_bytes: 256,
            model_sha256: Some("model-sha256".to_owned()),
            model_size_bytes: Some(512),
            remote_model: None,
            audio_duration_ms: 6_000,
            transcription: sample_transcription(),
            automatic_repairs: Vec::new(),
            cleanup: None,
            recovery_report: None,
        };
        Ok(outcome)
    }

    #[test]
    fn transcription_summary_uses_one_shared_pretty_and_json_model()
    -> Result<(), Box<dyn std::error::Error>> {
        use serde_json::json;

        let outcome = sample_outcome()?;
        let model = super::transcription_summary_presentation_model(&outcome)?;

        let mut pretty = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut pretty, false, &model, false)?;
        let pretty = String::from_utf8(pretty.into_inner())?;
        assert!(pretty.contains("Aperçu de la transcription"));
        assert!(pretty.contains("Confiance ASR"));
        assert!(pretty.contains("Validation humaine"));
        assert!(pretty.contains("Prompt du cours"), "{pretty}");
        assert!(pretty.contains("non transmis au modèle"), "{pretty}");
        // Sans prompt, pas de ligne ; un run plus ancien non plus.
        assert_eq!(
            super::course_prompt_delivery(
                &json!({"effective_prompt": null, "prompt_delivery": "not_sent"})
            ),
            None
        );
        assert_eq!(super::course_prompt_delivery(&json!({"effective_prompt": "x"})), None);

        let mut json_output = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut json_output, true, &model, false)?;
        let json: serde_json::Value = serde_json::from_slice(&json_output.into_inner())?;
        assert_eq!(json["title"], "Transcription terminée");
        assert_eq!(json["data"]["normalized_audio_path"], "audio/normalized.wav");
        assert!(json["sections"].as_array().is_some_and(|sections| !sections.is_empty()));
        Ok(())
    }

    #[test]
    fn the_summary_counts_the_cleanup_and_bounds_its_excerpts()
    -> Result<(), Box<dyn std::error::Error>> {
        use nemo_core::{SegmentDisposition, TranscriptCleanupReport, TranscriptionDiagnostic};

        let mut outcome = sample_outcome()?;
        outcome.cleanup = Some(TranscriptCleanupReport {
            policy: "decoding-artifacts-v2".to_owned(),
            transcribed_speech_ms: 600_000,
            loops_shortened: 1,
            copies_removed: 11,
            pending_decision: 1,
            removed_duration_ms: 135_000,
            ..TranscriptCleanupReport::default()
        });
        let diagnostic = |code: &str, index, disposition| TranscriptionDiagnostic {
            code: code.to_owned(),
            source_segment_index: index,
            message: format!("{code} {index}"),
            disposition: Some(disposition),
            ..TranscriptionDiagnostic::default()
        };
        let mut diagnostics = (2..13)
            .map(|index| {
                diagnostic("repeated_segment_sequence", index, SegmentDisposition::RemovedArtifact)
            })
            .collect::<Vec<_>>();
        diagnostics.push(diagnostic("prompt_echo", 20, SegmentDisposition::RemovedPendingReview));
        outcome.transcription.diagnostics = diagnostics;
        let model = super::transcription_summary_presentation_model(&outcome)?;

        let mut pretty = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut pretty, false, &model, false)?;
        let pretty = String::from_utf8(pretty.into_inner())?;
        for expected in [
            "Nettoyage automatique",
            "Copies retirées",
            "Décisions en attente",
            "02:15 (22,5 % de la parole transcrite)",
            "Copie retirée : 11",
            "Écho probable du prompt : 1",
            "… et 2 autres",
            "--quarantine",
        ] {
            assert!(pretty.contains(expected), "{expected} absent :\n{pretty}");
        }
        // Dix extraits au plus.
        assert!(pretty.contains("repeated_segment_sequence 11"));
        assert!(!pretty.contains("repeated_segment_sequence 12"));

        let mut json_output = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut json_output, true, &model, false)?;
        let json: serde_json::Value = serde_json::from_slice(&json_output.into_inner())?;
        assert_eq!(json["data"]["cleanup"]["copies_removed"], 11);
        assert_eq!(json["data"]["cleanup"]["pending_decision"], 1);
        Ok(())
    }

    #[test]
    fn the_summary_names_the_commands_that_settle_pending_removals()
    -> Result<(), Box<dyn std::error::Error>> {
        use nemo_core::TranscriptCleanupReport;

        let render = |pending_decision| -> Result<String, Box<dyn std::error::Error>> {
            let mut outcome = sample_outcome()?;
            outcome.cleanup = Some(TranscriptCleanupReport {
                policy: "decoding-artifacts-v2".to_owned(),
                transcribed_speech_ms: 600_000,
                copies_removed: 1,
                pending_decision,
                ..TranscriptCleanupReport::default()
            });
            let model = super::transcription_summary_presentation_model(&outcome)?;
            let mut pretty = Cursor::new(Vec::new());
            crate::cli::output::render_model_to(&mut pretty, false, &model, false)?;
            Ok(String::from_utf8(pretty.into_inner())?)
        };
        let pending = render(1)?;
        assert!(pending.contains("Décider les retraits en attente"), "{pending}");
        assert!(pending.contains("--quarantine"), "{pending}");
        assert!(pending.contains("transcript reconcile"), "{pending}");
        assert!(!render(0)?.contains("Décider les retraits en attente"));
        Ok(())
    }

    #[test]
    fn transcription_preview_exposes_confidence_speakers_and_is_bounded()
    -> Result<(), Box<dyn std::error::Error>> {
        let transcription = sample_transcription();
        assert_eq!(transcription_speaker_count(&transcription), 2);
        assert_eq!(
            transcription_confidence_summary(&transcription).as_deref(),
            Some("moyenne 92 % · renseignée pour 3/6 segments")
        );

        let mut model = PresentationModel::with_title("Aperçu audio");
        add_transcription_preview(&mut model, &transcription);
        let mut output = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut output, false, &model, false)?;
        let rendered = String::from_utf8(output.into_inner())?;
        assert!(rendered.contains("Professeur"));
        assert!(rendered.contains("Étudiant"));
        assert!(rendered.contains("92 %"));
        assert!(rendered.contains("1 segment(s) supplémentaire(s)"));
        assert!(rendered.contains('…'));
        assert!(!rendered.contains("segment de test 5"));
        Ok(())
    }

    #[test]
    fn transcript_show_and_text_export_include_segment_confidence()
    -> Result<(), Box<dyn std::error::Error>> {
        let draft = TranscriptionEditDraft {
            job_reference: "job-a".to_owned(),
            run_reference: "run-a".to_owned(),
            run_id: "run-id-a".to_owned(),
            material_id: "material-a".to_owned(),
            transcript_path: "transcripts/a.json".to_owned(),
            transcript_sha256: "sha256-a".to_owned(),
            parent_revision_id: None,
            detected_language: Some("fr".to_owned()),
            audio_duration_ms: Some(3_000),
            diagnostics: Vec::new(),
            segments: vec![TranscriptionSegmentEdit {
                start_ms: 1_000,
                end_ms: 2_000,
                text: "Une phrase avec confiance.".to_owned(),
                speaker_label: Some("Professeur".to_owned()),
                confidence: Some(0.91),
            }],
        };
        let model = transcript_presentation_model(&draft)?;
        let mut output = Cursor::new(Vec::new());
        crate::cli::output::render_model_to(&mut output, false, &model, false)?;
        let rendered = String::from_utf8(output.into_inner())?;
        assert!(rendered.contains("Confiance"));
        assert!(rendered.contains("91 %"));
        assert!(rendered.contains("Une phrase avec confiance."));

        let text = render_transcript(&draft, TranscriptFormat::Text)?;
        assert!(text.contains("confiance 91 %"));
        let srt = render_transcript(&draft, TranscriptFormat::Srt)?;
        assert!(!srt.contains("(confiance 91 %)"));
        let vtt = render_transcript(&draft, TranscriptFormat::Vtt)?;
        assert!(!vtt.contains("(confiance 91 %)"));
        Ok(())
    }

    #[test]
    fn the_recovery_listing_shows_the_start_date_in_the_common_format()
    -> Result<(), Box<dyn std::error::Error>> {
        let report = nemo_app::AudioCaptureRecoveryReport {
            candidates: vec![nemo_app::AudioCaptureRecoveryCandidate {
                capture_id: "c".to_owned(),
                manifest_state: "partial".to_owned(),
                artifact_kind: "wav".to_owned(),
                artifact_path: "a.wav".to_owned(),
                session_id: "s".to_owned(),
                session_title: "Séance".to_owned(),
                source_kind: "micro".to_owned(),
                started_at: "2026-12-23T06:04:50.109215347+00:00".to_owned(),
                device_name: "d".to_owned(),
                sample_rate_hz: 16_000,
                channels: 1,
                frames_recoverable: 1,
                duration_ms: 1,
                size_bytes: 1,
                job_reference: "j".to_owned(),
                job_state: None,
                recoverable: true,
                creator_alive: false,
                warning: None,
            }],
            issues: Vec::new(),
        };
        let model = recovery_report_presentation_model(&report)?;
        let text = serde_json::to_string(&model)?;
        let shown = super::super::format_instant_text("2026-12-23T06:04:50.109215347+00:00");
        assert!(!shown.contains("109215347"), "{shown}");
        assert!(text.contains(&format!("\"key\":\"Démarrée\",\"value\":\"{shown}\"")), "{text}");
        Ok(())
    }
}
