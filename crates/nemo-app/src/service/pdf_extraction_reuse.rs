//! Réutilisation d'une extraction PDF déjà persistée lors de la préparation du paquet Digest.

use super::*;
use serde::Deserialize;

const MAX_PDF_EXTRACTION_ARTIFACT_BYTES: u64 = 128 * 1024 * 1024;
const PDF_EXTRACTION_SCHEMA_VERSION: u32 = 2;
const PDF_EXTRACTION_RUN_SCHEMA_VERSION: &str = "pdf-extraction-v2";

#[derive(Debug, Deserialize)]
struct StoredPdfExtractionArtifact {
    schema_version: u32,
    artifact_kind: String,
    material_id: String,
    source: StoredPdfExtractionSource,
    engine: StoredPdfExtractionEngine,
    options: StoredPdfExtractionOptions,
    extraction: nemo_docs::ExtractionOutput,
}

#[derive(Debug, Deserialize)]
struct StoredPdfExtractionSource {
    original_path: String,
    sha256: String,
    size_bytes: u64,
}

#[derive(Debug, Deserialize)]
struct StoredPdfExtractionEngine {
    id: String,
}

#[derive(Debug, Deserialize)]
struct StoredPdfExtractionOptions {
    ocr: bool,
    ocr_languages: String,
    ocr_strategy: String,
    low_text_char_threshold: usize,
}

impl NemoApp {
    /// Réutilise la dernière extraction PDF validée si elle correspond toujours à l'original.
    /// Une extraction OCR déjà persistée reste utilisable même si `digest prepare`
    /// n'active pas lui-même l'OCR : le paquet doit consommer le contenu effectivement extrait.
    pub(super) fn load_reusable_pdf_extraction(
        &self,
        material: &nemo_domain::Material,
        requested_ocr: bool,
        requested_languages: &str,
    ) -> Result<Option<nemo_docs::ExtractionOutput>, AppError> {
        let jobs = self.repository.list_processing_jobs_for_target(
            nemo_domain::ProcessingTarget::Material(material.id),
            ProcessingJobType::Extraction,
            100,
        )?;
        let material_directory = Path::new(&material.stored_path)
            .parent()
            .ok_or_else(|| CoreError::Conflict("le chemin de stockage du PDF est invalide ; lance `nemo doctor` pour le diagnostiquer".to_owned()))?;
        let expected_extractions_directory = material_directory.join("derived").join("extractions");
        let required_pages = self.extraction_page_selection(material.id)?;

        for job in jobs {
            if job.state != JobState::Succeeded {
                continue;
            }
            let runs = self.repository.list_processing_runs(job.id)?;
            for run in runs.into_iter().rev() {
                if run.state != nemo_domain::ProcessingRunState::Succeeded
                    || run.validation_state != RunValidationState::Valid
                    || run.engine != nemo_docs::EXTRACTION_ENGINE_ID
                    || run.schema_version.as_deref() != Some(PDF_EXTRACTION_RUN_SCHEMA_VERSION)
                {
                    continue;
                }
                let Some(output_path) = run.output_path.as_deref() else {
                    continue;
                };
                let relative_output = Path::new(output_path);
                let Some(run_directory) = relative_output.parent() else {
                    continue;
                };
                let is_expected_run_directory = run_directory.parent()
                    == Some(expected_extractions_directory.as_path())
                    && run_directory
                        .file_name()
                        .is_some_and(|name| name.to_string_lossy().starts_with("run-"))
                    && relative_output.file_name().is_some_and(|name| name == "extraction.json");
                if !is_expected_run_directory {
                    continue;
                }

                let absolute_output = match self.vault.resolve_relative(output_path) {
                    Ok(path) => path,
                    Err(error) => {
                        tracing::warn!(
                            processing_run_id = %run.id,
                            error = %error,
                            "artefact d'extraction PDF persistant inaccessible ; nouvelle extraction nécessaire"
                        );
                        continue;
                    }
                };
                let bytes = match read_regular_file_limited(
                    &absolute_output,
                    MAX_PDF_EXTRACTION_ARTIFACT_BYTES,
                ) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        tracing::warn!(
                            processing_run_id = %run.id,
                            error = %error,
                            "artefact d'extraction PDF persistant illisible ; nouvelle extraction nécessaire"
                        );
                        continue;
                    }
                };
                let artifact = match serde_json::from_slice::<StoredPdfExtractionArtifact>(&bytes) {
                    Ok(artifact) => artifact,
                    Err(error) => {
                        tracing::warn!(
                            processing_run_id = %run.id,
                            error = %error,
                            "artefact d'extraction PDF persistant invalide ; nouvelle extraction nécessaire"
                        );
                        continue;
                    }
                };

                let artifact_matches_material = artifact.schema_version
                    == PDF_EXTRACTION_SCHEMA_VERSION
                    && artifact.artifact_kind == "pdf_extraction"
                    && artifact.material_id == material.id.to_string()
                    && artifact.source.original_path == material.stored_path
                    && artifact.source.sha256 == material.sha256
                    && artifact.source.size_bytes == material.size_bytes
                    && artifact.engine.id == nemo_docs::EXTRACTION_ENGINE_ID
                    && artifact.extraction.source_path == material.stored_path
                    && artifact.extraction.pages.iter().any(|page| !page.text.trim().is_empty())
                    && artifact.options.ocr_strategy == nemo_docs::OCR_STRATEGY
                    && artifact.options.low_text_char_threshold
                        == nemo_docs::MIN_NATIVE_TEXT_CHARS_FOR_PAGE_OCR
                    && run.options.get("source_sha256").and_then(serde_json::Value::as_str)
                        == Some(material.sha256.as_str())
                    && run.options.get("source_size_bytes").and_then(serde_json::Value::as_u64)
                        == Some(material.size_bytes)
                    && run.options.get("ocr").and_then(serde_json::Value::as_bool)
                        == Some(artifact.options.ocr)
                    && run.options.get("ocr_languages").and_then(serde_json::Value::as_str)
                        == Some(artifact.options.ocr_languages.as_str())
                    && run.options.get("ocr_strategy").and_then(serde_json::Value::as_str)
                        == Some(artifact.options.ocr_strategy.as_str())
                    && run
                        .options
                        .get("low_text_char_threshold")
                        .and_then(serde_json::Value::as_u64)
                        == u64::try_from(artifact.options.low_text_char_threshold).ok();
                let artifact_satisfies_ocr = !requested_ocr
                    || (artifact.options.ocr
                        && artifact.options.ocr_languages == requested_languages);
                // Une extraction partielle ne sert que si elle couvre les pages demandées.
                let artifact_pages = artifact
                    .extraction
                    .selected_pages
                    .as_ref()
                    .and_then(|spans| PageRanges::from_spans(spans));
                let artifact_satisfies_pages =
                    match (&artifact.extraction.selected_pages, &required_pages) {
                        (None, _) => true,
                        (Some(_), None) => false,
                        (Some(_), Some(required)) => {
                            artifact_pages.as_ref().is_some_and(|pages| pages.covers(required))
                        }
                    };
                if !artifact_matches_material
                    || !artifact_satisfies_ocr
                    || !artifact_satisfies_pages
                {
                    continue;
                }

                tracing::info!(
                    material_id = %material.id,
                    processing_job_id = %job.id,
                    processing_run_id = %run.id,
                    ocr_pages = artifact.extraction.ocr_pages,
                    native_pages = artifact.extraction.native_pages,
                    "réutilisation de l'extraction PDF persistée pour la préparation du digest"
                );
                return Ok(Some(artifact.extraction));
            }
        }
        Ok(None)
    }
}
