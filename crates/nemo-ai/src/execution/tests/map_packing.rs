//! Tests du moteur d'exécution : map packing.
use super::*;

#[derive(Clone, Copy)]
enum SplitBehavior {
    NoProgress,
    Progress,
    /// Chaque élément se découpe en une moitié commune à tous les éléments et
    /// une moitié qui lui est propre (plages qui se chevauchent).
    SharedHalf,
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
            Some(SplitBehavior::SharedHalf) => Ok(Some(vec![
                AiWorkItem {
                    id: "shared-half".to_owned(),
                    payload: serde_json::json!({"content": "z".repeat(500)}),
                    provenance: Value::Null,
                },
                AiWorkItem {
                    id: format!("own-{}", item.id),
                    payload: serde_json::json!({"content": "w".repeat(500)}),
                    provenance: Value::Null,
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
    let Err(AiError::Strategy(message)) = result else {
        return Err(AiError::Strategy("une erreur de stratégie était attendue".to_owned()));
    };
    assert!(message.contains("ne réduit pas strictement"), "{message}");
    // L'utilisateur lit les limites déclarées et une action possible.
    assert!(message.contains("fenêtre :") && message.contains("capacité de sortie :"), "{message}");
    assert!(message.contains("--provider"), "{message}");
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

#[test]
fn two_overlapping_items_splitting_to_the_same_half_plan_it_once() -> Result<(), AiError> {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let strategy =
        PackingStrategy { split_behavior: Some(SplitBehavior::SharedHalf), fixed_instructions: 0 };
    let items = [oversized_item("left"), oversized_item("right")];
    let batches = engine.pack_map_items(&profile(), &strategy, &items, 256, 256)?;
    let ids: Vec<String> = batches.iter().flatten().map(|item| item.id.clone()).collect();
    assert_eq!(ids.iter().filter(|id| id.as_str() == "shared-half").count(), 1, "{ids:?}");
    assert!(ids.contains(&"own-left".to_owned()) && ids.contains(&"own-right".to_owned()));
    Ok(())
}

#[test]
fn a_window_too_small_for_the_fixed_prompt_names_the_fix() {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let mut profile = profile();
    profile.max_context_tokens = Some(2_048);
    profile.max_input_tokens = Some(2_048);
    profile.max_supported_output_tokens = Some(512);
    let strategy = PackingStrategy {
        split_behavior: Some(SplitBehavior::NoProgress),
        fixed_instructions: 9_000,
    };
    let result = engine.pack_map_items(&profile, &strategy, &[oversized_item("tiny")], 256, 256);
    match result {
        Err(AiError::CannotReduce(message)) => {
            assert!(message.contains("trop petite"), "{message}");
            // La documentation cite cette phrase : elle ne doit pas dériver.
            assert!(
                message.contains("est trop petite pour cette opération : les consignes fixes"),
                "{message}"
            );
            // L'élément ne tient dans aucune fenêtre : aucun nombre n'est annoncé.
            assert!(
                message.contains("set-model-limits <profil> --max-context-tokens N")
                    && !message.contains("Une fenêtre de ")
                    && message.contains("`map-packing-profile`"),
                "{message}"
            );
            assert!(message.contains("--provider"), "{message}");
        }
        other => panic!("erreur attendue, obtenu {other:?}"),
    }
}

#[test]
fn a_window_without_room_for_content_is_refused_even_when_every_item_is_small() {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let mut profile = profile();
    profile.max_context_tokens = Some(2_048);
    profile.max_input_tokens = Some(2_048);
    profile.max_supported_output_tokens = Some(512);
    let strategy = PackingStrategy { split_behavior: None, fixed_instructions: 9_000 };
    let items: Vec<_> = (0..40)
        .map(|index| AiWorkItem {
            id: format!("small-{index}"),
            payload: serde_json::json!({"content": "court"}),
            provenance: Value::Null,
        })
        .collect();
    let result = engine.pack_map_items(&profile, &strategy, &items, 256, 256);
    match result {
        Err(AiError::CannotReduce(message)) => {
            assert!(message.contains("trop petite"), "{message}");
            let window: u32 = message
                .split("Une fenêtre de ")
                .nth(1)
                .and_then(|rest| rest.split(' ').next())
                .and_then(|number| number.parse().ok())
                .unwrap_or_default();
            assert!(window > 2_048, "{message}");
            // La fenêtre annoncée suffit vraiment.
            let mut wide = profile.clone();
            wide.max_context_tokens = Some(window);
            wide.max_input_tokens = Some(window);
            let Ok(budgets) = wide.token_budgets() else {
                panic!("budgets de la fenêtre annoncée : {message}");
            };
            assert!(
                engine
                    .pack_map_items(
                        &wide,
                        &strategy,
                        &items,
                        budgets.map_input_tokens,
                        budgets.map_output_tokens
                    )
                    .is_ok(),
                "{message}"
            );
        }
        other => panic!("erreur attendue, obtenu {other:?}"),
    }
}

#[test]
fn a_suggested_window_always_packs_whatever_the_refused_window() {
    // Des éléments que la fenêtre sûre ne contient jamais : le vérificateur de
    // consignes fixes seul annoncerait une fenêtre où le regroupement échoue.
    assert_suggested_windows_pack(900, false);
    assert_suggested_windows_pack(150, true);
}

fn assert_suggested_windows_pack(words: usize, expects_suggestion: bool) {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let strategy = PackingStrategy { split_behavior: None, fixed_instructions: 9_000 };
    let items: Vec<_> = (0..6)
        .map(|index| AiWorkItem {
            id: format!("item-{index}"),
            payload: serde_json::json!({"content": "mot ".repeat(words)}),
            provenance: Value::Null,
        })
        .collect();
    let mut suggestions = 0;
    for window in (2_048_u32..=24_576).step_by(1_024) {
        let mut profile = profile();
        profile.max_context_tokens = Some(window);
        profile.max_input_tokens = Some(window);
        profile.max_supported_output_tokens = Some(512);
        let Ok(budgets) = profile.token_budgets() else { continue };
        let result = engine.pack_map_items(
            &profile,
            &strategy,
            &items,
            budgets.map_input_tokens,
            budgets.map_output_tokens,
        );
        let Err(AiError::CannotReduce(message)) = result else { continue };
        let Some(suggested) = message
            .split("Une fenêtre de ")
            .nth(1)
            .and_then(|rest| rest.split(' ').next())
            .and_then(|number| number.parse::<u32>().ok())
        else {
            continue;
        };
        suggestions += 1;
        assert!(suggested > window, "{message}");
        let mut wide = profile.clone();
        wide.max_context_tokens = Some(suggested);
        wide.max_input_tokens = Some(suggested);
        let Ok(wide_budgets) = wide.token_budgets() else {
            panic!("budgets de la fenêtre annoncée : {message}");
        };
        let packed = engine.pack_map_items(
            &wide,
            &strategy,
            &items,
            wide_budgets.map_input_tokens,
            wide_budgets.map_output_tokens,
        );
        assert!(packed.is_ok(), "fenêtre {window} puis {suggested} : {packed:?}");
    }
    assert_eq!(suggestions > 0, expects_suggestion, "{words} mots : {suggestions} suggestion(s)");
}

#[test]
fn a_fixed_prompt_above_the_one_shot_budget_still_plans_in_a_32k_window() -> Result<(), AiError> {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let mut profile = profile();
    profile.max_context_tokens = Some(32_768);
    profile.max_input_tokens = Some(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    let budgets =
        profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
    let strategy = PackingStrategy {
        split_behavior: Some(SplitBehavior::NoProgress),
        fixed_instructions: 16_000,
    };
    let items: Vec<_> = (0..4)
        .map(|index| AiWorkItem {
            id: format!("small-{index}"),
            payload: serde_json::json!({"content": "court"}),
            provenance: Value::Null,
        })
        .collect();
    let batches = engine.pack_map_items(&profile, &strategy, &items, 866, 217)?;
    assert!(!batches.is_empty());
    assert_eq!(batches.iter().map(Vec::len).sum::<usize>(), 4);
    // Les consignes fixes dépassent bien le budget One-Shot : sans le plafond
    // de fenêtre sûre, aucune unité ne tiendrait.
    let template = strategy.build_map(&[])?;
    let fixed = LocalTokenizer::new()
        .count_text(&profile, &template.system_prompt)
        .map_err(AiError::Configuration)?
        .upper_bound;
    assert!(fixed > u64::from(budgets.single_shot_input_tokens), "{fixed}");
    Ok(())
}

#[test]
fn a_fixed_prompt_above_the_unit_budget_names_the_commands_instead_of_splitting() {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let mut profile = profile();
    profile.max_context_tokens = Some(32_768);
    profile.max_input_tokens = Some(32_768);
    profile.max_supported_output_tokens = Some(32_768);
    let strategy = PackingStrategy {
        split_behavior: Some(SplitBehavior::Progress),
        fixed_instructions: 200_000,
    };
    let items = [AiWorkItem {
        id: "small".to_owned(),
        payload: serde_json::json!({"content": "court"}),
        provenance: Value::Null,
    }];
    match engine.pack_map_items(&profile, &strategy, &items, 866, 217) {
        Err(AiError::CannotReduce(message)) => {
            assert!(!message.contains("set-budget-ratios"), "{message}");
            assert!(message.contains("--provider"), "{message}");
            assert!(message.contains("set-model-limits <profil>"), "{message}");
        }
        other => panic!("erreur attendue, obtenu {other:?}"),
    }
}

fn small_items(count: usize) -> Vec<AiWorkItem> {
    (0..count)
        .map(|index| AiWorkItem {
            id: format!("small-{index}"),
            payload: serde_json::json!({"content": "court texte de l'unité"}),
            provenance: Value::Null,
        })
        .collect()
}

#[test]
fn a_window_leaving_no_room_for_content_fails_instead_of_planning_tiny_units() {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let mut profile = profile();
    profile.max_context_tokens = Some(16_384);
    profile.max_input_tokens = Some(16_384);
    profile.max_supported_output_tokens = Some(4_096);
    let budgets = profile.token_budgets().unwrap_or_else(|error| panic!("{error}"));
    // Consignes fixes qui occupent presque toute la fenêtre d'une unité.
    let strategy = PackingStrategy {
        split_behavior: Some(SplitBehavior::NoProgress),
        fixed_instructions: 34_200,
    };
    let result = engine.pack_map_items(
        &profile,
        &strategy,
        &small_items(40),
        budgets.map_input_tokens,
        budgets.map_output_tokens,
    );
    match result {
        Err(AiError::CannotReduce(message)) => {
            assert!(message.contains("trop petite"), "{message}");
            assert!(!message.contains("set-budget-ratios"), "{message}");
        }
        other => panic!("erreur attendue, obtenu {other:?}"),
    }
}

#[test]
fn an_item_within_the_content_budget_that_cannot_fit_names_the_window_fix() {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let mut profile = profile();
    profile.max_context_tokens = Some(16_384);
    profile.max_input_tokens = Some(16_384);
    profile.max_supported_output_tokens = Some(4_096);
    let strategy = PackingStrategy {
        split_behavior: Some(SplitBehavior::NoProgress),
        fixed_instructions: 33_500,
    };
    let items = [AiWorkItem {
        id: "item".to_owned(),
        payload: serde_json::json!({"content": "mot ".repeat(225)}),
        provenance: Value::Null,
    }];
    // L'élément (900 octets) est plus petit que le budget de contenu (1 000),
    // mais la place laissée par les consignes fixes ne le contient pas : la
    // fenêtre est en cause, pas la stratégie de découpage.
    let result = engine.pack_map_items(&profile, &strategy, &items, 1_000, 217);
    assert!(
        matches!(&result, Err(AiError::CannotReduce(message)) if message.contains("set-model-limits")),
        "{result:?}"
    );
}

#[test]
fn a_32k_window_keeps_the_map_plan_proportional_to_the_source() -> Result<(), AiError> {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let mut profile = profile();
    profile.max_context_tokens = Some(32_768);
    profile.max_input_tokens = Some(32_768);
    profile.max_supported_output_tokens = Some(4_096);
    let budgets =
        profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
    let strategy = PackingStrategy { split_behavior: None, fixed_instructions: 8_000 };
    let items = small_items(400);
    let batches = engine.pack_map_items(
        &profile,
        &strategy,
        &items,
        budgets.map_input_tokens,
        budgets.map_output_tokens,
    )?;
    assert!(batches.len() <= items.len() / 2, "{} unités", batches.len());
    assert_eq!(batches.iter().map(Vec::len).sum::<usize>(), items.len());
    Ok(())
}

#[test]
fn the_window_suggestion_bounds_the_packings_of_a_large_source() {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let mut profile = profile();
    profile.max_context_tokens = Some(2_048);
    profile.max_input_tokens = Some(2_048);
    profile.max_supported_output_tokens = Some(512);
    let strategy = PackingStrategy { split_behavior: None, fixed_instructions: 9_000 };
    let source = small_items(400);
    let (unbounded, used) =
        engine.smallest_workable_window_counted(&profile, &strategy, &source, 64);
    assert!(unbounded.is_some() && used > 3, "{unbounded:?} {used}");
    let (bounded, used) = engine.smallest_workable_window_counted(&profile, &strategy, &source, 3);
    assert!(used <= 4, "{used} regroupements d'essai pour un plafond de 3");
    if let (Some(bounded), Some(minimum)) = (bounded, unbounded) {
        assert!(bounded >= minimum, "{bounded} < {minimum}");
    }
}

fn output_starved_profile() -> ProviderProfile {
    let mut profile = profile();
    profile.max_context_tokens = Some(128_000);
    profile.max_input_tokens = Some(128_000);
    profile.max_supported_output_tokens = Some(2_048);
    profile.model_contract.output_estimation.expected_output_percent_of_input = 100;
    profile
}

#[test]
fn a_tiny_output_capacity_is_named_instead_of_the_window() -> Result<(), AiError> {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let profile = output_starved_profile();
    let budgets =
        profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
    for behavior in [None, Some(SplitBehavior::NoProgress)] {
        let strategy = PackingStrategy { split_behavior: behavior, fixed_instructions: 0 };
        let item = AiWorkItem {
            id: "paragraph".to_owned(),
            payload: serde_json::json!({"content": "x".repeat(6_000)}),
            provenance: Value::Null,
        };
        let result = engine.pack_map_items(
            &profile,
            &strategy,
            &[item],
            budgets.map_input_tokens,
            budgets.map_output_tokens,
        );
        match result {
            Err(AiError::CannotReduce(message)) => {
                assert!(message.contains("capacité de sortie"), "{message}");
                assert!(
                    message.contains("set-model-limits <profil> --max-output-capacity-tokens"),
                    "{message}"
                );
                assert!(!message.contains("--max-context-tokens"), "{message}");
                // La valeur annoncée suffit vraiment.
                let capacity: u32 = message
                    .split("Une capacité de sortie de ")
                    .nth(1)
                    .and_then(|rest| rest.split(' ').next())
                    .and_then(|number| number.parse().ok())
                    .unwrap_or_default();
                assert!(capacity > 2_048, "{message}");
                let mut wide = profile.clone();
                wide.max_supported_output_tokens = Some(capacity);
                let wide_budgets = wide
                    .token_budgets()
                    .map_err(|error| AiError::Configuration(error.to_string()))?;
                engine.pack_map_items(
                    &wide,
                    &strategy,
                    &[AiWorkItem {
                        id: "paragraph".to_owned(),
                        payload: serde_json::json!({"content": "x".repeat(6_000)}),
                        provenance: Value::Null,
                    }],
                    wide_budgets.map_input_tokens,
                    wide_budgets.map_output_tokens,
                )?;
            }
            Err(other) => panic!("erreur attendue, obtenu {other}"),
            Ok(batches) => panic!("erreur attendue, obtenu {} unité(s)", batches.len()),
        }
    }
    Ok(())
}
