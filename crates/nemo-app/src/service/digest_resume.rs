//! Diagnostic et reprise des runs Digest.

use super::*;

impl NemoApp {
    /// Cas d'usage typé de consultation des runs Digest reprenables.
    #[tracing::instrument(skip_all, fields(operation = "digest.list_resumable_digest_runs"))]
    pub fn list_resumable_digest_runs_use_case(
        &self,
        input: &crate::ListResumableDigestRunsInput,
    ) -> Result<ApplicationResult<Vec<DigestResumableRunSummary>>, AppError> {
        self.list_resumable_digest_runs(input.limit).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de consultation des diagnostics d'un run Digest.
    #[tracing::instrument(skip_all, fields(operation = "digest.digest_run_diagnostics"))]
    pub fn digest_run_diagnostics_use_case(
        &self,
        input: &crate::DigestRunDiagnosticsInput,
    ) -> Result<ApplicationResult<serde_json::Value>, AppError> {
        self.digest_run_diagnostics(&input.run_reference).map(ApplicationResult::ok)
    }
    /// Liste les derniers runs Digest non aboutis, avec l'état de leur opération
    /// nemo-ai. Une ligne peut être non reprenable si un autre processus détient
    /// le verrou ou si le run provient de l'ancien pipeline.
    pub fn list_resumable_digest_runs(
        &self,
        limit: usize,
    ) -> Result<Vec<DigestResumableRunSummary>, AppError> {
        if !(1..=100).contains(&limit) {
            return Err(CoreError::Conflict(
                "la limite des runs digest doit être comprise entre 1 et 100".to_owned(),
            )
            .into());
        }
        let mut summaries = self.scan_unfinished_digest_runs(None)?;
        summaries.truncate(limit);
        Ok(summaries)
    }

    /// Runs Digest non aboutis, du plus récent au plus ancien, éventuellement
    /// restreints à une séance.
    pub(super) fn scan_unfinished_digest_runs(
        &self,
        session_id: Option<&str>,
    ) -> Result<Vec<DigestResumableRunSummary>, AppError> {
        let ai_runs = nemo_ai::AiRunStore::open(&self.vault);
        let checkpoints = nemo_ai::AiCheckpointStore::open(&self.vault);
        let jobs = match session_id {
            Some(session_id) => self.digest_jobs_of_session(session_id)?,
            None => self.list_processing_jobs(None, MAX_DIGEST_RESUME_JOB_SCAN)?,
        };
        let mut summaries = Vec::new();
        for job in jobs {
            if job.job_type != ProcessingJobType::Digest
                || job.target.target_type() != "session"
                || session_id.is_some_and(|session_id| job.target.target_id() != session_id)
            {
                continue;
            }
            let details = self.show_processing_job(&job.id.to_string())?;
            let Some(run) = details.runs.last() else {
                continue;
            };
            // Un job annulé est abandonné, quel que soit l'état de sa dernière tentative.
            if details.job.state == JobState::Cancelled
                || (details.job.state, run.state)
                    == (JobState::Succeeded, ProcessingRunState::Succeeded)
            {
                continue;
            }
            let session_id = details.job.target.target_id().to_owned();
            let run_directory = PathBuf::from(".nemo/digests/runs")
                .join(&session_id)
                .join(format!("run-{}", run.id));
            let run_absolute = self.vault.resolve_relative(&run_directory)?;
            let directory_metadata = match fs::symlink_metadata(&run_absolute) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(CoreError::Persistence(format!(
                        "inspection du run digest : {error}"
                    ))
                    .into());
                }
            };
            if !directory_metadata.is_dir() || directory_metadata.file_type().is_symlink() {
                return Err(CoreError::Conflict(
                    "un dossier de run digest n'est pas sûr".to_owned(),
                )
                .into());
            }
            let engine_run =
                run.options.get("ai_operation_type").and_then(serde_json::Value::as_str)
                    == Some(super::digest_strategy::DIGEST_OPERATION_TYPE);
            let ai_operation_id = read_digest_manifest_operation_id(&run_absolute);
            let ai_record = match ai_operation_id.as_deref() {
                Some(operation_id) => ai_runs.get(operation_id)?,
                None => None,
            };
            let validated_steps = match ai_operation_id.as_deref() {
                Some(operation_id) => checkpoints.list(operation_id)?.len(),
                None => 0,
            };
            let mut unavailable_reason = None;
            let mut can_resume = false;
            let mut locked = false;
            if !engine_run {
                unavailable_reason = Some(
                    "run créé par l'ancien pipeline Digest : relance `nemo digest run`".to_owned(),
                );
            } else {
                let wait_for_release = !matches!(
                    (details.job.state, run.state),
                    (JobState::Running, ProcessingRunState::Running)
                );
                match (details.job.state, run.state) {
                    (JobState::Failed, ProcessingRunState::Failed)
                    | (JobState::Interrupted, ProcessingRunState::Interrupted)
                    | (JobState::Running, ProcessingRunState::Running) => {
                        match acquire_digest_run_lock(&self.vault, &run_directory, wait_for_release)
                        {
                            Ok(lock) => {
                                let _ = FileExt::unlock(&lock);
                                can_resume = true;
                            }
                            Err(error) if is_digest_run_busy(&error) => {
                                locked = true;
                                unavailable_reason = Some(DIGEST_RUN_BUSY_REASON.to_owned());
                            }
                            Err(error) => {
                                unavailable_reason = Some(error.to_string());
                            }
                        }
                    }
                    _ => {
                        unavailable_reason = Some(
                            "l'état du job et celui de sa dernière tentative ne permettent pas une reprise".to_owned(),
                        );
                    }
                }
            }
            let failure = run.failure.as_ref().or(details.job.failure.as_ref());
            let empty_result = failure.is_some_and(|failure| {
                failure.code == super::digest_strategy::EMPTY_DIGEST_FAILURE_CODE
            });
            // Abandonner reste possible tant que le run est libre ; le reprendre rejouerait
            // le même résultat vide.
            let abandonable = can_resume;
            if empty_result && can_resume {
                can_resume = false;
                unavailable_reason =
                    Some(super::digest_strategy::EMPTY_DIGEST_UNRESUMABLE_REASON.to_owned());
            }
            summaries.push(DigestResumableRunSummary {
                job_reference: details.job.id.short_ref(),
                run_id: run.id.to_string(),
                run_reference: run.id.short_ref(),
                session_id,
                job_state: details.job.state.to_string(),
                run_state: run.state.to_string(),
                ai_operation_id,
                ai_operation_state: ai_record.as_ref().map_or_else(
                    || "absent".to_owned(),
                    |record| {
                        serde_json::to_value(record.state)
                            .ok()
                            .and_then(|value| value.as_str().map(str::to_owned))
                            .unwrap_or_else(|| "unknown".to_owned())
                    },
                ),
                ai_executions: ai_record.as_ref().map_or(0, |record| record.executions),
                validated_steps,
                provider_profile_id: json_string_option(&run.options, "provider_profile_id"),
                model: json_string_option(&run.options, "model"),
                packet_id: json_string_option(&run.options, "packet_id"),
                attempt_count: details.job.attempt_count,
                legacy_pipeline: !engine_run,
                digest_input_fingerprint: run
                    .options
                    .get("digest_input_fingerprint")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
                can_resume,
                abandonable,
                locked,
                unavailable_reason,
                workload: run.options.get("workload").cloned(),
                failure_code: failure.map(|failure| failure.code.clone()),
                failure_message: failure.map(|failure| failure.message.clone()),
                empty_result,
            });
        }
        summaries.sort_by(|left, right| right.run_id.cmp(&left.run_id));
        Ok(summaries)
    }

    /// Diagnostic d'un run Digest : manifeste métier, état de l'opération
    /// nemo-ai et étapes validées (profil, modèle et usage de chacune).
    pub fn digest_run_diagnostics(
        &self,
        run_reference: &str,
    ) -> Result<serde_json::Value, AppError> {
        let location = match self.resolve_digest_run_location(run_reference) {
            Ok(location) => location,
            // Un run échoué, interrompu ou tué avant son manifeste n'est pas un run
            // validé : son diagnostic vient du job et de l'opération IA.
            Err(error)
                if !matches!(error, AppError::Core(CoreError::AmbiguousReference { .. })) =>
            {
                return match self.unfinished_digest_run_diagnostics(run_reference)? {
                    Some(diagnostics) => Ok(diagnostics),
                    None => Err(error),
                };
            }
            Err(error) => return Err(error),
        };
        let run_absolute = self.vault.resolve_relative(&location.run_directory)?;
        let manifest_bytes = read_regular_file_limited(
            &run_absolute.join("manifest.json"),
            MAX_DIGEST_REVIEW_ARTIFACT_BYTES,
        )?;
        let manifest: serde_json::Value =
            serde_json::from_slice(&manifest_bytes).map_err(|error| {
                CoreError::Persistence(format!("manifeste de run digest invalide : {error}"))
            })?;
        let ai_operation_id =
            manifest.get("ai_operation_id").and_then(serde_json::Value::as_str).map(str::to_owned);
        let (ai_run, steps) = match ai_operation_id.as_deref() {
            Some(operation_id) => {
                let record = nemo_ai::AiRunStore::open(&self.vault).get(operation_id)?;
                let steps = self.validated_step_records(operation_id)?;
                (record, steps)
            }
            None => (None, Vec::new()),
        };
        Ok(serde_json::json!({
            "run_reference": location.run_id.short_ref(),
            "provider_profile_id": location.provider_profile_id,
            "model": location.model,
            "status": manifest["status"],
            "generation_mode": manifest["generation_mode"],
            "token_usage": manifest["token_usage"],
            "calibrated_output_percent": manifest["calibrated_output_percent"],
            "workload": manifest["workload"],
            "ai_operation_id": ai_operation_id,
            "ai_run": ai_run,
            "validated_steps": steps,
        }))
    }

    /// Étapes validées d'une opération IA (profil, modèle et usage de chacune).
    fn validated_step_records(
        &self,
        operation_id: &str,
    ) -> Result<Vec<serde_json::Value>, AppError> {
        Ok(nemo_ai::AiCheckpointStore::open(&self.vault)
            .list(operation_id)?
            .into_iter()
            .map(|checkpoint| {
                serde_json::json!({
                    "stage": checkpoint.stage,
                    "provider_profile_id": checkpoint.provider_profile_id,
                    "model": checkpoint.model,
                    "prompt_version": checkpoint.prompt_version,
                    "usage": checkpoint.usage,
                    "created_at": checkpoint.created_at,
                })
            })
            .collect())
    }

    /// Diagnostic d'un run non abouti (échoué, interrompu, tué avant son
    /// manifeste), s'il existe ; `None` si aucune tentative ne porte cette référence.
    fn unfinished_digest_run_diagnostics(
        &self,
        run_reference: &str,
    ) -> Result<Option<serde_json::Value>, AppError> {
        let query = run_reference.trim();
        // Le disque désigne la séance du run : ses jobs sont lus directement, même
        // s'ils ne sont plus parmi les 100 plus récents.
        let mut sessions: Vec<String> = self
            .scan_digest_run_directories(query)?
            .into_iter()
            .map(|(_, session_id, _)| session_id)
            .collect();
        sessions.sort();
        sessions.dedup();
        let mut matches = Vec::new();
        for session_id in sessions {
            matches.extend(
                self.scan_unfinished_digest_runs(Some(&session_id))?
                    .into_iter()
                    .filter(|run| id_matches(&run.run_id, query)),
            );
        }
        let run = match matches.len() {
            0 => return Ok(None),
            1 => matches.remove(0),
            _ => {
                return Err(CoreError::AmbiguousReference {
                    reference: query.to_owned(),
                    matches: matches.iter().map(|run| run.run_reference.clone()).collect(),
                }
                .into());
            }
        };
        let run_absolute = self.vault.resolve_relative(
            PathBuf::from(".nemo/digests/runs")
                .join(&run.session_id)
                .join(format!("run-{}", run.run_id)),
        )?;
        let manifest = read_regular_file_limited(
            &run_absolute.join("manifest.json"),
            MAX_DIGEST_REVIEW_ARTIFACT_BYTES,
        )
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
        let ai_run = match run.ai_operation_id.as_deref() {
            Some(operation_id) => nemo_ai::AiRunStore::open(&self.vault).get(operation_id)?,
            None => None,
        };
        let note = if manifest.is_some() {
            "run non abouti"
        } else {
            "run arrêté de force avant l'écriture de son manifeste"
        };
        let advice = if run.can_resume {
            let run_ref = &run.run_reference;
            format!("reprends avec `nemo digest resume {run_ref}`")
        } else {
            run.unavailable_reason
                .clone()
                .unwrap_or_else(|| "ce run ne peut pas être repris".to_owned())
        };
        let validated_steps = match run.ai_operation_id.as_deref() {
            Some(operation_id) => self.validated_step_records(operation_id)?,
            None => Vec::new(),
        };
        Ok(Some(serde_json::json!({
            "run_reference": run.run_reference,
            "provider_profile_id": run.provider_profile_id,
            "model": run.model,
            "status": manifest.as_ref().map_or_else(
                || run.run_state.clone(),
                |manifest| manifest["status"].as_str().unwrap_or(&run.run_state).to_owned(),
            ),
            "job_state": run.job_state,
            "run_state": run.run_state,
            "generation_mode": manifest.as_ref().map(|manifest| manifest["generation_mode"].clone()),
            "ai_operation_id": run.ai_operation_id,
            "ai_run": ai_run,
            "validated_steps": validated_steps,
            "can_resume": run.can_resume,
            "workload": run.workload,
            "diagnostic": format!("{note} ; {advice}"),
        })))
    }

    /// Cas d'usage typé de reprise de Digest avec progression.
    #[tracing::instrument(skip_all, fields(operation = "digest.resume", run_id = tracing::field::Empty, ai_operation_id = tracing::field::Empty))]
    pub fn resume_digest_run_use_case(
        &self,
        input: &crate::ResumeDigestRunInput,
        route: nemo_ai::AiRoute<'_>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ApplicationResult<DigestRunOutcome>, AppError> {
        self.resume_digest_run_recorded(
            &input.run_reference,
            route,
            input.detail_level,
            input.workload.clone(),
            progress,
        )
        .map(ApplicationResult::ok)
    }

    pub fn resume_digest_run(
        &self,
        run_reference: &str,
        route: nemo_ai::AiRoute<'_>,
    ) -> Result<DigestRunOutcome, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.resume_digest_run_with_progress(
            run_reference,
            route,
            DigestDetailLevel::Detailed,
            &mut no_progress,
        )
    }

    /// Dernière tentative d'un job Digest dont une tentative plus ancienne porte
    /// cette référence : chaque reprise crée un nouveau run dans le même job, et
    /// la référence du run repris n'est alors plus celle d'un run listé.
    /// `None` si la référence ne désigne pas un run remplacé par une reprise.
    pub fn digest_run_replacement(
        &self,
        run_reference: &str,
    ) -> Result<Option<DigestRunReplacement>, AppError> {
        let query = run_reference.trim();
        if query.is_empty() {
            return Ok(None);
        }
        let mut sessions: Vec<String> = self
            .scan_digest_run_directories(query)?
            .into_iter()
            .map(|(_, session_id, _)| session_id)
            .collect();
        sessions.sort();
        sessions.dedup();
        for session_id in sessions {
            for job in self.digest_jobs_of_session(&session_id)? {
                let details = self.show_processing_job(&job.id.to_string())?;
                let Some((newest, older)) = details.runs.split_last() else {
                    continue;
                };
                if let Some(replaced) =
                    older.iter().find(|run| id_matches(&run.id.to_string(), query))
                {
                    return Ok(Some(DigestRunReplacement {
                        replaced_reference: replaced.id.short_ref(),
                        newest_reference: newest.id.short_ref(),
                        newest_succeeded: newest.state == ProcessingRunState::Succeeded,
                    }));
                }
            }
        }
        Ok(None)
    }

    /// Jobs Digest d'une séance, du plus récent au plus ancien, lus directement
    /// pour cette séance (le dépôt borne la liste à 100).
    pub(super) fn digest_jobs_of_session(
        &self,
        session_id: &str,
    ) -> Result<Vec<ProcessingJob>, AppError> {
        let Ok(session_id) = session_id.parse::<nemo_domain::SessionId>() else {
            return Ok(Vec::new());
        };
        Ok(self.repository.list_processing_jobs_for_target(
            nemo_domain::ProcessingTarget::Session(session_id),
            ProcessingJobType::Digest,
            MAX_DIGEST_RESUME_JOB_SCAN,
        )?)
    }

    /// Jobs Digest de séance dont la dernière tentative correspond à `query`.
    fn digest_resume_candidates(
        &self,
        jobs: Vec<ProcessingJob>,
        query: &str,
    ) -> Result<Vec<(ProcessingJobDetails, ProcessingRun)>, AppError> {
        let mut matches = Vec::new();
        for job in jobs {
            if job.job_type != ProcessingJobType::Digest || job.target.target_type() != "session" {
                continue;
            }
            let details = self.show_processing_job(&job.id.to_string())?;
            let Some(run) = details.runs.last() else {
                continue;
            };
            if id_matches(&run.id.to_string(), query) {
                let run = run.clone();
                matches.push((details, run));
            }
        }
        Ok(matches)
    }

    /// Retrouve le run à reprendre, vérifie qu'il l'est avec ce profil et verrouille son
    /// dossier. Renvoie le contexte de reprise, la séance et le paquet d'origine.
    pub(super) fn locate_digest_resume(
        &self,
        run_reference: &str,
        route: nemo_ai::AiRoute<'_>,
    ) -> Result<(DigestResumeContext, String, String), AppError> {
        let query = run_reference.trim();
        if query.is_empty() {
            return Err(CoreError::InvalidArgument(
                "la référence du run digest est vide ; `nemo digest runs list` montre les existants"
                    .to_owned(),
            )
            .into());
        }
        let mut matches = self.digest_resume_candidates(
            self.list_processing_jobs(None, MAX_DIGEST_RESUME_JOB_SCAN)?,
            query,
        )?;
        if matches.is_empty() {
            // Les 100 jobs les plus récents ne contiennent pas ce run : un run plus
            // ancien reste repris par sa référence. Le disque dit de quelle séance il
            // est, et les jobs de cette séance sont lus directement.
            let mut sessions: Vec<String> = self
                .scan_digest_run_directories(query)?
                .into_iter()
                .map(|(_, session_id, _)| session_id)
                .collect();
            sessions.sort();
            sessions.dedup();
            for session_id in sessions {
                let jobs = self.digest_jobs_of_session(&session_id)?;
                matches.extend(self.digest_resume_candidates(jobs, query)?);
            }
        }
        let (details, run) = match matches.len() {
            0 => {
                return Err(CoreError::NotFound {
                    entity: "run digest reprenable",
                    reference: query.to_owned(),
                }
                .into());
            }
            1 => matches.pop().ok_or_else(|| {
                CoreError::Conflict(
                    "aucun run digest ne correspond ; `nemo digest runs list` montre les existants"
                        .to_owned(),
                )
            })?,
            _ => {
                return Err(CoreError::AmbiguousReference {
                    reference: query.to_owned(),
                    matches: matches.iter().map(|(_, run)| run.id.short_ref()).collect(),
                }
                .into());
            }
        };
        if run.options.get("ai_operation_type").and_then(serde_json::Value::as_str)
            != Some(super::digest_strategy::DIGEST_OPERATION_TYPE)
        {
            return Err(CoreError::Conflict(
                "ce run a été créé par l'ancien pipeline Digest et ne peut pas être repris ; relance `nemo digest run`".to_owned(),
            )
            .into());
        }
        if !matches!(
            (details.job.state, run.state),
            (JobState::Failed, ProcessingRunState::Failed)
                | (JobState::Interrupted, ProcessingRunState::Interrupted)
                | (JobState::Running, ProcessingRunState::Running)
        ) {
            return Err(CoreError::Conflict(
                "la dernière tentative du job n'est ni échouée, ni interrompue, ni récupérable après arrêt".to_owned(),
            ).into());
        }
        let session_id = details.job.target.target_id().to_owned();
        let source_run_directory =
            PathBuf::from(".nemo/digests/runs").join(&session_id).join(format!("run-{}", run.id));
        let source_run_absolute = self.vault.resolve_relative(&source_run_directory)?;
        let source_metadata = fs::symlink_metadata(&source_run_absolute).map_err(|error| {
            CoreError::Persistence(format!("inspection du run source : {error}"))
        })?;
        if !source_metadata.is_dir() || source_metadata.file_type().is_symlink() {
            return Err(
                CoreError::Conflict("le dossier du run source n'est pas sûr".to_owned()).into()
            );
        }
        let source_lock = acquire_digest_run_lock(
            &self.vault,
            &source_run_directory,
            details.job.state != JobState::Running,
        )?;
        let expected_options = run.options.clone();
        let packet_id = expected_options
            .get("packet_id")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(|| {
                CoreError::Conflict("packet_id absent des métadonnées du run source".to_owned())
            })?;
        if expected_options.get("provider_profile_id").and_then(serde_json::Value::as_str)
            != Some(route.profile.id.as_str())
            || expected_options.get("model").and_then(serde_json::Value::as_str)
                != Some(route.profile.model.as_str())
        {
            return Err(CoreError::Conflict(
                "la reprise exige le même profil et le même modèle que le run source".to_owned(),
            )
            .into());
        }
        // L'opération nemo-ai est connue par le manifeste d'échec ; après un arrêt
        // brutal, le moteur la retrouve par l'empreinte des entrées.
        let ai_operation_id = read_digest_manifest_operation_id(&source_run_absolute);
        let resume_context = DigestResumeContext {
            job_reference: details.job.id.short_ref(),
            expected_options,
            source_run_directory,
            source_job_was_running: details.job.state == JobState::Running,
            ai_operation_id,
            _source_lock: source_lock,
        };
        Ok((resume_context, session_id, packet_id))
    }

    /// Charge de la reprise d'un run, mesurée avec les limites actuelles du profil
    /// sans appel fournisseur : plan entier, étapes déjà validées et charge consignée
    /// quand le run a été accepté. Le verrou du run n'est tenu que le temps du calcul.
    pub fn inspect_digest_resume_workload(
        &self,
        run_reference: &str,
        route: nemo_ai::AiRoute<'_>,
        detail_level: DigestDetailLevel,
        thresholds: &crate::WorkloadThresholds,
    ) -> Result<crate::DigestRunAssessment, AppError> {
        let (context, session_id, packet_id) = self.locate_digest_resume(run_reference, route)?;
        let options = &context.expected_options;
        let detail_level = options
            .get("digest_detail_level")
            .and_then(serde_json::Value::as_str)
            .and_then(DigestDetailLevel::parse)
            .unwrap_or(detail_level);
        let enrich =
            options.get("digest_enrichment").and_then(serde_json::Value::as_bool).unwrap_or(false);
        let stored = options
            .get("workload")
            .and_then(|value| serde_json::from_value::<crate::WorkloadRecord>(value.clone()).ok());
        let validated_steps = match context.ai_operation_id.as_deref() {
            Some(operation_id) => u64::try_from(
                nemo_ai::AiCheckpointStore::open(&self.vault).list(operation_id)?.len(),
            )
            .unwrap_or(u64::MAX),
            None => 0,
        };
        let mut no_progress = |_event: ExecutionProgress| {};
        let prepared = self.prepare_digest_input(
            &session_id,
            Some(packet_id.as_str()),
            super::digest_input::DigestInputSpec { detail_level, user_instructions: None, enrich },
            Some(&context),
            &mut no_progress,
        )?;
        let (_, _, workload) = self.plan_digest_workload(prepared, route, enrich)?;
        let decision = crate::DigestRunPlanDecision::Resume {
            run_reference: run_reference.trim().to_owned(),
            validated_steps,
            stored,
        };
        let assessment = workload.remaining(validated_steps).assess(thresholds);
        Ok(crate::DigestRunAssessment {
            decision,
            workload: Some(workload),
            assessment: Some(assessment),
        })
    }

    /// Reprend un run Digest échoué ou interrompu sur la même opération nemo-ai :
    /// seules les étapes non validées sont rejouées. Aucune limite métier de
    /// tentatives ne s'applique ; le nombre d'exécutions reste visible.
    pub fn resume_digest_run_with_progress(
        &self,
        run_reference: &str,
        route: nemo_ai::AiRoute<'_>,
        detail_level: DigestDetailLevel,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<DigestRunOutcome, AppError> {
        self.resume_digest_run_recorded(run_reference, route, detail_level, None, progress)
    }

    /// Reprise d'un run Digest qui consigne en plus la charge acceptée par l'appelant.
    pub(super) fn resume_digest_run_recorded(
        &self,
        run_reference: &str,
        route: nemo_ai::AiRoute<'_>,
        detail_level: DigestDetailLevel,
        workload: Option<crate::WorkloadRecord>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<DigestRunOutcome, AppError> {
        progress(ExecutionProgress::activity("Inspection du run à reprendre"));
        let (resume_context, session_id, packet_id) =
            self.locate_digest_resume(run_reference, route)?;
        self.run_digest_internal(
            super::digest_run::DigestRunRequest {
                session_reference: &session_id,
                packet_reference: Some(packet_id.as_str()),
                route,
                detail_level,
                user_instructions: None,
                resume: Some(resume_context),
                policy: nemo_ai::AiRunPolicy::ReuseOrResume,
                enrich: false,
                workload,
            },
            progress,
        )
    }
}

/// Identifiant de l'opération nemo-ai inscrit dans le manifeste d'un run.
fn read_digest_manifest_operation_id(run_absolute: &Path) -> Option<String> {
    read_regular_file_limited(&run_absolute.join("manifest.json"), MAX_DIGEST_REVIEW_ARTIFACT_BYTES)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|manifest| {
            manifest.get("ai_operation_id").and_then(serde_json::Value::as_str).map(str::to_owned)
        })
}
