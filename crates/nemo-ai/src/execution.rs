//! Moteur d'exécution générique. Les stratégies métier ne définissent que la
//! sémantique ; budgets, segmentation, choix du mode, appels et checkpoints
//! restent de la responsabilité de cette crate.
use std::{collections::HashSet, sync::Arc, time::Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use nemo_core::CoreError;
use nemo_vault::Vault;

use crate::{
    AiCapability, AiCheckpoint, AiCheckpointStore, AiEvent, AiEventKind, AiEventSink,
    AiOperationError, AiOperationStore, BudgetEngine, LlmError, LlmProvider, LocalTokenizer,
    ManagedProvider, ProviderProfile, ProviderRuntimeManager, StructuredRequest,
    StructuredResponse, AiUsageEvent, AiUsageStore, account_structured_request, fingerprint,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiPromptTemplate {
    pub prompt_version: String,
    pub system_prompt: String,
    pub user_prompt: String,
    pub response_schema: Value,
    pub temperature: f32,
}

impl AiPromptTemplate {
    fn into_request(self, profile: &ProviderProfile, output_tokens: u32) -> StructuredRequest {
        StructuredRequest {
            model: profile.model.clone(),
            prompt_version: self.prompt_version,
            system_prompt: self.system_prompt,
            user_prompt: self.user_prompt,
            response_schema: self.response_schema,
            temperature: self.temperature,
            max_output_tokens: output_tokens,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiWorkItem {
    pub id: String,
    pub payload: Value,
    #[serde(default)]
    pub provenance: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiStageResult {
    pub id: String,
    pub value: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiExecutionMode {
    OneShot,
    MapReduce,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiExecutionReport {
    pub operation_id: String,
    pub mode: AiExecutionMode,
    pub map_units: u64,
    pub reduce_levels: u32,
    pub reused_checkpoints: u64,
    pub provider_profile_id: String,
    pub model: String,
}

#[derive(Debug, thiserror::Error)]
pub enum AiError {
    #[error(transparent)]
    Core(#[from] CoreError),
    #[error(transparent)]
    Provider(#[from] LlmError),
    #[error("configuration IA invalide : {0}")]
    Configuration(String),
    #[error("stratégie IA invalide : {0}")]
    Strategy(String),
    #[error("le traitement Map/Reduce ne peut pas réduire davantage : {0}")]
    CannotReduce(String),
}

/// Contrat d'extension métier du moteur IA.
///
/// Les méthodes construisent les requêtes sémantiques et décrivent les entrées
/// atomiques. Elles ne choisissent pas les budgets, le nombre de lots, le mode
/// One-Shot/Map-Reduce, le provider, les retries ou la persistance.
pub trait AiOperationStrategy: Send + Sync {
    fn operation_type(&self) -> &'static str;
    fn capability(&self) -> AiCapability;
    /// À incrémenter lorsqu'une règle sémantique change et rend les anciens
    /// résultats intermédiaires incompatibles.
    fn semantic_version(&self) -> &'static str;

    fn build_one_shot(&self, input: &Value) -> Result<AiPromptTemplate, AiError>;
    fn map_items(&self, input: &Value) -> Result<Vec<AiWorkItem>, AiError>;
    fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError>;
    fn build_reduce(&self, children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError>;
    fn finalize(&self, root: AiStageResult) -> Result<Value, AiError>;

    /// Permet au métier de découper un élément indivisible trop volumineux.
    /// Le moteur ne découpe pas arbitrairement du JSON dont il ignore la sémantique.
    fn split_oversized_item(
        &self,
        _item: &AiWorkItem,
        _safe_input_tokens: u32,
    ) -> Result<Option<Vec<AiWorkItem>>, AiError> {
        Ok(None)
    }

    /// Validation sémantique optionnelle des réponses Map/Reduce avant checkpoint.
    fn validate_stage_result(&self, _stage: &str, _value: &Value) -> Result<(), AiError> {
        Ok(())
    }
}

/// Entrée complète d'une exécution IA après résolution du provider.
///
/// Regrouper les dépendances explicites dans une valeur nommée évite une API
/// positionnelle fragile et rend visible le contexte technique requis par le
/// moteur. Les références restent empruntées : le moteur ne prend pas
/// possession du Vault, du provider ni de la stratégie métier.
#[derive(Clone, Copy)]
pub struct AiExecutionRequest<'a> {
    pub vault: &'a Vault,
    pub operation_id: Option<&'a str>,
    pub profile: &'a ProviderProfile,
    pub provider: &'a dyn LlmProvider,
    pub strategy: &'a dyn AiOperationStrategy,
    pub input: &'a Value,
    pub events: &'a dyn AiEventSink,
}

pub struct AiExecutionEngine {
    runtime_manager: ProviderRuntimeManager,
    usage_store: Option<Arc<AiUsageStore>>,
}

impl Default for AiExecutionEngine {
    fn default() -> Self { Self::new(ProviderRuntimeManager::global()) }
}

impl AiExecutionEngine {
    #[must_use]
    pub fn new(runtime_manager: ProviderRuntimeManager) -> Self {
        Self { runtime_manager, usage_store: None }
    }

    /// Active le catalogue persistant d'usage partagé entre les vaults.
    #[must_use]
    pub fn with_usage_store(mut self, usage_store: Arc<AiUsageStore>) -> Self {
        self.usage_store = Some(usage_store);
        self
    }

    pub fn execute(
        &self,
        request: AiExecutionRequest<'_>,
    ) -> Result<(Value, AiExecutionReport), AiError> {
        let AiExecutionRequest {
            vault,
            operation_id,
            profile,
            provider,
            strategy,
            input,
            events,
        } = request;
        profile.validate().map_err(|error| AiError::Configuration(error.to_string()))?;
        if !profile.supports(strategy.capability()) {
            return Err(AiError::Configuration(format!(
                "le profil `{}` ne supporte pas `{}`", profile.id, strategy.capability()
            )));
        }
        if !matches!(strategy.capability(), AiCapability::TextGeneration | AiCapability::Decision) {
            return Err(AiError::Configuration(format!(
                "la capacité `{}` n'utilise pas encore le contrat de génération JSON", strategy.capability()
            )));
        }
        if !provider.capabilities().structured_json {
            return Err(LlmError::Unsupported("le provider sélectionné ne supporte pas JSON structuré".to_owned()).into());
        }
        let operation_id = operation_id.map(str::to_owned).unwrap_or_else(|| Uuid::now_v7().to_string());
        Uuid::parse_str(&operation_id).map_err(|_| AiError::Configuration("identifiant d'opération invalide".to_owned()))?;
        let store = AiCheckpointStore::open(vault);
        events.emit(event(&operation_id, AiEventKind::OperationStarted, None, None, profile, None));

        if provider.manages_retry_policy() {
            self.execute_inner(vault, &store, &operation_id, profile, provider, strategy, input, events)
        } else {
            let managed = ManagedProvider::new_with_token_budget_ratios(
                provider,
                profile.id.clone(),
                profile.runtime.clone(),
                profile.retry_policy,
                profile.token_budget_ratios.clone(),
                self.runtime_manager.clone(),
            )?;
            self.execute_inner(vault, &store, &operation_id, profile, &managed, strategy, input, events)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_inner(
        &self,
        vault: &Vault,
        checkpoints: &AiCheckpointStore,
        operation_id: &str,
        profile: &ProviderProfile,
        provider: &dyn LlmProvider,
        strategy: &dyn AiOperationStrategy,
        input: &Value,
        events: &dyn AiEventSink,
    ) -> Result<(Value, AiExecutionReport), AiError> {
        let one_shot_template = strategy.build_one_shot(input)?;
        let budgets = profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
        let one_shot_request = one_shot_template.clone().into_request(profile, budgets.single_shot_output_tokens);
        let one_shot_fits = safe_request(profile, &one_shot_request)?;
        let started = Instant::now();
        let mut reused = 0_u64;
        let (mode, root, map_units, reduce_levels) = if one_shot_fits {
            events.emit(event(operation_id, AiEventKind::StageStarted, Some("one_shot"), None, profile, None));
            let input_fingerprint = fingerprint(&(strategy.semantic_version(), input))?;
            let request_fingerprint = request_fingerprint(&one_shot_request, profile, provider, strategy)?;
            if let Some(checkpoint) = checkpoints.load(
                operation_id, "one_shot", "result", &input_fingerprint,
                strategy.semantic_version(), &request_fingerprint,
            )? {
                reused = reused.saturating_add(1);
                events.emit(event(operation_id, AiEventKind::CheckpointReused, Some("one_shot"), Some("result"), profile, None));
                (AiExecutionMode::OneShot, AiStageResult { id: "result".to_owned(), value: checkpoint.result }, 0, 0)
            } else {
                let output = self.call_and_checkpoint(
                    vault, checkpoints, operation_id, profile, provider, strategy,
                    "one_shot", "result", &input_fingerprint, &request_fingerprint,
                    one_shot_request, events,
                )?;
                (AiExecutionMode::OneShot, AiStageResult { id: "result".to_owned(), value: output }, 0, 0)
            }
        } else {
            let items = strategy.map_items(input)?;
            if items.is_empty() {
                return Err(AiError::Strategy("map_items doit retourner au moins un élément lorsque le One-Shot ne tient pas".to_owned()));
            }
            let batches = self.pack_map_items(profile, strategy, &items, budgets.map_input_tokens, budgets.map_output_tokens)?;
            events.emit(event(operation_id, AiEventKind::StageStarted, Some("map"), None, profile, None));
            let mut map_results = Vec::with_capacity(batches.len());
            for (index, batch) in batches.iter().enumerate() {
                let unit_id = format!("map-{:06}", index + 1);
                let template = strategy.build_map(batch)?;
                let request = template.into_request(profile, budgets.map_output_tokens);
                let input_fingerprint = fingerprint(&(strategy.semantic_version(), batch))?;
                let request_fp = request_fingerprint(&request, profile, provider, strategy)?;
                let output = if let Some(checkpoint) = checkpoints.load(
                    operation_id, "map", &unit_id, &input_fingerprint,
                    strategy.semantic_version(), &request_fp,
                )? {
                    reused = reused.saturating_add(1);
                    events.emit(event(operation_id, AiEventKind::CheckpointReused, Some("map"), Some(&unit_id), profile, None));
                    checkpoint.result
                } else {
                    self.call_and_checkpoint(
                        vault, checkpoints, operation_id, profile, provider, strategy,
                        "map", &unit_id, &input_fingerprint, &request_fp, request, events,
                    )?
                };
                strategy.validate_stage_result("map", &output)?;
                map_results.push(AiStageResult { id: unit_id, value: output });
                events.emit(progress_event(operation_id, AiEventKind::Progress, "map", &map_results.len(), &batches.len(), profile));
            }
            let map_count = map_results.len() as u64;
            let (root, levels) = self.reduce_results(
                vault, checkpoints, operation_id, profile, provider, strategy,
                map_results, budgets.reduce_input_tokens, budgets.reduce_output_tokens,
                events, &mut reused,
            )?;
            (AiExecutionMode::MapReduce, root, map_count, levels)
        };

        let result = strategy.finalize(root)?;
        events.emit(event(operation_id, AiEventKind::OperationCompleted, None, None, profile, None));
        let report = AiExecutionReport {
            operation_id: operation_id.to_owned(),
            mode,
            map_units,
            reduce_levels,
            reused_checkpoints: reused,
            provider_profile_id: profile.id.clone(),
            model: profile.model.clone(),
        };
        tracing::info!(operation_id, operation_type = strategy.operation_type(), elapsed_ms = started.elapsed().as_millis() as u64, "opération IA terminée");
        Ok((result, report))
    }

    #[allow(clippy::too_many_arguments)]
    fn record_usage(
        &self,
        operation_id: &str,
        strategy: &dyn AiOperationStrategy,
        profile: &ProviderProfile,
        request: &StructuredRequest,
        response: Option<&StructuredResponse>,
        status: &str,
        estimated_input_tokens: u64,
        elapsed: std::time::Duration,
        retry_count: u64,
    ) -> Result<(), AiError> {
        let Some(store) = &self.usage_store else { return Ok(()); };
        let usage = response.and_then(|value| value.usage);
        let event = AiUsageEvent {
            occurred_at: chrono::Utc::now(),
            operation_id: Some(operation_id.to_owned()),
            operation_type: strategy.operation_type().to_owned(),
            capability: strategy.capability().as_str().to_owned(),
            provider_profile_id: response
                .and_then(|value| value.provider_profile_id.clone())
                .unwrap_or_else(|| profile.id.clone()),
            provider_kind: response
                .map(|value| value.provider_id.clone())
                .unwrap_or_else(|| profile.kind.as_str().to_owned()),
            model: response.map(|value| value.model.clone()).unwrap_or_else(|| request.model.clone()),
            status: status.to_owned(),
            estimated_input_tokens,
            reported_input_tokens: usage.and_then(|value| value.input_tokens),
            reported_output_tokens: usage.and_then(|value| value.output_tokens),
            reported_total_tokens: usage.and_then(|value| value.total_tokens),
            duration_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
            retry_count,
        };
        store.record(&event).map_err(AiError::Core)?;
        Ok(())
    }

    fn pack_map_items(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        source: &[AiWorkItem],
        _input_budget: u32,
        output_budget: u32,
    ) -> Result<Vec<Vec<AiWorkItem>>, AiError> {
        let mut batches = Vec::new();
        let mut current: Vec<AiWorkItem> = Vec::new();
        let mut tokenizer = LocalTokenizer::new();
        let mut pending: Vec<AiWorkItem> = source.to_vec();
        let mut cursor = 0;
        while cursor < pending.len() {
            let item = pending[cursor].clone();
            let mut candidate = current.clone();
            candidate.push(item.clone());
            let request = strategy.build_map(&candidate)?.into_request(profile, output_budget);
            if safe_request_with_tokenizer(profile, &request, &mut tokenizer)? {
                current = candidate;
                cursor += 1;
                continue;
            }
            if !current.is_empty() {
                batches.push(std::mem::take(&mut current));
                continue;
            }
            if let Some(mut split) = strategy.split_oversized_item(&item, _input_budget)? {
                let mut split_ids = HashSet::with_capacity(split.len());
                if split.len() < 2
                    || split.iter().any(|part| {
                        part.id.trim().is_empty()
                            || part.id == item.id
                            || !split_ids.insert(part.id.as_str())
                    })
                {
                    return Err(AiError::Strategy(format!(
                        "le découpage métier de `{}` doit produire au moins deux éléments avec des identifiants non vides, uniques et différents de l'original",
                        item.id
                    )));
                }
                drop(pending.splice(cursor..=cursor, split.drain(..)));
                continue;
            }
            return Err(AiError::CannotReduce(format!(
                "l'élément `{}` ne tient pas dans le budget Map et la stratégie métier ne sait pas le subdiviser", item.id
            )));
        }
        if !current.is_empty() { batches.push(current); }
        Ok(batches)
    }

    #[allow(clippy::too_many_arguments)]
    fn reduce_results(
        &self,
        vault: &Vault,
        checkpoints: &AiCheckpointStore,
        operation_id: &str,
        profile: &ProviderProfile,
        provider: &dyn LlmProvider,
        strategy: &dyn AiOperationStrategy,
        mut children: Vec<AiStageResult>,
        input_budget: u32,
        output_budget: u32,
        events: &dyn AiEventSink,
        reused: &mut u64,
    ) -> Result<(AiStageResult, u32), AiError> {
        let mut level = 0_u32;
        while children.len() > 1 {
            level = level.saturating_add(1);
            let stage = format!("reduce-{level:04}");
            events.emit(event(operation_id, AiEventKind::StageStarted, Some(&stage), None, profile, None));
            let groups = self.pack_reduce_children(profile, strategy, &children, input_budget, output_budget)?;
            if groups.len() >= children.len() {
                return Err(AiError::CannotReduce(format!(
                    "aucun regroupement ne réduit le nombre de résultats au niveau {level}"
                )));
            }
            let mut next = Vec::with_capacity(groups.len());
            for (index, group) in groups.iter().enumerate() {
                let unit_id = format!("{stage}-{:06}", index + 1);
                let template = strategy.build_reduce(group)?;
                let request = template.into_request(profile, output_budget);
                let input_fingerprint = fingerprint(&(strategy.semantic_version(), group))?;
                let request_fp = request_fingerprint(&request, profile, provider, strategy)?;
                let output = if let Some(checkpoint) = checkpoints.load(
                    operation_id, &stage, &unit_id, &input_fingerprint,
                    strategy.semantic_version(), &request_fp,
                )? {
                    *reused = reused.saturating_add(1);
                    events.emit(event(operation_id, AiEventKind::CheckpointReused, Some(&stage), Some(&unit_id), profile, None));
                    checkpoint.result
                } else {
                    self.call_and_checkpoint(
                        vault, checkpoints, operation_id, profile, provider, strategy,
                        &stage, &unit_id, &input_fingerprint, &request_fp, request, events,
                    )?
                };
                strategy.validate_stage_result("reduce", &output)?;
                next.push(AiStageResult { id: unit_id, value: output });
                events.emit(progress_event(operation_id, AiEventKind::Progress, &stage, &next.len(), &groups.len(), profile));
            }
            children = next;
        }
        let root = children.into_iter().next().ok_or_else(|| AiError::CannotReduce("aucun résultat Map".to_owned()))?;
        Ok((root, level))
    }

    fn pack_reduce_children(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        source: &[AiStageResult],
        _input_budget: u32,
        output_budget: u32,
    ) -> Result<Vec<Vec<AiStageResult>>, AiError> {
        let mut groups = Vec::new();
        let mut current: Vec<AiStageResult> = Vec::new();
        let mut tokenizer = LocalTokenizer::new();
        for child in source {
            let mut candidate = current.clone();
            candidate.push(child.clone());
            let request = strategy.build_reduce(&candidate)?.into_request(profile, output_budget);
            if safe_request_with_tokenizer(profile, &request, &mut tokenizer)? {
                current = candidate;
            } else if current.is_empty() {
                return Err(AiError::CannotReduce(format!(
                    "le résultat `{}` ne tient pas dans le budget Reduce", child.id
                )));
            } else {
                groups.push(std::mem::take(&mut current));
                let single = vec![child.clone()];
                let request = strategy.build_reduce(&single)?.into_request(profile, output_budget);
                if !safe_request_with_tokenizer(profile, &request, &mut tokenizer)? {
                    return Err(AiError::CannotReduce(format!(
                        "le résultat `{}` ne tient pas seul dans le budget Reduce", child.id
                    )));
                }
                current = single;
            }
        }
        if !current.is_empty() { groups.push(current); }
        Ok(groups)
    }

    #[allow(clippy::too_many_arguments)]
    fn call_and_checkpoint(
        &self,
        vault: &Vault,
        checkpoints: &AiCheckpointStore,
        operation_id: &str,
        profile: &ProviderProfile,
        provider: &dyn LlmProvider,
        strategy: &dyn AiOperationStrategy,
        stage: &str,
        unit_id: &str,
        input_fingerprint: &str,
        request_fp: &str,
        request: StructuredRequest,
        events: &dyn AiEventSink,
    ) -> Result<Value, AiError> {
        request.validate()?;
        let mut operation_store = AiOperationStore::open(vault);
        let call_record = operation_store.create(
            format!("{}:{stage}", strategy.operation_type()),
            Some(operation_id), Some(&profile.id), Some(&profile.model),
        )?;
        let call_id = call_record.operation_id;
        operation_store.mark_state(&call_id, crate::AiOperationState::Preparing)?;
        operation_store.mark_state(&call_id, crate::AiOperationState::Generating)?;
        operation_store.start_attempt(&call_id, Some(provider.id()), Some(&profile.model))?;
        events.emit(event(operation_id, AiEventKind::RequestQueued, Some(stage), Some(unit_id), profile, None));
        events.emit(event(operation_id, AiEventKind::RequestStarted, Some(stage), Some(unit_id), profile, None));
        let estimated_input_tokens = account_structured_request(&request, profile)
            .map(|accounting| accounting.upper_bound_total_tokens)
            .unwrap_or(0);
        let retries_before = provider.retry_stats().retries;
        let started = Instant::now();
        let response = match provider.generate_structured(&request) {
            Ok(response) => response,
            Err(error) => {
                self.record_usage(
                    operation_id, strategy, profile, &request, None, "failed",
                    estimated_input_tokens, started.elapsed(),
                    provider.retry_stats().retries.saturating_sub(retries_before),
                )?;
                let _ = operation_store.record_error(&call_id, crate::AiOperationState::Failed, AiOperationError {
                    step: stage.to_owned(), kind: error.safe_failure_code().to_owned(),
                    message: nemo_core::redact_secrets(&error.to_string()), fields: vec![unit_id.to_owned()],
                });
                events.emit(event(operation_id, AiEventKind::OperationFailed, Some(stage), Some(unit_id), profile, Some(error.safe_failure_code())));
                return Err(error.into());
            }
        };
        // La réponse brute est rendue durable avant les opérations locales qui peuvent échouer.
        persist_raw_call_response(&mut operation_store, &call_id, &response)?;
        self.record_usage(
            operation_id, strategy, profile, &request, Some(&response), "succeeded",
            estimated_input_tokens, started.elapsed(),
            provider.retry_stats().retries.saturating_sub(retries_before),
        )?;
        provider.validate_response(&response, &profile.model)?;
        persist_parsed_call_response(&mut operation_store, &call_id, &response)?;
        let value: Value = serde_json::from_str(&response.output_text)
            .map_err(|error| AiError::Provider(LlmError::InvalidResponse(format!("JSON du résultat `{unit_id}` invalide : {error}"))))?;
        strategy.validate_stage_result(stage, &value)?;
        let checkpoint = AiCheckpoint {
            schema_version: 1,
            operation_id: operation_id.to_owned(),
            stage: stage.to_owned(),
            checkpoint_key: unit_id.to_owned(),
            input_fingerprint: input_fingerprint.to_owned(),
            semantic_version: strategy.semantic_version().to_owned(),
            request_fingerprint: request_fp.to_owned(),
            provider_profile_id: profile.id.clone(),
            model: profile.model.clone(),
            result: value.clone(),
            created_at: chrono::Utc::now(),
        };
        checkpoints.save(&checkpoint)?;
        events.emit(event(operation_id, AiEventKind::CheckpointSaved, Some(stage), Some(unit_id), profile, None));
        tracing::debug!(operation_id, call_id, stage, unit_id, elapsed_ms = started.elapsed().as_millis() as u64, "étape IA checkpointée");
        Ok(value)
    }
}

fn persist_raw_call_response(
    store: &mut AiOperationStore,
    call_id: &str,
    response: &StructuredResponse,
) -> Result<(), AiError> {
    let raw = serde_json::to_vec_pretty(response)
        .map_err(|error| AiError::Strategy(format!("sérialisation de la réponse fournisseur : {error}")))?;
    store.persist_raw_response(call_id, &raw, Some(&response.provider_id), Some(&response.model))?;
    Ok(())
}

fn persist_parsed_call_response(
    store: &mut AiOperationStore,
    call_id: &str,
    response: &StructuredResponse,
) -> Result<(), AiError> {
    store.mark_state(call_id, crate::AiOperationState::Parsing)?;
    let parsed: Value = serde_json::from_str(&response.output_text)
        .map_err(|error| AiError::Provider(LlmError::InvalidResponse(format!("JSON de sortie invalide : {error}"))))?;
    store.persist_parsed(call_id, &parsed)?;
    store.mark_state(call_id, crate::AiOperationState::Validating)?;
    store.persist_validated(call_id, &parsed)?;
    store.mark_state(call_id, crate::AiOperationState::Completed)?;
    Ok(())
}

fn safe_request(profile: &ProviderProfile, request: &StructuredRequest) -> Result<bool, AiError> {
    BudgetEngine::safe_structured_request(profile, request)
        .map(|(safe, _, _)| safe)
        .map_err(AiError::Configuration)
}

fn safe_request_with_tokenizer(
    profile: &ProviderProfile,
    request: &StructuredRequest,
    tokenizer: &mut LocalTokenizer,
) -> Result<bool, AiError> {
    BudgetEngine::safe_structured_request_with_tokenizer(profile, request, tokenizer)
        .map(|(safe, _, _)| safe)
        .map_err(AiError::Configuration)
}

fn request_fingerprint(
    request: &StructuredRequest,
    profile: &ProviderProfile,
    provider: &dyn LlmProvider,
    strategy: &dyn AiOperationStrategy,
) -> Result<String, CoreError> {
    fingerprint(&(
        strategy.operation_type(), strategy.semantic_version(), request,
        profile.id.as_str(), profile.kind, provider.routing_signature(), provider.id(),
    ))
}

fn event(
    operation_id: &str,
    kind: AiEventKind,
    stage: Option<&str>,
    unit_id: Option<&str>,
    profile: &ProviderProfile,
    message: Option<&str>,
) -> AiEvent {
    AiEvent {
        operation_id: operation_id.to_owned(), kind,
        stage: stage.map(str::to_owned), unit_id: unit_id.map(str::to_owned),
        completed_units: None, total_units: None,
        provider_profile_id: Some(profile.id.clone()), model: Some(profile.model.clone()),
        retry_after_ms: None, message: message.map(str::to_owned),
    }
}

fn progress_event(
    operation_id: &str, kind: AiEventKind, stage: &str, completed: &usize,
    total: &usize, profile: &ProviderProfile,
) -> AiEvent {
    let mut event = event(operation_id, kind, Some(stage), None, profile, None);
    event.completed_units = Some(*completed as u64);
    event.total_units = Some(*total as u64);
    event
}
