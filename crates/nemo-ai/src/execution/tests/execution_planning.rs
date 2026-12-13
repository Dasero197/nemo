//! Tests du moteur d'exécution : execution planning.
use std::sync::Mutex;

use super::*;
use crate::ProviderCapabilities;

#[derive(Default)]
struct PlanningProvider {
    requests: Mutex<Vec<String>>,
    structured_json: bool,
    json_schema: bool,
    structured_output_mode: Option<crate::ProviderStructuredOutputMode>,
    max_context_tokens: Option<u32>,
}

impl LlmProvider for PlanningProvider {
    fn id(&self) -> &'static str {
        "planning-provider"
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            structured_json: self.structured_json,
            json_schema: self.json_schema,
            streaming: false,
            max_context_tokens: self.max_context_tokens,
        }
    }

    fn structured_output_mode(&self) -> Option<crate::ProviderStructuredOutputMode> {
        self.structured_output_mode
    }

    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        self.requests
            .lock()
            .map_err(|_| LlmError::Provider("test mutex poisoned".to_owned()))?
            .push(request.prompt_version.clone());
        Ok(StructuredResponse {
            provider_id: self.id().to_owned(),
            provider_profile_id: Some("planning-profile".to_owned()),
            model: request.model.clone(),
            output_text: r#"{"ok":true}"#.to_owned(),
            raw_response: Some(r#"{"ok":true}"#.to_owned()),
            usage: None,
            finish_reason: Some("stop".to_owned()),
        })
    }

    fn manages_retry_policy(&self) -> bool {
        true
    }
}

struct ModeSelectionStrategy {
    one_shot_source: String,
}

impl AiOperationStrategy for ModeSelectionStrategy {
    fn operation_type(&self) -> &'static str {
        "mode_selection_test"
    }

    fn capability(&self) -> AiCapability {
        AiCapability::TextGeneration
    }

    fn semantic_version(&self) -> &'static str {
        "mode-selection-v1"
    }

    fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
        Ok(AiPromptTemplate {
            prompt_version: "one-shot".to_owned(),
            system_prompt: "Return a JSON object.".to_owned(),
            user_prompt: format!("Analyse la source suivante : {}", self.one_shot_source),
            response_schema: serde_json::json!({"type": "object"}),
            output_estimation_input: Some(self.one_shot_source.clone()),
            temperature: 0.0,
        })
    }

    fn map_items(&self, _input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
        Ok(vec![
            AiWorkItem {
                id: "source-a".to_owned(),
                payload: serde_json::json!({"content": "first small part"}),
                provenance: Value::Null,
            },
            AiWorkItem {
                id: "source-b".to_owned(),
                payload: serde_json::json!({"content": "second small part"}),
                provenance: Value::Null,
            },
        ])
    }

    fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
        Ok(AiPromptTemplate {
            prompt_version: "map".to_owned(),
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
            prompt_version: "reduce".to_owned(),
            system_prompt: "Reduce the mapped results.".to_owned(),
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

fn profile() -> Result<ProviderProfile, AiError> {
    let mut profile = ProviderProfile::new(
        "planning-profile".to_owned(),
        crate::ProviderKind::Ollama,
        "test-model".to_owned(),
    );
    profile.max_context_tokens = Some(16_384);
    profile.max_input_tokens = Some(16_384);
    profile.max_supported_output_tokens = Some(4_096);
    profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
    profile.token_budget_ratios.single_shot_input_context_divisor = 1;
    profile.token_budget_ratios.single_shot_output_compression_divisor = 1;
    profile.model_contract.output_estimation.expected_output_percent_of_input = 0;
    profile.validate().map_err(|error| AiError::Configuration(error.to_string()))?;
    Ok(profile)
}

#[test]
fn empty_output_estimation_input_falls_back_to_the_rendered_user_prompt() {
    let template = AiPromptTemplate {
        prompt_version: "test".to_owned(),
        system_prompt: String::new(),
        user_prompt: "rendered source".to_owned(),
        response_schema: serde_json::json!({"type": "object"}),
        output_estimation_input: Some("  ".to_owned()),
        temperature: 0.0,
    };

    assert_eq!(output_estimation_input(&template), "rendered source");
}

#[test]
fn one_shot_decision_requires_both_input_and_expected_output_budgets()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
    let profile = profile()?;
    let budgets = profile.token_budgets()?;
    let provider = PlanningProvider {
        requests: Mutex::new(Vec::new()),
        structured_json: true,
        json_schema: false,
        structured_output_mode: Some(crate::ProviderStructuredOutputMode::JsonObject),
        max_context_tokens: Some(16_384),
    };
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let input = serde_json::json!({"source": "planning"});

    for (source_size, expected_mode) in
        [(1_200_usize, AiExecutionMode::OneShot), (8_000_usize, AiExecutionMode::MapReduce)]
    {
        let strategy = ModeSelectionStrategy { one_shot_source: "x".repeat(source_size) };
        let operation_id = Uuid::now_v7().to_string();
        let events = CollectingEventSink::default();
        let (_, report) = engine.execute(AiExecutionRequest {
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
        assert_eq!(report.mode, expected_mode);
        assert!(budgets.single_shot_input_tokens > 0);
        assert!(budgets.single_shot_output_tokens > 0);
        let mut requests =
            provider.requests.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?;
        let observed_prompts = std::mem::take(&mut *requests);
        match expected_mode {
            AiExecutionMode::OneShot => {
                assert_eq!(observed_prompts, vec!["one-shot"]);
            }
            AiExecutionMode::MapReduce => {
                assert!(observed_prompts.iter().any(|prompt| prompt == "map"));
                // Les deux petites unités métier tiennent dans un seul lot Map :
                // le moteur n'a qu'un résultat Map et ne doit pas lancer un Reduce
                // artificiel sur un enfant unique. Ce test porte sur le choix du
                // chemin MapReduce lorsque le budget de sortie One-Shot est dépassé.
                assert_eq!(report.map_units, 1);
                assert_eq!(report.reduce_levels, 0);
                assert!(!observed_prompts.iter().any(|prompt| prompt == "reduce"));
                assert!(!observed_prompts.iter().any(|prompt| prompt == "one-shot"));
            }
        }
    }
    Ok(())
}

#[test]
fn map_batching_accounts_for_strategy_supplied_overlap_and_expected_output() -> Result<(), AiError>
{
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let mut profile = profile()?;
    profile.token_budget_ratios.map_input_context_divisor = 1;
    profile.token_budget_ratios.map_output_capacity_divisor = 4;
    profile.model_contract.output_estimation.expected_output_percent_of_input = 100;
    profile.validate().map_err(|error| AiError::Configuration(error.to_string()))?;
    let strategy = ModeSelectionStrategy { one_shot_source: String::new() };
    let items = ["first", "second"]
        .into_iter()
        .map(|id| AiWorkItem {
            id: id.to_owned(),
            payload: serde_json::json!({"content": "n".repeat(800)}),
            // L'overlap sémantique est produit par la stratégie ; il fait
            // partie de l'unité sérialisée et du prompt réellement mesuré.
            provenance: serde_json::json!({"overlap_context": "p".repeat(400)}),
        })
        .collect::<Vec<_>>();
    let budgets =
        profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
    let batches = engine.pack_map_items(
        &profile,
        &strategy,
        &items,
        budgets.map_input_tokens,
        budgets.map_output_tokens,
    )?;
    assert_eq!(batches.len(), 2);
    assert!(batches.iter().all(|batch| batch.len() == 1));
    Ok(())
}

#[test]
fn reduce_grouping_accounts_for_expected_output_budget() -> Result<(), AiError> {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let mut profile = profile()?;
    profile.token_budget_ratios.reduce_output_capacity_divisor = 3;
    profile.model_contract.output_estimation.expected_output_percent_of_input = 100;
    profile.validate().map_err(|error| AiError::Configuration(error.to_string()))?;
    let strategy = ModeSelectionStrategy { one_shot_source: String::new() };
    let children = (0..3)
        .map(|index| AiStageResult {
            id: format!("child-{index}"),
            value: serde_json::json!({"summary": "r".repeat(1_100)}),
        })
        .collect::<Vec<_>>();
    let budgets =
        profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
    let groups = engine.pack_reduce_children(
        &profile,
        &strategy,
        &children,
        budgets.reduce_input_tokens,
        budgets.reduce_output_tokens,
        8,
    )?;
    assert_eq!(groups.iter().map(Vec::len).collect::<Vec<_>>(), vec![2, 1]);
    Ok(())
}

#[test]
fn reduce_level_falls_back_to_the_safe_model_window_when_no_pair_fits() -> Result<(), AiError> {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let profile = profile()?;
    let strategy = ModeSelectionStrategy { one_shot_source: String::new() };
    let budgets =
        profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
    let safe_input = crate::adaptive::BudgetEngine::usable(&profile)
        .map_err(AiError::Configuration)?
        .safe_input_tokens;
    assert!(safe_input > budgets.reduce_input_tokens);
    // Cherche une taille où chaque résultat tient seul au budget nominal,
    // mais pas deux ensemble (la tokenisation exacte dépend du profil).
    let make = |chars: usize| {
        (0..3)
            .map(|index| AiStageResult {
                id: format!("child-{index}"),
                value: serde_json::json!({"summary": "r".repeat(chars)}),
            })
            .collect::<Vec<_>>()
    };
    let mut children = Vec::new();
    let mut chars = 256_usize;
    while chars < 4_000_000 {
        let candidate = make(chars);
        if let Ok(groups) = engine.pack_reduce_children(
            &profile,
            &strategy,
            &candidate,
            budgets.reduce_input_tokens,
            budgets.reduce_output_tokens,
            8,
        ) {
            if groups.len() == 3 {
                children = candidate;
                break;
            }
        } else {
            break;
        }
        chars = chars * 9 / 8;
    }
    assert_eq!(children.len(), 3, "taille de test introuvable");
    let relaxed = engine.pack_reduce_level(
        &profile,
        &strategy,
        &children,
        budgets.reduce_input_tokens,
        budgets.reduce_output_tokens,
        8,
    )?;
    assert!(
        relaxed.len() < children.len(),
        "{:?}",
        relaxed.iter().map(Vec::len).collect::<Vec<_>>()
    );
    Ok(())
}

#[test]
fn reduce_level_survives_a_result_too_large_for_the_nominal_budget()
-> Result<(), Box<dyn std::error::Error>> {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let profile = profile()?;
    let strategy = ModeSelectionStrategy { one_shot_source: String::new() };
    let budgets =
        profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
    let make = |chars: usize| {
        (0..2)
            .map(|index| AiStageResult {
                id: format!("reduce-0002-{index}"),
                value: serde_json::json!({"summary": "r".repeat(chars)}),
            })
            .collect::<Vec<_>>()
    };
    // Plus petite taille où un résultat ne tient plus seul au budget nominal
    // (cas d'un digest détaillé et enrichi au niveau Reduce 3).
    let mut chars = 256_usize;
    let children = loop {
        let candidate = make(chars);
        let strict = engine.pack_reduce_children(
            &profile,
            &strategy,
            &candidate,
            budgets.reduce_input_tokens,
            budgets.reduce_output_tokens,
            8,
        );
        if matches!(strict, Err(AiError::CannotReduce(_))) {
            break candidate;
        }
        assert!(chars < 4_000_000, "taille de test introuvable");
        chars = chars * 9 / 8;
    };
    let groups = engine.pack_reduce_level(
        &profile,
        &strategy,
        &children,
        budgets.reduce_input_tokens,
        budgets.reduce_output_tokens,
        8,
    )?;
    assert_eq!(groups.iter().map(Vec::len).sum::<usize>(), 2);
    Ok(())
}

#[test]
fn reduce_level_relaxes_the_output_budget_when_the_reduce_barely_compresses()
-> Result<(), Box<dyn std::error::Error>> {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let mut profile = profile()?;
    // Calibration observée sur un digest détaillé : la Reduce rend ~90 % de
    // ce qu'elle reçoit, la sortie attendue devient la contrainte qui bloque.
    profile.model_contract.output_estimation.expected_output_percent_of_input = 90;
    let strategy = ModeSelectionStrategy { one_shot_source: String::new() };
    let budgets =
        profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
    let make = |chars: usize| {
        (0..2)
            .map(|index| AiStageResult {
                id: format!("reduce-0002-{index}"),
                value: serde_json::json!({"summary": "r".repeat(chars)}),
            })
            .collect::<Vec<_>>()
    };
    let mut chars = 64_usize;
    let children = loop {
        let candidate = make(chars);
        let merged = engine
            .pack_reduce_children(
                &profile,
                &strategy,
                &candidate,
                budgets.reduce_input_tokens,
                budgets.reduce_output_tokens,
                8,
            )
            .is_ok_and(|groups| groups.len() == 1);
        if !merged {
            break candidate;
        }
        assert!(chars < 4_000_000, "taille de test introuvable");
        chars = chars * 9 / 8;
    };
    let groups = engine.pack_reduce_level(
        &profile,
        &strategy,
        &children,
        budgets.reduce_input_tokens,
        budgets.reduce_output_tokens,
        8,
    )?;
    assert_eq!(groups.len(), 1, "{:?}", groups.iter().map(Vec::len).collect::<Vec<_>>());
    Ok(())
}

#[test]
fn output_learning_starts_later_units_at_the_observed_need() {
    let learning = OutputLearning::default();
    assert_eq!(learning.starting_budget("map", 3_419, 27_352), 3_419);
    let usage = crate::TokenUsage {
        input_tokens: Some(6_000),
        // Sortie visible (4 895) et raisonnement (3 838) : les adaptateurs
        // rendent une sortie qui inclut déjà le raisonnement.
        output_tokens: Some(8_733),
        total_tokens: None,
        reasoning_tokens: Some(3_838),
    };
    learning.record("map", 13_676, Some(&usage));
    // 8 733 × 1,25 = 10 916, sous la réservation qui a suffi.
    assert_eq!(learning.starting_budget("map", 3_419, 27_352), 10_916);
    assert_eq!(learning.starting_budget("map", 3_419, 8_000), 8_000, "plafond respecté");
    assert_eq!(learning.starting_budget("map", 12_000, 27_352), 12_000, "jamais en dessous");
    assert_eq!(learning.starting_budget("reduce-0002", 5_000, 27_352), 5_000);
    learning.record("map", 6_838, None);
    assert_eq!(
        learning.starting_budget("map", 3_419, 27_352),
        10_916,
        "sans usage, rien n'est appris"
    );
}

#[test]
fn output_learning_resumes_from_validated_checkpoints() {
    let checkpoint = |stage: &str, version: &str, output: u64| crate::checkpoints::AiCheckpoint {
        schema_version: 1,
        operation_id: "operation".to_owned(),
        stage: stage.to_owned(),
        checkpoint_key: "unit-0001".to_owned(),
        input_fingerprint: "input".to_owned(),
        semantic_version: version.to_owned(),
        request_fingerprint: "request".to_owned(),
        provider_profile_id: "profile".to_owned(),
        model: "model".to_owned(),
        result: serde_json::json!({}),
        created_at: chrono::Utc::now(),
        call_id: None,
        prompt_version: None,
        response_schema_fingerprint: None,
        usage: Some(crate::TokenUsage {
            input_tokens: Some(6_000),
            output_tokens: Some(output),
            total_tokens: None,
            reasoning_tokens: None,
        }),
    };
    let learning = OutputLearning::default();
    learning.seed(&[checkpoint("map", "v2", 8_000), checkpoint("map", "v1", 20_000)], "v2");
    assert_eq!(learning.starting_budget("map", 3_419, 27_352), 10_000);
    assert_eq!(learning.starting_budget("reduce-0001", 3_419, 27_352), 3_419);
}

#[test]
fn execution_rejects_missing_structured_json_or_incompatible_declared_mode_before_network_access()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
    let profile = profile()?;
    let provider = PlanningProvider {
        requests: Mutex::new(Vec::new()),
        structured_json: false,
        json_schema: false,
        structured_output_mode: None,
        max_context_tokens: Some(16_384),
    };
    let strategy = ModeSelectionStrategy { one_shot_source: "short source".to_owned() };
    let operation_id = Uuid::now_v7().to_string();
    let events = CollectingEventSink::default();
    let result =
        AiExecutionEngine::new(ProviderRuntimeManager::new()).execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &provider,
            strategy: &strategy,
            input: &serde_json::json!({}),
            events: &events,
            cancellation: None,
            run: AiRunOptions::default(),
        });
    assert!(matches!(result, Err(AiError::Provider(LlmError::Unsupported(_)))));
    let requests =
        provider.requests.lock().map_err(|_| std::io::Error::other("test mutex poisoned"))?;
    assert!(requests.is_empty());
    drop(requests);

    let schema_provider = PlanningProvider {
        requests: Mutex::new(Vec::new()),
        structured_json: true,
        json_schema: true,
        structured_output_mode: Some(crate::ProviderStructuredOutputMode::JsonSchema),
        max_context_tokens: Some(16_384),
    };
    let schema_result =
        AiExecutionEngine::new(ProviderRuntimeManager::new()).execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &schema_provider,
            strategy: &strategy,
            input: &serde_json::json!({}),
            events: &events,
            cancellation: None,
            run: AiRunOptions::default(),
        });
    assert!(matches!(schema_result, Err(AiError::Provider(LlmError::InvalidRequest(_)))));
    assert!(
        schema_provider
            .requests
            .lock()
            .map_err(|_| std::io::Error::other("test mutex poisoned"))?
            .is_empty()
    );

    let limited_context_provider = PlanningProvider {
        requests: Mutex::new(Vec::new()),
        structured_json: true,
        json_schema: false,
        structured_output_mode: Some(crate::ProviderStructuredOutputMode::JsonObject),
        max_context_tokens: Some(4_096),
    };
    let context_result =
        AiExecutionEngine::new(ProviderRuntimeManager::new()).execute(AiExecutionRequest {
            vault: &vault,
            operation_id: Some(&operation_id),
            profile: &profile,
            provider: &limited_context_provider,
            strategy: &strategy,
            input: &serde_json::json!({}),
            events: &events,
            cancellation: None,
            run: AiRunOptions::default(),
        });
    assert!(matches!(context_result, Err(AiError::Provider(LlmError::Unsupported(_)))));
    assert!(
        limited_context_provider
            .requests
            .lock()
            .map_err(|_| std::io::Error::other("test mutex poisoned"))?
            .is_empty()
    );
    Ok(())
}
