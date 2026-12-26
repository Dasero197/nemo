//! Exécution bornée et supervisée de `whisper-cli` : capture de sortie, progression, délai.

use std::{
    io::{self, Read},
    process::{Command, ExitStatus, Stdio},
    sync::mpsc::{self, SyncSender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use nemo_core::{CoreError, CoreResult, ExecutionProgress, ProgressCallback};
use nemo_shutdown::process::{CapturePolicy, HeadTailCapture, failure_message, spawn_capture};

use crate::progress_supervisor::{HEARTBEAT_INTERVAL, ProgressHeartbeat};

/// stdout d'un outil ASR : une version ou un petit JSON que l'appelant analyse,
/// ou la transcription texte de whisper-cli, qui n'est pas lue. Gardé jusqu'à
/// cette taille ; l'appelant qui l'analyse vérifie qu'il est complet.
const MAX_STDOUT_BYTES: usize = 128 * 1024;

pub(crate) struct CommandOutput {
    pub(crate) stdout: HeadTailCapture,
    pub(crate) stderr: HeadTailCapture,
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
    nemo_shutdown::process::scrub_secrets(&mut command);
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
        guard.terminate();
        external_error(operation, "flux stdout indisponible")
    })?;
    let stderr = child.stderr.take().ok_or_else(|| {
        guard.terminate();
        external_error(operation, "flux stderr indisponible")
    })?;
    let stdout_reader = spawn_capture(stdout, CapturePolicy::Complete { max: MAX_STDOUT_BYTES });
    let (progress_sender, progress_receiver) = mpsc::sync_channel(64);
    let stderr_reader = spawn_line_reader(stderr, progress_sender);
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

        // Arrêt du processus Nemo, ou annulation du job par `nemo jobs cancel`.
        let job_cancelled = nemo_shutdown::task::is_cancelled();
        if shutdown.is_requested() || job_cancelled {
            guard.terminate();
            let _wait_result = child.wait();
            let _wait_readers = nemo_shutdown::process::wait_for_readers(
                &guard,
                || stdout_reader.is_finished() && stderr_reader.is_finished(),
                nemo_shutdown::process::ReaderLimits::standard(),
            );
            return Err(external_error(
                operation,
                if job_cancelled && !shutdown.is_requested() {
                    "traitement annulé : processus Whisper interrompu"
                } else {
                    "arrêt demandé : processus Whisper interrompu"
                },
            ));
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
                guard.terminate();
                break child.wait().map_err(|error| {
                    external_error(operation, format!("arrêt après délai dépassé : {error}"))
                })?;
            }
            Err(error) => {
                guard.terminate();
                let _wait_result = child.wait();
                let _wait_readers = nemo_shutdown::process::wait_for_readers(
                    &guard,
                    || stdout_reader.is_finished() && stderr_reader.is_finished(),
                    nemo_shutdown::process::ReaderLimits::standard(),
                );
                return Err(external_error(
                    operation,
                    format!("surveillance de {program} : {error}"),
                ));
            }
        }
    };
    // Le processus a fini, mais un descendant peut garder ses flux ouverts : l'attente
    // est bornée et ne retarde jamais un arrêt demandé.
    let readers_done = || stdout_reader.is_finished() && stderr_reader.is_finished();
    match nemo_shutdown::process::wait_for_readers(
        &guard,
        readers_done,
        nemo_shutdown::process::ReaderLimits::standard(),
    ) {
        nemo_shutdown::process::ReaderWait::Finished => {}
        nemo_shutdown::process::ReaderWait::Interrupted => {
            return Err(external_error(operation, "arrêt demandé : processus Whisper interrompu"));
        }
        nemo_shutdown::process::ReaderWait::TimedOut
        | nemo_shutdown::process::ReaderWait::Abandoned => {
            return Err(external_error(
                operation,
                format!("un processus lancé par {program} garde sa sortie ouverte après sa fin"),
            ));
        }
    }
    let stdout = join_reader(stdout_reader, operation)?;
    let stderr = join_reader(stderr_reader, operation)?;
    // Traite les derniers événements reçus juste avant la fermeture du processus.
    for line in progress_receiver.try_iter() {
        if let Some(percent) = parse_whisper_progress(&line)
            && let Some(callback) = progress.as_mut()
        {
            callback(ExecutionProgress::percentage(percent, "Reconnaissance audio Whisper"));
        }
    }
    if timed_out {
        return Err(external_error(
            operation,
            format!(
                "{program} a dépassé le délai de {} s",
                format!("{:.1}", timeout.as_secs_f64()).replace('.', ",")
            ),
        ));
    }
    // La sortie standard peut contenir la transcription texte complète : elle est
    // drainée mais volontairement bornée en mémoire. Seul stderr sert au diagnostic,
    // début et fin : whisper-cli écrit sa vraie erreur en dernier.
    if !status.success() {
        return Err(external_error(operation, failure_message(&program, status, &stderr)));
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

/// Lit stderr : capture de diagnostic (début et fin) et lignes de progression.
fn spawn_line_reader<R>(
    mut reader: R,
    sender: SyncSender<String>,
) -> JoinHandle<io::Result<HeadTailCapture>>
where
    R: Read + Send + 'static,
{
    const MAX_LINE_BYTES: usize = 4 * 1024;
    thread::spawn(move || {
        let mut capture = HeadTailCapture::new(CapturePolicy::Diagnostic);
        let mut line = Vec::new();
        let mut buffer = [0_u8; 8 * 1024];
        loop {
            let count = match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            capture.push(&buffer[..count]);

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
        Ok(capture)
    })
}

fn join_reader(
    reader: JoinHandle<io::Result<HeadTailCapture>>,
    operation: &'static str,
) -> CoreResult<HeadTailCapture> {
    reader
        .join()
        .map_err(|_| external_error(operation, "thread de lecture interrompu"))?
        .map_err(|error| external_error(operation, format!("lecture du processus : {error}")))
}

pub(crate) fn external_error(operation: &'static str, message: impl Into<String>) -> CoreError {
    CoreError::External { component: "whisper.cpp", operation, message: message.into() }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    use super::run_command;

    #[test]
    fn a_descendant_holding_the_pipes_does_not_hang_the_call()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let tool = dir.path().join("fake-whisper");
        // Le descendant hérite de stdout et stderr puis survit à l'outil.
        std::fs::write(&tool, "#!/bin/sh\nsleep 30 &\necho transcription\n")?;
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755))?;
        let started = Instant::now();
        let outcome = run_command(std::process::Command::new(&tool), Duration::from_secs(60), "t");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "l'attente des flux doit être bornée, pas suivre le descendant (30 s)"
        );
        // Le groupe est terminé après le délai de grâce : la sortie de l'outil est rendue.
        let output = outcome?;
        assert_eq!(output.stdout.bytes(), b"transcription\n");
        Ok(())
    }

    #[test]
    fn a_timeout_ends_the_whole_group_without_waiting_for_the_grace()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let tool = dir.path().join("fake-whisper");
        // Un descendant tient les flux ouverts pendant que l'outil dépasse son délai.
        std::fs::write(&tool, "#!/bin/sh\nsleep 30 &\nsleep 30\n")?;
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755))?;
        let started = Instant::now();
        let outcome =
            run_command(std::process::Command::new(&tool), Duration::from_millis(300), "t");
        assert!(
            started.elapsed() < Duration::from_millis(1800),
            "tout le groupe doit être terminé au délai, sans attendre la grâce des flux"
        );
        assert!(outcome.is_err());
        Ok(())
    }

    #[test]
    fn a_cancelled_job_stops_the_engine_process_at_once() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = tempfile::tempdir()?;
        let tool = dir.path().join("fake-whisper");
        std::fs::write(&tool, "#!/bin/sh\nexec sleep 30\n")?;
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755))?;
        // `nemo jobs cancel` est constaté par la surveillance du job.
        let _watch = nemo_shutdown::task::watch(Duration::from_millis(20), || true);
        let started = Instant::now();
        let outcome = run_command(std::process::Command::new(&tool), Duration::from_secs(60), "t");
        assert!(started.elapsed() < Duration::from_secs(10), "le processus doit être arrêté");
        let message = outcome.err().ok_or("le processus annulé doit échouer")?.to_string();
        assert!(message.contains("traitement annulé"), "{message}");
        Ok(())
    }
}
