//! Cycle de vie des jobs et tentatives de traitement.

use super::*;

/// Fréquence à laquelle un traitement en cours relit l'état de son job pour
/// repérer un `nemo jobs cancel`.
const JOB_CANCEL_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);

/// Publie l'identifiant du run nouvellement persisté sur le contexte de progression et le span
/// courant. Les logs d'une opération restent ainsi corrélables avec son historique ProcessingRun.
pub(super) fn report_processing_run_started(
    run: &ProcessingRun,
    progress: &mut ProgressCallback<'_>,
) {
    let run_id = run.id.to_string();
    progress(
        ExecutionProgress::activity(format!(
            "Tentative {} · {} démarrée",
            run.attempt_number, run.engine
        ))
        .with_run_id(run_id),
    );
}

impl NemoApp {
    /// Liste les jobs récents, avec un filtre d'état optionnel.
    pub fn list_processing_jobs(
        &self,
        state: Option<JobState>,
        limit: usize,
    ) -> Result<Vec<ProcessingJob>, AppError> {
        Ok(self.repository.list_processing_jobs(state, limit)?)
    }

    /// Liste tous les jobs visant une ressource, toutes familles confondues, du plus récent au
    /// plus ancien. Passe par la requête ciblée du dépôt, donc sans la borne des jobs récents.
    pub fn list_processing_jobs_for_material(
        &self,
        material_id: MaterialId,
    ) -> Result<Vec<ProcessingJob>, AppError> {
        let mut jobs = Vec::new();
        for job_type in [
            ProcessingJobType::AudioCapture,
            ProcessingJobType::Transcription,
            ProcessingJobType::Extraction,
            ProcessingJobType::Digest,
            ProcessingJobType::Denoising,
            ProcessingJobType::Pipeline,
            ProcessingJobType::Export,
        ] {
            jobs.extend(self.repository.list_processing_jobs_for_target(
                ProcessingTarget::Material(material_id),
                job_type,
                100,
            )?);
        }
        jobs.sort_by_key(|job| std::cmp::Reverse((job.created_at, job.id.to_string())));
        Ok(jobs)
    }

    /// Affiche un job et l'ensemble de ses tentatives connues.
    pub fn show_processing_job(&self, reference: &str) -> Result<ProcessingJobDetails, AppError> {
        let job = self.resolve_processing_job(reference)?;
        let runs = self.repository.list_processing_runs(job.id)?;
        Ok(ProcessingJobDetails { job, runs })
    }

    /// Cas d'usage typé de liste des jobs de traitement.
    #[tracing::instrument(skip_all, fields(operation = "processing.list_processing_jobs"))]
    pub fn list_processing_jobs_use_case(
        &self,
        input: &crate::ListProcessingJobsInput,
    ) -> Result<ApplicationResult<Vec<ProcessingJob>>, AppError> {
        self.list_processing_jobs(input.state, input.limit).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de consultation d'un job et de ses runs.
    #[tracing::instrument(skip_all, fields(operation = "processing.show_processing_job"))]
    pub fn show_processing_job_use_case(
        &self,
        input: &crate::ShowProcessingJobInput,
    ) -> Result<ApplicationResult<ProcessingJobDetails>, AppError> {
        self.show_processing_job(&input.reference).map(ApplicationResult::ok)
    }

    /// Démarre une tentative ; l'insert du run et le passage à `running` sont atomiques.
    pub fn start_processing_attempt(
        &self,
        reference: &str,
        metadata: RunMetadata,
    ) -> Result<ProcessingRun, AppError> {
        let mut job = self.resolve_processing_job(reference)?;
        let mut run = job.start_attempt(metadata)?;
        // Capture the source before execution; hashing it only at completion
        // could record a file changed while the processor was running.
        if let Ok(path) = self.vault.resolve_relative(Path::new(&run.input_manifest_path))
            && let Ok(metadata) = std::fs::symlink_metadata(&path)
            && metadata.is_file()
            && !metadata.file_type().is_symlink()
        {
            let fingerprint = Vault::fingerprint_file(&path)?;
            run.input_manifest_sha256 = Some(fingerprint.sha256);
            run.input_manifest_size_bytes = Some(fingerprint.size_bytes);
        }
        self.repository.start_processing_attempt(&job, &run)?;
        let run_id = run.id.to_string();
        tracing::Span::current().record("run_id", tracing::field::display(&run_id));
        tracing::info!(
            processing_job_id = %run.job_id,
            processing_run_id = %run_id,
            attempt_number = u64::from(run.attempt_number),
            engine = %run.engine,
            model_id = run.model_id.as_deref().unwrap_or("none"),
            "tentative de traitement persistée"
        );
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
        Self::ensure_not_cancelled(&job)?;
        let expected_state = job.state;
        job.update_progress(stage, progress)?;
        self.repository.persist_processing_job(&job, expected_state, None)?;
        tracing::debug!(
            processing_job_id = %job.id,
            stage = ?stage,
            progress_percent = progress * 100.0,
            "progression du traitement persistée"
        );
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
        Self::ensure_not_cancelled(&job)?;
        let mut run = self.current_processing_run(job.id)?;
        let expected_state = job.state;
        if let Some(expected_sha256) = run.input_manifest_sha256.as_deref() {
            let path = self.vault.resolve_relative(Path::new(&run.input_manifest_path))?;
            let actual = Vault::fingerprint_file(&path)?;
            if actual.sha256 != expected_sha256
                || Some(actual.size_bytes) != run.input_manifest_size_bytes
            {
                return Err(AppError::Refused(format!(
                    "le manifeste d'entrée du traitement a changé pendant son exécution : {}",
                    run.input_manifest_path
                )));
            }
        }
        let output_fingerprint = output_path
            .as_deref()
            .map(|relative| {
                let path = self.vault.resolve_relative(Path::new(relative))?;
                let metadata = std::fs::symlink_metadata(&path).map_err(|source| {
                    nemo_vault::VaultError::Io { path: path.clone(), source }
                })?;
                if !metadata.is_file() || metadata.file_type().is_symlink() {
                    return Err(AppError::Refused(format!(
                        "la sortie du traitement n'est pas un fichier ordinaire du vault : {relative}"
                    )));
                }
                Vault::fingerprint_file(&path).map_err(AppError::from)
            })
            .transpose()?;
        run.mark_succeeded(output_path, validation_state)?;
        if let Some(fingerprint) = output_fingerprint {
            run.output_sha256 = Some(fingerprint.sha256);
            run.output_size_bytes = Some(fingerprint.size_bytes);
        }
        job.mark_succeeded()?;
        self.repository.persist_processing_job(&job, expected_state, Some(&run))?;
        tracing::info!(
            processing_job_id = %job.id,
            processing_run_id = %run.id,
            state = "succeeded",
            validation_state = ?run.validation_state,
            "traitement terminé et run persisté"
        );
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
        job.mark_failed(failure.clone())?;
        self.repository.persist_processing_job(&job, expected_state, Some(&run))?;
        tracing::warn!(
            processing_job_id = %job.id,
            processing_run_id = %run.id,
            failure_code = %failure.code,
            "traitement échoué et run conservé"
        );
        Ok(job)
    }

    /// Ajoute une tentative explicite à un job digest arrivé à sa limite.
    /// Le plafond est persisté avec comparaison optimiste avant de relancer le job.
    /// Ajoute une tentative à un job Digest arrivé à son plafond : la reprise
    /// d'une opération nemo-ai ne rejoue que les étapes non validées, aucune
    /// limite métier ne s'applique donc.
    pub(super) fn extend_digest_job_attempt_limit(&self, reference: &str) -> Result<u32, AppError> {
        let job = self.resolve_processing_job(reference)?;
        if job.job_type != ProcessingJobType::Digest
            || !matches!(job.state, JobState::Failed | JobState::Interrupted)
            || job.attempt_count != job.max_attempts
        {
            return Err(CoreError::Conflict(
                "seul un job digest échoué ou interrompu, arrivé à son plafond, peut recevoir une tentative supplémentaire".to_owned(),
            ).into());
        }
        let new_max_attempts = job.max_attempts.checked_add(1).ok_or_else(|| {
            CoreError::Conflict("le plafond de tentatives ne peut plus être augmenté".to_owned())
        })?;
        self.repository.extend_processing_job_attempt_limit(
            job.id,
            job.state,
            job.attempt_count,
            job.max_attempts,
            new_max_attempts,
        )?;
        Ok(new_max_attempts)
    }

    /// Refuse toujours `nemo jobs retry` : remettre un job en file ne lance rien, et pour un
    /// digest l'état obtenu empêcherait la reprise. Le refus nomme la commande qui relance
    /// vraiment le travail. La remise en file réelle est `requeue_processing_job`, réservée
    /// à la reprise d'un digest.
    pub fn retry_processing_job(&self, reference: &str) -> Result<ProcessingJob, AppError> {
        let job = self.resolve_processing_job(reference)?;
        let empty_digest = job.job_type == ProcessingJobType::Digest
            && job.failure.as_ref().is_some_and(|failure| {
                failure.code == super::digest_strategy::EMPTY_DIGEST_FAILURE_CODE
            });
        Err(CoreError::Conflict(
            retry_unsupported_message(job.job_type, job.state, empty_digest).to_owned(),
        )
        .into())
    }

    /// Remet en file un job échoué/interrompu sans effacer les runs précédents. Réservé à la
    /// reprise d'un digest, qui lance elle-même le traitement juste après.
    pub(super) fn requeue_processing_job(
        &self,
        reference: &str,
    ) -> Result<ProcessingJob, AppError> {
        let mut job = self.resolve_processing_job(reference)?;
        self.ensure_operations_allowed_on(job.target)?;
        let material_source_is_archived = match job.target {
            ProcessingTarget::Material(material_id) => {
                self.repository.get_material(material_id)?.is_none()
            }
            ProcessingTarget::Session(_) => false,
        };
        if material_source_is_archived {
            return Err(CoreError::Conflict(
                "impossible de relancer ce job : sa ressource source est archivée ; réimporte le fichier pour la réactiver"
                    .to_owned(),
            )
            .into());
        }
        let expected_state = job.state;
        job.retry()?;
        self.repository.persist_processing_job(&job, expected_state, None)?;
        tracing::info!(
            processing_job_id = %job.id,
            previous_state = ?expected_state,
            attempt_count = u64::from(job.attempt_count),
            "job de traitement réactivé sans supprimer les runs précédents"
        );
        Ok(job)
    }

    /// Cas d'usage typé de relance d'un job, sans effacer les tentatives précédentes.
    #[tracing::instrument(skip_all, fields(operation = "processing.retry_processing_job"))]
    pub fn retry_processing_job_use_case(
        &self,
        input: &crate::RetryProcessingJobInput,
    ) -> Result<ApplicationResult<ProcessingJob>, AppError> {
        self.retry_processing_job(&input.reference).map(ApplicationResult::ok)
    }

    /// Marque un job comme interrompu après une demande d'arrêt du processus :
    /// il reste reprenable, contrairement à un échec.
    pub(super) fn interrupt_after_shutdown(
        &self,
        reference: &str,
        message: &str,
    ) -> Result<ProcessingJob, AppError> {
        let failure = ProcessingFailure::new("shutdown_requested", message)?;
        self.interrupt_processing_job(reference, Some(failure))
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
        tracing::warn!(
            processing_job_id = %job.id,
            processing_run_id = %run.id,
            "traitement interrompu ; run conservé"
        );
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
        tracing::info!(
            processing_job_id = %job.id,
            processing_run_id = run.as_ref().map_or_else(|| "none".to_owned(), |active| active.id.to_string()),
            "traitement annulé"
        );
        Ok(job)
    }

    /// Cas d'usage typé d'annulation d'un job et de sa tentative active éventuelle.
    #[tracing::instrument(skip_all, fields(operation = "processing.cancel_processing_job"))]
    pub fn cancel_processing_job_use_case(
        &self,
        input: &crate::CancelProcessingJobInput,
    ) -> Result<ApplicationResult<ProcessingJob>, AppError> {
        self.cancel_processing_job(&input.reference).map(ApplicationResult::ok)
    }

    /// Le job a-t-il été annulé par `nemo jobs cancel` ? Une lecture impossible compte pour non.
    pub(super) fn processing_job_is_cancelled(&self, reference: &str) -> bool {
        self.resolve_processing_job(reference).is_ok_and(|job| job.state == JobState::Cancelled)
    }

    /// Surveille le job pendant que le moteur travaille : `nemo jobs cancel`, lancé
    /// dans un autre processus, change son état en base, et les moteurs (FFmpeg,
    /// Whisper, transcription distante) s'arrêtent alors à leur prochain point sûr
    /// au lieu d'aller au bout. La surveillance se ferme quand la garde est détruite.
    pub(super) fn watch_job_cancellation(
        &self,
        reference: &str,
    ) -> Result<nemo_shutdown::task::TaskWatch, AppError> {
        let job_id = self.resolve_processing_job(reference)?.id;
        let repository = Arc::clone(&self.repository);
        Ok(nemo_shutdown::task::watch(JOB_CANCEL_POLL_INTERVAL, move || {
            repository
                .get_processing_job(job_id)
                .ok()
                .flatten()
                .is_some_and(|job| job.state == JobState::Cancelled)
        }))
    }

    /// Erreur rendue à l'appelant d'un traitement annulé en cours de route : l'état du job est
    /// déjà `cancelled`, il n'est pas marqué échoué en plus.
    pub(super) fn cancelled_processing_error() -> AppError {
        CoreError::Conflict(
            "le traitement a été annulé par `nemo jobs cancel` ; son résultat est écarté, relance \
             la commande pour le refaire"
                .to_owned(),
        )
        .into()
    }

    /// Un job annulé par `nemo jobs cancel` pendant que le traitement tournait ne
    /// reçoit plus ni progression ni résultat : l'appelant reçoit l'erreur
    /// d'annulation, pas une erreur de machine à états.
    pub(super) fn ensure_not_cancelled(job: &ProcessingJob) -> Result<(), AppError> {
        if job.state == JobState::Cancelled {
            return Err(Self::cancelled_processing_error());
        }
        Ok(())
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

    pub(super) fn resolve_processing_job(
        &self,
        reference: &str,
    ) -> Result<ProcessingJob, AppError> {
        let query = reference.trim();
        if query.is_empty() {
            return Err(CoreError::InvalidArgument(
                "la référence du job est vide ; `nemo jobs list` montre les existants".to_owned(),
            )
            .into());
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

/// Message d'un job que `jobs retry` ne peut pas relancer : remettre en file ne lance rien
/// (et pour un digest, cela bloquerait la reprise) : la commande qui fait le travail est nommée.
///
/// `empty_digest` : le digest a échoué faute d'aucun élément ; `digest resume` refuse alors ce
/// run (il rejouerait le même résultat vide), seul l'abandon est proposé.
fn retry_unsupported_message(
    job_type: ProcessingJobType,
    state: JobState,
    empty_digest: bool,
) -> &'static str {
    match (job_type, state) {
        (ProcessingJobType::Digest, _) if empty_digest => {
            "`nemo jobs retry` ne relance pas un digest ; ce digest n'a produit aucun élément et `nemo digest resume` le refuse (il rejouerait le même résultat vide) : vérifie les sources avec `nemo doc list`, puis abandonne-le avec `nemo digest run <séance> --abandon`"
        }
        (ProcessingJobType::Transcription, JobState::Running) => {
            "ce job de transcription est marqué en cours ; s'il a été tué (arrêt brutal, coupure), annule-le avec `nemo jobs cancel <job>`, puis relance `nemo transcribe <ressource>` (ou `nemo transcript recover <job>` si son JSON brut a été écrit ; un job de normalisation audio n'a rien à récupérer, relance `nemo transcribe <ressource>`)"
        }
        (ProcessingJobType::Transcription, _) => {
            "`nemo jobs retry` ne relance pas une transcription ; lance `nemo transcribe <ressource> --recompute`, ou `nemo transcript recover <job>` si le JSON brut de ce job a été écrit (inutile pour une normalisation audio)"
        }
        (ProcessingJobType::AudioCapture, _) => {
            "`nemo jobs retry` ne relance pas une capture audio ; récupère-la avec `nemo ingest recover`"
        }
        (ProcessingJobType::Extraction, _) => {
            "`nemo jobs retry` ne relance pas une extraction ; relance `nemo extract <ressource>`, ou annule ce job avec `nemo jobs cancel <job>`"
        }
        (ProcessingJobType::Digest, _) => {
            "`nemo jobs retry` ne relance pas un digest ; reprends-le avec `nemo digest resume <run>` (les runs à reprendre sont listés par `nemo digest runs list`), ou abandonne-le avec `nemo digest run <séance> --abandon`"
        }
        (
            ProcessingJobType::Denoising | ProcessingJobType::Pipeline | ProcessingJobType::Export,
            _,
        ) => {
            "`nemo jobs retry` ne relance rien pour ce type de job : aucune commande ne le relance depuis ce job ; annule-le avec `nemo jobs cancel <job>`, puis refais l'opération qui l'a créé (débruitage, pipeline ou export)"
        }
    }
}

#[cfg(test)]
mod retry_message_tests {
    use super::{JobState, ProcessingJobType, retry_unsupported_message};

    #[test]
    fn an_empty_digest_is_never_sent_to_a_resume_that_refuses_it() {
        let resumable =
            retry_unsupported_message(ProcessingJobType::Digest, JobState::Failed, false);
        assert!(resumable.contains("nemo digest resume <run>"), "{resumable}");
        let empty = retry_unsupported_message(ProcessingJobType::Digest, JobState::Failed, true);
        assert!(!empty.contains("nemo digest resume <run>"), "{empty}");
        assert!(empty.contains("nemo digest run <séance> --abandon"), "{empty}");
        assert!(empty.contains("nemo doc list"), "{empty}");
    }
}
