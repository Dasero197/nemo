//! Appel fournisseur avec reprise, checkpoints et persistance des réponses.
use super::telemetry::{CallTelemetry, UsageSample};
use super::*;

/// Un appel fournisseur à exécuter puis checkpointer.
pub(super) struct CallSpec<'a> {
    pub(super) stage: &'a str,
    pub(super) unit_id: &'a str,
    pub(super) input_fingerprint: &'a str,
    pub(super) request_fingerprint: &'a str,
    pub(super) request: StructuredRequest,
    pub(super) input: AiStageInput<'a>,
}

/// Paramètres communs à la création du checkpoint d'un appel validé.
pub(super) struct CallCheckpointContext<'a> {
    pub(super) checkpoints: &'a AiCheckpointStore,
    pub(super) operation_id: &'a str,
    pub(super) profile: &'a ProviderProfile,
    pub(super) strategy: &'a dyn AiOperationStrategy,
    pub(super) stage: &'a str,
    pub(super) unit_id: &'a str,
    pub(super) input_fingerprint: &'a str,
    pub(super) request_fp: &'a str,
    pub(super) events: &'a dyn AiEventSink,
    pub(super) run: Run<'a>,
    pub(super) call_id: &'a str,
    pub(super) prompt_version: &'a str,
    pub(super) response_schema_fingerprint: &'a str,
}

/// Route qui a réellement produit un résultat (après un éventuel fallback).
pub(super) struct ServedRoute<'a> {
    pub(super) profile_id: &'a str,
    pub(super) model: &'a str,
    pub(super) usage: Option<crate::TokenUsage>,
}

impl<'a> ServedRoute<'a> {
    pub(super) fn of(response: &'a StructuredResponse, profile: &'a ProviderProfile) -> Self {
        Self {
            profile_id: response.provider_profile_id.as_deref().unwrap_or(&profile.id),
            model: &response.model,
            usage: response.usage,
        }
    }
}

impl CallCheckpointContext<'_> {
    pub(super) fn save(
        &self,
        value: Value,
        recovered_locally: bool,
        route: &ServedRoute<'_>,
    ) -> Result<Value, AiError> {
        let checkpoint = AiCheckpoint {
            schema_version: 1,
            operation_id: self.operation_id.to_owned(),
            stage: self.stage.to_owned(),
            checkpoint_key: self.unit_id.to_owned(),
            input_fingerprint: self.input_fingerprint.to_owned(),
            semantic_version: self.strategy.semantic_version().to_owned(),
            request_fingerprint: self.request_fp.to_owned(),
            provider_profile_id: route.profile_id.to_owned(),
            model: route.model.to_owned(),
            result: value.clone(),
            created_at: chrono::Utc::now(),
            call_id: Some(self.call_id.to_owned()),
            prompt_version: Some(self.prompt_version.to_owned()),
            response_schema_fingerprint: Some(self.response_schema_fingerprint.to_owned()),
            usage: route.usage,
        };
        self.checkpoints.save(&checkpoint)?;
        self.run.note_served(route.profile_id);
        self.events.emit(event(
            self.operation_id,
            AiEventKind::CheckpointSaved,
            Some(self.stage),
            Some(self.unit_id),
            self.profile,
            recovered_locally.then_some("local_recovery"),
        ));
        Ok(value)
    }
}

pub(super) fn persist_raw_call_response(
    store: &mut AiOperationStore,
    call_id: &str,
    response: &StructuredResponse,
) -> Result<(), AiError> {
    let raw = serde_json::to_vec_pretty(response).map_err(|error| {
        AiError::Strategy(format!("sérialisation de la réponse fournisseur : {error}"))
    })?;
    store.persist_served_response(
        call_id,
        &raw,
        Some(&response.provider_id),
        response.provider_profile_id.as_deref(),
        Some(&response.model),
    )?;
    Ok(())
}

pub(super) fn persist_parsed_call_response(
    store: &mut AiOperationStore,
    call_id: &str,
    response: &StructuredResponse,
    strategy: &dyn AiOperationStrategy,
    context: &AiStageContext<'_>,
) -> Result<Value, AiError> {
    let unit_id = context.unit_id;
    store.mark_state(call_id, crate::AiOperationState::Parsing)?;
    let parsed: Value = match serde_json::from_str(&response.output_text) {
        Ok(value) => value,
        Err(error) => {
            let failure = AiError::Provider(LlmError::InvalidResponse(format!(
                "JSON de sortie invalide : {error}"
            )));
            store.record_error(
                call_id,
                crate::AiOperationState::ValidationFailed,
                crate::AiOperationError {
                    step: "json_parse".to_owned(),
                    kind: "invalid_json".to_owned(),
                    message: crate::security::redact_secrets(&failure.to_string()),
                    fields: vec![unit_id.to_owned()],
                },
            )?;
            return Err(failure);
        }
    };
    store.persist_parsed(call_id, &parsed)?;
    store.mark_state(call_id, crate::AiOperationState::Validating)?;
    let accepted = match strategy.accept_stage_result(context, parsed) {
        Ok(value) => value,
        Err(error) => {
            store.record_error(
                call_id,
                crate::AiOperationState::ValidationFailed,
                crate::AiOperationError {
                    step: context.kind().as_str().to_owned(),
                    kind: "semantic_validation".to_owned(),
                    message: crate::security::redact_secrets(&error.to_string()),
                    fields: vec![unit_id.to_owned()],
                },
            )?;
            return Err(error);
        }
    };
    store.persist_validated(call_id, &accepted)?;
    store.mark_state(call_id, crate::AiOperationState::Completed)?;
    Ok(accepted)
}

pub(super) fn request_fingerprint(
    request: &StructuredRequest,
    profile: &ProviderProfile,
    provider: &dyn LlmProvider,
    strategy: &dyn AiOperationStrategy,
) -> Result<String, AiStorageError> {
    fingerprint(&(
        strategy.operation_type(),
        strategy.semantic_version(),
        strategy.capability(),
        request,
        profile.id.as_str(),
        profile.kind,
        profile.effective_base_url(),
        profile.effective_structured_output_mode(),
        provider.routing_signature(),
        provider.id(),
    ))
}

impl AiExecutionEngine {
    pub(super) fn call_and_checkpoint(
        &self,
        run: Run<'_>,
        call: CallSpec<'_>,
    ) -> Result<Value, AiError> {
        let Run { vault, checkpoints, operation_id, profile, provider, strategy, events, .. } = run;
        let CallSpec {
            stage,
            unit_id,
            input_fingerprint,
            request_fingerprint: request_fp,
            mut request,
            input: stage_input,
        } = call;
        let stage_context = AiStageContext { unit_id, input: stage_input };
        request.validate()?;
        let budgets =
            profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
        let stage_output_retry_cap = match stage {
            "one_shot" => budgets.single_shot_output_retry_cap,
            "map" => budgets.map_output_retry_cap,
            value if value.starts_with("reduce-") => budgets.reduce_output_retry_cap,
            _ => {
                return Err(AiError::Configuration(format!(
                    "étape IA inconnue pour le budget de sortie : `{stage}`"
                )));
            }
        };
        let output_retry_cap =
            output_retry_cap_for_request(profile, &request, stage_output_retry_cap)?;
        let output_escalation_multiplier = budgets.output_escalation_multiplier;

        let mut operation_store = AiOperationStore::open(vault);
        let call_identity = AiOperationIdentity {
            run_id: operation_id.to_owned(),
            operation_type: strategy.operation_type().to_owned(),
            stage: stage.to_owned(),
            unit_id: unit_id.to_owned(),
            input_fingerprint: input_fingerprint.to_owned(),
            semantic_version: strategy.semantic_version().to_owned(),
            request_fingerprint: request_fp.to_owned(),
        };
        let call_record = operation_store.create_execution_call(
            call_identity,
            Some(profile.kind.as_str()),
            Some(&profile.model),
        )?;
        let call_id = call_record.operation_id;
        let prompt_version = request.prompt_version.clone();
        let response_schema_fingerprint = fingerprint(&request.response_schema)?;
        let checkpoint_context = CallCheckpointContext {
            checkpoints,
            operation_id,
            profile,
            strategy,
            stage,
            unit_id,
            input_fingerprint,
            request_fp,
            events,
            run,
            call_id: &call_id,
            prompt_version: &prompt_version,
            response_schema_fingerprint: &response_schema_fingerprint,
        };
        match call_record.state {
            AiOperationState::Created => {}
            AiOperationState::Failed | AiOperationState::ValidationFailed => {
                operation_store.mark_state(&call_id, AiOperationState::RetryPending)?;
            }
            _ => match operation_store.prepare_resume(&call_id)? {
                AiResumePoint::Validated(value) => {
                    tracing::info!(
                        operation_id,
                        call_id,
                        stage,
                        unit_id,
                        "résultat IA validé récupéré localement ; checkpoint reconstruit"
                    );
                    let record = operation_store.inspect(&call_id)?.record;
                    let route = ServedRoute {
                        profile_id: record.provider_profile_id.as_deref().unwrap_or(&profile.id),
                        model: record.model.as_deref().unwrap_or(&profile.model),
                        usage: None,
                    };
                    return checkpoint_context.save(value, true, &route);
                }
                AiResumePoint::RawResponse(raw) => {
                    match serde_json::from_value::<StructuredResponse>(raw) {
                        Ok(response)
                            if !response
                                .finish_reason
                                .as_deref()
                                .is_some_and(is_output_finish_reason) =>
                        {
                            tracing::info!(
                                operation_id,
                                call_id,
                                stage,
                                unit_id,
                                "réponse IA brute récupérée ; évaluation locale sans nouvel appel fournisseur"
                            );
                            if let Err(error) =
                                provider.validate_response(&response, &profile.model)
                            {
                                operation_store.record_error(
                                    &call_id,
                                    crate::AiOperationState::Failed,
                                    crate::AiOperationError {
                                        step: stage.to_owned(),
                                        kind: error.safe_failure_code().to_owned(),
                                        message: crate::security::redact_secrets(
                                            &error.to_string(),
                                        ),
                                        fields: vec![unit_id.to_owned()],
                                    },
                                )?;
                                return Err(error.into());
                            }
                            let value = persist_parsed_call_response(
                                &mut operation_store,
                                &call_id,
                                &response,
                                strategy,
                                &stage_context,
                            )?;
                            return checkpoint_context.save(
                                value,
                                true,
                                &ServedRoute::of(&response, profile),
                            );
                        }
                        Ok(_) => {
                            // Réponse tronquée déjà payée : rejouer avec un budget de sortie augmenté.
                            if let Some(next_budget) = escalate_output_budget(
                                request.max_output_tokens,
                                output_retry_cap,
                                output_escalation_multiplier,
                            ) {
                                request.max_output_tokens = next_budget;
                            }
                        }
                        Err(error) => {
                            tracing::warn!(operation_id, call_id, %error, "réponse IA brute historique illisible ; un nouvel appel fournisseur est nécessaire");
                        }
                    }
                }
                AiResumePoint::NoResponse => {
                    tracing::info!(
                        operation_id,
                        call_id,
                        stage,
                        unit_id,
                        "tentative IA interrompue sans réponse persistée ; nouvel appel fournisseur"
                    );
                }
            },
        }
        let learned_budget =
            run.output_learning.starting_budget(stage, request.max_output_tokens, output_retry_cap);
        if learned_budget > request.max_output_tokens {
            tracing::debug!(
                operation_id,
                stage,
                unit_id,
                requested_output_tokens = request.max_output_tokens,
                learned_output_tokens = learned_budget,
                "budget de sortie relevé d'après les unités précédentes"
            );
            request.max_output_tokens = learned_budget;
        }
        let started = Instant::now();
        let mut output_escalation_retries = 0_u64;

        loop {
            // L'annulation est vérifiée avant toute nouvelle dépense fournisseur ;
            // l'appel reste dans un état reprenable (`Created` ou `RetryPending`).
            run.ensure_not_cancelled()?;
            request.validate()?;
            operation_store.mark_state(&call_id, crate::AiOperationState::Preparing)?;
            operation_store.mark_state(&call_id, crate::AiOperationState::Generating)?;
            operation_store.start_attempt(&call_id, Some(provider.id()), Some(&profile.model))?;
            operation_store.persist_intermediate_json(&call_id, "request", &request)?;

            let event_message =
                (output_escalation_retries > 0).then_some("output_budget_escalated");
            events.emit(event(
                operation_id,
                AiEventKind::RequestStarted,
                Some(stage),
                Some(unit_id),
                profile,
                event_message,
            ));

            let estimated_input_tokens = account_structured_request(&request, profile)
                .map(|accounting| accounting.upper_bound_total_tokens)
                .unwrap_or(0);
            let retries_before = provider.retry_stats().retries;
            let attempt_started = Instant::now();
            let telemetry = CallTelemetry::new(self, run, stage, unit_id);
            let provider_result = provider.generate_structured_observed(&request, &telemetry);
            // Une réponse reçue (et facturée) n'est pas abandonnée parce que sa
            // ligne d'usage n'a pas pu être écrite ; sans réponse, l'erreur de
            // stockage reste bloquante.
            match (telemetry.take_storage_error(), provider_result.is_ok()) {
                (Err(error), true) => {
                    tracing::warn!(%error, "usage d'un appel IA non enregistré");
                }
                (storage, _) => storage?,
            }
            let response = match provider_result {
                Ok(response) => response,
                Err(LlmError::Cancelled) => {
                    // Aucune réponse n'a été reçue : l'appel reste reprenable.
                    operation_store.record_error(
                        &call_id,
                        crate::AiOperationState::Interrupted,
                        AiOperationError {
                            step: stage.to_owned(),
                            kind: "cancelled".to_owned(),
                            message: "appel annulé avant toute réponse fournisseur".to_owned(),
                            fields: vec![unit_id.to_owned()],
                        },
                    )?;
                    return Err(AiError::Cancelled);
                }
                Err(error) => {
                    operation_store.record_error(
                        &call_id,
                        crate::AiOperationState::Failed,
                        AiOperationError {
                            step: stage.to_owned(),
                            kind: error.safe_failure_code().to_owned(),
                            message: crate::security::redact_secrets(&error.to_string()),
                            fields: vec![unit_id.to_owned()],
                        },
                    )?;
                    self.record_usage(
                        run,
                        &telemetry,
                        UsageSample {
                            request: &request,
                            response: None,
                            status: "failed",
                            estimated_input_tokens,
                            elapsed: attempt_started.elapsed(),
                            retry_count: provider
                                .retry_stats()
                                .retries
                                .saturating_sub(retries_before)
                                .saturating_add(output_escalation_retries),
                        },
                    )?;

                    if is_output_truncation(&error)
                        && let Some(next_budget) = escalate_output_budget(
                            request.max_output_tokens,
                            output_retry_cap,
                            output_escalation_multiplier,
                        )
                    {
                        tracing::warn!(
                            operation_id,
                            call_id,
                            stage,
                            unit_id,
                            previous_output_tokens = request.max_output_tokens,
                            next_output_tokens = next_budget,
                            output_retry_cap,
                            "réponse IA tronquée ; nouvelle tentative avec un budget de sortie augmenté"
                        );
                        request.max_output_tokens = next_budget;
                        output_escalation_retries = output_escalation_retries.saturating_add(1);
                        operation_store
                            .mark_state(&call_id, crate::AiOperationState::RetryPending)?;
                        continue;
                    }

                    return Err(error.into());
                }
            };

            // Certains providers peuvent retourner une réponse structurée avec un
            // finish_reason de troncature au lieu de transformer ce signal en erreur.
            // Conserver la réponse brute avant de fermer cette tentative.
            if response.finish_reason.as_deref().is_some_and(is_output_finish_reason) {
                persist_raw_call_response(&mut operation_store, &call_id, &response)?;
                let reason = response.finish_reason.as_deref().unwrap_or("unknown");
                let error = LlmError::InvalidResponse(format!(
                    "{} (finish reason `{reason}` ; jetons de sortie demandés : {}). Augmente la capacité de sortie déclarée du profil, dans les limites du modèle, ou réduis la taille des unités",
                    crate::contracts::TRUNCATED_RESPONSE_PREFIX,
                    request.max_output_tokens
                ));
                operation_store.record_error(
                    &call_id,
                    crate::AiOperationState::Failed,
                    AiOperationError {
                        step: stage.to_owned(),
                        kind: error.safe_failure_code().to_owned(),
                        message: crate::security::redact_secrets(&error.to_string()),
                        fields: vec![unit_id.to_owned()],
                    },
                )?;
                self.record_usage(
                    run,
                    &telemetry,
                    UsageSample {
                        request: &request,
                        response: Some(&response),
                        status: "failed",
                        estimated_input_tokens,
                        elapsed: attempt_started.elapsed(),
                        retry_count: provider
                            .retry_stats()
                            .retries
                            .saturating_sub(retries_before)
                            .saturating_add(output_escalation_retries),
                    },
                )?;

                if let Some(next_budget) = escalate_output_budget(
                    request.max_output_tokens,
                    output_retry_cap,
                    output_escalation_multiplier,
                ) {
                    tracing::warn!(
                        operation_id,
                        call_id,
                        stage,
                        unit_id,
                        previous_output_tokens = request.max_output_tokens,
                        next_output_tokens = next_budget,
                        output_retry_cap,
                        "réponse IA tronquée ; nouvelle tentative avec un budget de sortie augmenté"
                    );
                    request.max_output_tokens = next_budget;
                    output_escalation_retries = output_escalation_retries.saturating_add(1);
                    operation_store.mark_state(&call_id, crate::AiOperationState::RetryPending)?;
                    continue;
                }

                return Err(error.into());
            }

            run.output_learning.record(stage, request.max_output_tokens, response.usage.as_ref());
            // La réponse brute est rendue durable avant les opérations locales qui peuvent échouer.
            persist_raw_call_response(&mut operation_store, &call_id, &response)?;
            self.record_usage(
                run,
                &telemetry,
                UsageSample {
                    request: &request,
                    response: Some(&response),
                    status: "succeeded",
                    estimated_input_tokens,
                    elapsed: attempt_started.elapsed(),
                    retry_count: provider
                        .retry_stats()
                        .retries
                        .saturating_sub(retries_before)
                        .saturating_add(output_escalation_retries),
                },
            )?;
            if let Err(error) = provider.validate_response(&response, &profile.model) {
                operation_store.record_error(
                    &call_id,
                    crate::AiOperationState::Failed,
                    crate::AiOperationError {
                        step: stage.to_owned(),
                        kind: error.safe_failure_code().to_owned(),
                        message: crate::security::redact_secrets(&error.to_string()),
                        fields: vec![unit_id.to_owned()],
                    },
                )?;
                return Err(error.into());
            }
            let value = match persist_parsed_call_response(
                &mut operation_store,
                &call_id,
                &response,
                strategy,
                &stage_context,
            ) {
                Ok(value) => value,
                Err(error) => {
                    return Err(error);
                }
            };
            tracing::debug!(
                operation_id,
                call_id,
                stage,
                unit_id,
                elapsed_ms = started.elapsed().as_millis() as u64,
                output_escalation_retries,
                "étape IA checkpointée"
            );
            return checkpoint_context.save(value, false, &ServedRoute::of(&response, profile));
        }
    }
}
