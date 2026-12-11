//! Génération Digest exécutée par le moteur `nemo-ai`.
//!
//! Le moteur porte tout ce qui relève de l'IA : choix One-Shot/Map-Reduce,
//! budgets, quotas, retries, fallbacks, checkpoints, reprise et usage. Ce
//! module conserve la persistance métier : job et tentative, `digest.json`,
//! manifeste `needs_review` lu par la revue et l'export, questions sources et
//! enrichissement.

use super::digest_strategy::{
    DIGEST_OPERATION_TYPE, DIGEST_SEMANTIC_VERSION, DigestOperationInput, DigestStrategy,
};
use super::*;
use nemo_ai::{
    AiError, AiEvent, AiEventKind, AiEventSink, AiExecutionMode, AiExecutionReport, AiRoute,
    AiRouteOperation, AiRunOptions, AiRunPolicy,
};
use std::sync::mpsc;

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
}

/// Appel du moteur, exécuté sur un thread dédié pour relayer la progression.
#[derive(Clone, Copy)]
pub(super) struct EngineCall<'a> {
    pub(super) vault: &'a Vault,
    pub(super) route: AiRoute<'a>,
    pub(super) strategy: &'a dyn nemo_ai::AiOperationStrategy,
    pub(super) input: &'a serde_json::Value,
    pub(super) operation_id: Option<&'a str>,
    pub(super) policy: AiRunPolicy,
    /// Libellé de l'opération affiché au démarrage.
    pub(super) label: &'a str,
}

/// Transmet les événements du moteur au thread qui orchestre le cas d'usage.
struct ChannelEventSink(mpsc::Sender<AiEvent>);

impl AiEventSink for ChannelEventSink {
    fn emit(&self, event: AiEvent) {
        // Un récepteur fermé signifie seulement que plus personne n'affiche la progression.
        let _ = self.0.send(event);
    }
}

pub(super) type EngineOutcome = Result<(serde_json::Value, AiExecutionReport), AiError>;

/// Exécute une stratégie sur le moteur et relaie chaque événement à `progress`.
/// Renvoie aussi l'identifiant d'opération observé, connu même en cas d'échec.
pub(super) fn execute_on_engine(
    call: EngineCall<'_>,
    run_id: &str,
    progress: &mut ProgressCallback<'_>,
) -> (EngineOutcome, Option<String>) {
    let (sender, receiver) = mpsc::channel();
    let mut observed_operation_id = None;
    let joined = std::thread::scope(|scope| {
        let worker = scope.spawn(move || {
            let sink = ChannelEventSink(sender);
            call.route.execute(AiRouteOperation {
                vault: call.vault,
                operation_id: call.operation_id,
                strategy: call.strategy,
                input: call.input,
                events: &sink,
                cancellation: None,
                run: AiRunOptions { business_key: None, policy: call.policy },
            })
        });
        // Le canal se ferme quand le thread de travail se termine.
        for event in receiver {
            if observed_operation_id.is_none() {
                observed_operation_id = Some(event.operation_id.clone());
            }
            progress(relay_ai_event(&event, run_id, call.label));
        }
        worker.join()
    });
    let outcome = joined.unwrap_or_else(|_| {
        Err(AiError::Strategy("l'exécution IA s'est arrêtée brutalement".to_owned()))
    });
    (outcome, observed_operation_id)
}

fn stage_label(stage: Option<&str>) -> String {
    match stage {
        Some("one_shot") => "One-Shot".to_owned(),
        Some("map") => "Map".to_owned(),
        Some(stage) if stage.starts_with("reduce") => format!("Reduce ({stage})"),
        Some(stage) => stage.to_owned(),
        None => "IA".to_owned(),
    }
}

/// Traduit un événement du moteur en progression applicative, sans secret.
fn relay_ai_event(event: &AiEvent, run_id: &str, label: &str) -> ExecutionProgress {
    let stage = stage_label(event.stage.as_deref());
    let progress = match event.kind {
        AiEventKind::OperationStarted => {
            ExecutionProgress::step_started(format!("{label} (nemo-ai)"))
        }
        AiEventKind::StageStarted => ExecutionProgress::step_started(format!("Étape {stage}")),
        AiEventKind::RequestStarted => {
            ExecutionProgress::activity(format!("Appel au fournisseur — étape {stage}"))
        }
        AiEventKind::QuotaWait => ExecutionProgress::informational(format!(
            "Attente imposée par la limite `{}` : {} ms",
            event.quota.as_deref().unwrap_or("fournisseur"),
            event.retry_after_ms.unwrap_or_default()
        )),
        AiEventKind::RetryScheduled => ExecutionProgress::warning(format!(
            "Nouvelle tentative programmée dans {} ms",
            event.retry_after_ms.unwrap_or_default()
        )),
        AiEventKind::FallbackSwitched => ExecutionProgress::warning(format!(
            "Bascule vers le profil de secours `{}`",
            event.provider_profile_id.as_deref().unwrap_or("suivant")
        )),
        AiEventKind::CheckpointReused => {
            ExecutionProgress::informational(format!("Étape {stage} déjà validée : réutilisée"))
        }
        AiEventKind::CheckpointSaved => {
            ExecutionProgress::activity(format!("Étape {stage} validée et enregistrée"))
        }
        AiEventKind::Progress => match (event.completed_units, event.total_units) {
            (Some(completed), Some(total)) if total > 0 => ExecutionProgress::percentage(
                u8::try_from(completed.saturating_mul(100) / total).unwrap_or(100),
                format!("Étape {stage} : {completed}/{total} unités"),
            ),
            _ => ExecutionProgress::activity(format!("Étape {stage} en cours")),
        },
        AiEventKind::StageCompleted => {
            ExecutionProgress::activity(format!("Étape {stage} terminée"))
        }
        AiEventKind::OperationCompleted => {
            if event.message.as_deref() == Some("result_reused") {
                ExecutionProgress::informational(
                    "Entrées inchangées : résultat IA existant réutilisé sans appel fournisseur",
                )
            } else {
                ExecutionProgress::informational("Génération IA terminée")
            }
        }
        AiEventKind::OperationInterrupted => {
            ExecutionProgress::warning("Génération interrompue ; elle reste reprenable")
        }
        AiEventKind::OperationFailed => ExecutionProgress::error(format!(
            "Échec de la génération IA ({})",
            event.message.as_deref().unwrap_or("erreur")
        )),
        AiEventKind::Unknown => ExecutionProgress::activity("Événement IA"),
    };
    progress.with_ai_operation_id(event.operation_id.clone()).with_run_id(run_id.to_owned())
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

/// Empreinte métier des entrées : version sémantique Digest, entrée de
/// l'opération (sources, niveau, consigne) et activation de l'enrichissement.
/// Profil et modèle sont comparés à part. Sans enrichissement, l'empreinte
/// reste celle des runs antérieurs à l'option.
pub(super) fn digest_input_fingerprint(
    input: &serde_json::Value,
    enrich: bool,
) -> Result<String, AppError> {
    let bytes = if enrich {
        serde_json::to_vec(&(DIGEST_SEMANTIC_VERSION, input, "enrichment"))
    } else {
        serde_json::to_vec(&(DIGEST_SEMANTIC_VERSION, input))
    }
    .map_err(|error| CoreError::Persistence(format!("empreinte de l'entrée Digest : {error}")))?;
    Ok(hex::encode(Sha256::digest(&bytes)))
}

/// Options métier qui déterminent l'entrée d'une génération Digest.
#[derive(Clone, Copy)]
pub(super) struct DigestInputSpec<'a> {
    pub(super) detail_level: DigestDetailLevel,
    pub(super) user_instructions: Option<&'a str>,
    pub(super) enrich: bool,
}

/// Entrées métier d'une génération Digest, calculées sans appel IA.
pub(super) struct PreparedDigestInput {
    pub(super) session: Session,
    pub(super) packet: DigestPreparedPacket,
    pub(super) packet_path: String,
    pub(super) packet_sha256: String,
    pub(super) evidence_sources: Vec<DigestEvidenceSource>,
    pub(super) user_instructions: Option<String>,
    pub(super) operation_input: DigestOperationInput,
    pub(super) input_value: serde_json::Value,
    pub(super) input_fingerprint: String,
}

impl NemoApp {
    /// Résout séance, cours et paquet, puis calcule l'entrée de l'opération et
    /// son empreinte métier. Le préflight et la génération partagent ce calcul.
    pub(super) fn prepare_digest_input(
        &self,
        session_reference: &str,
        packet_reference: Option<&str>,
        spec: DigestInputSpec<'_>,
        resume: Option<&DigestResumeContext>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<PreparedDigestInput, AppError> {
        let DigestInputSpec { detail_level, user_instructions, enrich } = spec;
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
        if let Some(resume) = resume
            && resume.expected_options.get("packet_sha256").and_then(serde_json::Value::as_str)
                != Some(packet_sha256.as_str())
        {
            return Err(CoreError::Conflict(
                "le paquet préparé du run source a changé ; relance `nemo digest run`".to_owned(),
            )
            .into());
        }
        let evidence_sources = digest_evidence_sources(&packet)?;
        let user_instructions =
            Self::resolve_digest_user_instructions(&self.vault, user_instructions, resume)?;
        let operation_input =
            DigestOperationInput::from_packet(&packet, detail_level, user_instructions.as_deref());
        let input_value = operation_input.to_value()?;
        let input_fingerprint = digest_input_fingerprint(&input_value, enrich)?;
        Ok(PreparedDigestInput {
            session,
            packet,
            packet_path,
            packet_sha256,
            evidence_sources,
            user_instructions,
            operation_input,
            input_value,
            input_fingerprint,
        })
    }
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
            },
            "digest_input_fingerprint": input_fingerprint,
            "packet_id": packet.packet_id,
            "packet_sha256": packet_sha256,
            "digest_detail_level": detail_level.as_str(),
            "digest_enrichment": enrich,
            "source_ids": source_ids,
        });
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

        self.update_processing_progress(&job_reference, ProcessingStage::Generate, 0.25)?;
        let resume_operation_id =
            resume.as_ref().and_then(|resume| resume.ai_operation_id.as_deref());
        let (engine_outcome, observed_operation_id) = execute_on_engine(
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
        );
        let generation = engine_outcome.map_err(AppError::from).and_then(|(value, report)| {
            let draft: DigestDraft = serde_json::from_value(value.clone()).map_err(|error| {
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
            Ok((draft, report))
        });
        let (mut draft, report) = match generation {
            Ok(result) => result,
            Err(error) => {
                let failure_manifest = serde_json::json!({
                    "schema_version": 1,
                    "artifact_kind": "digest_run_manifest",
                    "run_id": run_id,
                    "ai_operation_id": observed_operation_id,
                    "job_id": job.id.to_string(),
                    "packet_id": packet.packet_id,
                    "packet_path": packet_path,
                    "packet_sha256": packet_sha256,
                    "provider_profile_id": provider_profile.id,
                    "provider_kind": provider_profile.kind.as_str(),
                    "model": provider_profile.model,
                    "prompt_version": DIGEST_SEMANTIC_VERSION,
                    "digest_input_fingerprint": input_fingerprint,
                    "status": "failed",
                    "failure": truncate_failure_message(&error.to_string()),
                    "created_at": created_at,
                });
                if let Ok(bytes) = serde_json::to_vec_pretty(&failure_manifest) {
                    let _ = self.write_new_digest_artifact(&manifest_relative, &bytes);
                }
                let _ = self.fail_processing_job(
                    &job_reference,
                    "digest_generation_failed",
                    &truncate_failure_message(&error.to_string()),
                );
                return Err(error);
            }
        };
        self.update_processing_progress(&job_reference, ProcessingStage::Validate, 0.75)?;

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
            Err(error) => {
                let failure_relative = run_directory.join("source-questions/failure.json");
                let failure = serde_json::json!({
                    "schema_version": 1,
                    "artifact_kind": "digest_source_questions_failure",
                    "run_id": run_id,
                    "prompt_version": crate::ai_contracts::SOURCE_QUESTIONS_PROMPT_VERSION,
                    "failure": truncate_failure_message(&error.to_string()),
                });
                self.vault.ensure_directory(run_directory.join("source-questions"))?;
                self.write_new_digest_artifact(
                    &failure_relative,
                    &pretty_json(&failure, "de l'échec d'extraction des questions")?,
                )?;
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
            Err(error) => {
                let failure_relative = run_directory.join("enrichment/failure.json");
                let failure = serde_json::json!({
                    "schema_version": 1,
                    "artifact_kind": "digest_enrichment_failure",
                    "run_id": run_id,
                    "prompt_version": crate::ai_contracts::DIGEST_ENRICHMENT_PROMPT_VERSION,
                    "failure": truncate_failure_message(&error.to_string()),
                });
                self.vault.ensure_directory(run_directory.join("enrichment"))?;
                self.write_new_digest_artifact(
                    &failure_relative,
                    &pretty_json(&failure, "de l'échec d'enrichissement")?,
                )?;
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
            enriched_item_count: enrichment.item_count,
            review_state: "needs_review".to_owned(),
            digest_path,
            raw_response_path,
            request_path,
            manifest_path,
            disposition: if resumed {
                DigestRunDisposition::Resumed
            } else {
                DigestRunDisposition::Generated
            },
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
        let created = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = fs::DirBuilder::new();
                builder.mode(0o700);
                builder.create(&absolute)
            }
            #[cfg(not(unix))]
            {
                fs::create_dir(&absolute)
            }
        };
        created.map_err(|error| {
            CoreError::Persistence(format!(
                "création du dossier immuable du digest {} : {error}",
                run_directory.display()
            ))
            .into()
        })
    }
}
