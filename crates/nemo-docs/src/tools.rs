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
    let limit = match tool {
        "pdftotext" | "pdfimages" | "pdfinfo" => DOCUMENT_TOOL_TIMEOUT,
        _ => PAGE_TOOL_TIMEOUT,
    };
    run_command_within(
        tool,
        command,
        Limits {
            run: limit,
            reader_grace: READER_GRACE,
            shutdown_requested: || nemo_shutdown::token().is_requested(),
        },
    )
}

/// Délais de supervision d'un outil, injectables pour les tests.
#[derive(Clone, Copy)]
pub(super) struct Limits {
    /// Durée maximale de l'outil, lecture de ses flux comprise.
    pub(super) run: std::time::Duration,
    /// Temps laissé aux flux pour se fermer après la fin de l'outil, avant de
    /// terminer les processus qu'il aurait laissés derrière lui.
    pub(super) reader_grace: std::time::Duration,
    /// Dit si un arrêt est demandé ; injectable car le jeton d'arrêt est global.
    pub(super) shutdown_requested: fn() -> bool,
}

/// Temps laissé aux flux d'un outil terminé avant de terminer son groupe.
const READER_GRACE: std::time::Duration = std::time::Duration::from_secs(2);
/// Temps laissé aux flux, une fois le groupe terminé, avant d'y renoncer.
const READER_ABANDON: std::time::Duration = std::time::Duration::from_secs(2);

pub(super) fn run_command_within(
    tool: &'static str,
    command: &mut Command,
    limits: Limits,
) -> Result<Output, DocumentError> {
    use nemo_shutdown::process::{CapturePolicy, spawn_capture};
    use std::process::Stdio;
    use std::time::Duration;

    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    nemo_shutdown::process::isolate(command);
    nemo_shutdown::process::scrub_secrets(command);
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
    let shutdown_requested = limits.shutdown_requested;
    let limit = limits.run;
    let started = std::time::Instant::now();
    let status = loop {
        if shutdown_requested() {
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
    // L'outil a fini, mais un processus qu'il a laissé derrière lui peut garder
    // ses flux ouverts : on attend les lecteurs sans jamais ignorer l'arrêt
    // demandé ni la limite de temps.
    use nemo_shutdown::process::{ReaderLimits, ReaderWait, wait_for_readers_until};
    let readers_done = || stdout_reader.is_finished() && stderr_reader.is_finished();
    let reader_limits = ReaderLimits {
        grace: limits.reader_grace,
        abandon: READER_ABANDON,
        deadline: Some(started + limit),
    };
    match wait_for_readers_until(&guard, readers_done, reader_limits, shutdown_requested) {
        ReaderWait::Finished => {}
        ReaderWait::Interrupted => return Err(DocumentError::Interrupted { tool }),
        ReaderWait::TimedOut => {
            return Err(DocumentError::ToolTimeout { tool, seconds: limit.as_secs() });
        }
        ReaderWait::Abandoned => {
            return Err(DocumentError::ToolFailed {
                tool,
                message: format!(
                    "un processus lancé par l'outil {tool} garde sa sortie ouverte après sa fin ; \
                     cherche un processus {tool} resté actif, termine-le, puis relance la commande"
                ),
            });
        }
    }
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
            message: tool_failure_message(tool, status, &stderr),
        });
    }
    if !stdout.is_complete() {
        return Err(DocumentError::ToolOutputTooLarge { tool, max: MAX_TOOL_STDOUT_BYTES });
    }
    Ok(Output { status, stdout: stdout.bytes(), stderr: stderr.bytes() })
}

/// Lignes de stderr qui disent qu'un PDF est illisible (poppler les répète souvent).
const DAMAGED_PDF_MARKERS: [&str; 4] =
    ["Syntax Error", "May not be a PDF file", "Couldn't read xref", "Document stream is empty"];

/// Ce qui rend un PDF inutilisable, et ce qui y remédie : aucune nouvelle
/// tentative sur le même fichier n'y change rien.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdfProblem {
    PasswordProtected,
    NoPages,
    Damaged,
}

impl PdfProblem {
    /// Cause, en français, telle qu'elle se lit dans un message.
    #[must_use]
    pub const fn cause(self) -> &'static str {
        match self {
            Self::PasswordProtected => "le PDF est protégé par un mot de passe",
            Self::NoPages => "le PDF ne contient aucune page",
            Self::Damaged => "le PDF est illisible ou endommagé",
        }
    }

    /// Ce qu'il faut faire du fichier lui-même avant de le réimporter : réimporter
    /// le même fichier échouerait de nouveau.
    #[must_use]
    pub const fn file_advice(self) -> &'static str {
        match self {
            Self::PasswordProtected => {
                "enregistre une copie du PDF sans mot de passe (retire la protection avec le lecteur PDF qui l'a ouvert)"
            }
            Self::NoPages | Self::Damaged => {
                "procure-toi une copie saine du PDF (exporte-le de nouveau depuis sa source)"
            }
        }
    }
}

/// Problème d'un PDF d'après le stderr de poppler (qui répète souvent ses
/// lignes) ; `None` quand il ne décrit pas un PDF inutilisable.
pub(super) fn pdf_failure_problem(stderr: &str) -> Option<PdfProblem> {
    if stderr.contains("Incorrect password") {
        Some(PdfProblem::PasswordProtected)
    } else if stderr.contains("Wrong page range given") {
        Some(PdfProblem::NoPages)
    } else if DAMAGED_PDF_MARKERS.iter().any(|marker| stderr.contains(marker)) {
        Some(PdfProblem::Damaged)
    } else {
        None
    }
}

/// Cause, en français, d'un échec de poppler d'après son stderr ; `None` quand il ne
/// décrit pas un PDF inutilisable.
pub(super) fn pdf_failure_cause(stderr: &str) -> Option<&'static str> {
    pdf_failure_problem(stderr).map(PdfProblem::cause)
}

/// Message d'échec d'un outil : son nom, sa fin, son stderr débarrassé des lignes
/// consécutives identiques, et, quand il décrit un PDF inutilisable, la cause en clair
/// en clair.
fn tool_failure_message(
    tool: &str,
    status: std::process::ExitStatus,
    stderr: &nemo_shutdown::process::HeadTailCapture,
) -> String {
    let detail = stderr.render();
    let mut lines: Vec<&str> = Vec::new();
    for line in detail.lines() {
        if lines.last() != Some(&line) {
            lines.push(line);
        }
    }
    let phrase = nemo_shutdown::process::exit_phrase(status);
    let mut message = if lines.is_empty() {
        format!("l'outil {tool} {phrase} (stderr vide)")
    } else {
        format!("l'outil {tool} {phrase} : {}", lines.join("\n"))
    };
    // Le remède dépend de la cause et nomme la ressource : il est ajouté par
    // l'appelant, qui la connaît (`PdfProblem::file_advice`).
    if let Some(cause) = pdf_failure_cause(&detail) {
        message.push_str(&format!("\n{cause}"));
    }
    message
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
        let output = run_with("pdfinfo", &tool, quick(60_000, 2_000))?;
        assert_eq!(output.stdout, b"Pages: 3\n");
        Ok(())
    }

    #[test]
    fn a_failure_quotes_the_last_line_of_a_long_stderr() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let tool = fake_tool(
            dir.path(),
            "#!/bin/sh\nhead -c 20480 /dev/zero | tr '\\0' 'x' >&2\necho >&2\necho 'FINAL_ERROR' >&2\nexit 3\n",
        )?;
        let Err(error) = run_with("pdftotext", &tool, quick(60_000, 2_000)) else {
            return Err("l'outil aurait dû échouer".into());
        };
        let message = error.to_string();
        assert!(message.starts_with("l'outil pdftotext a terminé avec le code 3"), "{message}");
        assert!(message.ends_with("FINAL_ERROR"), "{message}");
        Ok(())
    }

    #[test]
    fn protected_and_empty_pdfs_are_named_in_french() {
        assert_eq!(
            pdf_failure_cause("Command Line Error: Incorrect password"),
            Some("le PDF est protégé par un mot de passe")
        );
        assert_eq!(
            pdf_failure_cause(
                "Wrong page range given: the first page (1) can not be after the last page (0)."
            ),
            Some("le PDF ne contient aucune page")
        );
        assert_eq!(
            pdf_failure_cause("Syntax Error: bad"),
            Some("le PDF est illisible ou endommagé")
        );
        assert_eq!(pdf_failure_cause("autre chose"), None);
        let error = crate::DocumentError::ToolFailed {
            tool: "pdftotext",
            message: "l'outil pdftotext a terminé avec le code 1 : Command Line Error: Incorrect password"
                .to_owned(),
        };
        assert_eq!(error.unusable_pdf_cause(), Some("le PDF est protégé par un mot de passe"));
        assert_eq!(
            crate::DocumentError::EmptyDocument.unusable_pdf_cause(),
            Some("le PDF ne contient aucune page")
        );
        assert_eq!(crate::DocumentError::Cancelled.unusable_pdf_cause(), None);
    }

    #[test]
    fn a_damaged_pdf_failure_is_deduplicated_and_explained()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let tool = fake_tool(
            dir.path(),
            "#!/bin/sh\necho 'Syntax Error: Couldn'\\''t find trailer dictionary' >&2\necho 'Syntax Error: Couldn'\\''t find trailer dictionary' >&2\necho 'Syntax Error: Couldn'\\''t read xref table' >&2\nexit 1\n",
        )?;
        let Err(error) = run_with("pdftotext", &tool, quick(60_000, 2_000)) else {
            return Err("l'outil aurait dû échouer".into());
        };
        let message = error.to_string();
        assert_eq!(message.matches("find trailer dictionary").count(), 1, "{message}");
        assert!(message.contains("read xref table"), "{message}");
        assert!(message.contains("le PDF est illisible ou endommagé"), "{message}");
        // Le remède, qui nomme la ressource, est ajouté par l'appelant : jamais de
        // commande à trous ici.
        assert!(!message.contains("<référence>"), "{message}");
        Ok(())
    }

    /// Un exécutable écrit à l'instant peut être refusé le temps qu'un autre
    /// test, en parallèle, referme son descripteur : on réessaie.
    fn run_with(tool: &'static str, path: &Path, limits: Limits) -> Result<Output, DocumentError> {
        let mut attempts = 0;
        loop {
            match run_command_within(tool, &mut Command::new(path), limits) {
                Err(DocumentError::ToolLaunch { source, .. })
                    if source.raw_os_error() == Some(26) && attempts < 50 =>
                {
                    attempts += 1;
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                other => return other,
            }
        }
    }

    fn quick(run_ms: u64, grace_ms: u64) -> Limits {
        Limits {
            run: std::time::Duration::from_millis(run_ms),
            reader_grace: std::time::Duration::from_millis(grace_ms),
            shutdown_requested: || false,
        }
    }

    #[test]
    fn a_descendant_holding_the_pipes_does_not_hang_the_call()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let tool = fake_tool(dir.path(), "#!/bin/sh\nsleep 600 &\nprintf 'Pages: 3\\n'\n")?;
        let started = std::time::Instant::now();
        let output = run_with("pdfinfo", &tool, quick(60_000, 200))?;
        assert_eq!(output.stdout, b"Pages: 3\n");
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
        Ok(())
    }

    #[test]
    fn the_time_limit_applies_while_a_descendant_holds_the_pipes()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let tool = fake_tool(dir.path(), "#!/bin/sh\nsleep 600 &\n")?;
        let Err(error) = run_with("pdfinfo", &tool, quick(300, 60_000)) else {
            return Err("la limite de temps aurait dû s'appliquer".into());
        };
        assert!(matches!(error, DocumentError::ToolTimeout { .. }), "{error}");
        Ok(())
    }

    #[test]
    fn a_tool_that_never_ends_times_out() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let tool = fake_tool(dir.path(), "#!/bin/sh\nexec sleep 600\n")?;
        let Err(error) = run_with("pdftoppm", &tool, quick(300, 200)) else {
            return Err("l'outil aurait dû être arrêté".into());
        };
        assert!(matches!(error, DocumentError::ToolTimeout { .. }), "{error}");
        Ok(())
    }

    #[test]
    fn a_flooded_stderr_is_drained_and_the_call_succeeds() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = tempfile::tempdir()?;
        let tool = fake_tool(
            dir.path(),
            "#!/bin/sh\nhead -c 5000000 /dev/zero | tr '\\0' 'x' >&2\nprintf 'ok\\n'\n",
        )?;
        let output = run_with("pdftotext", &tool, quick(60_000, 200))?;
        assert_eq!(output.stdout, b"ok\n");
        Ok(())
    }

    static SHUTDOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    #[test]
    fn a_shutdown_while_a_descendant_holds_the_pipes_interrupts_the_wait()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let tool = fake_tool(dir.path(), "#!/bin/sh\nsleep 600 &\nprintf 'Pages: 3\\n'\n")?;
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(500));
            SHUTDOWN.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let limits = Limits {
            run: std::time::Duration::from_secs(60),
            reader_grace: std::time::Duration::from_secs(60),
            shutdown_requested: || SHUTDOWN.load(std::sync::atomic::Ordering::SeqCst),
        };
        let started = std::time::Instant::now();
        let Err(error) = run_with("pdfinfo", &tool, limits) else {
            return Err("l'arrêt aurait dû interrompre l'attente".into());
        };
        assert!(matches!(error, DocumentError::Interrupted { .. }), "{error}");
        assert!(started.elapsed() < READER_ABANDON + std::time::Duration::from_secs(5));
        Ok(())
    }
}
