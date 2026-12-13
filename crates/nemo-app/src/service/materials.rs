//! Consultation et gestion des ressources documentaires.

use super::*;

impl NemoApp {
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
