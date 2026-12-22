//! Tests du moteur d'exécution : interruptions (Ctrl+C) puis reprises d'un
//! Map-Reduce, à chaque appel et à chaque niveau Reduce.
use std::collections::VecDeque;
use std::sync::Mutex;

use super::*;
use crate::ProviderCapabilities;

/// Fournisseur déterministe : Map renvoie le nombre de sources reçues, Reduce
/// leur somme. Une interruption simulée se produit pendant un appel, avant
/// toute réponse : le drapeau d'annulation est levé et l'appel rend `Cancelled`.
struct InterruptibleProvider {
    cancellation: Mutex<AiCancellation>,
    /// Nombre d'appels réussis autorisés pendant chaque exécution avant que
    /// l'appel suivant soit interrompu ; vide : plus aucune interruption.
    interrupt_after: Mutex<VecDeque<u32>>,
    ok_in_execution: Mutex<u32>,
    map_calls: Mutex<u32>,
    reduce_group_sizes: Mutex<Vec<usize>>,
    interrupted_calls: Mutex<u32>,
}

impl InterruptibleProvider {
    fn new(interruptions: &[u32]) -> Self {
        Self {
            cancellation: Mutex::new(AiCancellation::new()),
            interrupt_after: Mutex::new(interruptions.iter().copied().collect()),
            ok_in_execution: Mutex::new(0),
            map_calls: Mutex::new(0),
            reduce_group_sizes: Mutex::new(Vec::new()),
            interrupted_calls: Mutex::new(0),
        }
    }

    /// Prépare l'exécution suivante : compteur remis à zéro, drapeau baissé.
    fn start_execution(&self) -> AiCancellation {
        if let Ok(mut ok) = self.ok_in_execution.lock() {
            *ok = 0;
        }
        let fresh = AiCancellation::new();
        if let Ok(mut current) = self.cancellation.lock() {
            *current = fresh.clone();
        }
        fresh
    }

    fn completed_calls(&self) -> (u32, u32) {
        let map = self.map_calls.lock().map_or(0, |calls| *calls);
        let reduce = self
            .reduce_group_sizes
            .lock()
            .map_or(0, |sizes| u32::try_from(sizes.len()).unwrap_or(0));
        (map, reduce)
    }
}

fn poisoned() -> LlmError {
    LlmError::Provider("test mutex poisoned".to_owned())
}

impl LlmProvider for InterruptibleProvider {
    fn id(&self) -> &'static str {
        "interruptible-test-provider"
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
        let interrupt_now = {
            let mut ok = self.ok_in_execution.lock().map_err(|_| poisoned())?;
            let limit = self.interrupt_after.lock().map_err(|_| poisoned())?.front().copied();
            if limit.is_some_and(|limit| *ok >= limit) {
                true
            } else {
                *ok += 1;
                false
            }
        };
        if interrupt_now {
            self.interrupt_after.lock().map_err(|_| poisoned())?.pop_front();
            *self.interrupted_calls.lock().map_err(|_| poisoned())? += 1;
            self.cancellation.lock().map_err(|_| poisoned())?.cancel();
            return Err(LlmError::Cancelled);
        }
        let leaves = match request.prompt_version.as_str() {
            "interrupt-map-v1" => {
                *self.map_calls.lock().map_err(|_| poisoned())? += 1;
                let items: Vec<Value> = serde_json::from_str(&request.user_prompt)
                    .map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
                items.len() as u64
            }
            "interrupt-reduce-v1" => {
                let children: Vec<AiStageResult> = serde_json::from_str(&request.user_prompt)
                    .map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
                self.reduce_group_sizes.lock().map_err(|_| poisoned())?.push(children.len());
                children.iter().filter_map(|child| child.value["leaves"].as_u64()).sum()
            }
            other => {
                return Err(LlmError::InvalidRequest(format!("prompt inattendu : {other}")));
            }
        };
        Ok(StructuredResponse {
            provider_id: self.id().to_owned(),
            provider_profile_id: Some("interrupt-profile".to_owned()),
            model: request.model.clone(),
            output_text: serde_json::json!({"leaves": leaves}).to_string(),
            raw_response: Some(r#"{"transport":"ok"}"#.to_owned()),
            usage: None,
            finish_reason: Some("stop".to_owned()),
        })
    }

    fn manages_retry_policy(&self) -> bool {
        true
    }
}

struct InterruptStrategy {
    sources: usize,
    passthrough: bool,
}

impl AiOperationStrategy for InterruptStrategy {
    fn operation_type(&self) -> &'static str {
        "interrupt_resume_test"
    }

    fn capability(&self) -> AiCapability {
        AiCapability::TextGeneration
    }

    fn semantic_version(&self) -> &'static str {
        "interrupt-resume-v1"
    }

    fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
        Ok(AiPromptTemplate {
            prompt_version: "interrupt-one-shot-v1".to_owned(),
            system_prompt: "Return a concise JSON result.".to_owned(),
            user_prompt: "source ".repeat(20_000),
            response_schema: serde_json::json!({"type": "object"}),
            output_estimation_input: None,
            temperature: 0.0,
        })
    }

    fn map_items(&self, _input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
        Ok((0..self.sources)
            .map(|index| AiWorkItem {
                id: format!("interrupt-source-{index:02}"),
                payload: serde_json::json!({"content": "x".repeat(7_000)}),
                provenance: Value::Null,
            })
            .collect())
    }

    fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
        Ok(AiPromptTemplate {
            prompt_version: "interrupt-map-v1".to_owned(),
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
            prompt_version: "interrupt-reduce-v1".to_owned(),
            system_prompt: "Reduce the supplied mapped children.".to_owned(),
            user_prompt: serde_json::to_string(children)
                .map_err(|error| AiError::Strategy(error.to_string()))?,
            response_schema: serde_json::json!({"type": "object"}),
            output_estimation_input: None,
            temperature: 0.0,
        })
    }

    fn passthrough_single_reduce_child(&self) -> bool {
        self.passthrough
    }

    fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
        Ok(root.value)
    }
}

/// Fan-in de 2 : chaque niveau Reduce divise le nombre de résultats par deux.
fn narrow_profile(max_context_tokens: u32) -> Result<ProviderProfile, Box<dyn std::error::Error>> {
    let mut profile = ProviderProfile::new(
        "interrupt-profile".to_owned(),
        crate::ProviderKind::Ollama,
        "test-model".to_owned(),
    );
    profile.max_context_tokens = Some(max_context_tokens);
    profile.max_input_tokens = Some(4_096);
    profile.max_supported_output_tokens = Some(4_096);
    profile.structured_output_mode = crate::ProviderStructuredOutputMode::JsonObject;
    profile.token_budget_ratios.map_input_context_divisor = 1;
    profile.token_budget_ratios.map_output_capacity_divisor = 4;
    profile.token_budget_ratios.reduce_input_context_divisor = 4;
    profile.token_budget_ratios.reduce_fan_in_multiplier = 8;
    profile.token_budget_ratios.reduce_fan_in_divisor = 1;
    profile.model_contract.output_estimation.expected_output_percent_of_input = 15;
    profile.validate()?;
    assert_eq!(profile.token_budgets()?.reduce_max_children, 2);
    Ok(profile)
}

struct Scenario {
    _directory: tempfile::TempDir,
    vault: Vault,
    engine: AiExecutionEngine,
    strategy: InterruptStrategy,
    operation_id: String,
}

impl Scenario {
    fn new(sources: usize, passthrough: bool) -> Result<Self, Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        Ok(Self {
            _directory: directory,
            vault,
            engine: AiExecutionEngine::new(ProviderRuntimeManager::new()),
            strategy: InterruptStrategy { sources, passthrough },
            operation_id: Uuid::now_v7().to_string(),
        })
    }

    fn execute(
        &self,
        profile: &ProviderProfile,
        provider: &InterruptibleProvider,
        events: &dyn AiEventSink,
    ) -> Result<(Value, AiExecutionReport), AiError> {
        let cancellation = provider.start_execution();
        let input = serde_json::json!({"source": "large"});
        self.engine.execute(AiExecutionRequest {
            vault: &self.vault,
            operation_id: Some(&self.operation_id),
            profile,
            provider,
            strategy: &self.strategy,
            input: &input,
            events,
            cancellation: Some(&cancellation),
            run: AiRunOptions::default(),
        })
    }
}

fn run_state(vault: &Vault, operation_id: &str) -> Result<Value, Box<dyn std::error::Error>> {
    let path = vault.root().join("ai").join("runs").join(operation_id).join("run.json");
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}

/// 8 sources et un fan-in de 2 : Map 8, Reduce 4 + 2 + 1, soit trois niveaux.
const SOURCES: usize = 8;
const TOTAL_CALLS: u32 = 15;

fn uninterrupted_result() -> Result<Value, Box<dyn std::error::Error>> {
    let scenario = Scenario::new(SOURCES, false)?;
    let profile = narrow_profile(16_384)?;
    let provider = InterruptibleProvider::new(&[]);
    let (result, report) = scenario.execute(&profile, &provider, &crate::NoopAiEventSink)?;
    assert_eq!(report.map_units, 8);
    assert_eq!(report.reduce_levels, 3);
    assert_eq!(provider.completed_calls(), (8, 7));
    assert_eq!(provider.reduce_group_sizes.lock().map_err(|_| "mutex")?.as_slice(), [2; 7]);
    Ok(result)
}

#[test]
fn a_three_level_reduce_interrupted_at_every_call_resumes_without_replaying_a_step()
-> Result<(), Box<dyn std::error::Error>> {
    let expected = uninterrupted_result()?;
    assert_eq!(expected, serde_json::json!({"leaves": SOURCES}));
    // `at` appels réussis, puis l'appel suivant est interrompu : couvre chaque
    // appel Map et chaque groupe des trois niveaux Reduce.
    for at in 0..TOTAL_CALLS {
        let scenario = Scenario::new(SOURCES, false)?;
        let profile = narrow_profile(16_384)?;
        let provider = InterruptibleProvider::new(&[at]);
        let events = CollectingEventSink::default();
        let interrupted = scenario.execute(&profile, &provider, &events);
        assert!(matches!(interrupted, Err(AiError::Cancelled)), "appel {at} : {interrupted:?}");
        {
            let emitted = events.0.lock().map_err(|_| "mutex")?;
            assert!(emitted.iter().any(|event| event.kind == AiEventKind::OperationInterrupted));
            assert!(!emitted.iter().any(|event| event.kind == AiEventKind::OperationFailed));
        }
        assert_eq!(run_state(&scenario.vault, &scenario.operation_id)?["state"], "interrupted");
        let calls_before_resume = provider.completed_calls();
        assert_eq!(calls_before_resume.0 + calls_before_resume.1, at, "appel {at}");

        let (result, report) = scenario.execute(&profile, &provider, &crate::NoopAiEventSink)?;
        assert_eq!(result, expected, "appel {at} : résultat différent après reprise");
        assert_eq!(report.reduce_levels, 3, "appel {at}");
        assert_eq!(report.reused_checkpoints, u64::from(at), "appel {at}");
        let (map, reduce) = provider.completed_calls();
        assert_eq!(
            map + reduce,
            TOTAL_CALLS,
            "appel {at} : aucun appel validé ne doit être rejoué ({map} Map, {reduce} Reduce)"
        );
        assert_eq!(*provider.interrupted_calls.lock().map_err(|_| "mutex")?, 1);
    }
    Ok(())
}

#[test]
fn successive_interruptions_in_map_then_in_each_reduce_level_still_end_in_one_result()
-> Result<(), Box<dyn std::error::Error>> {
    let expected = uninterrupted_result()?;
    // Deux Ctrl+C d'affilée (la reprise est interrompue dès son premier appel),
    // puis un arrêt en plein Map, un autre au milieu de chaque niveau Reduce.
    let scenario = Scenario::new(SOURCES, false)?;
    let profile = narrow_profile(16_384)?;
    let interruptions = [3, 0, 0, 6, 2, 1, 1];
    let provider = InterruptibleProvider::new(&interruptions);
    let mut attempts = 0;
    let (result, _) = loop {
        attempts += 1;
        assert!(attempts <= 10, "la reprise doit aboutir");
        match scenario.execute(&profile, &provider, &crate::NoopAiEventSink) {
            Ok(done) => break done,
            Err(AiError::Cancelled) => {
                assert_eq!(
                    run_state(&scenario.vault, &scenario.operation_id)?["state"],
                    "interrupted"
                );
            }
            Err(other) => return Err(other.into()),
        }
    };
    assert_eq!(result, expected);
    assert_eq!(attempts, interruptions.len() + 1);
    let (map, reduce) = provider.completed_calls();
    assert_eq!(map + reduce, TOTAL_CALLS, "aucun appel validé ne doit être rejoué");
    Ok(())
}

#[test]
fn a_resume_with_another_window_still_produces_the_same_digest()
-> Result<(), Box<dyn std::error::Error>> {
    let expected = uninterrupted_result()?;
    let scenario = Scenario::new(SOURCES, false)?;
    let provider = InterruptibleProvider::new(&[10]);
    let first = scenario.execute(&narrow_profile(16_384)?, &provider, &crate::NoopAiEventSink);
    assert!(matches!(first, Err(AiError::Cancelled)));
    // Même modèle, fenêtre plus étroite : les budgets changent, la reprise recalcule
    // ce que l'ancien découpage ne couvre plus et ne se trompe pas de résultat.
    let (result, _) =
        scenario.execute(&narrow_profile(12_288)?, &provider, &crate::NoopAiEventSink)?;
    assert_eq!(result, expected);
    Ok(())
}

#[test]
fn a_single_child_group_is_forwarded_without_a_call_when_the_strategy_allows_it()
-> Result<(), Box<dyn std::error::Error>> {
    // 3 sources, fan-in 2 : niveau 1 = [2] + [1], niveau 2 = [2].
    let with = Scenario::new(3, true)?;
    let profile = narrow_profile(16_384)?;
    let provider = InterruptibleProvider::new(&[]);
    let (result, report) = with.execute(&profile, &provider, &crate::NoopAiEventSink)?;
    assert_eq!(result, serde_json::json!({"leaves": 3}));
    assert_eq!(report.reduce_levels, 2);
    assert_eq!(provider.completed_calls(), (3, 2), "le groupe d'un enfant ne coûte aucun appel");
    assert_eq!(provider.reduce_group_sizes.lock().map_err(|_| "mutex")?.as_slice(), [2, 2]);

    let without = Scenario::new(3, false)?;
    let provider = InterruptibleProvider::new(&[]);
    let (result, _) = without.execute(&profile, &provider, &crate::NoopAiEventSink)?;
    assert_eq!(result, serde_json::json!({"leaves": 3}));
    assert_eq!(provider.completed_calls(), (3, 3), "sans transmission, le groupe est payé");
    Ok(())
}

#[test]
fn cancelling_in_the_middle_of_a_map_call_keeps_the_operation_resumable()
-> Result<(), Box<dyn std::error::Error>> {
    let scenario = Scenario::new(3, false)?;
    let profile = narrow_profile(16_384)?;
    let provider = InterruptibleProvider::new(&[1]);
    let events = CollectingEventSink::default();
    let interrupted = scenario.execute(&profile, &provider, &events);
    assert!(matches!(interrupted, Err(AiError::Cancelled)));
    // Un Map réussi, le deuxième interrompu en plein appel, le troisième jamais lancé.
    assert_eq!(provider.completed_calls(), (1, 0));
    let record = AiOperationStore::open(&scenario.vault)
        .list()?
        .into_iter()
        .filter(|record| record.run_id.as_deref() == Some(scenario.operation_id.as_str()))
        .filter(|record| record.state == AiOperationState::Interrupted)
        .count();
    assert_eq!(record, 1, "l'appel interrompu reste reprenable, pas en échec");
    let (result, report) = scenario.execute(&profile, &provider, &crate::NoopAiEventSink)?;
    assert_eq!(result, serde_json::json!({"leaves": 3}));
    assert_eq!(report.reused_checkpoints, 1);
    assert_eq!(provider.completed_calls(), (3, 3));
    Ok(())
}
