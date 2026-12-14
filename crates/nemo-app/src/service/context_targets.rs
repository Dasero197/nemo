//! Mise à jour du contexte courant après une commande explicitement ciblée.
//!
//! Règle : une commande qui se termine avec succès sur un objet académique
//! désigné explicitement (séance, cours, ressource, run, job) sélectionne cet
//! objet ; la dernière commande terminée l'emporte. Une résolution implicite
//! (contexte, séance unique) ne change jamais le contexte.

use super::*;

/// Objet académique désigné explicitement par une commande.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextTarget {
    Course(String),
    Session(String),
    /// Ressource importée : sa séance si elle est déterminée, sinon son cours.
    Material(String),
    /// Run Digest : sa séance propriétaire.
    DigestRun(String),
    /// Job de traitement : sa séance ou sa ressource cible.
    ProcessingJob(String),
}

/// Nombre maximal de jobs examinés pour retrouver le propriétaire d'un run
/// incomplet (sans artefact Digest).
const MAX_CONTEXT_RUN_SCAN_JOBS: usize = 500;

impl NemoApp {
    /// Sélectionne l'objet académique d'une commande terminée et l'inscrit dans
    /// l'historique des sélections. Retourne la sélection appliquée.
    pub fn select_context_target(
        &self,
        target: &ContextTarget,
    ) -> Result<SelectedReference, AppError> {
        let selected = self.context_selection_for(target)?;
        match selected {
            SelectedReference::Course(id) => self.repository.set_current_course(id)?,
            SelectedReference::Session(id) => self.repository.set_current_session(id)?,
        }
        self.repository.record_selection(selected)?;
        Ok(selected)
    }

    /// Sélection qu'appliquerait [`Self::select_context_target`], sans écrire.
    pub fn context_selection_for(
        &self,
        target: &ContextTarget,
    ) -> Result<SelectedReference, AppError> {
        match target {
            ContextTarget::Course(reference) => {
                // Désigner le cours de la séance courante ne la retire pas.
                let course = self.resolve_course(reference)?;
                let current = self.repository.current_context()?;
                Ok(match current.session_id {
                    Some(session) if current.course_id == Some(course.id) => {
                        SelectedReference::Session(session)
                    }
                    _ => SelectedReference::Course(course.id),
                })
            }
            ContextTarget::Session(reference) => {
                Ok(SelectedReference::Session(self.resolve_session(reference)?.id))
            }
            ContextTarget::Material(reference) => {
                let material = self.resolve_material(reference)?;
                self.material_context_selection(&material)
            }
            ContextTarget::DigestRun(reference) => self.digest_run_context_selection(reference),
            ContextTarget::ProcessingJob(reference) => {
                let job = self.resolve_processing_job(reference)?;
                self.processing_target_selection(job.target)
            }
        }
    }

    /// Séance d'une ressource : la séance courante si la ressource y est liée,
    /// sinon son unique séance liée ; à défaut (aucune ou plusieurs séances),
    /// son cours, sans choisir arbitrairement une séance.
    pub fn material_context_selection(
        &self,
        material: &Material,
    ) -> Result<SelectedReference, AppError> {
        let mut linked = Vec::new();
        for session in self.repository.list_sessions(Some(material.course_id))? {
            let contains = self
                .repository
                .list_session_materials(session.id)?
                .iter()
                .any(|candidate| candidate.id == material.id);
            if contains {
                linked.push(session.id);
            }
        }
        let current = self.repository.current_context()?.session_id;
        if let Some(current) = current.filter(|current| linked.contains(current)) {
            return Ok(SelectedReference::Session(current));
        }
        Ok(match linked.as_slice() {
            [only] => SelectedReference::Session(*only),
            _ => SelectedReference::Course(material.course_id),
        })
    }

    fn processing_target_selection(
        &self,
        target: ProcessingTarget,
    ) -> Result<SelectedReference, AppError> {
        match target {
            ProcessingTarget::Session(id) => Ok(SelectedReference::Session(id)),
            ProcessingTarget::Material(id) => {
                let material = self.repository.get_material(id)?.ok_or_else(|| {
                    CoreError::NotFound { entity: "ressource", reference: id.to_string() }
                })?;
                self.material_context_selection(&material)
            }
        }
    }

    /// Séance d'un run Digest : depuis son artefact s'il existe, sinon depuis le
    /// job qui porte ce run (run incomplet, reprise).
    fn digest_run_context_selection(&self, reference: &str) -> Result<SelectedReference, AppError> {
        if let Ok(location) = self.resolve_digest_run_location(reference) {
            return Ok(SelectedReference::Session(self.resolve_session(&location.session_id)?.id));
        }
        let wanted = reference.trim();
        for job in self.repository.list_processing_jobs(None, MAX_CONTEXT_RUN_SCAN_JOBS)? {
            let owns_run = self.repository.list_processing_runs(job.id)?.iter().any(|run| {
                run.id.short_ref().eq_ignore_ascii_case(wanted)
                    || run.id.to_string().eq_ignore_ascii_case(wanted)
            });
            if owns_run {
                return self.processing_target_selection(job.target);
            }
        }
        Err(CoreError::NotFound { entity: "run", reference: wanted.to_owned() }.into())
    }
}
