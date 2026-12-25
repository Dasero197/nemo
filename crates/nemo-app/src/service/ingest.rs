//! Import des ressources dans le vault.

use super::*;
use nemo_fs::ReadablePath;

impl NemoApp {
    /// Indique si un fichier local est reconnu comme une source audio importable.
    ///
    /// Cette pré-inspection permet à la CLI de ne proposer les options de préambule
    /// de bruit que pour les fichiers audio, sans dépendre directement de nemo-vault.
    #[tracing::instrument(skip_all, fields(operation = "ingest.inspect_source"))]
    pub fn is_audio_import_source(&self, source_path: impl AsRef<Path>) -> Result<bool, AppError> {
        let inspection = Vault::inspect_file(source_path)?;
        Ok(inspection.kind == FileKind::Audio)
    }

    /// Cas d'usage typé d'import d'une ressource dans le vault.
    #[tracing::instrument(skip_all, fields(operation = "ingest.add"))]
    pub fn ingest_add_use_case(
        &self,
        input: &crate::IngestAddInput,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ApplicationResult<IngestOutcome>, AppError> {
        progress(ExecutionProgress::activity("Validation de la ressource à importer"));
        let outcome = self.ingest_add_with_options(
            &input.source_path,
            &input.source_kind,
            input.course_reference.as_deref(),
            input.session_reference.as_deref(),
            input.noise_sample_duration_ms,
            input.pages.as_ref(),
        )?;
        progress(ExecutionProgress::activity("Ressource importée dans le vault"));
        Ok(ApplicationResult::ok(outcome))
    }

    /// Importe un fichier dans la bibliothèque d'un cours et l'associe éventuellement à une séance.
    /// La détection du média vient de la signature ; l'original utilisateur reste inchangé.
    pub fn ingest_add(
        &self,
        source_path: impl AsRef<Path>,
        source_kind: &str,
        course_reference: Option<&str>,
        session_reference: Option<&str>,
    ) -> Result<IngestOutcome, AppError> {
        self.ingest_add_with_noise_sample(
            source_path,
            source_kind,
            course_reference,
            session_reference,
            None,
        )
    }

    /// Variante d'import qui mémorise le préambule de bruit facultatif d'un audio.
    /// Le fichier original reste complet : la durée sert uniquement à guider FFmpeg.
    pub fn ingest_add_with_noise_sample(
        &self,
        source_path: impl AsRef<Path>,
        source_kind: &str,
        course_reference: Option<&str>,
        session_reference: Option<&str>,
        noise_sample_duration_ms: Option<u64>,
    ) -> Result<IngestOutcome, AppError> {
        self.ingest_add_with_options(
            source_path,
            source_kind,
            course_reference,
            session_reference,
            noise_sample_duration_ms,
            None,
        )
    }

    /// Import complet : préambule de bruit d'un audio et portion de pages d'un PDF
    /// pour la séance cible. Le fichier est toujours stocké en entier.
    pub fn ingest_add_with_options(
        &self,
        source_path: impl AsRef<Path>,
        source_kind: &str,
        course_reference: Option<&str>,
        session_reference: Option<&str>,
        noise_sample_duration_ms: Option<u64>,
        pages: Option<&PageSelection>,
    ) -> Result<IngestOutcome, AppError> {
        let _privacy = crate::privacy_lock::shared_or_refuse(&self.vault)?;
        let _guard = nemo_shutdown::protect("import de la ressource");
        let source_path = source_path.as_ref();
        let source_kind = SourceKind::from_str(source_kind.trim())?;
        let session = match session_reference {
            Some(reference) => Some(self.resolve_session(reference)?),
            None if course_reference.is_none() => {
                let context = self.repository.current_context()?;
                if context.session_id.is_some() {
                    self.note_context_used()?;
                }
                context.session_id.map(|id| self.repository.get_session(id)).transpose()?.flatten()
            }
            None => None,
        };
        let course = match (course_reference, session.as_ref()) {
            (Some(reference), Some(session)) => {
                let course = self.resolve_course(reference)?;
                if course.id != session.course_id {
                    return Err(CoreError::Conflict(
                        "la séance indiquée n'appartient pas au cours indiqué".to_owned(),
                    )
                    .into());
                }
                course
            }
            (Some(reference), None) => self.resolve_course(reference)?,
            (None, Some(session)) => {
                self.repository.get_course(session.course_id)?.ok_or_else(|| {
                    CoreError::NotFound {
                        entity: "cours",
                        reference: session.course_id.to_string(),
                    }
                })?
            }
            (None, None) => {
                let context = self.repository.current_context()?;
                if context.course_id.is_some() {
                    self.note_context_used()?;
                }
                let course_id = context.course_id.ok_or_else(|| CoreError::NotFound {
                    entity: "cours cible",
                    reference: "précise --course <ref> ou --session <ref> pour importer".to_owned(),
                })?;
                self.repository.get_course(course_id)?.ok_or_else(|| CoreError::NotFound {
                    entity: "cours",
                    reference: course_id.to_string(),
                })?
            }
        };
        ensure_course_accepts_sources(&course)?;
        if let Some(archived) =
            session.as_ref().filter(|value| value.status == SessionStatus::Archived)
        {
            return Err(super::resource_helpers::archived_session_refusal(
                archived,
                "impossible d'y lier une ressource",
            ));
        }

        let inspection = Vault::inspect_file(source_path)?;
        let media_kind = match inspection.kind {
            FileKind::Audio => MediaKind::Audio,
            FileKind::Pdf => MediaKind::Pdf,
            FileKind::Image => MediaKind::Image,
            FileKind::Document => MediaKind::Document,
            FileKind::Text => MediaKind::Text,
            FileKind::Other => MediaKind::Other,
        };
        if let Some(duration_ms) = noise_sample_duration_ms {
            if media_kind != MediaKind::Audio {
                return Err(CoreError::Conflict(
                    "un préambule de bruit ne peut être associé qu'à une ressource audio"
                        .to_owned(),
                )
                .into());
            }
            if !matches!(duration_ms, 5_000 | 10_000 | 15_000 | 20_000) {
                return Err(CoreError::Conflict(
                    "la durée du préambule de bruit doit être de 5, 10, 15 ou 20 secondes"
                        .to_owned(),
                )
                .into());
            }
        }
        if let Some(pages) = pages {
            if session.is_none() {
                return Err(CoreError::Conflict(
                    "--pages délimite la portion du document utilisée par une séance : précise --session <séance> ou sélectionne une séance avec `nemo context use`".to_owned(),
                )
                .into());
            }
            let name = source_path
                .file_name()
                .map_or_else(|| source_path.readable(), |name| name.to_string_lossy().into_owned());
            ensure_paginated(&name, media_kind, pages)?;
            // Bornes vérifiées avant toute copie : rien n'est importé si elles sont fausses.
            if pages.ranges().is_some() {
                ensure_pages_within(&name, pages, (self.pdf_page_counter)(source_path)?)?;
            }
        }
        let fingerprint = Vault::fingerprint_file(source_path)?;
        let matching_material =
            self.repository.find_material_by_hash(course.id, &fingerprint.sha256)?;
        let restoring_archived_material =
            matching_material.as_ref().is_some_and(|existing| existing.archived_at.is_some());
        if let Some(existing) = matching_material.as_ref()
            && existing.archived_at.is_none()
        {
            let mut registered = existing.clone();
            if existing.original_removed {
                // Un original retiré ne redevient disponible qu'après une source
                // complète dont l'empreinte a été contrôlée plus haut.
                self.vault.copy_file_atomic(source_path, &existing.stored_path)?;
                self.repository.set_material_original_removed(existing.id, false)?;
                registered.original_removed = false;
                self.sync_material_manifest_privacy(&registered)?;
            }
            let changes = if let Some(session) = &session {
                self.repository.link_material_to_sessions(existing.id, &[session.id], pages)?
            } else {
                MaterialLinkChanges::default()
            };
            let existing_path = self.vault.resolve_relative(&registered.stored_path)?;
            let text_index_warning = self.index_material(&registered, &existing_path)?;
            let session_pages = self.session_pages_of(session.as_ref(), existing.id)?;
            return Ok(IngestOutcome {
                material: registered,
                created: false,
                session_linked: changes.created > 0,
                session_pages_updated: changes.pages_updated > 0,
                session_pages,
                text_index_warning,
            });
        }

        let year = self.repository.get_year(course.academic_year_id)?.ok_or_else(|| {
            CoreError::NotFound {
                entity: "année académique",
                reference: course.academic_year_id.to_string(),
            }
        })?;
        // Réimporter un fichier archivé réactive son identité et ses runs antérieurs.
        let material_id =
            matching_material.as_ref().map_or_else(MaterialId::new, |existing| existing.id);
        let year_directory = self.year_directory(&year.label, &year.id.short_ref());
        let relative_path = material_storage_path(
            &year_directory,
            &course.slug,
            &course.id.short_ref(),
            &material_id.to_string(),
            inspection.extension,
        );
        let stored_path = relative_path.to_string_lossy().replace('\\', "/");
        let metadata = serde_json::json!({
            "detected_mime_type": inspection.mime_type,
            "detected_signature": inspection.signature,
            "imported_from": "local_file",
            "noise_sample_duration_ms": if media_kind == MediaKind::Audio {
                noise_sample_duration_ms
            } else {
                None
            },
        });
        let mut material = Material::new_with_id(
            material_id,
            course.id,
            source_kind,
            media_kind,
            source_path
                .file_name()
                .map(|name| display_file_name(&name.to_string_lossy()))
                .unwrap_or_else(|| "resource".to_owned()),
            stored_path,
            fingerprint.sha256.clone(),
            fingerprint.size_bytes,
            metadata,
        )?;
        if let Some(existing) = matching_material.as_ref() {
            material.created_at = existing.created_at;
        }
        let relative_path = Path::new(&material.stored_path);
        let copied_fingerprint = self.vault.copy_file_atomic(source_path, relative_path)?;
        let stored_inspection = Vault::inspect_file(self.vault.root().join(relative_path));
        let signature_matches = stored_inspection.is_ok_and(|stored| {
            stored.kind == inspection.kind
                && stored.mime_type == inspection.mime_type
                && stored.signature == inspection.signature
        });
        if copied_fingerprint != fingerprint || !signature_matches {
            let _cleanup_result = self.vault.remove_file(relative_path);
            return Err(CoreError::Conflict(
                "le fichier source a changé pendant l'import ; aucune ressource n'a été enregistrée".to_owned(),
            )
            .into());
        }

        // Le manifeste suit exactement le schéma versionné du vault. Il est
        // écrit avant l'enregistrement DB ; tout échec nettoie les fichiers
        // préparés afin de ne pas laisser de ressource partielle référencée.
        let material_directory = relative_path.parent().ok_or_else(|| {
            CoreError::Conflict("chemin de stockage de ressource invalide".to_owned())
        })?;
        let manifest_path = material_directory.join("metadata.json");
        let extracted_path = material_directory.join("extracted");
        let manifest = serde_json::json!({
            "schema_version": 1,
            "id": material.id.to_string(),
            "course_id": material.course_id.to_string(),
            "source_kind": material.source_kind.as_str(),
            "media_kind": material.media_kind.as_str(),
            "original_name": material.original_name.as_str(),
            "stored_path": material.stored_path.as_str(),
            "sha256": material.sha256.as_str(),
            "size_bytes": material.size_bytes,
            "metadata": &material.metadata,
            "created_at": material.created_at.to_rfc3339(),
        });
        let manifest_bytes = match serde_json::to_vec_pretty(&manifest) {
            Ok(bytes) => bytes,
            Err(error) => {
                let _ = self.vault.remove_file(relative_path);
                return Err(CoreError::Persistence(error.to_string()).into());
            }
        };
        // Une ressource archivée garde son metadata.json, référencé par ses runs passés : un
        // réimport qui échoue doit le rétablir, jamais le supprimer.
        let previous_manifest = if restoring_archived_material {
            self.vault
                .resolve_relative(&manifest_path)
                .ok()
                .and_then(|path| std::fs::read(path).ok())
        } else {
            None
        };
        let discard_manifest = || match previous_manifest.as_deref() {
            Some(bytes) => {
                let _ = self.vault.write_atomic(&manifest_path, bytes);
            }
            None => {
                let _ = self.vault.remove_file(&manifest_path);
            }
        };
        let file_setup = self
            .vault
            .ensure_directory(&extracted_path)
            .and_then(|_| self.vault.write_atomic(&manifest_path, &manifest_bytes).map(|_| ()));
        if let Err(error) = file_setup {
            let _ = self.vault.remove_file(relative_path);
            discard_manifest();
            return Err(error.into());
        }

        let registration = match self.repository.register_material(
            &material,
            session.as_ref().map(|value| value.id),
            pages,
        ) {
            Ok(value) => value,
            Err(error) => {
                let _ = self.vault.remove_file(relative_path);
                discard_manifest();
                return Err(error.into());
            }
        };
        if !registration.created && !restoring_archived_material {
            // Un doublon actif utilise un nouveau dossier temporaire. En revanche, deux
            // réimports concurrents d'une même ressource archivée partagent son chemin stable :
            // le second ne doit pas supprimer le fichier que le premier vient de réactiver.
            self.vault.remove_file(relative_path)?;
            self.vault.remove_file(&manifest_path)?;
        }
        let indexed_path = self.vault.resolve_relative(&registration.material.stored_path)?;
        let text_index_warning = self.index_material(&registration.material, &indexed_path)?;
        let material_id = registration.material.id;
        let mut outcome = ingest_outcome(registration);
        outcome.text_index_warning = text_index_warning;
        outcome.session_pages = self.session_pages_of(session.as_ref(), material_id)?;
        Ok(outcome)
    }

    /// Portion de pages retenue pour une ressource dans une séance, si elle est restreinte.
    fn session_pages_of(
        &self,
        session: Option<&Session>,
        material_id: MaterialId,
    ) -> Result<Option<PageRanges>, AppError> {
        let Some(session) = session else {
            return Ok(None);
        };
        Ok(self
            .repository
            .list_session_material_page_ranges(session.id)?
            .into_iter()
            .find_map(|(id, ranges)| (id == material_id).then_some(ranges)))
    }
}

/// Nom affiché d'un fichier importé : les caractères de contrôle et les marques invisibles
/// (ajoutés par certains exports) sont remplacés par `_`, pour ne pas fausser l'affichage
/// sans refuser le document.
fn display_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if nemo_domain::has_disallowed_text_char(c.encode_utf8(&mut [0; 4]), false) {
                '_'
            } else {
                c
            }
        })
        .collect();
    if cleaned.trim().is_empty() { "resource".to_owned() } else { cleaned }
}
