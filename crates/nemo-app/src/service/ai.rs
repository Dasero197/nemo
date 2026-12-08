//! Opérations applicatives liées au cycle de vie des opérations IA.

use super::*;
use crate::digest::{
    DigestMapExecution, DigestMapUnitStatus, DigestReduceExecution, DigestReduceLevelStore,
    normalize_optional_map_evidence_excerpts, validate_map_fragment_evidence_against_request,
    validate_reduce_request_against_context, validate_reduced_fragment,
};
use nemo_llm::{
    DIGEST_FRAGMENT_ARTIFACT_SCHEMA_VERSION, DigestFragment, DigestFragmentArtifact,
    DigestFragmentProcessingMetadata, StructuredRequest, StructuredResponse,
};

impl NemoApp {
    /// Crée une opération IA persistante commune à Digest, Topics, Questions et futures intégrations.
    pub fn create_ai_operation(
        &self,
        operation_type: &str,
        run_id: Option<&str>,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<AiOperationRecord, AppError> {
        let record =
            AiOperationStore::open(&self.vault).create(operation_type, run_id, provider, model)?;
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
    #[tracing::instrument(skip_all, fields(operation = "ai.operation.list"))]
    pub fn list_ai_operations_use_case(
        &self,
        _input: &crate::ListAiOperationsInput,
    ) -> Result<ApplicationResult<Vec<AiOperationRecord>>, AppError> {
        self.list_ai_operations().map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de consultation d'une opération IA et de ses artefacts.
    #[tracing::instrument(skip_all, fields(operation = "ai.operation.inspect"))]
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

    /// Persiste la requête exacte utilisée pour une tentative fournisseur.
    /// Les secrets de transport ne font pas partie de StructuredRequest.
    pub(super) fn persist_ai_intermediate_json(
        &self,
        operation_id: &str,
        name: &str,
        value: &serde_json::Value,
    ) -> Result<AiOperationRecord, AppError> {
        let mut store = AiOperationStore::open(&self.vault);
        store.persist_intermediate_json(operation_id, name, value)
    }

    /// Normalise les états interrompus et prépare une revalidation locale sans fournisseur.
    pub(super) fn prepare_ai_operation_local_retry(
        &self,
        operation_id: &str,
    ) -> Result<AiOperationInspection, AppError> {
        let mut store = AiOperationStore::open(&self.vault);
        let record = store.prepare_local_retry(operation_id)?;
        tracing::info!(
            ai_operation_id = %record.operation_id,
            state = ?record.state,
            attempt_count = record.attempts.len(),
            "opération IA préparée pour reprise locale"
        );
        store.inspect(operation_id)
    }

    /// Vérifie qu'une reprise locale utilise encore le prompt et le schéma qui ont
    /// produit la réponse. Les anciennes opérations sont relues depuis request.json.
    pub(super) fn validate_ai_operation_request_compatibility(
        &self,
        inspection: &AiOperationInspection,
        expected_prompt_version: &str,
        expected_system_prompt: &str,
        expected_response_schema: &serde_json::Value,
        legacy_request_path: &Path,
    ) -> Result<StructuredRequest, AppError> {
        let attempt_number = inspection.record.request_attempt().map(|attempt| attempt.number);
        let persisted_request = attempt_number.and_then(|attempt| {
            inspection.intermediate_results.iter().find(|artifact| {
                artifact.attempt == attempt && artifact.path.ends_with("/request.json")
            })
        });
        let request_value = if let Some(artifact) = persisted_request {
            artifact.value.clone()
        } else {
            let absolute = self.vault.resolve_relative(legacy_request_path)?;
            let bytes = read_regular_file_limited(&absolute, MAX_DIGEST_REVIEW_ARTIFACT_BYTES)
                .map_err(|error| {
                    CoreError::Persistence(format!("lecture de la requête IA historique : {error}"))
                })?;
            serde_json::from_slice(&bytes).map_err(|error| {
                CoreError::Persistence(format!("requête IA historique invalide : {error}"))
            })?
        };
        let request: StructuredRequest =
            serde_json::from_value(request_value).map_err(|error| {
                CoreError::Persistence(format!("requête IA persistée invalide : {error}"))
            })?;
        request.validate().map_err(|error| {
            CoreError::Persistence(format!("contrat de requête IA persistée invalide : {error}"))
        })?;
        let expected_model = inspection
            .record
            .request_attempt()
            .and_then(|attempt| attempt.model.as_deref())
            .or(inspection.record.model.as_deref())
            .ok_or_else(|| {
                CoreError::Conflict("modèle absent du manifeste d'opération IA".to_owned())
            })?;
        if request.model != expected_model
            || request.prompt_version != expected_prompt_version
            || request.system_prompt != expected_system_prompt
            || &request.response_schema != expected_response_schema
        {
            return Err(CoreError::Conflict(
                "la requête IA persistée utilise un modèle, un prompt ou un schéma qui n'est plus compatible avec la version actuelle ; la revalidation locale est refusée pour préserver la provenance".to_owned(),
            )
            .into());
        }
        Ok(request)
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
        if inspection.record.state == AiOperationState::Completed {
            return Ok(inspection);
        }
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
                self.retry_digest_map_reduce_operation(operation_id)
            }
            operation_type => Err(CoreError::Conflict(format!(
                "la reprise locale avec validation métier n'est pas prise en charge pour `{operation_type}`"
            ))
            .into()),
        }
    }

    /// Revalide localement une unité Map/Reduce à partir de la requête et de la
    /// réponse brute de sa dernière tentative. Aucun fournisseur n'est appelé.
    fn retry_digest_map_reduce_operation(
        &self,
        operation_id: &str,
    ) -> Result<AiOperationInspection, AppError> {
        let inspection = self.prepare_ai_operation_local_retry(operation_id)?;
        if inspection.record.state == AiOperationState::Completed {
            return Ok(inspection);
        }
        let run_id = inspection.record.run_id.as_deref().ok_or_else(|| {
            CoreError::Conflict("run_id absent pour l'opération Digest Map/Reduce".to_owned())
        })?;
        let (session_id, run_directory, manifest) = self.locate_digest_run_directory(run_id)?;
        validate_digest_map_reduce_run_manifest(&manifest, run_id, &session_id, &run_directory)?;

        let packet_id =
            manifest.get("packet_id").and_then(serde_json::Value::as_str).ok_or_else(|| {
                CoreError::Persistence("packet_id absent du manifeste Digest".to_owned())
            })?;
        let packet_path =
            manifest.get("packet_path").and_then(serde_json::Value::as_str).ok_or_else(|| {
                CoreError::Persistence("packet_path absent du manifeste Digest".to_owned())
            })?;
        let packet_sha256 =
            manifest.get("packet_sha256").and_then(serde_json::Value::as_str).ok_or_else(|| {
                CoreError::Persistence("packet_sha256 absent du manifeste Digest".to_owned())
            })?;
        let (packet, actual_packet_path, actual_packet_sha256) =
            self.load_prepared_digest_packet(&session_id, Some(packet_id))?;
        if actual_packet_path != packet_path || actual_packet_sha256 != packet_sha256 {
            return Err(CoreError::Conflict(
                "le paquet source du run Digest ne correspond plus à son manifeste immuable"
                    .to_owned(),
            )
            .into());
        }

        let mut pipeline =
            DigestPipelineStore::open(&self.vault, &run_directory).map_err(|error| {
                CoreError::Persistence(format!("ouverture du pipeline Digest : {error}"))
            })?;
        if pipeline.plan().packet_id != packet.packet_id
            || pipeline.plan().packet_sha256 != packet_sha256
        {
            return Err(CoreError::Conflict(
                "le plan Map-Reduce ne correspond pas au paquet source du run".to_owned(),
            )
            .into());
        }

        let (attempt, request, response, recorded_at) =
            latest_ai_attempt_request_response(&inspection)?;
        let candidate = ai_operation_candidate(&inspection, &response)?;
        let candidate_text = serde_json::to_string(&candidate).map_err(|error| {
            CoreError::Persistence(format!("sérialisation du résultat corrigé : {error}"))
        })?;
        if let Some(work_unit_id) = inspection.record.operation_type.strip_prefix("digest_map:") {
            let unit = pipeline
                .plan()
                .work_units
                .iter()
                .find(|unit| unit.work_unit_id == work_unit_id)
                .cloned()
                .ok_or_else(|| CoreError::NotFound {
                    entity: "unité Map du plan",
                    reference: work_unit_id.to_owned(),
                })?;
            let checkpoint = pipeline
                .manifest()
                .units
                .iter()
                .find(|checkpoint| checkpoint.work_unit_id == work_unit_id)
                .ok_or_else(|| CoreError::NotFound {
                    entity: "checkpoint Map",
                    reference: work_unit_id.to_owned(),
                })?;
            let checkpoint_attempt = checkpoint.attempt;
            let checkpoint_status = checkpoint.status;
            if checkpoint_attempt != attempt.number {
                return Err(CoreError::Conflict(format!(
                    "la tentative IA {} ne correspond pas à la tentative du checkpoint Map {}",
                    attempt.number, checkpoint_attempt
                ))
                .into());
            }
            if !matches!(
                checkpoint_status,
                DigestMapUnitStatus::Failed | DigestMapUnitStatus::Succeeded
            ) {
                return Err(CoreError::Conflict(format!(
                    "le checkpoint Map `{work_unit_id}` n'est ni failed ni succeeded"
                ))
                .into());
            }
            self.begin_local_ai_operation_validation(operation_id, &candidate)?;
            let expected_map_schema = nemo_llm::digest_fragment_schema().map_err(|error| {
                CoreError::Persistence(format!("schéma Digest Map embarqué invalide : {error}"))
            })?;
            if request.prompt_version != nemo_llm::DIGEST_FRAGMENT_PROMPT_VERSION
                || request.system_prompt
                    != include_str!("../../../../prompts/digest-map-fragment-v4.md")
                || request.response_schema != expected_map_schema
            {
                return self.fail_local_digest_validation(
                    operation_id,
                    "local_digest_map_request",
                    "version, instructions système ou schéma de la requête Map non pris en charge",
                );
            }
            let normalized_output =
                match normalize_optional_map_evidence_excerpts(&candidate_text, &packet, &unit) {
                    Ok(output) => output,
                    Err(error) => {
                        return self.fail_local_digest_validation(
                            operation_id,
                            "local_digest_map_normalization",
                            &error.to_string(),
                        );
                    }
                };
            let fragment = match DigestFragment::parse_and_validate(
                &normalized_output,
                &unit.fragment_id(),
                &unit.work_unit_id,
                &unit.input_chunk_ids(),
            ) {
                Ok(fragment) => fragment,
                Err(error) => {
                    return self.fail_local_digest_validation(
                        operation_id,
                        "local_digest_map_fragment",
                        &error.to_string(),
                    );
                }
            };
            if let Err(error) =
                validate_map_fragment_evidence_against_request(&packet, &unit, &request, &fragment)
            {
                return self.fail_local_digest_validation(
                    operation_id,
                    "local_digest_map_evidence",
                    &error.to_string(),
                );
            }
            let artifact = DigestFragmentArtifact {
                schema_version: DIGEST_FRAGMENT_ARTIFACT_SCHEMA_VERSION,
                artifact_kind: "digest_fragment".to_owned(),
                fragment,
                processing_metadata: DigestFragmentProcessingMetadata {
                    provider_id: response.provider_id.clone(),
                    model: response.model.clone(),
                    prompt_version: request.prompt_version.clone(),
                    attempt: attempt.number,
                    recorded_at,
                    usage: response.usage,
                },
            };
            artifact.validate().map_err(|error| {
                CoreError::Persistence(format!("artefact Map local invalide : {error}"))
            })?;
            let execution = DigestMapExecution {
                request: request.clone(),
                response: response.clone(),
                normalized_output,
                artifact: artifact.clone(),
            };
            let validated = serde_json::to_value(&artifact).map_err(|error| {
                CoreError::Persistence(format!("sérialisation du fragment Map validé : {error}"))
            })?;
            self.persist_ai_validated(operation_id, &validated)?;

            match checkpoint_status {
                DigestMapUnitStatus::Failed => pipeline
                    .record_local_map_success(
                        work_unit_id,
                        attempt.number,
                        &execution,
                        &chrono::Utc::now().to_rfc3339(),
                    )
                    .map_err(|error| {
                        CoreError::Persistence(format!(
                            "publication du checkpoint Map revalidé : {error}"
                        ))
                    })?,
                DigestMapUnitStatus::Succeeded => {
                    let stored_artifact =
                        pipeline.load_map_result(work_unit_id).map_err(|error| {
                            CoreError::Persistence(format!(
                                "lecture du checkpoint Map existant : {error}"
                            ))
                        })?;
                    let (stored_request, stored_response) = pipeline
                        .load_map_execution_metadata(work_unit_id, &packet)
                        .map_err(|error| {
                            CoreError::Persistence(format!(
                                "vérification du checkpoint Map existant : {error}"
                            ))
                        })?;
                    if stored_artifact != artifact
                        || stored_request != request
                        || stored_response != response
                    {
                        return Err(CoreError::Conflict(
                            "le checkpoint Map déjà validé diffère de la revalidation locale"
                                .to_owned(),
                        )
                        .into());
                    }
                }
                _ => {
                    return Err(CoreError::Conflict(format!(
                        "le checkpoint Map `{work_unit_id}` n'est ni failed ni succeeded"
                    ))
                    .into());
                }
            }
        } else if let Some(reduce_reference) =
            inspection.record.operation_type.strip_prefix("digest_reduce:")
        {
            let (level_text, work_unit_id) = reduce_reference.split_once(':').ok_or_else(|| {
                CoreError::Conflict("type d'opération Reduce invalide".to_owned())
            })?;
            let level =
                level_text.parse::<u32>().ok().filter(|level| *level > 0).ok_or_else(|| {
                    CoreError::Conflict(
                        "niveau Reduce invalide dans le type d'opération".to_owned(),
                    )
                })?;
            let pipeline_directory = pipeline.pipeline_directory().to_path_buf();
            let reduce_plan =
                DigestReduceLevelStore::read_existing_plan(&self.vault, &pipeline_directory, level)
                    .map_err(|error| {
                        CoreError::Persistence(format!("lecture du plan Reduce : {error}"))
                    })?;
            let unit = reduce_plan
                .units
                .iter()
                .find(|unit| unit.work_unit_id == work_unit_id)
                .cloned()
                .ok_or_else(|| CoreError::NotFound {
                    entity: "unité Reduce du plan",
                    reference: work_unit_id.to_owned(),
                })?;
            if unit.level != level {
                return Err(CoreError::Conflict(
                    "niveau de l'unité Reduce incompatible avec son opération IA".to_owned(),
                )
                .into());
            }
            let mut reduce_store = DigestReduceLevelStore::open_existing(
                &self.vault,
                &pipeline_directory,
                reduce_plan,
            )
            .map_err(|error| {
                CoreError::Persistence(format!("ouverture du niveau Reduce : {error}"))
            })?;
            if reduce_store.attempt(work_unit_id).map_err(CoreError::Persistence)? != attempt.number
            {
                return Err(CoreError::Conflict(
                    "la tentative IA ne correspond pas à la tentative du checkpoint Reduce"
                        .to_owned(),
                )
                .into());
            }
            let checkpoint_is_retryable =
                reduce_store.unit_failed(work_unit_id).map_err(CoreError::Persistence)?
                    || reduce_store.unit_succeeded(work_unit_id).map_err(CoreError::Persistence)?;
            if !checkpoint_is_retryable {
                return Err(CoreError::Conflict(format!(
                    "le checkpoint Reduce `{work_unit_id}` n'est ni failed ni succeeded"
                ))
                .into());
            }
            let children = load_reduce_child_artifacts(
                &self.vault,
                &pipeline,
                &pipeline_directory,
                level,
                &unit.children,
            )?;
            self.begin_local_ai_operation_validation(operation_id, &candidate)?;
            if let Err(error) = validate_reduce_request_against_context(
                &request,
                &packet.session_title,
                &unit,
                &children,
            ) {
                return self.fail_local_digest_validation(
                    operation_id,
                    "local_digest_reduce_request",
                    &error.to_string(),
                );
            }
            let fragment = match DigestFragment::parse_and_validate(
                &candidate_text,
                &unit.fragment_id(),
                &unit.work_unit_id,
                &unit.input_chunk_ids,
            ) {
                Ok(fragment) => fragment,
                Err(error) => {
                    return self.fail_local_digest_validation(
                        operation_id,
                        "local_digest_reduce_fragment",
                        &error.to_string(),
                    );
                }
            };
            if let Err(error) = validate_reduced_fragment(&fragment, &children) {
                return self.fail_local_digest_validation(
                    operation_id,
                    "local_digest_reduce_evidence",
                    &error.to_string(),
                );
            }
            let artifact = DigestFragmentArtifact {
                schema_version: DIGEST_FRAGMENT_ARTIFACT_SCHEMA_VERSION,
                artifact_kind: "digest_fragment".to_owned(),
                fragment,
                processing_metadata: DigestFragmentProcessingMetadata {
                    provider_id: response.provider_id.clone(),
                    model: response.model.clone(),
                    prompt_version: request.prompt_version.clone(),
                    attempt: attempt.number,
                    recorded_at,
                    usage: response.usage,
                },
            };
            artifact.validate().map_err(|error| {
                CoreError::Persistence(format!("artefact Reduce local invalide : {error}"))
            })?;
            let execution = DigestReduceExecution {
                request: request.clone(),
                response: response.clone(),
                normalized_output: candidate_text,
                artifact: artifact.clone(),
            };
            let validated = serde_json::to_value(&artifact).map_err(|error| {
                CoreError::Persistence(format!("sérialisation du fragment Reduce validé : {error}"))
            })?;
            self.persist_ai_validated(operation_id, &validated)?;

            if reduce_store.unit_failed(work_unit_id).map_err(CoreError::Persistence)? {
                reduce_store
                    .record_local_success(
                        work_unit_id,
                        attempt.number,
                        &execution,
                        &chrono::Utc::now().to_rfc3339(),
                    )
                    .map_err(|error| {
                        CoreError::Persistence(format!(
                            "publication du checkpoint Reduce revalidé : {error}"
                        ))
                    })?;
            } else if reduce_store.unit_succeeded(work_unit_id).map_err(CoreError::Persistence)? {
                let stored_artifact =
                    reduce_store.load_result(work_unit_id).map_err(CoreError::Persistence)?;
                let (stored_request, stored_response) = reduce_store
                    .load_execution_metadata(work_unit_id)
                    .map_err(CoreError::Persistence)?;
                if stored_artifact != artifact
                    || stored_request != request
                    || stored_response != response
                {
                    return Err(CoreError::Conflict(
                        "le checkpoint Reduce déjà validé diffère de la revalidation locale"
                            .to_owned(),
                    )
                    .into());
                }
            } else {
                return Err(CoreError::Conflict(format!(
                    "le checkpoint Reduce `{work_unit_id}` n'est ni failed ni succeeded"
                ))
                .into());
            }
        } else {
            return Err(CoreError::Conflict(
                "type d'opération IA Map/Reduce non reconnu".to_owned(),
            )
            .into());
        }

        self.mark_ai_operation_state(operation_id, AiOperationState::Completed)?;
        self.inspect_ai_operation(operation_id)
    }

    fn begin_local_ai_operation_validation(
        &self,
        operation_id: &str,
        candidate: &serde_json::Value,
    ) -> Result<(), AppError> {
        self.mark_ai_operation_state(operation_id, AiOperationState::Parsing)?;
        self.persist_ai_parsed(operation_id, candidate)?;
        self.mark_ai_operation_state(operation_id, AiOperationState::Validating)?;
        Ok(())
    }

    fn fail_local_digest_validation<T>(
        &self,
        operation_id: &str,
        step: &str,
        message: &str,
    ) -> Result<T, AppError> {
        self.record_ai_operation_error(
            operation_id,
            AiOperationState::ValidationFailed,
            AiOperationError {
                step: step.to_owned(),
                kind: "validation_error".to_owned(),
                message: nemo_core::redact_secrets(message),
                fields: Vec::new(),
            },
        )?;
        Err(CoreError::Conflict(message.to_owned()).into())
    }

    fn locate_digest_run_directory(
        &self,
        run_id: &str,
    ) -> Result<(String, PathBuf, serde_json::Value), AppError> {
        let parsed_run_id = run_id
            .parse::<RunId>()
            .map_err(|error| CoreError::Conflict(format!("run_id Digest invalide : {error}")))?;
        let run_id = parsed_run_id.to_string();
        let runs_relative = PathBuf::from(".nemo/digests/runs");
        let runs_root = self.vault.resolve_relative(&runs_relative)?;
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
            let session_name = session_entry.file_name().to_string_lossy().into_owned();
            let Ok(session_id) = session_name.parse::<SessionId>() else {
                continue;
            };
            let session_id = session_id.to_string();
            let run_relative = runs_relative.join(&session_id).join(format!("run-{run_id}"));
            let run_absolute = self.vault.resolve_relative(&run_relative)?;
            match fs::symlink_metadata(&run_absolute) {
                Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                    matches.push((session_id, run_relative));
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
        let (session_id, run_relative) = match matches.as_slice() {
            [one] => one.clone(),
            [] => {
                return Err(CoreError::NotFound {
                    entity: "run Digest à revalider",
                    reference: run_id,
                }
                .into());
            }
            _ => {
                return Err(CoreError::AmbiguousReference {
                    reference: run_id,
                    matches: matches.iter().map(|(session_id, _)| session_id.clone()).collect(),
                }
                .into());
            }
        };
        let run_absolute = self.vault.resolve_relative(&run_relative)?;
        let manifest_bytes = read_regular_file_limited(
            &run_absolute.join("manifest.json"),
            MAX_DIGEST_REVIEW_ARTIFACT_BYTES,
        )?;
        let manifest: serde_json::Value =
            serde_json::from_slice(&manifest_bytes).map_err(|error| {
                CoreError::Persistence(format!("manifeste du run Digest invalide : {error}"))
            })?;
        Ok((session_id, run_relative, manifest))
    }

    /// Cas d'usage typé de reprise locale, sans appel au fournisseur IA.
    #[tracing::instrument(skip_all, fields(operation = "ai.operation.retry"))]
    pub fn retry_ai_operation_use_case(
        &self,
        input: &crate::RetryAiOperationInput,
    ) -> Result<ApplicationResult<AiOperationInspection>, AppError> {
        self.retry_ai_operation_locally(&input.operation_id).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé d'enregistrement d'une correction humaine versionnée.
    #[tracing::instrument(skip_all, fields(operation = "ai.operation.correct"))]
    pub fn correct_ai_operation_use_case(
        &self,
        input: &crate::CorrectAiOperationInput,
    ) -> Result<ApplicationResult<AiOperationRecord>, AppError> {
        self.correct_ai_operation(&input.operation_id, &input.correction).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé d'inspection du plan Digest sans appel fournisseur.
    #[tracing::instrument(skip_all, fields(operation = "digest.plan.inspect"))]
    pub fn inspect_digest_plan_use_case(
        &self,
        input: &crate::InspectDigestPlanInput,
        provider_profile: &ProviderProfile,
    ) -> Result<ApplicationResult<DigestPlanningReport>, AppError> {
        self.inspect_digest_plan(
            &input.session_reference,
            input.packet_reference.as_deref(),
            provider_profile,
            input.user_instructions.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    pub fn inspect_digest_plan(
        &self,
        session_reference: &str,
        packet_reference: Option<&str>,
        provider_profile: &ProviderProfile,
        user_instructions: Option<&str>,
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
        validate_digest_user_instructions(user_instructions)?;
        let user_prompt = build_digest_user_prompt_with_instructions(
            &packet,
            DigestDetailLevel::Detailed,
            user_instructions,
        )?;
        let system_prompt = digest_system_prompt().to_owned();
        let schema = digest_generation_schema()?;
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
        let user_instructions_tokens = if let Some(instructions) = user_instructions {
            LocalTokenizer::new()
                .count_text(provider_profile, instructions)
                .map_err(|error| {
                    CoreError::Conflict(format!(
                        "comptabilisation locale de la consigne Digest impossible : {error}"
                    ))
                })?
                .upper_bound
        } else {
            0
        };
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
        let map_plan_result = match user_instructions {
            Some(instructions) => build_digest_generation_plan_for_safe_requests_with_instructions(
                &packet,
                &packet_sha256,
                map_configuration,
                provider_profile,
                Some(instructions),
            ),
            None => build_digest_generation_plan_for_safe_requests(
                &packet,
                &packet_sha256,
                map_configuration,
                provider_profile,
            ),
        };
        let map_plan = map_plan_result.map_err(|error| {
            CoreError::Conflict(format!("planification Map impossible : {error}"))
        })?;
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
            user_instructions_tokens,
            budgets,
            map_plan,
            reduce_policy: "les groupes Reduce sont formés après Map à partir des fragments sérialisés réellement produits; seules les unités adjacentes qui tiennent ensemble sont regroupées".to_owned(),
        })
    }
}

fn latest_ai_attempt_request_response(
    inspection: &AiOperationInspection,
) -> Result<
    (crate::ai_operations::AiOperationAttempt, StructuredRequest, StructuredResponse, String),
    AppError,
> {
    let attempt = inspection.record.attempts.last().cloned().ok_or_else(|| {
        CoreError::Conflict("aucune tentative fournisseur à revalider".to_owned())
    })?;
    let raw_path = attempt.raw_response_path.as_deref().ok_or_else(|| {
        CoreError::Conflict(
            "la dernière tentative ne contient aucune réponse fournisseur ; une reprise locale est impossible".to_owned(),
        )
    })?;
    if inspection.record.raw_response_path.as_deref() != Some(raw_path) {
        return Err(CoreError::Conflict(
            "la réponse brute globale ne correspond pas à la dernière tentative fournisseur"
                .to_owned(),
        )
        .into());
    }
    let raw_value = inspection.raw_response.clone().ok_or_else(|| CoreError::NotFound {
        entity: "réponse brute de la dernière tentative IA",
        reference: inspection.record.operation_id.clone(),
    })?;
    let response: StructuredResponse = serde_json::from_value(raw_value).map_err(|error| {
        CoreError::Persistence(format!("réponse brute de la tentative IA invalide : {error}"))
    })?;
    let requests = inspection
        .intermediate_results
        .iter()
        .filter(|artifact| {
            artifact.attempt == attempt.number && artifact.path.ends_with("/request.json")
        })
        .collect::<Vec<_>>();
    let [request_artifact] = requests.as_slice() else {
        return Err(CoreError::Conflict(format!(
            "la dernière tentative IA {} doit posséder exactement une requête persistée",
            attempt.number
        ))
        .into());
    };
    let request: StructuredRequest = serde_json::from_value(request_artifact.value.clone())
        .map_err(|error| {
            CoreError::Persistence(format!(
                "requête persistée de la tentative IA invalide : {error}"
            ))
        })?;
    request.validate().map_err(|error| {
        CoreError::Persistence(format!("contrat de la requête IA persistée invalide : {error}"))
    })?;
    validate_ai_response_identity(&inspection.record, &request, &response)?;
    let recorded_at = attempt.started_at.to_rfc3339();
    Ok((attempt, request, response, recorded_at))
}

fn validate_ai_response_identity(
    record: &AiOperationRecord,
    request: &StructuredRequest,
    response: &StructuredResponse,
) -> Result<(), AppError> {
    let expected_provider = record.provider.as_deref().ok_or_else(|| {
        CoreError::Conflict("fournisseur absent de l'opération IA persistée".to_owned())
    })?;
    let expected_model = record.model.as_deref().ok_or_else(|| {
        CoreError::Conflict("modèle absent de l'opération IA persistée".to_owned())
    })?;
    if request.model != expected_model {
        return Err(CoreError::Conflict(
            "la requête brute ne correspond pas au modèle de l'opération IA".to_owned(),
        )
        .into());
    }
    response.validate_for(expected_provider, expected_model).map_err(|error| {
        CoreError::Conflict(format!("identité de la réponse IA invalide : {error}"))
    })?;
    Ok(())
}

fn ai_operation_candidate(
    inspection: &AiOperationInspection,
    response: &StructuredResponse,
) -> Result<serde_json::Value, AppError> {
    let base = if let Some(parsed) = inspection.parsed_result.as_ref() {
        parsed.clone()
    } else {
        match serde_json::from_str::<serde_json::Value>(&response.output_text) {
            Ok(value) => value,
            Err(error) => inspection.correction.clone().ok_or_else(|| {
                CoreError::Conflict(format!(
                    "la réponse brute n'est pas un JSON réparable et aucune correction humaine n'est disponible : {error}"
                ))
            })?,
        }
    };
    Ok(match inspection.correction.as_ref() {
        Some(correction) => crate::ai_operations::merge_json(&base, correction),
        None => base,
    })
}

fn validate_digest_map_reduce_run_manifest(
    manifest: &serde_json::Value,
    run_id: &str,
    session_id: &str,
    run_directory: &Path,
) -> Result<(), AppError> {
    let expected_pipeline_path =
        run_directory.join("pipeline/manifest.json").to_string_lossy().replace('\\', "/");
    let actual_pipeline_path =
        manifest.get("pipeline_manifest_path").and_then(serde_json::Value::as_str);
    if manifest.get("artifact_kind").and_then(serde_json::Value::as_str)
        != Some("digest_run_manifest")
        || manifest.get("run_id").and_then(serde_json::Value::as_str) != Some(run_id)
        || manifest.get("generation_mode").and_then(serde_json::Value::as_str) != Some("map_reduce")
        || manifest.get("status").and_then(serde_json::Value::as_str) != Some("failed")
        || manifest
            .get("session_id")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|value| value != session_id)
        || actual_pipeline_path != Some(expected_pipeline_path.as_str())
    {
        return Err(CoreError::Conflict(
            "le manifeste ne correspond pas à un run Map-Reduce en échec".to_owned(),
        )
        .into());
    }
    Ok(())
}

fn load_reduce_child_artifacts(
    vault: &Vault,
    pipeline: &DigestPipelineStore,
    pipeline_directory: &Path,
    current_level: u32,
    children: &[crate::digest::DigestReduceChild],
) -> Result<Vec<DigestFragmentArtifact>, AppError> {
    let mut artifacts = Vec::with_capacity(children.len());
    for child in children {
        if pipeline.plan().work_units.iter().any(|unit| {
            unit.work_unit_id == child.work_unit_id && unit.fragment_id() == child.fragment_id
        }) {
            artifacts.push(pipeline.load_map_result(&child.work_unit_id).map_err(|error| {
                CoreError::Persistence(format!("chargement du fragment Map enfant : {error}"))
            })?);
            continue;
        }
        let mut found = None;
        for level in 1..current_level {
            let plan = crate::digest::DigestReduceLevelStore::read_existing_plan(
                vault,
                pipeline_directory,
                level,
            )
            .map_err(|error| {
                CoreError::Persistence(format!("lecture du plan Reduce {level} : {error}"))
            })?;
            let matching_unit = plan.units.iter().find(|unit| {
                unit.work_unit_id == child.work_unit_id && unit.fragment_id() == child.fragment_id
            });
            if matching_unit.is_some() {
                let store = crate::digest::DigestReduceLevelStore::open_existing(
                    vault,
                    pipeline_directory,
                    plan,
                )
                .map_err(|error| {
                    CoreError::Persistence(format!("ouverture du niveau Reduce {level} : {error}"))
                })?;
                found = Some(store.load_result(&child.work_unit_id).map_err(|error| {
                    CoreError::Persistence(format!(
                        "chargement du fragment Reduce enfant : {error}"
                    ))
                })?);
                break;
            }
        }
        artifacts.push(found.ok_or_else(|| CoreError::NotFound {
            entity: "fragment enfant du plan Reduce",
            reference: child.fragment_id.clone(),
        })?);
    }
    Ok(artifacts)
}
