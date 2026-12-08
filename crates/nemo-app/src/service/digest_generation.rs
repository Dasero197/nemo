//! Génération initiale du Digest et orchestration du pipeline.

use super::*;

impl NemoApp {
    /// Génère un digest depuis un paquet préparé, valide ses preuves et conserve
    /// chaque tentative dans le système de jobs/runs ainsi que dans le vault.
    /// Une sortie valide reste `needs_review` : seule la revue humaine peut l'adopter.
    pub fn run_digest(
        &self,
        session_reference: &str,
        packet_reference: Option<&str>,
        provider_profile: &ProviderProfile,
        provider: &dyn LlmProvider,
    ) -> Result<DigestRunOutcome, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.run_digest_with_progress(
            session_reference,
            packet_reference,
            provider_profile,
            provider,
            &mut no_progress,
        )
    }

    fn resolve_digest_user_instructions(
        vault: &Vault,
        supplied: Option<&str>,
        resume_context: Option<&DigestResumeContext>,
    ) -> Result<Option<String>, AppError> {
        let instructions = if let Some(resume) = resume_context {
            let expected_hash = resume
                .expected_options
                .get("user_instructions_sha256")
                .and_then(serde_json::Value::as_str);
            match expected_hash {
                Some(expected_hash) => {
                    let expected_bytes = resume
                        .expected_options
                        .get("user_instructions_bytes")
                        .and_then(serde_json::Value::as_u64)
                        .ok_or_else(|| {
                            CoreError::Conflict(
                                "la taille de la consigne est absente des options du run source"
                                    .to_owned(),
                            )
                        })?;
                    let path = resume.source_run_directory.join("user-instructions.txt");
                    let absolute = vault.resolve_relative(&path)?;
                    let bytes = read_regular_file_limited(
                        &absolute,
                        crate::MAX_DIGEST_USER_INSTRUCTIONS_BYTES as u64,
                    )?;
                    let actual_hash = hex::encode(Sha256::digest(&bytes));
                    if actual_hash != expected_hash
                        || u64::try_from(bytes.len()).unwrap_or(u64::MAX) != expected_bytes
                    {
                        return Err(CoreError::Conflict(
                            "la consigne sauvegardée du run source ne correspond plus à son empreinte"
                                .to_owned(),
                        )
                        .into());
                    }
                    Some(String::from_utf8(bytes).map_err(|error| {
                        CoreError::Persistence(format!(
                            "la consigne sauvegardée n'est plus du texte UTF-8 : {error}"
                        ))
                    })?)
                }
                None => {
                    if resume.expected_options.get("user_instructions_sha256").is_some()
                        || resume.expected_options.get("user_instructions_bytes").is_some()
                    {
                        return Err(CoreError::Conflict(
                            "les métadonnées de consigne du run source sont invalides".to_owned(),
                        )
                        .into());
                    }
                    None
                }
            }
        } else {
            supplied.map(str::to_owned)
        };
        validate_digest_user_instructions(instructions.as_deref())?;
        Ok(instructions)
    }

    /// Cas d'usage typé de génération Digest avec fournisseur et progression injectés.
    #[tracing::instrument(skip_all, fields(operation = "digest.run", run_id = tracing::field::Empty, ai_operation_id = tracing::field::Empty))]
    pub fn run_digest_use_case(
        &self,
        input: &crate::RunDigestInput,
        provider_profile: &ProviderProfile,
        provider: &dyn LlmProvider,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ApplicationResult<DigestRunOutcome>, AppError> {
        self.run_digest_with_detail_level_and_progress(input, provider_profile, provider, progress)
            .map(ApplicationResult::ok)
    }

    /// Génère un digest en publiant les étapes longues à l'appelant.
    pub fn run_digest_with_progress(
        &self,
        session_reference: &str,
        packet_reference: Option<&str>,
        provider_profile: &ProviderProfile,
        provider: &dyn LlmProvider,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<DigestRunOutcome, AppError> {
        self.run_digest_with_detail_level_and_progress(
            &crate::RunDigestInput {
                session_reference: session_reference.to_owned(),
                packet_reference: packet_reference.map(str::to_owned),
                detail_level: DigestDetailLevel::Detailed,
                user_instructions: None,
            },
            provider_profile,
            provider,
            progress,
        )
    }

    pub fn run_digest_with_detail_level_and_progress(
        &self,
        input: &crate::RunDigestInput,
        provider_profile: &ProviderProfile,
        provider: &dyn LlmProvider,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<DigestRunOutcome, AppError> {
        self.run_digest_internal(
            &input.session_reference,
            input.packet_reference.as_deref(),
            provider_profile,
            provider,
            input.detail_level,
            input.user_instructions.as_deref(),
            None,
            progress,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_digest_internal(
        &self,
        session_reference: &str,
        packet_reference: Option<&str>,
        provider_profile: &ProviderProfile,
        provider: &dyn LlmProvider,
        detail_level: DigestDetailLevel,
        user_instructions: Option<&str>,
        resume_context: Option<DigestResumeContext>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<DigestRunOutcome, AppError> {
        progress(ExecutionProgress::activity("Validation du profil fournisseur"));
        provider_profile
            .validate()
            .map_err(|error| nemo_llm::LlmError::InvalidRequest(error.to_string()))?;
        if provider.id() != provider_profile.kind.as_str() {
            return Err(nemo_llm::LlmError::InvalidRequest(
                "l'adaptateur ne correspond pas au type du profil fournisseur".to_owned(),
            )
            .into());
        }
        if !provider.capabilities().structured_json {
            return Err(nemo_llm::LlmError::Unsupported(
                "le fournisseur ne prend pas en charge les sorties JSON structurées".to_owned(),
            )
            .into());
        }
        let detail_level = resume_context
            .as_ref()
            .and_then(|resume| resume.expected_options.get("digest_detail_level"))
            .and_then(serde_json::Value::as_str)
            .and_then(DigestDetailLevel::parse)
            .unwrap_or(detail_level);

        // Les routeurs multi-profils gèrent quotas/retry/cooldown par route.
        // Un profil isolé reçoit le même gestionnaire runtime partagé du processus.
        let managed_provider = if provider.manages_retry_policy() {
            None
        } else {
            Some(ManagedProvider::new_with_digest_budget_ratios(
                provider,
                provider_profile.id.clone(),
                provider_profile.runtime.clone(),
                provider_profile.retry_policy,
                provider_profile.digest_budget_ratios.clone(),
                ProviderRuntimeManager::global(),
            )?)
        };
        let provider: &dyn LlmProvider =
            managed_provider.as_ref().map_or(provider, |managed| managed as &dyn LlmProvider);

        let session = self.resolve_session(session_reference)?;
        if session.status == SessionStatus::Archived {
            return Err(CoreError::Conflict(
                "impossible de générer un digest pour une séance archivée".to_owned(),
            )
            .into());
        }
        let course = self.repository.get_course(session.course_id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "cours", reference: session.course_id.to_string() }
        })?;
        if course.status == CourseStatus::Archived {
            return Err(CoreError::Conflict(
                "impossible de générer un digest pour un cours archivé".to_owned(),
            )
            .into());
        }

        progress(ExecutionProgress::activity("Chargement du paquet préparé"));
        let (packet, packet_path, packet_sha256) =
            self.load_prepared_digest_packet(&session.id.to_string(), packet_reference)?;
        if packet.chunks.is_empty() {
            return Err(CoreError::Conflict(
                "le paquet ne contient aucun extrait exploitable ; aucun appel IA n'a été effectué"
                    .to_owned(),
            )
            .into());
        }
        let evidence_sources = digest_evidence_sources(&packet)?;
        let user_instructions = Self::resolve_digest_user_instructions(
            &self.vault,
            user_instructions,
            resume_context.as_ref(),
        )?;
        progress(ExecutionProgress::activity(
            "Comptabilisation locale du prompt et planification adaptative",
        ));
        let (calibrated_provider_profile, calibration_output_p95_percent) =
            apply_digest_calibration(&self.vault, provider_profile)?;
        let provider_profile = &calibrated_provider_profile;
        let budgets = provider_profile.digest_token_budgets().map_err(|error| {
            CoreError::Conflict(format!("capacités du profil Digest invalides : {error}"))
        })?;
        let token_estimator = provider_profile.digest_tokenizer_id();
        let plan_configuration = DigestPlanConfiguration {
            target_content_tokens: budgets.map_input_tokens,
            overlap_tokens: budgets.map_overlap_tokens,
            token_estimator: token_estimator.clone(),
        };
        let plan_result = match user_instructions.as_deref() {
            Some(instructions) => build_digest_generation_plan_for_safe_requests_with_instructions(
                &packet,
                &packet_sha256,
                plan_configuration,
                provider_profile,
                Some(instructions),
            ),
            None => build_digest_generation_plan_for_safe_requests(
                &packet,
                &packet_sha256,
                plan_configuration,
                provider_profile,
            ),
        };
        let mut generation_plan = plan_result.map_err(|error| {
            CoreError::Conflict(format!("planification du digest impossible : {error}"))
        })?;
        let user_instructions_sha256 = user_instructions
            .as_deref()
            .map(|instructions| hex::encode(Sha256::digest(instructions.as_bytes())));
        let user_instructions_bytes = user_instructions.as_ref().map_or(0, String::len);
        let single_shot_user_prompt = build_digest_user_prompt_with_instructions(
            &packet,
            detail_level,
            user_instructions.as_deref(),
        )?;
        let single_shot_system_prompt = digest_system_prompt().to_owned();
        let single_shot_response_schema = digest_generation_schema()?;
        // Estime l'ensemble du contexte transmis : consignes système, message
        // utilisateur et schéma JSON. Le mode one-shot/Map-Reduce ne doit pas
        // ignorer le coût du schéma ou des instructions provider.
        let canonical_prompt = CanonicalPrompt {
            system_instructions: single_shot_system_prompt.clone(),
            user_prompt: single_shot_user_prompt.clone(),
            source_content: packet
                .chunks
                .iter()
                .map(|chunk| chunk.content.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            json_schema: serde_json::to_string(&single_shot_response_schema).map_err(|error| {
                CoreError::Persistence(format!(
                    "sérialisation canonique du schéma digest : {error}"
                ))
            })?,
            metadata: String::new(),
            tools: String::new(),
            conversation_overhead: String::from("{\"role\":\"user\"}"),
            multimodal_descriptors: String::new(),
        };
        let (single_shot_safe, accounting, _) = BudgetEngine::safe_request(
            provider_profile,
            &canonical_prompt,
            u64::from(budgets.single_shot_output_tokens),
        )
        .map_err(|error| {
            CoreError::Conflict(format!("comptabilisation locale du prompt impossible : {error}"))
        })?;
        let single_shot_prompt_tokens = accounting.upper_bound_total_tokens;
        let single_shot_content_tokens = accounting.user_prompt_tokens;
        let single_shot_expected_output_tokens =
            single_shot_content_tokens.saturating_mul(u64::from(
                provider_profile.model_contract.output_estimation.expected_output_percent_of_input,
            )) / 100;
        // Le choix one-shot/Map-Reduce utilise les budgets d'entrée ET une
        // estimation de la sortie attendue dérivée des ratios du profil actif.
        // Aucun seuil absolu n'est propre à l'application ou au fournisseur.
        let generation_mode = if resume_context.is_some() {
            DigestGenerationMode::MapReduce
        } else if single_shot_safe {
            select_digest_generation_mode(
                single_shot_prompt_tokens,
                single_shot_expected_output_tokens,
                budgets.single_shot_input_tokens,
                budgets.single_shot_output_tokens,
            )
        } else {
            DigestGenerationMode::MapReduce
        };
        let input_budget_tokens = match generation_mode {
            DigestGenerationMode::SingleShot => budgets.single_shot_input_tokens,
            DigestGenerationMode::MapReduce => budgets.map_input_tokens,
        };
        let initial_output_budget_tokens = match generation_mode {
            DigestGenerationMode::SingleShot => budgets.single_shot_output_tokens,
            DigestGenerationMode::MapReduce => budgets.map_output_tokens,
        };
        let reduce_configuration = DigestReduceConfiguration {
            target_input_tokens: budgets.reduce_input_tokens,
            max_children: budgets.reduce_max_children,
            token_estimator: token_estimator.clone(),
        };
        if let Some(resume) = resume_context.as_ref() {
            let source_pipeline = DigestPipelineStore::open(
                &self.vault,
                &resume.source_run_directory,
            )
            .map_err(|error| {
                CoreError::Persistence(format!("relecture du plan Map-Reduce source : {error}"))
            })?;
            let source_plan = source_pipeline.plan().clone();
            if source_plan.packet_id != packet.packet_id
                || source_plan.packet_sha256 != packet_sha256
            {
                return Err(CoreError::Conflict(
                    "le plan Map-Reduce source ne correspond plus au paquet préparé".to_owned(),
                )
                .into());
            }
            for unit in &source_plan.work_units {
                // Une unité déjà validée sera réutilisée sans nouvel appel fournisseur.
                // Seules les unités encore à exécuter doivent tenir dans le contexte courant.
                let unit_is_succeeded =
                    source_pipeline.map_unit_succeeded(&unit.work_unit_id).map_err(|error| {
                        CoreError::Persistence(format!(
                            "lecture du checkpoint Map `{}` : {error}",
                            unit.work_unit_id,
                        ))
                    })?;
                if unit_is_succeeded {
                    continue;
                }
                let current_estimate = estimate_work_unit_tokens_for_profile(
                    &packet,
                    unit,
                    provider_profile,
                )
                .map_err(|error| CoreError::Conflict(format!(
                    "estimation de l'unité Map `{}` avec le profil courant impossible : {error}",
                    unit.work_unit_id,
                )))?;
                if current_estimate > u64::from(budgets.map_input_tokens) {
                    return Err(CoreError::Conflict(format!(
                        "la reprise est impossible avec le contexte courant : l'unité Map `{}` exige environ {} tokens selon l'estimateur du profil courant, contre {} disponibles ; augmente la capacité de contexte ou ajuste les ratios Map",
                        unit.work_unit_id,
                        current_estimate,
                        budgets.map_input_tokens,
                    )).into());
                }
            }

            // La segmentation, les IDs et les plages source restent ceux du run
            // original, même si max_output_tokens ou le budget de contexte évoluent.
            generation_plan = source_plan;
        }
        let prompt_version = match generation_mode {
            DigestGenerationMode::SingleShot => DIGEST_PROMPT_VERSION,
            DigestGenerationMode::MapReduce => DIGEST_MAP_REDUCE_ORCHESTRATOR_VERSION,
        };

        let mut run_options = serde_json::json!({
            "provider_profile_id": provider_profile.id,
            "provider_kind": provider_profile.kind.as_str(),
            "provider_protocol": provider_profile.kind.protocol(),
            "base_url": provider_profile.effective_base_url(),
            "timeout_seconds": provider_profile.timeout_seconds,
            "model": provider_profile.model,
            "temperature": provider_profile.temperature,
            "initial_output_budget_tokens": initial_output_budget_tokens,
            "retry_policy": provider_profile.retry_policy,
            "fallback_profiles": provider_profile.fallback_profiles,
            "runtime_limits": provider_profile.runtime,
            "max_context_tokens": provider_profile.max_context_tokens,
            "max_supported_output_tokens": provider_profile.max_supported_output_tokens,
            "digest_budget_ratios": provider_profile.digest_budget_ratios,
            "digest_token_budgets": budgets,
            "single_shot_prompt_tokens": single_shot_prompt_tokens,
            "single_shot_expected_output_tokens": single_shot_expected_output_tokens,
            "packet_id": packet.packet_id,
            "packet_sha256": packet_sha256,
            "generation_mode": generation_mode.as_str(),
            "digest_detail_level": detail_level.as_str(),
            "estimated_planned_tokens": generation_plan.estimated_planned_tokens,
            "input_budget_tokens": input_budget_tokens,
            "map_input_budget_tokens": budgets.map_input_tokens,
            "reduce_input_budget_tokens": budgets.reduce_input_tokens,
            "map_work_unit_count": generation_plan.work_units.len(),
            "source_ids": evidence_sources.iter().map(|source| source.resource_id.clone()).collect::<Vec<_>>(),
        });
        if let Some(instructions_sha256) = user_instructions_sha256.as_deref() {
            run_options["user_instructions_sha256"] =
                serde_json::Value::String(instructions_sha256.to_owned());
            run_options["user_instructions_bytes"] = serde_json::json!(user_instructions_bytes);
        }
        let mut options_for_comparison = run_options.clone();
        if resume_context
            .as_ref()
            .is_some_and(|resume| resume.expected_options.get("digest_detail_level").is_none())
        {
            options_for_comparison
                .as_object_mut()
                .ok_or_else(|| CoreError::Persistence("options digest invalides".to_owned()))?
                .remove("digest_detail_level");
        }
        if let Some(signature) = provider.routing_signature() {
            if let Some(options) = run_options.as_object_mut() {
                options.insert(
                    "provider_routing_signature".to_owned(),
                    serde_json::Value::String(signature),
                );
            }
        }
        if let Some(resume) = resume_context.as_ref() {
            let expected_schema_version = format!("digest-v{DIGEST_SCHEMA_VERSION}");
            if !digest_run_options_match(&options_for_comparison, &resume.expected_options) {
                return Err(CoreError::Conflict(
                    "la configuration du fournisseur ou du plan diffère du run interrompu ; restaure le profil d'origine avant de reprendre".to_owned(),
                ).into());
            }
            if resume.expected_prompt_version.as_deref() != Some(prompt_version)
                || resume.expected_schema_version.as_deref()
                    != Some(expected_schema_version.as_str())
            {
                return Err(CoreError::Conflict(
                    "la version des prompts ou du schéma digest diffère du run interrompu ; une reprise avec cette version n'est pas sûre".to_owned(),
                ).into());
            }
            if resume.source_job_was_running {
                self.interrupt_processing_job(
                    &resume.job_reference,
                    Some(ProcessingFailure::new(
                        "digest_process_interrupted",
                        "processus précédent arrêté ; reprise explicite demandée",
                    )?),
                )?;
            }
        }
        let metadata = RunMetadata::new(
            format!("llm:{}", provider_profile.kind.as_str()),
            None,
            Some(provider_profile.model.clone()),
            run_options,
            Some(prompt_version.to_owned()),
            packet_path.clone(),
            Some(format!("digest-v{DIGEST_SCHEMA_VERSION}")),
        )?;
        let (job_reference, run, job) = if let Some(resume) = resume_context.as_ref() {
            if resume.extend_attempt_limit {
                self.extend_digest_job_attempt_limit(&resume.job_reference)?;
            }
            self.retry_processing_job(&resume.job_reference)?;
            let run = self.start_processing_attempt(&resume.job_reference, metadata)?;
            let job = self.show_processing_job(&resume.job_reference)?.job;
            (resume.job_reference.clone(), run, job)
        } else {
            let job = self.create_processing_job(
                ProcessingTarget::Session(session.id),
                ProcessingJobType::Digest,
            )?;
            let job_reference = job.id.short_ref();
            let run = self.start_processing_attempt(&job_reference, metadata)?;
            (job_reference, run, job)
        };
        super::processing::report_processing_run_started(&run, progress);
        let run_id = run.id.to_string();
        let run_reference = run.id.short_ref();
        let run_directory = PathBuf::from(".nemo/digests/runs")
            .join(session.id.to_string())
            .join(format!("run-{run_id}"));
        let run_directory_absolute = match self.vault.resolve_relative(&run_directory) {
            Ok(path) => path,
            Err(error) => {
                let _ = self.fail_processing_job(
                    &job_reference,
                    "digest_artifact_setup_failed",
                    &truncate_failure_message(&error.to_string()),
                );
                return Err(error.into());
            }
        };
        let directory_setup = (|| -> Result<(), AppError> {
            let parent_directory = run_directory
                .parent()
                .ok_or_else(|| CoreError::Conflict("dossier parent du digest absent".to_owned()))?;
            self.vault.ensure_directory(parent_directory)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = fs::DirBuilder::new();
                builder.mode(0o700);
                builder.create(&run_directory_absolute).map_err(|error| {
                    CoreError::Persistence(format!(
                        "création du dossier immuable du digest {} : {error}",
                        run_directory.display()
                    ))
                })?;
            }
            #[cfg(not(unix))]
            fs::create_dir(&run_directory_absolute).map_err(|error| {
                CoreError::Persistence(format!(
                    "création du dossier immuable du digest {} : {error}",
                    run_directory.display()
                ))
            })?;
            Ok(())
        })();
        if let Err(error) = directory_setup {
            let _ = self.fail_processing_job(
                &job_reference,
                "digest_artifact_setup_failed",
                &truncate_failure_message(&error.to_string()),
            );
            return Err(error);
        }
        let _run_lock = match acquire_digest_run_lock(&self.vault, &run_directory, true) {
            Ok(lock) => lock,
            Err(error) => {
                let _ = self.fail_processing_job(
                    &job_reference,
                    "digest_run_lock_failed",
                    &truncate_failure_message(&error.to_string()),
                );
                return Err(error);
            }
        };
        if let Some(resume) = resume_context.as_ref() {
            if let Err(error) = copy_digest_pipeline_directory(
                &self.vault,
                &resume.source_run_directory,
                &run_directory,
            ) {
                let _ = self.fail_processing_job(
                    &job_reference,
                    "digest_pipeline_restore_failed",
                    &truncate_failure_message(&error.to_string()),
                );
                return Err(error);
            }
        }
        if let Some(instructions) = user_instructions.as_deref() {
            let instructions_path = run_directory.join("user-instructions.txt");
            if let Err(error) =
                self.write_new_digest_artifact(&instructions_path, instructions.as_bytes())
            {
                let _ = self.fail_processing_job(
                    &job_reference,
                    "digest_instruction_snapshot_failed",
                    &truncate_failure_message(&error.to_string()),
                );
                return Err(error);
            }
        }

        let request_relative = run_directory.join("request.json");
        let raw_response_relative = run_directory.join("raw-response.json");
        let digest_relative = run_directory.join("digest.json");
        let manifest_relative = run_directory.join("manifest.json");
        let request_path = request_relative.to_string_lossy().replace('\\', "/");
        let raw_response_path = raw_response_relative.to_string_lossy().replace('\\', "/");
        let digest_path = digest_relative.to_string_lossy().replace('\\', "/");
        let manifest_path = manifest_relative.to_string_lossy().replace('\\', "/");
        let created_at = Utc::now().to_rfc3339();
        let mut single_shot_usage_paths = Vec::<String>::new();
        let single_shot_operation_id = if generation_mode == DigestGenerationMode::SingleShot {
            let operation = self.create_ai_operation(
                "digest_single_shot",
                Some(&run_id),
                Some(provider.id()),
                Some(&provider_profile.model),
            )?;
            progress(
                ExecutionProgress::activity("Opération IA Digest persistée")
                    .with_ai_operation_id(operation.operation_id.clone())
                    .with_run_id(run_id.clone()),
            );
            Some(operation.operation_id)
        } else {
            None
        };

        let generation = (|| -> Result<DigestGenerationResult, AppError> {
            progress(ExecutionProgress::activity(match generation_mode {
                DigestGenerationMode::SingleShot => "Génération One-Shot",
                DigestGenerationMode::MapReduce => "Génération Map-Reduce",
            }));
            self.update_processing_progress(&job_reference, ProcessingStage::Prepare, 0.10)?;
            let (draft, token_usage, map_unit_count, reduce_level_count, provider_profiles_used) =
                match generation_mode {
                    DigestGenerationMode::SingleShot => {
                        let mut output_budget = budgets.single_shot_output_tokens;
                        let mut attempt_number = 0_u32;
                        let (request, response, draft) = loop {
                            attempt_number = attempt_number.saturating_add(1);
                            progress(ExecutionProgress::activity(format!(
                                "Appel One-Shot au fournisseur — tentative {attempt_number}"
                            )));
                            let request = StructuredRequest {
                                model: provider_profile.model.clone(),
                                prompt_version: DIGEST_PROMPT_VERSION.to_owned(),
                                system_prompt: single_shot_system_prompt.clone(),
                                user_prompt: single_shot_user_prompt.clone(),
                                response_schema: single_shot_response_schema.clone(),
                                temperature: provider_profile.temperature,
                                max_output_tokens: output_budget,
                            };
                            request.validate()?;
                            let attempt_directory = run_directory
                                .join("single-shot-attempts")
                                .join(format!("attempt-{attempt_number:06}"));
                            self.vault.ensure_directory(&attempt_directory)?;
                            self.write_new_digest_artifact(
                                &attempt_directory.join("request.json"),
                                &serde_json::to_vec_pretty(&request).map_err(|error| {
                                    CoreError::Persistence(format!(
                                        "sérialisation de la requête one-shot : {error}"
                                    ))
                                })?,
                            )?;
                            self.update_processing_progress(
                                &job_reference,
                                ProcessingStage::Generate,
                                0.25,
                            )?;
                            let ai_operation_id =
                                single_shot_operation_id.as_deref().ok_or_else(|| {
                                    CoreError::Conflict("opération IA one-shot absente".to_owned())
                                })?;
                            if self.inspect_ai_operation(ai_operation_id)?.record.state
                                == AiOperationState::Created
                            {
                                self.mark_ai_operation_state(
                                    ai_operation_id,
                                    AiOperationState::Preparing,
                                )?;
                            }
                            self.mark_ai_operation_state(
                                ai_operation_id,
                                AiOperationState::Generating,
                            )?;
                            self.start_ai_operation_attempt(
                                ai_operation_id,
                                Some(provider.id()),
                                Some(&provider_profile.model),
                            )?;
                            let operation_request =
                                serde_json::to_value(&request).map_err(|error| {
                                    CoreError::Persistence(format!(
                                        "sérialisation de la requête IA one-shot : {error}"
                                    ))
                                })?;
                            self.persist_ai_intermediate_json(
                                ai_operation_id,
                                "request",
                                &operation_request,
                            )?;
                            let request_accounting = account_structured_request(
                                &request,
                                provider_profile,
                            )
                            .map_err(|error| {
                                CoreError::Conflict(format!(
                                    "comptabilisation locale de la requête one-shot : {error}"
                                ))
                            })?;
                            let request_started = std::time::Instant::now();
                            let response_result = provider.generate_structured(&request);
                            let response_metadata = response_result.as_ref().ok();
                            let usage = response_metadata.and_then(|response| response.usage);
                            let usage_record = AdaptiveUsageRecord {
                                stage: "single_shot".to_owned(),
                                content_type: "rendered_prompt".to_owned(),
                                estimated_input_tokens: request_accounting.upper_bound_total_tokens,
                                reported_input_tokens: usage.and_then(|usage| usage.input_tokens),
                                actual_output_tokens: usage.and_then(|usage| usage.output_tokens),
                                reasoning_tokens: usage.and_then(|usage| usage.reasoning_tokens),
                                duration_ms: u64::try_from(request_started.elapsed().as_millis())
                                    .unwrap_or(u64::MAX),
                                finish_reason: response_metadata
                                    .and_then(|response| response.finish_reason.clone()),
                                requested_budget_tokens: request.max_output_tokens,
                                provider: response_metadata.map_or_else(
                                    || provider.id().to_owned(),
                                    |response| response.provider_id.clone(),
                                ),
                                model: response_metadata.map_or_else(
                                    || request.model.clone(),
                                    |response| response.model.clone(),
                                ),
                                tokenizer_version: provider_profile.digest_tokenizer_id(),
                            };
                            self.write_new_digest_artifact(
                                &attempt_directory.join("usage.json"),
                                &serde_json::to_vec_pretty(&usage_record).map_err(|error| {
                                    CoreError::Persistence(format!(
                                        "sérialisation de l'usage one-shot : {error}"
                                    ))
                                })?,
                            )?;
                            single_shot_usage_paths.push(
                                attempt_directory
                                    .join("usage.json")
                                    .to_string_lossy()
                                    .replace('\\', "/"),
                            );
                            let usage_index_path =
                                run_directory.join("single-shot-attempts/usage-index.json");
                            self.write_digest_artifact_atomic(
                                &usage_index_path,
                                &serde_json::to_vec_pretty(&single_shot_usage_paths).map_err(
                                    |error| {
                                        CoreError::Persistence(format!(
                                            "sérialisation de l'index d'usage one-shot : {error}"
                                        ))
                                    },
                                )?,
                            )?;
                            let response = match response_result {
                                Ok(response) => response,
                                Err(error) => {
                                    self.record_ai_operation_error(
                                        ai_operation_id,
                                        AiOperationState::Failed,
                                        AiOperationError {
                                            step: "generation".to_owned(),
                                            kind: "operation_error".to_owned(),
                                            message: nemo_core::redact_secrets(&error.to_string()),
                                            fields: Vec::new(),
                                        },
                                    )?;
                                    let failure = serde_json::json!({
                                        "attempt": attempt_number,
                                        "max_output_tokens": output_budget,
                                        "error": nemo_core::redact_secrets(&error.to_string()),
                                    });
                                    self.write_new_digest_artifact(
                                        &attempt_directory.join("failure.json"),
                                        &serde_json::to_vec_pretty(&failure).map_err(|serialization_error| {
                                            CoreError::Persistence(format!(
                                                "sérialisation de l'échec one-shot : {serialization_error}"
                                            ))
                                        })?,
                                    )?;
                                    if !is_output_budget_retry_candidate(&error) {
                                        return Err(error.into());
                                    }
                                    let next_budget = output_budget
                                        .saturating_mul(budgets.output_escalation_multiplier)
                                        .min(budgets.single_shot_output_retry_cap);
                                    if next_budget <= output_budget {
                                        return Err(CoreError::Conflict(format!(
                                            "la génération one-shot reste tronquée après atteinte de la capacité de sortie déclarée par le profil ({} tokens) : {error}",
                                            output_budget,
                                        )).into());
                                    }
                                    self.mark_ai_operation_state(
                                        ai_operation_id,
                                        AiOperationState::RetryPending,
                                    )?;
                                    output_budget = next_budget;
                                    continue;
                                }
                            };
                            let raw_response_bytes =
                                serde_json::to_vec_pretty(&response).map_err(|error| {
                                    CoreError::Persistence(format!(
                                        "sérialisation de la réponse brute one-shot : {error}"
                                    ))
                                })?;
                            self.persist_ai_raw_response(
                                ai_operation_id,
                                &raw_response_bytes,
                                Some(provider.id()),
                                Some(&provider_profile.model),
                            )?;
                            self.mark_ai_operation_state(
                                ai_operation_id,
                                AiOperationState::Parsing,
                            )?;
                            self.write_new_digest_artifact(
                                &attempt_directory.join("raw-response.json"),
                                &raw_response_bytes,
                            )?;
                            // Le fichier racine est une vue du dernier résultat reçu.
                            // Il est écrit avant validation métier pour rester disponible
                            // même si les preuves ou le JSON du digest sont refusés.
                            self.write_digest_artifact_atomic(
                                &raw_response_relative,
                                &raw_response_bytes,
                            )?;
                            if let Err(error) =
                                provider.validate_response(&response, &request.model)
                            {
                                self.record_ai_operation_error(
                                    ai_operation_id,
                                    AiOperationState::ValidationFailed,
                                    AiOperationError {
                                        step: "provider_response_validation".to_owned(),
                                        kind: "validation_error".to_owned(),
                                        message: nemo_core::redact_secrets(&error.to_string()),
                                        fields: Vec::new(),
                                    },
                                )?;
                                return Err(error.into());
                            }
                            let draft = match resolve_digest_chunk_evidence(
                                &response.output_text,
                                &packet,
                            )
                            .and_then(|resolved| {
                                DigestDraft::parse_and_validate(&resolved, &evidence_sources)
                            }) {
                                Ok(draft) => draft,
                                Err(error) => {
                                    self.record_ai_operation_error(
                                        ai_operation_id,
                                        AiOperationState::ValidationFailed,
                                        AiOperationError {
                                            step: "draft_validation".to_owned(),
                                            kind: if error.is_model_outcome_issue() {
                                                "model_outcome_blocked"
                                            } else {
                                                "validation_error"
                                            }
                                            .to_owned(),
                                            message: nemo_core::redact_secrets(&error.to_string()),
                                            fields: Vec::new(),
                                        },
                                    )?;
                                    let failure = serde_json::json!({
                                        "attempt": attempt_number,
                                        "max_output_tokens": output_budget,
                                        "error": nemo_core::redact_secrets(&error.to_string()),
                                    });
                                    self.write_new_digest_artifact(
                                        &attempt_directory.join("validation-failure.json"),
                                        &serde_json::to_vec_pretty(&failure).map_err(|serialization_error| {
                                            CoreError::Persistence(format!(
                                                "sérialisation de l'échec de validation one-shot : {serialization_error}"
                                            ))
                                        })?,
                                    )?;
                                    if !is_output_budget_retry_candidate(&error) {
                                        return Err(error.into());
                                    }
                                    let next_budget = output_budget
                                        .saturating_mul(budgets.output_escalation_multiplier)
                                        .min(budgets.single_shot_output_retry_cap);
                                    if next_budget <= output_budget {
                                        return Err(CoreError::Conflict(format!(
                                            "la réponse one-shot reste incomplète après atteinte de la capacité de sortie déclarée par le profil ({} tokens) : {error}",
                                            output_budget,
                                        )).into());
                                    }
                                    self.mark_ai_operation_state(
                                        ai_operation_id,
                                        AiOperationState::RetryPending,
                                    )?;
                                    output_budget = next_budget;
                                    continue;
                                }
                            };
                            let parsed = serde_json::to_value(&draft).map_err(|error| {
                                CoreError::Persistence(format!(
                                    "sérialisation du digest parsé : {error}"
                                ))
                            })?;
                            self.persist_ai_parsed(ai_operation_id, &parsed)?;
                            self.mark_ai_operation_state(
                                ai_operation_id,
                                AiOperationState::Validating,
                            )?;
                            if let Err(error) = validate_digest_topics(&draft) {
                                self.record_ai_operation_error(
                                    ai_operation_id,
                                    AiOperationState::ValidationFailed,
                                    AiOperationError {
                                        step: "digest_validation".to_owned(),
                                        kind: "validation_error".to_owned(),
                                        message: nemo_core::redact_secrets(&error.to_string()),
                                        fields: Vec::new(),
                                    },
                                )?;
                                return Err(error.into());
                            }
                            self.persist_ai_validated(ai_operation_id, &parsed)?;
                            self.mark_ai_operation_state(
                                ai_operation_id,
                                AiOperationState::Completed,
                            )?;
                            break (request, response, draft);
                        };
                        self.write_new_digest_artifact(
                            &request_relative,
                            &serde_json::to_vec_pretty(&request).map_err(|error| {
                                CoreError::Persistence(format!(
                                    "sérialisation de la requête digest : {error}"
                                ))
                            })?,
                        )?;
                        self.write_digest_artifact_atomic(
                            &raw_response_relative,
                            &serde_json::to_vec_pretty(&response).map_err(|error| {
                                CoreError::Persistence(format!(
                                    "sérialisation de la réponse brute digest : {error}"
                                ))
                            })?,
                        )?;
                        self.update_processing_progress(
                            &job_reference,
                            ProcessingStage::Validate,
                            0.75,
                        )?;
                        let used_profile = response
                            .provider_profile_id
                            .clone()
                            .unwrap_or_else(|| provider_profile.id.clone());
                        (draft, response.usage, 0, 0, vec![used_profile])
                    }
                    DigestGenerationMode::MapReduce => {
                        self.update_processing_progress(
                            &job_reference,
                            ProcessingStage::Generate,
                            0.25,
                        )?;
                        let mut model_outcome_issue = None;
                        let pipeline = execute_digest_map_reduce(DigestMapReduceInput {
                            vault: &self.vault,
                            run_directory: &run_directory,
                            packet: &packet,
                            run_id: &run_id,
                            plan: generation_plan.clone(),
                            evidence_sources: &evidence_sources,
                            provider_profile,
                            provider,
                            budgets,
                            reduce_configuration: reduce_configuration.clone(),
                            detail_level,
                            user_instructions: user_instructions.as_deref(),
                            progress,
                            model_outcome_issue: &mut model_outcome_issue,
                        })
                        .map_err(|error| {
                            if let Some(issue) = model_outcome_issue {
                                AppError::Llm(nemo_llm::LlmError::ModelOutcomeIssue(issue))
                            } else {
                                CoreError::Conflict(format!(
                                    "exécution du pipeline Map-Reduce : {error}"
                                ))
                                .into()
                            }
                        })?;
                        self.write_new_digest_artifact(
                            &request_relative,
                            &serde_json::to_vec_pretty(&pipeline.request_index).map_err(
                                |error| {
                                    CoreError::Persistence(format!(
                                        "sérialisation de l'index des requêtes Map-Reduce : {error}"
                                    ))
                                },
                            )?,
                        )?;
                        self.write_digest_artifact_atomic(
                            &raw_response_relative,
                            &serde_json::to_vec_pretty(&pipeline.response_index).map_err(
                                |error| {
                                    CoreError::Persistence(format!(
                                        "sérialisation de l'index des réponses Map-Reduce : {error}"
                                    ))
                                },
                            )?,
                        )?;
                        self.update_processing_progress(
                            &job_reference,
                            ProcessingStage::Validate,
                            0.75,
                        )?;
                        (
                            pipeline.draft,
                            pipeline.token_usage,
                            pipeline.map_unit_count,
                            pipeline.reduce_level_count,
                            pipeline.provider_profiles_used,
                        )
                    }
                };
            validate_digest_topics(&draft)?;
            progress(ExecutionProgress::activity(
                "Validation des éléments et des preuves du digest",
            ));
            self.write_new_digest_artifact(
                &digest_relative,
                &serde_json::to_vec_pretty(&draft).map_err(|error| {
                    CoreError::Persistence(format!("sérialisation du digest validé : {error}"))
                })?,
            )?;
            Ok((draft, token_usage, map_unit_count, reduce_level_count, provider_profiles_used))
        })();

        let (
            mut draft,
            token_usage,
            map_unit_count,
            reduce_level_count,
            mut provider_profiles_used,
        ) = match generation {
            Ok(result) => result,
            Err(error) => {
                let partial_usage = match generation_mode {
                    DigestGenerationMode::SingleShot if !single_shot_usage_paths.is_empty() => {
                        Some(collect_digest_usage_records(
                            &self.vault,
                            generation_mode,
                            &raw_response_relative,
                            &single_shot_usage_paths,
                        ))
                    }
                    DigestGenerationMode::MapReduce
                        if run_directory_absolute.join("raw-response.json").is_file() =>
                    {
                        Some(collect_digest_usage_records(
                            &self.vault,
                            generation_mode,
                            &raw_response_relative,
                            &single_shot_usage_paths,
                        ))
                    }
                    _ => None,
                };
                let error = match partial_usage {
                        Some(Ok(records)) => match persist_digest_calibration_records(&self.vault, &records) {
                            Ok(()) => error,
                            Err(calibration_error) => CoreError::Persistence(format!(
                                "échec de génération du digest : {error} ; persistance du calibrage des tentatives : {calibration_error}"
                            ))
                            .into(),
                        },
                        Some(Err(calibration_error)) => CoreError::Persistence(format!(
                            "échec de génération du digest : {error} ; lecture du calibrage des tentatives : {calibration_error}"
                        ))
                        .into(),
                        None => error,
                    };
                let failure_manifest = serde_json::json!({
                    "schema_version": 1,
                    "artifact_kind": "digest_run_manifest",
                    "run_id": run_id,
                    "ai_operation_id": single_shot_operation_id,
                    "job_id": job.id.to_string(),
                    "packet_id": packet.packet_id,
                    "packet_path": packet_path,
                    "packet_sha256": packet_sha256,
                    "provider_profile_id": provider_profile.id,
                    "provider_kind": provider_profile.kind.as_str(),
                    "model": provider_profile.model,
                    "prompt_version": prompt_version,
                    "generation_mode": generation_mode.as_str(),
                    "retry_stats": provider.retry_stats(),
                    "provider_profiles_used": provider.provider_profiles_used(),
                    "pipeline_manifest_path": if run_directory_absolute.join("pipeline/manifest.json").is_file() {
                        Some(run_directory.join("pipeline/manifest.json").to_string_lossy().replace('\\', "/"))
                    } else {
                        None
                    },
                    "status": "failed",
                    "failure": truncate_failure_message(&error.to_string()),
                    "created_at": created_at,
                    "request_path": if run_directory_absolute.join("request.json").is_file() {
                        Some(request_path)
                    } else {
                        None
                    },
                    "raw_response_path": if run_directory_absolute.join("raw-response.json").is_file() {
                        Some(raw_response_path)
                    } else {
                        None
                    },
                });
                if let Ok(bytes) = serde_json::to_vec_pretty(&failure_manifest) {
                    let _ = self.write_new_digest_artifact(&manifest_relative, &bytes);
                }
                let failure_message = truncate_failure_message(&error.to_string());
                let _ = self.fail_processing_job(
                    &job_reference,
                    "digest_generation_failed",
                    &failure_message,
                );
                return Err(error);
            }
        };

        progress(ExecutionProgress::activity(
            "Extraction des questions présentes dans les sources",
        ));
        let source_questions = match self.extract_and_persist_source_questions(
            &packet,
            &run_directory,
            &run_id,
            provider_profile,
            provider,
        ) {
            Ok(summary) => summary,
            Err(error) => {
                let failure_message = truncate_failure_message(&error.to_string());
                let failure = serde_json::json!({
                    "schema_version": 1,
                    "artifact_kind": "digest_source_questions_failure",
                    "run_id": run_id,
                    "prompt_version": nemo_llm::SOURCE_QUESTIONS_PROMPT_VERSION,
                    "failure": failure_message,
                });
                self.vault.ensure_directory(run_directory.join("source-questions"))?;
                self.write_new_digest_artifact(
                    &run_directory.join("source-questions/failure.json"),
                    &serde_json::to_vec_pretty(&failure).map_err(|serialization_error| {
                        CoreError::Persistence(format!(
                            "sérialisation de l'échec d'extraction des questions : {serialization_error}"
                        ))
                    })?,
                )?;
                let run_failure_manifest = serde_json::json!({
                    "schema_version": 1,
                    "artifact_kind": "digest_run_manifest",
                    "run_id": run_id,
                    "status": "failed",
                    "failure_stage": "source_questions",
                    "failure": failure_message,
                    "digest_path": digest_path,
                    "source_questions_failure_path": run_directory
                        .join("source-questions/failure.json")
                        .to_string_lossy()
                        .replace('\\', "/"),
                });
                self.write_new_digest_artifact(
                    &manifest_relative,
                    &serde_json::to_vec_pretty(&run_failure_manifest).map_err(|serialization_error| {
                        CoreError::Persistence(format!(
                            "sérialisation du manifeste d'échec des questions sources : {serialization_error}"
                        ))
                    })?,
                )?;
                self.fail_processing_job(
                    &job_reference,
                    "digest_source_questions_failed",
                    &failure_message,
                )?;
                return Err(error);
            }
        };
        progress(ExecutionProgress::activity("Enrichissement pédagogique explicite"));
        let enrichment = match self.enrich_digest_if_requested(
            &mut draft,
            &run_directory,
            &run_id,
            user_instructions.as_deref(),
            provider_profile,
            provider,
            &evidence_sources,
        ) {
            Ok(summary) => summary,
            Err(error) => {
                let failure_message = truncate_failure_message(&error.to_string());
                let failure = serde_json::json!({
                    "schema_version": 1,
                    "artifact_kind": "digest_enrichment_failure",
                    "run_id": run_id,
                    "prompt_version": nemo_llm::DIGEST_ENRICHMENT_PROMPT_VERSION,
                    "failure": failure_message,
                });
                self.vault.ensure_directory(run_directory.join("enrichment"))?;
                self.write_new_digest_artifact(
                    &run_directory.join("enrichment/failure.json"),
                    &serde_json::to_vec_pretty(&failure).map_err(|serialization_error| {
                        CoreError::Persistence(format!(
                            "sérialisation de l'échec d'enrichissement : {serialization_error}"
                        ))
                    })?,
                )?;
                let run_failure_manifest = serde_json::json!({
                    "schema_version": 1,
                    "artifact_kind": "digest_run_manifest",
                    "run_id": run_id,
                    "status": "failed",
                    "failure_stage": "enrichment",
                    "failure": failure_message,
                    "digest_path": digest_path,
                    "source_questions_path": run_directory
                        .join("source-questions/manifest.json")
                        .to_string_lossy()
                        .replace('\\', "/"),
                    "enrichment_failure_path": run_directory
                        .join("enrichment/failure.json")
                        .to_string_lossy()
                        .replace('\\', "/"),
                });
                self.write_new_digest_artifact(
                    &manifest_relative,
                    &serde_json::to_vec_pretty(&run_failure_manifest).map_err(|serialization_error| {
                        CoreError::Persistence(format!(
                            "sérialisation du manifeste d'échec d'enrichissement : {serialization_error}"
                        ))
                    })?,
                )?;
                self.fail_processing_job(
                    &job_reference,
                    "digest_enrichment_failed",
                    &failure_message,
                )?;
                return Err(error);
            }
        };
        for profile_id in provider.provider_profiles_used() {
            if !provider_profiles_used.contains(&profile_id) {
                provider_profiles_used.push(profile_id);
            }
        }
        if enrichment.item_count > 0 {
            self.write_digest_artifact_atomic(
                &digest_relative,
                &serde_json::to_vec_pretty(&draft).map_err(|error| {
                    CoreError::Persistence(format!("sérialisation du digest enrichi : {error}"))
                })?,
            )?;
        }

        let finalization = (|| -> Result<(), AppError> {
            progress(ExecutionProgress::activity(
                "Persistance du run et de la calibration d'usage",
            ));
            self.update_processing_progress(&job_reference, ProcessingStage::Validate, 0.95)?;
            let digest_absolute = self.vault.resolve_relative(&digest_relative)?;
            let digest_sha256 = Vault::fingerprint_file(&digest_absolute)?.sha256;
            let usage_records = collect_digest_usage_records(
                &self.vault,
                generation_mode,
                &raw_response_relative,
                &single_shot_usage_paths,
            )?;
            persist_digest_calibration_records(&self.vault, &usage_records)?;
            // Build the flat manifest incrementally. Keeping this object out of one
            // very large `json!` invocation avoids serde_json macro recursion limits
            // as provider/runtime metadata grows, without changing the persisted schema.
            let mut manifest = serde_json::Map::new();
            manifest.insert("schema_version".to_owned(), serde_json::json!(1));
            manifest.insert("artifact_kind".to_owned(), serde_json::json!("digest_run_manifest"));
            manifest.insert("run_id".to_owned(), serde_json::json!(run_id));
            manifest
                .insert("ai_operation_id".to_owned(), serde_json::json!(single_shot_operation_id));
            manifest.insert("run_reference".to_owned(), serde_json::json!(run_reference));
            manifest.insert("job_id".to_owned(), serde_json::json!(job.id.to_string()));
            manifest.insert("attempt_number".to_owned(), serde_json::json!(run.attempt_number));
            manifest.insert("session_id".to_owned(), serde_json::json!(session.id.to_string()));
            manifest.insert("session_title".to_owned(), serde_json::json!(session.title));
            manifest.insert("packet_id".to_owned(), serde_json::json!(packet.packet_id));
            manifest.insert("packet_path".to_owned(), serde_json::json!(packet_path));
            manifest.insert("packet_sha256".to_owned(), serde_json::json!(packet_sha256));
            manifest
                .insert("provider_profile_id".to_owned(), serde_json::json!(provider_profile.id));
            manifest.insert(
                "provider_kind".to_owned(),
                serde_json::json!(provider_profile.kind.as_str()),
            );
            manifest.insert(
                "tokenizer_version".to_owned(),
                serde_json::json!(provider_profile.digest_tokenizer_id()),
            );
            manifest.insert(
                "provider_protocol".to_owned(),
                serde_json::json!(provider_profile.kind.protocol()),
            );
            manifest.insert(
                "base_url".to_owned(),
                serde_json::json!(provider_profile.effective_base_url()),
            );
            manifest.insert(
                "timeout_seconds".to_owned(),
                serde_json::json!(provider_profile.timeout_seconds),
            );
            manifest.insert("model".to_owned(), serde_json::json!(provider_profile.model));
            manifest.insert("prompt_version".to_owned(), serde_json::json!(prompt_version));
            manifest
                .insert("generation_mode".to_owned(), serde_json::json!(generation_mode.as_str()));
            let pipeline_manifest_path = if generation_mode == DigestGenerationMode::MapReduce {
                Some(
                    run_directory
                        .join("pipeline/manifest.json")
                        .to_string_lossy()
                        .replace('\\', "/"),
                )
            } else {
                None::<String>
            };
            manifest.insert(
                "pipeline_manifest_path".to_owned(),
                serde_json::json!(pipeline_manifest_path),
            );
            manifest.insert("map_unit_count".to_owned(), serde_json::json!(map_unit_count));
            manifest.insert("reduce_level_count".to_owned(), serde_json::json!(reduce_level_count));
            manifest.insert(
                "estimated_planned_tokens".to_owned(),
                serde_json::json!(generation_plan.estimated_planned_tokens),
            );
            manifest
                .insert("input_budget_tokens".to_owned(), serde_json::json!(input_budget_tokens));
            manifest.insert(
                "digest_schema_version".to_owned(),
                serde_json::json!(draft.schema_version),
            );
            manifest
                .insert("temperature".to_owned(), serde_json::json!(provider_profile.temperature));
            manifest.insert(
                "initial_output_budget_tokens".to_owned(),
                serde_json::json!(initial_output_budget_tokens),
            );
            manifest.insert(
                "max_context_tokens".to_owned(),
                serde_json::json!(provider_profile.max_context_tokens),
            );
            manifest.insert(
                "max_supported_output_tokens".to_owned(),
                serde_json::json!(provider_profile.max_supported_output_tokens),
            );
            manifest.insert(
                "digest_budget_ratios".to_owned(),
                serde_json::json!(provider_profile.digest_budget_ratios),
            );
            manifest.insert("digest_token_budgets".to_owned(), serde_json::json!(budgets));
            manifest.insert(
                "calibration_output_p95_percent".to_owned(),
                serde_json::json!(calibration_output_p95_percent),
            );
            manifest.insert(
                "retry_policy".to_owned(),
                serde_json::json!(provider_profile.retry_policy),
            );
            manifest.insert("retry_stats".to_owned(), serde_json::json!(provider.retry_stats()));
            manifest.insert(
                "provider_profiles_used".to_owned(),
                serde_json::json!(provider_profiles_used),
            );
            manifest.insert("token_usage".to_owned(), serde_json::json!(token_usage));
            manifest.insert("status".to_owned(), serde_json::json!("needs_review"));
            manifest.insert("validation_state".to_owned(), serde_json::json!("valid"));
            manifest.insert("digest_sha256".to_owned(), serde_json::json!(digest_sha256));
            manifest.insert("item_count".to_owned(), serde_json::json!(draft.items.len()));
            manifest.insert(
                "source_questions_created_count".to_owned(),
                serde_json::json!(source_questions.created_count),
            );
            manifest.insert(
                "source_questions_revised_count".to_owned(),
                serde_json::json!(source_questions.revised_count),
            );
            manifest.insert(
                "source_questions_duplicate_count".to_owned(),
                serde_json::json!(source_questions.duplicate_count),
            );
            manifest
                .insert("enriched_item_count".to_owned(), serde_json::json!(enrichment.item_count));
            manifest.insert(
                "enrichment_estimated_input_tokens".to_owned(),
                serde_json::json!(enrichment.estimated_input_tokens),
            );
            manifest.insert(
                "enrichment_reported_input_tokens".to_owned(),
                serde_json::json!(enrichment.reported_input_tokens),
            );
            manifest.insert(
                "enrichment_reported_output_tokens".to_owned(),
                serde_json::json!(enrichment.reported_output_tokens),
            );
            manifest.insert(
                "source_ids".to_owned(),
                serde_json::json!(
                    evidence_sources
                        .iter()
                        .map(|source| source.resource_id.clone())
                        .collect::<Vec<_>>()
                ),
            );
            manifest.insert("created_at".to_owned(), serde_json::json!(created_at));
            if let Some(instructions_sha256) = user_instructions_sha256.as_deref() {
                manifest.insert(
                    "user_instructions_sha256".to_owned(),
                    serde_json::json!(instructions_sha256),
                );
                manifest.insert(
                    "user_instructions_bytes".to_owned(),
                    serde_json::json!(user_instructions_bytes),
                );
            }
            let mut files = serde_json::Map::new();
            if user_instructions_sha256.is_some() {
                files.insert(
                    "user_instructions".to_owned(),
                    serde_json::json!(
                        run_directory
                            .join("user-instructions.txt")
                            .to_string_lossy()
                            .replace('\\', "/")
                    ),
                );
            }
            files.insert("request".to_owned(), serde_json::json!(request_path));
            files.insert("raw_response".to_owned(), serde_json::json!(raw_response_path));
            files.insert("digest".to_owned(), serde_json::json!(digest_path));
            files.insert(
                "source_questions".to_owned(),
                serde_json::json!(
                    run_directory
                        .join("source-questions/manifest.json")
                        .to_string_lossy()
                        .replace('\\', "/")
                ),
            );
            if enrichment.item_count > 0 {
                files.insert(
                    "enrichment".to_owned(),
                    serde_json::json!(
                        run_directory
                            .join("enrichment/validated.json")
                            .to_string_lossy()
                            .replace('\\', "/")
                    ),
                );
            }
            if !single_shot_usage_paths.is_empty() {
                files.insert(
                    "usage".to_owned(),
                    serde_json::json!(
                        run_directory
                            .join("single-shot-attempts/usage-index.json")
                            .to_string_lossy()
                            .replace('\\', "/")
                    ),
                );
            }
            manifest.insert("files".to_owned(), serde_json::Value::Object(files));
            let manifest = serde_json::Value::Object(manifest);
            self.write_new_digest_artifact(
                &manifest_relative,
                &serde_json::to_vec_pretty(&manifest).map_err(|error| {
                    CoreError::Persistence(format!("sérialisation du manifeste digest : {error}"))
                })?,
            )?;
            self.succeed_processing_job(
                &job_reference,
                Some(digest_path.clone()),
                RunValidationState::Valid,
            )?;
            Ok(())
        })();
        if let Err(error) = finalization {
            let failure_message = truncate_failure_message(&error.to_string());
            let _ = self.fail_processing_job(
                &job_reference,
                "digest_persistence_failed",
                &failure_message,
            );
            return Err(error);
        }

        Ok(DigestRunOutcome {
            job_id: job.id.to_string(),
            job_reference,
            run_id,
            run_reference,
            session_id: session.id.to_string(),
            session_title: session.title,
            packet_id: packet.packet_id,
            provider_profile_id: provider_profile.id.clone(),
            provider_kind: provider_profile.kind.as_str().to_owned(),
            model: provider_profile.model.clone(),
            provider_profiles_used,
            item_count: draft.items.len(),
            source_questions_created_count: source_questions.created_count,
            source_questions_revised_count: source_questions.revised_count,
            enriched_item_count: enrichment.item_count,
            review_state: "needs_review".to_owned(),
            digest_path,
            raw_response_path,
            request_path,
            manifest_path,
        })
    }
}

impl NemoApp {
    pub(super) fn retry_digest_single_shot_operation(
        &self,
        operation_id: &str,
    ) -> Result<AiOperationInspection, AppError> {
        let inspection = self.prepare_ai_operation_local_retry(operation_id)?;
        let run_id = inspection
            .record
            .run_id
            .as_deref()
            .ok_or_else(|| CoreError::Conflict("run_id absent pour le digest".to_owned()))?
            .parse::<RunId>()
            .map_err(|error| CoreError::Conflict(format!("run_id digest invalide : {error}")))?;
        let runs_root = self.vault.resolve_relative(Path::new(".nemo/digests/runs"))?;
        let root_metadata = fs::symlink_metadata(&runs_root).map_err(|error| {
            CoreError::Persistence(format!("inspection du dossier des runs Digest : {error}"))
        })?;
        if !root_metadata.is_dir() || root_metadata.file_type().is_symlink() {
            return Err(CoreError::Conflict(
                "le dossier des runs Digest doit être un répertoire réel".to_owned(),
            )
            .into());
        }
        let mut matches = Vec::new();
        let mut scanned = 0_usize;
        for session_entry in fs::read_dir(&runs_root).map_err(|error| {
            CoreError::Persistence(format!("lecture des séances Digest : {error}"))
        })? {
            scanned = scanned.saturating_add(1);
            if scanned > MAX_DIGEST_RUN_DIRECTORIES {
                return Err(CoreError::Conflict(format!(
                    "plus de {MAX_DIGEST_RUN_DIRECTORIES} dossiers de séances Digest"
                ))
                .into());
            }
            let session_entry = session_entry.map_err(|error| {
                CoreError::Persistence(format!("lecture d'une séance Digest : {error}"))
            })?;
            let session_type = session_entry.file_type().map_err(|error| {
                CoreError::Persistence(format!("inspection d'une séance Digest : {error}"))
            })?;
            if session_type.is_symlink() {
                return Err(CoreError::Conflict(
                    "un lien symbolique est interdit dans les runs Digest".to_owned(),
                )
                .into());
            }
            if !session_type.is_dir() {
                continue;
            }
            let session_id = session_entry.file_name().to_string_lossy().into_owned();
            if session_id.parse::<SessionId>().is_err() {
                continue;
            }
            let run_directory = session_entry.path().join(format!("run-{run_id}"));
            match fs::symlink_metadata(&run_directory) {
                Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                    matches.push((session_id, run_directory));
                }
                Ok(_) => {
                    return Err(CoreError::Conflict(
                        "le dossier du run Digest n'est pas un répertoire sûr".to_owned(),
                    )
                    .into());
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(CoreError::Persistence(format!(
                        "inspection du run Digest {run_id} : {error}"
                    ))
                    .into());
                }
            }
        }
        let (session_id, run_directory) = match matches.as_slice() {
            [one] => one.clone(),
            [] => {
                return Err(CoreError::NotFound {
                    entity: "run Digest à reprendre",
                    reference: run_id.to_string(),
                }
                .into());
            }
            _ => {
                return Err(CoreError::AmbiguousReference {
                    reference: run_id.to_string(),
                    matches: matches.iter().map(|(session_id, _)| session_id.clone()).collect(),
                }
                .into());
            }
        };
        let manifest_path = run_directory.join("manifest.json");
        let manifest_bytes =
            read_regular_file_limited(&manifest_path, MAX_DIGEST_REVIEW_ARTIFACT_BYTES)?;
        let manifest: serde_json::Value =
            serde_json::from_slice(&manifest_bytes).map_err(|error| {
                CoreError::Persistence(format!("manifeste du run Digest invalide : {error}"))
            })?;
        if manifest.get("artifact_kind").and_then(serde_json::Value::as_str)
            != Some("digest_run_manifest")
            || manifest.get("run_id").and_then(serde_json::Value::as_str)
                != Some(run_id.to_string().as_str())
            || manifest.get("ai_operation_id").and_then(serde_json::Value::as_str)
                != Some(operation_id)
            || manifest.get("status").and_then(serde_json::Value::as_str) != Some("failed")
        {
            return Err(CoreError::Conflict(
                "le manifeste ne correspond pas à un run Digest en échec".to_owned(),
            )
            .into());
        }
        let response_attempt = inspection.record.request_attempt().ok_or_else(|| {
            CoreError::Conflict(
                "aucune tentative fournisseur pour le digest à revalider".to_owned(),
            )
        })?;
        let request_path = PathBuf::from(".nemo/digests/runs")
            .join(&session_id)
            .join(format!("run-{run_id}"))
            .join("single-shot-attempts")
            .join(format!("attempt-{:06}", response_attempt.number))
            .join("request.json");
        let expected_schema = digest_generation_schema()?;
        let _compatible_request = self.validate_ai_operation_request_compatibility(
            &inspection,
            DIGEST_PROMPT_VERSION,
            digest_system_prompt(),
            &expected_schema,
            &request_path,
        )?;
        let packet_path =
            manifest.get("packet_path").and_then(serde_json::Value::as_str).ok_or_else(|| {
                CoreError::Persistence("packet_path absent du manifeste Digest".to_owned())
            })?;
        let packet_absolute = self.vault.resolve_relative(Path::new(packet_path))?;
        let packet_bytes =
            read_regular_file_limited(&packet_absolute, MAX_DIGEST_REVIEW_ARTIFACT_BYTES)?;
        let packet_sha256 = Vault::fingerprint_file(&packet_absolute)?.sha256;
        if manifest.get("packet_sha256").and_then(serde_json::Value::as_str)
            != Some(packet_sha256.as_str())
        {
            return Err(CoreError::Conflict(
                "le paquet source du run Digest a été modifié".to_owned(),
            )
            .into());
        }
        let packet: DigestPreparedPacket =
            serde_json::from_slice(&packet_bytes).map_err(|error| {
                CoreError::Persistence(format!("paquet source du run Digest invalide : {error}"))
            })?;
        if packet.packet_id
            != manifest.get("packet_id").and_then(serde_json::Value::as_str).unwrap_or_default()
            || packet.session_id != session_id
        {
            return Err(CoreError::Conflict(
                "le paquet ne correspond pas au contexte du run Digest".to_owned(),
            )
            .into());
        }
        let evidence_sources = digest_evidence_sources(&packet)?;
        let correction = inspection.correction.as_ref();
        let parsed_candidate_available = inspection.parsed_result.is_some();
        let candidate = if let Some(parsed) = inspection.parsed_result.as_ref() {
            correction
                .map_or(parsed.clone(), |value| crate::ai_operations::merge_json(parsed, value))
        } else if let Some(raw_text) = inspection
            .raw_response
            .as_ref()
            .and_then(|response| response.get("output_text"))
            .and_then(serde_json::Value::as_str)
        {
            match serde_json::from_str::<serde_json::Value>(raw_text) {
                Ok(parsed) => correction.map_or(parsed.clone(), |value| {
                    crate::ai_operations::merge_json(&parsed, value)
                }),
                Err(error) => correction.cloned().ok_or_else(|| {
                    nemo_llm::LlmError::InvalidResponse(format!(
                        "la réponse brute du digest n'est pas un JSON réparable : {error}"
                    ))
                })?,
            }
        } else {
            correction.cloned().ok_or_else(|| {
                CoreError::Conflict(
                    "aucun résultat parsé ni correction locale disponible".to_owned(),
                )
            })?
        };
        let candidate_text = serde_json::to_string(&candidate).map_err(|error| {
            CoreError::Persistence(format!("sérialisation du candidat de reprise Digest : {error}"))
        })?;
        self.mark_ai_operation_state(operation_id, AiOperationState::Parsing)?;
        let validation_text = if parsed_candidate_available {
            candidate_text
        } else {
            resolve_digest_chunk_evidence(&candidate_text, &packet)?
        };
        let draft = match DigestDraft::parse_and_validate(&validation_text, &evidence_sources) {
            Ok(draft) => draft,
            Err(error) => {
                self.record_ai_operation_error(
                    operation_id,
                    AiOperationState::ValidationFailed,
                    AiOperationError {
                        step: "local_digest_validation".to_owned(),
                        kind: "validation_error".to_owned(),
                        message: nemo_core::redact_secrets(&error.to_string()),
                        fields: Vec::new(),
                    },
                )?;
                return Err(error.into());
            }
        };
        let parsed = serde_json::to_value(&draft).map_err(|error| {
            CoreError::Persistence(format!("sérialisation du digest revalidé : {error}"))
        })?;
        self.persist_ai_parsed(operation_id, &parsed)?;
        self.mark_ai_operation_state(operation_id, AiOperationState::Validating)?;
        if let Err(error) = validate_digest_topics(&draft) {
            self.record_ai_operation_error(
                operation_id,
                AiOperationState::ValidationFailed,
                AiOperationError {
                    step: "local_digest_topic_validation".to_owned(),
                    kind: "validation_error".to_owned(),
                    message: nemo_core::redact_secrets(&error.to_string()),
                    fields: Vec::new(),
                },
            )?;
            return Err(error.into());
        }
        self.persist_ai_validated(
            operation_id,
            &serde_json::to_value(&draft).map_err(|error| {
                CoreError::Persistence(format!("sérialisation du digest revalidé : {error}"))
            })?,
        )?;
        self.mark_ai_operation_state(operation_id, AiOperationState::Completed)?;
        self.inspect_ai_operation(operation_id)
    }
}
