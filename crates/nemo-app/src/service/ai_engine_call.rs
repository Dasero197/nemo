//! Appel du moteur `nemo-ai` depuis les cas d'usage, avec relais de la progression.
//!
//! Partagé par le Digest, la compaction, l'enrichissement et les questions.

use super::*;
use nemo_ai::{
    AiCancellation, AiError, AiEvent, AiEventKind, AiEventSink, AiExecutionReport, AiRoute,
    AiRouteOperation, AiRunOptions, AiRunPolicy,
};
use std::sync::mpsc;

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
    execute_on_engine_noting_cancellation(call, run_id, progress, |_| {})
}

/// Comme [`execute_on_engine`], et appelle `on_cancelled` (avec l'identifiant
/// d'opération observé) quand l'opération s'arrête sur une annulation, tant que
/// l'activité d'arrêt est encore déclarée : après sa fin, un arrêt confirmé
/// termine le processus sans laisser le temps d'enregistrer l'interruption.
pub(super) fn execute_on_engine_noting_cancellation(
    call: EngineCall<'_>,
    run_id: &str,
    progress: &mut ProgressCallback<'_>,
    on_cancelled: impl FnOnce(Option<&str>),
) -> (EngineOutcome, Option<String>) {
    let (sender, receiver) = mpsc::channel();
    let mut observed_operation_id = None;
    // Arrêt propre : l'opération est une activité annulable. Une demande d'arrêt
    // (Ctrl+C confirmé, fermeture du terminal) l'arrête à son prochain point sûr,
    // en état reprenable.
    let _activity = nemo_shutdown::activity(call.label.to_owned());
    let cancellation = AiCancellation::new();
    let cancel_on_shutdown = cancellation.clone();
    let _subscription = nemo_shutdown::token().on_request(move || cancel_on_shutdown.cancel());
    // `nemo jobs cancel` : la surveillance du job (ouverte par l'appelant) arrête
    // l'opération aussitôt, y compris l'appel en cours au fournisseur.
    let cancel_on_task = cancellation.clone();
    let _task_subscription = nemo_shutdown::task::on_cancel(move || cancel_on_task.cancel());
    let cancellation = &cancellation;
    let joined = std::thread::scope(|scope| {
        let worker = scope.spawn(move || {
            let sink = ChannelEventSink(sender);
            call.route.execute(AiRouteOperation {
                vault: call.vault,
                operation_id: call.operation_id,
                strategy: call.strategy,
                input: call.input,
                events: &sink,
                cancellation: Some(cancellation),
                run: AiRunOptions { business_key: None, policy: call.policy },
            })
        });
        // Le canal se ferme quand le thread de travail se termine.
        let mut relay = AiProgressRelay::default();
        for event in receiver {
            if observed_operation_id.is_none() {
                observed_operation_id = Some(event.operation_id.clone());
            }
            progress(relay.relay(&event, run_id, call.label));
        }
        worker.join()
    });
    let outcome = joined.unwrap_or_else(|_| {
        Err(AiError::Strategy("l'exécution IA s'est arrêtée brutalement".to_owned()))
    });
    if matches!(outcome, Err(AiError::Cancelled)) {
        let _protection = nemo_shutdown::protect("Enregistrement de l'interruption");
        on_cancelled(observed_operation_id.as_deref());
    }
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

/// Cause lisible d'une bascule : profil abandonné, erreur traduite et durée de pause.
/// Le message moteur a la forme `profil (code)` ; seul un code connu est interprété.
fn fallback_reason(event: &AiEvent) -> String {
    let message = event.message.as_deref().unwrap_or_default();
    let (from, code) = match message.split_once(" (") {
        Some((from, code)) => (from, code.trim_end_matches(')')),
        None => ("", message),
    };
    let meaning = match code {
        "HTTP 503" => "HTTP 503, serveur du fournisseur surchargé",
        "HTTP 429" => "HTTP 429, limite du fournisseur atteinte",
        "HTTP 529" => "HTTP 529, serveur du fournisseur surchargé",
        "HTTP 500" | "HTTP 502" | "HTTP 504" => "erreur serveur du fournisseur",
        "HTTP 408" => "délai de réponse dépassé",
        "" => "indisponible",
        other => nemo_ai::failure_code_label(other).unwrap_or(other),
    };
    let from =
        if from.is_empty() { "le profil précédent".to_owned() } else { format!("`{from}`") };
    let pause = event
        .retry_after_ms
        .filter(|wait| *wait > 0)
        .map(|wait| {
            let until = chrono::Local::now()
                .checked_add_signed(chrono::TimeDelta::milliseconds(
                    i64::try_from(wait).unwrap_or(i64::MAX / 2),
                ))
                .map(|clock| format!(" jusqu'à {}", clock.format("%H:%M:%S")))
                .unwrap_or_default();
            format!(", écarté{until} (encore {})", human_wait(wait))
        })
        .unwrap_or_default();
    format!("{from} indisponible ({meaning}){pause}")
}

/// Traduit les événements du moteur en progression applicative, sans secret.
///
/// Le relais retient le compteur d'unités de l'étape en cours : un appel
/// fournisseur, une unité validée ou une attente de quota s'affichent avec
/// « Map 4/10 » et la barre de progression, pas seulement le nom de l'étape.
#[derive(Default)]
pub(super) struct AiProgressRelay {
    stage: Option<String>,
    completed: u64,
    total: u64,
    /// Profils de secours déjà annoncés : chaque requête repart du profil
    /// principal, la même bascule n'est signalée en avertissement qu'une fois.
    announced_fallbacks: std::collections::BTreeSet<String>,
}

impl AiProgressRelay {
    /// « reprise vers 11/12 09:00 », à l'heure de la machine, pour une attente
    /// d'au moins une heure (quota journalier). Les quotas sont communs à tous
    /// les vaults : l'heure affichée ne dépend donc d'aucun vault.
    fn resume_clock(wait_ms: u64) -> Option<String> {
        if wait_ms < 3_600_000 {
            return None;
        }
        let resume = chrono::Local::now()
            .checked_add_signed(chrono::TimeDelta::milliseconds(i64::try_from(wait_ms).ok()?))?;
        Some(format!("reprise vers {} heure locale", resume.format("%d/%m %H:%M")))
    }

    fn percent(&self) -> Option<u8> {
        (self.total > 0)
            .then(|| u8::try_from(self.completed.saturating_mul(100) / self.total).unwrap_or(100))
    }

    fn counter(&self) -> String {
        if self.total > 0 { format!(" {}/{}", self.completed, self.total) } else { String::new() }
    }

    fn with_counter(&self, message: String) -> ExecutionProgress {
        match self.percent() {
            Some(percent) => ExecutionProgress::percentage(percent, message),
            None => ExecutionProgress::activity(message),
        }
    }

    pub(super) fn relay(
        &mut self,
        event: &AiEvent,
        run_id: &str,
        label: &str,
    ) -> ExecutionProgress {
        if event.stage != self.stage {
            self.stage.clone_from(&event.stage);
            self.completed = 0;
            self.total = 0;
        }
        if let (Some(completed), Some(total)) = (event.completed_units, event.total_units) {
            self.completed = completed;
            self.total = total;
        }
        let stage = stage_label(event.stage.as_deref());
        let progress = match event.kind {
            AiEventKind::OperationStarted => {
                ExecutionProgress::step_started(format!("{label} (nemo-ai)"))
            }
            AiEventKind::StageStarted if self.total > 0 => ExecutionProgress::step_started(
                format!("Étape {stage} — {} unité(s) à traiter", self.total),
            ),
            AiEventKind::StageStarted => ExecutionProgress::step_started(format!("Étape {stage}")),
            AiEventKind::RequestStarted => {
                let unit = if self.total > 0 {
                    format!(" (unité {}/{})", (self.completed + 1).min(self.total), self.total)
                } else {
                    String::new()
                };
                self.with_counter(format!("{stage} : appel au fournisseur{unit}"))
            }
            AiEventKind::QuotaWait => {
                let quota = event.quota.as_deref().unwrap_or("fournisseur");
                // Une attente de concurrence n'a pas de durée connue : la place
                // se libère quand l'appel en cours (autre commande Nemo) se termine.
                let detail = event.retry_after_ms.map_or_else(
                    || {
                        "un autre appel Nemo occupe le profil ; reprise dès qu'il se termine"
                            .to_owned()
                    },
                    |wait| {
                        let resume = Self::resume_clock(wait)
                            .map(|clock| format!(", {clock}"))
                            .unwrap_or_default();
                        format!("{}{resume}", human_wait(wait))
                    },
                );
                ExecutionProgress::informational(format!(
                    "{stage} : attente imposée par la limite `{quota}` ({detail})"
                ))
            }
            AiEventKind::RetryScheduled => ExecutionProgress::warning(format!(
                "{stage} : nouvelle tentative dans {}",
                human_wait(event.retry_after_ms.unwrap_or_default())
            )),
            AiEventKind::FallbackSwitched => {
                let profile = event.provider_profile_id.as_deref().unwrap_or("suivant");
                if self.announced_fallbacks.insert(profile.to_owned()) {
                    ExecutionProgress::warning(format!(
                        "Bascule vers le profil de secours `{profile}` : {}",
                        fallback_reason(event)
                    ))
                } else {
                    self.with_counter(format!("{stage} : profil de secours `{profile}`"))
                }
            }
            AiEventKind::CheckpointReused => self.with_counter(format!(
                "{stage}{} : unité déjà validée, réutilisée",
                self.counter()
            )),
            AiEventKind::CheckpointSaved => self
                .with_counter(format!("{stage}{} : unité validée et enregistrée", self.counter())),
            AiEventKind::Progress => self.with_counter(format!(
                "{stage}{} {}",
                self.counter(),
                if self.total <= 1 { "unité" } else { "unités" }
            )),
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
                "Échec de la génération IA : {}",
                event
                    .message
                    .as_deref()
                    .map_or("erreur", |code| { nemo_ai::failure_code_label(code).unwrap_or(code) })
            )),
            AiEventKind::Unknown => ExecutionProgress::activity("Événement IA"),
        };
        progress.with_ai_operation_id(event.operation_id.clone()).with_run_id(run_id.to_owned())
    }
}

/// Durée lisible : « 850 ms », « 12 s », « 2 min 05 s ».
fn human_wait(milliseconds: u64) -> String {
    match milliseconds {
        0..1_000 => format!("{milliseconds} ms"),
        1_000..60_000 => format!("{} s", milliseconds.div_ceil(1_000)),
        60_000..3_600_000 => {
            let seconds = milliseconds.div_ceil(1_000);
            format!("{} min {:02} s", seconds / 60, seconds % 60)
        }
        _ => {
            let minutes = milliseconds.div_ceil(60_000);
            format!("{} h {:02} min", minutes / 60, minutes % 60)
        }
    }
}

#[cfg(test)]
mod progress_relay_tests {
    use super::{AiProgressRelay, human_wait};
    use nemo_ai::{AiEvent, AiEventKind};

    fn stage_event(kind: AiEventKind, completed: u64, total: u64) -> AiEvent {
        let mut event = AiEvent::new("op", kind);
        event.stage = Some("map".to_owned());
        event.completed_units = Some(completed);
        event.total_units = Some(total);
        event
    }

    #[test]
    fn relay_carries_the_stage_counter_onto_every_event() {
        let mut relay = AiProgressRelay::default();
        let started = relay.relay(&stage_event(AiEventKind::StageStarted, 0, 10), "run", "Digest");
        assert!(started.message.contains("10 unité(s)"));
        let _saved =
            relay.relay(&stage_event(AiEventKind::CheckpointSaved, 3, 10), "run", "Digest");
        let mut request = AiEvent::new("op", AiEventKind::RequestStarted);
        request.stage = Some("map".to_owned());
        let calling = relay.relay(&request, "run", "Digest");
        assert!(calling.message.contains("unité 4/10"), "{}", calling.message);
        assert_eq!(calling.percent, Some(30));
    }

    #[test]
    fn long_quota_waits_show_the_local_resume_time() {
        let mut relay = AiProgressRelay::default();
        let mut wait = AiEvent::new("op", AiEventKind::QuotaWait);
        wait.stage = Some("map".to_owned());
        wait.quota = Some("requests_per_day".to_owned());
        wait.retry_after_ms = Some(5 * 3_600_000);
        let daily = relay.relay(&wait, "run", "Digest");
        assert!(daily.message.contains("5 h 00 min"), "{}", daily.message);
        assert!(daily.message.contains("reprise vers"), "{}", daily.message);
        assert!(daily.message.contains("heure locale"), "{}", daily.message);
        wait.retry_after_ms = Some(9_000);
        let short = relay.relay(&wait, "run", "Digest");
        assert!(!short.message.contains("reprise vers"), "{}", short.message);
    }

    #[test]
    fn relay_announces_each_fallback_profile_once() {
        let mut relay = AiProgressRelay::default();
        let fallback = |profile: &str| {
            let mut event = AiEvent::new("op", AiEventKind::FallbackSwitched);
            event.stage = Some("map".to_owned());
            event.provider_profile_id = Some(profile.to_owned());
            event.message = Some("gemini-3-5-flash-lite (HTTP 503)".to_owned());
            event.retry_after_ms = Some(30_000);
            event
        };
        let first = relay.relay(&fallback("gemini-3-6-flash"), "run", "Digest");
        let again = relay.relay(&fallback("gemini-3-6-flash"), "run", "Digest");
        let other = relay.relay(&fallback("gemini-3-8-flash"), "run", "Digest");
        assert!(first.message.starts_with("Bascule"), "{}", first.message);
        assert!(first.message.contains("serveur du fournisseur surchargé"), "{}", first.message);
        assert!(first.message.contains("encore 30 s"), "{}", first.message);
        assert!(!again.message.starts_with("Bascule"), "{}", again.message);
        assert!(other.message.starts_with("Bascule"), "{}", other.message);
    }

    #[test]
    fn relay_resets_the_counter_on_a_new_stage() {
        let mut relay = AiProgressRelay::default();
        let _map = relay.relay(&stage_event(AiEventKind::Progress, 10, 10), "run", "Digest");
        let mut reduce = AiEvent::new("op", AiEventKind::RequestStarted);
        reduce.stage = Some("reduce-1".to_owned());
        let calling = relay.relay(&reduce, "run", "Digest");
        assert_eq!(calling.percent, None);
        assert!(!calling.message.contains("10/10"));
    }

    #[test]
    fn waits_are_human_readable() {
        assert_eq!(human_wait(850), "850 ms");
        assert_eq!(human_wait(12_000), "12 s");
        assert_eq!(human_wait(125_000), "2 min 05 s");
        assert_eq!(human_wait(15 * 3_600_000 + 12 * 60_000), "15 h 12 min");
    }
}

#[cfg(test)]
mod job_cancellation_tests {
    use super::{EngineCall, execute_on_engine_noting_cancellation};
    use nemo_ai::{
        AiCapability, AiError, AiExecutionEngine, AiOperationStrategy, AiPromptTemplate, AiRoute,
        AiRunPolicy, AiStageResult, AiWorkItem, LlmError, LlmProvider, ProviderCapabilities,
        ProviderKind, ProviderProfile, ProviderStructuredOutputMode, StructuredRequest,
        StructuredResponse,
    };
    use serde_json::Value;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    /// Fournisseur lent : le premier appel signale qu'il est parti, puis dure.
    struct SlowProvider {
        calls: Arc<AtomicUsize>,
        started: Arc<AtomicBool>,
    }

    impl LlmProvider for SlowProvider {
        fn id(&self) -> &'static str {
            "slow-test-provider"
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
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.started.store(true, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(600));
            Ok(StructuredResponse {
                provider_id: self.id().to_owned(),
                provider_profile_id: Some("slow-profile".to_owned()),
                model: request.model.clone(),
                output_text: r#"{"leaves":1}"#.to_owned(),
                raw_response: None,
                usage: None,
                finish_reason: Some("stop".to_owned()),
            })
        }
        fn manages_retry_policy(&self) -> bool {
            true
        }
    }

    /// Contenu trop gros pour un seul appel : plusieurs appels Map seraient faits.
    struct ManyCalls;

    fn template(version: &str, user_prompt: String) -> AiPromptTemplate {
        AiPromptTemplate {
            prompt_version: version.to_owned(),
            system_prompt: "Return JSON.".to_owned(),
            user_prompt,
            response_schema: serde_json::json!({"type": "object"}),
            output_estimation_input: None,
            temperature: 0.0,
        }
    }

    impl AiOperationStrategy for ManyCalls {
        fn operation_type(&self) -> &'static str {
            "job_cancellation_test"
        }
        fn capability(&self) -> AiCapability {
            AiCapability::TextGeneration
        }
        fn semantic_version(&self) -> &'static str {
            "job-cancellation-v1"
        }
        fn build_one_shot(&self, _input: &Value) -> Result<AiPromptTemplate, AiError> {
            Ok(template("one-shot-v1", "source ".repeat(20_000)))
        }
        fn map_items(&self, _input: &Value) -> Result<Vec<AiWorkItem>, AiError> {
            Ok((0..4)
                .map(|index| AiWorkItem {
                    id: format!("source-{index:02}"),
                    payload: serde_json::json!({"content": "x".repeat(7_000)}),
                    provenance: Value::Null,
                })
                .collect())
        }
        fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
            serde_json::to_string(items)
                .map(|text| template("map-v1", text))
                .map_err(|error| AiError::Strategy(error.to_string()))
        }
        fn build_reduce(&self, children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
            serde_json::to_string(children)
                .map(|text| template("reduce-v1", text))
                .map_err(|error| AiError::Strategy(error.to_string()))
        }
        fn finalize(&self, root: AiStageResult) -> Result<Value, AiError> {
            Ok(root.value)
        }
    }

    #[test]
    fn a_cancelled_job_stops_the_engine_before_the_next_provider_call()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = nemo_vault::Vault::initialize(directory.path().join("vault"), "UTC")?;
        let mut profile = ProviderProfile::new(
            "slow-profile".to_owned(),
            ProviderKind::Ollama,
            "test-model".to_owned(),
        );
        profile.max_context_tokens = Some(16_384);
        profile.max_input_tokens = Some(4_096);
        profile.max_supported_output_tokens = Some(4_096);
        profile.structured_output_mode = ProviderStructuredOutputMode::JsonObject;
        profile.token_budget_ratios.map_input_context_divisor = 1;
        profile.token_budget_ratios.map_output_capacity_divisor = 4;
        profile.token_budget_ratios.reduce_input_context_divisor = 4;
        profile.model_contract.output_estimation.expected_output_percent_of_input = 15;
        profile.validate()?;
        let calls = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(AtomicBool::new(false));
        let provider = SlowProvider { calls: Arc::clone(&calls), started: Arc::clone(&started) };
        let execution = AiExecutionEngine::in_memory();
        let input = serde_json::json!({});
        let call = EngineCall {
            vault: &vault,
            route: AiRoute { profile: &profile, provider: &provider, execution: &execution },
            strategy: &ManyCalls,
            input: &input,
            operation_id: None,
            policy: AiRunPolicy::default(),
            label: "Test",
        };
        // `nemo jobs cancel` est constaté pendant le premier appel au fournisseur.
        let probe_started = Arc::clone(&started);
        let _watch = nemo_shutdown::task::watch(Duration::from_millis(10), move || {
            probe_started.load(Ordering::SeqCst)
        });
        let noted = AtomicBool::new(false);
        let (outcome, _) = execute_on_engine_noting_cancellation(call, "run", &mut |_| {}, |_| {
            noted.store(true, Ordering::SeqCst);
        });
        assert!(matches!(outcome, Err(AiError::Cancelled)), "{outcome:?}");
        assert_eq!(calls.load(Ordering::SeqCst), 1, "aucun second appel au fournisseur");
        assert!(noted.load(Ordering::SeqCst));
        Ok(())
    }
}
