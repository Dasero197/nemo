//! Validation du PDF d'entrée et exécution supervisée des outils externes.

use super::*;

pub(super) fn validate_pdf(input: &Path) -> Result<(), DocumentError> {
    let metadata = std::fs::symlink_metadata(input)
        .map_err(|source| DocumentError::Io { path: input.to_path_buf(), source })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(DocumentError::InvalidInput(input.to_path_buf()));
    }
    if metadata.len() > MAX_PDF_SIZE {
        return Err(DocumentError::TooLarge);
    }
    let mut file = std::fs::File::open(input)
        .map_err(|source| DocumentError::Io { path: input.to_path_buf(), source })?;
    let mut signature = [0_u8; 5];
    use std::io::Read;
    let read = file
        .read(&mut signature)
        .map_err(|source| DocumentError::Io { path: input.to_path_buf(), source })?;
    if read != signature.len() || &signature != b"%PDF-" {
        return Err(DocumentError::InvalidInput(input.to_path_buf()));
    }
    Ok(())
}

/// Lance un outil PDF isolé des signaux du terminal et supervisé par
/// `nemo-shutdown` : un arrêt demandé termine l'outil (et ses enfants) au lieu
/// d'attendre la fin d'un OCR de plusieurs minutes.
pub(super) fn run_command(
    tool: &'static str,
    command: &mut Command,
) -> Result<Output, DocumentError> {
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::Duration;

    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    nemo_shutdown::process::isolate(command);
    let child = command.spawn().map_err(|source| DocumentError::ToolLaunch { tool, source })?;
    let guard = nemo_shutdown::process::supervise(format!("outil PDF {tool}"), &child);
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name(format!("nemo-docs-{tool}"))
        .spawn(move || {
            let _sent = sender.send(child.wait_with_output());
        })
        .map_err(|source| DocumentError::ToolLaunch { tool, source })?;
    let shutdown = nemo_shutdown::token();
    let limit = match tool {
        "pdftotext" | "pdfimages" | "pdfinfo" => DOCUMENT_TOOL_TIMEOUT,
        _ => PAGE_TOOL_TIMEOUT,
    };
    let started = std::time::Instant::now();
    let output = loop {
        match receiver.recv_timeout(Duration::from_millis(100)) {
            Ok(result) => {
                break result.map_err(|source| DocumentError::ToolLaunch { tool, source })?;
            }
            Err(mpsc::RecvTimeoutError::Timeout) if shutdown.is_requested() => {
                guard.terminate();
                return Err(DocumentError::Interrupted { tool });
            }
            Err(mpsc::RecvTimeoutError::Timeout) if started.elapsed() >= limit => {
                guard.terminate();
                return Err(DocumentError::ToolTimeout { tool, seconds: limit.as_secs() });
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(DocumentError::ToolLaunch {
                    tool,
                    source: std::io::Error::other("surveillance de l'outil interrompue"),
                });
            }
        }
    };
    drop(guard);
    if !output.status.success() {
        return Err(DocumentError::ToolFailed {
            tool,
            code: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr)
                .trim()
                .chars()
                .take(MAX_TOOL_STDERR_CHARS)
                .collect(),
        });
    }
    Ok(output)
}
