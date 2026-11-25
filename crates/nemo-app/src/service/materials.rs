//! Recherche, indexation et gestion des ressources documentaires.

use super::*;

impl NemoApp {
    /// Recherche dans les contenus textuels indexés localement par FTS5.
    pub fn find(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>, AppError> {
        Ok(self.search_repository.search_documents(query, limit)?)
    }

    /// Réindexe les ressources présentes dans le vault, puis reconstruit la projection FTS5.
    /// Cette commande permet aussi d'ajouter à l'index les ressources importées avant la Phase 1.
    pub fn rebuild_search_index(&self) -> Result<usize, AppError> {
        let materials = self.repository.list_materials(None)?;
        for material in &materials {
            let stored_path = self.vault.resolve_relative(&material.stored_path)?;
            self.index_material(material, &stored_path)?;
        }
        Ok(self.search_repository.rebuild_search_index()?)
    }

    pub(super) fn index_material(&self, material: &Material, stored_path: &Path) -> Result<(), AppError> {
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

    /// Extrait un PDF et conserve un artefact immuable, un job et un run traçables.
    pub fn extract_pdf(
        &self,
        reference: &str,
        ocr: bool,
        ocr_languages: &'static str,
    ) -> Result<PdfExtractionOutcome, AppError> {
        self.extract_pdf_with(reference, ocr, ocr_languages, |source_path, options| {
            nemo_docs::PdfExtractor::extract(source_path, options).map_err(AppError::from)
        })
    }

    pub(super) fn extract_pdf_with<F>(
        &self,
        reference: &str,
        ocr: bool,
        ocr_languages: &'static str,
        extractor: F,
    ) -> Result<PdfExtractionOutcome, AppError>
    where
        F: FnOnce(
            &Path,
            nemo_docs::ExtractionOptions,
        ) -> Result<nemo_docs::ExtractionOutput, AppError>,
    {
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
        let options = nemo_docs::ExtractionOptions { ocr, ocr_languages };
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

                let mut extraction = extractor(&source_path, options)?;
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
                self.fail_processing_job(
                    &job_reference,
                    "pdf_extraction_failed",
                    &failure_message,
                )?;
                return Err(error);
            }
        };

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

    /// Supprime définitivement une ressource du catalogue, ses liens et ses dérivées locales.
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
        if !self.repository.delete_material(material.id)? {
            return Err(CoreError::NotFound {
                entity: "ressource",
                reference: material_reference.to_owned(),
            }
            .into());
        }

        let material_directory = source_path.parent().ok_or_else(|| {
            CoreError::Conflict("chemin de ressource sans dossier parent".to_owned())
        })?;
        if material_directory == self.vault.root() {
            return Err(CoreError::Conflict(
                "chemin de ressource trop proche de la racine du vault ; suppression refusée"
                    .to_owned(),
            )
            .into());
        }
        if fs::symlink_metadata(material_directory).is_ok_and(|metadata| metadata.is_dir())
            && !fs::symlink_metadata(material_directory)
                .is_ok_and(|metadata| metadata.file_type().is_symlink())
        {
            fs::remove_dir_all(material_directory).map_err(|error| {
                CoreError::Persistence(format!(
                    "ressource retirée du catalogue, mais nettoyage du dossier {} impossible : {}",
                    material_directory.display(),
                    error,
                ))
            })?;
        }
        Ok(material)
    }

    // ─── Wrappers typés — ressources ─────────────────────────────────────────

    /// Cas d'usage typé de liaison d'une ressource à une ou plusieurs séances.
    pub fn link_material_use_case(
        &self,
        input: &crate::LinkMaterialInput,
    ) -> Result<ApplicationResult<usize>, AppError> {
        self.link_material(&input.material_reference, &input.session_references)
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de retrait d'une association ressource ↔ séance.
    pub fn unlink_material_use_case(
        &self,
        input: &crate::UnlinkMaterialInput,
    ) -> Result<ApplicationResult<()>, AppError> {
        self.unlink_material(&input.material_reference, &input.session_reference)
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de suppression définitive d'une ressource.
    pub fn remove_material_use_case(
        &self,
        input: &crate::RemoveMaterialInput,
    ) -> Result<ApplicationResult<Material>, AppError> {
        self.remove_material(&input.material_reference).map(ApplicationResult::ok)
    }
}
