//! Vues de l'extraction PDF et des sorties de génération.

use super::*;

pub(crate) fn emit_pdf_extraction(
    json: bool,
    result: &nemo_app::PdfExtractionOutcome,
    exported_path: Option<&Path>,
    ocr: bool,
) -> Result<()> {
    let extraction = &result.extraction;
    let mut model = if let Some(path) = exported_path {
        let data = serde_json::json!({
            "status": "exported",
            "path": path.display().to_string(),
            "pages": extraction.pages.len(),
            "job_reference": result.job.id.short_ref(),
            "run_reference": result.run.id.short_ref(),
            "artifact_path": result.output_path,
        });
        presentation_from_data("Extraction PDF exportée", &data)?
    } else {
        presentation_from_data("Extraction PDF terminée", result)?
    };

    let mut kv = KeyValueGroup::new();
    if let Some(path) = exported_path {
        kv.add("Export", path.display().to_string());
    }
    kv.add(
        "Pages",
        format!(
            "{} (natif: {}, OCR: {}, mixtes: {}, OCR tentées: {}, images: {}, vides: {})",
            extraction.pages.len(),
            extraction.native_pages,
            extraction.ocr_pages,
            extraction.mixed_pages,
            extraction.ocr_attempted_pages,
            extraction.embedded_images_detected,
            extraction.empty_pages
        ),
    )
    .add("Job / run", format!("{} / {}", result.job.id.short_ref(), result.run.id.short_ref()))
    .add("Artefact Nemo", result.output_path.clone());
    model.add_key_values(kv);

    if !ocr && extraction.native_pages == 0 && extraction.ocr_pages == 0 {
        model.add_paragraph(format!(
            "Attention : aucune page ne contient de texte natif ; si ce PDF est un scan, relance avec `{}`.",
            crate::cli::hints::extract_with_ocr(&result.material_id.short_ref())
        ));
    }
    if exported_path.is_none() {
        model.add_paragraph(
            "Le texte complet est conservé dans l’artefact JSON et n’est pas réaffiché dans le terminal.",
        );
        model.add_paragraph(
            "Utilise --output FICHIER pour exporter du texte ou --open pour l’ouvrir.",
        );
    }
    emit_presentation(json, &model)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_build_output(
    json: bool,
    title: &str,
    data: &serde_json::Value,
    output_path: &Path,
    manifest_path: Option<&Path>,
    open_command: &str,
    build_record_path: &Path,
    run_ref: &str,
    review_revision: u64,
    theme_name: &str,
    opened: bool,
) -> Result<()> {
    let mut model =
        presentation_from_data(title, data)?.with_badge(PresentationBadge::success("OK"));
    let mut kv = KeyValueGroup::new();
    kv.add("Fichier", output_path.display().to_string());
    if let Some(manifest) = manifest_path {
        kv.add("Manifeste", manifest.display().to_string());
    }
    kv.add("Ouvrir", open_command.to_owned())
        .add("Catalogue", build_record_path.display().to_string())
        .add(
            "Détails",
            format!("Run {run_ref} · révision de revue {review_revision} · thème {theme_name}"),
        );
    if opened {
        kv.add("Application système", "ouvert");
    }
    model.add_key_values(kv);
    emit_presentation(json, &model)
}
