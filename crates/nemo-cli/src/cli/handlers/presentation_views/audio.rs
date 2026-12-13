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

pub(crate) fn emit_audio_resources(
    json: bool,
    resources: &[nemo_app::AudioResourceSummary],
) -> Result<()> {
    let mut model = presentation_from_data("Ressources audio", resources)?;
    if resources.is_empty() {
        model.add_paragraph("Aucune ressource audio trouvée.");
    } else {
        let mut table = PresentationTable::new(["ID", "Nom", "Format", "Chemin", "Séances"])
            .with_status_columns([1]);
        for entry in resources {
            table.add_row([
                entry.material.id.short_ref(),
                entry.material.original_name.clone(),
                entry.material.media_kind.to_string(),
                entry.material.stored_path.clone(),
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
    let mut model = presentation_from_data("Inspection audio", outcome)?;
    let mut kv = KeyValueGroup::new();
    kv.add("Ressource", outcome.material_id.short_ref())
        .add("Nom", outcome.original_name.clone())
        .add("Format", outcome.inspection.format_name.clone())
        .add("Durée", format_duration_ms(outcome.inspection.duration_ms))
        .add("Taille", format_size_bytes(outcome.inspection.size_bytes))
        .add("Flux audio", outcome.inspection.audio_streams.len().to_string());
    model.add_key_values(kv);
    emit_presentation(json, &model)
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
