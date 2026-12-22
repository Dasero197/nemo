//! Contexte courant au fil des commandes.
//!
//! - Une commande qui se termine avec succès sur un objet académique désigné
//!   explicitement (séance, cours, ressource, run, job) sélectionne cet objet ;
//!   la dernière commande terminée l'emporte.
//! - Une commande qui s'appuie sur le contexte passe par les résolveurs
//!   `*_for_context` ou par [`NemoApp::context_for_resolution`] : l'emploi est
//!   signalé à l'observateur (la ligne « Contexte : … » du CLI). Quand la
//!   résolution va au-delà du contexte (séance ou cours unique), la cible
//!   trouvée est retenue et sélectionnée après le succès : elle est, par
//!   construction, à l'intérieur du contexte courant.
//! - Archiver la séance ou le cours courant fait remonter le contexte d'un niveau.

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

/// Emploi du contexte par une commande, tel qu'annoncé à l'utilisateur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextNotice {
    /// Chemin lisible : « 2026-2027 › anglais › Séance du 2026-12-03 ».
    pub path: String,
    /// Raison d'une cible déduite au-delà du contexte (« seule séance du cours ») ;
    /// `None` quand le contexte a été utilisé tel quel.
    pub deduced: Option<&'static str>,
}

pub(super) type ContextObserver = Arc<dyn Fn(&ContextNotice) + Send + Sync>;

/// État par instance : annonces déjà faites et cible déduite à sélectionner.
#[derive(Default)]
pub(super) struct ContextUsage {
    announced: Vec<ContextNotice>,
    deduced: Option<SelectedReference>,
}

/// Nombre maximal de jobs examinés pour retrouver le propriétaire d'un run
/// incomplet (sans artefact Digest). Le dépôt refuse toute limite au-delà de 100.
const MAX_CONTEXT_RUN_SCAN_JOBS: usize = 100;

impl NemoApp {
    /// Installe l'observateur prévenu à chaque emploi du contexte (une fois par
    /// chemin distinct).
    pub fn set_context_observer(&self, observer: impl Fn(&ContextNotice) + Send + Sync + 'static) {
        if let Ok(mut slot) = self.context_observer.lock() {
            *slot = Some(Arc::new(observer));
        }
    }

    /// Cible trouvée implicitement au-delà du contexte pendant la commande ;
    /// l'appelant la sélectionne après un succès.
    pub fn take_implicit_context_selection(&self) -> Option<SelectedReference> {
        self.context_usage.lock().ok().and_then(|mut usage| usage.deduced.take())
    }

    /// Contexte courant lu pour résoudre une cible implicite : l'emploi est
    /// signalé. Les lectures d'affichage passent par `current_context`.
    pub fn context_for_resolution(&self) -> Result<CurrentContext, AppError> {
        let context = self.repository.current_context()?;
        self.announce_context(&context, None)?;
        Ok(context)
    }

    /// Chemin lisible d'un contexte : année › cours › séance (niveaux présents).
    pub fn context_path(&self, context: &CurrentContext) -> Result<String, AppError> {
        let mut parts = Vec::new();
        let course =
            context.course_id.map(|id| self.repository.get_course(id)).transpose()?.flatten();
        let year_id =
            context.academic_year_id.or(course.as_ref().map(|course| course.academic_year_id));
        if let Some(year) = year_id.map(|id| self.repository.get_year(id)).transpose()?.flatten() {
            parts.push(year.label);
        }
        if let Some(course) = course {
            parts.push(course.name);
        }
        if let Some(session) =
            context.session_id.map(|id| self.repository.get_session(id)).transpose()?.flatten()
        {
            parts.push(session.title);
        }
        Ok(if parts.is_empty() { "aucun".to_owned() } else { parts.join(" › ") })
    }

    /// Signale l'emploi du contexte tel quel.
    pub(super) fn note_context_used(&self) -> Result<(), AppError> {
        let context = self.repository.current_context()?;
        self.announce_context(&context, None)
    }

    /// Signale une cible déduite au-delà du contexte et la retient pour la
    /// sélection de fin de commande.
    pub(super) fn note_context_deduced(
        &self,
        selected: SelectedReference,
        reason: &'static str,
    ) -> Result<(), AppError> {
        if let Ok(mut usage) = self.context_usage.lock() {
            usage.deduced = Some(selected);
        }
        let context = match selected {
            SelectedReference::Session(id) => {
                let session = self.repository.get_session(id)?;
                CurrentContext {
                    academic_year_id: None,
                    course_id: session.map(|session| session.course_id),
                    session_id: Some(id),
                }
            }
            SelectedReference::Course(id) => {
                CurrentContext { academic_year_id: None, course_id: Some(id), session_id: None }
            }
        };
        self.announce_context(&context, Some(reason))
    }

    fn announce_context(
        &self,
        context: &CurrentContext,
        deduced: Option<&'static str>,
    ) -> Result<(), AppError> {
        let observer = self.context_observer.lock().ok().and_then(|slot| slot.clone());
        let Some(observer) = observer else {
            return Ok(());
        };
        // L'annonce n'est qu'un affichage : une lecture qui échoue ne fait pas
        // échouer la commande.
        let path = match self.context_path(context) {
            Ok(path) => path,
            Err(error) => {
                tracing::warn!(%error, "fil du contexte non affiché");
                return Ok(());
            }
        };
        let notice = ContextNotice { path, deduced };
        let fresh = self.context_usage.lock().is_ok_and(|mut usage| {
            if usage.announced.contains(&notice) {
                false
            } else {
                usage.announced.push(notice.clone());
                true
            }
        });
        if fresh {
            observer(&notice);
        }
        Ok(())
    }

    /// Archiver l'objet courant fait remonter le contexte d'un niveau : séance
    /// → son cours, cours → son année.
    pub(super) fn leave_archived_context(
        &self,
        archived: SelectedReference,
    ) -> Result<(), AppError> {
        let context = self.repository.current_context()?;
        match archived {
            SelectedReference::Session(id) if context.session_id == Some(id) => {
                if let Some(course) = context.course_id {
                    self.repository.set_current_course(course)?;
                }
            }
            SelectedReference::Course(id) if context.course_id == Some(id) => {
                if let Some(course) = self.repository.get_course(id)? {
                    self.repository.set_active_year(course.academic_year_id)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Sélectionne l'objet académique d'une commande terminée et l'inscrit dans
    /// l'historique des sélections. Retourne la sélection appliquée.
    pub fn select_context_target(
        &self,
        target: &ContextTarget,
    ) -> Result<SelectedReference, AppError> {
        let selected = self.context_selection_for(target)?;
        self.apply_context_selection(selected)?;
        Ok(selected)
    }

    /// Sélection de fin d'une commande par lots : la cible commune à tous les
    /// éléments, sinon leur cours commun, sinon rien (pas de choix arbitraire).
    pub fn select_common_context_target(
        &self,
        targets: &[ContextTarget],
    ) -> Result<Option<SelectedReference>, AppError> {
        if let [only] = targets {
            return self.select_context_target(only).map(Some);
        }
        // Une cible qui ne se résout plus (objet retiré par la commande, ancienne
        // forme `<job> <run>`) n'entre pas dans le calcul.
        let selections = targets
            .iter()
            .filter_map(|target| self.context_selection_for(target).ok())
            .collect::<Vec<_>>();
        let Some(first) = selections.first().copied() else {
            return Ok(None);
        };
        let common = if selections.iter().all(|selection| *selection == first) {
            Some(first)
        } else {
            let mut courses = Vec::with_capacity(selections.len());
            for selection in &selections {
                courses.push(match selection {
                    SelectedReference::Course(id) => Some(*id),
                    SelectedReference::Session(id) => {
                        self.repository.get_session(*id)?.map(|session| session.course_id)
                    }
                });
            }
            match courses.first().copied().flatten() {
                Some(course) if courses.iter().all(|id| *id == Some(course)) => {
                    Some(SelectedReference::Course(course))
                }
                _ => None,
            }
        };
        if let Some(selected) = common {
            self.apply_context_selection(selected)?;
        }
        Ok(common)
    }

    /// Sélectionne un cours ou une séance déjà résolus (cible déduite d'une
    /// commande terminée) et l'inscrit dans l'historique des sélections.
    pub fn apply_context_selection(&self, selected: SelectedReference) -> Result<(), AppError> {
        match selected {
            SelectedReference::Course(id) => self.repository.set_current_course(id)?,
            SelectedReference::Session(id) => self.repository.set_current_session(id)?,
        }
        self.repository.record_selection(selected)?;
        Ok(())
    }

    /// Fige une cible sur l'identifiant de l'objet qu'elle désigne avant la
    /// commande : un renommage ne la rend pas introuvable ensuite. Une cible qui
    /// ne se résout pas (encore) est gardée telle quelle.
    #[must_use]
    pub fn pin_context_target(&self, target: &ContextTarget) -> ContextTarget {
        let pinned = match target {
            ContextTarget::Course(reference) => self
                .resolve_course(reference)
                .map(|course| ContextTarget::Course(course.id.to_string())),
            ContextTarget::Session(reference) => self
                .resolve_session(reference)
                .map(|session| ContextTarget::Session(session.id.to_string())),
            ContextTarget::Material(reference) => self
                .resolve_material(reference)
                .map(|material| ContextTarget::Material(material.id.to_string())),
            ContextTarget::DigestRun(_) | ContextTarget::ProcessingJob(_) => {
                return target.clone();
            }
        };
        pinned.unwrap_or_else(|_| target.clone())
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
        // Une ressource liée à aucune séance ne retire pas la séance courante de
        // son cours.
        if linked.is_empty()
            && let Some(current) = current
            && self
                .repository
                .get_session(current)?
                .is_some_and(|session| session.course_id == material.course_id)
        {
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
