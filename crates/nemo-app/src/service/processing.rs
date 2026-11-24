//! Cycle de vie des jobs et tentatives de traitement.

use super::*;

impl NemoApp {
    /// Liste les jobs récents, avec un filtre d'état optionnel.
    pub fn list_processing_jobs(
        &self,
        state: Option<JobState>,
        limit: usize,
    ) -> Result<Vec<ProcessingJob>, AppError> {
        Ok(self.repository.list_processing_jobs(state, limit)?)
    }

    /// Affiche un job et l'ensemble de ses tentatives connues.
    pub fn show_processing_job(&self, reference: &str) -> Result<ProcessingJobDetails, AppError> {
        let job = self.resolve_processing_job(reference)?;
        let runs = self.repository.list_processing_runs(job.id)?;
        Ok(ProcessingJobDetails { job, runs })
    }

    /// Démarre une tentative ; l'insert du run et le passage à `running` sont atomiques.
    pub fn start_processing_attempt(
        &self,
        reference: &str,
        metadata: RunMetadata,
    ) -> Result<ProcessingRun, AppError> {
        let mut job = self.resolve_processing_job(reference)?;
        let run = job.start_attempt(metadata)?;
        self.repository.start_processing_attempt(&job, &run)?;
        Ok(run)
    }

    /// Enregistre une étape et une progression monotone dans la tentative courante.
    pub fn update_processing_progress(
        &self,
        reference: &str,
        stage: ProcessingStage,
        progress: f64,
    ) -> Result<ProcessingJob, AppError> {
        let mut job = self.resolve_processing_job(reference)?;
        let expected_state = job.state;
        job.update_progress(stage, progress)?;
        self.repository.persist_processing_job(&job, expected_state, None)?;
        Ok(job)
    }

    /// Finalise le job et son run courant dans une transaction SQLite.
    pub fn succeed_processing_job(
        &self,
        reference: &str,
        output_path: Option<String>,
        validation_state: RunValidationState,
    ) -> Result<ProcessingJob, AppError> {
        let mut job = self.resolve_processing_job(reference)?;
        let mut run = self.current_processing_run(job.id)?;
        let expected_state = job.state;
        run.mark_succeeded(output_path, validation_state)?;
        job.mark_succeeded()?;
        self.repository.persist_processing_job(&job, expected_state, Some(&run))?;
        Ok(job)
    }

    /// Finalise le job et son run en échec avec un code d'erreur stable.
    pub fn fail_processing_job(
        &self,
        reference: &str,
        code: &str,
        message: &str,
    ) -> Result<ProcessingJob, AppError> {
        let mut job = self.resolve_processing_job(reference)?;
        let mut run = self.current_processing_run(job.id)?;
        let expected_state = job.state;
        let failure = ProcessingFailure::new(code, message)?;
        run.mark_failed(failure.clone())?;
        job.mark_failed(failure)?;
        self.repository.persist_processing_job(&job, expected_state, Some(&run))?;
        Ok(job)
    }

    /// Ajoute une tentative explicite à un job digest arrivé à sa limite.
    /// Le plafond est persisté avec comparaison optimiste avant de relancer le job.
    pub(super) fn extend_digest_job_attempt_limit(&self, reference: &str) -> Result<u32, AppError> {
        let job = self.resolve_processing_job(reference)?;
        if job.job_type != ProcessingJobType::Digest
            || !matches!(job.state, JobState::Failed | JobState::Interrupted)
            || job.attempt_count != job.max_attempts
        {
            return Err(CoreError::Conflict(
                "--force ne peut étendre que la limite d'un job digest échoué/interrompu et arrivé à son plafond".to_owned(),
            ).into());
        }
        let new_max_attempts = job.max_attempts.checked_add(1).ok_or_else(|| {
            CoreError::Conflict("le plafond de tentatives ne peut plus être augmenté".to_owned())
        })?;
        if new_max_attempts > MAX_FORCED_DIGEST_JOB_ATTEMPTS {
            return Err(CoreError::Conflict(format!(
                "plafond absolu atteint : Nemo autorise au maximum {MAX_FORCED_DIGEST_JOB_ATTEMPTS} tentatives pour un job digest"
            )).into());
        }
        self.repository.extend_processing_job_attempt_limit(
            job.id,
            job.state,
            job.attempt_count,
            job.max_attempts,
            new_max_attempts,
        )?;
        Ok(new_max_attempts)
    }

    /// Réessaie un job échoué/interrompu sans effacer les runs précédents.
    pub fn retry_processing_job(&self, reference: &str) -> Result<ProcessingJob, AppError> {
        let mut job = self.resolve_processing_job(reference)?;
        let expected_state = job.state;
        job.retry()?;
        self.repository.persist_processing_job(&job, expected_state, None)?;
        Ok(job)
    }

    /// Marque comme interrompus un job actif et son run courant.
    pub fn interrupt_processing_job(
        &self,
        reference: &str,
        failure: Option<ProcessingFailure>,
    ) -> Result<ProcessingJob, AppError> {
        let mut job = self.resolve_processing_job(reference)?;
        let mut run = self.current_processing_run(job.id)?;
        let expected_state = job.state;
        run.mark_interrupted(failure.clone())?;
        job.mark_interrupted(failure)?;
        self.repository.persist_processing_job(&job, expected_state, Some(&run))?;
        Ok(job)
    }

    /// Annule un job en attente ou en cours ; une tentative active est finalisée aussi.
    pub fn cancel_processing_job(&self, reference: &str) -> Result<ProcessingJob, AppError> {
        let mut job = self.resolve_processing_job(reference)?;
        let expected_state = job.state;
        let mut run = if expected_state == JobState::Running {
            Some(self.current_processing_run(job.id)?)
        } else {
            None
        };
        job.mark_cancelled()?;
        if let Some(active_run) = run.as_mut() {
            active_run.mark_cancelled()?;
        }
        self.repository.persist_processing_job(&job, expected_state, run.as_ref())?;
        Ok(job)
    }

    pub(super) fn current_processing_run(&self, job_id: JobId) -> Result<ProcessingRun, AppError> {
        let runs = self.repository.list_processing_runs(job_id)?;
        let run = runs.into_iter().last().ok_or_else(|| {
            CoreError::Conflict("aucun run n'est associé à la tentative active".to_owned())
        })?;
        if run.state != nemo_domain::ProcessingRunState::Running {
            return Err(CoreError::Conflict(
                "la dernière tentative n'est pas en cours d'exécution".to_owned(),
            )
            .into());
        }
        Ok(run)
    }

    pub(super) fn resolve_processing_job(&self, reference: &str) -> Result<ProcessingJob, AppError> {
        let query = reference.trim();
        if query.is_empty() {
            return Err(CoreError::Conflict("référence de job vide".to_owned()).into());
        }
        if let Ok(id) = query.parse::<JobId>() {
            return self.repository.get_processing_job(id)?.ok_or_else(|| {
                CoreError::NotFound { entity: "job", reference: query.to_owned() }.into()
            });
        }
        let matches = self.repository.find_processing_jobs_by_prefix(query)?;
        match matches.as_slice() {
            [job] => Ok(job.clone()),
            [] => Err(CoreError::NotFound { entity: "job", reference: query.to_owned() }.into()),
            many => Err(CoreError::AmbiguousReference {
                reference: query.to_owned(),
                matches: many.iter().map(|job| job.id.short_ref()).collect(),
            }
            .into()),
        }
    }
}
