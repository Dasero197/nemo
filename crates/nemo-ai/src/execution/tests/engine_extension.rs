//! Tests du moteur d'exécution : engine extension.
use std::sync::Mutex;

use super::*;
use crate::ProviderCapabilities;

/// Fournisseur qui renvoie les identifiants des unités présentes dans le prompt Map.
#[derive(Default)]
struct EchoIdsProvider {
    prompts: Mutex<Vec<String>>,
}

impl EchoIdsProvider {
    fn calls(&self) -> Result<Vec<String>, std::io::Error> {
        self.prompts
            .lock()
            .map(|prompts| prompts.clone())
            .map_err(|_| std::io::Error::other("mutex"))
    }
}

impl LlmProvider for EchoIdsProvider {
    fn id(&self) -> &'static str {
        "echo-ids"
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
        self.prompts
            .lock()
            .map_err(|_| LlmError::Provider("mutex".to_owned()))?
            .push(request.user_prompt.clone());
        let items: Vec<AiWorkItem> = serde_json::from_str(&request.user_prompt)
            .map_err(|error| LlmError::InvalidResponse(error.to_string()))?;
        let ids = items.iter().map(|item| item.id.clone()).collect::<Vec<_>>();
        Ok(StructuredResponse {
            provider_id: self.id().to_owned(),
            provider_profile_id: Some("extension-profile".to_owned()),
            model: request.model.clone(),
            output_text: serde_json::json!({"outcome": {"ids": ids}}).to_string(),
            raw_response: None,
            usage: None,
            finish_reason: Some("stop".to_owned()),
        })
    }
    fn manages_retry_policy(&self) -> bool {
        true
    }
}

/// Stratégie de type « collecte » : lots indépendants consolidés localement.
struct CollectStrategy {
    item_chars: usize,
}

impl AiOperationStrategy for CollectStrategy {
    fn operation_type(&self) -> &'static str {
        "collect_test"
    }
    fn capability(&self) -> AiCapability {
        AiCapability::TextGeneration
    }
    fn semantic_version(&self) -> &'static str {
        "collect-v1"
    }
    fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
        // Volontairement hors budget : force le passage par Map.
        Ok(template("x ".repeat(200_000)))
    }
    fn map_items(&self, input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
        let ids = input["ids"].as_array().cloned().unwrap_or_default();
        Ok(ids
            .iter()
            .filter_map(Value::as_str)
            .map(|id| AiWorkItem {
                id: id.to_owned(),
                payload: serde_json::json!({"text": "mot ".repeat(self.item_chars / 4)}),
                provenance: Value::Null,
            })
            .collect())
    }
    fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
        serde_json::to_string(items)
            .map(template)
            .map_err(|error| AiError::Strategy(error.to_string()))
    }
    fn build_reduce(&self, _children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
        Err(AiError::Strategy("aucune réduction par le modèle attendue".to_owned()))
    }
    fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
        Ok(root.value)
    }
    fn accept_stage_result(
        &self,
        context: &AiStageContext<'_>,
        value: Value,
    ) -> Result<Value, AiError> {
        let AiStageInput::Map(batch) = context.input else {
            return Err(AiError::InvalidResult("étape inattendue".to_owned()));
        };
        let expected = batch.iter().map(|item| item.id.as_str()).collect::<Vec<_>>();
        let returned = value["outcome"]["ids"]
            .as_array()
            .map(|ids| ids.iter().filter_map(Value::as_str).collect::<Vec<_>>())
            .unwrap_or_default();
        if returned != expected {
            return Err(AiError::InvalidResult("preuves hors du lot".to_owned()));
        }
        // Normalisation : on checkpoint la charge utile, pas l'enveloppe.
        Ok(value["outcome"].clone())
    }
    fn reduction(&self) -> AiReduction {
        AiReduction::Local
    }
    fn reduce_locally(&self, children: Vec<AiStageResult>) -> Result<Value, AiError> {
        let ids = children
            .iter()
            .flat_map(|child| child.value["ids"].as_array().cloned().unwrap_or_default())
            .collect::<Vec<_>>();
        Ok(serde_json::json!({"ids": ids}))
    }
}

fn template(user_prompt: String) -> AiPromptTemplate {
    AiPromptTemplate {
        prompt_version: "collect-v1".to_owned(),
        system_prompt: "Return a JSON object.".to_owned(),
        user_prompt,
        response_schema: serde_json::json!({"type": "object"}),
        output_estimation_input: None,
        temperature: 0.0,
    }
}

fn profile() -> Result<ProviderProfile, Box<dyn std::error::Error>> {
    let mut profile = ProviderProfile::new(
        "extension-profile".to_owned(),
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

/// Taille d'unité qui tient seule dans un lot Map mais pas à deux, mesurée
/// avec le moteur lui-même plutôt que devinée.
fn item_chars(profile: &ProviderProfile) -> Result<usize, Box<dyn std::error::Error>> {
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let budgets = profile.token_budgets()?;
    let batches_for = |chars: usize, ids: &[&str]| -> Result<Option<usize>, AiError> {
        let strategy = CollectStrategy { item_chars: chars };
        let items = strategy.map_items(&serde_json::json!({"ids": ids}))?;
        match engine.pack_map_items(
            profile,
            &strategy,
            &items,
            budgets.map_input_tokens,
            budgets.map_output_tokens,
        ) {
            Ok(batches) => Ok(Some(batches.len())),
            Err(AiError::CannotReduce(_)) => Ok(None),
            Err(error) => Err(error),
        }
    };
    let mut chars = 64;
    while chars < 1_000_000 {
        if batches_for(chars, &["a"])? == Some(1) && batches_for(chars, &["a", "b"])? == Some(2) {
            return Ok(chars);
        }
        chars = chars * 5 / 4;
    }
    Err("aucune taille d'unité ne sépare les lots".into())
}

struct Harness {
    _directory: tempfile::TempDir,
    vault: Vault,
    profile: ProviderProfile,
    engine: AiExecutionEngine,
    provider: EchoIdsProvider,
    strategy: CollectStrategy,
}

impl Harness {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let profile = profile()?;
        let strategy = CollectStrategy { item_chars: item_chars(&profile)? };
        Ok(Self {
            _directory: directory,
            vault,
            profile,
            engine: AiExecutionEngine::new(ProviderRuntimeManager::new()),
            provider: EchoIdsProvider::default(),
            strategy,
        })
    }

    fn run(
        &self,
        operation_id: &str,
        ids: &[&str],
        events: &dyn AiEventSink,
        cancellation: Option<&AiCancellation>,
    ) -> Result<(Value, AiExecutionReport), AiError> {
        let input = serde_json::json!({"ids": ids});
        self.engine.execute(AiExecutionRequest {
            vault: &self.vault,
            operation_id: Some(operation_id),
            profile: &self.profile,
            provider: &self.provider,
            strategy: &self.strategy,
            input: &input,
            events,
            cancellation,
            run: AiRunOptions::default(),
        })
    }
}

#[test]
fn local_reduction_collects_independent_batches_without_model_reduce()
-> Result<(), Box<dyn std::error::Error>> {
    let harness = Harness::new()?;
    let operation_id = Uuid::now_v7().to_string();
    let (result, report) =
        harness.run(&operation_id, &["a", "b", "c"], &crate::NoopAiEventSink, None)?;
    assert_eq!(report.mode, AiExecutionMode::MapReduce);
    assert_eq!(report.map_units, 3, "une unité par lot attendue");
    assert_eq!(report.reduce_levels, 0);
    assert_eq!(result, serde_json::json!({"ids": ["a", "b", "c"]}));
    assert_eq!(harness.provider.calls()?.len(), 3, "aucun appel Reduce");
    Ok(())
}

#[test]
fn inserting_a_unit_keeps_checkpoints_of_unchanged_batches()
-> Result<(), Box<dyn std::error::Error>> {
    let harness = Harness::new()?;
    let operation_id = Uuid::now_v7().to_string();
    harness.run(&operation_id, &["a", "b", "c"], &crate::NoopAiEventSink, None)?;
    let (result, report) =
        harness.run(&operation_id, &["new", "a", "b", "c"], &crate::NoopAiEventSink, None)?;
    assert_eq!(result, serde_json::json!({"ids": ["new", "a", "b", "c"]}));
    assert_eq!(report.reused_checkpoints, 3);
    assert_eq!(harness.provider.calls()?.len(), 4, "seule la nouvelle unité est générée");
    Ok(())
}

#[test]
fn cancellation_interrupts_before_spending_and_the_operation_stays_resumable()
-> Result<(), Box<dyn std::error::Error>> {
    let harness = Harness::new()?;
    let operation_id = Uuid::now_v7().to_string();
    let cancellation = AiCancellation::new();
    cancellation.cancel();
    let events = CollectingEventSink::default();
    let cancelled = harness.run(&operation_id, &["a", "b"], &events, Some(&cancellation));
    assert!(matches!(cancelled, Err(AiError::Cancelled)));
    assert!(harness.provider.calls()?.is_empty());
    {
        let emitted = events.0.lock().map_err(|_| std::io::Error::other("mutex"))?;
        assert!(emitted.iter().any(|event| event.kind == AiEventKind::OperationInterrupted));
        assert!(!emitted.iter().any(|event| event.kind == AiEventKind::OperationFailed));
    }
    let (result, _) = harness.run(&operation_id, &["a", "b"], &crate::NoopAiEventSink, None)?;
    assert_eq!(result, serde_json::json!({"ids": ["a", "b"]}));
    assert_eq!(harness.provider.calls()?.len(), 2);
    Ok(())
}

/// Fournisseur sans politique de retry propre : le moteur l'enveloppe donc
/// dans la couche runtime (quotas, retry, télémétrie par tentative).
struct FlakyThenOkProvider(Mutex<u32>);

impl LlmProvider for FlakyThenOkProvider {
    fn id(&self) -> &'static str {
        "flaky"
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
        let mut calls = self.0.lock().map_err(|_| LlmError::Provider("mutex".to_owned()))?;
        *calls += 1;
        if *calls == 1 {
            return Err(LlmError::ProviderHttpStatus {
                status: 503,
                retry_after: None,
                message: "busy".to_owned(),
            });
        }
        Ok(StructuredResponse {
            provider_id: self.id().to_owned(),
            provider_profile_id: None,
            model: request.model.clone(),
            output_text: r#"{"final":true}"#.to_owned(),
            raw_response: None,
            usage: Some(crate::TokenUsage {
                input_tokens: Some(1_000),
                output_tokens: Some(500),
                total_tokens: Some(1_500),
                reasoning_tokens: None,
            }),
            finish_reason: Some("stop".to_owned()),
        })
    }
}

struct SmallOneShot;

impl AiOperationStrategy for SmallOneShot {
    fn operation_type(&self) -> &'static str {
        "telemetry_test"
    }
    fn capability(&self) -> AiCapability {
        AiCapability::TextGeneration
    }
    fn semantic_version(&self) -> &'static str {
        "telemetry-v1"
    }
    fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
        Ok(template("Return final true.".to_owned()))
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
        Ok(root.value)
    }
}

/// Fournisseur Ollama scripté : échoue toujours (503) ou répond toujours.
struct RouteProvider {
    fails: bool,
}

impl LlmProvider for RouteProvider {
    fn id(&self) -> &'static str {
        "ollama"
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
        if self.fails {
            return Err(LlmError::ProviderHttpStatus {
                status: 503,
                retry_after: None,
                message: "down".to_owned(),
            });
        }
        Ok(StructuredResponse {
            provider_id: self.id().to_owned(),
            provider_profile_id: None,
            model: request.model.clone(),
            output_text: r#"{"final":true}"#.to_owned(),
            raw_response: None,
            usage: None,
            finish_reason: Some("stop".to_owned()),
        })
    }
}

/// Après un fallback, la provenance enregistrée (checkpoint, manifeste,
/// rapport, événements) est celle de la route qui a réellement répondu.
#[test]
fn provenance_records_the_route_that_actually_answered_after_fallback()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
    let mut primary = profile()?;
    primary.id = "primary".to_owned();
    primary.retry_policy.max_attempts = 1;
    let mut secondary = profile()?;
    secondary.id = "secondary".to_owned();
    secondary.model = "secondary-model".to_owned();
    let chain = crate::FallbackProvider::new(vec![
        crate::ProviderRoute::available(primary.clone(), Box::new(RouteProvider { fails: true }))?,
        crate::ProviderRoute::available(secondary, Box::new(RouteProvider { fails: false }))?,
    ])?;
    let engine = AiExecutionEngine::new(ProviderRuntimeManager::new());
    let operation_id = Uuid::now_v7().to_string();
    let events = CollectingEventSink::default();
    let input = serde_json::json!({});
    let request = |events| AiExecutionRequest {
        vault: &vault,
        operation_id: Some(&operation_id),
        profile: &primary,
        provider: &chain,
        strategy: &SmallOneShot,
        input: &input,
        events,
        cancellation: None,
        run: AiRunOptions::default(),
    };
    let (_, report) = engine.execute(request(&events))?;
    assert_eq!(report.provider_profile_id, "primary", "profil demandé");
    assert_eq!(report.served_profile_ids, ["secondary"]);

    let checkpoint_dir =
        vault.root().join("ai").join("checkpoints").join(&operation_id).join("one_shot");
    let checkpoint_path =
        std::fs::read_dir(&checkpoint_dir)?.next().ok_or("checkpoint absent")??.path();
    let checkpoint: Value = serde_json::from_slice(&std::fs::read(checkpoint_path)?)?;
    assert_eq!(checkpoint["provider_profile_id"], "secondary");
    assert_eq!(checkpoint["model"], "secondary-model");
    assert_eq!(checkpoint["prompt_version"], "collect-v1");
    assert!(checkpoint["response_schema_fingerprint"].as_str().is_some_and(|fp| fp.len() == 64));

    let record = AiOperationStore::open(&vault)
        .list()?
        .into_iter()
        .find(|record| record.run_id.as_deref() == Some(operation_id.as_str()))
        .ok_or("appel absent")?;
    assert_eq!(record.provider.as_deref(), Some("ollama"), "type de fournisseur");
    assert_eq!(record.provider_profile_id.as_deref(), Some("secondary"));
    assert_eq!(record.model.as_deref(), Some("secondary-model"));
    let attempt = record.attempts.last().ok_or("tentative absente")?;
    assert_eq!(attempt.provider_profile_id.as_deref(), Some("secondary"));
    assert_eq!(checkpoint["call_id"].as_str(), Some(record.operation_id.as_str()));

    {
        let emitted = events.0.lock().map_err(|_| std::io::Error::other("mutex"))?;
        let switched = emitted
            .iter()
            .find(|event| event.kind == AiEventKind::FallbackSwitched)
            .ok_or("fallback_switched absent")?;
        assert_eq!(switched.provider_profile_id.as_deref(), Some("secondary"));
        assert_eq!(switched.model.as_deref(), Some("secondary-model"));
    }

    // Résultat réutilisé : la provenance réelle est conservée.
    let (_, report) = engine.execute(request(&events))?;
    assert!(report.reused_result);
    assert_eq!(report.served_profile_ids, ["secondary"]);
    Ok(())
}

/// Fournisseur compté, éventuellement lent, qui répond `{"final": <input>}`.
struct CountingProvider {
    calls: Mutex<u32>,
    delay: std::time::Duration,
    fail_first: bool,
}

impl CountingProvider {
    fn new(delay_ms: u64, fail_first: bool) -> Self {
        Self { calls: Mutex::new(0), delay: std::time::Duration::from_millis(delay_ms), fail_first }
    }
    fn calls(&self) -> Result<u32, std::io::Error> {
        self.calls.lock().map(|calls| *calls).map_err(|_| std::io::Error::other("mutex"))
    }
}

impl LlmProvider for CountingProvider {
    fn id(&self) -> &'static str {
        "counting"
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
        let call = {
            let mut calls =
                self.calls.lock().map_err(|_| LlmError::Provider("mutex".to_owned()))?;
            *calls += 1;
            *calls
        };
        std::thread::sleep(self.delay);
        if self.fail_first && call == 1 {
            return Err(LlmError::InvalidResponse("réponse tronquée".to_owned()));
        }
        Ok(StructuredResponse {
            provider_id: self.id().to_owned(),
            provider_profile_id: None,
            model: request.model.clone(),
            output_text: r#"{"final":true}"#.to_owned(),
            raw_response: None,
            usage: Some(crate::TokenUsage {
                input_tokens: Some(10),
                output_tokens: Some(5),
                total_tokens: Some(15),
                reasoning_tokens: None,
            }),
            finish_reason: Some("stop".to_owned()),
        })
    }
    fn manages_retry_policy(&self) -> bool {
        true
    }
}

struct RunHarness {
    _directory: tempfile::TempDir,
    vault: Vault,
    profile: ProviderProfile,
    engine: AiExecutionEngine,
    usage: Arc<crate::AiUsageStore>,
}

impl RunHarness {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
        let usage = Arc::new(crate::AiUsageStore::open_in_memory()?);
        let engine = AiExecutionEngine::new(ProviderRuntimeManager::new())
            .with_usage_store(Arc::clone(&usage));
        Ok(Self { _directory: directory, vault, profile: profile()?, engine, usage })
    }

    fn execute(
        &self,
        provider: &dyn LlmProvider,
        input: &Value,
        operation_id: Option<&str>,
        run: AiRunOptions<'_>,
    ) -> Result<(Value, AiExecutionReport), AiError> {
        self.engine.execute(AiExecutionRequest {
            vault: &self.vault,
            operation_id,
            profile: &self.profile,
            provider,
            strategy: &SmallOneShot,
            input,
            events: &crate::NoopAiEventSink,
            cancellation: None,
            run,
        })
    }
}

#[test]
fn completed_operation_is_found_and_reused_without_any_provider_call()
-> Result<(), Box<dyn std::error::Error>> {
    let harness = RunHarness::new()?;
    let provider = CountingProvider::new(0, false);
    let input = serde_json::json!({"source": "a"});
    let (first, report) = harness.execute(&provider, &input, None, AiRunOptions::default())?;
    assert!(!report.reused_result);
    let usage = report.usage.clone().ok_or("usage absent du rapport")?;
    assert_eq!(usage.request_count, 1);
    assert_eq!(usage.reported_total_tokens, 15);

    // Même entrées, sans identifiant : l'opération terminée est retrouvée.
    let (again, reused) = harness.execute(&provider, &input, None, AiRunOptions::default())?;
    assert_eq!(again, first);
    assert!(reused.reused_result);
    assert_eq!(reused.operation_id, report.operation_id);
    assert_eq!(provider.calls()?, 1, "aucun recalcul silencieux");

    let record = crate::AiRunStore::open(&harness.vault)
        .get(&report.operation_id)?
        .ok_or("manifeste d'opération absent")?;
    assert_eq!(record.state, crate::AiRunState::Completed);
    assert_eq!(record.operation_type, "telemetry_test");
    assert_eq!(record.executions, 1);
    Ok(())
}

#[test]
fn changed_inputs_create_a_new_operation_unless_a_business_key_ties_them()
-> Result<(), Box<dyn std::error::Error>> {
    let harness = RunHarness::new()?;
    let provider = CountingProvider::new(0, false);
    let (_, first) =
        harness.execute(&provider, &serde_json::json!({"v": 1}), None, AiRunOptions::default())?;
    let (_, changed) =
        harness.execute(&provider, &serde_json::json!({"v": 2}), None, AiRunOptions::default())?;
    assert_ne!(changed.operation_id, first.operation_id);
    assert!(!changed.reused_result);

    let keyed = AiRunOptions { business_key: Some("source-42"), ..AiRunOptions::default() };
    let (_, a) = harness.execute(&provider, &serde_json::json!({"v": 3}), None, keyed)?;
    let (_, b) = harness.execute(&provider, &serde_json::json!({"v": 4}), None, keyed)?;
    assert_eq!(b.operation_id, a.operation_id, "la clé métier relie les révisions");
    assert!(!b.reused_result, "entrées modifiées : le résultat précédent n'est pas servi");
    let record =
        crate::AiRunStore::open(&harness.vault).get(&b.operation_id)?.ok_or("manifeste absent")?;
    assert_eq!(record.executions, 2);
    assert_eq!(record.business_key.as_deref(), Some("source-42"));
    Ok(())
}

#[test]
fn explicit_recompute_creates_a_fresh_operation() -> Result<(), Box<dyn std::error::Error>> {
    let harness = RunHarness::new()?;
    let provider = CountingProvider::new(0, false);
    let input = serde_json::json!({"source": "a"});
    let (_, first) = harness.execute(&provider, &input, None, AiRunOptions::default())?;
    let recompute =
        AiRunOptions { policy: crate::AiRunPolicy::Recompute, ..AiRunOptions::default() };
    let (_, fresh) = harness.execute(&provider, &input, None, recompute)?;
    assert_ne!(fresh.operation_id, first.operation_id);
    assert_eq!(fresh.reused_checkpoints, 0);
    assert_eq!(provider.calls()?, 2);
    let refused = harness.execute(&provider, &input, Some(&first.operation_id), recompute);
    assert!(matches!(refused, Err(AiError::Configuration(_))));
    Ok(())
}

#[test]
fn recompute_or_resume_resumes_an_incomplete_operation_and_recomputes_a_completed_one()
-> Result<(), Box<dyn std::error::Error>> {
    let harness = RunHarness::new()?;
    let provider = CountingProvider::new(0, true);
    let input = serde_json::json!({"source": "a"});
    let policy =
        AiRunOptions { policy: crate::AiRunPolicy::RecomputeOrResume, ..AiRunOptions::default() };
    // Le premier appel échoue : l'opération reste incomplète.
    assert!(harness.execute(&provider, &input, None, policy).is_err());
    let failed =
        crate::AiRunStore::open(&harness.vault).list()?.pop().ok_or("opération échouée absente")?;
    assert_ne!(failed.state, crate::AiRunState::Completed);
    // Le même lancement reprend cette opération au lieu d'en créer une autre.
    let (_, resumed) = harness.execute(&provider, &input, None, policy)?;
    assert_eq!(resumed.operation_id, failed.operation_id);
    // Terminée : un nouveau lancement demandé recalcule dans une nouvelle opération.
    let (_, fresh) = harness.execute(&provider, &input, None, policy)?;
    assert_ne!(fresh.operation_id, failed.operation_id);
    assert!(!fresh.reused_result);
    Ok(())
}

#[test]
fn concurrent_executions_of_one_operation_never_call_the_provider_twice()
-> Result<(), Box<dyn std::error::Error>> {
    let harness = RunHarness::new()?;
    let provider = CountingProvider::new(300, false);
    let input = serde_json::json!({"source": "a"});
    let operation_id = Uuid::now_v7().to_string();
    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(|| {
            harness.execute(&provider, &input, Some(&operation_id), AiRunOptions::default())
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        let second =
            harness.execute(&provider, &input, Some(&operation_id), AiRunOptions::default());
        (first.join(), second)
    });
    let first = first.map_err(|_| "thread paniqué")?;
    assert!(first.is_ok());
    assert!(matches!(second, Err(AiError::OperationInProgress(ref id)) if *id == operation_id));
    assert_eq!(provider.calls()?, 1);
    Ok(())
}

#[test]
fn concurrent_new_operations_with_the_same_inputs_call_the_provider_once()
-> Result<(), Box<dyn std::error::Error>> {
    let harness = RunHarness::new()?;
    let provider = CountingProvider::new(300, false);
    let input = serde_json::json!({"source": "nouvelle"});
    let (first, second) = std::thread::scope(|scope| {
        let first =
            scope.spawn(|| harness.execute(&provider, &input, None, AiRunOptions::default()));
        std::thread::sleep(std::time::Duration::from_millis(100));
        let second = harness.execute(&provider, &input, None, AiRunOptions::default());
        (first.join(), second)
    });
    let first = first.map_err(|_| "thread paniqué")?;
    assert!(first.is_ok());
    assert!(matches!(second, Err(AiError::OperationInProgress(_))));
    assert_eq!(provider.calls()?, 1);
    Ok(())
}

fn usage_sample(
    harness: &RunHarness,
    stage: &str,
    output_tokens: u64,
    finish_reason: &str,
) -> crate::AiUsageEvent {
    crate::AiUsageEvent {
        occurred_at: chrono::Utc::now(),
        operation_id: None,
        operation_type: SmallOneShot.operation_type().to_owned(),
        capability: "text_generation".to_owned(),
        provider_profile_id: harness.profile.id.clone(),
        provider_kind: harness.profile.kind.as_str().to_owned(),
        model: harness.profile.model.clone(),
        status: "succeeded".to_owned(),
        estimated_input_tokens: 100,
        reported_input_tokens: Some(100),
        reported_output_tokens: Some(output_tokens),
        reported_total_tokens: None,
        duration_ms: 1,
        retry_count: 0,
        record_kind: crate::AiUsageRecordKind::HttpAttempt,
        stage: Some(stage.to_owned()),
        unit_id: None,
        attempt_number: Some(1),
        failure_code: None,
        quota_wait_ms: 0,
        finish_reason: Some(finish_reason.to_owned()),
        cost: None,
        currency: None,
        pricing_version: None,
        reserved_output_tokens: None,
        input_audio_bytes: None,
        input_audio_ms: None,
    }
}

#[test]
fn output_estimation_is_calibrated_on_observed_usage_and_frozen_for_resumes()
-> Result<(), Box<dyn std::error::Error>> {
    let harness = RunHarness::new()?;
    for _ in 0..4 {
        harness.usage.record(&usage_sample(&harness, "map", 40, "stop"))?;
    }
    // Une consolidation tronquée ajoute la marge de regroupement Reduce.
    harness.usage.record(&usage_sample(&harness, "reduce-0001", 40, "length"))?;
    let margin = harness.profile.model_contract.output_estimation.reduce_group_shrink_percent;
    let expected = u8::try_from((40 + u64::from(margin)).min(100))?;

    let provider = CountingProvider::new(0, true);
    let input = serde_json::json!({"source": "calibration"});
    assert!(harness.execute(&provider, &input, None, AiRunOptions::default()).is_err());
    let runs = crate::AiRunStore::open(&harness.vault);
    let record = runs.list()?.pop().ok_or("opération absente")?;
    assert_eq!(record.calibrated_output_percent, Some(expected));

    // De nouvelles mesures ne modifient pas les budgets d'une reprise.
    for _ in 0..20 {
        harness.usage.record(&usage_sample(&harness, "map", 95, "stop"))?;
    }
    let (_, report) = harness.execute(&provider, &input, None, AiRunOptions::default())?;
    assert_eq!(report.operation_id, record.operation_id);
    assert_eq!(report.calibrated_output_percent, Some(expected));
    let record = runs.get(&record.operation_id)?.ok_or("manifeste absent")?;
    assert_eq!(record.calibrated_output_percent, Some(expected));

    // Une nouvelle opération recalibre sur l'usage observé.
    let (_, fresh) = harness.execute(
        &provider,
        &serde_json::json!({"source": "autre"}),
        None,
        AiRunOptions::default(),
    )?;
    assert!(fresh.calibrated_output_percent.is_some_and(|percent| percent > expected));
    Ok(())
}

#[test]
fn failed_operation_is_recorded_then_resumed_with_cumulative_usage()
-> Result<(), Box<dyn std::error::Error>> {
    let harness = RunHarness::new()?;
    let provider = CountingProvider::new(0, true);
    let input = serde_json::json!({"source": "a"});
    let failed = harness.execute(&provider, &input, None, AiRunOptions::default());
    assert!(failed.is_err());
    let runs = crate::AiRunStore::open(&harness.vault);
    let record = runs.list()?.pop().ok_or("opération absente")?;
    assert_eq!(record.state, crate::AiRunState::Failed);
    assert!(record.failure_code.is_some());
    assert_eq!(runs.result(&record.operation_id)?, None);

    // Sans identifiant, l'opération incomplète aux mêmes entrées est reprise.
    let (_, report) = harness.execute(&provider, &input, None, AiRunOptions::default())?;
    assert_eq!(report.operation_id, record.operation_id);
    let record = runs.get(&record.operation_id)?.ok_or("manifeste absent")?;
    assert_eq!(record.state, crate::AiRunState::Completed);
    assert_eq!(record.executions, 2);
    let usage = report.usage.ok_or("usage absent")?;
    assert_eq!(usage.request_count, 2, "usage cumulé de toutes les exécutions");

    let by_operation = harness.usage.summary(&crate::AiUsageQuery {
        operation_id: Some(record.operation_id.clone()),
        provider_kind: Some("counting".to_owned()),
        ..crate::AiUsageQuery::default()
    })?;
    assert_eq!(by_operation.request_count, 2);
    let other = harness.usage.summary(&crate::AiUsageQuery {
        provider_kind: Some("gemini".to_owned()),
        ..crate::AiUsageQuery::default()
    })?;
    assert_eq!(other.request_count, 0);
    Ok(())
}

#[test]
fn every_http_attempt_is_metered_priced_and_announced() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let vault = Vault::initialize(directory.path().join("vault"), "UTC")?;
    let mut profile = profile()?;
    profile.retry_policy = crate::RetryPolicy {
        max_attempts: 2,
        base_delay_ms: 1,
        max_delay_ms: 1,
        jitter_percent: 0,
        ..crate::RetryPolicy::default()
    };
    profile.pricing = Some(crate::ProviderPricing {
        version: "2026-12".to_owned(),
        currency: "EUR".to_owned(),
        input_per_million: 1.0,
        output_per_million: 4.0,
    });
    let usage = Arc::new(crate::AiUsageStore::open_in_memory()?);
    let engine =
        AiExecutionEngine::new(ProviderRuntimeManager::new()).with_usage_store(Arc::clone(&usage));
    let provider = FlakyThenOkProvider(Mutex::new(0));
    let events = CollectingEventSink::default();
    let operation_id = Uuid::now_v7().to_string();
    engine.execute(AiExecutionRequest {
        vault: &vault,
        operation_id: Some(&operation_id),
        profile: &profile,
        provider: &provider,
        strategy: &SmallOneShot,
        input: &serde_json::json!({}),
        events: &events,
        cancellation: None,
        run: AiRunOptions::default(),
    })?;

    let attempts = usage.list(&crate::AiUsageQuery::default(), 10)?;
    assert_eq!(attempts.len(), 2, "une ligne par tentative HTTP, aucune ligne logique en double");
    let failed =
        attempts.iter().find(|row| row.status == "failed").ok_or("tentative échouée absente")?;
    assert_eq!(failed.failure_code.as_deref(), Some("HTTP 503"));
    assert_eq!(failed.attempt_number, Some(1));
    assert_eq!(failed.cost, None, "sans usage communiqué, aucun coût n'est inventé");
    let succeeded = attempts.iter().find(|row| row.status == "succeeded").ok_or("succès absent")?;
    assert_eq!(succeeded.attempt_number, Some(2));
    assert_eq!(succeeded.stage.as_deref(), Some("one_shot"));
    assert_eq!(succeeded.record_kind, crate::AiUsageRecordKind::HttpAttempt);
    let cost = succeeded.cost.ok_or("coût absent")?;
    assert!((cost - 0.003).abs() < 1e-12);
    assert_eq!(succeeded.pricing_version.as_deref(), Some("2026-12"));

    let emitted = events.0.lock().map_err(|_| std::io::Error::other("mutex"))?;
    let retry = emitted
        .iter()
        .find(|event| event.kind == AiEventKind::RetryScheduled)
        .ok_or("retry_scheduled absent")?;
    assert_eq!(retry.message.as_deref(), Some("HTTP 503"));
    let sequences = emitted.iter().map(|event| event.sequence).collect::<Vec<_>>();
    assert!(
        sequences.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "séquence continue : {sequences:?}"
    );
    assert_eq!(sequences.first(), Some(&1));
    Ok(())
}
