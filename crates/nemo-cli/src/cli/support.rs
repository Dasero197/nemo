use super::*;

pub(super) fn run_git_history(vault_root: &Path, git_args: &[OsString]) -> Result<ExitCode> {
    run_git_history_with_binary(vault_root, git_args, OsStr::new("git"))
}

pub(super) fn run_git_history_with_binary(
    vault_root: &Path,
    git_args: &[OsString],
    binary: &OsStr,
) -> Result<ExitCode> {
    let status = std::process::Command::new(binary)
        .args(git_args)
        .current_dir(vault_root)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .with_context(|| format!("impossible de lancer Git depuis {}", vault_root.display()))?;
    let code = status.code().unwrap_or(1);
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
                    eprint!("\r\x1b[2K");
                    eprintln!();
                    if history.len() > 1 {
                        eprintln!("Étapes récentes :");
                        for message in history {
                            eprintln!("  · {message}");
                        }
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

fn render_digest_spinner(event: &ExecutionProgress, started_at: Instant, tick: &mut usize) {
    const SPINNER: [&str; 4] = ["|", "/", "-", "\\"];
    let symbol = SPINNER[*tick % SPINNER.len()];
    *tick = tick.wrapping_add(1);
    let seconds = started_at.elapsed().as_secs();
    eprint!("\r\x1b[2K{symbol} {} · {:02}:{:02}", event.message, seconds / 60, seconds % 60);
    let _flush_result = io::stderr().flush();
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
        let value = serde_json::json!({
            "type": "progress",
            "elapsed_ms": elapsed_ms,
            "percent": event.percent,
            "message": event.message,
        });
        eprintln!("{}", value);
        return;
    }

    if stderr_is_terminal {
        const SPINNER: [&str; 4] = ["|", "/", "-", "\\"];
        let symbol = SPINNER[*tick % SPINNER.len()];
        *tick = tick.wrapping_add(1);
        let seconds = elapsed.as_secs();
        let elapsed_label = format!("{:02}:{:02}", seconds / 60, seconds % 60);
        match event.percent {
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
                eprint!(
                    "\r\x1b[2K{symbol} {}  {bar} [{percent:3}%] · {elapsed_label}{eta}",
                    event.message
                );
            }
            None => eprint!("\r\x1b[2K{symbol} {} · {elapsed_label}", event.message),
        }
        let _flush_result = io::stderr().flush();
    } else {
        let seconds = elapsed.as_secs();
        match event.percent {
            Some(percent) => eprintln!(
                "[{:02}:{:02}] {} [{percent:3}%]",
                seconds / 60,
                seconds % 60,
                event.message
            ),
            None => eprintln!("[{:02}:{:02}] {}", seconds / 60, seconds % 60, event.message),
        }
    }
}

pub(super) fn finish_progress_line(stderr_is_terminal: bool, json: bool) {
    if stderr_is_terminal && !json {
        eprintln!();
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
    let mut value = serde_json::to_value(value)?;
    add_short_references(&mut value);
    if json {
        println!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        print!("{}", pretty::render_value(&value));
    }
    Ok(())
}

/// Émet directement un modèle de présentation structuré via le renderer Pretty ou JSON.
#[allow(dead_code)]
pub(super) fn emit_presentation(json: bool, model: &nemo_core::PresentationModel) -> Result<()> {
    if json {
        let renderer = nemo_core::JsonRenderer::new(true);
        let output = nemo_core::PresentationRenderer::render(&renderer, model)?;
        println!("{output}");
    } else {
        let renderer = nemo_core::PrettyRenderer::new(io::stdout().is_terminal());
        let output = nemo_core::PresentationRenderer::render(&renderer, model)
            .map_err(|e| anyhow::anyhow!("erreur de rendu présentation: {e:?}"))?;
        print!("{output}");
    }
    Ok(())
}
