//! Consultation et gestion des ressources documentaires.

use super::*;

impl NemoApp {
    /// Marque ou dé-marque une ressource et toutes les copies au même SHA-256.
    pub fn set_material_sensitive(
        &self,
        material_reference: &str,
        sensitive: bool,
    ) -> Result<Material, AppError> {
        let _privacy = crate::privacy_lock::exclusive_or_refuse(&self.vault)?;
        let material = self.resolve_material(material_reference)?;
        if !self.repository.set_material_sensitive(material.id, sensitive)? {
            return Err(CoreError::NotFound {
                entity: "ressource",
                reference: material_reference.to_owned(),
            }
            .into());
        }
        let mut updated = material;
        updated.sensitive = sensitive;
        for mut copy in self
            .repository
            .list_materials(None)?
            .into_iter()
            .chain(self.repository.list_archived_materials(None, None)?)
            .filter(|copy| copy.sha256 == updated.sha256)
        {
            copy.sensitive = sensitive;
            self.sync_material_manifest_privacy(&copy)?;
        }
        Ok(updated)
    }

    /// Retire physiquement l'original d'un document marqué sensible.
    pub fn withhold_material_original(
        &self,
        material_reference: &str,
    ) -> Result<Material, AppError> {
        let _privacy = crate::privacy_lock::exclusive_or_refuse(&self.vault)?;
        let mut material = self.resolve_material(material_reference)?;
        if !material.sensitive {
            return Err(AppError::Refused(format!(
                "marque d'abord « {} » comme confidentiel, puis relance le retrait de l'original",
                material.original_name,
            )));
        }
        let copies = self
            .repository
            .list_materials(None)?
            .into_iter()
            .chain(self.repository.list_archived_materials(None, None)?)
            .filter(|copy| copy.sha256 == material.sha256)
            .collect::<Vec<_>>();
        // Valide toutes les copies avant la première suppression. La confidentialité
        // suit le SHA-256 ; garder un doublon identique sur disque annulerait le retrait.
        for copy in &copies {
            if copy.original_removed {
                continue;
            }
            let path = self.vault.resolve_relative(&copy.stored_path)?;
            match std::fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                    return Err(AppError::Refused(format!(
                        "l'original de « {} » doit être un fichier régulier du vault",
                        copy.original_name
                    )));
                }
                Ok(_) => {
                    let fingerprint = Vault::fingerprint_file(&path)?;
                    if fingerprint.sha256 != copy.sha256
                        || fingerprint.size_bytes != copy.size_bytes
                    {
                        return Err(changed_original_error(copy, OriginalUse::Removal));
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(nemo_vault::VaultError::Io { path, source: error }.into()),
            }
        }
        for copy in copies {
            if !copy.original_removed {
                if copy.media_kind == MediaKind::Audio {
                    if let Some(directory) = Path::new(&copy.stored_path).parent() {
                        remove_audio_files(&self.vault.resolve_relative(directory)?)?;
                    }
                } else {
                    let path = self.vault.resolve_relative(&copy.stored_path)?;
                    if path.is_file() {
                        self.vault.remove_file(Path::new(&copy.stored_path))?;
                    }
                }
                if !self.repository.set_material_original_removed(copy.id, true)? {
                    return Err(CoreError::NotFound {
                        entity: "ressource",
                        reference: copy.id.short_ref(),
                    }
                    .into());
                }
            }
            let mut updated = copy;
            updated.original_removed = true;
            self.sync_material_manifest_privacy(&updated)?;
            if updated.id == material.id {
                material = updated;
            }
        }
        Ok(material)
    }

    pub(super) fn sync_material_manifest_privacy(
        &self,
        material: &Material,
    ) -> Result<(), AppError> {
        let Some(directory) = Path::new(&material.stored_path).parent() else {
            return Ok(());
        };
        let manifest_path = directory.join("metadata.json");
        let absolute = self.vault.resolve_relative(&manifest_path)?;
        let bytes = read_regular_file_limited(&absolute, 4 * 1024 * 1024)?;
        let mut manifest: serde_json::Value = serde_json::from_slice(&bytes).map_err(|error| {
            CoreError::Persistence(format!("fiche de ressource invalide : {error}"))
        })?;
        let object = manifest.as_object_mut().ok_or_else(|| {
            CoreError::Persistence("la fiche de ressource doit être un objet JSON".to_owned())
        })?;
        let current_sensitive =
            object.get("sensitive").and_then(serde_json::Value::as_bool).unwrap_or(false);
        let current_original_removed =
            object.get("original_removed").and_then(serde_json::Value::as_bool).unwrap_or(false);
        if current_sensitive == material.sensitive
            && current_original_removed == material.original_removed
        {
            return Ok(());
        }
        object.insert("sensitive".to_owned(), serde_json::Value::Bool(material.sensitive));
        object.insert(
            "original_removed".to_owned(),
            serde_json::Value::Bool(material.original_removed),
        );
        let bytes = serde_json::to_vec_pretty(&manifest)
            .map_err(|error| CoreError::Persistence(error.to_string()))?;
        self.vault.write_atomic(&manifest_path, &bytes)?;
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
    ///
    /// `pages` fixe la portion du document retenue pour chaque séance ; `None`
    /// garde la portion des liens existants (document entier pour un nouveau lien).
    pub fn link_material(
        &self,
        material_reference: &str,
        session_references: &[String],
        pages: Option<&PageSelection>,
    ) -> Result<MaterialLinkChanges, AppError> {
        let _privacy = crate::privacy_lock::shared_or_refuse(&self.vault)?;
        let material = self.resolve_material(material_reference)?;
        ensure_course_accepts_sources(&self.course_of(material.course_id)?)?;
        if let Some(pages) = pages {
            ensure_paginated(&material.original_name, material.media_kind, pages)?;
            if pages.ranges().is_some() {
                let source = self.vault.resolve_relative(&material.stored_path)?;
                inspect_original(&material, &source, OriginalUse::PageCount)?;
                let page_count = (self.pdf_page_counter)(&source)?;
                ensure_pages_within(&material.original_name, pages, page_count)?;
            }
        }
        let sessions = session_references
            .iter()
            .map(|reference| self.resolve_session(reference).map(|session| session.id))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(self.repository.link_material_to_sessions(material.id, &sessions, pages)?)
    }

    /// Portions de pages des ressources d'une séance ; une ressource absente est
    /// consommée en entier.
    pub fn session_material_page_ranges(
        &self,
        session_reference: &str,
    ) -> Result<Vec<(MaterialId, PageRanges)>, AppError> {
        let session = self.resolve_session(session_reference)?;
        Ok(self.repository.list_session_material_page_ranges(session.id)?)
    }

    /// Retire une association sans supprimer la ressource ni son fichier original.
    pub fn unlink_material(
        &self,
        material_reference: &str,
        session_reference: &str,
    ) -> Result<(), AppError> {
        let material = self.resolve_material(material_reference)?;
        ensure_course_accepts_sources(&self.course_of(material.course_id)?)?;
        let session = self.resolve_session(session_reference)?;
        match self.repository.unlink_material_from_session(material.id, session.id) {
            Err(CoreError::NotFound { entity: "association ressource-séance", .. }) => {
                Err(CoreError::Conflict(format!(
                    "`{}` n'est pas lié à la séance `{}` ; vois les séances qui le retiennent avec `nemo doc show {material_ref}`",
                    material.original_name,
                    session.title,
                    material_ref = material.id.short_ref(),
                ))
                .into())
            }
            other => Ok(other?),
        }
    }

    /// Vérifie, sans rien modifier, qu'une ressource existe et que son cours accepte encore
    /// des changements de sources. Une commande destructive l'appelle avant de poser sa
    /// question, pour ne demander une confirmation que pour ce qui peut vraiment être fait.
    pub fn check_material_accepts_changes(&self, material_reference: &str) -> Result<(), AppError> {
        let material = self.resolve_material(material_reference)?;
        ensure_course_accepts_sources(&self.course_of(material.course_id)?)
    }

    /// Retire une ressource du catalogue actif tout en conservant preuves, runs et artefacts.
    pub fn remove_material(&self, material_reference: &str) -> Result<Material, AppError> {
        let _privacy = crate::privacy_lock::shared_or_refuse(&self.vault)?;
        let material = self.resolve_material(material_reference)?;
        ensure_course_accepts_sources(&self.course_of(material.course_id)?)?;
        let source_path = self.vault.resolve_relative(&material.stored_path)?;
        // Un original déjà disparu (supprimé à la main) ne doit pas bloquer le retrait : il n'y a
        // plus rien à protéger, la ligne du catalogue est simplement archivée.
        let original_is_missing = match std::fs::symlink_metadata(&source_path) {
            Ok(_) => false,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(error) => {
                return Err(nemo_vault::VaultError::Io {
                    path: source_path.clone(),
                    source: error,
                }
                .into());
            }
        };
        if !original_is_missing {
            let source_fingerprint = Vault::fingerprint_file(&source_path)?;
            if source_fingerprint.sha256 != material.sha256
                || source_fingerprint.size_bytes != material.size_bytes
            {
                return Err(changed_original_error(&material, OriginalUse::Removal));
            }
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

    /// Accepte un original modifié à la main : enregistre son empreinte actuelle, met à
    /// jour sa fiche et retire de l'index le texte des extractions faites sur l'ancien
    /// contenu. Les extractions, transcriptions et digests déjà produits sont conservés
    /// mais ne sont plus réutilisés : ils portent l'empreinte de l'ancien contenu.
    pub fn refresh_material(&self, material_reference: &str) -> Result<MaterialRefresh, AppError> {
        let material = self.resolve_material(material_reference)?;
        ensure_course_accepts_sources(&self.course_of(material.course_id)?)?;
        let source_path = self.vault.resolve_relative(&material.stored_path)?;
        match std::fs::symlink_metadata(&source_path) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(AppError::Refused(format!(
                    "l'original de « {} » est absent du vault : il n'y a rien à actualiser ; remets le fichier en place, ou restaure une sauvegarde saine avec `nemo backup list` puis `nemo restore <sauvegarde> --to <dossier>` ; `nemo doc remove {material_ref}` retire le document",
                    material.original_name,
                    material_ref = material.id.short_ref(),
                )));
            }
            Err(error) => {
                return Err(nemo_vault::VaultError::Io {
                    path: source_path.clone(),
                    source: error,
                }
                .into());
            }
        }
        let fingerprint = Vault::fingerprint_file(&source_path)?;
        let inspection = Vault::inspect_file(&source_path)?;
        let detected = match inspection.kind {
            FileKind::Audio => MediaKind::Audio,
            FileKind::Pdf => MediaKind::Pdf,
            FileKind::Image => MediaKind::Image,
            FileKind::Document => MediaKind::Document,
            FileKind::Text => MediaKind::Text,
            FileKind::Other => MediaKind::Other,
        };
        let structured =
            |kind: MediaKind| matches!(kind, MediaKind::Audio | MediaKind::Pdf | MediaKind::Image);
        if detected != material.media_kind
            && (structured(detected) || structured(material.media_kind))
        {
            return Err(AppError::Refused(format!(
                "le fichier de « {} » n'est plus de même nature que lors de son import ({} au lieu de {}) ; importe-le comme un nouveau document avec `nemo ingest add <fichier> --source <type>`, puis retire l'ancien avec `nemo doc remove {material_ref}`",
                material.original_name,
                detected.as_str(),
                material.media_kind.as_str(),
                material_ref = material.id.short_ref(),
            )));
        }
        let unchanged =
            fingerprint.sha256 == material.sha256 && fingerprint.size_bytes == material.size_bytes;
        let mut refreshed = material.clone();
        refreshed.sha256 = fingerprint.sha256.clone();
        refreshed.size_bytes = fingerprint.size_bytes;
        // La fiche du dossier est écrite avant la base : un arrêt entre les deux laisse la
        // base sur l'ancienne empreinte, et la commande relancée reprend là.
        self.refresh_material_manifest(&refreshed)?;
        if !unchanged {
            self.repository.refresh_material_fingerprint(
                material.id,
                &fingerprint.sha256,
                fingerprint.size_bytes,
            )?;
            // Le contenu texte indexé est celui du fichier actuel.
            let text_warning = self.index_material(&refreshed, &source_path)?;
            return Ok(MaterialRefresh {
                material: refreshed,
                previous_sha256: material.sha256,
                previous_size_bytes: material.size_bytes,
                changed: true,
                text_not_indexed: text_warning,
            });
        }
        Ok(MaterialRefresh {
            previous_sha256: material.sha256,
            previous_size_bytes: material.size_bytes,
            material: refreshed,
            changed: false,
            text_not_indexed: None,
        })
    }

    /// Reporte l'empreinte actuelle dans `metadata.json`, s'il existe et la porte déjà.
    fn refresh_material_manifest(&self, material: &Material) -> Result<(), AppError> {
        let Some(directory) = Path::new(&material.stored_path).parent() else {
            return Ok(());
        };
        let manifest_path = directory.join("metadata.json");
        let absolute = self.vault.resolve_relative(&manifest_path)?;
        let Ok(bytes) = read_regular_file_limited(&absolute, 4 * 1024 * 1024) else {
            return Ok(());
        };
        let Ok(mut manifest) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            return Ok(());
        };
        let Some(object) = manifest.as_object_mut() else {
            return Ok(());
        };
        if object.get("sha256").and_then(serde_json::Value::as_str)
            == Some(material.sha256.as_str())
            && object.get("size_bytes").and_then(serde_json::Value::as_u64)
                == Some(material.size_bytes)
        {
            return Ok(());
        }
        object.insert("sha256".to_owned(), serde_json::Value::from(material.sha256.as_str()));
        object.insert("size_bytes".to_owned(), serde_json::Value::from(material.size_bytes));
        let rewritten = serde_json::to_vec_pretty(&manifest)
            .map_err(|error| CoreError::Persistence(error.to_string()))?;
        self.vault.write_atomic(&manifest_path, &rewritten)?;
        Ok(())
    }

    /// Cas d'usage typé d'acceptation d'un original modifié.
    #[tracing::instrument(skip_all, fields(operation = "materials.refresh_material"))]
    pub fn refresh_material_use_case(
        &self,
        input: &crate::RefreshMaterialInput,
    ) -> Result<ApplicationResult<MaterialRefresh>, AppError> {
        let refresh = self.refresh_material(&input.material_reference)?;
        let warning = refresh.text_not_indexed.clone();
        let result = ApplicationResult::ok(refresh);
        Ok(match warning {
            Some(warning) => result.with_warning(warning),
            None => result,
        })
    }

    // ─── Wrappers typés — ressources ─────────────────────────────────────────

    /// Cas d'usage typé de liaison d'une ressource à une ou plusieurs séances.
    #[tracing::instrument(skip_all, fields(operation = "materials.link_material"))]
    pub fn link_material_use_case(
        &self,
        input: &crate::LinkMaterialInput,
    ) -> Result<ApplicationResult<MaterialLinkChanges>, AppError> {
        self.link_material(
            &input.material_reference,
            &input.session_references,
            input.pages.as_ref(),
        )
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

/// Retire les fichiers audio du dossier de la ressource sans suivre les liens symboliques.
fn remove_audio_files(directory: &Path) -> Result<(), AppError> {
    let entries = std::fs::read_dir(directory)
        .map_err(|source| nemo_vault::VaultError::Io { path: directory.to_path_buf(), source })?;
    for entry in entries {
        let entry = entry.map_err(|source| nemo_vault::VaultError::Io {
            path: directory.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        let metadata = std::fs::symlink_metadata(&path)
            .map_err(|source| nemo_vault::VaultError::Io { path: path.clone(), source })?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            remove_audio_files(&path)?;
        } else if metadata.is_file() {
            let extension = path
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(
                extension.as_str(),
                "wav" | "mp3" | "m4a" | "aac" | "flac" | "ogg" | "opus" | "wma" | "aiff" | "aif"
            ) {
                std::fs::remove_file(&path)
                    .map_err(|source| nemo_vault::VaultError::Io { path, source })?;
            }
        }
    }
    Ok(())
}
