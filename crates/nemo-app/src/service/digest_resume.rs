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
    /// Liste les derniers runs Map-Reduce disposant de checkpoints inspectables.
    /// Une ligne peut être non reprenable si un autre processus détient le verrou
    /// ou si l'état SQLite et le manifeste ne concordent pas.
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
        let jobs = self.list_processing_jobs(None, MAX_DIGEST_RESUME_JOB_SCAN)?;
        let mut summaries = Vec::new();
        for job in jobs {
            if job.job_type != ProcessingJobType::Digest || job.target.target_type() != "session" {
                continue;
            }
            let details = self.show_processing_job(&job.id.to_string())?;
            let Some(run) = details.runs.last() else {
                continue;
            };
            if run.options.get("generation_mode").and_then(serde_json::Value::as_str)
                != Some("map_reduce")
            {
                continue;
            }
            if matches!(
                (details.job.state, run.state),
                (JobState::Succeeded, ProcessingRunState::Succeeded)
                    | (JobState::Cancelled, ProcessingRunState::Cancelled)
            ) {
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
            let pipeline = match DigestPipelineStore::open(&self.vault, &run_directory) {
                Ok(store) => store,
                Err(error) => {
                    summaries.push(DigestResumableRunSummary {
                        job_reference: details.job.id.short_ref(),
                        run_id: run.id.to_string(),
                        run_reference: run.id.short_ref(),
                        session_id,
                        job_state: details.job.state.to_string(),
                        run_state: run.state.to_string(),
                        map_checkpoint_state: "invalid".to_owned(),
                        provider_profile_id: json_string_option(
                            &run.options,
                            "provider_profile_id",
                        ),
                        model: json_string_option(&run.options, "model"),
                        packet_id: json_string_option(&run.options, "packet_id"),
                        map_unit_count: 0,
                        map_succeeded_count: 0,
                        attempt_count: details.job.attempt_count,
                        max_attempts: details.job.max_attempts,
                        can_resume: false,
                        unavailable_reason: Some(format!("checkpoints invalides : {error}")),
                        failure_code: run
                            .failure
                            .as_ref()
                            .or(details.job.failure.as_ref())
                            .map(|failure| failure.code.clone()),
                        failure_message: run
                            .failure
                            .as_ref()
                            .or(details.job.failure.as_ref())
                            .map(|failure| failure.message.clone()),
                        failed_map_unit: None,
                        map_unit_error: None,
                    });
                    continue;
                }
            };
            let reduce_checkpoint_validation =
                validate_existing_digest_reduce_checkpoints(&self.vault, &pipeline);
            let map_unit_count = pipeline.manifest().units.len();
            let map_succeeded_count = pipeline
                .manifest()
                .units
                .iter()
                .filter(|unit| unit.status == crate::DigestMapUnitStatus::Succeeded)
                .count();
            let map_checkpoint_state = serde_json::to_value(pipeline.manifest().status)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_else(|| "unknown".to_owned());
            let mut can_resume = false;
            let mut unavailable_reason = reduce_checkpoint_validation
                .as_ref()
                .err()
                .map(|error| format!("checkpoints Reduce invalides : {error}"));
            if unavailable_reason.is_some() {
                can_resume = false;
            } else if details.job.attempt_count >= details.job.max_attempts {
                unavailable_reason = Some(format!(
                    "nombre maximal de tentatives atteint ({}/{})",
                    details.job.attempt_count, details.job.max_attempts
                ));
            } else {
                match (details.job.state, run.state) {
                    (JobState::Failed, ProcessingRunState::Failed)
                    | (JobState::Interrupted, ProcessingRunState::Interrupted) => {
                        match acquire_digest_run_lock(&self.vault, &run_directory, true) {
                            Ok(lock) => {
                                let _ = FileExt::unlock(&lock);
                                can_resume = true;
                            }
                            Err(error) => unavailable_reason = Some(error.to_string()),
                        }
                    }
                    (JobState::Running, ProcessingRunState::Running) => {
                        match acquire_digest_run_lock(&self.vault, &run_directory, false) {
                            Ok(lock) => {
                                let _ = FileExt::unlock(&lock);
                                can_resume = true;
                            }
                            Err(error) => unavailable_reason = Some(error.to_string()),
                        }
                    }
                    _ => unavailable_reason = Some(
                        "l'état du job et celui de sa dernière tentative ne permettent pas une reprise".to_owned(),
                    ),
                }
            }
            let failed_map_checkpoint = pipeline
                .manifest()
                .units
                .iter()
                .find(|unit| unit.status == crate::DigestMapUnitStatus::Failed);
            let failure = run.failure.as_ref().or(details.job.failure.as_ref());
            summaries.push(DigestResumableRunSummary {
                job_reference: details.job.id.short_ref(),
                run_id: run.id.to_string(),
                run_reference: run.id.short_ref(),
                session_id,
                job_state: details.job.state.to_string(),
                run_state: run.state.to_string(),
                map_checkpoint_state,
                provider_profile_id: json_string_option(&run.options, "provider_profile_id"),
                model: json_string_option(&run.options, "model"),
                packet_id: json_string_option(&run.options, "packet_id"),
                map_unit_count,
                map_succeeded_count,
                attempt_count: details.job.attempt_count,
                max_attempts: details.job.max_attempts,
                can_resume,
                unavailable_reason,
                failure_code: failure.map(|failure| failure.code.clone()),
                failure_message: failure.map(|failure| failure.message.clone()),
                failed_map_unit: failed_map_checkpoint.map(|unit| unit.work_unit_id.clone()),
                map_unit_error: failed_map_checkpoint.and_then(|unit| unit.last_error.clone()),
            });
        }
        summaries.sort_by(|left, right| right.run_id.cmp(&left.run_id));
        summaries.truncate(limit);
        Ok(summaries)
    }

    /// Reprend un run Map-Reduce échoué ou interrompu dans une nouvelle tentative
    /// du même job. Les checkpoints sont copiés vers le nouveau run sans modifier
    /// l'historique immuable de la tentative source.
    pub fn digest_run_diagnostics(
        &self,
        run_reference: &str,
    ) -> Result<serde_json::Value, AppError> {
        let location = self.resolve_digest_run_location(run_reference)?;
        let manifest_relative = location.run_directory.join("manifest.json");
        let manifest_absolute = self.vault.resolve_relative(&manifest_relative)?;
        let manifest_bytes =
            read_regular_file_limited(&manifest_absolute, MAX_DIGEST_REVIEW_ARTIFACT_BYTES)?;
        let manifest: serde_json::Value =
            serde_json::from_slice(&manifest_bytes).map_err(|error| {
                CoreError::Persistence(format!("manifeste de run digest invalide : {error}"))
            })?;
        let read_index = |key: &str| -> Result<serde_json::Value, AppError> {
            let path = manifest["files"][key].as_str().ok_or_else(|| {
                CoreError::Persistence(format!("chemin `{key}` absent du manifeste digest"))
            })?;
            let absolute = self.vault.resolve_relative(path)?;
            let bytes = read_regular_file_limited(&absolute, MAX_DIGEST_REVIEW_ARTIFACT_BYTES)?;
            serde_json::from_slice(&bytes).map_err(|error| {
                CoreError::Persistence(format!("index `{key}` du run digest invalide : {error}"))
                    .into()
            })
        };
        let request_index = read_index("request")?;
        let response_index = read_index("raw_response")?;
        let usage_attempts = if let Some(path) = manifest["files"]["usage"].as_str() {
            let absolute = self.vault.resolve_relative(path)?;
            let bytes = read_regular_file_limited(&absolute, MAX_DIGEST_REVIEW_ARTIFACT_BYTES)?;
            let usage_paths: Vec<String> = serde_json::from_slice(&bytes).map_err(|error| {
                CoreError::Persistence(format!("index d'usage du run digest invalide : {error}"))
            })?;
            usage_paths
                .iter()
                .map(|usage_path| {
                    let absolute = self.vault.resolve_relative(usage_path)?;
                    let bytes =
                        read_regular_file_limited(&absolute, MAX_DIGEST_REVIEW_ARTIFACT_BYTES)?;
                    serde_json::from_slice::<serde_json::Value>(&bytes).map_err(|error| {
                        CoreError::Persistence(format!(
                            "artefact d'usage `{usage_path}` invalide : {error}"
                        ))
                        .into()
                    })
                })
                .collect::<Result<Vec<_>, AppError>>()?
        } else {
            response_index["attempts"].as_array().cloned().unwrap_or_default()
        };
        let mut calibration_samples =
            BTreeMap::<(String, String, String), (Vec<u64>, Vec<u64>)>::new();
        for attempt in &usage_attempts {
            let stage = attempt["stage"].as_str().unwrap_or("single_shot").to_owned();
            let provider = attempt["provider"]
                .as_str()
                .or_else(|| attempt["provider_id"].as_str())
                .unwrap_or("unknown")
                .to_owned();
            let model = attempt["model"].as_str().unwrap_or("unknown").to_owned();
            let entry = calibration_samples.entry((stage, provider, model)).or_default();
            if let Some(output_tokens) = attempt["actual_output_tokens"].as_u64() {
                entry.0.push(output_tokens);
            }
            if let (Some(estimated), Some(reported)) = (
                attempt["estimated_input_tokens"].as_u64(),
                attempt["reported_input_tokens"].as_u64(),
            ) {
                entry.1.push(estimated.abs_diff(reported));
            }
        }
        let calibration = calibration_samples
            .into_iter()
            .map(|((stage, provider, model), (output_tokens, input_error_tokens))| {
                serde_json::json!({
                    "stage": stage,
                    "provider": provider,
                    "model": model,
                    "output_tokens": percentile_stats(&output_tokens),
                    "input_estimation_error_tokens": percentile_stats(&input_error_tokens),
                })
            })
            .collect::<Vec<_>>();
        let calibration_history = match (
            manifest["provider_kind"].as_str(),
            manifest["model"].as_str(),
            manifest["tokenizer_version"].as_str(),
        ) {
            (Some(provider), Some(model), Some(tokenizer_version)) => {
                read_digest_calibration(&self.vault, provider, model, tokenizer_version)?
            }
            _ => None,
        };
        let mut historical_output_ratios = BTreeMap::<(String, String), Vec<u64>>::new();
        if let Some(history) = &calibration_history {
            for record in &history.records {
                if let Some(output_tokens) = record.actual_output_tokens {
                    if let Some(ratio) = output_tokens
                        .saturating_mul(100)
                        .saturating_add(record.estimated_input_tokens.saturating_sub(1))
                        .checked_div(record.estimated_input_tokens)
                    {
                        historical_output_ratios
                            .entry((record.stage.clone(), record.content_type.clone()))
                            .or_default()
                            .push(ratio);
                    }
                }
            }
        }
        let calibration_history_summary = serde_json::json!({
            "sample_count": calibration_history.as_ref().map_or(0, |history| history.records.len()),
            "output_ratio_p50_p90_p95": historical_output_ratios
                .into_iter()
                .map(|((stage, content_type), ratios)| serde_json::json!({
                    "stage": stage,
                    "content_type": content_type,
                    "percentiles": percentile_stats(&ratios),
                }))
                .collect::<Vec<_>>(),
        });
        Ok(serde_json::json!({
            "run_reference": location.run_id.short_ref(),
            "provider_profile_id": location.provider_profile_id,
            "model": location.model,
            "budgets": manifest["digest_token_budgets"],
            "token_usage": manifest["token_usage"],
            "usage_attempts": usage_attempts,
            "calibration": calibration,
            "calibration_history": calibration_history_summary,
            "request_index": request_index,
            "response_index": response_index,
        }))
    }

    /// Cas d'usage typé de reprise de Digest avec progression.
    #[tracing::instrument(skip_all, fields(operation = "digest.resume", run_id = tracing::field::Empty, ai_operation_id = tracing::field::Empty))]
    pub fn resume_digest_run_use_case(
        &self,
        input: &crate::ResumeDigestRunInput,
        provider_profile: &ProviderProfile,
        provider: &dyn LlmProvider,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ApplicationResult<DigestRunOutcome>, AppError> {
        self.resume_digest_run_with_force_and_detail_level_and_progress(
            &input.run_reference,
            provider_profile,
            provider,
            input.force,
            input.detail_level,
            progress,
        )
        .map(ApplicationResult::ok)
    }

    pub fn resume_digest_run(
        &self,
        run_reference: &str,
        provider_profile: &ProviderProfile,
        provider: &dyn LlmProvider,
    ) -> Result<DigestRunOutcome, AppError> {
        self.resume_digest_run_with_force(run_reference, provider_profile, provider, false)
    }

    /// Reprise explicite ; `force` ajoute au maximum une tentative si le plafond
    /// normal du job est épuisé. Les vérifications d'intégrité et de configuration
    /// restent obligatoires et le plafond absolu est fixé à quinze tentatives.
    pub fn resume_digest_run_with_force(
        &self,
        run_reference: &str,
        provider_profile: &ProviderProfile,
        provider: &dyn LlmProvider,
        force: bool,
    ) -> Result<DigestRunOutcome, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.resume_digest_run_with_force_and_progress(
            run_reference,
            provider_profile,
            provider,
            force,
            &mut no_progress,
        )
    }

    /// Reprend un run en publiant les étapes longues à l'appelant.
    pub fn resume_digest_run_with_force_and_progress(
        &self,
        run_reference: &str,
        provider_profile: &ProviderProfile,
        provider: &dyn LlmProvider,
        force: bool,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<DigestRunOutcome, AppError> {
        self.resume_digest_run_with_force_and_detail_level_and_progress(
            run_reference,
            provider_profile,
            provider,
            force,
            DigestDetailLevel::Detailed,
            progress,
        )
    }

    pub fn resume_digest_run_with_force_and_detail_level_and_progress(
        &self,
        run_reference: &str,
        provider_profile: &ProviderProfile,
        provider: &dyn LlmProvider,
        force: bool,
        detail_level: DigestDetailLevel,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<DigestRunOutcome, AppError> {
        progress(ExecutionProgress::activity("Inspection des checkpoints du run"));
        let query = run_reference.trim();
        if query.is_empty() {
            return Err(CoreError::Conflict("référence de run digest vide".to_owned()).into());
        }
        let jobs = self.list_processing_jobs(None, MAX_DIGEST_RESUME_JOB_SCAN)?;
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
        let (details, run) = match matches.len() {
            0 => {
                return Err(CoreError::NotFound {
                    entity: "run digest reprenable",
                    reference: query.to_owned(),
                }
                .into());
            }
            1 => matches
                .pop()
                .ok_or_else(|| CoreError::Conflict("sélection du run impossible".to_owned()))?,
            _ => {
                return Err(CoreError::AmbiguousReference {
                    reference: query.to_owned(),
                    matches: matches.iter().map(|(_, run)| run.id.short_ref()).collect(),
                }
                .into());
            }
        };
        if run.options.get("generation_mode").and_then(serde_json::Value::as_str)
            != Some("map_reduce")
        {
            return Err(CoreError::Conflict(
                "seuls les runs Map-Reduce possèdent des checkpoints reprenables".to_owned(),
            )
            .into());
        }
        let attempt_limit_exhausted = details.job.attempt_count >= details.job.max_attempts;
        if attempt_limit_exhausted && !force {
            return Err(CoreError::Conflict(format!(
                "le job a atteint son nombre maximal de tentatives ({}/{}); utilise `nemo digest resume {}` avec `--force` pour autoriser une tentative supplémentaire (plafond absolu : {})",
                details.job.attempt_count, details.job.max_attempts, query, MAX_FORCED_DIGEST_JOB_ATTEMPTS
            )).into());
        }
        if attempt_limit_exhausted && details.job.max_attempts >= MAX_FORCED_DIGEST_JOB_ATTEMPTS {
            return Err(CoreError::Conflict(format!(
                "plafond absolu atteint : Nemo autorise au maximum {MAX_FORCED_DIGEST_JOB_ATTEMPTS} tentatives pour un job digest"
            )).into());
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
        let source_lock = acquire_digest_run_lock(
            &self.vault,
            &source_run_directory,
            details.job.state != JobState::Running,
        )?;
        let pipeline =
            DigestPipelineStore::open(&self.vault, &source_run_directory).map_err(|error| {
                CoreError::Persistence(format!("validation des checkpoints source : {error}"))
            })?;
        validate_existing_digest_reduce_checkpoints(&self.vault, &pipeline).map_err(|error| {
            CoreError::Conflict(format!("validation des checkpoints Reduce source : {error}"))
        })?;
        let expected_options = run.options.clone();
        let packet_id = expected_options
            .get("packet_id")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(|| {
                CoreError::Conflict("packet_id absent des métadonnées du run source".to_owned())
            })?;
        let packet_sha256 = expected_options
            .get("packet_sha256")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                CoreError::Conflict("packet_sha256 absent des métadonnées du run source".to_owned())
            })?;
        if pipeline.plan().packet_id != packet_id || pipeline.plan().packet_sha256 != packet_sha256
        {
            return Err(CoreError::Conflict(
                "le plan checkpointé ne correspond pas à l'identité du paquet du run source"
                    .to_owned(),
            )
            .into());
        }
        let (packet, packet_path, actual_packet_sha256) =
            self.load_prepared_digest_packet(&session_id, Some(packet_id.as_str()))?;
        if packet.packet_id != packet_id
            || actual_packet_sha256 != packet_sha256
            || packet_path != run.input_manifest_path
        {
            return Err(CoreError::Conflict(
                "le paquet préparé source a changé ou ne correspond plus aux métadonnées du run"
                    .to_owned(),
            )
            .into());
        }
        if expected_options.get("provider_profile_id").and_then(serde_json::Value::as_str)
            != Some(provider_profile.id.as_str())
            || expected_options.get("provider_kind").and_then(serde_json::Value::as_str)
                != Some(provider_profile.kind.as_str())
            || expected_options.get("model").and_then(serde_json::Value::as_str)
                != Some(provider_profile.model.as_str())
        {
            return Err(CoreError::Conflict(
                "la reprise exige le même profil, le même type de fournisseur et le même modèle que le run source".to_owned(),
            ).into());
        }
        let resume_context = DigestResumeContext {
            job_reference: details.job.id.short_ref(),
            expected_options,
            expected_prompt_version: run.prompt_version.clone(),
            expected_schema_version: run.schema_version.clone(),
            source_run_directory,
            source_job_was_running: details.job.state == JobState::Running,
            extend_attempt_limit: attempt_limit_exhausted && force,
            _source_lock: source_lock,
        };
        self.run_digest_internal(
            &session_id,
            Some(packet_id.as_str()),
            provider_profile,
            provider,
            detail_level,
            None,
            Some(resume_context),
            progress,
        )
    }
}
