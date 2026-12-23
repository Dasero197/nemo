//! Rendu de la progression des opérations longues : reporters, événements applicatifs,
//! minuteur et interactions en cours d'opération.
use super::*;

enum DigestProgressMessage {
    Event(ExecutionProgress, super::output::PresentationEventClass),
    Finish,
}

pub(crate) struct DigestProgressReporter {
    tick: usize,
    json: bool,
    stderr_is_terminal: bool,
    sender: Option<mpsc::Sender<DigestProgressMessage>>,
    worker: Option<thread::JoinHandle<()>>,
    /// Surveillance du focus du terminal pendant l'opération (notifications).
    _focus: Option<nemo_notify::focus::Watch>,
}

impl DigestProgressReporter {
    pub(crate) fn new(json: bool) -> Result<Self> {
        let stderr_is_terminal = stderr_is_tty();
        let (sender, worker) = if stderr_is_terminal && !json {
            let (sender, receiver) = mpsc::channel();
            let worker = thread::Builder::new().name("nemo-digest-progress".to_owned()).spawn(
                move || {
                    let mut current = ExecutionProgress::activity("Démarrage du digest");
                    let mut history = VecDeque::new();
                    history.push_back(nemo_core::redact_secrets(&current.message));
                    let mut tick = 0_usize;
                    loop {
                        let mut render_current = true;
                        match receiver.recv_timeout(Duration::from_millis(100)) {
                            Ok(DigestProgressMessage::Event(event, class)) => {
                                if class != super::output::PresentationEventClass::Progress {
                                    render_progress_event_with_class(
                                        event, class, &mut tick, false, true,
                                    );
                                    render_current = false;
                                } else {
                                    let safe_message = nemo_core::redact_secrets(&event.message);
                                    if history.back() != Some(&safe_message) {
                                        history.push_back(safe_message);
                                        while history.len() > 4 {
                                            history.pop_front();
                                        }
                                    }
                                    current = event;
                                }
                            }
                            Ok(DigestProgressMessage::Finish)
                            | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                        }
                        if render_current {
                            render_digest_spinner(&current, &mut tick);
                        }
                    }
                    let _ = super::output::finish_transient_stderr();
                    if history.len() > 1 {
                        let mut model = nemo_core::PresentationModel::with_title("Étapes récentes");
                        model.add_list(nemo_core::PresentationList::bullet(history));
                        let _ = super::output::emit_event_to_stderr(
                            false,
                            super::output::PresentationEventClass::Notification,
                            &model,
                        );
                    }
                },
            )?;
            (Some(sender), Some(worker))
        } else {
            (None, None)
        };
        // Pas de clavier lu pendant une opération : le focus peut être surveillé.
        let focus = (stderr_is_terminal && !json).then(nemo_notify::focus::monitor);
        Ok(Self { tick: 0, json, stderr_is_terminal, sender, worker, _focus: focus })
    }

    pub(crate) fn report(&mut self, event: ExecutionProgress) {
        let class = class_for_progress_event(&event);
        self.report_with_class(event, class);
    }

    fn report_with_class(
        &mut self,
        event: ExecutionProgress,
        class: super::output::PresentationEventClass,
    ) {
        if let Some(sender) = &self.sender {
            if sender.send(DigestProgressMessage::Event(event.clone(), class)).is_ok() {
                return;
            }
            self.sender = None;
        }
        render_progress_event_with_class(
            event,
            class,
            &mut self.tick,
            self.json,
            self.stderr_is_terminal,
        );
    }

    /// Adapte le flux d'événements applicatifs au reporter de progression du Digest.
    pub(crate) fn report_operation_event(&mut self, event: OperationEvent) {
        let operation_id = event.operation_id;
        let ai_operation_id = event.ai_operation_id;
        let run_id = event.run_id;
        use super::output::PresentationEventClass as EventClass;
        let (mut progress, class) = match event.kind {
            OperationEventKind::Started => (
                ExecutionProgress::activity("Démarrage de l'opération Digest"),
                EventClass::TaskStarted,
            ),
            OperationEventKind::StepStarted { step } => {
                (ExecutionProgress::step_started(step), EventClass::Progress)
            }
            OperationEventKind::Progress { percent, message } => (
                ExecutionProgress {
                    percent,
                    message,
                    kind: nemo_core::ExecutionProgressKind::Activity,
                    operation_id: None,
                    ai_operation_id: None,
                    run_id: None,
                },
                EventClass::Progress,
            ),
            OperationEventKind::Informational { message } => {
                (ExecutionProgress::informational(message), EventClass::Notification)
            }
            OperationEventKind::Warning { message } => {
                (ExecutionProgress::warning(message), EventClass::Warning)
            }
            OperationEventKind::Error { message } => {
                (ExecutionProgress::error(message), EventClass::Error)
            }
            OperationEventKind::IntermediateResult { name } => {
                (ExecutionProgress::intermediate_result(name), EventClass::Result)
            }
            OperationEventKind::InteractionRequested(request) => {
                (ExecutionProgress::interaction_requested(request), EventClass::Interaction)
            }
            OperationEventKind::Failed { failure } => (
                ExecutionProgress::error(format!("{} ({})", failure.message, failure.code)),
                EventClass::Error,
            ),
            OperationEventKind::Completed => (
                ExecutionProgress::informational("Opération Digest terminée"),
                EventClass::TaskCompleted,
            ),
        };
        progress = progress.with_operation_id(operation_id);
        if let Some(ai_operation_id) = ai_operation_id {
            progress = progress.with_ai_operation_id(ai_operation_id);
        }
        if let Some(run_id) = run_id {
            progress = progress.with_run_id(run_id);
        }
        self.report_with_class(progress, class);
    }

    pub(crate) fn finish(&mut self) -> Result<()> {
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
    Event(ExecutionProgress, super::output::PresentationEventClass),
    Finish,
}

/// Reporter commun pour les opérations longues de la CLI.
/// Le renderer décide si les progressions sont visibles ou si elles sont filtrées.
pub(crate) struct OperationProgressReporter {
    tick: usize,
    json: bool,
    stderr_is_terminal: bool,
    sender: Option<mpsc::SyncSender<OperationProgressMessage>>,
    worker: Option<thread::JoinHandle<()>>,
    /// Surveillance du focus du terminal pendant l'opération (notifications).
    _focus: Option<nemo_notify::focus::Watch>,
}

impl OperationProgressReporter {
    pub(crate) fn new(operation_name: &'static str, json: bool) -> Result<Self> {
        let stderr_is_terminal = stderr_is_tty();
        let (sender, worker) = if stderr_is_terminal && !json {
            let (sender, receiver) = mpsc::sync_channel(1);
            let worker = thread::Builder::new()
                .name(format!("nemo-progress-{operation_name}"))
                .spawn(move || {
                    let mut current = ExecutionProgress::activity(start_message(operation_name));
                    let mut current_class = super::output::PresentationEventClass::Progress;
                    let mut last_progress_percent = None;
                    let mut tick = 0_usize;
                    let operation_started = std::time::Instant::now();
                    let mut step_started = operation_started;
                    loop {
                        let mut render_current = true;
                        match receiver.recv_timeout(Duration::from_millis(100)) {
                            Ok(OperationProgressMessage::Event(mut event, class)) => {
                                if class == super::output::PresentationEventClass::TaskStarted
                                    || event.kind == nemo_core::ExecutionProgressKind::StepStarted
                                {
                                    step_started = std::time::Instant::now();
                                }
                                if class == super::output::PresentationEventClass::TaskStarted {
                                    last_progress_percent = None;
                                    current = event.clone();
                                    current_class = super::output::PresentationEventClass::Progress;
                                }
                                if class != super::output::PresentationEventClass::Progress {
                                    render_progress_event_with_class(
                                        event, class, &mut tick, false, true,
                                    );
                                    render_current = false;
                                } else {
                                    // Une activité/heartbeat sans mesure ne doit pas effacer
                                    // la dernière progression moteur connue ni la faire régresser.
                                    event.percent = retain_visible_progress_percent(
                                        &mut last_progress_percent,
                                        event.percent,
                                    );
                                    current = event;
                                    current_class = class;
                                }
                            }
                            Ok(OperationProgressMessage::Finish)
                            | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                        }
                        if render_current {
                            let mut shown = current.clone();
                            shown.message = format!(
                                "{} · {}",
                                shown.message,
                                elapsed_label(step_started.elapsed(), operation_started.elapsed())
                            );
                            render_progress_event_with_class(
                                shown,
                                current_class,
                                &mut tick,
                                false,
                                true,
                            );
                        }
                    }
                    finish_progress_line(true, false);
                })?;
            (Some(sender), Some(worker))
        } else {
            (None, None)
        };

        // Pas de clavier lu pendant une opération : le focus peut être surveillé.
        let focus = (stderr_is_terminal && !json).then(nemo_notify::focus::monitor);
        Ok(Self { tick: 0, json, stderr_is_terminal, sender, worker, _focus: focus })
    }

    fn report_with_class(
        &mut self,
        event: ExecutionProgress,
        class: super::output::PresentationEventClass,
    ) {
        if let Some(sender) = self.sender.as_ref() {
            match sender.send(OperationProgressMessage::Event(event.clone(), class)) {
                Ok(()) => return,
                Err(_) => self.sender = None,
            }
        }
        render_progress_event_with_class(
            event,
            class,
            &mut self.tick,
            self.json,
            self.stderr_is_terminal,
        );
    }

    pub(crate) fn finish(&mut self) -> Result<()> {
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

/// Minuteur de la ligne de progression : durée de l'étape, puis durée totale
/// quand l'opération a déjà enchaîné plusieurs étapes.
fn elapsed_label(step: Duration, total: Duration) -> String {
    let step_label = format_elapsed(step);
    if total.as_secs() > step.as_secs() {
        format!("{step_label} (total {})", format_elapsed(total))
    } else {
        step_label
    }
}

/// « 7 s », « 2 min 05 s », « 1 h 03 min ».
fn format_elapsed(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3_600 => format!("{} min {:02} s", seconds / 60, seconds % 60),
        _ => format!("{} h {:02} min", seconds / 3_600, (seconds % 3_600) / 60),
    }
}

fn retain_visible_progress_percent(last: &mut Option<u8>, incoming: Option<u8>) -> Option<u8> {
    if let Some(percent) = incoming {
        let retained = (*last).map_or(percent, |previous| previous.max(percent));
        *last = Some(retained);
    }
    *last
}

fn render_digest_spinner(event: &ExecutionProgress, tick: &mut usize) {
    const SPINNER: [&str; 4] = ["|", "/", "-", "\\"];
    let symbol = SPINNER[*tick % SPINNER.len()];
    *tick = tick.wrapping_add(1);
    let safe_message = nemo_core::redact_secrets(&event.message);
    let _render_result = super::output::render_transient_progress_stderr(
        &format!("{symbol} {safe_message}"),
        "Digest",
        nemo_core::BadgeTone::Info,
        true,
    );
}

/// Ce que fait une opération, en français, pour la ligne de démarrage. L'identifiant
/// technique (`search.rebuild`) ne s'affiche jamais.
fn operation_label(operation_name: &str) -> &'static str {
    match operation_name {
        "audio.capture.start" => "démarrage de la capture audio",
        "audio.capture.stop" => "arrêt de la capture audio",
        "audio.capture.pause" => "pause de la capture audio",
        "audio.capture.resume" => "reprise de la capture audio",
        "audio.capture.recover" => "récupération de la capture audio",
        "audio.inspect" => "analyse du fichier audio",
        "audio.normalize" => "normalisation de l'audio",
        "audio.transcribe" => "transcription",
        "audio.transcribe.preflight" => "contrôle avant la transcription",
        "backup.create" => "création de la sauvegarde",
        "backup.restore" => "restauration de la sauvegarde",
        "backup.verify" => "vérification de la sauvegarde",
        "compact.run" => "compaction des extraits",
        "digest.prepare" => "préparation du digest",
        "export" => "export du package",
        "export.documents" => "export des documents",
        "import.plan" => "analyse du package à importer",
        "import.verify" => "vérification du package",
        "import.apply" => "import du package",
        "ingest.add" => "ajout de la ressource",
        "pdf.extract" => "extraction du PDF",
        "questions.generate" => "génération des questions",
        "review.confirm" => "relecture",
        "search.rebuild" => "reconstruction de l'index de recherche",
        "topics.suggest" => "suggestion des thèmes",
        "transcript.recover" => "récupération de la transcription",
        _ => "opération",
    }
}

fn start_message(operation_name: &str) -> String {
    format!("Démarrage : {}", operation_label(operation_name))
}

/// Adapte les événements applicatifs au renderer central et préserve les erreurs de domaine.
pub(crate) fn run_with_cli_operation_events<T, F>(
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
            // Hors `--json`, l'appelant affiche l'erreur de domaine : la répéter ici avec
            // un code interne l'annoncerait deux fois.
            if !json && matches!(event.kind, OperationEventKind::Failed { .. }) {
                return;
            }
            let operation_id = event.operation_id;
            let ai_operation_id = event.ai_operation_id;
            let run_id = event.run_id;
            use super::output::PresentationEventClass as EventClass;
            let (mut progress, class) = match event.kind {
                OperationEventKind::Started => (
                    ExecutionProgress::activity(start_message(operation_name)),
                    EventClass::TaskStarted,
                ),
                OperationEventKind::StepStarted { step } => {
                    (ExecutionProgress::step_started(step), EventClass::Progress)
                }
                OperationEventKind::Progress { percent, message } => (
                    ExecutionProgress {
                        percent,
                        message,
                        kind: nemo_core::ExecutionProgressKind::Activity,
                        operation_id: None,
                        ai_operation_id: None,
                        run_id: None,
                    },
                    EventClass::Progress,
                ),
                OperationEventKind::Informational { message } => {
                    (ExecutionProgress::informational(message), EventClass::Notification)
                }
                OperationEventKind::Warning { message } => {
                    (ExecutionProgress::warning(message), EventClass::Warning)
                }
                OperationEventKind::Error { message } => {
                    (ExecutionProgress::error(message), EventClass::Error)
                }
                OperationEventKind::IntermediateResult { name } => {
                    (ExecutionProgress::intermediate_result(name), EventClass::Result)
                }
                OperationEventKind::InteractionRequested(request) => {
                    (ExecutionProgress::interaction_requested(request), EventClass::Interaction)
                }
                OperationEventKind::Failed { failure } => (
                    ExecutionProgress::error(format!("{} ({})", failure.message, failure.code)),
                    EventClass::Error,
                ),
                OperationEventKind::Completed => (
                    ExecutionProgress::informational("Opération terminée"),
                    EventClass::TaskCompleted,
                ),
            };
            progress = progress.with_operation_id(operation_id);
            if let Some(ai_operation_id) = ai_operation_id {
                progress = progress.with_ai_operation_id(ai_operation_id);
            }
            if let Some(run_id) = run_id {
                progress = progress.with_run_id(run_id);
            }
            reporter.report_with_class(progress, class);
        };

        nemo_app::run_with_operation_events(operation_name, None, &mut on_event, execute)
    };
    reporter.finish()?;
    Ok(result?)
}

/// Exécute un contrôle court dont seules les étapes sont montrées : ni ligne de
/// démarrage portant l'identifiant technique de l'opération, ni message
/// générique d'échec, car l'erreur de domaine est affichée par l'appelant.
pub(crate) fn run_with_cli_progress_only<T, F>(
    operation_name: &'static str,
    json: bool,
    execute: F,
) -> Result<T>
where
    F: FnOnce(&mut nemo_core::ProgressCallback<'_>) -> Result<T, nemo_app::AppError>,
{
    let mut reporter = OperationProgressReporter::new(operation_name, json)?;
    let result = {
        let mut on_progress = |progress: ExecutionProgress| {
            reporter.report_with_class(progress, super::output::PresentationEventClass::Progress);
        };
        execute(&mut on_progress)
    };
    reporter.finish()?;
    Ok(result?)
}

/// Exécute une opération qui peut demander une action explicite à l'interface terminal.
/// Les demandes sont validées dans la couche applicative ; le terminal ne renvoie que des actions
/// typées et le flux d'événements reste identique à celui des autres opérations.
pub(crate) fn run_with_cli_interaction_events<T, F>(
    operation_name: &'static str,
    execute: F,
) -> Result<T>
where
    F: FnOnce(&mut nemo_app::OperationContext<'_>) -> Result<T, nemo_app::AppError>,
{
    if !stdin_and_stdout_are_ttys() {
        bail!(
            "cette opération nécessite une interface interactive ; utilise les commandes explicites ou `--yes`"
        );
    }

    let stderr_is_terminal = stderr_is_tty();
    let mut tick = 0_usize;
    let mut prompt_error = None;
    let result = {
        let mut on_event = |event: OperationEvent| {
            // L'action_callback affiche la demande et recueille la réponse ; ne pas doubler le prompt.
            // L'erreur de domaine est affichée par l'appelant : pas de seconde annonce.
            if matches!(
                &event.kind,
                OperationEventKind::InteractionRequested(_) | OperationEventKind::Failed { .. }
            ) {
                return;
            }
            let operation_id = event.operation_id;
            let ai_operation_id = event.ai_operation_id;
            let run_id = event.run_id;
            use super::output::PresentationEventClass as EventClass;
            let (mut progress, class) = match event.kind {
                OperationEventKind::Started => (
                    ExecutionProgress::activity(start_message(operation_name)),
                    EventClass::TaskStarted,
                ),
                OperationEventKind::StepStarted { step } => {
                    (ExecutionProgress::step_started(step), EventClass::Progress)
                }
                OperationEventKind::Progress { percent, message } => (
                    ExecutionProgress {
                        percent,
                        message,
                        kind: nemo_core::ExecutionProgressKind::Activity,
                        operation_id: None,
                        ai_operation_id: None,
                        run_id: None,
                    },
                    EventClass::Progress,
                ),
                OperationEventKind::Informational { message } => {
                    (ExecutionProgress::informational(message), EventClass::Notification)
                }
                OperationEventKind::Warning { message } => {
                    (ExecutionProgress::warning(message), EventClass::Warning)
                }
                OperationEventKind::Error { message } => {
                    (ExecutionProgress::error(message), EventClass::Error)
                }
                OperationEventKind::IntermediateResult { name } => {
                    (ExecutionProgress::intermediate_result(name), EventClass::Result)
                }
                OperationEventKind::InteractionRequested(request) => {
                    (ExecutionProgress::interaction_requested(request), EventClass::Interaction)
                }
                OperationEventKind::Failed { failure } => (
                    ExecutionProgress::error(format!("{} ({})", failure.message, failure.code)),
                    EventClass::Error,
                ),
                OperationEventKind::Completed => (
                    ExecutionProgress::informational("Opération terminée"),
                    EventClass::TaskCompleted,
                ),
            };
            progress = progress.with_operation_id(operation_id);
            if let Some(ai_operation_id) = ai_operation_id {
                progress = progress.with_ai_operation_id(ai_operation_id);
            }
            if let Some(run_id) = run_id {
                progress = progress.with_run_id(run_id);
            }
            render_progress_event_with_class(progress, class, &mut tick, false, stderr_is_terminal);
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

pub(crate) fn render_progress_event(
    event: ExecutionProgress,
    tick: &mut usize,
    json: bool,
    stderr_is_terminal: bool,
) {
    let class = class_for_progress_event(&event);
    render_progress_event_with_class(event, class, tick, json, stderr_is_terminal);
}

fn class_for_progress_event(event: &ExecutionProgress) -> super::output::PresentationEventClass {
    use super::output::PresentationEventClass as EventClass;
    match &event.kind {
        nemo_core::ExecutionProgressKind::Activity
        | nemo_core::ExecutionProgressKind::StepStarted => EventClass::Progress,
        nemo_core::ExecutionProgressKind::Informational => EventClass::Notification,
        nemo_core::ExecutionProgressKind::Warning => EventClass::Warning,
        nemo_core::ExecutionProgressKind::Error => EventClass::Error,
        nemo_core::ExecutionProgressKind::IntermediateResult { .. } => EventClass::Result,
        nemo_core::ExecutionProgressKind::InteractionRequested(_) => EventClass::Interaction,
    }
}

fn render_progress_event_with_class(
    event: ExecutionProgress,
    class: super::output::PresentationEventClass,
    tick: &mut usize,
    json: bool,
    stderr_is_terminal: bool,
) {
    use super::output::PresentationEventClass as EventClass;

    // Aucune source ne décide de la visibilité : le renderer applique sa politique ici.
    if !super::output::should_render(class) {
        return;
    }

    let safe_message = nemo_core::redact_secrets(&event.message);
    if json {
        // Un identifiant absent est omis, pas écrit `null` ; `percent` vaut `null` tant que
        // l'avancement n'est pas connu.
        let mut data = serde_json::json!({
            "event": "progress",
            "operation_id": event.operation_id,
            "percent": event.percent,
            "kind": event.kind.redacted(),
            "message": safe_message,
            "presentation_class": class.as_str(),
        });
        if let Some(fields) = data.as_object_mut() {
            if let Some(id) = &event.ai_operation_id {
                fields.insert("ai_operation_id".to_owned(), serde_json::json!(id));
            }
            if let Some(id) = &event.run_id {
                fields.insert("run_id".to_owned(), serde_json::json!(id));
            }
        }
        let mut model = nemo_core::PresentationModel::with_title("Progression")
            .with_data(data)
            .with_badge(progress_badge(&event.kind));
        model.add_paragraph(safe_message);
        let _render_result = super::output::emit_event_to_stderr(true, class, &model);
        return;
    }

    if matches!(class, EventClass::TaskStarted | EventClass::TaskCompleted) {
        let (label, tone) = if class == EventClass::TaskStarted {
            ("Démarrage", nemo_core::BadgeTone::Info)
        } else {
            ("Terminé", nemo_core::BadgeTone::Success)
        };
        emit_progress_notice(stderr_is_terminal, class, &safe_message, label, tone);
        return;
    }

    let display_message = match &event.kind {
        nemo_core::ExecutionProgressKind::Activity
        | nemo_core::ExecutionProgressKind::StepStarted => safe_message,
        nemo_core::ExecutionProgressKind::Informational => {
            emit_progress_notice(
                stderr_is_terminal,
                class,
                &safe_message,
                "Information",
                nemo_core::BadgeTone::Info,
            );
            return;
        }
        nemo_core::ExecutionProgressKind::Warning => {
            emit_progress_notice(
                stderr_is_terminal,
                class,
                &safe_message,
                "Attention",
                nemo_core::BadgeTone::Warning,
            );
            return;
        }
        nemo_core::ExecutionProgressKind::Error => {
            emit_progress_notice(
                stderr_is_terminal,
                class,
                &safe_message,
                "Échec",
                nemo_core::BadgeTone::Error,
            );
            return;
        }
        nemo_core::ExecutionProgressKind::IntermediateResult { name } => {
            emit_progress_notice(
                stderr_is_terminal,
                class,
                &format!("Résultat disponible : {}", nemo_core::redact_secrets(name)),
                "Résultat",
                nemo_core::BadgeTone::Success,
            );
            return;
        }
        nemo_core::ExecutionProgressKind::InteractionRequested(request) => {
            emit_progress_notice(
                stderr_is_terminal,
                class,
                &format!("Action requise : {}", nemo_core::redact_secrets(&request.prompt)),
                "Action",
                nemo_core::BadgeTone::Info,
            );
            return;
        }
    };

    let message = match event.percent {
        Some(percent) => {
            let filled = ((percent as usize * 24) / 100).min(24);
            let bar = format!("{}{}", "━".repeat(filled), "─".repeat(24 - filled));
            let symbol = if stderr_is_terminal {
                const SPINNER: [&str; 4] = ["|", "/", "-", "\\"];
                let symbol = SPINNER[*tick % SPINNER.len()];
                *tick = tick.wrapping_add(1);
                symbol
            } else {
                "•"
            };
            format!("{symbol} {display_message}  {bar} [{percent:3}%]")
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
            format!("{symbol} {display_message}")
        }
    };
    let label = match event.kind {
        nemo_core::ExecutionProgressKind::StepStarted => "Étape",
        _ => "En cours",
    };
    let _render_result = super::output::render_transient_progress_stderr(
        &message,
        label,
        nemo_core::BadgeTone::Muted,
        stderr_is_terminal,
    );
}

fn emit_progress_notice(
    stderr_is_terminal: bool,
    class: super::output::PresentationEventClass,
    message: &str,
    label: &str,
    tone: nemo_core::BadgeTone,
) {
    // Termine la ligne transitoire avant d'émettre un message persistant afin que les deux
    // sorties ne se chevauchent pas dans le terminal.
    if stderr_is_terminal {
        let _ = super::output::finish_transient_stderr();
    }
    let _ = super::output::emit_notice_to_stderr(false, class, message, label, tone);
}

fn progress_badge(kind: &nemo_core::ExecutionProgressKind) -> nemo_core::PresentationBadge {
    match kind {
        nemo_core::ExecutionProgressKind::Activity => {
            nemo_core::PresentationBadge::info("EN COURS")
        }
        nemo_core::ExecutionProgressKind::StepStarted => {
            nemo_core::PresentationBadge::info("ÉTAPE")
        }
        nemo_core::ExecutionProgressKind::Informational => {
            nemo_core::PresentationBadge::info("INFO")
        }
        nemo_core::ExecutionProgressKind::Warning => {
            nemo_core::PresentationBadge::warning("ATTENTION")
        }
        nemo_core::ExecutionProgressKind::Error => nemo_core::PresentationBadge::error("ÉCHEC"),
        nemo_core::ExecutionProgressKind::IntermediateResult { .. } => {
            nemo_core::PresentationBadge::success("RÉSULTAT")
        }
        nemo_core::ExecutionProgressKind::InteractionRequested(_) => {
            nemo_core::PresentationBadge::info("ACTION")
        }
    }
}

pub(crate) fn finish_progress_line(stderr_is_terminal: bool, json: bool) {
    if stderr_is_terminal && !json {
        let _render_result = super::output::finish_transient_stderr();
    }
}

#[cfg(test)]
mod tests {
    use super::{elapsed_label, retain_visible_progress_percent, start_message};
    use std::time::Duration;

    /// Les identifiants passés à `run_with_cli_*_events` dans les sources.
    fn operation_names_in(
        directory: &std::path::Path,
        found: &mut Vec<String>,
    ) -> std::io::Result<()> {
        for entry in std::fs::read_dir(directory)?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                operation_names_in(&path, found)?;
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let text = std::fs::read_to_string(&path)?;
                for call in ["run_with_cli_operation_events(", "run_with_cli_interaction_events("] {
                    for (at, _) in text.match_indices(call) {
                        let rest = text[at + call.len()..].trim_start();
                        let name = rest.strip_prefix('"').and_then(|rest| rest.split('"').next());
                        if let Some(name) = name
                            && !name.is_empty()
                            && name.chars().all(|c| c.is_ascii_lowercase() || c == '.')
                        {
                            found.push(name.to_owned());
                        }
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn no_started_line_shows_a_technical_operation_identifier() -> std::io::Result<()> {
        let mut names = Vec::new();
        let sources = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        operation_names_in(&sources, &mut names)?;
        assert!(names.len() > 20, "{names:?}");
        for name in names {
            let message = start_message(&name);
            assert!(
                !message.contains('.') && !message.ends_with("opération"),
                "{name} : {message}"
            );
        }
        assert_eq!(
            start_message("search.rebuild"),
            "Démarrage : reconstruction de l'index de recherche"
        );
        assert!(!start_message("inconnue.operation").contains('.'));
        Ok(())
    }

    #[test]
    fn progress_timer_shows_step_then_total_duration() {
        assert_eq!(elapsed_label(Duration::from_secs(7), Duration::from_secs(7)), "7 s");
        assert_eq!(
            elapsed_label(Duration::from_secs(65), Duration::from_secs(130)),
            "1 min 05 s (total 2 min 10 s)"
        );
        assert_eq!(
            elapsed_label(Duration::from_secs(10), Duration::from_secs(3_780)),
            "10 s (total 1 h 03 min)"
        );
    }

    #[test]
    fn terminal_progress_keeps_last_percent_and_never_regresses() {
        let mut last = None;
        assert_eq!(retain_visible_progress_percent(&mut last, Some(42)), Some(42));
        assert_eq!(retain_visible_progress_percent(&mut last, None), Some(42));
        assert_eq!(retain_visible_progress_percent(&mut last, Some(20)), Some(42));
        assert_eq!(retain_visible_progress_percent(&mut last, None), Some(42));
        assert_eq!(retain_visible_progress_percent(&mut last, Some(75)), Some(75));
    }
}
