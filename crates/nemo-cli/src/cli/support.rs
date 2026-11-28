use super::*;

/// Résout les profils réellement autorisés pour une opération IA.
///
/// En mode primaire uniquement, cette fonction ne consulte même pas le registre
/// des profils secondaires : un fallback absent, invalide ou de qualité inférieure
/// ne peut donc pas être initialisé accidentellement.
pub(super) fn resolve_provider_route_profiles(
    registry: &ProviderRegistry,
    primary_profile: &ProviderProfile,
    no_fallback: bool,
    fallback_error_context: &'static str,
) -> Result<Vec<ProviderProfile>> {
    if no_fallback {
        return Ok(vec![primary_profile.clone()]);
    }

    registry
        .fallback_chain(&primary_profile.id)
        .with_context(|| fallback_error_context.to_owned())
}

pub(super) fn run_git_history(vault_root: &Path, git_args: &[OsString]) -> Result<ExitCode> {
    run_git_history_with_binary(vault_root, git_args, OsStr::new("git"))
}

pub(super) fn run_git_history_with_binary(
    vault_root: &Path,
    git_args: &[OsString],
    binary: &OsStr,
) -> Result<ExitCode> {
    let output = std::process::Command::new(binary)
        .args(git_args)
        .current_dir(vault_root)
        .stdin(Stdio::inherit())
        .output()
        .with_context(|| format!("impossible de lancer Git depuis {}", vault_root.display()))?;
    if !output.stdout.is_empty() {
        let stdout = io::stdout();
        super::output::render_paragraph_to(
            &mut stdout.lock(),
            &String::from_utf8_lossy(&output.stdout),
            false,
            stdout.is_terminal(),
        )?;
    }
    if !output.stderr.is_empty() {
        let stderr = io::stderr();
        super::output::render_paragraph_to(
            &mut stderr.lock(),
            &String::from_utf8_lossy(&output.stderr),
            false,
            stderr.is_terminal(),
        )?;
    }
    let code = output.status.code().unwrap_or(1);
    Ok(ExitCode::from(u8::try_from(code).unwrap_or(1)))
}

enum DigestProgressMessage {
    Event(ExecutionProgress),
    Finish,
}

pub(super) struct DigestProgressReporter {
    started_at: Instant,
    tick: usize,
    json: bool,
    stderr_is_terminal: bool,
    sender: Option<mpsc::Sender<DigestProgressMessage>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl DigestProgressReporter {
    pub(super) fn new(json: bool) -> Result<Self> {
        let started_at = Instant::now();
        let stderr_is_terminal = io::stderr().is_terminal();
        let (sender, worker) = if stderr_is_terminal && !json {
            let (sender, receiver) = mpsc::channel();
            let worker = thread::Builder::new().name("nemo-digest-progress".to_owned()).spawn(
                move || {
                    let mut current = ExecutionProgress::activity("Démarrage du digest");
                    let mut history = VecDeque::new();
                    history.push_back(current.message.clone());
                    let mut tick = 0_usize;
                    loop {
                        match receiver.recv_timeout(Duration::from_millis(100)) {
                            Ok(DigestProgressMessage::Event(event)) => {
                                if history.back() != Some(&event.message) {
                                    history.push_back(event.message.clone());
                                    while history.len() > 4 {
                                        history.pop_front();
                                    }
                                }
                                current = event;
                            }
                            Ok(DigestProgressMessage::Finish)
                            | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                        }
                        render_digest_spinner(&current, started_at, &mut tick);
                    }
                    let _ = super::output::finish_transient_stderr();
                    if history.len() > 1 {
                        let mut model = nemo_core::PresentationModel::with_title("Étapes récentes");
                        model.add_list(nemo_core::PresentationList::bullet(history));
                        let _ = super::output::emit_model_to_stderr(false, &model);
                    }
                },
            )?;
            (Some(sender), Some(worker))
        } else {
            (None, None)
        };
        Ok(Self { started_at, tick: 0, json, stderr_is_terminal, sender, worker })
    }

    pub(super) fn report(&mut self, event: ExecutionProgress) {
        if let Some(sender) = &self.sender {
            if sender.send(DigestProgressMessage::Event(event.clone())).is_ok() {
                return;
            }
            self.sender = None;
        }
        render_progress_event(
            event,
            self.started_at,
            &mut self.tick,
            self.json,
            self.stderr_is_terminal,
        );
    }

    /// Adapte le flux d'événements applicatifs au reporter de progression historique du Digest.
    pub(super) fn report_operation_event(&mut self, event: OperationEvent) {
        let operation_id = event.operation_id;
        let ai_operation_id = event.ai_operation_id;
        let run_id = event.run_id;
        let mut progress = match event.kind {
            OperationEventKind::Started => {
                ExecutionProgress::activity("Démarrage de l'opération Digest")
            }
            OperationEventKind::StepStarted { step } => ExecutionProgress::step_started(step),
            OperationEventKind::Progress { percent, message } => ExecutionProgress {
                percent,
                message,
                kind: nemo_core::ExecutionProgressKind::Activity,
                operation_id: None,
                ai_operation_id: None,
                run_id: None,
            },
            OperationEventKind::Informational { message } => {
                ExecutionProgress::informational(message)
            }
            OperationEventKind::Warning { message } => ExecutionProgress::warning(message),
            OperationEventKind::Error { message } => ExecutionProgress::error(message),
            OperationEventKind::IntermediateResult { name } => {
                ExecutionProgress::intermediate_result(name)
            }
            OperationEventKind::InteractionRequested(request) => {
                ExecutionProgress::interaction_requested(request)
            }
            OperationEventKind::Failed { failure } => {
                ExecutionProgress::error(format!("{} ({})", failure.message, failure.code))
            }
            OperationEventKind::Completed => {
                ExecutionProgress::informational("Opération Digest terminée")
            }
        };
        progress = progress.with_operation_id(operation_id);
        if let Some(ai_operation_id) = ai_operation_id {
            progress = progress.with_ai_operation_id(ai_operation_id);
        }
        if let Some(run_id) = run_id {
            progress = progress.with_run_id(run_id);
        }
        self.report(progress);
    }

    pub(super) fn finish(&mut self) -> Result<()> {
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(DigestProgressMessage::Finish);
        } else {
            finish_progress_line(self.stderr_is_terminal, self.json);
        }
        if let Some(worker) = self.worker.take() {
            worker.join().map_err(|_| {
                anyhow::anyhow!("le rendu de progression du digest s'est interrompu")
            })?;
        }
        Ok(())
    }
}

enum OperationProgressMessage {
    Event(ExecutionProgress),
    Finish,
}

/// Reporter commun pour les opérations longues de la CLI.
/// Sur terminal, un worker rafraîchit le spinner même lorsque l'adaptateur externe
/// (Poppler, Tesseract, Whisper ou un fournisseur distant) ne fournit pas de progression.
pub(super) struct OperationProgressReporter {
    started_at: Instant,
    tick: usize,
    json: bool,
    stderr_is_terminal: bool,
    sender: Option<mpsc::SyncSender<OperationProgressMessage>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl OperationProgressReporter {
    pub(super) fn new(operation_name: &'static str, json: bool) -> Result<Self> {
        let started_at = Instant::now();
        let stderr_is_terminal = io::stderr().is_terminal();
        let (sender, worker) = if stderr_is_terminal && !json {
            let (sender, receiver) = mpsc::sync_channel(1);
            let worker = thread::Builder::new()
                .name(format!("nemo-progress-{operation_name}"))
                .spawn(move || {
                    let mut current =
                        ExecutionProgress::activity(format!("Démarrage de {operation_name}"));
                    let mut tick = 0_usize;
                    loop {
                        match receiver.recv_timeout(Duration::from_millis(100)) {
                            Ok(OperationProgressMessage::Event(event)) => current = event,
                            Ok(OperationProgressMessage::Finish)
                            | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                        }
                        render_progress_event(
                            current.clone(),
                            started_at,
                            &mut tick,
                            false,
                            true,
                        );
                    }
                    finish_progress_line(true, false);
                })?;
            (Some(sender), Some(worker))
        } else {
            (None, None)
        };

        Ok(Self { started_at, tick: 0, json, stderr_is_terminal, sender, worker })
    }

    pub(super) fn report(&mut self, event: ExecutionProgress) {
        let sender_disconnected = match self.sender.as_ref() {
            Some(sender) => match sender.try_send(OperationProgressMessage::Event(event.clone())) {
                Ok(()) | Err(mpsc::TrySendError::Full(_)) => return,
                Err(mpsc::TrySendError::Disconnected(_)) => true,
            },
            None => false,
        };
        if sender_disconnected {
            self.sender = None;
        }
        render_progress_event(
            event,
            self.started_at,
            &mut self.tick,
            self.json,
            self.stderr_is_terminal,
        );
    }

    pub(super) fn finish(&mut self) -> Result<()> {
        if let Some(sender) = self.sender.take() {
            let _sent = sender.try_send(OperationProgressMessage::Finish);
        } else {
            finish_progress_line(self.stderr_is_terminal, self.json);
        }
        if let Some(worker) = self.worker.take() {
            worker.join().map_err(|_| {
                anyhow::anyhow!("le rendu de progression de l'opération s'est interrompu")
            })?;
        }
        Ok(())
    }
}

fn render_digest_spinner(event: &ExecutionProgress, started_at: Instant, tick: &mut usize) {
    const SPINNER: [&str; 4] = ["|", "/", "-", "\\"];
    let symbol = SPINNER[*tick % SPINNER.len()];
    *tick = tick.wrapping_add(1);
    let seconds = started_at.elapsed().as_secs();
    let _render_result = super::output::render_transient_stderr(
        &format!("{symbol} {} · {:02}:{:02}", event.message, seconds / 60, seconds % 60),
        true,
    );
}

/// Exécute un traitement long derrière le contrat d'événements commun et conserve les
/// diagnostics natifs pour la CLI. Le renderer historique ne reçoit que la progression utile.
pub(super) fn run_with_cli_operation_events<T, F>(
    operation_name: &'static str,
    json: bool,
    execute: F,
) -> Result<T>
where
    F: FnOnce(&mut nemo_core::ProgressCallback<'_>) -> Result<T, nemo_app::AppError>,
{
    let mut reporter = OperationProgressReporter::new(operation_name, json)?;
    let result = {
        let mut on_event = |event: OperationEvent| {
            let operation_id = event.operation_id;
            let ai_operation_id = event.ai_operation_id;
            let run_id = event.run_id;
            let mut progress = match event.kind {
                OperationEventKind::Started => {
                    ExecutionProgress::activity(format!("Démarrage de {operation_name}"))
                }
                OperationEventKind::StepStarted { step } => ExecutionProgress::step_started(step),
                OperationEventKind::Progress { percent, message } => ExecutionProgress {
                    percent,
                    message,
                    kind: nemo_core::ExecutionProgressKind::Activity,
                    operation_id: None,
                    ai_operation_id: None,
                    run_id: None,
                },
                OperationEventKind::Informational { message } => {
                    ExecutionProgress::informational(message)
                }
                OperationEventKind::Warning { message } => ExecutionProgress::warning(message),
                OperationEventKind::Error { message } => ExecutionProgress::error(message),
                OperationEventKind::IntermediateResult { name } => {
                    ExecutionProgress::intermediate_result(name)
                }
                OperationEventKind::InteractionRequested(request) => {
                    ExecutionProgress::interaction_requested(request)
                }
                OperationEventKind::Failed { failure } => {
                    ExecutionProgress::error(format!("{} ({})", failure.message, failure.code))
                }
                OperationEventKind::Completed => {
                    ExecutionProgress::informational("Opération terminée")
                }
            };
            progress = progress.with_operation_id(operation_id);
            if let Some(ai_operation_id) = ai_operation_id {
                progress = progress.with_ai_operation_id(ai_operation_id);
            }
            if let Some(run_id) = run_id {
                progress = progress.with_run_id(run_id);
            }
            reporter.report(progress);
        };

        nemo_app::run_with_operation_events(operation_name, None, &mut on_event, execute)
    };
    reporter.finish()?;
    Ok(result?)
}

/// Exécute une opération qui peut demander une action explicite à l'interface terminal.
/// Les demandes sont validées dans la couche applicative ; le terminal ne renvoie que des actions
/// typées et le flux d'événements reste identique à celui des autres opérations.
pub(super) fn run_with_cli_interaction_events<T, F>(
    operation_name: &'static str,
    execute: F,
) -> Result<T>
where
    F: FnOnce(&mut nemo_app::OperationContext<'_>) -> Result<T, nemo_app::AppError>,
{
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        bail!(
            "cette opération nécessite une interface interactive ; utilise les commandes explicites ou `--yes`"
        );
    }

    let started_at = Instant::now();
    let stderr_is_terminal = io::stderr().is_terminal();
    let mut tick = 0_usize;
    let mut prompt_error = None;
    let result = {
        let mut on_event = |event: OperationEvent| {
            // L'action_callback affiche la demande et recueille la réponse ; ne pas doubler le prompt.
            if matches!(&event.kind, OperationEventKind::InteractionRequested(_)) {
                return;
            }
            let operation_id = event.operation_id;
            let ai_operation_id = event.ai_operation_id;
            let run_id = event.run_id;
            let mut progress = match event.kind {
                OperationEventKind::Started => {
                    ExecutionProgress::activity(format!("Démarrage de {operation_name}"))
                }
                OperationEventKind::StepStarted { step } => ExecutionProgress::step_started(step),
                OperationEventKind::Progress { percent, message } => ExecutionProgress {
                    percent,
                    message,
                    kind: nemo_core::ExecutionProgressKind::Activity,
                    operation_id: None,
                    ai_operation_id: None,
                    run_id: None,
                },
                OperationEventKind::Informational { message } => {
                    ExecutionProgress::informational(message)
                }
                OperationEventKind::Warning { message } => ExecutionProgress::warning(message),
                OperationEventKind::Error { message } => ExecutionProgress::error(message),
                OperationEventKind::IntermediateResult { name } => {
                    ExecutionProgress::intermediate_result(name)
                }
                OperationEventKind::InteractionRequested(request) => {
                    ExecutionProgress::interaction_requested(request)
                }
                OperationEventKind::Failed { failure } => {
                    ExecutionProgress::error(format!("{} ({})", failure.message, failure.code))
                }
                OperationEventKind::Completed => {
                    ExecutionProgress::informational("Opération terminée")
                }
            };
            progress = progress.with_operation_id(operation_id);
            if let Some(ai_operation_id) = ai_operation_id {
                progress = progress.with_ai_operation_id(ai_operation_id);
            }
            if let Some(run_id) = run_id {
                progress = progress.with_run_id(run_id);
            }
            render_progress_event(progress, started_at, &mut tick, false, stderr_is_terminal);
        };
        let mut action_callback =
            |request: &nemo_core::InteractionRequest| match prompt_operation_action(request) {
                Ok(action) => Some(action),
                Err(error) => {
                    prompt_error = Some(error);
                    None
                }
            };

        nemo_app::run_with_interaction_events(
            operation_name,
            None,
            &mut on_event,
            &mut action_callback,
            execute,
        )
    };
    finish_progress_line(stderr_is_terminal, false);
    if let Some(error) = prompt_error {
        return Err(error);
    }
    Ok(result?)
}

fn prompt_operation_action(
    request: &nemo_core::InteractionRequest,
) -> Result<nemo_core::OperationAction> {
    use nemo_core::{InteractionKind, OperationAction};

    let prompt = nemo_core::redact_secrets(&request.prompt);
    let request_id = request.id.clone();
    match &request.kind {
        InteractionKind::Confirmation => {
            let accepted = prompt_yes_no(&prompt)?;
            Ok(OperationAction::Confirm { request_id, accepted })
        }
        InteractionKind::Choice => {
            let display_options = request
                .options
                .iter()
                .map(|option| nemo_core::redact_secrets(option))
                .collect::<Vec<_>>();
            let index = prompt_function_key_choice(&prompt, &display_options)?;
            let selected = request
                .options
                .get(index)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("choix invalide pour cette interaction"))?;
            Ok(OperationAction::Choose { request_id, selected })
        }
        InteractionKind::Text => {
            let value = prompt_line(&format!("{prompt} > "))?;
            Ok(OperationAction::Text { request_id, value })
        }
    }
}

pub(super) fn render_progress_event(
    event: ExecutionProgress,
    started_at: Instant,
    tick: &mut usize,
    json: bool,
    stderr_is_terminal: bool,
) {
    let elapsed = started_at.elapsed();
    let elapsed_ms = elapsed.as_millis();
    if json {
        let data = serde_json::json!({
            "event": "progress",
            "elapsed_ms": elapsed_ms,
            "operation_id": event.operation_id,
            "ai_operation_id": event.ai_operation_id,
            "run_id": event.run_id,
            "percent": event.percent,
            "kind": event.kind.redacted(),
            "message": nemo_core::redact_secrets(&event.message),
        });
        let mut model = nemo_core::PresentationModel::with_title("Progression").with_data(data);
        model.add_paragraph(nemo_core::redact_secrets(&event.message));
        let _render_result = super::output::emit_model_to_stderr(true, &model);
        return;
    }

    let seconds = elapsed.as_secs();
    let display_message = match &event.kind {
        nemo_core::ExecutionProgressKind::Activity => event.message.clone(),
        nemo_core::ExecutionProgressKind::StepStarted => format!("Étape : {}", event.message),
        nemo_core::ExecutionProgressKind::Informational => event.message.clone(),
        nemo_core::ExecutionProgressKind::Warning => format!("Attention : {}", event.message),
        nemo_core::ExecutionProgressKind::Error => format!("Échec : {}", event.message),
        nemo_core::ExecutionProgressKind::IntermediateResult { name } => {
            format!("Résultat intermédiaire disponible : {name}")
        }
        nemo_core::ExecutionProgressKind::InteractionRequested(request) => {
            format!("Interaction requise : {}", nemo_core::redact_secrets(&request.prompt))
        }
    };
    let message = match event.percent {
        Some(percent) => {
            let filled = ((percent as usize * 24) / 100).min(24);
            let bar = format!("{}{}", "━".repeat(filled), "─".repeat(24 - filled));
            let eta = if percent > 0 {
                let remaining_ms = elapsed_ms
                    .saturating_mul(100u128.saturating_sub(percent as u128))
                    / percent as u128;
                let remaining_seconds = (remaining_ms / 1000) as u64;
                format!(" · reste ~{:02}:{:02}", remaining_seconds / 60, remaining_seconds % 60)
            } else {
                String::new()
            };
            let symbol = if stderr_is_terminal {
                const SPINNER: [&str; 4] = ["|", "/", "-", "\\"];
                let symbol = SPINNER[*tick % SPINNER.len()];
                *tick = tick.wrapping_add(1);
                symbol
            } else {
                "•"
            };
            format!(
                "{symbol} {}  {bar} [{percent:3}%] · {:02}:{:02}{eta}",
                display_message,
                seconds / 60,
                seconds % 60
            )
        }
        None => {
            let symbol = if stderr_is_terminal {
                const SPINNER: [&str; 4] = ["|", "/", "-", "\\"];
                let symbol = SPINNER[*tick % SPINNER.len()];
                *tick = tick.wrapping_add(1);
                symbol
            } else {
                "•"
            };
            format!("{symbol} {} · {:02}:{:02}", display_message, seconds / 60, seconds % 60)
        }
    };
    let _render_result = super::output::render_transient_stderr(&message, stderr_is_terminal);
}

pub(super) fn finish_progress_line(stderr_is_terminal: bool, json: bool) {
    if stderr_is_terminal && !json {
        let _render_result = super::output::finish_transient_stderr();
    }
}

fn add_short_references(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Array(items) => {
            for item in items {
                add_short_references(item);
            }
        }
        serde_json::Value::Object(fields) => {
            if let Some(serde_json::Value::String(id)) = fields.get("id") {
                if let Some(reference) = short_ref_from_str(id) {
                    fields.insert("ref".to_owned(), serde_json::Value::String(reference));
                }
            }
            for child in fields.values_mut() {
                add_short_references(child);
            }
        }
        _ => {}
    }
}

pub(super) fn emit<T: Serialize>(json: bool, value: &T) -> Result<()> {
    let value = presentation_data_value(value)?;
    let model = presentation::presentation_model(&value);
    emit_presentation(json, &model)
}

/// Prépare les données métier à associer au modèle commun. Les références courtes sont
/// des identifiants de navigation du contrat applicatif, pas une couche de compatibilité.
pub(super) fn presentation_data_value<T: Serialize + ?Sized>(
    value: &T,
) -> Result<serde_json::Value> {
    let mut value = serde_json::to_value(value)?;
    add_short_references(&mut value);
    Ok(value)
}

pub(super) fn presentation_from_data<T: Serialize + ?Sized>(
    title: impl Into<String>,
    value: &T,
) -> Result<nemo_core::PresentationModel> {
    Ok(nemo_core::PresentationModel::with_title(title).with_data(presentation_data_value(value)?))
}

/// Émet un modèle via le point de sortie commun, indépendamment du domaine métier.
pub(super) fn emit_presentation(json: bool, model: &nemo_core::PresentationModel) -> Result<()> {
    super::output::emit_model(json, model)
}

#[allow(dead_code)]
pub(super) fn emit_table(
    json: bool,
    title: impl Into<String>,
    headers: &[&str],
    rows: &[Vec<String>],
    status_columns: &[usize],
) -> Result<()> {
    let mut model = nemo_core::PresentationModel::with_title(title);
    let mut table = nemo_core::PresentationTable::new(headers.iter().copied());
    table.status_columns = status_columns.to_vec();
    for row in rows {
        table.add_row(row.iter().cloned());
    }
    model.add_table(table);
    emit_presentation(json, &model)
}

#[cfg(test)]
mod support_contract_tests {
    use super::{presentation_from_data, resolve_provider_route_profiles};
    use crate::cli::{ProviderKind, ProviderProfile, ProviderRegistry};
    use nemo_core::{JsonRenderer, PresentationRenderer};
    use serde::Serialize;

    fn profile(id: &str) -> ProviderProfile {
        ProviderProfile::new(id.to_owned(), ProviderKind::OpenAi, format!("{id}-model"))
    }

    fn registry(providers: Vec<ProviderProfile>) -> ProviderRegistry {
        ProviderRegistry {
            schema_version: ProviderRegistry::CURRENT_SCHEMA_VERSION,
            default_provider: Some("primary".to_owned()),
            providers,
        }
    }

    #[test]
    fn primary_only_never_resolves_or_initializes_configured_fallback_profiles()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut primary = profile("primary");
        // Le secondaire est volontairement absent du registre. Le mode primaire
        // doit rester utilisable sans tenter de résoudre la chaîne configurée.
        primary.fallback_profiles = vec!["missing-secondary".to_owned()];
        let registry = registry(vec![primary.clone()]);

        let routes = resolve_provider_route_profiles(
            &registry,
            &primary,
            true,
            "résolution fallback inattendue",
        )?;

        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].id, "primary");
        assert_eq!(routes[0].model, "primary-model");
        Ok(())
    }

    #[test]
    fn fallback_enabled_keeps_the_configured_transitive_order()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut primary = profile("primary");
        primary.fallback_profiles = vec!["secondary".to_owned()];
        let mut secondary = profile("secondary");
        secondary.fallback_profiles = vec!["local".to_owned()];
        let local = profile("local");
        let registry = registry(vec![primary.clone(), secondary, local]);

        let routes = resolve_provider_route_profiles(
            &registry,
            &primary,
            false,
            "impossible de résoudre la chaîne fallback",
        )?;

        assert_eq!(
            routes.iter().map(|route| route.id.as_str()).collect::<Vec<_>>(),
            ["primary", "secondary", "local"]
        );
        Ok(())
    }

    #[derive(Serialize)]
    struct ExampleRecord {
        id: String,
        name: String,
    }

    #[test]
    fn presentation_from_data_accepts_unsized_slice_payloads()
    -> Result<(), Box<dyn std::error::Error>> {
        let records = [
            ExampleRecord {
                id: "01a21523-6a0e-7249-85e6-a9c5b181699d".to_owned(),
                name: "Cours A".to_owned(),
            },
            ExampleRecord {
                id: "01a21523-6a0e-7249-85e6-a9c5b181699e".to_owned(),
                name: "Cours B".to_owned(),
            },
        ];
        let model = presentation_from_data("Cours", records.as_slice())?;
        let rendered = PresentationRenderer::render(&JsonRenderer::new(true), &model)?;
        let value: serde_json::Value = serde_json::from_str(&rendered)?;

        assert_eq!(value["data"].as_array().map(Vec::len), Some(2));
        assert_eq!(value["data"][0]["name"], "Cours A");
        assert_eq!(value["data"][1]["name"], "Cours B");
        assert!(value.get("sections").is_some());
        Ok(())
    }

    #[test]
    fn presentation_from_data_exposes_the_data_envelope_and_short_reference()
    -> Result<(), Box<dyn std::error::Error>> {
        let record = ExampleRecord {
            id: "01a21523-6a0e-7249-85e6-a9c5b181699d".to_owned(),
            name: "Cours de démonstration".to_owned(),
        };
        let model = presentation_from_data("Cours", &record)?;
        let rendered = PresentationRenderer::render(&JsonRenderer::new(true), &model)?;
        let value: serde_json::Value = serde_json::from_str(&rendered)?;

        assert_eq!(value["data"]["name"], "Cours de démonstration");
        assert_eq!(value["data"]["id"], "01a21523-6a0e-7249-85e6-a9c5b181699d");
        assert_eq!(value["data"]["ref"], "01a2a9c5b181699d");
        assert!(value.get("sections").is_some());
        Ok(())
    }
}
