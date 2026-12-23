//! Génération Digest exécutée par le moteur `nemo-ai`.
//!
//! Le moteur porte tout ce qui relève de l'IA : choix One-Shot/Map-Reduce,
//! budgets, quotas, retries, fallbacks, checkpoints, reprise et usage. Ce
//! module conserve la persistance métier : job et tentative, `digest.json`,
//! manifeste `needs_review` lu par la revue et l'export, questions sources et
//! enrichissement.

use super::ai_engine_call::{EngineCall, execute_on_engine_noting_cancellation};
use super::digest_input::{DigestInputSpec, PreparedDigestInput};
use super::digest_strategy::{DIGEST_OPERATION_TYPE, DIGEST_SEMANTIC_VERSION, DigestStrategy};
use super::*;
use nemo_ai::{AiExecutionMode, AiRoute, AiRunPolicy};
use nemo_fs::ReadablePath;

/// Demande de génération Digest, initiale ou reprise.
pub(super) struct DigestRunRequest<'a> {
    pub(super) session_reference: &'a str,
    pub(super) packet_reference: Option<&'a str>,
    pub(super) route: AiRoute<'a>,
    pub(super) detail_level: DigestDetailLevel,
    pub(super) user_instructions: Option<&'a str>,
    pub(super) resume: Option<DigestResumeContext>,
    pub(super) policy: AiRunPolicy,
    /// Enrichissement pédagogique hors sources, activé explicitement.
    pub(super) enrich: bool,
    /// Charge acceptée par l'appelant ; sans elle, une reprise garde celle du run source.
    pub(super) workload: Option<crate::WorkloadRecord>,
}

const fn generation_mode_name(mode: AiExecutionMode) -> &'static str {
    match mode {
        AiExecutionMode::OneShot => "single_shot",
        AiExecutionMode::MapReduce => "map_reduce",
    }
}

fn relative_path_string(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn pretty_json(value: &impl Serialize, what: &str) -> Result<Vec<u8>, AppError> {
    serde_json::to_vec_pretty(value)
        .map_err(|error| CoreError::Persistence(format!("sérialisation {what} : {error}")).into())
}

impl NemoApp {
    pub(super) fn run_digest_internal(
        &self,
        request: DigestRunRequest<'_>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<DigestRunOutcome, AppError> {
        let DigestRunRequest {
            session_reference,
            packet_reference,
            route,
            detail_level,
            user_instructions,
            resume,
            policy,
            enrich,
            workload,
        } = request;
        let resumed = resume.is_some();
        let provider_profile = route.profile;
        let provider = route.provider;
        progress(ExecutionProgress::activity("Validation du profil fournisseur"));
        provider_profile
            .validate()
            .map_err(|error| nemo_ai::LlmError::InvalidRequest(error.to_string()))?;
        if provider.id() != provider_profile.kind.as_str() {
            return Err(nemo_ai::LlmError::InvalidRequest(
                "l'adaptateur ne correspond pas au type du profil fournisseur".to_owned(),
            )
            .into());
        }
        if !provider.capabilities().structured_json {
            return Err(nemo_ai::LlmError::Unsupported(
                "le fournisseur ne prend pas en charge les sorties JSON structurées".to_owned(),
            )
            .into());
        }
        ensure_nemo_ai_route(provider)?;
        let detail_level = resume
            .as_ref()
            .and_then(|resume| resume.expected_options.get("digest_detail_level"))
            .and_then(serde_json::Value::as_str)
            .and_then(DigestDetailLevel::parse)
            .unwrap_or(detail_level);
        let enrich = match resume.as_ref() {
            Some(resume) => resume
                .expected_options
                .get("digest_enrichment")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            None => enrich,
        };

        let PreparedDigestInput {
            session,
            packet,
            packet_path,
            packet_sha256,
            evidence_sources,
            user_instructions,
            operation_input,
            input_value,
            input_fingerprint,
        } = self.prepare_digest_input(
            session_reference,
            packet_reference,
            DigestInputSpec { detail_level, user_instructions, enrich },
            resume.as_ref(),
            progress,
        )?;
        let user_instructions_sha256 = user_instructions
            .as_deref()
            .map(|instructions| hex::encode(Sha256::digest(instructions.as_bytes())));
        let user_instructions_bytes = user_instructions.as_ref().map_or(0, String::len);
        let strategy = DigestStrategy::new(operation_input, provider_profile.temperature)?;
        // Un plan impossible (limites du profil trop basses) est refusé avant de
        // créer la tâche et le run : ils resteraient sinon listés comme
        // reprenables alors que la reprise échouerait à l'identique.
        route.plan(&strategy, &input_value)?;
        let source_ids =
            evidence_sources.iter().map(|source| source.resource_id.clone()).collect::<Vec<_>>();

        let mut run_options = serde_json::json!({
            "provider_profile_id": provider_profile.id,
            "provider_kind": provider_profile.kind.as_str(),
            "provider_protocol": provider_profile.kind.protocol(),
            "model": provider_profile.model,
            "temperature": provider_profile.temperature,
            "fallback_profiles": provider_profile.fallback_profiles,
            "ai_operation_type": DIGEST_OPERATION_TYPE,
            "ai_semantic_version": DIGEST_SEMANTIC_VERSION,
            "ai_run_policy": match policy {
                AiRunPolicy::ReuseOrResume => "reuse_or_resume",
                AiRunPolicy::Recompute => "recompute",
                AiRunPolicy::RecomputeOrResume => "recompute_or_resume",
            },
            "digest_input_fingerprint": input_fingerprint,
            "packet_id": packet.packet_id,
            "packet_sha256": packet_sha256,
            "digest_detail_level": detail_level.as_str(),
            "digest_enrichment": enrich,
            "source_ids": source_ids,
        });
        let recorded_workload = match workload {
            Some(record) => serde_json::to_value(record).ok(),
            None => {
                resume.as_ref().and_then(|resume| resume.expected_options.get("workload")).cloned()
            }
        };
        let recorded_workload_value = recorded_workload;
        if let Some(recorded_workload) = recorded_workload_value.as_ref() {
            run_options["workload"] = recorded_workload.clone();
        }
        if let Some(instructions_sha256) = user_instructions_sha256.as_deref() {
            run_options["user_instructions_sha256"] =
                serde_json::Value::String(instructions_sha256.to_owned());
            run_options["user_instructions_bytes"] = serde_json::json!(user_instructions_bytes);
        }
        if let Some(resume) = resume.as_ref()
            && resume.source_job_was_running
        {
            self.interrupt_processing_job(
                &resume.job_reference,
                Some(ProcessingFailure::new(
                    "digest_process_interrupted",
                    "processus précédent arrêté ; reprise explicite demandée",
                )?),
            )?;
        }
        let metadata = RunMetadata::new(
            format!("llm:{}", provider_profile.kind.as_str()),
            None,
            Some(provider_profile.model.clone()),
            run_options,
            Some(DIGEST_SEMANTIC_VERSION.to_owned()),
            packet_path.clone(),
            Some(format!("digest-v{DIGEST_SCHEMA_VERSION}")),
        )?;
        let (job_reference, run, job) = if let Some(resume) = resume.as_ref() {
            // Aucune limite métier de tentatives : une reprise ne rejoue que les
            // étapes non validées, et le nombre d'exécutions reste visible.
            let source_job = self.show_processing_job(&resume.job_reference)?.job;
            if source_job.attempt_count >= source_job.max_attempts {
                self.extend_digest_job_attempt_limit(&resume.job_reference)?;
            }
            self.requeue_processing_job(&resume.job_reference)?;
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
        // `nemo jobs cancel` arrête l'opération IA aussitôt : l'appel déjà parti est
        // abandonné (le fournisseur peut tout de même le facturer).
        let _cancel_watch = self.watch_job_cancellation(&job_reference)?;
        super::processing::report_processing_run_started(&run, progress);
        let run_id = run.id.to_string();
        let run_reference = run.id.short_ref();
        let run_directory = PathBuf::from(".nemo/digests/runs")
            .join(session.id.to_string())
            .join(format!("run-{run_id}"));
        let fail_setup = |code: &str, error: AppError| -> AppError {
            let _ = self.fail_processing_job(
                &job_reference,
                code,
                &truncate_failure_message(&error.to_string()),
            );
            error
        };
        if let Err(error) = self.create_digest_run_directory(&run_directory) {
            return Err(fail_setup("digest_artifact_setup_failed", error));
        }
        let _run_lock = acquire_digest_run_lock(&self.vault, &run_directory, true)
            .map_err(|error| fail_setup("digest_run_lock_failed", error))?;
        if let Some(instructions) = user_instructions.as_deref() {
            self.write_new_digest_artifact(
                &run_directory.join("user-instructions.txt"),
                instructions.as_bytes(),
            )
            .map_err(|error| fail_setup("digest_instruction_snapshot_failed", error))?;
        }

        let request_relative = run_directory.join("request.json");
        let raw_response_relative = run_directory.join("raw-response.json");
        let digest_relative = run_directory.join("digest.json");
        let manifest_relative = run_directory.join("manifest.json");
        let request_path = relative_path_string(&request_relative);
        let raw_response_path = relative_path_string(&raw_response_relative);
        let digest_path = relative_path_string(&digest_relative);
        let manifest_path = relative_path_string(&manifest_relative);
        let created_at = Utc::now().to_rfc3339();

        self.update_processing_progress(&job_reference, ProcessingStage::Generate, 0.25)
            .map_err(|error| fail_setup("digest_progress_failed", error))?;
        let resume_operation_id =
            resume.as_ref().and_then(|resume| resume.ai_operation_id.as_deref());
        // Étapes déjà validées au moment de la reprise : si le moteur n'en
        // réutilise aucune, la reprise a tout rejoué (les budgets du profil
        // décident du découpage, donc des identifiants d'unités).
        let validated_before_resume = match resume_operation_id {
            Some(operation_id) => {
                nemo_ai::AiCheckpointStore::open(&self.vault).list(operation_id)?.len()
            }
            None => 0,
        };
        let interrupted_by_cancellation = std::cell::Cell::new(false);
        let cancellation_text = AppError::from(nemo_ai::AiError::Cancelled).to_string();
        let generation_manifest = |status: &str, operation_id: Option<&str>, failure: &str| {
            serde_json::json!({
                "schema_version": 1,
                "artifact_kind": "digest_run_manifest",
                "run_id": run_id,
                "ai_operation_id": operation_id,
                "job_id": job.id.to_string(),
                "packet_id": packet.packet_id,
                "packet_path": packet_path,
                "packet_sha256": packet_sha256,
                "provider_profile_id": provider_profile.id,
                "provider_kind": provider_profile.kind.as_str(),
                "model": provider_profile.model,
                "prompt_version": DIGEST_SEMANTIC_VERSION,
                "digest_input_fingerprint": input_fingerprint,
                "status": status,
                "failure": truncate_failure_message(failure),
                "created_at": created_at,
            })
        };
        let (engine_outcome, observed_operation_id) = execute_on_engine_noting_cancellation(
            EngineCall {
                vault: &self.vault,
                route,
                strategy: &strategy,
                input: &input_value,
                operation_id: resume_operation_id,
                policy,
                label: "Génération IA du digest",
            },
            &run_id,
            progress,
            |cancelled_operation_id| {
                // Annulé par `nemo jobs cancel` : le job l'est déjà, il n'y a ni
                // manifeste d'interruption ni transition à enregistrer.
                if self.processing_job_is_cancelled(&job_reference) {
                    return;
                }
                // Le manifeste et le job passent à `interrupted` avant que l'activité
                // d'arrêt ne se termine : après, un arrêt confirmé quitte le processus.
                if let Ok(bytes) = serde_json::to_vec_pretty(&generation_manifest(
                    "interrupted",
                    cancelled_operation_id,
                    &cancellation_text,
                )) {
                    let _ = self.write_new_digest_artifact(&manifest_relative, &bytes);
                }
                let recorded = ProcessingFailure::new(
                    "digest_interrupted",
                    "génération interrompue ; reprise possible avec `nemo digest run`",
                )
                .map_err(AppError::from)
                .and_then(|failure| self.interrupt_processing_job(&job_reference, Some(failure)));
                match recorded {
                    Ok(_) => interrupted_by_cancellation.set(true),
                    Err(error) => {
                        tracing::warn!(error = %error, "interruption du digest non enregistrée");
                    }
                }
            },
        );
        let generation = engine_outcome.map_err(AppError::from).and_then(|(value, report)| {
            // Les motifs des éléments écartés par les unités Map voyagent dans le résultat final,
            // à côté du digest : ils ne font pas partie du digest lui-même.
            let mut draft_value = value.clone();
            let map_dropped: Vec<String> = draft_value
                .as_object_mut()
                .and_then(|object| object.remove(super::digest_strategy::FINAL_DROPPED_KEY))
                .and_then(|causes| serde_json::from_value(causes).ok())
                .unwrap_or_default();
            let draft: DigestDraft = serde_json::from_value(draft_value).map_err(|error| {
                CoreError::Persistence(format!("digest renvoyé par nemo-ai illisible : {error}"))
            })?;
            validate_digest_topics(&draft)?;
            progress(ExecutionProgress::activity(
                "Validation des éléments et des preuves du digest",
            ));
            self.write_new_digest_artifact(
                &request_relative,
                &pretty_json(
                    &serde_json::json!({
                        "ai_operation_id": report.operation_id,
                        "operation_type": DIGEST_OPERATION_TYPE,
                        "semantic_version": DIGEST_SEMANTIC_VERSION,
                        "digest_input_fingerprint": input_fingerprint,
                        "generation_mode": generation_mode_name(report.mode),
                    }),
                    "de la requête digest",
                )?,
            )?;
            self.write_digest_artifact_atomic(
                &raw_response_relative,
                &pretty_json(&value, "du résultat IA du digest")?,
            )?;
            self.write_new_digest_artifact(
                &digest_relative,
                &pretty_json(&draft, "du digest validé")?,
            )?;
            Ok((draft, report, map_dropped))
        });
        let (mut draft, report, digest_items_dropped) = match generation {
            Ok(result) => result,
            Err(error) => {
                // Annulé par `nemo jobs cancel` : le job l'est déjà, l'erreur le dit.
                if self.processing_job_is_cancelled(&job_reference) {
                    return Err(Self::cancelled_processing_error());
                }
                // Une interruption a déjà son manifeste, écrit sous protection.
                if !interrupted_by_cancellation.get() {
                    let failure_manifest = generation_manifest(
                        "failed",
                        observed_operation_id.as_deref(),
                        &error.to_string(),
                    );
                    if let Ok(bytes) = serde_json::to_vec_pretty(&failure_manifest) {
                        let _ = self.write_new_digest_artifact(&manifest_relative, &bytes);
                    }
                }
                if !interrupted_by_cancellation.get() {
                    let code = if super::digest_strategy::is_empty_digest_error(&error) {
                        super::digest_strategy::EMPTY_DIGEST_FAILURE_CODE
                    } else {
                        "digest_generation_failed"
                    };
                    let _ = self.fail_processing_job(
                        &job_reference,
                        code,
                        &truncate_failure_message(&error.to_string()),
                    );
                }
                return Err(error);
            }
        };
        if !digest_items_dropped.is_empty() {
            progress(ExecutionProgress::activity(format!(
                "{} élément(s) ou preuve(s) écarté(s) : la source ne les confirme pas",
                digest_items_dropped.len()
            )));
        }
        self.update_processing_progress(&job_reference, ProcessingStage::Validate, 0.75)
            .map_err(|error| fail_setup("digest_progress_failed", error))?;

        // Trace d'échec d'une étape : son écriture ne doit jamais masquer la
        // cause de l'échec ni empêcher de clore le job.
        let record_stage_failure = |directory: &str, file: &Path, failure: &serde_json::Value| {
            let written = self
                .vault
                .ensure_directory(run_directory.join(directory))
                .map_err(AppError::from)
                .and_then(|_| pretty_json(failure, "de l'échec d'étape"))
                .and_then(|bytes| self.write_new_digest_artifact(file, &bytes));
            if let Err(write_error) = written {
                tracing::warn!(error = %write_error, stage = directory, "trace d'échec d'étape non écrite");
            }
        };

        let fail_stage = |stage: &str, error: AppError, extra: serde_json::Value| -> AppError {
            let failure_message = truncate_failure_message(&error.to_string());
            let mut manifest = serde_json::json!({
                "schema_version": 1,
                "artifact_kind": "digest_run_manifest",
                "run_id": run_id,
                "ai_operation_id": report.operation_id,
                "status": "failed",
                "failure_stage": stage,
                "failure": failure_message,
                "digest_path": digest_path,
            });
            if let (Some(target), Some(extra)) = (manifest.as_object_mut(), extra.as_object()) {
                target.extend(extra.clone());
            }
            if let Ok(bytes) = serde_json::to_vec_pretty(&manifest) {
                let _ = self.write_new_digest_artifact(&manifest_relative, &bytes);
            }
            let _ = self.fail_processing_job(
                &job_reference,
                &format!("digest_{stage}_failed"),
                &failure_message,
            );
            error
        };

        // Un arrêt confirmé pendant une étape suivante est une interruption, pas
        // un échec : même manifeste, même état de job que pendant la génération.
        let interrupt_stage = |error: AppError| -> AppError {
            if let Ok(bytes) = serde_json::to_vec_pretty(&generation_manifest(
                "interrupted",
                Some(report.operation_id.as_str()),
                &cancellation_text,
            )) {
                let _ = self.write_new_digest_artifact(&manifest_relative, &bytes);
            }
            let recorded = ProcessingFailure::new(
                "digest_interrupted",
                "génération interrompue ; reprise possible avec `nemo digest run`",
            )
            .map_err(AppError::from)
            .and_then(|failure| self.interrupt_processing_job(&job_reference, Some(failure)));
            if let Err(record_error) = recorded {
                tracing::warn!(error = %record_error, "interruption du digest non enregistrée");
            }
            error
        };
        let is_cancelled =
            |error: &AppError| matches!(error, AppError::Llm(nemo_ai::LlmError::Cancelled));

        progress(ExecutionProgress::activity(
            "Extraction des questions présentes dans les sources",
        ));
        let source_questions = match self.extract_and_persist_source_questions(
            &packet,
            &run_directory,
            &run_id,
            route,
            policy,
            progress,
        ) {
            Ok(summary) => summary,
            Err(error) if is_cancelled(&error) => return Err(interrupt_stage(error)),
            Err(error) => {
                let failure_relative = run_directory.join("source-questions/failure.json");
                let failure = serde_json::json!({
                    "schema_version": 1,
                    "artifact_kind": "digest_source_questions_failure",
                    "run_id": run_id,
                    "prompt_version": crate::ai_contracts::SOURCE_QUESTIONS_PROMPT_VERSION,
                    "failure": truncate_failure_message(&error.to_string()),
                });
                record_stage_failure("source-questions", &failure_relative, &failure);
                return Err(fail_stage(
                    "source_questions",
                    error,
                    serde_json::json!({
                        "source_questions_failure_path": relative_path_string(&failure_relative),
                    }),
                ));
            }
        };
        let enrichment = if enrich {
            progress(ExecutionProgress::activity("Enrichissement pédagogique explicite"));
            self.enrich_digest(
                super::digest_enrichment::DigestEnrichmentRequest {
                    draft: &mut draft,
                    run_directory: &run_directory,
                    run_id: &run_id,
                    instructions: user_instructions.as_deref(),
                    route,
                    evidence_sources: &evidence_sources,
                    policy,
                },
                progress,
            )
        } else {
            Ok(super::digest_enrichment::DigestEnrichmentSummary::default())
        };
        let enrichment = match enrichment {
            Ok(summary) => summary,
            Err(error) if is_cancelled(&error) => return Err(interrupt_stage(error)),
            Err(error) => {
                let failure_relative = run_directory.join("enrichment/failure.json");
                let failure = serde_json::json!({
                    "schema_version": 1,
                    "artifact_kind": "digest_enrichment_failure",
                    "run_id": run_id,
                    "prompt_version": crate::ai_contracts::DIGEST_ENRICHMENT_PROMPT_VERSION,
                    "failure": truncate_failure_message(&error.to_string()),
                });
                record_stage_failure("enrichment", &failure_relative, &failure);
                return Err(fail_stage(
                    "enrichment",
                    error,
                    serde_json::json!({
                        "source_questions_path": relative_path_string(
                            &run_directory.join("source-questions/manifest.json"),
                        ),
                        "enrichment_failure_path": relative_path_string(&failure_relative),
                    }),
                ));
            }
        };
        let mut provider_profiles_used = report.served_profile_ids.clone();
        if provider_profiles_used.is_empty() {
            provider_profiles_used.push(provider_profile.id.clone());
        }
        for profile_id in provider.provider_profiles_used() {
            if !provider_profiles_used.contains(&profile_id) {
                provider_profiles_used.push(profile_id);
            }
        }
        if enrichment.item_count > 0 {
            self.write_digest_artifact_atomic(
                &digest_relative,
                &pretty_json(&draft, "du digest enrichi")?,
            )?;
        }

        let finalization = (|| -> Result<(), AppError> {
            progress(ExecutionProgress::activity("Persistance du run Digest"));
            self.update_processing_progress(&job_reference, ProcessingStage::Validate, 0.95)?;
            let digest_absolute = self.vault.resolve_relative(&digest_relative)?;
            let digest_sha256 = Vault::fingerprint_file(&digest_absolute)?.sha256;
            let mut manifest = serde_json::Map::new();
            let mut insert = |key: &str, value: serde_json::Value| {
                manifest.insert(key.to_owned(), value);
            };
            insert("schema_version", serde_json::json!(1));
            insert("artifact_kind", serde_json::json!("digest_run_manifest"));
            insert("run_id", serde_json::json!(run_id));
            insert("ai_operation_id", serde_json::json!(report.operation_id));
            insert("ai_operation_type", serde_json::json!(DIGEST_OPERATION_TYPE));
            insert("run_reference", serde_json::json!(run_reference));
            insert("job_id", serde_json::json!(job.id.to_string()));
            insert("attempt_number", serde_json::json!(run.attempt_number));
            insert("session_id", serde_json::json!(session.id.to_string()));
            insert("session_title", serde_json::json!(session.title));
            insert("packet_id", serde_json::json!(packet.packet_id));
            insert("packet_path", serde_json::json!(packet_path));
            insert("packet_sha256", serde_json::json!(packet_sha256));
            insert("digest_input_fingerprint", serde_json::json!(input_fingerprint));
            insert("provider_profile_id", serde_json::json!(provider_profile.id));
            insert("provider_kind", serde_json::json!(provider_profile.kind.as_str()));
            insert("provider_protocol", serde_json::json!(provider_profile.kind.protocol()));
            insert("model", serde_json::json!(provider_profile.model));
            insert("temperature", serde_json::json!(provider_profile.temperature));
            insert("prompt_version", serde_json::json!(DIGEST_SEMANTIC_VERSION));
            insert("generation_mode", serde_json::json!(generation_mode_name(report.mode)));
            insert("map_unit_count", serde_json::json!(report.map_units));
            insert("reduce_level_count", serde_json::json!(report.reduce_levels));
            insert("reused_checkpoints", serde_json::json!(report.reused_checkpoints));
            insert("reused_result", serde_json::json!(report.reused_result));
            insert(
                "calibrated_output_percent",
                serde_json::json!(report.calibrated_output_percent),
            );
            insert("elapsed_ms", serde_json::json!(report.elapsed_ms));
            if let Some(workload) = recorded_workload_value.as_ref() {
                insert("workload", workload.clone());
            }
            insert("token_usage", serde_json::json!(report.usage));
            insert("digest_schema_version", serde_json::json!(draft.schema_version));
            insert("retry_stats", serde_json::json!(provider.retry_stats()));
            insert("provider_profiles_used", serde_json::json!(provider_profiles_used));
            insert("status", serde_json::json!("needs_review"));
            insert("validation_state", serde_json::json!("valid"));
            insert("digest_sha256", serde_json::json!(digest_sha256));
            insert("item_count", serde_json::json!(draft.items.len()));
            insert(
                "source_questions_created_count",
                serde_json::json!(source_questions.created_count),
            );
            insert(
                "source_questions_revised_count",
                serde_json::json!(source_questions.revised_count),
            );
            insert(
                "source_questions_duplicate_count",
                serde_json::json!(source_questions.duplicate_count),
            );
            insert("source_questions_dropped", serde_json::json!(source_questions.dropped));
            insert("digest_items_dropped", serde_json::json!(digest_items_dropped));
            insert("digest_enrichment", serde_json::json!(enrich));
            insert("enriched_item_count", serde_json::json!(enrichment.item_count));
            if let Some(operation_id) = enrichment.ai_operation_id.as_deref() {
                insert("enrichment_ai_operation_id", serde_json::json!(operation_id));
                insert("enrichment_token_usage", serde_json::json!(enrichment.token_usage));
            }
            insert("source_ids", serde_json::json!(source_ids));
            insert("created_at", serde_json::json!(created_at));
            if let Some(instructions_sha256) = user_instructions_sha256.as_deref() {
                insert("user_instructions_sha256", serde_json::json!(instructions_sha256));
                insert("user_instructions_bytes", serde_json::json!(user_instructions_bytes));
            }
            let mut files = serde_json::Map::new();
            if user_instructions_sha256.is_some() {
                files.insert(
                    "user_instructions".to_owned(),
                    serde_json::json!(relative_path_string(
                        &run_directory.join("user-instructions.txt")
                    )),
                );
            }
            files.insert("request".to_owned(), serde_json::json!(request_path));
            files.insert("raw_response".to_owned(), serde_json::json!(raw_response_path));
            files.insert("digest".to_owned(), serde_json::json!(digest_path));
            files.insert(
                "source_questions".to_owned(),
                serde_json::json!(relative_path_string(
                    &run_directory.join("source-questions/manifest.json")
                )),
            );
            if enrichment.ai_operation_id.is_some() {
                files.insert(
                    "enrichment".to_owned(),
                    serde_json::json!(relative_path_string(
                        &run_directory.join("enrichment/validated.json")
                    )),
                );
            }
            insert("files", serde_json::Value::Object(files));
            self.write_new_digest_artifact(
                &manifest_relative,
                &pretty_json(&serde_json::Value::Object(manifest), "du manifeste digest")?,
            )?;
            self.succeed_processing_job(
                &job_reference,
                Some(digest_path.clone()),
                RunValidationState::Valid,
            )?;
            Ok(())
        })();
        if let Err(error) = finalization {
            let _ = self.fail_processing_job(
                &job_reference,
                "digest_persistence_failed",
                &truncate_failure_message(&error.to_string()),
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
            source_questions_dropped: source_questions.dropped,
            digest_items_dropped,
            enriched_item_count: enrichment.item_count,
            review_state: "needs_review".to_owned(),
            digest_path,
            raw_response_path,
            request_path,
            manifest_path,
            disposition: run_disposition(
                resumed,
                validated_before_resume,
                reused_for_disposition(report.reused_checkpoints, report.reused_result),
            ),
            abandoned_run_references: Vec::new(),
        })
    }

    /// Crée le dossier immuable d'un run Digest, accessible au seul propriétaire.
    fn create_digest_run_directory(&self, run_directory: &Path) -> Result<(), AppError> {
        let parent_directory = run_directory
            .parent()
            .ok_or_else(|| CoreError::Conflict("dossier parent du digest absent".to_owned()))?;
        self.vault.ensure_directory(parent_directory)?;
        let absolute = self.vault.resolve_relative(run_directory)?;
        let created = nemo_fs::create_dir_private(&absolute);
        created.map_err(|error| {
            CoreError::Persistence(format!(
                "création du dossier immuable du digest {} : {error}",
                run_directory.readable()
            ))
            .into()
        })
    }
}

/// Réutilisations à compter pour l'origine du run. Une opération déjà terminée
/// est servie d'un bloc : son résultat réutilisé compte, sans point de reprise.
fn reused_for_disposition(reused_checkpoints: u64, reused_result: bool) -> u64 {
    reused_checkpoints.max(u64::from(reused_result))
}

/// Origine d'un run : génération, reprise, ou reprise qui a tout rejoué parce
/// qu'aucune des étapes déjà validées n'a pu être réutilisée.
fn run_disposition(
    resumed: bool,
    validated_before_resume: usize,
    reused_checkpoints: u64,
) -> DigestRunDisposition {
    match (resumed, validated_before_resume, reused_checkpoints) {
        (false, _, _) => DigestRunDisposition::Generated,
        (true, validated, 0) if validated > 0 => DigestRunDisposition::ResumedReplayed,
        (true, _, _) => DigestRunDisposition::Resumed,
    }
}

#[cfg(test)]
mod disposition_tests {
    use super::*;

    #[test]
    fn a_resume_that_reuses_nothing_validated_is_reported_as_replayed() {
        assert_eq!(run_disposition(false, 0, 0), DigestRunDisposition::Generated);
        assert_eq!(run_disposition(true, 12, 12), DigestRunDisposition::Resumed);
        assert_eq!(run_disposition(true, 12, 3), DigestRunDisposition::Resumed);
        assert_eq!(run_disposition(true, 12, 0), DigestRunDisposition::ResumedReplayed);
        // Une opération terminée, servie d'un bloc, compte comme une réutilisation.
        let reused = reused_for_disposition(0, true);
        assert_eq!(run_disposition(true, 12, reused), DigestRunDisposition::Resumed);
        assert_eq!(
            run_disposition(true, 12, reused_for_disposition(0, false)),
            DigestRunDisposition::ResumedReplayed
        );
        // Rien n'était validé : il n'y avait rien à réutiliser.
        assert_eq!(run_disposition(true, 0, 0), DigestRunDisposition::Resumed);
    }
}
