//! Tests du moteur d'exécution : output escalation.
use std::sync::Mutex;

use super::*;
use crate::ProviderCapabilities;

struct TruncatesOnceProvider {
    requested_output_tokens: Mutex<Vec<u32>>,
}

impl LlmProvider for TruncatesOnceProvider {
    fn id(&self) -> &'static str {
        "test-provider"
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            structured_json: true,
            json_schema: false,
            streaming: false,
            max_context_tokens: Some(16_384),
        }
    }

    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        let attempt = {
            let mut requested = self
                .requested_output_tokens
                .lock()
                .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))?;
            requested.push(request.max_output_tokens);
            requested.len()
        };
        if attempt == 1 {
            return Err(LlmError::InvalidResponse(
                "réponse tronquée par le fournisseur (finish reason `MAX_TOKENS`)".to_owned(),
            ));
        }

        Ok(StructuredResponse {
            provider_id: self.id().to_owned(),
            provider_profile_id: Some("test-profile".to_owned()),
            model: request.model.clone(),
            output_text: r#"{"ok":true}"#.to_owned(),
            raw_response: Some(r#"{"result":"ok"}"#.to_owned()),
            usage: None,
            finish_reason: Some("stop".to_owned()),
        })
    }

    fn manages_retry_policy(&self) -> bool {
        true
    }
}

struct StructuredFinishReasonTruncatesOnceProvider {
    requested_output_tokens: Mutex<Vec<u32>>,
}

impl LlmProvider for StructuredFinishReasonTruncatesOnceProvider {
    fn id(&self) -> &'static str {
        "test-provider"
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            structured_json: true,
            json_schema: false,
            streaming: false,
            max_context_tokens: Some(16_384),
        }
    }

    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        let attempt = {
            let mut requested = self
                .requested_output_tokens
                .lock()
                .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))?;
            requested.push(request.max_output_tokens);
            requested.len()
        };
        if attempt == 1 {
            return Ok(StructuredResponse {
                provider_id: self.id().to_owned(),
                provider_profile_id: Some("test-profile".to_owned()),
                model: request.model.clone(),
                output_text: r#"{"partial":"#.to_owned(),
                raw_response: Some(r#"{"candidate":"truncated"}"#.to_owned()),
                usage: Some(crate::TokenUsage {
                    input_tokens: Some(11),
                    output_tokens: Some(128),
                    total_tokens: Some(139),
                    reasoning_tokens: None,
                }),
                finish_reason: Some("length".to_owned()),
            });
        }

        Ok(StructuredResponse {
            provider_id: self.id().to_owned(),
            provider_profile_id: Some("test-profile".to_owned()),
            model: request.model.clone(),
            output_text: r#"{"ok":true}"#.to_owned(),
            raw_response: Some(r#"{"candidate":"complete"}"#.to_owned()),
            usage: Some(crate::TokenUsage {
                input_tokens: Some(13),
                output_tokens: Some(17),
                total_tokens: Some(30),
                reasoning_tokens: None,
            }),
            finish_reason: Some("stop".to_owned()),
        })
    }

    fn manages_retry_policy(&self) -> bool {
        true
    }
}

struct EscalationTestStrategy {
    capability: AiCapability,
}

impl AiOperationStrategy for EscalationTestStrategy {
    fn operation_type(&self) -> &'static str {
        "output_escalation_test"
    }

    fn capability(&self) -> AiCapability {
        self.capability
    }

    fn semantic_version(&self) -> &'static str {
        "test-v1"
    }

    fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
        Ok(AiPromptTemplate {
            prompt_version: "test-v1".to_owned(),
            system_prompt: "Return a small JSON object.".to_owned(),
            user_prompt: "Return {ok:true}.".to_owned(),
            response_schema: serde_json::json!({"type": "object"}),
            output_estimation_input: None,
            temperature: 0.0,
        })
    }

    fn map_items(&self, _input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
        Ok(vec![AiWorkItem {
            id: "test-item".to_owned(),
            payload: serde_json::json!({"value": 1}),
            provenance: Value::Null,
        }])
    }

    fn build_map(&self, _items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
        self.build_one_shot(&Value::Null)
    }

    fn build_reduce(&self, _children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
        self.build_one_shot(&Value::Null)
    }

    fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
        Ok(root.value)
    }
}

#[test]
fn request_fingerprint_tracks_endpoint_and_effective_structured_output_mode()
-> Result<(), AiStorageError> {
    let profile = ProviderProfile::new(
        "test-profile".to_owned(),
        crate::ProviderKind::OpenAi,
        "test-model".to_owned(),
    );
    let request = StructuredRequest {
        model: "test-model".to_owned(),
        prompt_version: "test-v1".to_owned(),
        system_prompt: "Return JSON.".to_owned(),
        user_prompt: "Return a small object.".to_owned(),
        response_schema: serde_json::json!({"type": "object"}),
        temperature: 0.0,
        max_output_tokens: 128,
    };
    let provider = TruncatesOnceProvider { requested_output_tokens: Mutex::new(Vec::new()) };
    let strategy = EscalationTestStrategy { capability: AiCapability::TextGeneration };

    let default_fingerprint = request_fingerprint(&request, &profile, &provider, &strategy)?;

    let mut explicit_schema = profile.clone();
    explicit_schema.structured_output_mode = crate::ProviderStructuredOutputMode::JsonSchema;
    assert_eq!(
        default_fingerprint,
        request_fingerprint(&request, &explicit_schema, &provider, &strategy)?,
        "protocol_default and its effective mode must remain backward compatible",
    );

    let mut json_object = profile.clone();
    json_object.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
    assert_ne!(
        default_fingerprint,
        request_fingerprint(&request, &json_object, &provider, &strategy)?,
        "changing the structured output contract must invalidate the request checkpoint",
    );

    let mut changed_endpoint = profile.clone();
    changed_endpoint.base_url = Some("http://127.0.0.1:9999/v1".to_owned());
    assert_ne!(
        default_fingerprint,
        request_fingerprint(&request, &changed_endpoint, &provider, &strategy)?,
        "changing the effective endpoint must invalidate the request checkpoint",
    );

    let decision_strategy = EscalationTestStrategy { capability: AiCapability::Decision };
    assert_ne!(
        default_fingerprint,
        request_fingerprint(&request, &profile, &provider, &decision_strategy)?,
        "changing the requested business capability must invalidate the request checkpoint",
    );

    let mut operational_limits = profile.clone();
    operational_limits.runtime.max_requests_per_minute = Some(12);
    operational_limits.runtime.max_tokens_per_minute = Some(20_000);
    operational_limits.retry_policy.max_attempts = 7;
    assert_eq!(
        default_fingerprint,
        request_fingerprint(&request, &operational_limits, &provider, &strategy)?,
        "changing quotas and retry policy must not invalidate a valid result",
    );
    Ok(())
}

#[test]
fn detects_provider_output_truncation_errors_only() {
    assert!(is_output_truncation(&LlmError::InvalidResponse(
        "réponse tronquée par le fournisseur (finish reason `MAX_TOKENS`)".to_owned()
    )));
    assert!(is_output_truncation(&LlmError::InvalidResponse(
        "provider returned finish reason length".to_owned()
    )));
    assert!(!is_output_truncation(&LlmError::InvalidResponse(
        "JSON de sortie invalide".to_owned()
    )));
    assert!(!is_output_truncation(&LlmError::InvalidResponse(
        "finish reason normal with output length mismatch".to_owned()
    )));
    assert!(!is_output_truncation(&LlmError::Transport("connection reset".to_owned())));
}

#[test]
fn recognizes_only_documented_output_limit_finish_reasons() {
    for reason in ["max_tokens", "MAX_TOKENS", "maxtokens", "max_output_tokens", "length"] {
        assert!(is_output_finish_reason(reason));
    }
    for reason in ["stop", "end_turn", "content_filter", "tool_calls", "unknown"] {
        assert!(!is_output_finish_reason(reason));
    }
}

#[test]
fn reduce_fan_in_shrinks_monotonically_and_stops_at_two_children() {
    assert_eq!(shrink_reduce_fan_in(8, 6, 25), Some(4));
    assert_eq!(shrink_reduce_fan_in(4, 4, 25), Some(3));
    assert_eq!(shrink_reduce_fan_in(3, 3, 25), Some(2));
    assert_eq!(shrink_reduce_fan_in(2, 2, 25), None);
    assert_eq!(shrink_reduce_fan_in(8, 6, 0), None);
    assert_eq!(shrink_reduce_fan_in(2, 6, 25), None);
}

#[test]
fn escalates_output_budget_monotonically_and_respects_cap() {
    assert_eq!(escalate_output_budget(128, 1_024, 2), Some(256));
    assert_eq!(escalate_output_budget(768, 1_024, 2), Some(1_024));
    assert_eq!(escalate_output_budget(1_024, 1_024, 2), None);
    assert_eq!(escalate_output_budget(1_100, 1_024, 2), None);
    assert_eq!(escalate_output_budget(128, 1_024, 1), None);
    assert_eq!(escalate_output_budget(u32::MAX - 10, u32::MAX, 4), Some(u32::MAX));
}

#[test]
fn output_retry_cap_never_exceeds_remaining_shared_context()
-> Result<(), Box<dyn std::error::Error>> {
    let mut profile = ProviderProfile::new(
        "test-profile".to_owned(),
        crate::ProviderKind::Ollama,
        "test-model".to_owned(),
    );
    profile.max_context_tokens = Some(8_192);
    profile.max_input_tokens = Some(8_192);
    profile.max_supported_output_tokens = Some(2_048);

    let request = StructuredRequest {
        model: "test-model".to_owned(),
        prompt_version: "test-v1".to_owned(),
        system_prompt: "Be precise.".to_owned(),
        user_prompt: "Analyse this material.".repeat(80),
        response_schema: serde_json::json!({"type": "object"}),
        temperature: 0.0,
        max_output_tokens: 128,
    };
    let (_, accounting, _) = BudgetEngine::safe_structured_request(&profile, &request)?;
    let stage_output_cap = profile.token_budgets()?.single_shot_output_retry_cap;
    assert!(stage_output_cap > request.max_output_tokens);
    let cap = output_retry_cap_for_request(&profile, &request, stage_output_cap)?;
    let safe_context = (u64::from(profile.max_context_tokens.ok_or("context")?)
        * u64::from(profile.model_contract.context_utilization_percent)
        / 100)
        .saturating_sub(u64::from(profile.model_contract.context_safety_reserve_tokens));
    let remaining = u32::try_from(safe_context.saturating_sub(accounting.upper_bound_total_tokens))
        .unwrap_or(u32::MAX);

    assert!(cap >= request.max_output_tokens);
    assert!(cap <= remaining);
    assert!(cap <= profile.max_supported_output_tokens.ok_or("output capacity")?);
    Ok(())
}

#[test]
fn output_truncation_creates_a_new_persisted_attempt_and_reuses_the_operation()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
    let mut profile = ProviderProfile::new(
        "test-profile".to_owned(),
        crate::ProviderKind::Ollama,
        "test-model".to_owned(),
    );
    profile.max_context_tokens = Some(16_384);
    profile.max_input_tokens = Some(16_384);
    profile.max_supported_output_tokens = Some(4_096);
    profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
    profile.model_contract.output_estimation.single_shot_output_percent = 10;
    profile.model_contract.output_estimation.output_escalation_multiplier = 2;
    profile.validate()?;
    let budgets = profile.token_budgets()?;
    let initial_budget = budgets.single_shot_output_tokens;
    assert!(budgets.single_shot_output_retry_cap > initial_budget);

    let provider = TruncatesOnceProvider { requested_output_tokens: Mutex::new(Vec::new()) };
    let strategy = EscalationTestStrategy { capability: AiCapability::TextGeneration };
    let input = serde_json::json!({"source": "test"});
    let operation_id = Uuid::now_v7().to_string();
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let (result, report) = engine.execute(AiExecutionRequest {
        vault: &vault,
        operation_id: Some(&operation_id),
        profile: &profile,
        provider: &provider,
        strategy: &strategy,
        input: &input,
        events: &crate::NoopAiEventSink,
        cancellation: None,
        run: AiRunOptions::default(),
    })?;

    assert_eq!(result["ok"].as_bool(), Some(true));
    assert_eq!(report.mode, AiExecutionMode::OneShot);
    let requested = provider
        .requested_output_tokens
        .lock()
        .map_err(|_| std::io::Error::other("test mutex poisoned"))?
        .clone();
    assert_eq!(requested.len(), 2);
    assert_eq!(requested[0], initial_budget);
    assert!(requested[1] > requested[0]);

    let store = AiOperationStore::open(&vault);
    let records = store.list()?;
    assert_eq!(records.len(), 1);
    let record =
        records.first().ok_or_else(|| std::io::Error::other("opération d'exécution absente"))?;
    assert_eq!(record.state, crate::AiOperationState::Completed);
    assert_eq!(record.attempts.len(), 2);
    assert!(record.attempts[0].error.is_some());
    assert!(record.attempts[1].error.is_none());

    let inspection = store.inspect(&record.operation_id)?;
    assert_eq!(inspection.intermediate_results.len(), 2);
    let mut persisted_budgets = Vec::new();
    for artifact in &inspection.intermediate_results {
        let value = artifact.value["max_output_tokens"]
            .as_u64()
            .ok_or_else(|| std::io::Error::other("max_output_tokens absent de request.json"))?;
        persisted_budgets.push(u32::try_from(value)?);
    }
    persisted_budgets.sort_unstable();
    assert_eq!(persisted_budgets, requested);
    Ok(())
}

#[test]
fn structured_truncation_persists_the_raw_response_and_reported_usage_before_retry()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
    let mut profile = ProviderProfile::new(
        "test-profile".to_owned(),
        crate::ProviderKind::Ollama,
        "test-model".to_owned(),
    );
    profile.max_context_tokens = Some(16_384);
    profile.max_input_tokens = Some(16_384);
    profile.max_supported_output_tokens = Some(4_096);
    profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
    profile.model_contract.output_estimation.single_shot_output_percent = 10;
    profile.model_contract.output_estimation.output_escalation_multiplier = 2;
    profile.validate()?;

    let usage_store = Arc::new(AiUsageStore::open(directory.path().join("usage.sqlite"))?);
    let provider = StructuredFinishReasonTruncatesOnceProvider {
        requested_output_tokens: Mutex::new(Vec::new()),
    };
    let strategy = EscalationTestStrategy { capability: AiCapability::TextGeneration };
    let input = serde_json::json!({"source": "test"});
    let operation_id = Uuid::now_v7().to_string();
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new())
        .with_usage_store(Arc::clone(&usage_store));
    let (result, report) = engine.execute(AiExecutionRequest {
        vault: &vault,
        operation_id: Some(&operation_id),
        profile: &profile,
        provider: &provider,
        strategy: &strategy,
        input: &input,
        events: &crate::NoopAiEventSink,
        cancellation: None,
        run: AiRunOptions::default(),
    })?;

    assert_eq!(result["ok"].as_bool(), Some(true));
    assert_eq!(report.mode, AiExecutionMode::OneShot);
    let records = AiOperationStore::open(&vault).list()?;
    assert_eq!(records.len(), 1);
    let record = records
        .into_iter()
        .find(|record| record.run_id.as_deref() == Some(operation_id.as_str()))
        .ok_or_else(|| std::io::Error::other("appel IA absent pour le run demandé"))?;
    assert_eq!(record.operation_type, "output_escalation_test:one_shot");
    assert_eq!(record.attempts.len(), 2);
    let truncated_attempt = record
        .attempts
        .first()
        .ok_or_else(|| std::io::Error::other("première tentative absente"))?;
    assert!(truncated_attempt.error.is_some());
    let raw_path = truncated_attempt
        .raw_response_path
        .as_deref()
        .ok_or_else(|| std::io::Error::other("la réponse tronquée brute n'a pas été indexée"))?;
    let raw_path = vault.root().join(raw_path);
    let persisted: StructuredResponse = serde_json::from_slice(&std::fs::read(raw_path)?)?;
    assert_eq!(persisted.finish_reason.as_deref(), Some("length"));
    assert_eq!(persisted.output_text, r#"{"partial":"#);
    assert_eq!(persisted.raw_response.as_deref(), Some(r#"{"candidate":"truncated"}"#));
    let usage =
        persisted.usage.ok_or_else(|| std::io::Error::other("usage de réponse tronquée absent"))?;
    assert_eq!(usage.input_tokens, Some(11));
    assert_eq!(usage.output_tokens, Some(128));
    assert_eq!(usage.total_tokens, Some(139));

    let summary = usage_store.summary_since(
        chrono::Utc::now() - chrono::Duration::minutes(1),
        Some("test-profile"),
        Some("text_generation"),
    )?;
    assert_eq!(summary.request_count, 2);
    assert_eq!(summary.failed_count, 1);
    assert_eq!(summary.succeeded_count, 1);
    assert_eq!(summary.reported_input_tokens, 24);
    assert_eq!(summary.reported_output_tokens, 145);
    assert_eq!(summary.reported_total_tokens, 169);
    Ok(())
}

struct AdaptiveReduceProvider {
    observed_reduce_group_sizes: Mutex<Vec<usize>>,
}

impl LlmProvider for AdaptiveReduceProvider {
    fn id(&self) -> &'static str {
        "adaptive-test-provider"
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            structured_json: true,
            json_schema: false,
            streaming: false,
            max_context_tokens: Some(400_000),
        }
    }

    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        let output_text = match request.prompt_version.as_str() {
            "map-v1" => r#"{"mapped":true}"#.to_owned(),
            "reduce-v1" => {
                let payload: Value = serde_json::from_str(&request.user_prompt)
                    .map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
                let children = payload["children"].as_array().map_or(0, Vec::len);
                self.observed_reduce_group_sizes
                    .lock()
                    .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))?
                    .push(children);
                if children > 4 {
                    return Err(LlmError::InvalidResponse(
                        "réponse tronquée par le fournisseur (finish reason `MAX_TOKENS`)"
                            .to_owned(),
                    ));
                }
                format!(r#"{{"reduced":true,"children":{children}}}"#)
            }
            other => {
                return Err(LlmError::InvalidRequest(format!(
                    "prompt de test inattendu : {other}"
                )));
            }
        };
        Ok(StructuredResponse {
            provider_id: self.id().to_owned(),
            provider_profile_id: Some("adaptive-reduce-profile".to_owned()),
            model: request.model.clone(),
            output_text,
            raw_response: Some(r#"{"result":"ok"}"#.to_owned()),
            usage: None,
            finish_reason: Some("stop".to_owned()),
        })
    }

    fn manages_retry_policy(&self) -> bool {
        true
    }
}

struct AdaptiveReduceStrategy;

impl AiOperationStrategy for AdaptiveReduceStrategy {
    fn operation_type(&self) -> &'static str {
        "adaptive_reduce_test"
    }

    fn capability(&self) -> AiCapability {
        AiCapability::TextGeneration
    }

    fn semantic_version(&self) -> &'static str {
        "adaptive-reduce-v1"
    }

    fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
        Ok(AiPromptTemplate {
            prompt_version: "one-shot-v1".to_owned(),
            system_prompt: "Return a concise JSON result.".to_owned(),
            user_prompt: "source ".repeat(100_000),
            response_schema: serde_json::json!({"type": "object"}),
            output_estimation_input: None,
            temperature: 0.0,
        })
    }

    fn map_items(&self, _input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
        Ok((0..6)
            .map(|index| AiWorkItem {
                id: format!("item-{index:02}"),
                payload: serde_json::json!({"content": "x".repeat(20_000)}),
                provenance: Value::Null,
            })
            .collect())
    }

    fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
        Ok(AiPromptTemplate {
            prompt_version: "map-v1".to_owned(),
            system_prompt: "Map the supplied items.".to_owned(),
            user_prompt: serde_json::to_string(items)
                .map_err(|error| AiError::Strategy(error.to_string()))?,
            response_schema: serde_json::json!({"type": "object"}),
            output_estimation_input: None,
            temperature: 0.0,
        })
    }

    fn build_reduce(&self, children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
        Ok(AiPromptTemplate {
            prompt_version: "reduce-v1".to_owned(),
            system_prompt: "Reduce the supplied children.".to_owned(),
            user_prompt: serde_json::json!({"children": children}).to_string(),
            response_schema: serde_json::json!({"type": "object"}),
            output_estimation_input: None,
            temperature: 0.0,
        })
    }

    fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
        Ok(root.value)
    }
}

#[test]
fn reduce_replans_groups_after_output_escalation_is_exhausted()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
    let mut profile = ProviderProfile::new(
        "adaptive-reduce-profile".to_owned(),
        crate::ProviderKind::Ollama,
        "test-model".to_owned(),
    );
    profile.max_context_tokens = Some(400_000);
    profile.max_input_tokens = Some(400_000);
    profile.max_supported_output_tokens = Some(65_536);
    profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
    profile.model_contract.output_estimation.expected_output_percent_of_input = 5;
    profile.model_contract.output_estimation.output_escalation_multiplier = 2;
    profile.model_contract.output_estimation.reduce_group_shrink_percent = 25;
    profile.validate()?;
    let budgets = profile.token_budgets()?;
    assert!(budgets.reduce_max_children >= 6);

    let provider = AdaptiveReduceProvider { observed_reduce_group_sizes: Mutex::new(Vec::new()) };
    let strategy = AdaptiveReduceStrategy;
    let input = serde_json::json!({"source": "large"});
    let operation_id = Uuid::now_v7().to_string();
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    // Le plan à blanc annonce les mêmes décisions que l'exécution, sans appel.
    let plan = engine.plan(&profile, &strategy, &input)?;
    assert_eq!(plan.mode, AiExecutionMode::MapReduce);
    assert_eq!(plan.map_units.len(), 6);
    assert!(plan.map_units.iter().all(|unit| unit.request.fits()));
    assert!(!plan.one_shot.fits());
    let planned_reduce = plan.reduce.ok_or("plan Reduce attendu")?;
    assert_eq!(planned_reduce.minimum_levels, 1);
    assert!(
        provider
            .observed_reduce_group_sizes
            .lock()
            .map_err(|_| std::io::Error::other("test mutex poisoned"))?
            .is_empty()
    );
    let events = CollectingEventSink::default();
    let (result, report) = engine.execute(AiExecutionRequest {
        vault: &vault,
        operation_id: Some(&operation_id),
        profile: &profile,
        provider: &provider,
        strategy: &strategy,
        input: &input,
        events: &events,
        cancellation: None,
        run: AiRunOptions::default(),
    })?;

    assert_eq!(report.mode, AiExecutionMode::MapReduce);
    assert_eq!(report.map_units, 6);
    let executed_units = AiCheckpointStore::open(&vault)
        .list(&operation_id)?
        .into_iter()
        .filter(|checkpoint| checkpoint.stage == "map")
        .map(|checkpoint| checkpoint.checkpoint_key)
        .collect::<std::collections::BTreeSet<_>>();
    let planned_units = plan
        .map_units
        .iter()
        .map(|unit| unit.unit_id.clone())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(executed_units, planned_units, "le plan doit annoncer les unités exécutées");
    assert_eq!(result["reduced"].as_bool(), Some(true));
    assert_eq!(result["children"].as_u64(), Some(2));

    let observed = provider
        .observed_reduce_group_sizes
        .lock()
        .map_err(|_| std::io::Error::other("test mutex poisoned"))?
        .clone();
    assert!(observed.contains(&6));
    assert!(observed.contains(&4));
    assert!(observed.contains(&2));
    assert!(observed.iter().all(|size| *size <= 6));

    let emitted =
        events.0.lock().map_err(|_| std::io::Error::other("test event mutex poisoned"))?;
    assert!(emitted.iter().any(|event| {
        event.kind == AiEventKind::Progress
            && event
                .message
                .as_deref()
                .is_some_and(|message| message.starts_with("reduce_group_shrunk:"))
    }));
    assert!(emitted.iter().any(|event| event.kind == AiEventKind::OperationCompleted));
    assert!(!emitted.iter().any(|event| event.kind == AiEventKind::OperationFailed));
    Ok(())
}

/// Fournisseur adaptatif qui tombe en panne sur les groupes acceptés tant que
/// `outage` est vrai : l'opération échoue juste après la troncature persistante.
struct OutageAfterShrinkProvider {
    inner: AdaptiveReduceProvider,
    outage: std::sync::atomic::AtomicBool,
}

impl LlmProvider for OutageAfterShrinkProvider {
    fn id(&self) -> &'static str {
        self.inner.id()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.inner.capabilities()
    }

    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        let response = self.inner.generate_structured(request);
        if request.prompt_version == "reduce-v1"
            && response.is_ok()
            && self.outage.load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(LlmError::InvalidRequest("panne simulée".to_owned()));
        }
        response
    }
}

#[test]
fn a_resume_keeps_the_reduce_fan_in_shrunk_by_a_persistent_truncation()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
    let mut profile = ProviderProfile::new(
        "adaptive-reduce-profile".to_owned(),
        crate::ProviderKind::Ollama,
        "test-model".to_owned(),
    );
    profile.max_context_tokens = Some(400_000);
    profile.max_input_tokens = Some(400_000);
    profile.max_supported_output_tokens = Some(65_536);
    profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
    profile.model_contract.output_estimation.expected_output_percent_of_input = 5;
    profile.model_contract.output_estimation.output_escalation_multiplier = 2;
    profile.model_contract.output_estimation.reduce_group_shrink_percent = 25;
    profile.validate()?;
    let strategy = AdaptiveReduceStrategy;
    let input = serde_json::json!({"source": "large"});
    let operation_id = Uuid::now_v7().to_string();
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let provider = OutageAfterShrinkProvider {
        inner: AdaptiveReduceProvider { observed_reduce_group_sizes: Mutex::new(Vec::new()) },
        outage: std::sync::atomic::AtomicBool::new(true),
    };
    let events = CollectingEventSink::default();
    let execute = || {
        engine.execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &provider,
            strategy: &strategy,
            input: &input,
            events: &events,
            cancellation: None,
            run: AiRunOptions::default(),
        })
    };
    assert!(execute().is_err(), "la panne interrompt l'opération après la troncature");
    let sizes = || {
        provider
            .inner
            .observed_reduce_group_sizes
            .lock()
            .map(|sizes| sizes.clone())
            .map_err(|_| std::io::Error::other("test mutex poisoned"))
    };
    assert!(sizes()?.iter().any(|size| *size > 4), "la première exécution tronque");
    let before_resume = sizes()?.len();

    provider.outage.store(false, std::sync::atomic::Ordering::SeqCst);
    execute()?;
    let resumed = sizes()?.split_off(before_resume);
    assert!(!resumed.is_empty());
    assert!(
        resumed.iter().all(|size| *size <= 4),
        "la reprise ne renvoie pas le groupe déjà tronqué : {resumed:?}"
    );
    Ok(())
}

/// Enveloppe d'`AdaptiveReduceProvider` : une fois armée, le premier appel
/// Reduce d'un groupe accepté (au plus 4 enfants) est interrompu en plein appel.
struct CancelAfterShrinkProvider {
    inner: AdaptiveReduceProvider,
    cancellation: Mutex<AiCancellation>,
    armed: std::sync::atomic::AtomicBool,
}

impl LlmProvider for CancelAfterShrinkProvider {
    fn id(&self) -> &'static str {
        self.inner.id()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.inner.capabilities()
    }

    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        if request.prompt_version == "reduce-v1" {
            let payload: Value = serde_json::from_str(&request.user_prompt)
                .map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
            let children = payload["children"].as_array().map_or(0, Vec::len);
            if children <= 4 && self.armed.swap(false, std::sync::atomic::Ordering::SeqCst) {
                self.cancellation
                    .lock()
                    .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))?
                    .cancel();
                return Err(LlmError::Cancelled);
            }
        }
        self.inner.generate_structured(request)
    }

    fn manages_retry_policy(&self) -> bool {
        true
    }
}

#[test]
fn an_interrupt_after_a_reduce_replan_resumes_with_the_shrunk_groups_and_no_replayed_truncation()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
    let mut profile = ProviderProfile::new(
        "adaptive-reduce-profile".to_owned(),
        crate::ProviderKind::Ollama,
        "test-model".to_owned(),
    );
    profile.max_context_tokens = Some(400_000);
    profile.max_input_tokens = Some(400_000);
    profile.max_supported_output_tokens = Some(65_536);
    profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
    profile.model_contract.output_estimation.expected_output_percent_of_input = 5;
    profile.model_contract.output_estimation.output_escalation_multiplier = 2;
    profile.model_contract.output_estimation.reduce_group_shrink_percent = 25;
    profile.validate()?;
    let strategy = AdaptiveReduceStrategy;
    let input = serde_json::json!({"source": "large"});
    let operation_id = Uuid::now_v7().to_string();
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let provider = CancelAfterShrinkProvider {
        inner: AdaptiveReduceProvider { observed_reduce_group_sizes: Mutex::new(Vec::new()) },
        cancellation: Mutex::new(AiCancellation::new()),
        armed: std::sync::atomic::AtomicBool::new(true),
    };
    let execute = || {
        let cancellation = AiCancellation::new();
        if let Ok(mut current) = provider.cancellation.lock() {
            *current = cancellation.clone();
        }
        engine.execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &provider,
            strategy: &strategy,
            input: &input,
            events: &crate::NoopAiEventSink,
            cancellation: Some(&cancellation),
            run: AiRunOptions::default(),
        })
    };
    let sizes = || {
        provider
            .inner
            .observed_reduce_group_sizes
            .lock()
            .map(|sizes| sizes.clone())
            .map_err(|_| std::io::Error::other("test mutex poisoned"))
    };
    assert!(matches!(execute(), Err(AiError::Cancelled)));
    assert!(sizes()?.iter().any(|size| *size > 4), "la première exécution tronque d'abord");
    let before_resume = sizes()?.len();

    let (result, _) = execute()?;
    let resumed = sizes()?.split_off(before_resume);
    assert_eq!(resumed, vec![4, 2, 2], "groupes réduits, aucune troncature rejouée");
    assert_eq!(result["children"].as_u64(), Some(2));
    Ok(())
}

struct MapFailsOnceProvider {
    map_calls: Mutex<u32>,
    reduce_calls: Mutex<u32>,
    failure_used: Mutex<bool>,
}

impl LlmProvider for MapFailsOnceProvider {
    fn id(&self) -> &'static str {
        "map-resume-test-provider"
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            structured_json: true,
            json_schema: false,
            streaming: false,
            max_context_tokens: Some(16_384),
        }
    }

    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        let output_text = match request.prompt_version.as_str() {
            "map-v1" => {
                *self
                    .map_calls
                    .lock()
                    .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))? += 1;
                let should_fail = {
                    let map_calls = *self
                        .map_calls
                        .lock()
                        .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))?;
                    let mut failure_used = self
                        .failure_used
                        .lock()
                        .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))?;
                    if map_calls == 2 && !*failure_used {
                        *failure_used = true;
                        true
                    } else {
                        false
                    }
                };
                if should_fail {
                    return Err(LlmError::Transport("simulated map interruption".to_owned()));
                }
                r#"{"mapped":true}"#.to_owned()
            }
            "reduce-v1" => {
                *self
                    .reduce_calls
                    .lock()
                    .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))? += 1;
                r#"{"reduced":true}"#.to_owned()
            }
            other => {
                return Err(LlmError::InvalidRequest(format!("prompt inattendu : {other}")));
            }
        };
        Ok(StructuredResponse {
            provider_id: self.id().to_owned(),
            provider_profile_id: Some("map-resume-profile".to_owned()),
            model: request.model.clone(),
            output_text,
            raw_response: Some(r#"{"result":"ok"}"#.to_owned()),
            usage: None,
            finish_reason: Some("stop".to_owned()),
        })
    }

    fn manages_retry_policy(&self) -> bool {
        true
    }
}

struct MapResumeStrategy;

impl AiOperationStrategy for MapResumeStrategy {
    fn operation_type(&self) -> &'static str {
        "map_resume_failure_test"
    }
    fn capability(&self) -> AiCapability {
        AiCapability::TextGeneration
    }
    fn semantic_version(&self) -> &'static str {
        "map-resume-v1"
    }

    fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
        Ok(AiPromptTemplate {
            prompt_version: "one-shot-v1".to_owned(),
            system_prompt: "Return a concise JSON result.".to_owned(),
            user_prompt: "source ".repeat(20_000),
            response_schema: serde_json::json!({"type": "object"}),
            output_estimation_input: None,
            temperature: 0.0,
        })
    }

    fn map_items(&self, _input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
        Ok((0..3)
            .map(|index| AiWorkItem {
                id: format!("source-{index:02}"),
                payload: serde_json::json!({"content": "x".repeat(7_000)}),
                provenance: Value::Null,
            })
            .collect())
    }

    fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
        Ok(AiPromptTemplate {
            prompt_version: "map-v1".to_owned(),
            system_prompt: "Map these source items.".to_owned(),
            user_prompt: serde_json::to_string(items)
                .map_err(|error| AiError::Strategy(error.to_string()))?,
            response_schema: serde_json::json!({"type": "object"}),
            output_estimation_input: None,
            temperature: 0.0,
        })
    }

    fn build_reduce(&self, children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
        Ok(AiPromptTemplate {
            prompt_version: "reduce-v1".to_owned(),
            system_prompt: "Reduce these mapped results.".to_owned(),
            user_prompt: serde_json::to_string(children)
                .map_err(|error| AiError::Strategy(error.to_string()))?,
            response_schema: serde_json::json!({"type": "object"}),
            output_estimation_input: None,
            temperature: 0.0,
        })
    }

    fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
        Ok(root.value)
    }
}

#[test]
fn resume_reuses_successful_map_checkpoints_after_a_later_map_failure()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
    let mut profile = ProviderProfile::new(
        "map-resume-profile".to_owned(),
        crate::ProviderKind::Ollama,
        "test-model".to_owned(),
    );
    profile.max_context_tokens = Some(16_384);
    profile.max_input_tokens = Some(4_096);
    profile.max_supported_output_tokens = Some(4_096);
    profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
    profile.token_budget_ratios.map_input_context_divisor = 1;
    profile.token_budget_ratios.map_output_capacity_divisor = 4;
    profile.model_contract.output_estimation.expected_output_percent_of_input = 15;
    profile.validate()?;
    let strategy = MapResumeStrategy;
    let input = serde_json::json!({"source": "large"});
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let batches = engine.pack_map_items(
        &profile,
        &strategy,
        &strategy.map_items(&input)?,
        profile.token_budgets()?.map_input_tokens,
        profile.token_budgets()?.map_output_tokens,
    )?;
    assert_eq!(batches.len(), 3, "chaque lot doit être une unité Map indépendante");

    let provider = MapFailsOnceProvider {
        map_calls: Mutex::new(0),
        reduce_calls: Mutex::new(0),
        failure_used: Mutex::new(false),
    };
    let operation_id = Uuid::now_v7().to_string();
    let first_events = CollectingEventSink::default();
    let first = engine.execute(AiExecutionRequest {
        vault: &vault,
        operation_id: Some(&operation_id),
        profile: &profile,
        provider: &provider,
        strategy: &strategy,
        input: &input,
        events: &first_events,
        cancellation: None,
        run: AiRunOptions::default(),
    });
    assert!(matches!(first, Err(AiError::Provider(LlmError::Transport(_)))));
    assert_eq!(
        *provider.map_calls.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?,
        2
    );
    {
        let emitted = first_events
            .0
            .lock()
            .map_err(|_| std::io::Error::other("test event mutex poisoned"))?;
        assert_eq!(
            emitted.iter().filter(|event| event.kind == AiEventKind::OperationFailed).count(),
            1
        );
        assert!(!emitted.iter().any(|event| event.kind == AiEventKind::OperationCompleted));
    }

    let retry_events = CollectingEventSink::default();
    let (result, report) = engine.execute(AiExecutionRequest {
        vault: &vault,
        operation_id: Some(&operation_id),
        profile: &profile,
        provider: &provider,
        strategy: &strategy,
        input: &input,
        events: &retry_events,
        cancellation: None,
        run: AiRunOptions::default(),
    })?;
    assert_eq!(report.mode, AiExecutionMode::MapReduce);
    assert_eq!(report.map_units, 3);
    assert_eq!(report.reused_checkpoints, 1);
    assert_eq!(result["reduced"].as_bool(), Some(true));
    assert_eq!(
        *provider.map_calls.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?,
        4
    );
    assert!(
        *provider.reduce_calls.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?
            >= 1
    );
    {
        let emitted = retry_events
            .0
            .lock()
            .map_err(|_| std::io::Error::other("test event mutex poisoned"))?;
        assert!(emitted.iter().any(|event| event.kind == AiEventKind::CheckpointReused));
        assert!(emitted.iter().any(|event| event.kind == AiEventKind::OperationCompleted));
        assert!(!emitted.iter().any(|event| event.kind == AiEventKind::OperationFailed));
    }
    Ok(())
}

struct CountingSuccessProvider(Mutex<u32>);

impl LlmProvider for CountingSuccessProvider {
    fn id(&self) -> &'static str {
        "finalize-retry-provider"
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            structured_json: true,
            json_schema: false,
            streaming: false,
            max_context_tokens: Some(16_384),
        }
    }
    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        *self.0.lock().map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))? += 1;
        Ok(StructuredResponse {
            provider_id: self.id().to_owned(),
            provider_profile_id: Some("finalize-retry-profile".to_owned()),
            model: request.model.clone(),
            output_text: r#"{"final":true}"#.to_owned(),
            raw_response: Some(r#"{"result":"ok"}"#.to_owned()),
            usage: None,
            finish_reason: Some("stop".to_owned()),
        })
    }
    fn manages_retry_policy(&self) -> bool {
        true
    }
}

struct FinalizeFailsOnceStrategy(Mutex<bool>);

impl AiOperationStrategy for FinalizeFailsOnceStrategy {
    fn operation_type(&self) -> &'static str {
        "finalize_retry_test"
    }
    fn capability(&self) -> AiCapability {
        AiCapability::TextGeneration
    }
    fn semantic_version(&self) -> &'static str {
        "finalize-retry-v1"
    }
    fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
        Ok(AiPromptTemplate {
            prompt_version: "finalize-retry-v1".to_owned(),
            system_prompt: "Return a JSON object.".to_owned(),
            user_prompt: "Return final true.".to_owned(),
            response_schema: serde_json::json!({"type": "object"}),
            output_estimation_input: None,
            temperature: 0.0,
        })
    }
    fn map_items(&self, _input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
        Ok(Vec::new())
    }
    fn build_map(&self, _items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
        self.build_one_shot(&Value::Null)
    }
    fn build_reduce(&self, _children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
        self.build_one_shot(&Value::Null)
    }
    fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
        let mut failed =
            self.0.lock().map_err(|_| AiError::Strategy("test mutex poisoned".to_owned()))?;
        if !*failed {
            *failed = true;
            return Err(AiError::Strategy("synthetic finalization failure".to_owned()));
        }
        Ok(root.value)
    }
}

#[test]
fn finalization_failure_emits_one_terminal_event_and_retry_reuses_the_provider_checkpoint()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
    let mut profile = ProviderProfile::new(
        "finalize-retry-profile".to_owned(),
        crate::ProviderKind::Ollama,
        "test-model".to_owned(),
    );
    profile.max_context_tokens = Some(16_384);
    profile.max_input_tokens = Some(16_384);
    profile.max_supported_output_tokens = Some(4_096);
    profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
    profile.validate()?;
    let provider = CountingSuccessProvider(Mutex::new(0));
    let strategy = FinalizeFailsOnceStrategy(Mutex::new(false));
    let input = serde_json::json!({"source": "small"});
    let operation_id = Uuid::now_v7().to_string();
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let first_events = CollectingEventSink::default();
    let first = engine.execute(AiExecutionRequest {
        vault: &vault,
        operation_id: Some(&operation_id),
        profile: &profile,
        provider: &provider,
        strategy: &strategy,
        input: &input,
        events: &first_events,
        cancellation: None,
        run: AiRunOptions::default(),
    });
    assert!(matches!(first, Err(AiError::Strategy(_))));
    assert_eq!(*provider.0.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?, 1);
    {
        let emitted = first_events
            .0
            .lock()
            .map_err(|_| std::io::Error::other("test event mutex poisoned"))?;
        assert_eq!(
            emitted.iter().filter(|event| event.kind == AiEventKind::OperationFailed).count(),
            1
        );
    }

    let retry_events = CollectingEventSink::default();
    let (result, report) = engine.execute(AiExecutionRequest {
        vault: &vault,
        operation_id: Some(&operation_id),
        profile: &profile,
        provider: &provider,
        strategy: &strategy,
        input: &input,
        events: &retry_events,
        cancellation: None,
        run: AiRunOptions::default(),
    })?;
    assert_eq!(result["final"].as_bool(), Some(true));
    assert_eq!(report.mode, AiExecutionMode::OneShot);
    assert_eq!(report.reused_checkpoints, 1);
    assert_eq!(*provider.0.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?, 1);
    {
        let emitted = retry_events
            .0
            .lock()
            .map_err(|_| std::io::Error::other("test event mutex poisoned"))?;
        assert!(emitted.iter().any(|event| event.kind == AiEventKind::CheckpointReused));
        assert!(emitted.iter().any(|event| event.kind == AiEventKind::OperationCompleted));
        assert!(!emitted.iter().any(|event| event.kind == AiEventKind::OperationFailed));
    }
    Ok(())
}

/// Simule l'arrêt du processus à différents points d'un appel One-Shot,
/// puis vérifie que la reprise n'appelle le fournisseur que si aucune réponse
/// n'a été persistée.
#[derive(Clone, Copy, Debug)]
enum SimulatedCrash {
    /// Résultat validé et opération terminée, checkpoint non écrit.
    AfterCompletionBeforeCheckpoint,
    /// Réponse brute indexée, aucune évaluation locale commencée.
    AfterRawResponse,
    /// Réponse brute écrite sur disque, manifeste non mis à jour.
    AfterRawFileBeforeManifest,
    /// Évaluation locale interrompue pendant la validation.
    DuringValidation,
    /// Appel fournisseur en cours, aucune réponse persistée.
    DuringProviderCall,
}

/// Réécrit le manifeste d'un appel enfant comme si le processus s'était
/// arrêté au point simulé (le checkpoint de l'unité doit déjà être effacé).
fn simulate_crash_in_call(
    call_dir: &std::path::Path,
    crash: SimulatedCrash,
) -> Result<(), Box<dyn std::error::Error>> {
    let manifest_path = call_dir.join("operation.json");
    let mut manifest: Value = serde_json::from_slice(&std::fs::read(&manifest_path)?)?;
    let reset_evaluations = |manifest: &mut Value| -> Result<(), std::io::Error> {
        manifest["evaluations"] = serde_json::json!([]);
        manifest["parsed_result_path"] = Value::Null;
        manifest["validated_result_path"] = Value::Null;
        std::fs::remove_dir_all(call_dir.join("evaluations"))
    };
    let unindex_raw = |manifest: &mut Value| {
        manifest["raw_response_path"] = Value::Null;
        if let Some(attempt) = manifest["attempts"].as_array_mut().and_then(|a| a.last_mut()) {
            attempt["raw_response_path"] = Value::Null;
            attempt["completed_at"] = Value::Null;
        }
    };
    match crash {
        SimulatedCrash::AfterCompletionBeforeCheckpoint => {}
        SimulatedCrash::AfterRawResponse => {
            reset_evaluations(&mut manifest)?;
            manifest["state"] = serde_json::json!("generated");
        }
        SimulatedCrash::AfterRawFileBeforeManifest => {
            reset_evaluations(&mut manifest)?;
            unindex_raw(&mut manifest);
            manifest["state"] = serde_json::json!("generating");
        }
        SimulatedCrash::DuringValidation => {
            manifest["validated_result_path"] = Value::Null;
            if let Some(evaluation) =
                manifest["evaluations"].as_array_mut().and_then(|e| e.last_mut())
            {
                evaluation["validated_result_path"] = Value::Null;
                evaluation["completed_at"] = Value::Null;
            }
            manifest["state"] = serde_json::json!("validating");
        }
        SimulatedCrash::DuringProviderCall => {
            reset_evaluations(&mut manifest)?;
            unindex_raw(&mut manifest);
            std::fs::remove_file(call_dir.join("attempt-1").join("raw-response.json"))?;
            manifest["state"] = serde_json::json!("generating");
        }
    }
    std::fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest)?)?;
    Ok(())
}

/// Un crash survient pendant l'exécution : le manifeste d'opération reste
/// « en cours » et aucun résultat final n'a été écrit.
fn simulate_interrupted_run(
    vault: &Vault,
    operation_id: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let run_dir = vault.root().join("ai").join("runs").join(operation_id);
    let run_path = run_dir.join("run.json");
    let mut run: Value = serde_json::from_slice(&std::fs::read(&run_path)?)?;
    run["state"] = serde_json::json!("running");
    run["report"] = Value::Null;
    std::fs::write(&run_path, serde_json::to_vec_pretty(&run)?)?;
    std::fs::remove_file(run_dir.join("result.json"))?;
    Ok(())
}

fn run_crash_resume_scenario(crash: SimulatedCrash) -> Result<u32, Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
    let mut profile = ProviderProfile::new(
        "finalize-retry-profile".to_owned(),
        crate::ProviderKind::Ollama,
        "test-model".to_owned(),
    );
    profile.max_context_tokens = Some(16_384);
    profile.max_input_tokens = Some(16_384);
    profile.max_supported_output_tokens = Some(4_096);
    profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
    profile.validate()?;
    let provider = CountingSuccessProvider(Mutex::new(0));
    let strategy = FinalizeFailsOnceStrategy(Mutex::new(true));
    let input = serde_json::json!({"source": "small"});
    let operation_id = Uuid::now_v7().to_string();
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    engine.execute(AiExecutionRequest {
        vault: &vault,
        operation_id: Some(&operation_id),
        profile: &profile,
        provider: &provider,
        strategy: &strategy,
        input: &input,
        events: &crate::NoopAiEventSink,
        cancellation: None,
        run: AiRunOptions::default(),
    })?;

    // Effacer le checkpoint puis réécrire le manifeste comme si le processus
    // s'était arrêté au point simulé.
    std::fs::remove_dir_all(vault.root().join("ai").join("checkpoints").join(&operation_id))?;
    let store = AiOperationStore::open(&vault);
    let call = store
        .list()?
        .into_iter()
        .find(|record| record.run_id.as_deref() == Some(operation_id.as_str()))
        .ok_or("appel enfant introuvable")?;
    let call_dir = vault.root().join("operations").join(&call.operation_id);
    simulate_crash_in_call(&call_dir, crash)?;
    simulate_interrupted_run(&vault, &operation_id)?;

    let events = CollectingEventSink::default();
    let (result, _) = engine.execute(AiExecutionRequest {
        vault: &vault,
        operation_id: Some(&operation_id),
        profile: &profile,
        provider: &provider,
        strategy: &strategy,
        input: &input,
        events: &events,
        cancellation: None,
        run: AiRunOptions::default(),
    })?;
    assert_eq!(result["final"].as_bool(), Some(true), "{crash:?}");
    let reopened = AiOperationStore::open(&vault).inspect(&call.operation_id)?;
    assert_eq!(reopened.record.state, AiOperationState::Completed, "{crash:?}");
    assert!(
        vault.root().join("ai").join("checkpoints").join(&operation_id).is_dir(),
        "{crash:?} : le checkpoint doit être reconstruit"
    );
    // Une troisième exécution sert le résultat de l'opération terminée.
    let calls_after_resume = *provider.0.lock().map_err(|_| std::io::Error::other("mutex"))?;
    let (_, report) = engine.execute(AiExecutionRequest {
        vault: &vault,
        operation_id: Some(&operation_id),
        profile: &profile,
        provider: &provider,
        strategy: &strategy,
        input: &input,
        events: &crate::NoopAiEventSink,
        cancellation: None,
        run: AiRunOptions::default(),
    })?;
    assert!(report.reused_result, "{crash:?}");
    assert_eq!(*provider.0.lock().map_err(|_| std::io::Error::other("mutex"))?, calls_after_resume);
    Ok(calls_after_resume)
}

#[test]
fn resume_after_crash_reuses_persisted_work_without_calling_the_provider()
-> Result<(), Box<dyn std::error::Error>> {
    for crash in [
        SimulatedCrash::AfterCompletionBeforeCheckpoint,
        SimulatedCrash::AfterRawResponse,
        SimulatedCrash::AfterRawFileBeforeManifest,
        SimulatedCrash::DuringValidation,
    ] {
        assert_eq!(
            run_crash_resume_scenario(crash)?,
            1,
            "{crash:?} : aucun nouvel appel fournisseur attendu"
        );
    }
    Ok(())
}

#[test]
fn resume_after_crash_without_persisted_response_calls_the_provider_once_more()
-> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(run_crash_resume_scenario(SimulatedCrash::DuringProviderCall)?, 2);
    Ok(())
}

struct FixedOutputProvider {
    output_text: String,
    calls: Mutex<u32>,
}

impl LlmProvider for FixedOutputProvider {
    fn id(&self) -> &'static str {
        "execution-failure-test-provider"
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            structured_json: true,
            json_schema: false,
            streaming: false,
            max_context_tokens: Some(16_384),
        }
    }

    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        let mut calls =
            self.calls.lock().map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))?;
        *calls = (*calls).saturating_add(1);
        Ok(StructuredResponse {
            provider_id: self.id().to_owned(),
            provider_profile_id: Some("execution-failure-profile".to_owned()),
            model: request.model.clone(),
            output_text: self.output_text.clone(),
            raw_response: Some(r#"{"transport":"preserved"}"#.to_owned()),
            usage: Some(crate::TokenUsage {
                input_tokens: Some(9),
                output_tokens: Some(7),
                total_tokens: Some(16),
                reasoning_tokens: None,
            }),
            finish_reason: Some("stop".to_owned()),
        })
    }

    fn manages_retry_policy(&self) -> bool {
        true
    }
}

fn failure_test_profile() -> Result<ProviderProfile, crate::ProviderConfigError> {
    let mut profile = ProviderProfile::new(
        "execution-failure-profile".to_owned(),
        crate::ProviderKind::Ollama,
        "test-model".to_owned(),
    );
    profile.max_context_tokens = Some(16_384);
    profile.max_input_tokens = Some(16_384);
    profile.max_supported_output_tokens = Some(4_096);
    profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
    profile.validate()?;
    Ok(profile)
}

fn operation_for_run(
    vault: &Vault,
    operation_id: &str,
) -> Result<crate::AiOperationRecord, crate::AiStorageError> {
    AiOperationStore::open(vault)
        .list()?
        .into_iter()
        .find(|record| record.run_id.as_deref() == Some(operation_id))
        .ok_or_else(|| crate::AiStorageError::NotFound {
            entity: "opération IA de test",
            reference: operation_id.to_owned(),
        })
}

#[test]
fn invalid_json_is_persisted_as_a_validation_failure_without_a_checkpoint()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
    let profile = failure_test_profile()?;
    let provider =
        FixedOutputProvider { output_text: r#"{"unfinished":"#.to_owned(), calls: Mutex::new(0) };
    let strategy = EscalationTestStrategy { capability: AiCapability::TextGeneration };
    let input = serde_json::json!({"source": "invalid-json"});
    let operation_id = Uuid::now_v7().to_string();
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let events = CollectingEventSink::default();

    let result = engine.execute(AiExecutionRequest {
        vault: &vault,
        operation_id: Some(&operation_id),
        profile: &profile,
        provider: &provider,
        strategy: &strategy,
        input: &input,
        events: &events,
        cancellation: None,
        run: AiRunOptions::default(),
    });

    assert!(matches!(
        result,
        Err(AiError::Provider(LlmError::InvalidResponse(message)))
            if message.starts_with("JSON de sortie invalide :")
    ));
    assert_eq!(
        *provider.calls.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?,
        1
    );

    let record = operation_for_run(&vault, &operation_id)?;
    assert_eq!(record.state, crate::AiOperationState::ValidationFailed);
    assert_eq!(record.attempts.len(), 1);
    assert_eq!(record.evaluations.len(), 1);
    let evaluation = record
        .evaluations
        .first()
        .ok_or_else(|| std::io::Error::other("évaluation JSON invalide absente"))?;
    assert_eq!(evaluation.error.as_ref().map(|error| error.kind.as_str()), Some("invalid_json"));
    assert!(evaluation.parsed_result_path.is_none());
    assert!(evaluation.validated_result_path.is_none());

    let inspection = AiOperationStore::open(&vault).inspect(&record.operation_id)?;
    assert!(inspection.raw_response.is_some());
    let evaluation_inspection = inspection
        .evaluation_results
        .first()
        .ok_or_else(|| std::io::Error::other("inspection de l'évaluation JSON invalide absente"))?;
    assert!(evaluation_inspection.parsed_result.is_none());
    assert!(evaluation_inspection.validated_result.is_none());

    let emitted =
        events.0.lock().map_err(|_| std::io::Error::other("test event mutex poisoned"))?;
    assert_eq!(
        emitted.iter().filter(|event| event.kind == AiEventKind::OperationFailed).count(),
        1
    );
    assert!(!emitted.iter().any(|event| event.kind == AiEventKind::OperationCompleted));
    Ok(())
}

struct SemanticValidationFailsOnceStrategy(Mutex<bool>);

impl AiOperationStrategy for SemanticValidationFailsOnceStrategy {
    fn operation_type(&self) -> &'static str {
        "semantic_validation_retry_test"
    }

    fn capability(&self) -> AiCapability {
        AiCapability::TextGeneration
    }

    fn semantic_version(&self) -> &'static str {
        "semantic-validation-retry-v1"
    }

    fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
        Ok(AiPromptTemplate {
            prompt_version: "semantic-validation-retry-v1".to_owned(),
            system_prompt: "Return a JSON object.".to_owned(),
            user_prompt: "Return an object with ok=true.".to_owned(),
            response_schema: serde_json::json!({"type": "object"}),
            output_estimation_input: None,
            temperature: 0.0,
        })
    }

    fn map_items(&self, _input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
        Ok(Vec::new())
    }

    fn build_map(&self, _items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
        self.build_one_shot(&Value::Null)
    }

    fn build_reduce(&self, _children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
        self.build_one_shot(&Value::Null)
    }

    fn accept_stage_result(
        &self,
        context: &AiStageContext<'_>,
        value: Value,
    ) -> Result<Value, AiError> {
        if context.kind() != AiStageKind::OneShot
            || value.get("ok").and_then(Value::as_bool) != Some(true)
        {
            return Err(AiError::Strategy("résultat inattendu".to_owned()));
        }
        let mut failed =
            self.0.lock().map_err(|_| AiError::Strategy("test mutex poisoned".to_owned()))?;
        if !*failed {
            *failed = true;
            return Err(AiError::Strategy(
                "validation sémantique refusée api_key=semantic-test-secret".to_owned(),
            ));
        }
        Ok(value)
    }

    fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
        Ok(root.value)
    }
}

#[test]
fn semantic_validation_failure_is_preserved_and_retry_regenerates_without_reusing_invalid_result()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
    let profile = failure_test_profile()?;
    let provider =
        FixedOutputProvider { output_text: r#"{"ok":true}"#.to_owned(), calls: Mutex::new(0) };
    let strategy = SemanticValidationFailsOnceStrategy(Mutex::new(false));
    let input = serde_json::json!({"source": "semantic-validation"});
    let operation_id = Uuid::now_v7().to_string();
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let first_events = CollectingEventSink::default();

    let first = engine.execute(AiExecutionRequest {
        vault: &vault,
        operation_id: Some(&operation_id),
        profile: &profile,
        provider: &provider,
        strategy: &strategy,
        input: &input,
        events: &first_events,
        cancellation: None,
        run: AiRunOptions::default(),
    });
    assert!(matches!(first, Err(AiError::Strategy(_))));
    assert_eq!(
        *provider.calls.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?,
        1
    );

    let failed_record = operation_for_run(&vault, &operation_id)?;
    assert_eq!(failed_record.state, crate::AiOperationState::ValidationFailed);
    let failed_inspection = AiOperationStore::open(&vault).inspect(&failed_record.operation_id)?;
    let failed_evaluation = failed_inspection
        .evaluation_results
        .first()
        .ok_or_else(|| std::io::Error::other("évaluation sémantique absente"))?;
    assert_eq!(
        failed_evaluation.evaluation.error.as_ref().map(|error| error.kind.as_str()),
        Some("semantic_validation")
    );
    assert_eq!(
        failed_evaluation
            .parsed_result
            .as_ref()
            .and_then(|value| value.get("ok"))
            .and_then(Value::as_bool),
        Some(true)
    );
    assert!(failed_evaluation.validated_result.is_none());
    let stored_error = failed_evaluation
        .evaluation
        .error
        .as_ref()
        .ok_or_else(|| std::io::Error::other("erreur sémantique absente"))?;
    assert!(!stored_error.message.contains("semantic-test-secret"));

    let retry_events = CollectingEventSink::default();
    let (result, report) = engine.execute(AiExecutionRequest {
        vault: &vault,
        operation_id: Some(&operation_id),
        profile: &profile,
        provider: &provider,
        strategy: &strategy,
        input: &input,
        events: &retry_events,
        cancellation: None,
        run: AiRunOptions::default(),
    })?;
    assert_eq!(result, serde_json::json!({"ok": true}));
    assert_eq!(report.mode, AiExecutionMode::OneShot);
    assert_eq!(report.reused_checkpoints, 0);
    assert_eq!(
        *provider.calls.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?,
        2,
        "un résultat rejeté sémantiquement ne doit jamais devenir un checkpoint réutilisable",
    );
    let records = AiOperationStore::open(&vault).list()?;
    let run_records: Vec<_> = records
        .into_iter()
        .filter(|record| record.run_id.as_deref() == Some(operation_id.as_str()))
        .collect();
    assert_eq!(run_records.len(), 1, "un même appel logique conserve un seul manifeste stable");
    let retried_record = run_records
        .first()
        .ok_or_else(|| std::io::Error::other("manifeste stable de l'appel IA absent"))?;
    assert_eq!(retried_record.state, crate::AiOperationState::Completed);
    assert_eq!(retried_record.attempts.len(), 2);
    assert_eq!(retried_record.evaluations.len(), 2);
    assert_eq!(
        retried_record
            .evaluations
            .first()
            .and_then(|evaluation| evaluation.error.as_ref())
            .map(|error| error.kind.as_str()),
        Some("semantic_validation"),
    );
    assert!(retried_record.evaluations.last().is_some_and(|evaluation| {
        evaluation.error.is_none() && evaluation.validated_result_path.is_some()
    }));
    assert!(retried_record.execution_identity.is_some());
    {
        let emitted = first_events
            .0
            .lock()
            .map_err(|_| std::io::Error::other("test event mutex poisoned"))?;
        assert_eq!(
            emitted.iter().filter(|event| event.kind == AiEventKind::OperationFailed).count(),
            1
        );
    }
    {
        let emitted = retry_events
            .0
            .lock()
            .map_err(|_| std::io::Error::other("test event mutex poisoned"))?;
        assert!(emitted.iter().any(|event| event.kind == AiEventKind::OperationCompleted));
        assert!(!emitted.iter().any(|event| event.kind == AiEventKind::OperationFailed));
    }
    Ok(())
}

struct ReduceFailsOnceAfterCheckpointProvider {
    map_calls: Mutex<u32>,
    reduce_calls: Mutex<u32>,
    failed_once: Mutex<bool>,
    reduce_group_sizes: Mutex<Vec<usize>>,
}

impl LlmProvider for ReduceFailsOnceAfterCheckpointProvider {
    fn id(&self) -> &'static str {
        "reduce-resume-test-provider"
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            structured_json: true,
            json_schema: false,
            streaming: false,
            max_context_tokens: Some(16_384),
        }
    }

    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        let output_text = match request.prompt_version.as_str() {
            "reduce-resume-map-v1" => {
                let mut calls = self
                    .map_calls
                    .lock()
                    .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))?;
                *calls = (*calls).saturating_add(1);
                r#"{"mapped":true}"#.to_owned()
            }
            "reduce-resume-reduce-v1" => {
                let payload: Value = serde_json::from_str(&request.user_prompt)
                    .map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
                let group_size = payload["children"].as_array().map_or(0, Vec::len);
                self.reduce_group_sizes
                    .lock()
                    .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))?
                    .push(group_size);
                let reduce_call = {
                    let mut calls = self
                        .reduce_calls
                        .lock()
                        .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))?;
                    *calls = (*calls).saturating_add(1);
                    *calls
                };
                if reduce_call == 2 {
                    let mut failed = self
                        .failed_once
                        .lock()
                        .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))?;
                    if !*failed {
                        *failed = true;
                        return Err(LlmError::Transport(
                            "synthetic reduce interruption after first group".to_owned(),
                        ));
                    }
                }
                serde_json::json!({
                    "reduced": true,
                    "children": group_size,
                })
                .to_string()
            }
            other => {
                return Err(LlmError::InvalidRequest(format!(
                    "prompt de test inattendu : {other}"
                )));
            }
        };

        Ok(StructuredResponse {
            provider_id: self.id().to_owned(),
            provider_profile_id: Some("reduce-resume-profile".to_owned()),
            model: request.model.clone(),
            output_text,
            raw_response: Some(r#"{"transport":"ok"}"#.to_owned()),
            usage: None,
            finish_reason: Some("stop".to_owned()),
        })
    }

    fn manages_retry_policy(&self) -> bool {
        true
    }
}

struct ReduceResumeStrategy;

impl AiOperationStrategy for ReduceResumeStrategy {
    fn operation_type(&self) -> &'static str {
        "reduce_resume_failure_test"
    }

    fn capability(&self) -> AiCapability {
        AiCapability::TextGeneration
    }

    fn semantic_version(&self) -> &'static str {
        "reduce-resume-v1"
    }

    fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
        Ok(AiPromptTemplate {
            prompt_version: "reduce-resume-one-shot-v1".to_owned(),
            system_prompt: "Return a concise JSON result.".to_owned(),
            user_prompt: "source ".repeat(20_000),
            response_schema: serde_json::json!({"type": "object"}),
            output_estimation_input: None,
            temperature: 0.0,
        })
    }

    fn map_items(&self, _input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
        Ok((0..12)
            .map(|index| AiWorkItem {
                id: format!("reduce-source-{index:02}"),
                payload: serde_json::json!({"content": "x".repeat(7_000)}),
                provenance: Value::Null,
            })
            .collect())
    }

    fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
        Ok(AiPromptTemplate {
            prompt_version: "reduce-resume-map-v1".to_owned(),
            system_prompt: "Map the supplied source items.".to_owned(),
            user_prompt: serde_json::to_string(items)
                .map_err(|error| AiError::Strategy(error.to_string()))?,
            response_schema: serde_json::json!({"type": "object"}),
            output_estimation_input: None,
            temperature: 0.0,
        })
    }

    fn build_reduce(&self, children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
        Ok(AiPromptTemplate {
            prompt_version: "reduce-resume-reduce-v1".to_owned(),
            system_prompt: "Reduce the supplied mapped children.".to_owned(),
            user_prompt: serde_json::json!({"children": children}).to_string(),
            response_schema: serde_json::json!({"type": "object"}),
            output_estimation_input: None,
            temperature: 0.0,
        })
    }

    fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
        Ok(root.value)
    }
}

fn reduce_resume_profile() -> Result<ProviderProfile, Box<dyn std::error::Error>> {
    let mut profile = ProviderProfile::new(
        "reduce-resume-profile".to_owned(),
        crate::ProviderKind::Ollama,
        "test-model".to_owned(),
    );
    profile.max_context_tokens = Some(16_384);
    profile.max_input_tokens = Some(4_096);
    profile.max_supported_output_tokens = Some(4_096);
    profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
    profile.token_budget_ratios.map_input_context_divisor = 1;
    profile.token_budget_ratios.map_output_capacity_divisor = 4;
    profile.token_budget_ratios.reduce_input_context_divisor = 4;
    profile.token_budget_ratios.reduce_fan_in_multiplier = 32;
    profile.token_budget_ratios.reduce_fan_in_divisor = 1;
    profile.model_contract.output_estimation.expected_output_percent_of_input = 15;
    profile.validate()?;
    Ok(profile)
}

fn stage_calls(
    provider: &ReduceFailsOnceAfterCheckpointProvider,
) -> Result<(u32, u32), std::io::Error> {
    let poisoned = |_| std::io::Error::other("test mutex poisoned");
    Ok((
        *provider.map_calls.lock().map_err(poisoned)?,
        *provider.reduce_calls.lock().map_err(poisoned)?,
    ))
}

/// Simule un crash sur un appel précis d'une opération Map-Reduce déjà
/// exécutée (12 Map, Reduce [8, 4] puis racine [2]) et retourne le nombre
/// d'appels fournisseur (Map, Reduce) supplémentaires lors de la reprise.
fn run_map_reduce_crash_scenario(
    crash: SimulatedCrash,
    target_stage: &str,
) -> Result<(u32, u32), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
    let profile = reduce_resume_profile()?;
    let strategy = ReduceResumeStrategy;
    let input = serde_json::json!({"source": "large"});
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    // `failed_once = true` : ce fournisseur ne simule ici aucune panne réseau.
    let provider = ReduceFailsOnceAfterCheckpointProvider {
        map_calls: Mutex::new(0),
        reduce_calls: Mutex::new(0),
        failed_once: Mutex::new(true),
        reduce_group_sizes: Mutex::new(Vec::new()),
    };
    let operation_id = Uuid::now_v7().to_string();
    let request = || AiExecutionRequest {
        vault: &vault,
        operation_id: Some(&operation_id),
        profile: &profile,
        provider: &provider,
        strategy: &strategy,
        input: &input,
        events: &crate::NoopAiEventSink,
        cancellation: None,
        run: AiRunOptions::default(),
    };
    let (expected, _) = engine.execute(request())?;
    assert_eq!(stage_calls(&provider)?, (12, 3));

    // Appel ciblé : premier appel (ordre stable des unit_id) de l'étape visée.
    let store = AiOperationStore::open(&vault);
    let mut calls: Vec<_> = store
        .list()?
        .into_iter()
        .filter_map(|record| {
            let identity = record.execution_identity.clone()?;
            (identity.run_id == operation_id && identity.stage == target_stage)
                .then_some((identity.unit_id, record.operation_id))
        })
        .collect();
    calls.sort();
    let (unit_id, call_id) = calls.into_iter().next().ok_or("appel ciblé introuvable")?;

    // Effacer uniquement le checkpoint de cette unité.
    let stage_dir =
        vault.root().join("ai").join("checkpoints").join(&operation_id).join(target_stage);
    let mut removed = 0;
    for entry in std::fs::read_dir(&stage_dir)? {
        let path = entry?.path();
        let checkpoint: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        if checkpoint["checkpoint_key"].as_str() == Some(unit_id.as_str()) {
            std::fs::remove_file(&path)?;
            removed += 1;
        }
    }
    assert_eq!(removed, 1, "{target_stage}/{crash:?} : checkpoint de l'unité introuvable");
    simulate_crash_in_call(&vault.root().join("operations").join(&call_id), crash)?;
    simulate_interrupted_run(&vault, &operation_id)?;

    let before = stage_calls(&provider)?;
    let (result, report) = engine.execute(request())?;
    let after = stage_calls(&provider)?;
    assert_eq!(result, expected, "{target_stage}/{crash:?} : résultat différent après reprise");
    assert_eq!(report.reused_checkpoints, 14, "{target_stage}/{crash:?}");
    let reopened = AiOperationStore::open(&vault).inspect(&call_id)?;
    assert_eq!(reopened.record.state, AiOperationState::Completed, "{target_stage}/{crash:?}");

    // Troisième exécution : le résultat final est servi, aucun appel.
    let (_, report) = engine.execute(request())?;
    assert!(report.reused_result, "{target_stage}/{crash:?}");
    assert_eq!(stage_calls(&provider)?, after);
    Ok((after.0 - before.0, after.1 - before.1))
}

#[test]
fn map_and_reduce_resume_after_crash_without_redundant_provider_calls()
-> Result<(), Box<dyn std::error::Error>> {
    for target_stage in ["map", "reduce-0001", "reduce-0002"] {
        for crash in [
            SimulatedCrash::AfterCompletionBeforeCheckpoint,
            SimulatedCrash::AfterRawResponse,
            SimulatedCrash::AfterRawFileBeforeManifest,
            SimulatedCrash::DuringValidation,
        ] {
            assert_eq!(
                run_map_reduce_crash_scenario(crash, target_stage)?,
                (0, 0),
                "{target_stage}/{crash:?} : aucun nouvel appel fournisseur attendu"
            );
        }
        let expected = if target_stage == "map" { (1, 0) } else { (0, 1) };
        assert_eq!(
            run_map_reduce_crash_scenario(SimulatedCrash::DuringProviderCall, target_stage)?,
            expected,
            "{target_stage} : seule l'unité interrompue doit être rappelée"
        );
    }
    Ok(())
}

#[test]
fn reduce_failure_after_a_checkpoint_reuses_the_successful_group_on_resume()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
    let mut profile = ProviderProfile::new(
        "reduce-resume-profile".to_owned(),
        crate::ProviderKind::Ollama,
        "test-model".to_owned(),
    );
    profile.max_context_tokens = Some(16_384);
    profile.max_input_tokens = Some(4_096);
    profile.max_supported_output_tokens = Some(4_096);
    profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
    profile.token_budget_ratios.map_input_context_divisor = 1;
    profile.token_budget_ratios.map_output_capacity_divisor = 4;
    profile.token_budget_ratios.reduce_input_context_divisor = 4;
    profile.token_budget_ratios.reduce_fan_in_multiplier = 32;
    profile.token_budget_ratios.reduce_fan_in_divisor = 1;
    profile.model_contract.output_estimation.expected_output_percent_of_input = 15;
    profile.validate()?;
    let strategy = ReduceResumeStrategy;
    let input = serde_json::json!({"source": "large"});
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let map_batches = engine.pack_map_items(
        &profile,
        &strategy,
        &strategy.map_items(&input)?,
        profile.token_budgets()?.map_input_tokens,
        profile.token_budgets()?.map_output_tokens,
    )?;
    assert_eq!(map_batches.len(), 12, "chaque source doit devenir une unité Map indépendante");
    assert_eq!(profile.token_budgets()?.reduce_max_children, 8);

    let provider = ReduceFailsOnceAfterCheckpointProvider {
        map_calls: Mutex::new(0),
        reduce_calls: Mutex::new(0),
        failed_once: Mutex::new(false),
        reduce_group_sizes: Mutex::new(Vec::new()),
    };
    let operation_id = Uuid::now_v7().to_string();
    let first_events = CollectingEventSink::default();
    let first = engine.execute(AiExecutionRequest {
        vault: &vault,
        operation_id: Some(&operation_id),
        profile: &profile,
        provider: &provider,
        strategy: &strategy,
        input: &input,
        events: &first_events,
        cancellation: None,
        run: AiRunOptions::default(),
    });
    assert!(matches!(first, Err(AiError::Provider(LlmError::Transport(_)))));
    assert_eq!(
        *provider.map_calls.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?,
        12
    );
    assert_eq!(
        *provider.reduce_calls.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?,
        2
    );
    let first_record = operation_for_run(&vault, &operation_id)?;
    assert_eq!(first_record.state, crate::AiOperationState::Failed);
    {
        let emitted = first_events
            .0
            .lock()
            .map_err(|_| std::io::Error::other("test event mutex poisoned"))?;
        assert_eq!(
            emitted.iter().filter(|event| event.kind == AiEventKind::OperationFailed).count(),
            1
        );
        assert!(!emitted.iter().any(|event| event.kind == AiEventKind::OperationCompleted));
    }

    let retry_events = CollectingEventSink::default();
    let (result, report) = engine.execute(AiExecutionRequest {
        vault: &vault,
        operation_id: Some(&operation_id),
        profile: &profile,
        provider: &provider,
        strategy: &strategy,
        input: &input,
        events: &retry_events,
        cancellation: None,
        run: AiRunOptions::default(),
    })?;
    assert_eq!(result["reduced"].as_bool(), Some(true));
    assert_eq!(report.mode, AiExecutionMode::MapReduce);
    assert_eq!(report.map_units, 12);
    assert_eq!(report.reduce_levels, 2);
    assert_eq!(report.reused_checkpoints, 13);
    assert_eq!(
        *provider.map_calls.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?,
        12,
        "les checkpoints Map doivent tous être réutilisés après l'échec Reduce",
    );
    assert_eq!(
        *provider.reduce_calls.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?,
        4,
        "le premier groupe Reduce checkpointé ne doit pas être recalculé",
    );
    assert_eq!(
        *provider
            .reduce_group_sizes
            .lock()
            .map_err(|_| std::io::Error::other("test mutex poisoned"))?,
        vec![8, 4, 4, 2]
    );
    {
        let emitted = retry_events
            .0
            .lock()
            .map_err(|_| std::io::Error::other("test event mutex poisoned"))?;
        assert!(emitted.iter().any(|event| {
            event.kind == AiEventKind::CheckpointReused
                && event.stage.as_deref() == Some("reduce-0001")
                && event.unit_id.as_deref().is_some_and(|unit| unit.starts_with("reduce-0001-"))
        }));
        assert!(emitted.iter().any(|event| event.kind == AiEventKind::OperationCompleted));
        assert!(!emitted.iter().any(|event| event.kind == AiEventKind::OperationFailed));
    }
    Ok(())
}
