//! Extraction d'un PDF vers un artefact texte immuable, avec job et run traçables.

use super::*;

impl NemoApp {
    /// Extrait un PDF et conserve un artefact immuable, un job et un run traçables.
    pub fn extract_pdf(
        &self,
        reference: &str,
        ocr: bool,
        ocr_languages: &str,
    ) -> Result<PdfExtractionOutcome, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.extract_pdf_with_progress(
            reference,
            ocr,
            ocr_languages,
            &mut no_progress,
            |source_path, options| {
                nemo_docs::PdfExtractor::extract(source_path, options).map_err(AppError::from)
            },
        )
    }

    /// Cas d'usage typé d'extraction PDF.
    #[tracing::instrument(skip_all, fields(operation = "pdf.extract"))]
    pub fn extract_pdf_use_case(
        &self,
        input: &crate::ExtractPdfInput,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ApplicationResult<PdfExtractionOutcome>, AppError> {
        progress(ExecutionProgress::activity("Validation de la ressource PDF"));
        let outcome = self
            .extract_pdf_with_page_progress(
                &input.material_reference,
                input.ocr,
                &input.ocr_languages,
                progress,
                |source_path, options, on_page_progress| {
                    nemo_docs::PdfExtractor::extract_with_progress(
                        source_path,
                        options,
                        on_page_progress,
                    )
                    .map_err(AppError::from)
                },
            )
            .map_err(|error| match self.resolve_material(&input.material_reference) {
                // `nemo extract` : le remède nomme la ressource ; la préparation d'un
                // digest, qui passe par `extract_pdf`, a le sien (`--exclude`, `doc unlink`).
                Ok(material) => unusable_pdf_error(&material, error),
                Err(_) => error,
            })?;
        progress(ExecutionProgress::activity("Extraction PDF terminée et artefact enregistré"));
        Ok(ApplicationResult::ok(outcome))
    }

    #[cfg(test)]
    pub(super) fn extract_pdf_with<F>(
        &self,
        reference: &str,
        ocr: bool,
        ocr_languages: &str,
        extractor: F,
    ) -> Result<PdfExtractionOutcome, AppError>
    where
        F: FnOnce(
            &Path,
            nemo_docs::ExtractionOptions<'_>,
        ) -> Result<nemo_docs::ExtractionOutput, AppError>,
    {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.extract_pdf_with_progress(reference, ocr, ocr_languages, &mut no_progress, extractor)
    }

    pub(super) fn extract_pdf_with_progress<F>(
        &self,
        reference: &str,
        ocr: bool,
        ocr_languages: &str,
        progress: &mut ProgressCallback<'_>,
        extractor: F,
    ) -> Result<PdfExtractionOutcome, AppError>
    where
        F: FnOnce(
            &Path,
            nemo_docs::ExtractionOptions<'_>,
        ) -> Result<nemo_docs::ExtractionOutput, AppError>,
    {
        self.extract_pdf_with_page_progress(
            reference,
            ocr,
            ocr_languages,
            progress,
            |source_path, options, _on_page_progress| extractor(source_path, options),
        )
    }

    /// Pages à extraire : l'union des portions des séances liées ; le document
    /// entier si une séance l'utilise en entier ou si aucune séance n'est liée.
    pub(super) fn extraction_page_selection(
        &self,
        material_id: MaterialId,
    ) -> Result<Option<PageRanges>, AppError> {
        let links = self.repository.list_material_session_page_ranges(material_id)?;
        if links.is_empty() || links.iter().any(|(_, ranges)| ranges.is_none()) {
            return Ok(None);
        }
        Ok(PageRanges::union(links.iter().filter_map(|(_, ranges)| ranges.as_ref())))
    }

    pub(super) fn extract_pdf_with_page_progress<F>(
        &self,
        reference: &str,
        ocr: bool,
        ocr_languages: &str,
        progress: &mut ProgressCallback<'_>,
        extractor: F,
    ) -> Result<PdfExtractionOutcome, AppError>
    where
        F: FnOnce(
            &Path,
            nemo_docs::ExtractionOptions<'_>,
            &mut dyn FnMut(usize, usize) -> std::ops::ControlFlow<()>,
        ) -> Result<nemo_docs::ExtractionOutput, AppError>,
    {
        let _privacy = crate::privacy_lock::shared_or_refuse(&self.vault)?;
        let _activity = nemo_shutdown::activity("extraction PDF");
        let material = self.resolve_material(reference)?;
        self.ensure_operations_allowed(material.course_id)?;
        if material.media_kind != MediaKind::Pdf {
            return Err(CoreError::InvalidArgument(format!(
                "l'extraction PDF exige une ressource PDF (type détecté : {})",
                material.media_kind.label()
            ))
            .into());
        }
        let source_path = self.original_for(&material, OriginalUse::Extraction)?;
        verify_material_fingerprint(&material, &source_path, OriginalUse::Extraction)?;

        let material_directory = Path::new(&material.stored_path).parent().ok_or_else(|| {
            CoreError::Conflict("chemin de stockage de ressource invalide".to_owned())
        })?;
        let input_manifest_relative = material_directory.join("metadata.json");
        let input_manifest_path = input_manifest_relative.to_string_lossy().replace('\\', "/");
        // Tesseract peut être hors du PATH (installeur Windows) : le
        // chemin résolu par nemo-deps est passé explicitement.
        let tesseract = crate::external_resources::program_path(nemo_deps::ResourceId::Tesseract);
        // Seules les pages retenues par les séances liées sont lues et passées à l'OCR.
        let selection = self.extraction_page_selection(material.id)?;
        let selected_ranges = selection.as_ref().map(|ranges| {
            ranges.ranges().iter().map(|range| range.start..=range.end).collect::<Vec<_>>()
        });
        // Rendus de pages de l'OCR : dans la zone de travail du vault, balayée après un arrêt brutal.
        let ocr_scratch_root = self.vault.scratch_root("ocr");
        let options = nemo_docs::ExtractionOptions {
            ocr,
            ocr_languages,
            tesseract: &tesseract,
            pages: selected_ranges.as_deref(),
            scratch_root: Some(&ocr_scratch_root),
        };
        let selection_label = selection.as_ref().map(ToString::to_string);
        let run_options = serde_json::json!({
            "pages": selection_label,
            "ocr": options.ocr,
            "ocr_languages": options.ocr_languages,
            "ocr_strategy": nemo_docs::OCR_STRATEGY,
            "low_text_char_threshold": nemo_docs::MIN_NATIVE_TEXT_CHARS_FOR_PAGE_OCR,
            "source_sha256": material.sha256,
            "source_size_bytes": material.size_bytes,
        });
        let metadata = RunMetadata::new(
            nemo_docs::EXTRACTION_ENGINE_ID,
            None,
            None,
            run_options,
            None,
            input_manifest_path,
            Some("pdf-extraction-v2".to_owned()),
        )?;
        let job = self.create_processing_job(
            ProcessingTarget::Material(material.id),
            ProcessingJobType::Extraction,
        )?;
        let job_reference = job.id.short_ref();
        let run = self.start_processing_attempt(&job_reference, metadata)?;
        super::processing::report_processing_run_started(&run, progress);
        let run_directory = material_directory
            .join("derived")
            .join("extractions")
            .join(format!("run-{}", run.id.short_ref()));
        let output_relative = run_directory.join("extraction.json");
        let output_path = output_relative.to_string_lossy().replace('\\', "/");

        let processing_result =
            (|| -> Result<(nemo_docs::ExtractionOutput, String, u64), AppError> {
                self.update_processing_progress(&job_reference, ProcessingStage::Extract, 0.10)?;

                progress(ExecutionProgress::activity("Extraction PDF native/OCR en cours"));
                let mut progress_error = None;
                let mut extraction = {
                    let mut report_page_progress = |completed_pages: usize, total_pages: usize| {
                        let mut flow = std::ops::ControlFlow::Continue(());
                        let completed = completed_pages.min(total_pages.max(1));
                        let percent = 10_usize
                            .saturating_add(completed.saturating_mul(75) / total_pages.max(1))
                            .min(85);
                        let percent = u8::try_from(percent).unwrap_or(85);
                        if let Err(error) = self.update_processing_progress(
                            &job_reference,
                            ProcessingStage::Extract,
                            f64::from(percent) / 100.0,
                        ) {
                            // La mise à jour échoue sur un job annulé : l'extraction s'arrête là.
                            if self.processing_job_is_cancelled(&job_reference) {
                                flow = std::ops::ControlFlow::Break(());
                            } else if progress_error.is_none() {
                                progress_error = Some(error.to_string());
                            }
                        }
                        progress(ExecutionProgress::percentage(
                            percent,
                            format!("Extraction PDF · page {completed_pages}/{total_pages}"),
                        ));
                        flow
                    };
                    extractor(&source_path, options, &mut report_page_progress)?
                };
                if let Some(error) = progress_error {
                    progress(ExecutionProgress::activity(format!(
                        "Attention : progression PDF non enregistrée en base ({}) ; le traitement continue",
                        truncate_failure_message(&error),
                    )));
                }
                if extraction.pages.is_empty() {
                    return Err(CoreError::Conflict(
                        "l'extracteur PDF n'a renvoyé aucune page".to_owned(),
                    )
                    .into());
                }
                verify_material_fingerprint(&material, &source_path, OriginalUse::Extraction)?;
                // Ne pas inscrire un chemin absolu de la machine dans un artefact portable.
                extraction.source_path = material.stored_path.clone();

                self.update_processing_progress(&job_reference, ProcessingStage::Extract, 0.85)?;
                let artifact = serde_json::json!({
                    "schema_version": 2,
                    "artifact_kind": "pdf_extraction",
                    "material_id": material.id,
                    "source": {
                        "original_path": material.stored_path,
                        "sha256": material.sha256,
                        "size_bytes": material.size_bytes,
                    },
                    "engine": { "id": nemo_docs::EXTRACTION_ENGINE_ID },
                    "options": {
                        "pages": selection_label,
                        "ocr": options.ocr,
                        "ocr_languages": options.ocr_languages,
                        "ocr_strategy": nemo_docs::OCR_STRATEGY,
                        "low_text_char_threshold": nemo_docs::MIN_NATIVE_TEXT_CHARS_FOR_PAGE_OCR,
                    },
                    "extraction": extraction,
                });
                let bytes = serde_json::to_vec_pretty(&artifact).map_err(|error| {
                    CoreError::Persistence(format!("sérialisation de l'extraction PDF : {error}"))
                })?;
                let _persisting = nemo_shutdown::protect("enregistrement de l'extraction PDF");
                self.vault.write_atomic(&output_relative, &bytes)?;
                let output_absolute = self.vault.resolve_relative(&output_relative)?;
                let output_fingerprint = Vault::fingerprint_file(&output_absolute)?;

                self.update_processing_progress(&job_reference, ProcessingStage::Validate, 0.95)?;
                const MAX_INDEXED_EXTRACTION_BYTES: usize = 2 * 1024 * 1024;
                let text_size = extraction.pages.iter().fold(0_usize, |total, page| {
                    total.saturating_add(page.text.len().saturating_add(1))
                });
                let title = format!("Extraction PDF — {}", material.original_name);
                let mut search_content = format!("{title}\n");
                if text_size <= MAX_INDEXED_EXTRACTION_BYTES {
                    for page in &extraction.pages {
                        search_content.push_str("page ");
                        search_content.push_str(&page.page_number.to_string());
                        search_content.push('\n');
                        search_content.push_str(&page.text);
                        search_content.push('\n');
                    }
                } else {
                    search_content.push_str("contenu extrait volumineux non indexé intégralement");
                }
                // Une seule extraction par ressource reste cherchable : la dernière.
                self.search_repository.replace_run_documents(
                    "extraction",
                    &material.id.to_string(),
                    &run.id.to_string(),
                    &title,
                    &search_content,
                )?;

                Ok((extraction, output_fingerprint.sha256, output_fingerprint.size_bytes))
            })();

        let (extraction, output_sha256, output_size_bytes) = match processing_result {
            Ok(result) => result,
            Err(error) => {
                let _remove_output = self.vault.remove_file(&output_relative);
                let _remove_directory = self.vault.remove_empty_directory(&run_directory);
                if self.processing_job_is_cancelled(&job_reference) {
                    return Err(Self::cancelled_processing_error());
                }
                let failure_message = truncate_failure_message(&error.to_string());
                if nemo_shutdown::token().is_requested() {
                    self.interrupt_after_shutdown(&job_reference, &failure_message)?;
                    return Err(error);
                }
                self.fail_processing_job(
                    &job_reference,
                    "pdf_extraction_failed",
                    &failure_message,
                )?;
                return Err(error);
            }
        };

        progress(ExecutionProgress::percentage(100, "Extraction PDF validée et indexée"));
        let completed_job = self.succeed_processing_job(
            &job_reference,
            Some(output_path.clone()),
            RunValidationState::Valid,
        )?;
        let completed_run =
            self.repository.list_processing_runs(completed_job.id)?.into_iter().last().ok_or_else(
                || {
                    CoreError::Conflict(
                        "run d'extraction PDF introuvable après finalisation".to_owned(),
                    )
                },
            )?;

        Ok(PdfExtractionOutcome {
            material_id: material.id,
            job: completed_job,
            run: completed_run,
            output_path,
            output_sha256,
            output_size_bytes,
            extraction,
        })
    }
}

/// Un PDF protégé, vide ou abîmé ne s'extrait pas : l'erreur dit lequel des trois
/// et quoi faire du fichier avant de le réimporter (réimporter le même échouerait
/// de nouveau), avec la référence de la ressource. Les autres échecs gardent leur
/// message.
fn unusable_pdf_error(material: &Material, error: AppError) -> AppError {
    let problem = match &error {
        AppError::Document(document_error) => document_error.unusable_pdf_problem(),
        _ => None,
    };
    let Some(problem) = problem else { return error };
    let (name, cause, advice) = (&material.original_name, problem.cause(), problem.file_advice());
    let reference = material.id.short_ref();
    CoreError::Conflict(format!(
        "le PDF `{name}` ne peut pas être extrait : {cause} ; {advice}, puis remplace ce document : retire-le avec `nemo doc remove {reference} --yes` et importe la copie avec `nemo ingest add <fichier> --source <type>`"
    ))
    .into()
}

#[cfg(test)]
mod unusable_pdf_tests {
    use super::*;

    #[test]
    fn the_remedy_depends_on_the_cause_and_names_the_resource()
    -> Result<(), Box<dyn std::error::Error>> {
        let material = nemo_domain::Material::new(
            nemo_domain::CourseId::new(),
            nemo_domain::SourceKind::PersonalNote,
            nemo_domain::MediaKind::Pdf,
            "scan.pdf",
            "sources/scan.pdf",
            "a".repeat(64),
            5,
            serde_json::json!({}),
        )?;
        let reference = material.id.short_ref();
        let wrapped = |message: &str| {
            unusable_pdf_error(
                &material,
                AppError::Document(nemo_docs::DocumentError::ToolFailed {
                    tool: "pdftotext",
                    message: message.to_owned(),
                }),
            )
            .to_string()
        };
        let protected = wrapped("Command Line Error: Incorrect password");
        assert!(protected.contains("sans mot de passe"), "{protected}");
        assert!(!protected.contains("copie saine"), "{protected}");
        assert!(protected.contains(&format!("nemo doc remove {reference} --yes")), "{protected}");
        assert!(!protected.contains("<référence>"), "{protected}");
        let damaged = wrapped("Syntax Error: boom");
        assert!(damaged.contains("copie saine"), "{damaged}");
        let stuck = wrapped("le processus garde sa sortie ouverte");
        assert!(stuck.contains("garde sa sortie ouverte") && !stuck.contains("nemo doc remove"));
        Ok(())
    }
}
