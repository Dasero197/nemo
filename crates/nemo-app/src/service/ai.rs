//! Opérations applicatives liées au cycle de vie des opérations IA.

use super::*;

impl NemoApp {
    /// Crée une opération IA persistante commune à Digest, Topics, Questions et futures intégrations.
    pub fn create_ai_operation(
        &self,
        operation_type: &str,
        run_id: Option<&str>,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<AiOperationRecord, AppError> {
        let record = AiOperationStore::open(&self.vault).create(
            operation_type,
            run_id,
            provider,
            model,
        )?;
        let span = tracing::Span::current();
        span.record("ai_operation_id", tracing::field::display(&record.operation_id));
        if let Some(run_id) = record.run_id.as_deref() {
            span.record("run_id", tracing::field::display(run_id));
        }
        tracing::info!(
            ai_operation_id = %record.operation_id,
            run_id = record.run_id.as_deref().unwrap_or("none"),
            operation_type = %record.operation_type,
            provider = record.provider.as_deref().unwrap_or("none"),
            model = record.model.as_deref().unwrap_or("none"),
            "opération IA persistée"
        );
        Ok(record)
    }

    /// Cas d'usage typé de consultation de toutes les opérations IA persistées.
    pub fn list_ai_operations_use_case(
        &self,
        _input: &crate::ListAiOperationsInput,
    ) -> Result<ApplicationResult<Vec<AiOperationRecord>>, AppError> {
        self.list_ai_operations().map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de consultation d'une opération IA et de ses artefacts.
    pub fn show_ai_operation_use_case(
        &self,
        input: &crate::ShowAiOperationInput,
    ) -> Result<ApplicationResult<AiOperationInspection>, AppError> {
        self.inspect_ai_operation(&input.operation_id).map(ApplicationResult::ok)
    }

    pub fn persist_ai_raw_response(
        &self,
        operation_id: &str,
        raw_response: &[u8],
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<AiOperationRecord, AppError> {
        let mut store = AiOperationStore::open(&self.vault);
        let record = store.persist_raw_response(operation_id, raw_response, provider, model)?;
        tracing::info!(
            ai_operation_id = %record.operation_id,
            response_bytes = raw_response.len(),
            provider = provider.unwrap_or("none"),
            model = model.unwrap_or("none"),
            "réponse brute IA persistée avant validation métier"
        );
        Ok(record)
    }

    pub fn start_ai_operation_attempt(
        &self,
        operation_id: &str,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<AiOperationRecord, AppError> {
        let mut store = AiOperationStore::open(&self.vault);
        let record = store.start_attempt(operation_id, provider, model)?;
        tracing::info!(
            ai_operation_id = %record.operation_id,
            attempt_count = u64::try_from(record.attempts.len()).unwrap_or(u64::MAX),
            provider = provider.unwrap_or("none"),
            model = model.unwrap_or("none"),
            "tentative IA démarrée"
        );
        Ok(record)
    }

    pub fn inspect_ai_operation(
        &self,
        operation_id: &str,
    ) -> Result<AiOperationInspection, AppError> {
        AiOperationStore::open(&self.vault).inspect(operation_id)
    }

    pub fn list_ai_operations(&self) -> Result<Vec<AiOperationRecord>, AppError> {
        AiOperationStore::open(&self.vault).list()
    }

    pub fn mark_ai_operation_state(
        &self,
        operation_id: &str,
        state: AiOperationState,
    ) -> Result<AiOperationRecord, AppError> {
        let mut store = AiOperationStore::open(&self.vault);
        let record = store.mark_state(operation_id, state)?;
        tracing::info!(
            ai_operation_id = %record.operation_id,
            state = ?record.state,
            "transition d'état IA persistée"
        );
        Ok(record)
    }

    pub fn persist_ai_parsed(
        &self,
        operation_id: &str,
        parsed: &serde_json::Value,
    ) -> Result<AiOperationRecord, AppError> {
        let mut store = AiOperationStore::open(&self.vault);
        let record = store.persist_parsed(operation_id, parsed)?;
        tracing::info!(
            ai_operation_id = %record.operation_id,
            state = ?record.state,
            "résultat IA parsé persisté"
        );
        Ok(record)
    }

    pub fn persist_ai_validated(
        &self,
        operation_id: &str,
        validated: &serde_json::Value,
    ) -> Result<AiOperationRecord, AppError> {
        let mut store = AiOperationStore::open(&self.vault);
        let record = store.persist_validated(operation_id, validated)?;
        tracing::info!(
            ai_operation_id = %record.operation_id,
            state = ?record.state,
            "résultat IA validé persisté"
        );
        Ok(record)
    }

    pub fn record_ai_operation_error(
        &self,
        operation_id: &str,
        state: AiOperationState,
        error: AiOperationError,
    ) -> Result<AiOperationRecord, AppError> {
        let mut store = AiOperationStore::open(&self.vault);
        let step = error.step.clone();
        let kind = error.kind.clone();
        let record = store.record_error(operation_id, state, error)?;
        tracing::warn!(
            ai_operation_id = %record.operation_id,
            state = ?record.state,
            step = %step,
            error_kind = %kind,
            "échec IA persisté"
        );
        Ok(record)
    }

    pub fn correct_ai_operation(
        &self,
        operation_id: &str,
        correction: &serde_json::Value,
    ) -> Result<AiOperationRecord, AppError> {
        let mut store = AiOperationStore::open(&self.vault);
        let record = store.correct(operation_id, correction)?;
        tracing::info!(
            ai_operation_id = %record.operation_id,
            correction_count = u64::try_from(record.correction_paths.len()).unwrap_or(u64::MAX),
            "correction humaine IA versionnée"
        );
        Ok(record)
    }

    pub fn retry_ai_operation_locally(
        &self,
        operation_id: &str,
    ) -> Result<AiOperationInspection, AppError> {
        let inspection = self.inspect_ai_operation(operation_id)?;
        tracing::info!(
            ai_operation_id = %inspection.record.operation_id,
            operation_type = %inspection.record.operation_type,
            state = ?inspection.record.state,
            "reprise locale IA demandée sans appel fournisseur implicite"
        );
        match inspection.record.operation_type.as_str() {
            "question_drafts" => self.retry_question_draft_operation(operation_id),
            "topic_suggestions" => self.retry_topic_suggestion_operation(operation_id),
            "digest_single_shot" => self.retry_digest_single_shot_operation(operation_id),
            operation_type
                if operation_type.starts_with("digest_map:")
                    || operation_type.starts_with("digest_reduce:") =>
            {
                Err(CoreError::Conflict(
                    "la revalidation locale d'une unité Map/Reduce doit être effectuée par son pipeline Digest".to_owned(),
                )
                .into())
            }
            operation_type => Err(CoreError::Conflict(format!(
                "la reprise locale avec validation métier n'est pas prise en charge pour `{operation_type}`"
            ))
            .into()),
        }
    }

    /// Cas d'usage typé de reprise locale, sans appel au fournisseur IA.
    pub fn retry_ai_operation_use_case(
        &self,
        input: &crate::RetryAiOperationInput,
    ) -> Result<ApplicationResult<AiOperationInspection>, AppError> {
        self.retry_ai_operation_locally(&input.operation_id).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé d'enregistrement d'une correction humaine versionnée.
    pub fn correct_ai_operation_use_case(
        &self,
        input: &crate::CorrectAiOperationInput,
    ) -> Result<ApplicationResult<AiOperationRecord>, AppError> {
        self.correct_ai_operation(&input.operation_id, &input.correction)
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé d'inspection du plan Digest sans appel fournisseur.
    pub fn inspect_digest_plan_use_case(
        &self,
        input: &crate::InspectDigestPlanInput,
        provider_profile: &ProviderProfile,
    ) -> Result<ApplicationResult<DigestPlanningReport>, AppError> {
        self.inspect_digest_plan(
            &input.session_reference,
            input.packet_reference.as_deref(),
            provider_profile,
        )
        .map(ApplicationResult::ok)
    }

    pub fn inspect_digest_plan(
        &self,
        session_reference: &str,
        packet_reference: Option<&str>,
        provider_profile: &ProviderProfile,
    ) -> Result<DigestPlanningReport, AppError> {
        let session = self.resolve_session(session_reference)?;
        let (packet, _packet_path, packet_sha256) =
            self.load_prepared_digest_packet(&session.id.to_string(), packet_reference)?;
        if packet.chunks.is_empty() {
            return Err(CoreError::Conflict(
                "le paquet ne contient aucun extrait exploitable".to_owned(),
            )
            .into());
        }
        let budgets = provider_profile.digest_token_budgets().map_err(|error| {
            CoreError::Conflict(format!("capacités du profil Digest invalides : {error}"))
        })?;
        let user_prompt = build_digest_user_prompt(&packet)?;
        let system_prompt = digest_system_prompt().to_owned();
        let schema = digest_schema()?;
        let prompt = CanonicalPrompt {
            system_instructions: system_prompt,
            user_prompt,
            source_content: packet
                .chunks
                .iter()
                .map(|chunk| chunk.content.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            json_schema: serde_json::to_string(&schema).map_err(|error| {
                CoreError::Persistence(format!("sérialisation du schéma digest : {error}"))
            })?,
            metadata: String::new(),
            tools: String::new(),
            conversation_overhead: "{\"role\":\"user\"}".to_owned(),
            multimodal_descriptors: String::new(),
        };
        let (single_shot_safe, accounting, _) = BudgetEngine::safe_request(
            provider_profile,
            &prompt,
            u64::from(budgets.single_shot_output_tokens),
        )
        .map_err(|error| {
            CoreError::Conflict(format!("comptabilisation locale du prompt impossible : {error}"))
        })?;
        let expected_output = accounting.source_content_tokens.saturating_mul(u64::from(
            provider_profile.model_contract.output_estimation.expected_output_percent_of_input,
        )) / 100;
        let mode = if single_shot_safe
            && select_digest_generation_mode(
                accounting.upper_bound_total_tokens,
                expected_output,
                budgets.single_shot_input_tokens,
                budgets.single_shot_output_tokens,
            ) == DigestGenerationMode::SingleShot
        {
            DigestGenerationMode::SingleShot
        } else {
            DigestGenerationMode::MapReduce
        };
        let map_configuration = DigestPlanConfiguration {
            target_content_tokens: budgets.map_input_tokens,
            overlap_tokens: budgets.map_overlap_tokens,
            token_estimator: provider_profile.digest_tokenizer_id(),
        };
        let map_plan = build_digest_generation_plan_for_safe_requests(
            &packet,
            &packet_sha256,
            map_configuration,
            provider_profile,
        )
        .map_err(|error| CoreError::Conflict(format!("planification Map impossible : {error}")))?;
        let decision_reason = if mode == DigestGenerationMode::SingleShot {
            "le prompt complet et la sortie estimée tiennent dans les budgets sûrs".to_owned()
        } else if !single_shot_safe {
            "le prompt complet et sa sortie maximale ne tiennent pas dans le budget sûr".to_owned()
        } else {
            "la sortie estimée dépasse le budget One-Shot".to_owned()
        };
        Ok(DigestPlanningReport {
            packet_id: packet.packet_id,
            packet_sha256,
            provider_profile_id: provider_profile.id.clone(),
            model: provider_profile.model.clone(),
            tokenizer_id: provider_profile.digest_tokenizer_id(),
            tokenizer_uncertainty_percent: provider_profile.model_contract.tokenizer.uncertainty_percent,
            generation_mode: mode.as_str().to_owned(),
            decision_reason,
            prompt_accounting: accounting,
            budgets,
            map_plan,
            reduce_policy: "les groupes Reduce sont formés après Map à partir des fragments sérialisés réellement produits; seules les unités adjacentes qui tiennent ensemble sont regroupées".to_owned(),
        })
    }
}
