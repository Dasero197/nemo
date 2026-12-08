//! Orchestration Map-Reduce de haut niveau pour la génération d'un digest.
//!
//! Les unités Map et les unités de chaque niveau Reduce sont checkpointées
//! individuellement. Les artefacts immuables sont revérifiés à la reprise et
//! les réponses déjà validées sont réutilisées sans nouvel appel fournisseur.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    path::Path,
};

use chrono::Utc;
use nemo_core::{ExecutionProgress, ProgressCallback};
use nemo_llm::{
    BudgetEngine, DigestDraft, DigestEvidenceSource, DigestFragmentArtifact, LlmProvider,
    LocalTokenizer, ModelOutcomeIssue, ProviderDigestTokenBudgets, ProviderProfile,
    StructuredRequest, TokenUsage, account_structured_request,
};
use nemo_vault::Vault;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest as Sha2Digest, Sha256};

use crate::ai_operations::{AiOperationError, AiOperationState, AiOperationStore};
use crate::service::DigestPreparedPacket;

use super::{
    DigestDetailLevel, DigestGenerationPlan, DigestMapExecutionOptions, DigestPipelineStore,
    DigestReduceConfiguration, DigestReduceExecutionOptions, DigestReduceLevelStore,
    build_digest_reduce_plan, build_digest_reduce_request,
    execute_digest_map_unit_with_output_budget_and_capture,
    execute_digest_reduce_unit_with_output_budget_and_capture, finalize_digest_fragments,
};

pub const DIGEST_MAP_REDUCE_ORCHESTRATOR_VERSION: &str = "digest-map-reduce-v2";
const MAX_PIPELINE_INDEX_BYTES: usize = 64 * 1024 * 1024;
const MAX_REDUCE_ARTIFACT_BYTES: usize = 24 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DigestGenerationMode {
    SingleShot,
    MapReduce,
}

impl DigestGenerationMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SingleShot => "single_shot",
            Self::MapReduce => "map_reduce",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DigestMapReduceOutput {
    pub draft: DigestDraft,
    pub request_index: Value,
    pub response_index: Value,
    pub token_usage: Option<TokenUsage>,
    pub map_unit_count: usize,
    pub reduce_level_count: u32,
    pub provider_profiles_used: Vec<String>,
}

/// Entrées empruntées nécessaires à une exécution Map-Reduce complète.
pub struct DigestMapReduceInput<'a, 'progress> {
    pub vault: &'a Vault,
    pub run_directory: &'a Path,
    pub packet: &'a DigestPreparedPacket,
    pub run_id: &'a str,
    pub plan: DigestGenerationPlan,
    pub evidence_sources: &'a [DigestEvidenceSource],
    pub provider_profile: &'a ProviderProfile,
    pub provider: &'a dyn LlmProvider,
    pub progress: &'progress mut ProgressCallback<'progress>,
    /// Budgets calculés à partir du profil provider actif ; ils ne sont jamais
    /// définis par l'orchestrateur et restent identiques pour tous les protocoles.
    pub budgets: ProviderDigestTokenBudgets,
    /// Configuration calculée à partir des budgets provider pour les nouveaux niveaux.
    pub reduce_configuration: DigestReduceConfiguration,
    pub detail_level: DigestDetailLevel,
    pub user_instructions: Option<&'a str>,
    /// Issue structurée éventuelle, pour conserver son type au-delà de l'orchestrateur.
    pub model_outcome_issue: &'a mut Option<ModelOutcomeIssue>,
}

fn begin_ai_operation_attempt(
    store: &mut AiOperationStore,
    operation_id: &str,
    provider_id: &str,
    model: &str,
) -> Result<(), String> {
    let state = store.inspect(operation_id).map_err(|error| error.to_string())?.record.state;
    if state == AiOperationState::Created {
        store
            .mark_state(operation_id, AiOperationState::Preparing)
            .map_err(|error| error.to_string())?;
    }
    store
        .mark_state(operation_id, AiOperationState::Generating)
        .map_err(|error| error.to_string())?;
    store
        .start_attempt(operation_id, Some(provider_id), Some(model))
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn capture_ai_operation_response(
    store: &mut AiOperationStore,
    operation_id: &str,
    response: &nemo_llm::StructuredResponse,
    provider_id: &str,
    model: &str,
) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(response)
        .map_err(|error| format!("sérialisation de la réponse brute IA : {error}"))?;
    store
        .persist_raw_response(operation_id, &bytes, Some(provider_id), Some(model))
        .map_err(|error| error.to_string())?;
    store.mark_state(operation_id, AiOperationState::Parsing).map_err(|error| error.to_string())?;
    Ok(())
}

fn fail_ai_operation_attempt(
    store: &mut AiOperationStore,
    operation_id: &str,
    error: &dyn std::fmt::Display,
) -> Result<AiOperationState, String> {
    let state = store.inspect(operation_id).map_err(|error| error.to_string())?.record.state;
    let failure_state = if matches!(state, AiOperationState::Parsing | AiOperationState::Validating)
    {
        AiOperationState::ValidationFailed
    } else {
        AiOperationState::Failed
    };
    store
        .record_error(
            operation_id,
            failure_state,
            AiOperationError {
                step: "digest_generation".to_owned(),
                kind: if failure_state == AiOperationState::ValidationFailed {
                    "validation_error"
                } else {
                    "operation_error"
                }
                .to_owned(),
                message: nemo_core::redact_secrets(&error.to_string()),
                fields: Vec::new(),
            },
        )
        .map_err(|persistence_error| persistence_error.to_string())?;
    Ok(failure_state)
}

fn complete_ai_operation(
    store: &mut AiOperationStore,
    operation_id: &str,
    parsed: &Value,
    validated: &Value,
) -> Result<(), String> {
    store.persist_parsed(operation_id, parsed).map_err(|error| error.to_string())?;
    store
        .mark_state(operation_id, AiOperationState::Validating)
        .map_err(|error| error.to_string())?;
    store.persist_validated(operation_id, validated).map_err(|error| error.to_string())?;
    store
        .mark_state(operation_id, AiOperationState::Completed)
        .map_err(|error| error.to_string())?;
    Ok(())
}

#[derive(Debug, Serialize)]
struct ResponseIndexEntry {
    stage: String,
    work_unit_id: String,
    provider_id: String,
    provider_profile_id: String,
    model: String,
    prompt_version: String,
    usage: Option<TokenUsage>,
    response_path: String,
    response_sha256: String,
}

/// Sélectionne le mode selon le seuil one-shot calculé par le profil provider.
#[must_use]
pub fn select_digest_generation_mode(
    estimated_prompt_tokens: u64,
    estimated_output_tokens: u64,
    single_shot_input_budget_tokens: u32,
    single_shot_output_budget_tokens: u32,
) -> DigestGenerationMode {
    if estimated_prompt_tokens > u64::from(single_shot_input_budget_tokens)
        || estimated_output_tokens > u64::from(single_shot_output_budget_tokens)
    {
        DigestGenerationMode::MapReduce
    } else {
        DigestGenerationMode::SingleShot
    }
}

/// Construit et exécute toutes les unités Map puis les niveaux Reduce nécessaires.
///
/// Le plan fourni doit déjà avoir été calculé à partir du paquet chargé et de son
/// empreinte. Les résultats Map sont checkpointés avant toute consolidation.
pub fn execute_digest_map_reduce(
    input: DigestMapReduceInput<'_, '_>,
) -> Result<DigestMapReduceOutput, String> {
    let DigestMapReduceInput {
        vault,
        run_directory,
        packet,
        run_id,
        plan,
        evidence_sources,
        provider_profile,
        provider,
        progress,
        budgets,
        reduce_configuration,
        detail_level,
        user_instructions,
        model_outcome_issue,
    } = input;
    if plan.packet_id != packet.packet_id {
        return Err("le plan Map-Reduce ne correspond pas au paquet préparé".to_owned());
    }
    if provider.id() != provider_profile.kind.as_str() {
        return Err("l'adaptateur ne correspond pas au type du profil fournisseur".to_owned());
    }
    if !provider.capabilities().structured_json {
        return Err("le fournisseur ne prend pas en charge les sorties JSON structurées".to_owned());
    }
    if budgets.map_input_tokens == 0
        || budgets.map_output_tokens == 0
        || budgets.reduce_input_tokens == 0
        || budgets.reduce_output_tokens == 0
        || budgets.max_supported_output_tokens == 0
        || budgets.map_output_retry_cap < budgets.map_output_tokens
        || budgets.reduce_output_retry_cap < budgets.reduce_output_tokens
        || budgets.output_escalation_multiplier <= 1
    {
        return Err(format!(
            "les capacités et ratios du profil `{}` ne permettent pas de calculer des budgets Map-Reduce utilisables",
            provider_profile.id
        ));
    }

    let created_at = Utc::now().to_rfc3339();
    let mut store =
        DigestPipelineStore::open_or_create(vault, run_directory, plan.clone(), &created_at)?;
    let pipeline_directory = store.pipeline_directory().to_path_buf();
    let mut response_entries = Vec::new();
    let mut map_request_entries = Vec::new();
    let mut reduce_request_entries = Vec::new();
    let mut reduce_level_summaries = Vec::new();
    let mut usages = Vec::new();
    // Index incrémental : si un appel échoue avant la fin du pipeline, les
    // réponses déjà reçues restent accessibles depuis le dossier du run.
    let mut captured_response_entries = Vec::<Value>::new();
    progress(ExecutionProgress::activity(format!(
        "Map — {} unité(s) à traiter",
        plan.work_units.len()
    )));

    // Les unités Map déjà validées sont réutilisées après revalidation de leurs
    // preuves contre la requête réellement persistée. Si un ancien fragment
    // contient une citation non vérifiable, seul ce checkpoint est invalidé et
    // régénéré ; les autres unités validées restent intactes.
    for unit in &plan.work_units {
        if store.map_unit_succeeded(&unit.work_unit_id)? {
            progress(ExecutionProgress::activity(format!(
                "Map {}/{} — checkpoint réutilisé",
                unit.sequence,
                plan.work_units.len()
            )));
            match store.load_map_execution_metadata(&unit.work_unit_id, packet) {
                Ok(_) => continue,
                Err(error) if is_recoverable_map_evidence_error(&error) => {
                    let current_estimate = super::planner::estimate_work_unit_tokens_for_profile(
                        packet,
                        unit,
                        provider_profile,
                    )?;
                    if current_estimate > u64::from(budgets.map_input_tokens) {
                        return Err(format!(
                            "le checkpoint Map `{}` doit être régénéré car ses preuves ne sont pas vérifiables, mais les plages historiques demandent environ {} tokens avec le profil courant, contre {} disponibles",
                            unit.work_unit_id, current_estimate, budgets.map_input_tokens,
                        ));
                    }
                    let invalidated_at = Utc::now().to_rfc3339();
                    store
                        .invalidate_succeeded_map_checkpoint(
                            &unit.work_unit_id,
                            &error,
                            &invalidated_at,
                        )
                        .map_err(|invalidation_error| {
                            format!(
                                "invalidation du checkpoint Map historique `{}` : {invalidation_error}",
                                unit.work_unit_id
                            )
                        })?;
                }
                Err(error) => {
                    return Err(format!(
                        "rechargement/validation du checkpoint Map `{}` tentative {} : {error}",
                        unit.work_unit_id,
                        store.map_attempt(&unit.work_unit_id)?
                    ));
                }
            }
        }
        let current_estimate =
            super::planner::estimate_work_unit_tokens_for_profile(packet, unit, provider_profile)?;
        if current_estimate > u64::from(budgets.map_input_tokens) {
            return Err(format!(
                "l'unité Map `{}` demande environ {} tokens avec l'estimateur du profil courant, contre {} disponibles ; augmente sa capacité de contexte ou ajuste ses ratios Map",
                unit.work_unit_id, current_estimate, budgets.map_input_tokens,
            ));
        }
        let mut output_budget = budgets.map_output_tokens;
        let mut ai_operation_store = AiOperationStore::open(vault);
        let ai_operation = ai_operation_store
            .create(
                format!("digest_map:{}", unit.work_unit_id),
                Some(run_id),
                Some(provider.id()),
                Some(&provider_profile.model),
            )
            .map_err(|error| format!("création de l'opération IA Map : {error}"))?;
        let (execution, completed_attempt) = loop {
            progress(ExecutionProgress::activity(format!(
                "Map {}/{} — appel fournisseur, tentative de sortie à {output_budget} tokens",
                unit.sequence,
                plan.work_units.len()
            )));
            let started_at = Utc::now().to_rfc3339();
            let request_started = std::time::Instant::now();
            let attempt =
                store.begin_map_attempt(&unit.work_unit_id, &started_at).map_err(|error| {
                    format!("initialisation de l'unité Map `{}` : {error}", unit.work_unit_id)
                })?;
            let attempt_directory = pipeline_directory
                .join("map")
                .join(&unit.work_unit_id)
                .join(format!("attempt-{attempt:06}"));
            begin_ai_operation_attempt(
                &mut ai_operation_store,
                &ai_operation.operation_id,
                provider.id(),
                &provider_profile.model,
            )?;
            let execution_result = {
                let ai_operation_store_cell = std::cell::RefCell::new(&mut ai_operation_store);
                execute_digest_map_unit_with_output_budget_and_capture(
                    packet,
                    unit,
                    provider_profile,
                    provider,
                    DigestMapExecutionOptions {
                        attempt,
                        recorded_at: &started_at,
                        max_output_tokens: output_budget,
                        detail_level,
                        user_instructions,
                    },
                    |request| {
                        let mut operation_store = ai_operation_store_cell.borrow_mut();
                        operation_store
                            .persist_intermediate_json(
                                &ai_operation.operation_id,
                                "request",
                                request,
                            )
                            .map(|_| ())
                            .map_err(|error| {
                                format!(
                                    "persistance de la requête Map dans l'opération IA : {error}"
                                )
                            })
                    },
                    |request, response| {
                        let raw_response_relative = attempt_directory.join("raw-response.json");
                        let response_bytes = serialize_bounded(
                            response,
                            MAX_REDUCE_ARTIFACT_BYTES,
                            "réponse brute Map",
                        )?;
                        let response_sha256 = sha256_hex(&response_bytes);
                        vault.write_atomic(&raw_response_relative, &response_bytes).map_err(
                            |error| format!("persistance de la réponse brute Map : {error}"),
                        )?;
                        let mut operation_store = ai_operation_store_cell.borrow_mut();
                        capture_ai_operation_response(
                            &mut operation_store,
                            &ai_operation.operation_id,
                            response,
                            provider.id(),
                            &provider_profile.model,
                        )?;
                        let estimated_input_tokens =
                            request_input_upper_bound_tokens(request, provider_profile)?;
                        captured_response_entries.push(json!({
                            "stage": "map",
                            "content_type": "source_text",
                            "work_unit_id": unit.work_unit_id,
                            "attempt": attempt,
                            "provider_id": response.provider_id,
                            "provider_profile_id": response.provider_profile_id.clone()
                                .unwrap_or_else(|| provider_profile.id.clone()),
                            "model": response.model,
                            "prompt_version": request.prompt_version,
                            "estimated_input_tokens": estimated_input_tokens,
                            "reported_input_tokens": response.usage.and_then(|usage| usage.input_tokens),
                            "actual_output_tokens": response.usage.and_then(|usage| usage.output_tokens),
                            "reasoning_tokens": response.usage.and_then(|usage| usage.reasoning_tokens),
                            "duration_ms": u64::try_from(request_started.elapsed().as_millis())
                                .unwrap_or(u64::MAX),
                            "finish_reason": response.finish_reason,
                            "requested_budget_tokens": request.max_output_tokens,
                            "provider": response.provider_id,
                            "model": response.model,
                            "tokenizer_version": provider_profile.digest_tokenizer_id(),
                            "usage": response.usage,
                            "response_path": path_string(&raw_response_relative),
                            "response_sha256": response_sha256,
                            "captured_before_validation": true,
                        }));
                        persist_partial_response_index(
                            vault,
                            run_directory,
                            &captured_response_entries,
                        )
                    },
                )
            };
            match execution_result {
                Ok(execution) => {
                    let parsed =
                        serde_json::to_value(&execution.artifact.fragment).map_err(|error| {
                            format!("sérialisation du fragment Map parsé : {error}")
                        })?;
                    let validated = serde_json::to_value(&execution.artifact).map_err(|error| {
                        format!("sérialisation du fragment Map validé : {error}")
                    })?;
                    complete_ai_operation(
                        &mut ai_operation_store,
                        &ai_operation.operation_id,
                        &parsed,
                        &validated,
                    )?;
                    break (execution, attempt);
                }
                Err(error) => {
                    fail_ai_operation_attempt(
                        &mut ai_operation_store,
                        &ai_operation.operation_id,
                        &error,
                    )?;
                    let finished_at = Utc::now().to_rfc3339();
                    store.record_map_failure(
                        &unit.work_unit_id,
                        &error.to_string(),
                        &finished_at,
                    ).map_err(|persistence_error| format!(
                        "échec de l'unité Map `{}` : {error} ; échec de persistance du checkpoint : {persistence_error}",
                        unit.work_unit_id
                    ))?;
                    if !is_output_budget_retry_candidate(&error) {
                        if let nemo_llm::LlmError::ModelOutcomeIssue(issue) = &error {
                            *model_outcome_issue = Some(issue.clone());
                        }
                        return Err(format!(
                            "échec de l'unité Map `{}` : {error}",
                            unit.work_unit_id
                        ));
                    }
                    ai_operation_store
                        .mark_state(&ai_operation.operation_id, AiOperationState::RetryPending)
                        .map_err(|retry_error| retry_error.to_string())?;
                    let request =
                        super::map::build_digest_map_request_with_output_budget_detail_and_instructions(
                            packet,
                            unit,
                            provider_profile,
                            output_budget,
                            detail_level,
                            user_instructions,
                        )
                        .map_err(|request_error| {
                            format!(
                                "reconstruction de la requête Map tronquée `{}` : {request_error}",
                                unit.work_unit_id
                            )
                        })?;
                    captured_response_entries.push(json!({
                        "stage": "map",
                        "content_type": "source_text",
                        "work_unit_id": unit.work_unit_id,
                        "attempt": attempt,
                        "provider": provider.id(),
                        "provider_profile_id": provider_profile.id,
                        "model": request.model,
                        "prompt_version": request.prompt_version,
                        "estimated_input_tokens": request_input_upper_bound_tokens(&request, provider_profile)?,
                        "reported_input_tokens": null,
                        "actual_output_tokens": null,
                        "reasoning_tokens": null,
                        "duration_ms": u64::try_from(request_started.elapsed().as_millis())
                            .unwrap_or(u64::MAX),
                        "finish_reason": "MAX_TOKENS",
                        "requested_budget_tokens": output_budget,
                        "tokenizer_version": provider_profile.digest_tokenizer_id(),
                        "failed_attempt": true,
                    }));
                    persist_partial_response_index(
                        vault,
                        run_directory,
                        &captured_response_entries,
                    )?;
                    let next_budget = output_budget
                        .saturating_mul(budgets.output_escalation_multiplier)
                        .min(budgets.map_output_retry_cap);
                    if next_budget <= output_budget {
                        return Err(format!(
                            "échec de l'unité Map `{}` après atteinte du plafond de sortie du profil ({} tokens) : {error}",
                            unit.work_unit_id, output_budget
                        ));
                    }
                    output_budget = next_budget;
                }
            }
        };
        store
            .record_map_success(&unit.work_unit_id, &execution, &Utc::now().to_rfc3339())
            .map_err(|error| {
                format!(
                    "validation/persistance du checkpoint Map `{}` tentative {} : {error}",
                    unit.work_unit_id, completed_attempt,
                )
            })?;
        progress(ExecutionProgress::activity(format!(
            "Map {}/{} — résultat validé",
            unit.sequence,
            plan.work_units.len()
        )));
    }

    // Reconstruit les index depuis les artefacts persistés, y compris ceux
    // produits lors d'une exécution précédente avant interruption.
    for unit in &plan.work_units {
        let attempt = store.map_attempt(&unit.work_unit_id)?;
        let (request, response) =
            store.load_map_execution_metadata(&unit.work_unit_id, packet).map_err(|error| {
                format!(
                    "rechargement/validation du checkpoint Map `{}` tentative {} : {error}",
                    unit.work_unit_id, attempt,
                )
            })?;
        let artifact_attempt = store
            .load_map_result(&unit.work_unit_id)
            .map_err(|error| {
                format!(
                    "rechargement du fragment Map `{}` tentative {} : {error}",
                    unit.work_unit_id, attempt,
                )
            })?
            .processing_metadata
            .attempt;
        let attempt_directory = pipeline_directory
            .join("map")
            .join(&unit.work_unit_id)
            .join(format!("attempt-{attempt:06}"));
        let response_bytes =
            serialize_bounded(&response, MAX_REDUCE_ARTIFACT_BYTES, "réponse Map")?;
        let response_sha256 = sha256_hex(&response_bytes);
        let response_path = attempt_directory.join("response.json");
        let usage = response.usage;
        let estimated_input_tokens = request_input_upper_bound_tokens(&request, provider_profile)?;
        usages.push(usage);
        response_entries.push(ResponseIndexEntry {
            stage: "map".to_owned(),
            work_unit_id: unit.work_unit_id.clone(),
            provider_id: response.provider_id,
            provider_profile_id: response
                .provider_profile_id
                .unwrap_or_else(|| provider_profile.id.clone()),
            model: response.model,
            prompt_version: request.prompt_version,
            usage,
            response_path: path_string(&response_path),
            response_sha256,
        });
        map_request_entries.push(json!({
            "work_unit_id": unit.work_unit_id,
            "attempt": attempt,
            "artifact_attempt": artifact_attempt,
            "max_output_tokens": request.max_output_tokens,
            "estimated_input_tokens": estimated_input_tokens,
            "budget_decision": "full_structured_request_within_safe_profile_budget",
            "attempt_metadata_matches_checkpoint": artifact_attempt == attempt,
            "request_path": path_string(&attempt_directory.join("request.json")),
            "response_path": path_string(&response_path),
            "result_path": path_string(&attempt_directory.join("result.json")),
        }));
    }

    let mut fragments = plan
        .work_units
        .iter()
        .map(|unit| store.load_map_result(&unit.work_unit_id))
        .collect::<Result<Vec<_>, _>>()?;

    let mut reduce_level_count = 0_u32;

    while fragments.len() > 1 {
        reduce_level_count = reduce_level_count
            .checked_add(1)
            .ok_or_else(|| "nombre de niveaux Reduce débordé".to_owned())?;
        // Un niveau déjà créé garde sa configuration exacte. Les niveaux futurs
        // adoptent le budget de contexte courant, ce qui permet une reprise avec
        // un budget augmenté sans invalider les checkpoints antérieurs.
        let mut level_configuration = existing_reduce_level_configuration(
            vault,
            &pipeline_directory,
            reduce_level_count,
            &reduce_configuration,
        )?;
        let level_plan_path = pipeline_directory
            .join("reduce")
            .join(format!("level-{reduce_level_count:03}"))
            .join("plan.json");
        let level_plan_absolute = vault
            .resolve_relative(&level_plan_path)
            .map_err(|error| format!("chemin du plan Reduce non sûr : {error}"))?;
        let persisted_plan_exists = match fs::symlink_metadata(&level_plan_absolute) {
            Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => true,
            Ok(_) => {
                return Err(format!(
                    "le plan Reduce historique du niveau {reduce_level_count} n'est pas un fichier régulier"
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => {
                return Err(format!(
                    "inspection du plan Reduce niveau {reduce_level_count} : {error}"
                ));
            }
        };
        let maximum_reduce_input = maximum_reduce_input_tokens(provider_profile)?;

        // Un niveau neuf peut accroître son budget cible jusqu'au besoin réel
        // des fragments, mais uniquement dans la capacité d'entrée sûre du
        // provider. Les plans déjà persistés restent strictement immuables.
        if !persisted_plan_exists {
            level_configuration.target_input_tokens = maximum_reduce_input;
            let largest_fragment = maximum_fragment_estimated_tokens(
                &fragments,
                &level_configuration.token_estimator,
            )?;
            if largest_fragment > u64::from(level_configuration.target_input_tokens) {
                if largest_fragment > u64::from(maximum_reduce_input) {
                    return Err(format!(
                        "un fragment Reduce du niveau {reduce_level_count} nécessite {largest_fragment} tokens estimés, au-delà de la capacité d'entrée sûre du profil ({maximum_reduce_input})"
                    ));
                }
                level_configuration.target_input_tokens = u32::try_from(largest_fragment)
                    .map_err(|_| "budget adaptatif Reduce non représentable".to_owned())?;
            }
        }

        let mut reduce_plan =
            build_digest_reduce_plan(&fragments, reduce_level_count, level_configuration.clone())?;
        if reduce_plan.units.is_empty() && !persisted_plan_exists {
            let smallest_pair = minimum_adjacent_pair_estimated_tokens(
                &fragments,
                &level_configuration.token_estimator,
            )?;
            if let Some(pair_tokens) = smallest_pair {
                if pair_tokens > u64::from(level_configuration.target_input_tokens)
                    && pair_tokens <= u64::from(maximum_reduce_input)
                {
                    // Certains niveaux issus de fragments très riches ont
                    // besoin d'un peu plus que le budget nominal. On utilise
                    // la plus petite paire adjacente comme cible minimale :
                    // elle garantit une fusion sans dépasser le contexte.
                    level_configuration.target_input_tokens = u32::try_from(pair_tokens)
                        .map_err(|_| "budget adaptatif Reduce non représentable".to_owned())?;
                    reduce_plan = build_digest_reduce_plan(
                        &fragments,
                        reduce_level_count,
                        level_configuration.clone(),
                    )?;
                }
            }
        }
        if !persisted_plan_exists {
            let (fitted_plan, fitted_configuration) = fit_reduce_plan_to_requests(
                &packet.session_title,
                &fragments,
                reduce_level_count,
                level_configuration.clone(),
                provider_profile,
            )?;
            reduce_plan = fitted_plan;
            level_configuration = fitted_configuration;
        }
        if reduce_plan.units.is_empty() {
            let smallest_pair = minimum_adjacent_pair_estimated_tokens(
                &fragments,
                &level_configuration.token_estimator,
            )?;
            let pair_detail = smallest_pair.map_or_else(
                || "aucune paire de fragments adjacents n'est disponible".to_owned(),
                |tokens| format!("la paire adjacente la plus petite est estimée à {tokens} tokens"),
            );
            return Err(format!(
                "le niveau Reduce {reduce_level_count} ne peut regrouper aucun fragment : budget cible {} tokens, capacité d'entrée sûre {} tokens ; {pair_detail}. Ajuster les ratios du profil actif ou ses capacités",
                level_configuration.target_input_tokens, maximum_reduce_input,
            ));
        }
        if level_configuration.target_input_tokens > maximum_reduce_input {
            return Err(format!(
                "le plan Reduce historique du niveau {reduce_level_count} demande {} tokens d'entrée, mais le profil courant ne permet que {} tokens avec sa sortie réservée ; restaure le profil source ou crée un nouveau plan Reduce versionné",
                level_configuration.target_input_tokens, maximum_reduce_input,
            ));
        }
        let reduce_output_retry_cap =
            budgets.reduce_output_retry_cap.min(budgets.max_supported_output_tokens);
        let reduce_initial_output_budget =
            budgets.reduce_output_tokens.min(reduce_output_retry_cap);
        let mut level_store = DigestReduceLevelStore::open_or_create(
            vault,
            &pipeline_directory,
            reduce_plan.clone(),
            &Utc::now().to_rfc3339(),
        )
        .map_err(|error| {
            format!("ouverture des checkpoints Reduce du niveau {} : {error}", reduce_level_count,)
        })?;
        let level_directory = level_store.level_directory().to_path_buf();
        let plan_relative = level_directory.join("plan.json");
        let plan_bytes = serialize_bounded(&reduce_plan, MAX_PIPELINE_INDEX_BYTES, "plan Reduce")?;
        let plan_sha256 = sha256_hex(&plan_bytes);
        let fragments_by_id = fragments
            .iter()
            .map(|artifact| (artifact.fragment.fragment_id.clone(), artifact.clone()))
            .collect::<HashMap<_, _>>();
        let mut replacements = HashMap::<String, DigestFragmentArtifact>::new();
        progress(ExecutionProgress::activity(format!(
            "Reduce niveau {reduce_level_count} — {} groupe(s)",
            reduce_plan.units.len()
        )));

        for passthrough_id in &reduce_plan.passthrough_fragment_ids {
            let artifact = fragments_by_id.get(passthrough_id).ok_or_else(|| {
                format!("fragment passthrough absent du niveau Reduce : `{passthrough_id}`")
            })?;
            replacements.insert(passthrough_id.clone(), artifact.clone());
        }

        for unit in &reduce_plan.units {
            progress(ExecutionProgress::activity(format!(
                "Reduce niveau {reduce_level_count}, groupe {}/{}",
                unit.sequence,
                reduce_plan.units.len()
            )));
            let children = unit
                .children
                .iter()
                .map(|child| {
                    fragments_by_id.get(&child.fragment_id).cloned().ok_or_else(|| {
                        format!("fragment enfant absent du niveau Reduce : `{}`", child.fragment_id)
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;

            if !level_store.unit_succeeded(&unit.work_unit_id)? {
                if unit.estimated_input_tokens > u64::from(maximum_reduce_input) {
                    return Err(format!(
                        "l'unité Reduce `{}` du niveau {} nécessite environ {} tokens d'entrée, mais la capacité sûre du profil n'en laisse que {} avec la sortie réservée",
                        unit.work_unit_id,
                        reduce_level_count,
                        unit.estimated_input_tokens,
                        maximum_reduce_input,
                    ));
                }
                let mut output_budget = reduce_initial_output_budget;
                let mut ai_operation_store = AiOperationStore::open(vault);
                let ai_operation = ai_operation_store
                    .create(
                        format!("digest_reduce:{}:{}", reduce_level_count, unit.work_unit_id),
                        Some(run_id),
                        Some(provider.id()),
                        Some(&provider_profile.model),
                    )
                    .map_err(|error| format!("création de l'opération IA Reduce : {error}"))?;
                let (execution, completed_attempt) = loop {
                    progress(ExecutionProgress::activity(format!(
                        "Reduce niveau {reduce_level_count}, groupe {} — appel fournisseur à {output_budget} tokens de sortie",
                        unit.sequence
                    )));
                    let recorded_at = Utc::now().to_rfc3339();
                    let request_started = std::time::Instant::now();
                    let attempt = level_store
                        .begin_attempt(&unit.work_unit_id, &recorded_at)
                        .map_err(|error| {
                            format!(
                                "initialisation de l'unité Reduce `{}` niveau {} : {error}",
                                unit.work_unit_id, reduce_level_count,
                            )
                        })?;
                    let attempt_directory = level_directory
                        .join(&unit.work_unit_id)
                        .join(format!("attempt-{attempt:06}"));
                    begin_ai_operation_attempt(
                        &mut ai_operation_store,
                        &ai_operation.operation_id,
                        provider.id(),
                        &provider_profile.model,
                    )?;
                    let execution_result = {
                        let ai_operation_store_cell =
                            std::cell::RefCell::new(&mut ai_operation_store);
                        execute_digest_reduce_unit_with_output_budget_and_capture(
                            &packet.session_title,
                            unit,
                            &children,
                            provider_profile,
                            provider,
                            DigestReduceExecutionOptions {
                                attempt,
                                recorded_at: &recorded_at,
                                max_output_tokens: output_budget,
                                detail_level,
                                user_instructions,
                            },
                            (
                                |request| {
                                    let mut operation_store = ai_operation_store_cell.borrow_mut();
                                    operation_store
                                        .persist_intermediate_json(
                                            &ai_operation.operation_id,
                                            "request",
                                            request,
                                        )
                                        .map(|_| ())
                                        .map_err(|error| format!("persistance de la requête Reduce dans l'opération IA : {error}"))
                                },
                                |request, response| {
                                    let raw_response_relative =
                                        attempt_directory.join("raw-response.json");
                                    let response_bytes = serialize_bounded(
                                        response,
                                        MAX_REDUCE_ARTIFACT_BYTES,
                                        "réponse brute Reduce",
                                    )?;
                                    let response_sha256 = sha256_hex(&response_bytes);
                                    vault
                                        .write_atomic(&raw_response_relative, &response_bytes)
                                        .map_err(|error| {
                                            format!(
                                                "persistance de la réponse brute Reduce : {error}"
                                            )
                                        })?;
                                    let mut operation_store = ai_operation_store_cell.borrow_mut();
                                    capture_ai_operation_response(
                                        &mut operation_store,
                                        &ai_operation.operation_id,
                                        response,
                                        provider.id(),
                                        &provider_profile.model,
                                    )?;
                                    let estimated_input_tokens = request_input_upper_bound_tokens(
                                        request,
                                        provider_profile,
                                    )?;
                                    captured_response_entries.push(json!({
                                        "stage": "reduce",
                                        "content_type": "serialized_fragments",
                                        "level": reduce_level_count,
                                        "work_unit_id": unit.work_unit_id,
                                        "attempt": attempt,
                                        "provider_id": response.provider_id,
                                        "provider_profile_id": response.provider_profile_id.clone()
                                            .unwrap_or_else(|| provider_profile.id.clone()),
                                        "model": response.model,
                                        "prompt_version": request.prompt_version,
                                        "estimated_input_tokens": estimated_input_tokens,
                                        "reported_input_tokens": response.usage.and_then(|usage| usage.input_tokens),
                                        "actual_output_tokens": response.usage.and_then(|usage| usage.output_tokens),
                                        "reasoning_tokens": response.usage.and_then(|usage| usage.reasoning_tokens),
                                        "duration_ms": u64::try_from(request_started.elapsed().as_millis())
                                            .unwrap_or(u64::MAX),
                                        "finish_reason": response.finish_reason,
                                        "requested_budget_tokens": request.max_output_tokens,
                                        "provider": response.provider_id,
                                        "model": response.model,
                                        "tokenizer_version": provider_profile.digest_tokenizer_id(),
                                        "usage": response.usage,
                                        "response_path": path_string(&raw_response_relative),
                                        "response_sha256": response_sha256,
                                        "captured_before_validation": true,
                                    }));
                                    persist_partial_response_index(
                                        vault,
                                        run_directory,
                                        &captured_response_entries,
                                    )
                                },
                            ),
                        )
                    };
                    match execution_result {
                        Ok(execution) => {
                            let parsed = serde_json::to_value(&execution.artifact.fragment)
                                .map_err(|error| {
                                    format!("sérialisation du fragment Reduce parsé : {error}")
                                })?;
                            let validated =
                                serde_json::to_value(&execution.artifact).map_err(|error| {
                                    format!("sérialisation du fragment Reduce validé : {error}")
                                })?;
                            complete_ai_operation(
                                &mut ai_operation_store,
                                &ai_operation.operation_id,
                                &parsed,
                                &validated,
                            )?;
                            break (execution, attempt);
                        }
                        Err(error) => {
                            fail_ai_operation_attempt(
                                &mut ai_operation_store,
                                &ai_operation.operation_id,
                                &error,
                            )?;
                            let finished_at = Utc::now().to_rfc3339();
                            level_store.record_failure(
                                &unit.work_unit_id,
                                &error.to_string(),
                                &finished_at,
                            ).map_err(|persistence_error| format!(
                                "échec de l'unité Reduce `{}` au niveau {} : {error} ; échec de persistance du checkpoint : {persistence_error}",
                                unit.work_unit_id, reduce_level_count
                            ))?;
                            if !is_output_budget_retry_candidate(&error) {
                                if let nemo_llm::LlmError::ModelOutcomeIssue(issue) = &error {
                                    *model_outcome_issue = Some(issue.clone());
                                }
                                return Err(format!(
                                    "échec de l'unité Reduce `{}` au niveau {} : {error}",
                                    unit.work_unit_id, reduce_level_count
                                ));
                            }
                            ai_operation_store
                                .mark_state(
                                    &ai_operation.operation_id,
                                    AiOperationState::RetryPending,
                                )
                                .map_err(|retry_error| retry_error.to_string())?;
                            let request = super::reduce::build_digest_reduce_request_with_output_budget_detail_and_instructions(
                                &packet.session_title,
                                unit,
                                &children,
                                provider_profile,
                                output_budget,
                                detail_level,
                                user_instructions,
                            )
                            .map_err(|request_error| {
                                format!(
                                    "reconstruction de la requête Reduce tronquée `{}` : {request_error}",
                                    unit.work_unit_id
                                )
                            })?;
                            captured_response_entries.push(json!({
                                "stage": "reduce",
                                "content_type": "serialized_fragments",
                                "level": reduce_level_count,
                                "work_unit_id": unit.work_unit_id,
                                "attempt": attempt,
                                "provider": provider.id(),
                                "provider_profile_id": provider_profile.id,
                                "model": request.model,
                                "prompt_version": request.prompt_version,
                                "estimated_input_tokens": request_input_upper_bound_tokens(&request, provider_profile)?,
                                "reported_input_tokens": null,
                                "actual_output_tokens": null,
                                "reasoning_tokens": null,
                                "duration_ms": u64::try_from(request_started.elapsed().as_millis())
                                    .unwrap_or(u64::MAX),
                                "finish_reason": "MAX_TOKENS",
                                "requested_budget_tokens": output_budget,
                                "tokenizer_version": provider_profile.digest_tokenizer_id(),
                                "failed_attempt": true,
                            }));
                            persist_partial_response_index(
                                vault,
                                run_directory,
                                &captured_response_entries,
                            )?;
                            let next_budget = output_budget
                                .saturating_mul(budgets.output_escalation_multiplier)
                                .min(reduce_output_retry_cap);
                            if next_budget <= output_budget {
                                return Err(format!(
                                    "échec de l'unité Reduce `{}` au niveau {} après atteinte du plafond de sortie du profil ({} tokens) : {error}. Réduire la taille du groupe en ajustant les ratios du profil et créer un nouveau plan Reduce versionné.",
                                    unit.work_unit_id, reduce_level_count, output_budget
                                ));
                            }
                            output_budget = next_budget;
                        }
                    }
                };
                level_store
                    .record_success(
                        &unit.work_unit_id,
                        &execution,
                        &Utc::now().to_rfc3339(),
                    )
                    .map_err(|error| format!(
                        "validation/persistance du checkpoint Reduce `{}` niveau {} tentative {} : {error}",
                        unit.work_unit_id,
                        reduce_level_count,
                        completed_attempt,
                    ))?;
                progress(ExecutionProgress::activity(format!(
                    "Reduce niveau {reduce_level_count}, groupe {} — résultat validé",
                    unit.sequence
                )));
            }

            // Recharge la sortie validée depuis le disque, même après un appel
            // effectué dans cette passe : le chemin normal et le chemin de reprise
            // suivent ainsi exactement les mêmes contrôles d'intégrité.
            let attempt = level_store.attempt(&unit.work_unit_id)?;
            let (request, response) = level_store
                .load_execution_metadata(&unit.work_unit_id)
                .map_err(|error| format!(
                    "rechargement/validation du checkpoint Reduce `{}` niveau {} tentative {} : {error}",
                    unit.work_unit_id,
                    reduce_level_count,
                    attempt,
                ))?;
            let artifact = level_store.load_result(&unit.work_unit_id).map_err(|error| {
                format!(
                    "rechargement du fragment Reduce `{}` niveau {} tentative {} : {error}",
                    unit.work_unit_id, reduce_level_count, attempt,
                )
            })?;
            let attempt_directory =
                level_directory.join(&unit.work_unit_id).join(format!("attempt-{attempt:06}"));
            let response_bytes =
                serialize_bounded(&response, MAX_REDUCE_ARTIFACT_BYTES, "réponse Reduce")?;
            let response_sha256 = sha256_hex(&response_bytes);
            let response_path = attempt_directory.join("response.json");
            let usage = response.usage;
            let estimated_input_tokens =
                request_input_upper_bound_tokens(&request, provider_profile)?;
            response_entries.push(ResponseIndexEntry {
                stage: "reduce".to_owned(),
                work_unit_id: unit.work_unit_id.clone(),
                provider_id: response.provider_id,
                provider_profile_id: response
                    .provider_profile_id
                    .unwrap_or_else(|| provider_profile.id.clone()),
                model: response.model,
                prompt_version: request.prompt_version,
                usage,
                response_path: path_string(&response_path),
                response_sha256,
            });
            usages.push(usage);
            reduce_request_entries.push(json!({
                "level": reduce_level_count,
                "work_unit_id": unit.work_unit_id,
                "attempt": attempt,
                "input_budget_tokens": budgets.reduce_input_tokens,
                "reduce_plan_budget_tokens": level_configuration.target_input_tokens,
                "estimated_input_tokens": estimated_input_tokens,
                "predicted_output_tokens": unit
                    .estimated_input_tokens
                    .saturating_mul(u64::from(
                        provider_profile
                            .model_contract
                            .output_estimation
                            .expected_output_percent_of_input,
                    ))
                    .saturating_mul(
                        100_u64.saturating_add(u64::from(
                            provider_profile.model_contract.max_estimation_error_percent,
                        )),
                    )
                    / 10_000,
                "grouping_reason": "largest_adjacent_group_within_safe_request_and_output_estimate",
                "max_output_tokens": request.max_output_tokens,
                "max_output_capacity_tokens": budgets.max_supported_output_tokens,
                "request_path": path_string(&attempt_directory.join("request.json")),
                "response_path": path_string(&response_path),
                "result_path": path_string(&attempt_directory.join("result.json")),
            }));

            for child in &unit.children {
                if replacements.insert(child.fragment_id.clone(), artifact.clone()).is_some() {
                    return Err(format!(
                        "fragment enfant affecté à plusieurs unités Reduce : `{}`",
                        child.fragment_id
                    ));
                }
            }
        }

        let mut next_fragments = Vec::new();
        let mut emitted_outputs = HashSet::new();
        for previous in &fragments {
            let child_id = &previous.fragment.fragment_id;
            let replacement = replacements.get(child_id).ok_or_else(|| {
                format!("le niveau Reduce n'a pas conservé le fragment `{child_id}`")
            })?;
            if emitted_outputs.insert(replacement.fragment.fragment_id.as_str()) {
                next_fragments.push(replacement.clone());
            }
        }
        if next_fragments.len() >= fragments.len() {
            return Err(format!(
                "le niveau Reduce {} n'a pas diminué le nombre de fragments",
                reduce_level_count
            ));
        }
        reduce_level_summaries.push(json!({
            "level": reduce_level_count,
            "plan_path": path_string(&plan_relative),
            "plan_sha256": plan_sha256,
            "manifest_path": path_string(&level_directory.join("manifest.json")),
            "status": level_store.manifest().status,
            "input_fragment_count": fragments.len(),
            "output_fragment_count": next_fragments.len(),
            "reduce_unit_count": reduce_plan.units.len(),
            "passthrough_fragment_ids": reduce_plan.passthrough_fragment_ids,
        }));
        fragments = next_fragments;
    }

    let draft = finalize_digest_fragments(packet, &fragments, evidence_sources)?;
    let request_index = json!({
        "schema_version": 1,
        "artifact_kind": "digest_map_reduce_request_index",
        "orchestrator_version": DIGEST_MAP_REDUCE_ORCHESTRATOR_VERSION,
        "packet_id": plan.packet_id,
        "packet_sha256": plan.packet_sha256,
        "generation_plan_path": path_string(&pipeline_directory.join("plan.json")),
        "generation_plan_sha256": sha256_hex(&serialize_bounded(&plan, MAX_PIPELINE_INDEX_BYTES, "plan")?),
        "provider_profile_id": provider_profile.id,
        "max_context_tokens": provider_profile.max_context_tokens,
        "max_supported_output_tokens": budgets.max_supported_output_tokens,
        "digest_budget_ratios": provider_profile.digest_budget_ratios,
        "budgets": {
            "single_shot_input_tokens": budgets.single_shot_input_tokens,
            "single_shot_output_tokens": budgets.single_shot_output_tokens,
            "single_shot_output_retry_cap": budgets.single_shot_output_retry_cap,
            "map_input_tokens": budgets.map_input_tokens,
            "map_overlap_tokens": budgets.map_overlap_tokens,
            "map_output_tokens": budgets.map_output_tokens,
            "map_output_retry_cap": budgets.map_output_retry_cap,
            "reduce_input_tokens": budgets.reduce_input_tokens,
            "reduce_output_tokens": budgets.reduce_output_tokens,
            "reduce_output_retry_cap": budgets.reduce_output_retry_cap,
            "reduce_max_children": budgets.reduce_max_children,
            "output_escalation_multiplier": budgets.output_escalation_multiplier,
        },
        "map_units": map_request_entries,
        "reduce_units": reduce_request_entries,
    });
    let response_index = json!({
        "schema_version": 1,
        "artifact_kind": "digest_map_reduce_response_index",
        "orchestrator_version": DIGEST_MAP_REDUCE_ORCHESTRATOR_VERSION,
        "responses": response_entries,
        "attempts": captured_response_entries,
        "reduce_levels": reduce_level_summaries,
    });
    let _request_index_bytes =
        serialize_bounded(&request_index, MAX_PIPELINE_INDEX_BYTES, "index des requêtes")?;
    let _response_index_bytes =
        serialize_bounded(&response_index, MAX_PIPELINE_INDEX_BYTES, "index des réponses")?;

    let provider_profiles_used = response_entries
        .iter()
        .map(|entry| entry.provider_profile_id.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    Ok(DigestMapReduceOutput {
        draft,
        request_index,
        response_index,
        token_usage: sum_token_usage(&usages),
        map_unit_count: plan.work_units.len(),
        reduce_level_count,
        provider_profiles_used,
    })
}

fn maximum_reduce_input_tokens(provider_profile: &ProviderProfile) -> Result<u32, String> {
    BudgetEngine::usable(provider_profile).map(|budgets| budgets.safe_input_tokens)
}

fn persist_partial_response_index(
    vault: &Vault,
    run_directory: &Path,
    responses: &[Value],
) -> Result<(), String> {
    let latest_response = responses
        .last()
        .ok_or_else(|| "aucune réponse capturée pour l'index partiel".to_owned())?;
    let index = json!({
        "schema_version": 1,
        "artifact_kind": "digest_map_reduce_response_index",
        "orchestrator_version": DIGEST_MAP_REDUCE_ORCHESTRATOR_VERSION,
        // Les réponses brutes restent dans leurs dossiers de tentative ; seul
        // l'index de métadonnées est recopié afin de préserver l'usage de chaque appel.
        "responses": [latest_response],
        "captured_response_count": responses.len(),
        "attempts": responses,
        "response_artifacts_root": path_string(&run_directory.join("pipeline")),
        "reduce_levels": [],
        "partial": true,
    });
    let bytes = serialize_bounded(&index, MAX_PIPELINE_INDEX_BYTES, "index partiel des réponses")?;
    vault
        .write_atomic(run_directory.join("raw-response.json"), &bytes)
        .map_err(|error| format!("persistance de l'index partiel des réponses : {error}"))?;
    Ok(())
}

pub(crate) fn is_digest_output_truncation(error: &impl std::fmt::Display) -> bool {
    let message = error.to_string().to_ascii_lowercase();
    message.contains("max_tokens")
        || message.contains("max tokens")
        || message.contains("truncated")
        || message.contains("tronquée")
        || message.contains("json de fragment reduce incomplet")
        || message.contains("eof while parsing")
}

pub(crate) fn is_output_budget_retry_candidate(error: &nemo_llm::LlmError) -> bool {
    !error.is_model_outcome_issue() && is_digest_output_truncation(error)
}

fn is_recoverable_map_evidence_error(error: &str) -> bool {
    [
        "n'est pas une citation exacte des segments transmis",
        "n'est pas une citation exacte des plages transmises",
        "exige un extrait exact non vide",
        "doit fournir un extrait exact ou un localisateur",
    ]
    .iter()
    .any(|marker| error.contains(marker))
}

fn serialize_bounded<T: Serialize>(
    value: &T,
    maximum_bytes: usize,
    label: &str,
) -> Result<Vec<u8>, String> {
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| format!("sérialisation {label} impossible : {error}"))?;
    if bytes.len() > maximum_bytes {
        return Err(format!("{label} dépasse la limite de {maximum_bytes} octets"));
    }
    Ok(bytes)
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn sum_token_usage(usages: &[Option<TokenUsage>]) -> Option<TokenUsage> {
    if usages.is_empty() {
        return None;
    }
    let sum_field = |select: fn(TokenUsage) -> Option<u64>| {
        let mut total = 0_u64;
        for usage in usages {
            let value = select((*usage)?);
            total = total.checked_add(value?)?;
        }
        Some(total)
    };
    Some(TokenUsage {
        input_tokens: sum_field(|usage| usage.input_tokens),
        output_tokens: sum_field(|usage| usage.output_tokens),
        total_tokens: sum_field(|usage| usage.total_tokens),
        reasoning_tokens: sum_field(|usage| usage.reasoning_tokens),
    })
}

fn request_input_upper_bound_tokens(
    request: &StructuredRequest,
    profile: &ProviderProfile,
) -> Result<u64, String> {
    Ok(account_structured_request(request, profile)?.upper_bound_total_tokens)
}

fn fit_reduce_plan_to_requests(
    session_title: &str,
    fragments: &[DigestFragmentArtifact],
    level: u32,
    configuration: DigestReduceConfiguration,
    profile: &ProviderProfile,
) -> Result<(super::DigestReducePlan, DigestReduceConfiguration), String> {
    let largest_fragment =
        maximum_fragment_estimated_tokens(fragments, &configuration.token_estimator)?;
    let mut low = u32::try_from(largest_fragment)
        .map_err(|_| "taille minimale du fragment Reduce non représentable".to_owned())?
        .max(1);
    let mut high = configuration.target_input_tokens;
    let mut best = None;
    let mut tokenizer = LocalTokenizer::new();
    while low <= high {
        let target = low + (high - low) / 2;
        let mut candidate_configuration = configuration.clone();
        candidate_configuration.target_input_tokens = target;
        let candidate =
            build_digest_reduce_plan(fragments, level, candidate_configuration.clone())?;
        let mut fits = !candidate.units.is_empty();
        if fits {
            for unit in &candidate.units {
                let children = unit
                    .children
                    .iter()
                    .map(|child| {
                        fragments
                            .iter()
                            .find(|artifact| artifact.fragment.fragment_id == child.fragment_id)
                            .cloned()
                            .ok_or_else(|| {
                                format!(
                                    "fragment enfant absent du plan Reduce : `{}`",
                                    child.fragment_id
                                )
                            })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let request = build_digest_reduce_request(session_title, unit, &children, profile)
                    .map_err(|error| {
                        format!(
                            "construction de la requête Reduce `{}` : {error}",
                            unit.work_unit_id
                        )
                    })?;
                let (safe, _, _) = BudgetEngine::safe_structured_request_with_tokenizer(
                    profile,
                    &request,
                    &mut tokenizer,
                )?;
                let expected_output_percent = u64::from(
                    profile.model_contract.output_estimation.expected_output_percent_of_input,
                );
                let output_uncertainty =
                    u64::from(profile.model_contract.max_estimation_error_percent);
                let predicted_output = unit
                    .estimated_input_tokens
                    .saturating_mul(expected_output_percent)
                    .saturating_mul(100_u64.saturating_add(output_uncertainty))
                    / 10_000;
                if !safe || predicted_output > u64::from(request.max_output_tokens) {
                    fits = false;
                    break;
                }
            }
        }
        if fits {
            best = Some((candidate, candidate_configuration));
            if target == u32::MAX {
                break;
            }
            low = target + 1;
        } else if target == 0 {
            break;
        } else {
            high = target - 1;
        }
    }
    best.ok_or_else(|| {
        format!(
            "aucun groupe Reduce du niveau {level} ne tient dans les budgets sûrs après comptabilisation des prompts complets; il faut réduire la taille des unités Map ou la sortie estimée du profil"
        )
    })
}

/// Retourne la configuration du niveau si son plan existe ; sinon le niveau
/// utilisera la configuration adaptée au contexte courant.
fn existing_reduce_level_configuration(
    vault: &Vault,
    pipeline_directory: &Path,
    level: u32,
    fallback: &DigestReduceConfiguration,
) -> Result<DigestReduceConfiguration, String> {
    let plan_path =
        pipeline_directory.join("reduce").join(format!("level-{level:03}")).join("plan.json");
    let absolute = vault
        .resolve_relative(&plan_path)
        .map_err(|error| format!("chemin du plan Reduce non sûr : {error}"))?;
    match fs::symlink_metadata(&absolute) {
        Ok(_) => Ok(DigestReduceLevelStore::read_existing_plan(vault, pipeline_directory, level)?
            .configuration),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(fallback.clone()),
        Err(error) => Err(format!("inspection du plan Reduce niveau {level} : {error}")),
    }
}

/// Estimation du plus gros fragment d'un niveau Reduce. Elle permet
/// d'adapter un niveau neuf si un fragment individuel a grandi après plusieurs
/// consolidations, sans toucher à un plan déjà persisté.
fn maximum_fragment_estimated_tokens(
    fragments: &[DigestFragmentArtifact],
    token_estimator: &str,
) -> Result<u64, String> {
    let mut maximum = 0_u64;
    for artifact in fragments {
        let serialized = serde_json::to_vec(artifact)
            .map_err(|error| format!("estimation d'un fragment Reduce impossible : {error}"))?;
        let estimated =
            super::planner::estimate_tokens_for_bytes(serialized.len(), token_estimator)?.max(1);
        maximum = maximum.max(estimated);
    }
    Ok(maximum)
}

/// Estimation de la plus petite paire adjacente, utile quand aucun groupe ne
/// peut être construit avec le budget courant.
fn minimum_adjacent_pair_estimated_tokens(
    fragments: &[DigestFragmentArtifact],
    token_estimator: &str,
) -> Result<Option<u64>, String> {
    let mut minimum = None;
    for pair in fragments.windows(2) {
        let mut pair_tokens = 0_u64;
        for artifact in pair {
            let serialized = serde_json::to_vec(artifact)
                .map_err(|error| format!("estimation d'un fragment Reduce impossible : {error}"))?;
            let estimated =
                super::planner::estimate_tokens_for_bytes(serialized.len(), token_estimator)?
                    .max(1);
            pair_tokens = pair_tokens
                .checked_add(estimated)
                .ok_or_else(|| "estimation d'une paire Reduce débordée".to_owned())?;
        }
        minimum = Some(minimum.map_or(pair_tokens, |current: u64| current.min(pair_tokens)));
    }
    Ok(minimum)
}

/// Valide les checkpoints Reduce existants d'un pipeline sans créer ni modifier
/// aucun artefact. Chaque plan persisté est recalculé avec sa propre
/// configuration immuable, ce qui autorise un budget différent sur les niveaux futurs.
pub fn validate_existing_digest_reduce_checkpoints(
    vault: &Vault,
    pipeline: &DigestPipelineStore,
) -> Result<(), String> {
    let pipeline_directory = pipeline.pipeline_directory();
    let reduce_directory = pipeline_directory.join("reduce");
    let reduce_absolute = vault
        .resolve_relative(&reduce_directory)
        .map_err(|error| format!("chemin Reduce non sûr : {error}"))?;
    let reduce_metadata = match fs::symlink_metadata(&reduce_absolute) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("inspection du dossier Reduce : {error}")),
    };
    if !reduce_metadata.is_dir() || reduce_metadata.file_type().is_symlink() {
        return Err("le dossier Reduce n'est pas un répertoire sûr".to_owned());
    }

    let mut persisted_levels = BTreeSet::new();
    for entry in fs::read_dir(&reduce_absolute)
        .map_err(|error| format!("lecture des niveaux Reduce : {error}"))?
    {
        let entry = entry.map_err(|error| format!("lecture d'un niveau Reduce : {error}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(level_text) = name.strip_prefix("level-") else {
            return Err(format!("entrée inattendue dans le dossier Reduce : `{name}`"));
        };
        let level = level_text
            .parse::<u32>()
            .map_err(|_| format!("nom de niveau Reduce invalide : `{name}`"))?;
        let metadata = fs::symlink_metadata(entry.path())
            .map_err(|error| format!("inspection du niveau Reduce `{name}` : {error}"))?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(format!("le niveau Reduce `{name}` n'est pas un dossier sûr"));
        }
        if level == 0 || name != format!("level-{level:03}") || !persisted_levels.insert(level) {
            return Err(format!("identifiant de niveau Reduce invalide ou dupliqué : `{name}`"));
        }
    }
    if persisted_levels.is_empty() {
        return Ok(());
    }

    let map_units = &pipeline.plan().work_units;
    for unit in map_units {
        if !pipeline.map_unit_succeeded(&unit.work_unit_id)? {
            return Err("des checkpoints Reduce existent alors que toutes les unités Map ne sont pas validées".to_owned());
        }
    }
    if !persisted_levels.contains(&1) {
        return Err("des niveaux Reduce existent sans le niveau 001".to_owned());
    }

    let mut fragments = map_units
        .iter()
        .map(|unit| pipeline.load_map_result(&unit.work_unit_id))
        .collect::<Result<Vec<_>, _>>()?;
    let mut expected_level = 1_u32;

    while fragments.len() > 1 {
        if !persisted_levels.contains(&expected_level) {
            if persisted_levels.iter().any(|level| *level > expected_level) {
                return Err(format!(
                    "checkpoint Reduce orphelin : niveau {} présent après le niveau {expected_level} manquant",
                    persisted_levels
                        .iter()
                        .find(|level| **level > expected_level)
                        .copied()
                        .unwrap_or(expected_level + 1)
                ));
            }
            return Ok(());
        }
        let persisted_plan =
            DigestReduceLevelStore::read_existing_plan(vault, pipeline_directory, expected_level)?;
        let expected_plan = build_digest_reduce_plan(
            &fragments,
            expected_level,
            persisted_plan.configuration.clone(),
        )
        .map_err(|error| {
            format!("reconstruction du plan Reduce niveau {expected_level} : {error}")
        })?;
        if expected_plan != persisted_plan {
            return Err(format!(
                "le plan Reduce persistant du niveau {expected_level} ne correspond pas aux fragments précédents et à sa configuration"
            ));
        }
        if expected_plan.units.is_empty() {
            return Err(format!(
                "le checkpoint Reduce niveau {expected_level} existe alors que le plan recalculé ne contient aucune unité"
            ));
        }
        let level_store =
            DigestReduceLevelStore::open_existing(vault, pipeline_directory, expected_plan.clone())
                .map_err(|error| {
                    format!("validation des checkpoints Reduce niveau {expected_level} : {error}")
                })?;

        let mut replacements = HashMap::new();
        let mut level_complete = true;
        for unit in &expected_plan.units {
            if !level_store.unit_succeeded(&unit.work_unit_id)? {
                level_complete = false;
                continue;
            }
            let artifact = level_store.load_result(&unit.work_unit_id).map_err(|error| {
                format!("niveau {expected_level}, unité `{}` : {error}", unit.work_unit_id)
            })?;
            for child in &unit.children {
                if replacements.insert(child.fragment_id.clone(), artifact.clone()).is_some() {
                    return Err(format!(
                        "niveau {expected_level} : fragment enfant dupliqué `{}`",
                        child.fragment_id
                    ));
                }
            }
        }
        if !level_complete {
            if persisted_levels.iter().any(|level| *level > expected_level) {
                return Err(format!(
                    "niveau Reduce {} incomplet mais des checkpoints de niveau supérieur existent",
                    expected_level
                ));
            }
            return Ok(());
        }

        let passthrough =
            expected_plan.passthrough_fragment_ids.iter().cloned().collect::<HashSet<String>>();
        let mut next_fragments = Vec::new();
        let mut emitted = HashSet::new();
        for previous in &fragments {
            let fragment_id = &previous.fragment.fragment_id;
            let replacement = if passthrough.contains(fragment_id) {
                previous
            } else {
                replacements.get(fragment_id).ok_or_else(|| {
                    format!(
                        "niveau Reduce {expected_level} : fragment `{fragment_id}` non conservé"
                    )
                })?
            };
            if emitted.insert(replacement.fragment.fragment_id.as_str()) {
                next_fragments.push(replacement.clone());
            }
        }
        if next_fragments.len() >= fragments.len() {
            return Err(format!(
                "niveau Reduce {expected_level} : le nombre de fragments n'a pas diminué"
            ));
        }
        fragments = next_fragments;
        expected_level = expected_level
            .checked_add(1)
            .ok_or_else(|| "numéro de niveau Reduce débordé".to_owned())?;
    }

    if fragments.len() > 1 {
        return Err("la validation Reduce n'a pas atteint un fragment final".to_owned());
    }
    if persisted_levels.iter().any(|level| *level >= expected_level) {
        return Err(format!(
            "checkpoint Reduce superflu : niveau {} présent après la consolidation finale",
            persisted_levels
                .iter()
                .find(|level| **level >= expected_level)
                .copied()
                .unwrap_or(expected_level)
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        DigestGenerationMode, is_digest_output_truncation, is_output_budget_retry_candidate,
        is_recoverable_map_evidence_error, persist_partial_response_index,
        select_digest_generation_mode,
    };
    use nemo_llm::{LlmError, ModelOutcomeIssue, ModelOutcomeIssueKind};
    use nemo_vault::Vault;
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn generation_mode_uses_provider_derived_one_shot_budget() {
        assert_eq!(
            select_digest_generation_mode(4096, 1024, 4096, 2048),
            DigestGenerationMode::SingleShot,
        );
        assert_eq!(
            select_digest_generation_mode(4097, 1024, 4096, 2048),
            DigestGenerationMode::MapReduce,
        );
        assert_eq!(
            select_digest_generation_mode(4096, 2049, 4096, 2048),
            DigestGenerationMode::MapReduce,
        );
    }

    #[test]
    fn only_unverifiable_map_evidence_checkpoints_are_automatically_regenerated() {
        assert!(is_recoverable_map_evidence_error(
            "preuves du fragment Map invalides : l'extrait de preuve de `item-01` n'est pas une citation exacte des segments transmis"
        ));
        assert!(is_recoverable_map_evidence_error(
            "preuves du fragment Map invalides : la preuve texte exige un extrait exact non vide"
        ));
        assert!(!is_recoverable_map_evidence_error("empreinte de requête ou réponse Map invalide"));
        assert!(!is_recoverable_map_evidence_error("métadonnées du fournisseur incohérentes"));
    }

    #[test]
    fn max_tokens_errors_are_recognized_for_dynamic_reduce_escalation() {
        assert!(is_digest_output_truncation(
            &"réponse tronquée par le fournisseur (finish reason MAX_TOKENS)".to_owned()
        ));
        assert!(is_digest_output_truncation(&"JSON de fragment Reduce incomplet".to_owned()));
        assert!(!is_digest_output_truncation(&"quota dépassé".to_owned()));
    }

    #[test]
    fn model_blocking_issues_never_qualify_for_output_budget_retry() {
        let error = LlmError::ModelOutcomeIssue(ModelOutcomeIssue {
            kind: ModelOutcomeIssueKind::UnusableOrIncompleteInput,
            summary: "La sortie est tronquée et le JSON de fragment Reduce incomplet.".to_owned(),
            affected_input_refs: vec!["chunk-1".to_owned()],
            suggested_actions: vec!["Vérifier la source puis réessayer.".to_owned()],
        });
        assert!(is_digest_output_truncation(&error));
        assert!(!is_output_budget_retry_candidate(&error));
    }

    #[test]
    fn partial_response_index_preserves_all_usage_attempt_metadata()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let run_directory = Path::new(".nemo/digests/runs/test");
        vault.ensure_directory(run_directory)?;
        let attempts = vec![
            json!({
                "stage": "reduce",
                "content_type": "serialized_fragments",
                "estimated_input_tokens": 120,
                "reported_input_tokens": 100,
                "actual_output_tokens": 64,
                "reasoning_tokens": null,
                "duration_ms": 25,
                "finish_reason": "MAX_TOKENS",
                "requested_budget_tokens": 64,
                "provider": "openai-compatible",
                "model": "test-model",
                "tokenizer_version": "test-tokenizer-v1",
            }),
            json!({
                "stage": "reduce",
                "content_type": "serialized_fragments",
                "estimated_input_tokens": 120,
                "reported_input_tokens": null,
                "actual_output_tokens": null,
                "reasoning_tokens": null,
                "duration_ms": 30,
                "finish_reason": "MAX_TOKENS",
                "requested_budget_tokens": 128,
                "provider": "openai-compatible",
                "model": "test-model",
                "tokenizer_version": "test-tokenizer-v1",
                "failed_attempt": true,
            }),
        ];

        persist_partial_response_index(&vault, run_directory, &attempts)?;

        let index_path = vault.resolve_relative(run_directory.join("raw-response.json"))?;
        let index: serde_json::Value = serde_json::from_slice(&std::fs::read(index_path)?)?;
        assert_eq!(index["attempts"].as_array().map(Vec::len), Some(2));
        assert_eq!(index["captured_response_count"].as_u64(), Some(2));
        assert_eq!(index["responses"].as_array().map(Vec::len), Some(1));
        assert!(index["attempts"][0].get("user_prompt").is_none());
        Ok(())
    }
}
