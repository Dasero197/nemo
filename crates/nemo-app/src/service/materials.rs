//! Indexation et gestion des ressources documentaires.

use super::*;

impl NemoApp {
    /// Interroge directement l'index plein texte, pour vérifier l'indexation dans les tests.
    #[cfg(test)]
    pub(crate) fn find(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>, AppError> {
        Ok(self.search_repository.search_documents(query, limit)?)
    }

    /// Réindexe les ressources présentes dans le vault, puis reconstruit la projection FTS5.
    /// Cette commande permet aussi d'ajouter à l'index les ressources importées avant la Phase 1.
    pub fn rebuild_search_index(&self) -> Result<usize, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.rebuild_search_index_with_progress(&mut no_progress)
    }

    /// Reconstruit l'index en signalant l'avancement sans modifier la sémantique de l'indexation.
    pub fn rebuild_search_index_with_progress(
        &self,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<usize, AppError> {
        let _activity = nemo_shutdown::activity("reconstruction de l'index de recherche");
        let shutdown = nemo_shutdown::token();
        let materials = self.repository.list_materials(None)?;
        let total = materials.len();
        for (index, material) in materials.iter().enumerate() {
            if shutdown.is_requested() {
                // Chaque document est indexé dans sa propre transaction : l'index
                // reste cohérent et `nemo index rebuild` le complète plus tard.
                return Err(CoreError::Conflict(
                    "arrêt demandé : reconstruction de l'index interrompue".to_owned(),
                )
                .into());
            }
            let stored_path = self.vault.resolve_relative(&material.stored_path)?;
            self.index_material(material, &stored_path)?;
            let percent = u8::try_from(
                (index + 1).saturating_mul(90).checked_div(total).unwrap_or(90).min(90),
            )
            .unwrap_or(90);
            progress(ExecutionProgress::percentage(
                percent,
                format!("Indexation de {} ({}/{})", material.original_name, index + 1, total),
            ));
        }
        let indexed = self.search_repository.rebuild_search_index()?;
        progress(ExecutionProgress::percentage(100, "Index de recherche reconstruit"));
        Ok(indexed)
    }

    /// Cas d'usage typé de reconstruction complète de l'index local.
    #[tracing::instrument(skip_all, fields(operation = "search.rebuild"))]
    pub fn rebuild_search_index_use_case(
        &self,
        _input: &crate::RebuildSearchIndexInput,
    ) -> Result<ApplicationResult<usize>, AppError> {
        self.rebuild_search_index().map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de reconstruction avec événements de progression.
    #[tracing::instrument(skip_all, fields(operation = "search.rebuild"))]
    pub fn rebuild_search_index_use_case_with_progress(
        &self,
        _input: &crate::RebuildSearchIndexInput,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ApplicationResult<usize>, AppError> {
        progress(ExecutionProgress::activity("Préparation de l'index de recherche"));
        self.rebuild_search_index_with_progress(progress).map(ApplicationResult::ok)
    }

    pub(super) fn index_material(
        &self,
        material: &Material,
        stored_path: &Path,
    ) -> Result<(), AppError> {
        const MAX_INDEXED_TEXT_BYTES: u64 = 2 * 1024 * 1024;
        let mut content = format!(
            "{}\n{}\n{}",
            material.original_name,
            material.source_kind.as_str(),
            material.media_kind.as_str(),
        );
        if material.media_kind == MediaKind::Text && material.size_bytes <= MAX_INDEXED_TEXT_BYTES {
            let bytes = std::fs::read(stored_path).map_err(|error| {
                CoreError::Persistence(format!("lecture du texte à indexer : {error}"))
            })?;
            if let Ok(text) = std::str::from_utf8(&bytes) {
                content.push('\n');
                content.push_str(text);
            }
        }
        self.search_repository.index_document(
            "material",
            &material.id.to_string(),
            &material.original_name,
            &content,
        )?;
        Ok(())
    }

    /// Liste les ressources globales, d'un cours ou d'une séance.
    pub fn list_materials(
        &self,
        course_reference: Option<&str>,
        session_reference: Option<&str>,
    ) -> Result<Vec<Material>, AppError> {
        match (course_reference, session_reference) {
            (Some(_), Some(_)) => Err(CoreError::Conflict(
                "utilise --course ou --session, pas les deux simultanément".to_owned(),
            )
            .into()),
            (Some(reference), None) => {
                Ok(self.repository.list_materials(Some(self.resolve_course(reference)?.id))?)
            }
            (None, Some(reference)) => {
                Ok(self.repository.list_session_materials(self.resolve_session(reference)?.id)?)
            }
            (None, None) => Ok(self.repository.list_materials(None)?),
        }
    }

    /// Liste les ressources archivées sans les mélanger au catalogue actif.
    pub fn list_archived_materials(
        &self,
        course_reference: Option<&str>,
        session_reference: Option<&str>,
    ) -> Result<Vec<Material>, AppError> {
        match (course_reference, session_reference) {
            (Some(_), Some(_)) => Err(CoreError::Conflict(
                "utilise --course ou --session, pas les deux simultanément".to_owned(),
            )
            .into()),
            (Some(reference), None) => Ok(self
                .repository
                .list_archived_materials(Some(self.resolve_course(reference)?.id), None)?),
            (None, Some(reference)) => Ok(self
                .repository
                .list_archived_materials(None, Some(self.resolve_session(reference)?.id))?),
            (None, None) => Ok(self.repository.list_archived_materials(None, None)?),
        }
    }

    /// Cas d'usage typé de consultation des ressources archivées.
    #[tracing::instrument(skip_all, fields(operation = "materials.list_archived_materials"))]
    pub fn list_archived_materials_use_case(
        &self,
        input: &crate::ListArchivedMaterialsInput,
    ) -> Result<ApplicationResult<Vec<Material>>, AppError> {
        self.list_archived_materials(
            input.course_reference.as_deref(),
            input.session_reference.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de consultation des ressources.
    #[tracing::instrument(skip_all, fields(operation = "materials.list_materials"))]
    pub fn list_materials_use_case(
        &self,
        input: &crate::ListMaterialsInput,
    ) -> Result<ApplicationResult<Vec<Material>>, AppError> {
        self.list_materials(input.course_reference.as_deref(), input.session_reference.as_deref())
            .map(ApplicationResult::ok)
    }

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
        let outcome = self.extract_pdf_with_page_progress(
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
        )?;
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

    fn extract_pdf_with_page_progress<F>(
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
            &mut dyn FnMut(usize, usize),
        ) -> Result<nemo_docs::ExtractionOutput, AppError>,
    {
        let _activity = nemo_shutdown::activity("extraction PDF");
        let material = self.resolve_material(reference)?;
        if material.media_kind != MediaKind::Pdf {
            return Err(CoreError::Conflict(format!(
                "l'extraction PDF exige une ressource PDF (type détecté : {:?})",
                material.media_kind
            ))
            .into());
        }
        let source_path = self.vault.resolve_relative(&material.stored_path)?;
        verify_material_fingerprint(&material, &source_path)?;

        let material_directory = Path::new(&material.stored_path).parent().ok_or_else(|| {
            CoreError::Conflict("chemin de stockage de ressource invalide".to_owned())
        })?;
        let input_manifest_relative = material_directory.join("metadata.json");
        let input_manifest_path = input_manifest_relative.to_string_lossy().replace('\\', "/");
        // Tesseract peut être hors du PATH (installeur Windows) : le
        // chemin résolu par nemo-deps est passé explicitement.
        let tesseract = crate::external_resources::program_path(nemo_deps::ResourceId::Tesseract);
        let options = nemo_docs::ExtractionOptions { ocr, ocr_languages, tesseract: &tesseract };
        let run_options = serde_json::json!({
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
                self.vault.ensure_directory(&run_directory)?;
                self.update_processing_progress(&job_reference, ProcessingStage::Extract, 0.10)?;

                progress(ExecutionProgress::activity("Extraction PDF native/OCR en cours"));
                let mut progress_error = None;
                let mut extraction = {
                    let mut report_page_progress = |completed_pages: usize, total_pages: usize| {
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
                            if progress_error.is_none() {
                                progress_error = Some(error.to_string());
                            }
                        }
                        progress(ExecutionProgress::percentage(
                            percent,
                            format!("Extraction PDF · page {completed_pages}/{total_pages}"),
                        ));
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
                verify_material_fingerprint(&material, &source_path)?;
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
                let mut search_content = format!(
                    "{}\n{}\n{}\n",
                    title,
                    material.source_kind.as_str(),
                    material.media_kind.as_str(),
                );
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
                self.search_repository.index_document(
                    "extraction",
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

    /// Résout une ressource par ID/préfixe ou nom d'origine unique.
    pub fn show_material(&self, reference: &str) -> Result<Material, AppError> {
        self.resolve_material(reference)
    }

    /// Cas d'usage typé de consultation d'une ressource.
    #[tracing::instrument(skip_all, fields(operation = "materials.show_material"))]
    pub fn show_material_use_case(
        &self,
        input: &crate::ShowMaterialInput,
    ) -> Result<ApplicationResult<Material>, AppError> {
        self.show_material(&input.material_reference).map(ApplicationResult::ok)
    }

    /// Lie une ressource existante à une ou plusieurs séances de son cours.
    pub fn link_material(
        &self,
        material_reference: &str,
        session_references: &[String],
    ) -> Result<usize, AppError> {
        let material = self.resolve_material(material_reference)?;
        let sessions = session_references
            .iter()
            .map(|reference| self.resolve_session(reference).map(|session| session.id))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(self.repository.link_material_to_sessions(material.id, &sessions)?)
    }

    /// Retire une association sans supprimer la ressource ni son fichier original.
    pub fn unlink_material(
        &self,
        material_reference: &str,
        session_reference: &str,
    ) -> Result<(), AppError> {
        let material = self.resolve_material(material_reference)?;
        let session = self.resolve_session(session_reference)?;
        self.repository.unlink_material_from_session(material.id, session.id)?;
        Ok(())
    }

    /// Retire une ressource du catalogue actif tout en conservant preuves, runs et artefacts.
    pub fn remove_material(&self, material_reference: &str) -> Result<Material, AppError> {
        let material = self.resolve_material(material_reference)?;
        let source_path = self.vault.resolve_relative(&material.stored_path)?;
        let source_fingerprint = Vault::fingerprint_file(&source_path)?;
        if source_fingerprint.sha256 != material.sha256
            || source_fingerprint.size_bytes != material.size_bytes
        {
            return Err(CoreError::Conflict(
                "la ressource a changé depuis son import ; suppression refusée pour éviter une perte accidentelle".to_owned(),
            ).into());
        }
        let archived_at = Utc::now();
        if !self.repository.archive_material(material.id, &archived_at)? {
            return Err(CoreError::NotFound {
                entity: "ressource",
                reference: material_reference.to_owned(),
            }
            .into());
        }
        // Le fichier source est retiré, mais metadata.json et derived/ restent disponibles
        // pour inspecter les tentatives historiques et leurs artefacts.
        self.vault.remove_file(Path::new(&material.stored_path))?;
        let mut archived = material;
        archived.archived_at = Some(archived_at);
        Ok(archived)
    }

    // ─── Wrappers typés — ressources ─────────────────────────────────────────

    /// Cas d'usage typé de liaison d'une ressource à une ou plusieurs séances.
    #[tracing::instrument(skip_all, fields(operation = "materials.link_material"))]
    pub fn link_material_use_case(
        &self,
        input: &crate::LinkMaterialInput,
    ) -> Result<ApplicationResult<usize>, AppError> {
        self.link_material(&input.material_reference, &input.session_references)
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de retrait d'une association ressource ↔ séance.
    #[tracing::instrument(skip_all, fields(operation = "materials.unlink_material"))]
    pub fn unlink_material_use_case(
        &self,
        input: &crate::UnlinkMaterialInput,
    ) -> Result<ApplicationResult<()>, AppError> {
        self.unlink_material(&input.material_reference, &input.session_reference)
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de retrait d'une ressource avec conservation de l'historique.
    #[tracing::instrument(skip_all, fields(operation = "materials.remove_material"))]
    pub fn remove_material_use_case(
        &self,
        input: &crate::RemoveMaterialInput,
    ) -> Result<ApplicationResult<Material>, AppError> {
        self.remove_material(&input.material_reference).map(ApplicationResult::ok)
    }
}
