//! Tests du moteur d'exécution : map packing.
use super::*;

#[derive(Clone, Copy)]
enum SplitBehavior {
    NoProgress,
    Progress,
}

struct PackingStrategy {
    split_behavior: Option<SplitBehavior>,
    /// Taille (en caractères) d'instructions système fixes ajoutées à chaque unité.
    fixed_instructions: usize,
}

impl AiOperationStrategy for PackingStrategy {
    fn operation_type(&self) -> &'static str {
        "map_packing_test"
    }
    fn capability(&self) -> AiCapability {
        AiCapability::TextGeneration
    }
    fn semantic_version(&self) -> &'static str {
        "map-packing-v1"
    }

    fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
        Ok(template("one-shot", "small input"))
    }

    fn map_items(&self, _input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
        Ok(Vec::new())
    }

    fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
        let user_prompt =
            serde_json::to_string(items).map_err(|error| AiError::Strategy(error.to_string()))?;
        let mut map_template = template("map", &user_prompt);
        if self.fixed_instructions > 0 {
            map_template.system_prompt = "consigne ".repeat(self.fixed_instructions / 9);
        }
        Ok(map_template)
    }

    fn build_reduce(&self, children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
        let user_prompt = serde_json::to_string(children)
            .map_err(|error| AiError::Strategy(error.to_string()))?;
        Ok(template("reduce", &user_prompt))
    }

    fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
        Ok(root.value)
    }

    fn split_oversized_item(&self, item: &AiWorkItem) -> Result<Option<Vec<AiWorkItem>>, AiError> {
        match self.split_behavior {
            None => Ok(None),
            Some(SplitBehavior::NoProgress) => Ok(Some(vec![
                AiWorkItem {
                    id: "child-a".to_owned(),
                    payload: item.payload.clone(),
                    provenance: item.provenance.clone(),
                },
                AiWorkItem {
                    id: "child-b".to_owned(),
                    payload: item.payload.clone(),
                    provenance: item.provenance.clone(),
                },
            ])),
            Some(SplitBehavior::Progress) => Ok(Some(vec![
                AiWorkItem {
                    id: "child-a".to_owned(),
                    payload: serde_json::json!({"content": "x".repeat(1_000)}),
                    provenance: Value::Null,
                },
                AiWorkItem {
                    id: "child-b".to_owned(),
                    payload: serde_json::json!({"content": "y".repeat(1_000)}),
                    provenance: Value::Null,
                },
            ])),
        }
    }
}

fn template(version: &str, prompt: &str) -> AiPromptTemplate {
    AiPromptTemplate {
        prompt_version: version.to_owned(),
        system_prompt: "Return a JSON object.".to_owned(),
        user_prompt: prompt.to_owned(),
        response_schema: serde_json::json!({"type": "object"}),
        output_estimation_input: None,
        temperature: 0.0,
    }
}

fn profile() -> ProviderProfile {
    let mut profile = ProviderProfile::new(
        "map-packing-profile".to_owned(),
        crate::ProviderKind::Ollama,
        "test-model".to_owned(),
    );
    profile.max_context_tokens = Some(16_384);
    profile.max_input_tokens = Some(16_384);
    profile.max_supported_output_tokens = Some(4_096);
    profile
}

fn oversized_item(id: &str) -> AiWorkItem {
    AiWorkItem {
        id: id.to_owned(),
        payload: serde_json::json!({"content": "x".repeat(40_000)}),
        provenance: Value::Null,
    }
}

/// Stratégie dont la sortie reprend presque toute l'entrée.
struct FloorStrategy(PackingStrategy, u8);

impl AiOperationStrategy for FloorStrategy {
    fn operation_type(&self) -> &'static str {
        "output_floor_test"
    }
    fn capability(&self) -> AiCapability {
        self.0.capability()
    }
    fn semantic_version(&self) -> &'static str {
        self.0.semantic_version()
    }
    fn build_one_shot(&self, input: &Value) -> Result<AiPromptTemplate, AiError> {
        self.0.build_one_shot(input)
    }
    fn map_items(&self, input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
        self.0.map_items(input)
    }
    fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
        self.0.build_map(items)
    }
    fn build_reduce(&self, children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
        self.0.build_reduce(children)
    }
    fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
        self.0.finalize(root)
    }
    fn minimum_output_percent_of_input(&self) -> Option<u8> {
        Some(self.1)
    }
}

#[test]
fn a_strategy_output_floor_raises_the_expected_output() -> Result<(), AiError> {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let mut profile = profile();
    profile.model_contract.output_estimation.expected_output_percent_of_input = 10;
    let plain = PackingStrategy { split_behavior: None, fixed_instructions: 0 };
    assert_eq!(engine.calibrated_output_percent(&profile, &plain)?, None);
    let floored =
        FloorStrategy(PackingStrategy { split_behavior: None, fixed_instructions: 0 }, 100);
    assert_eq!(engine.calibrated_output_percent(&profile, &floored)?, Some(100));

    // L'estimation One-Shot suit le plancher, pas le seul taux de compression.
    let text = "mot ".repeat(2_000);
    let mut tokenizer = LocalTokenizer::new();
    let compressed = estimate_one_shot_output(&profile, &plain, &text, &mut tokenizer)?;
    profile.model_contract.output_estimation.expected_output_percent_of_input = 100;
    let mut tokenizer = LocalTokenizer::new();
    let full = estimate_one_shot_output(&profile, &floored, &text, &mut tokenizer)?;
    assert!(full > compressed, "{full} <= {compressed}");
    Ok(())
}

#[test]
fn map_batches_reject_empty_or_duplicate_work_item_ids() -> Result<(), AiError> {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let profile = profile();
    let strategy = PackingStrategy { split_behavior: None, fixed_instructions: 0 };
    let duplicate_items = vec![
        AiWorkItem { id: "same".to_owned(), payload: Value::Null, provenance: Value::Null },
        AiWorkItem { id: "same".to_owned(), payload: Value::Null, provenance: Value::Null },
    ];
    let duplicate_result = engine.pack_map_items(&profile, &strategy, &duplicate_items, 1_024, 256);
    assert!(matches!(duplicate_result, Err(AiError::Strategy(_))));

    let empty_id_items =
        vec![AiWorkItem { id: "  ".to_owned(), payload: Value::Null, provenance: Value::Null }];
    let empty_id_result = engine.pack_map_items(&profile, &strategy, &empty_id_items, 1_024, 256);
    assert!(matches!(empty_id_result, Err(AiError::Strategy(_))));
    Ok(())
}

/// Régression : des instructions fixes plus grandes que le budget Map ne
/// doivent pas rendre toute unité impossible (le ratio dimensionne le contenu).
#[test]
fn fixed_instructions_larger_than_the_map_budget_still_pack() -> Result<(), AiError> {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let profile = profile();
    let strategy = PackingStrategy { split_behavior: None, fixed_instructions: 3_000 };
    let items = (0..3)
        .map(|index| AiWorkItem {
            id: format!("item-{index}"),
            payload: serde_json::json!({"content": "court"}),
            provenance: Value::Null,
        })
        .collect::<Vec<_>>();
    // ~1 000 jetons d'instructions fixes pour un budget de contenu de 256.
    let batches = engine.pack_map_items(&profile, &strategy, &items, 256, 256)?;
    assert_eq!(batches.iter().map(Vec::len).sum::<usize>(), 3);
    Ok(())
}

#[test]
fn indivisible_item_runs_alone_in_the_safe_window() -> Result<(), AiError> {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let profile = profile();
    let strategy = PackingStrategy { split_behavior: None, fixed_instructions: 0 };
    // Trop gros pour le budget Map nominal (256), indivisible, mais contenu
    // par la fenêtre sûre du modèle : une unité à lui seul, pas d'échec.
    let medium = AiWorkItem {
        id: "digest-item-000001".to_owned(),
        payload: serde_json::json!({"content": "x".repeat(6_000)}),
        provenance: Value::Null,
    };
    let small = AiWorkItem {
        id: "digest-item-000002".to_owned(),
        payload: serde_json::json!({"content": "court"}),
        provenance: Value::Null,
    };
    let batches = engine.pack_map_items(&profile, &strategy, &[medium, small], 256, 256)?;
    assert_eq!(batches.iter().map(Vec::len).collect::<Vec<_>>(), vec![1, 1]);
    // Au-delà de la fenêtre sûre, l'échec reste explicite.
    let result = engine.pack_map_items(&profile, &strategy, &[oversized_item("huge")], 256, 256);
    assert!(matches!(result, Err(AiError::CannotReduce(_))));
    Ok(())
}

#[test]
fn oversized_split_must_make_strict_content_progress() -> Result<(), AiError> {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let profile = profile();
    let strategy =
        PackingStrategy { split_behavior: Some(SplitBehavior::NoProgress), fixed_instructions: 0 };
    let result = engine.pack_map_items(&profile, &strategy, &[oversized_item("large")], 1_024, 256);
    assert!(
        matches!(result, Err(AiError::Strategy(message)) if message.contains("ne réduit pas strictement"))
    );
    Ok(())
}

#[test]
fn oversized_split_accepts_smaller_parts_and_packs_them() -> Result<(), AiError> {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let profile = profile();
    let strategy =
        PackingStrategy { split_behavior: Some(SplitBehavior::Progress), fixed_instructions: 0 };
    let batches =
        engine.pack_map_items(&profile, &strategy, &[oversized_item("large")], 1_024, 256)?;
    assert_eq!(batches.len(), 1);
    let batch = batches.first().ok_or_else(|| AiError::Strategy("batch absent".to_owned()))?;
    assert_eq!(batch.len(), 2);
    assert_eq!(batch[0].id, "child-a");
    assert_eq!(batch[1].id, "child-b");
    Ok(())
}

#[test]
fn oversized_split_cannot_reuse_another_source_item_id() -> Result<(), AiError> {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let profile = profile();
    let strategy =
        PackingStrategy { split_behavior: Some(SplitBehavior::Progress), fixed_instructions: 0 };
    let items = vec![
        oversized_item("large"),
        AiWorkItem {
            id: "child-a".to_owned(),
            payload: serde_json::json!({"content": "small"}),
            provenance: Value::Null,
        },
    ];
    let result = engine.pack_map_items(&profile, &strategy, &items, 1_024, 256);
    assert!(matches!(result, Err(AiError::Strategy(message)) if message.contains("identifiants")));
    Ok(())
}
