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
/// d'attendre la fin d'un OCR de plusieurs minutes. stdout, que l'appelant
/// analyse, est gardé en entier jusqu'à [`MAX_TOOL_STDOUT_BYTES`] ; stderr garde
/// son début et sa fin, pour qu'un échec cite la dernière ligne de l'outil.
pub(super) fn run_command(
    tool: &'static str,
    command: &mut Command,
) -> Result<Output, DocumentError> {
    use nemo_shutdown::process::{CapturePolicy, failure_message, spawn_capture};
    use std::process::Stdio;
    use std::time::Duration;

    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    nemo_shutdown::process::isolate(command);
    let mut child = command.spawn().map_err(|source| DocumentError::ToolLaunch { tool, source })?;
    let guard = nemo_shutdown::process::supervise(format!("outil PDF {tool}"), &child);
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        guard.terminate();
        let _status = child.wait();
        return Err(DocumentError::ToolLaunch {
            tool,
            source: std::io::Error::other("flux de sortie indisponibles"),
        });
    };
    let stdout_reader =
        spawn_capture(stdout, CapturePolicy::Complete { max: MAX_TOOL_STDOUT_BYTES });
    let stderr_reader = spawn_capture(stderr, CapturePolicy::Diagnostic);
    let shutdown = nemo_shutdown::token();
    let limit = match tool {
        "pdftotext" | "pdfimages" | "pdfinfo" => DOCUMENT_TOOL_TIMEOUT,
        _ => PAGE_TOOL_TIMEOUT,
    };
    let started = std::time::Instant::now();
    let status = loop {
        if shutdown.is_requested() {
            guard.terminate();
            let _status = child.wait();
            return Err(DocumentError::Interrupted { tool });
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() >= limit => {
                guard.terminate();
                let _status = child.wait();
                return Err(DocumentError::ToolTimeout { tool, seconds: limit.as_secs() });
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(source) => {
                guard.terminate();
                let _status = child.wait();
                return Err(DocumentError::ToolLaunch { tool, source });
            }
        }
    };
    drop(guard);
    let join = |reader: std::thread::JoinHandle<std::io::Result<_>>| {
        reader
            .join()
            .map_err(|_| std::io::Error::other("lecture de la sortie interrompue"))
            .and_then(|result| result)
            .map_err(|source| DocumentError::ToolLaunch { tool, source })
    };
    let stdout = join(stdout_reader)?;
    let stderr = join(stderr_reader)?;
    if !status.success() {
        return Err(DocumentError::ToolFailed {
            tool,
            message: failure_message(&format!("l'outil {tool}"), status, &stderr),
        });
    }
    if !stdout.is_complete() {
        return Err(DocumentError::ToolOutputTooLarge { tool, max: MAX_TOOL_STDOUT_BYTES });
    }
    Ok(Output { status, stdout: stdout.bytes(), stderr: stderr.bytes() })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn fake_tool(dir: &Path, script: &str) -> std::io::Result<std::path::PathBuf> {
        let path = dir.join("fake-tool");
        std::fs::write(&path, script)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        Ok(path)
    }

    #[test]
    fn stdout_is_returned_whole() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let tool = fake_tool(dir.path(), "#!/bin/sh\nprintf 'Pages: 3\\n'\n")?;
        let output = run_command("pdfinfo", &mut Command::new(tool))?;
        assert_eq!(output.stdout, b"Pages: 3\n");
        Ok(())
    }

    #[test]
    fn a_failure_quotes_the_last_line_of_a_long_stderr() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let tool = fake_tool(
            dir.path(),
            "#!/bin/sh\nhead -c 20480 /dev/zero | tr '\\0' 'x' >&2\necho >&2\necho 'Syntax Error: FINAL_ERROR' >&2\nexit 3\n",
        )?;
        let Err(error) = run_command("pdftotext", &mut Command::new(tool)) else {
            return Err("l'outil aurait dû échouer".into());
        };
        let message = error.to_string();
        assert!(message.starts_with("l'outil pdftotext a terminé avec le code 3"), "{message}");
        assert!(message.ends_with("Syntax Error: FINAL_ERROR"), "{message}");
        Ok(())
    }
}
