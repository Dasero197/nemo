//! Vues des périphériques, ressources et analyses audio.

use super::*;

pub(crate) fn emit_audio_devices(
    json: bool,
    devices: &[nemo_core::AudioInputDevice],
) -> Result<()> {
    let mut model = presentation_from_data("Périphériques audio", devices)?;
    if devices.is_empty() {
        model.add_paragraph("Aucun périphérique d'entrée audio détecté.");
    } else {
        let mut table =
            PresentationTable::new(["#", "Périphérique", "Défaut", "ID", "Configuration"]);
        for (index, device) in devices.iter().enumerate() {
            let configuration = device.default_config.as_ref().map_or_else(
                || device.configuration_error.clone().unwrap_or_else(|| "indisponible".to_owned()),
                |config| {
                    format!(
                        "{} Hz · {} canal(aux) · {}",
                        config.sample_rate_hz, config.channels, config.sample_format
                    )
                },
            );
            table.add_row([
                (index + 1).to_string(),
                device.name.clone(),
                if device.is_default { "Oui" } else { "Non" }.to_owned(),
                device.id.clone().unwrap_or_else(|| "indisponible".to_owned()),
                configuration,
            ]);
        }
        model.add_table(table);
    }
    emit_presentation(json, &model)
}

/// Format du fichier d'une ressource audio : son extension (`wav`, `mp3`...), à défaut
/// le type de média.
fn audio_file_format(material: &nemo_domain::Material) -> String {
    Path::new(&material.original_name)
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .map_or_else(|| material.media_kind.label().to_owned(), str::to_lowercase)
}

pub(crate) fn emit_audio_resources(
    json: bool,
    resources: &[nemo_app::AudioResourceSummary],
) -> Result<()> {
    let mut model = presentation_from_data("Ressources audio", resources)?;
    if resources.is_empty() {
        model.add_paragraph("Aucune ressource audio trouvée.");
    } else {
        let mut table = PresentationTable::new(["Réf.", "Nom", "Format", "Taille", "Séances"]);
        for entry in resources {
            table.add_row([
                entry.material.id.short_ref(),
                entry.material.original_name.clone(),
                audio_file_format(&entry.material),
                format_size_bytes(entry.material.size_bytes),
                entry.session_ids.len().to_string(),
            ]);
        }
        model.add_table(table);
    }
    emit_presentation(json, &model)
}

pub(crate) fn emit_audio_inspect_outcome(
    json: bool,
    outcome: &nemo_app::AudioInspectOutcome,
) -> Result<()> {
    emit_presentation(json, &audio_inspect_model("Inspection audio", outcome, &[])?)
}

/// `nemo audio show` : l'inspection et les traitements enregistrés de la ressource.
pub(crate) fn emit_audio_show(
    json: bool,
    outcome: &nemo_app::AudioInspectOutcome,
    jobs: &[nemo_domain::ProcessingJob],
) -> Result<()> {
    emit_presentation(json, &audio_inspect_model("Ressource audio", outcome, jobs)?)
}

fn audio_inspect_model(
    title: &str,
    outcome: &nemo_app::AudioInspectOutcome,
    jobs: &[nemo_domain::ProcessingJob],
) -> Result<PresentationModel> {
    let mut model = presentation_from_data(title, outcome)?;
    let mut kv = KeyValueGroup::new();
    kv.add("Ressource", outcome.material_id.short_ref())
        .add("Nom", outcome.original_name.clone())
        .add("Format", outcome.inspection.format_name.clone())
        .add("Durée", format_duration_ms(outcome.inspection.duration_ms))
        .add("Taille", format_size_bytes(outcome.inspection.size_bytes))
        .add("Flux audio", outcome.inspection.audio_streams.len().to_string());
    model.add_key_values(kv);
    if !outcome.inspection.audio_streams.is_empty() {
        let mut table = PresentationTable::new([
            "Flux",
            "Codec",
            "Fréquence",
            "Canaux",
            "Disposition",
            "Échantillons",
            "Débit",
        ]);
        for stream in &outcome.inspection.audio_streams {
            table.add_row([
                stream.stream_index.to_string(),
                stream.codec_name.clone(),
                format!("{} Hz", format_count(u64::from(stream.sample_rate_hz))),
                stream.channels.to_string(),
                stream.channel_layout.clone().unwrap_or_else(|| "—".to_owned()),
                stream.sample_format.clone().unwrap_or_else(|| "—".to_owned()),
                stream.bit_rate_bps.map_or_else(
                    || "—".to_owned(),
                    |rate| format!("{} kbit/s", format_count(rate / 1_000)),
                ),
            ]);
        }
        model.add_table(table);
    }
    if !jobs.is_empty() {
        model.add_heading("Traitements");
        let mut table =
            PresentationTable::new(["Réf.", "Type", "État", "Début"]).with_status_columns([2]);
        for job in jobs {
            table.add_row([
                job.id.short_ref(),
                job.job_type.label().to_owned(),
                job.state.label().to_owned(),
                job.started_at.unwrap_or(job.created_at).format("%Y-%m-%d %H:%M UTC").to_string(),
            ]);
        }
        model.add_table(table);
    }
    Ok(model)
}

pub(crate) fn emit_audio_normalize_outcome(
    json: bool,
    outcome: &nemo_app::AudioNormalizationOutcome,
) -> Result<()> {
    let mut model = presentation_from_data("Normalisation audio terminée", outcome)?
        .with_badge(PresentationBadge::success("OK"));
    let mut kv = KeyValueGroup::new();
    kv.add("Ressource", outcome.material_id.short_ref())
        .add("Sortie", outcome.output_path.clone())
        .add(
            "Job / run",
            format!("{} · {}", outcome.job.id.short_ref(), outcome.run.id.short_ref()),
        );
    model.add_key_values(kv);
    emit_presentation(json, &model)
}
