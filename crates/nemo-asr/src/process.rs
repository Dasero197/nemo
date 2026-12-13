//! Exécution bornée et supervisée de `whisper-cli` : capture de sortie, progression, délai.

use std::{
    io::{self, Read},
    process::{Command, ExitStatus, Stdio},
    sync::mpsc::{self, SyncSender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use nemo_core::{CoreError, CoreResult, ExecutionProgress, ProgressCallback};

use crate::progress_supervisor::{HEARTBEAT_INTERVAL, ProgressHeartbeat};

const MAX_STDOUT_BYTES: usize = 128 * 1024;
const MAX_STDERR_BYTES: usize = 32 * 1024;

pub(crate) struct CapturedBytes {
    pub(crate) bytes: Vec<u8>,
    pub(crate) truncated: bool,
}

pub(crate) struct CommandOutput {
    pub(crate) stdout: CapturedBytes,
    pub(crate) stderr: CapturedBytes,
}

// `ETXTBSY` peut être transitoire lorsqu'un exécutable est encore ouvert
// en écriture au moment du lancement. Ne réessayer que cette erreur précise :
// les erreurs de configuration et de permissions doivent rester immédiates.
pub(crate) fn is_text_file_busy(error: &io::Error) -> bool {
    #[cfg(unix)]
    {
        error.raw_os_error() == Some(26) // ETXTBSY sur les systèmes Unix ciblés.
    }
    #[cfg(not(unix))]
    {
        let _ = error;
        false
    }
}

pub(crate) fn run_command(
    command: Command,
    timeout: Duration,
    operation: &'static str,
) -> CoreResult<CommandOutput> {
    run_command_with_progress(command, timeout, operation, None)
}

pub(crate) fn run_command_with_progress(
    mut command: Command,
    timeout: Duration,
    operation: &'static str,
    mut progress: Option<&mut ProgressCallback<'_>>,
) -> CoreResult<CommandOutput> {
    let program = command.get_program().to_string_lossy().into_owned();
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // Ctrl+C n'atteint pas Whisper directement : Nemo décide de l'arrêter.
    nemo_shutdown::process::isolate(&mut command);
    let mut retries_remaining = 10;
    let mut child = loop {
        match command.spawn() {
            Ok(child) => break child,
            Err(error) if is_text_file_busy(&error) && retries_remaining > 0 => {
                retries_remaining -= 1;
                thread::sleep(Duration::from_millis(25));
            }
            Err(error) => {
                return Err(external_error(operation, format!("démarrage de {program} : {error}")));
            }
        }
    };
    let guard = nemo_shutdown::process::supervise("processus Whisper", &child);
    let shutdown = nemo_shutdown::token();
    let stdout = child.stdout.take().ok_or_else(|| {
        let _kill_result = child.kill();
        external_error(operation, "flux stdout indisponible")
    })?;
    let stderr = child.stderr.take().ok_or_else(|| {
        let _kill_result = child.kill();
        external_error(operation, "flux stderr indisponible")
    })?;
    let stdout_reader = spawn_reader(stdout, MAX_STDOUT_BYTES);
    let (progress_sender, progress_receiver) = mpsc::sync_channel(64);
    let stderr_reader = spawn_line_reader(stderr, MAX_STDERR_BYTES, progress_sender);
    let started_at = Instant::now();
    let mut heartbeat = ProgressHeartbeat::new(started_at);
    let deadline = started_at + timeout;
    let mut timed_out = false;
    let status: ExitStatus = loop {
        for line in progress_receiver.try_iter() {
            if let Some(percent) = parse_whisper_progress(&line) {
                heartbeat.record_engine_event(Instant::now());
                if let Some(callback) = progress.as_mut() {
                    callback(ExecutionProgress::percentage(
                        percent,
                        "Reconnaissance audio Whisper",
                    ));
                }
            }
        }

        if shutdown.is_requested() {
            guard.terminate();
            let _wait_result = child.wait();
            let _stdout_result = join_reader(stdout_reader, operation);
            let _stderr_result = join_reader(stderr_reader, operation);
            return Err(external_error(operation, "arrêt demandé : processus Whisper interrompu"));
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                let now = Instant::now();
                if progress.is_some() && heartbeat.should_emit(now, HEARTBEAT_INTERVAL) {
                    let elapsed = format_elapsed(heartbeat.elapsed(now));
                    if let Some(callback) = progress.as_mut() {
                        callback(ExecutionProgress::activity(format!(
                            "Processus Whisper toujours actif · temps écoulé {elapsed}"
                        )));
                    }
                    heartbeat.record_heartbeat(now);
                }
                thread::sleep(Duration::from_millis(100));
            }
            Ok(None) => {
                timed_out = true;
                let _kill_result = child.kill();
                break child.wait().map_err(|error| {
                    external_error(operation, format!("arrêt après délai dépassé : {error}"))
                })?;
            }
            Err(error) => {
                let _kill_result = child.kill();
                let _wait_result = child.wait();
                let _stdout_result = join_reader(stdout_reader, operation)?;
                let _stderr_result = join_reader(stderr_reader, operation)?;
                return Err(external_error(
                    operation,
                    format!("surveillance de {program} : {error}"),
                ));
            }
        }
    };
    let stdout = join_reader(stdout_reader, operation)?;
    let stderr = join_reader(stderr_reader, operation)?;
    // Traite les derniers événements reçus juste avant la fermeture du processus.
    for line in progress_receiver.try_iter() {
        if let Some(percent) = parse_whisper_progress(&line) {
            if let Some(callback) = progress.as_mut() {
                callback(ExecutionProgress::percentage(percent, "Reconnaissance audio Whisper"));
            }
        }
    }
    if timed_out {
        return Err(external_error(
            operation,
            format!("{program} a dépassé le délai de {:.1} s", timeout.as_secs_f64()),
        ));
    }
    // La sortie standard peut contenir la transcription texte complète : elle est
    // drainée mais volontairement bornée en mémoire. Seul stderr sert au diagnostic.
    if !status.success() {
        let stderr_text = String::from_utf8_lossy(&stderr.bytes).trim().to_owned();
        let detail = if stderr_text.is_empty() { "aucun détail stderr" } else { &stderr_text };
        let truncation_note = if stderr.truncated { " [stderr tronqué]" } else { "" };
        return Err(external_error(
            operation,
            format!(
                "{program} a terminé avec le code {:?} : {detail}{truncation_note}",
                status.code()
            ),
        ));
    }
    Ok(CommandOutput { stdout, stderr })
}

pub(crate) fn parse_whisper_progress(line: &str) -> Option<u8> {
    let (_, value) = line.split_once("progress =")?;
    let value = value.trim().trim_end_matches('%').trim();
    let percent = value.parse::<u8>().ok()?;
    (percent <= 100).then_some(percent)
}

fn format_elapsed(duration: Duration) -> String {
    let seconds = duration.as_secs();
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

fn spawn_line_reader<R>(
    mut reader: R,
    maximum_bytes: usize,
    sender: SyncSender<String>,
) -> JoinHandle<io::Result<CapturedBytes>>
where
    R: Read + Send + 'static,
{
    const MAX_LINE_BYTES: usize = 4 * 1024;
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut line = Vec::new();
        let mut buffer = [0_u8; 8 * 1024];
        let mut truncated = false;
        loop {
            let count = reader.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            let remaining = maximum_bytes.saturating_sub(bytes.len());
            let retained = count.min(remaining);
            bytes.extend_from_slice(&buffer[..retained]);
            truncated |= retained < count;

            for byte in &buffer[..count] {
                if *byte == b'\n' || *byte == b'\r' {
                    if !line.is_empty() {
                        let message = String::from_utf8_lossy(&line).into_owned();
                        if message.contains("progress =") {
                            let _send_result = sender.try_send(message);
                        }
                        line.clear();
                    }
                } else if line.len() < MAX_LINE_BYTES {
                    line.push(*byte);
                }
            }
        }
        if !line.is_empty() {
            let message = String::from_utf8_lossy(&line).into_owned();
            if message.contains("progress =") {
                let _send_result = sender.try_send(message);
            }
        }
        Ok(CapturedBytes { bytes, truncated })
    })
}

fn spawn_reader<R>(mut reader: R, maximum_bytes: usize) -> JoinHandle<io::Result<CapturedBytes>>
where
    R: Read + Send + 'static,
{
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut buffer = [0_u8; 8 * 1024];
        let mut truncated = false;
        loop {
            let count = reader.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            let remaining = maximum_bytes.saturating_sub(bytes.len());
            let retained = count.min(remaining);
            bytes.extend_from_slice(&buffer[..retained]);
            truncated |= retained < count;
        }
        Ok(CapturedBytes { bytes, truncated })
    })
}

fn join_reader(
    reader: JoinHandle<io::Result<CapturedBytes>>,
    operation: &'static str,
) -> CoreResult<CapturedBytes> {
    reader
        .join()
        .map_err(|_| external_error(operation, "thread de lecture interrompu"))?
        .map_err(|error| external_error(operation, format!("lecture du processus : {error}")))
}

pub(crate) fn external_error(operation: &'static str, message: impl Into<String>) -> CoreError {
    CoreError::External { component: "whisper.cpp", operation, message: message.into() }
}
