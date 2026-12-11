//! Adaptateur du worker faster-whisper externe.
//!
//! Le worker ne télécharge ni modèle ni dépendance. Il reçoit un chemin de
//! modèle CTranslate2 géré par Nemo et écrit le JSON Whisper au chemin demandé.

use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use nemo_core::{
    CoreError, CoreResult, ExecutionProgress, ProgressCallback, TranscriptionEngine,
    TranscriptionOptions, TranscriptionOutput,
};
use serde_json::Value;

use crate::progress_supervisor::{HEARTBEAT_INTERVAL, ProgressHeartbeat};
use crate::worker_protocol::{
    MAX_WORKER_EVENT_LINE_BYTES, WORKER_PROTOCOL_VERSION, WorkerEventValidator,
    WorkerProtocolEvent, WorkerRequestV1, validate_result_protocol,
};

const MAX_WORKER_STDERR_BYTES: usize = 32 * 1024;
const MAX_WORKER_REQUEST_BYTES: usize = 1024 * 1024;
const MAX_TRANSCRIPTION_JSON_BYTES: u64 = 64 * 1024 * 1024;

static REQUEST_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
pub struct FasterWhisperEngine {
    program: OsString,
    timeout: Duration,
}

impl Default for FasterWhisperEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl FasterWhisperEngine {
    /// Utilise le worker installé, avec un override explicite pour les tests et le packaging.
    #[must_use]
    pub fn new() -> Self {
        let program = discover_faster_whisper_worker()
            .unwrap_or_else(|| OsString::from(worker_program_name()));
        Self {
            program,
            timeout: Duration::from_secs(nemo_config::defaults().transcription.timeout_seconds),
        }
    }

    /// Construit le worker avec un délai explicite issu des préférences ASR.
    #[must_use]
    pub fn with_timeout(timeout: Duration) -> Self {
        let mut engine = Self::new();
        engine.timeout = timeout;
        engine
    }

    #[must_use]
    pub fn with_program(program: impl Into<OsString>, timeout: Duration) -> Self {
        Self { program: program.into(), timeout }
    }

    fn execute_transcription(
        &self,
        input_audio: &Path,
        model_path: &Path,
        output_json: &Path,
        options: TranscriptionOptions,
        engine_options: Value,
        mut progress: Option<&mut ProgressCallback<'_>>,
    ) -> CoreResult<TranscriptionOutput> {
        validate_regular_file(input_audio, "audio")?;
        validate_model_directory(model_path)?;
        validate_output_path(output_json)?;

        let request_id = new_request_id();
        let output_prefix = output_json.with_extension("");
        let request = WorkerRequestV1 {
            protocol_version: WORKER_PROTOCOL_VERSION,
            request_id: request_id.clone(),
            audio_path: path_to_utf8(input_audio, "audio")?,
            model_path: path_to_utf8(model_path, "modèle")?,
            output_prefix: path_to_utf8(&output_prefix, "préfixe de sortie")?,
            threads: options.threads,
            language: options.language.clone(),
            initial_prompt: options.effective_prompt(),
            options: if engine_options.is_object() {
                engine_options
            } else {
                return Err(external_error(
                    "serialize_request",
                    "les options faster-whisper doivent être un objet JSON",
                ));
            },
            emit_progress: progress.is_some(),
        };
        let request_bytes = serde_json::to_vec(&request).map_err(|error| {
            external_error("serialize_request", format!("sérialisation de la requête v1 : {error}"))
        })?;
        let mut command = Command::new(&self.program);
        command
            .arg("--protocol-version")
            .arg(WORKER_PROTOCOL_VERSION.to_string())
            .arg("--request-json")
            .arg("-");

        if let Some(callback) = progress.as_mut() {
            callback(ExecutionProgress::step_started(
                "Démarrage du worker faster-whisper et chargement du modèle",
            ));
        }
        let run = match run_worker_process(
            command,
            &request_bytes,
            self.timeout,
            &request_id,
            progress.as_deref_mut(),
        ) {
            Ok(run) => run,
            Err(error) => {
                // La sortie peut contenir un préfixe JSON exploitable ; Nemo décide
                // de la récupérer ou non. L'adaptateur préserve donc l'artefact.
                return Err(error);
            }
        };

        let metadata = fs::symlink_metadata(output_json).map_err(|error| {
            external_error(
                "read_output",
                format!(
                    "le worker n'a pas créé le JSON attendu {} : {error}",
                    output_json.display()
                ),
            )
        })?;
        if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() == 0 {
            return Err(external_error(
                "parse_output",
                "le résultat worker doit être un fichier régulier non vide",
            ));
        }
        if metadata.len() > MAX_TRANSCRIPTION_JSON_BYTES {
            return Err(external_error("parse_output", "le JSON worker dépasse 64 Mio"));
        }
        let file = fs::File::open(output_json).map_err(|error| {
            external_error("read_output", format!("ouverture du résultat worker : {error}"))
        })?;
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        file.take(MAX_TRANSCRIPTION_JSON_BYTES + 1).read_to_end(&mut bytes).map_err(|error| {
            external_error("read_output", format!("lecture du résultat worker : {error}"))
        })?;
        if bytes.len() as u64 > MAX_TRANSCRIPTION_JSON_BYTES {
            return Err(external_error("parse_output", "le JSON worker dépasse 64 Mio"));
        }

        validate_result_protocol(&bytes)?;
        if let Some(completed) = run.completed_payload.as_ref() {
            validate_completed_payload(completed, output_json, &bytes, run.observed_segment_count)?;
        }
        let output = crate::parse_whisper_json_for_recovery(&bytes)?;
        if let Some(callback) = progress.as_mut() {
            callback(ExecutionProgress::activity("Transcription faster-whisper validée"));
        }
        Ok(output)
    }

    fn validate_runtime(&self, version: &str) -> CoreResult<()> {
        let capabilities = self.worker_json(&["--capabilities", "--json"], "capabilities")?;
        let diagnostics = self.worker_json(&["--diagnostics", "--json"], "diagnostics")?;
        let target = capabilities.get("target").and_then(Value::as_object);
        let actual_os = target.and_then(|target| target.get("os")).and_then(Value::as_str);
        let actual_arch =
            target.and_then(|target| target.get("architecture")).and_then(Value::as_str);
        let actual_libc = target.and_then(|target| target.get("libc")).and_then(Value::as_str);
        let os_matches = match std::env::consts::OS {
            "macos" => actual_os == Some("macos"),
            "windows" => actual_os == Some("windows"),
            "linux" => actual_os == Some("linux"),
            _ => false,
        };
        let architecture_matches = actual_arch.is_some_and(|architecture| {
            normalize_worker_architecture(architecture)
                == normalize_worker_architecture(std::env::consts::ARCH)
        }) && matches!(std::env::consts::ARCH, "x86_64" | "aarch64");
        let libc_matches = std::env::consts::OS != "linux" || actual_libc == Some("glibc");
        let protocol_supported = capabilities
            .get("supported_protocol_versions")
            .and_then(Value::as_array)
            .is_some_and(|versions| {
                versions.iter().any(|value| value.as_u64() == Some(WORKER_PROTOCOL_VERSION))
            });
        let capabilities_valid = capabilities.get("component").and_then(Value::as_str)
            == Some("nemo-faster-whisper-worker")
            && capabilities.get("manifest_schema_version").and_then(Value::as_u64) == Some(1)
            && capabilities.get("worker_version").and_then(Value::as_str) == Some(version)
            && protocol_supported
            && os_matches
            && architecture_matches
            && libc_matches;
        if !capabilities_valid {
            return Err(external_error(
                "preflight",
                "le worker faster-whisper n'est pas compatible avec la plateforme, le manifeste ou le protocole Nemo v1",
            ));
        }
        if diagnostics.get("ok").and_then(Value::as_bool) != Some(true)
            || diagnostics.get("capabilities") != Some(&capabilities)
        {
            return Err(external_error(
                "preflight",
                "les diagnostics du worker faster-whisper signalent un runtime natif incomplet ou incohérent",
            ));
        }
        let imports = diagnostics.get("imports").and_then(Value::as_object).ok_or_else(|| {
            external_error("preflight", "les diagnostics du worker ne contiennent pas les imports")
        })?;
        for required in ["faster_whisper", "ctranslate2", "av", "orjson", "pydantic"] {
            if !imports
                .get(required)
                .and_then(|value| value.get("ok"))
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                return Err(external_error(
                    "preflight",
                    format!("dépendance native du worker absente ou inutilisable : {required}"),
                ));
            }
        }
        Ok(())
    }

    fn worker_json(&self, arguments: &[&str], operation: &'static str) -> CoreResult<Value> {
        let mut command = Command::new(&self.program);
        command.args(arguments);
        let output =
            crate::run_command(command, self.timeout.min(Duration::from_secs(15)), operation)?;
        if output.stdout.truncated {
            return Err(external_error(
                operation,
                "la réponse JSON du worker dépasse la limite de sortie",
            ));
        }
        serde_json::from_slice(&output.stdout.bytes).map_err(|error| {
            external_error(operation, format!("réponse JSON du worker invalide : {error}"))
        })
    }
}

impl TranscriptionEngine for FasterWhisperEngine {
    fn version(&self) -> CoreResult<String> {
        let mut command = Command::new(&self.program);
        command.arg("--version");
        let output =
            crate::run_command(command, self.timeout.min(Duration::from_secs(15)), "version")?;
        if output.stdout.truncated {
            return Err(external_error(
                "version",
                "la réponse --version du worker est trop volumineuse",
            ));
        }
        let version = String::from_utf8_lossy(&output.stdout.bytes)
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned();
        if version.is_empty() || version.len() > 64 || version.chars().any(char::is_control) {
            return Err(external_error(
                "version",
                "le worker n'a pas retourné une version SemVer exploitable",
            ));
        }
        self.validate_runtime(&version)?;
        Ok(format!("nemo-faster-whisper-worker {version}"))
    }

    fn version_with_progress(&self, progress: &mut ProgressCallback<'_>) -> CoreResult<String> {
        progress(ExecutionProgress::activity(
            "Vérification de la version du worker faster-whisper",
        ));
        let version = self.version()?;
        progress(ExecutionProgress::informational(format!(
            "Worker faster-whisper détecté : {version}"
        )));
        Ok(version)
    }

    fn transcribe(
        &self,
        input_audio: &Path,
        model_path: &Path,
        output_json: &Path,
        options: TranscriptionOptions,
    ) -> CoreResult<TranscriptionOutput> {
        let options = options.validate()?;
        self.execute_transcription(
            input_audio,
            model_path,
            output_json,
            options,
            Value::Object(Default::default()),
            None,
        )
    }

    fn transcribe_with_progress(
        &self,
        input_audio: &Path,
        model_path: &Path,
        output_json: &Path,
        options: TranscriptionOptions,
        progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<TranscriptionOutput> {
        let options = options.validate()?;
        self.execute_transcription(
            input_audio,
            model_path,
            output_json,
            options,
            Value::Object(Default::default()),
            Some(progress),
        )
    }

    fn transcribe_with_engine_options(
        &self,
        input_audio: &Path,
        model_path: &Path,
        output_json: &Path,
        options: TranscriptionOptions,
        engine_options: &Value,
    ) -> CoreResult<TranscriptionOutput> {
        let options = options.validate()?;
        self.execute_transcription(
            input_audio,
            model_path,
            output_json,
            options,
            engine_options.clone(),
            None,
        )
    }

    fn transcribe_with_engine_options_and_progress(
        &self,
        input_audio: &Path,
        model_path: &Path,
        output_json: &Path,
        options: TranscriptionOptions,
        engine_options: &Value,
        progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<TranscriptionOutput> {
        let options = options.validate()?;
        self.execute_transcription(
            input_audio,
            model_path,
            output_json,
            options,
            engine_options.clone(),
            Some(progress),
        )
    }
}

fn is_regular_non_symlink(path: &Path) -> bool {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn normalize_worker_architecture(architecture: &str) -> &str {
    match architecture {
        "aarch64" | "arm64" => "arm64",
        "amd64" | "x86_64" => "x86_64",
        other => other,
    }
}

/// Résout le worker faster-whisper en respectant la priorité des sources locales.
///
/// L'override explicite `NEMO_FASTER_WHISPER_WORKER_BIN` est prioritaire, suivi du
/// runtime privé Nemo, du binaire voisin et enfin du binaire utilisateur dans
/// `~/.local/bin`. Cette fonction est partagée avec `nemo doctor` pour que le
/// diagnostic et l'adaptateur exécutent exactement le même worker.
#[must_use]
pub fn discover_faster_whisper_worker() -> Option<OsString> {
    std::env::var_os("NEMO_FASTER_WHISPER_WORKER_BIN")
        .filter(|value| !value.is_empty())
        .or_else(installed_worker)
}

fn installed_worker() -> Option<OsString> {
    // An installed, app-private runtime always wins over a user-wide development
    // launcher. This keeps production installs deterministic while still letting
    // source checkouts use ~/.local/bin when no private bundle is installed.
    if let Some(worker) = private_runtime_worker() {
        return Some(worker.into_os_string());
    }

    let name = worker_program_name();
    if let Ok(executable) = std::env::current_exe() {
        if let Some(parent) = executable.parent() {
            let sibling = parent.join(name);
            if is_regular_non_symlink(&sibling) {
                return Some(sibling.into_os_string());
            }
        }
    }

    user_bin_worker().map(PathBuf::into_os_string)
}

fn private_runtime_worker() -> Option<PathBuf> {
    let data_directory = nemo_data_directory()?;
    private_runtime_worker_in(&data_directory)
}

fn private_runtime_worker_in(nemo_data_directory: &Path) -> Option<PathBuf> {
    let current =
        nemo_data_directory.join("runtime").join("asr").join("faster-whisper").join("current");
    let candidate = if cfg!(windows) {
        current.join("nemo-faster-whisper-worker.exe")
    } else {
        current.join("bin").join("nemo-faster-whisper-worker")
    };
    is_regular_non_symlink(&candidate).then_some(candidate)
}

fn nemo_data_directory() -> Option<PathBuf> {
    nemo_config::user_data_directory().ok()
}

fn user_bin_worker() -> Option<PathBuf> {
    let home =
        std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)?;
    let candidate = home.join(".local").join("bin").join(worker_program_name());
    is_regular_non_symlink(&candidate).then_some(candidate)
}

fn worker_program_name() -> &'static str {
    if cfg!(windows) { "nemo-faster-whisper-worker.exe" } else { "nemo-faster-whisper-worker" }
}

fn path_to_utf8(path: &Path, label: &str) -> CoreResult<String> {
    path.to_str().map(str::to_owned).ok_or_else(|| {
        external_error(
            "serialize_request",
            format!("le chemin {label} ne peut pas être représenté en UTF-8 par le protocole Nemo"),
        )
    })
}

fn new_request_id() -> String {
    let timestamp =
        SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |duration| duration.as_nanos());
    let sequence = REQUEST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("{:x}-{:x}-{:x}", timestamp, std::process::id(), sequence)
}

fn validate_regular_file(path: &Path, label: &str) -> CoreResult<()> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        external_error("validate_input", format!("accès au {label} {} : {error}", path.display()))
    })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() == 0 {
        return Err(external_error(
            "validate_input",
            format!("le {label} doit être un fichier régulier non vide : {}", path.display()),
        ));
    }
    Ok(())
}

fn validate_model_directory(path: &Path) -> CoreResult<()> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        external_error("validate_model", format!("accès au modèle {} : {error}", path.display()))
    })?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(external_error(
            "validate_model",
            "faster-whisper exige un répertoire de modèle CTranslate2",
        ));
    }
    for required in ["config.json", "model.bin"] {
        let candidate = path.join(required);
        let metadata = fs::symlink_metadata(&candidate).map_err(|_| {
            external_error(
                "validate_model",
                format!("fichier requis absent du modèle : {required}"),
            )
        })?;
        if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() == 0 {
            return Err(external_error(
                "validate_model",
                format!("fichier de modèle invalide : {required}"),
            ));
        }
    }
    Ok(())
}

fn validate_output_path(output_json: &Path) -> CoreResult<()> {
    if !output_json
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
    {
        return Err(external_error("validate_output", "la sortie doit porter l'extension `.json`"));
    }
    let parent =
        output_json.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or(Path::new("."));
    if !fs::metadata(parent).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(external_error("validate_output", "le dossier de sortie doit déjà exister"));
    }
    match fs::symlink_metadata(output_json) {
        Ok(_) => Err(external_error("validate_output", "le fichier de sortie existe déjà")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => {
            Err(external_error("validate_output", format!("vérification de la sortie : {error}")))
        }
    }
}

#[derive(Debug)]
struct WorkerRun {
    completed_payload: Option<Value>,
    observed_segment_count: u64,
}

enum ReaderMessage {
    RequestDone(Option<String>),
    StdoutLine(Vec<u8>),
    StdoutDone,
    StderrDone(Vec<u8>, bool),
    ReaderError(String),
}

fn run_worker_process(
    mut command: Command,
    request_bytes: &[u8],
    timeout: Duration,
    request_id: &str,
    mut progress: Option<&mut ProgressCallback<'_>>,
) -> CoreResult<WorkerRun> {
    if request_bytes.len() > MAX_WORKER_REQUEST_BYTES {
        return Err(external_error("serialize_request", "la requête worker dépasse 1 Mio"));
    }
    if timeout.is_zero() {
        return Err(external_error("timeout", "le délai du worker doit être strictement positif"));
    }

    let started_at = Instant::now();
    let deadline = started_at.checked_add(timeout).ok_or_else(|| {
        external_error("timeout", "le délai du worker dépasse la plage de temps représentable")
    })?;
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // Ctrl+C n'atteint pas le worker directement : Nemo décide de l'arrêter.
    nemo_shutdown::process::isolate(&mut command);
    // Même garde que les autres lancements de nemo-asr : `ETXTBSY` est transitoire
    // quand l'exécutable vient d'être écrit ; toute autre erreur reste immédiate.
    let mut retries_remaining = 10;
    let mut child = loop {
        match command.spawn() {
            Ok(child) => break child,
            Err(error) if crate::is_text_file_busy(&error) && retries_remaining > 0 => {
                retries_remaining -= 1;
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => {
                return Err(external_error(
                    "spawn",
                    format!("impossible de démarrer le worker faster-whisper : {error}"),
                ));
            }
        }
    };

    let guard = nemo_shutdown::process::supervise("worker faster-whisper", &child);
    let shutdown = nemo_shutdown::token();
    let Some(stdin) = child.stdin.take() else {
        terminate_worker_tree(&mut child);
        let _ = child.wait();
        return Err(external_error("spawn", "stdin worker indisponible"));
    };
    let Some(stdout) = child.stdout.take() else {
        terminate_worker_tree(&mut child);
        let _ = child.wait();
        return Err(external_error("spawn", "stdout worker indisponible"));
    };
    let Some(stderr) = child.stderr.take() else {
        terminate_worker_tree(&mut child);
        let _ = child.wait();
        return Err(external_error("spawn", "stderr worker indisponible"));
    };

    // Les trois flux sont supervisés concurremment. L'écriture de stdin ne
    // bloque donc plus l'application avant le démarrage du délai d'exécution.
    // Le canal borné évite d'accumuler une file de progression non limitée.
    let (sender, receiver) = mpsc::sync_channel(64);
    let request_thread = spawn_request_writer(stdin, request_bytes.to_vec(), sender.clone());
    let stdout_thread = spawn_stdout_reader(stdout, sender.clone());
    let stderr_thread = spawn_stderr_reader(stderr, sender.clone());
    drop(sender);

    let mut heartbeat = ProgressHeartbeat::new(started_at);
    let mut status: Option<ExitStatus> = None;
    let mut request_done = false;
    let mut request_write_error = None;
    let mut stdout_done = false;
    let mut stderr_done = false;
    let mut stderr_bytes = Vec::new();
    let mut stderr_truncated = false;
    let mut protocol = WorkerEventValidator::new(request_id);
    let mut completed_payload = None;
    let mut protocol_error = None;

    while status.is_none() || !request_done || !stdout_done || !stderr_done {
        let mut receive_timed_out = false;
        match receiver.recv_timeout(Duration::from_millis(50)) {
            Ok(ReaderMessage::RequestDone(error)) => {
                request_done = true;
                request_write_error = error;
            }
            Ok(ReaderMessage::StdoutLine(mut line)) => {
                while matches!(line.last(), Some(b'\n' | b'\r')) {
                    line.pop();
                }
                if !line.is_empty() {
                    if let Some(callback) = progress.as_mut() {
                        match protocol.parse_line(&line) {
                            Ok(Some(event)) => {
                                heartbeat.record_engine_event(Instant::now());
                                if event.name == "completed" {
                                    completed_payload = Some(event.payload.clone());
                                }
                                emit_worker_progress(callback, &event);
                            }
                            // Un événement futur mais inconnu ne prouve pas qu'un
                            // travail moteur utile a avancé : aucun reset heartbeat.
                            Ok(None) => {}
                            Err(error) => {
                                protocol_error = Some(error.to_string());
                                terminate_worker_tree(&mut child);
                            }
                        }
                    } else {
                        protocol_error = Some(
                            "stdout non vide alors que les événements de progression sont désactivés"
                                .to_owned(),
                        );
                        terminate_worker_tree(&mut child);
                    }
                }
            }
            Ok(ReaderMessage::StdoutDone) => stdout_done = true,
            Ok(ReaderMessage::StderrDone(bytes, truncated)) => {
                stderr_bytes = bytes;
                stderr_truncated = truncated;
                stderr_done = true;
            }
            Ok(ReaderMessage::ReaderError(message)) => {
                protocol_error = Some(message);
                terminate_worker_tree(&mut child);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => receive_timed_out = true,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                request_done = true;
                stdout_done = true;
                stderr_done = true;
                receive_timed_out = true;
                if status.is_none() {
                    thread::sleep(Duration::from_millis(50));
                }
            }
        }

        // Interroger le processus avant d'émettre un heartbeat : un flux peut
        // se taire au même moment où le worker termine normalement.
        if status.is_none() {
            match child.try_wait() {
                Ok(Some(exit_status)) => status = Some(exit_status),
                Ok(None) => {}
                Err(error) => {
                    terminate_worker_tree(&mut child);
                    let _ = child.wait();
                    drop(receiver);
                    let _ = request_thread.join();
                    let _ = stdout_thread.join();
                    let _ = stderr_thread.join();
                    return Err(external_error(
                        "wait",
                        format!("surveillance du worker : {error}"),
                    ));
                }
            }
        }

        if receive_timed_out
            && status.is_none()
            && protocol_error.is_none()
            && !protocol.completed()
            && progress.is_some()
        {
            let now = Instant::now();
            if heartbeat.should_emit(now, HEARTBEAT_INTERVAL) {
                let elapsed = format_elapsed(heartbeat.elapsed(now));
                if let Some(callback) = progress.as_mut() {
                    callback(ExecutionProgress::activity(format!(
                        "Processus faster-whisper toujours actif · temps écoulé {elapsed}"
                    )));
                }
                heartbeat.record_heartbeat(now);
            }
        }

        if shutdown.is_requested() && status.is_none() {
            guard.terminate();
            let _ = child.wait();
            drop(receiver);
            let _ = request_thread.join();
            let _ = stdout_thread.join();
            let _ = stderr_thread.join();
            return Err(external_error(
                "interrupted",
                "arrêt demandé : worker faster-whisper interrompu",
            ));
        }

        // Le délai couvre l'envoi de stdin et le drainage des deux sorties,
        // pas uniquement l'attente du code de sortie du processus.
        if Instant::now() >= deadline
            && (status.is_none() || !request_done || !stdout_done || !stderr_done)
        {
            terminate_worker_tree(&mut child);
            let _ = child.wait();
            drop(receiver);
            let _ = request_thread.join();
            let _ = stdout_thread.join();
            let _ = stderr_thread.join();
            return Err(external_error(
                "timeout",
                format!(
                    "le worker faster-whisper a dépassé le délai de {:.1} secondes",
                    timeout.as_secs_f64()
                ),
            ));
        }

        if protocol_error.is_some() && status.is_none() {
            terminate_worker_tree(&mut child);
        }
    }

    let request_thread_panicked = request_thread.join().is_err();
    let stdout_thread_panicked = stdout_thread.join().is_err();
    let stderr_thread_panicked = stderr_thread.join().is_err();
    if request_thread_panicked {
        return Err(external_error("write_request", "thread d'écriture de la requête interrompu"));
    }
    if stdout_thread_panicked || stderr_thread_panicked {
        return Err(external_error("read_output", "thread de lecture du worker interrompu"));
    }
    if let Some(error) = protocol_error {
        return Err(external_error("worker_protocol", error));
    }
    let status = status.ok_or_else(|| external_error("wait", "statut final du worker absent"))?;
    if !status.success() {
        let exit_code = status.code().unwrap_or(-1);
        let unsupported_protocol = is_unsupported_worker_protocol(exit_code, &stderr_bytes);
        if unsupported_protocol {
            return Err(external_error(
                "worker_protocol_unsupported",
                format!(
                    "le worker installé ne prend pas en charge le protocole Nemo v{WORKER_PROTOCOL_VERSION} ; le bundle faster-whisper doit être mis à jour avant de relancer la transcription"
                ),
            ));
        }
        let suffix = if stderr_truncated { " (stderr tronqué)" } else { "" };
        return Err(external_error(
            "transcribe",
            format!(
                "worker terminé avec le code {exit_code} : {}{suffix}",
                bounded_stderr(&stderr_bytes)
            ),
        ));
    }
    if let Some(error) = request_write_error {
        return Err(external_error("write_request", error));
    }
    if progress.is_some() && !protocol.completed() {
        return Err(external_error(
            "worker_protocol",
            "le worker a terminé sans événement completed",
        ));
    }
    Ok(WorkerRun { completed_payload, observed_segment_count: protocol.segment_count() })
}

fn spawn_request_writer<W: Write + Send + 'static>(
    mut stdin: W,
    request_bytes: Vec<u8>,
    sender: SyncSender<ReaderMessage>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let error = stdin
            .write_all(&request_bytes)
            .err()
            .map(|error| format!("transmission de la requête worker : {error}"));
        drop(stdin);
        let _ = sender.send(ReaderMessage::RequestDone(error));
    })
}

fn format_elapsed(duration: Duration) -> String {
    let seconds = duration.as_secs();
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

fn terminate_worker_tree(child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        let process_id = child.id().to_string();
        let _ = Command::new("taskkill")
            .args(["/PID", process_id.as_str(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(windows))]
    {
        let _ = child.kill();
    }
}

fn spawn_stdout_reader<R: Read + Send + 'static>(
    stdout: R,
    sender: SyncSender<ReaderMessage>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        loop {
            let mut line = Vec::new();
            let read_result = reader
                .by_ref()
                .take((MAX_WORKER_EVENT_LINE_BYTES + 1) as u64)
                .read_until(b'\n', &mut line);
            match read_result {
                Ok(0) => break,
                Ok(_) if line.len() > MAX_WORKER_EVENT_LINE_BYTES => {
                    let _ = sender.send(ReaderMessage::ReaderError(
                        "ligne JSONL worker supérieure à 64 Kio".to_owned(),
                    ));
                    break;
                }
                Ok(_) => {
                    if sender.send(ReaderMessage::StdoutLine(line)).is_err() {
                        break;
                    }
                }
                Err(error) => {
                    let _ = sender.send(ReaderMessage::ReaderError(format!(
                        "lecture stdout worker : {error}"
                    )));
                    break;
                }
            }
        }
        let _ = sender.send(ReaderMessage::StdoutDone);
    })
}

fn spawn_stderr_reader<R: Read + Send + 'static>(
    mut stderr: R,
    sender: SyncSender<ReaderMessage>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut captured = Vec::with_capacity(MAX_WORKER_STDERR_BYTES);
        let mut truncated = false;
        let mut buffer = [0_u8; 4096];
        loop {
            match stderr.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    let remaining = MAX_WORKER_STDERR_BYTES.saturating_sub(captured.len());
                    let keep = remaining.min(count);
                    captured.extend_from_slice(&buffer[..keep]);
                    truncated |= keep < count;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    let _ = sender.send(ReaderMessage::ReaderError(format!(
                        "lecture stderr worker : {error}"
                    )));
                    break;
                }
            }
        }
        let _ = sender.send(ReaderMessage::StderrDone(captured, truncated));
    })
}

fn emit_worker_progress(callback: &mut ProgressCallback<'_>, event: &WorkerProtocolEvent) {
    if let Some(warning) = event.warning.as_deref() {
        callback(ExecutionProgress::warning(warning.to_owned()));
    }
    let message = match event.name.as_str() {
        "started" => "Worker faster-whisper démarré".to_owned(),
        "model_loading" => "Chargement du modèle faster-whisper".to_owned(),
        "model_loaded" => {
            event.payload.get("model_load_seconds").and_then(Value::as_f64).map_or_else(
                || "Modèle faster-whisper chargé".to_owned(),
                |seconds| format!("Modèle chargé en {seconds:.1} s"),
            )
        }
        "transcription_started" => "Transcription faster-whisper en cours".to_owned(),
        "segment_processed" => {
            let count =
                event.payload.get("segments_processed").and_then(Value::as_u64).unwrap_or(0);
            format!("Segment {count} traité par faster-whisper")
        }
        "warning" => payload_message(&event.payload, "Avertissement du worker faster-whisper"),
        "diagnostic" => payload_message(&event.payload, "Diagnostic du worker faster-whisper"),
        "result_writing" => "Écriture du résultat faster-whisper".to_owned(),
        "completed" => "Worker faster-whisper terminé".to_owned(),
        "failed" => payload_message(&event.payload, "Échec du worker faster-whisper"),
        _ => "Activité du worker faster-whisper".to_owned(),
    };
    let progress = match event.name.as_str() {
        "started" | "model_loading" => ExecutionProgress::step_started(message),
        "model_loaded" | "diagnostic" => ExecutionProgress::informational(message),
        "segment_processed" => event.percent.map_or_else(
            || ExecutionProgress::activity(message.clone()),
            |percent| ExecutionProgress::percentage(percent, message.clone()),
        ),
        "warning" => ExecutionProgress::warning(message),
        "failed" => ExecutionProgress::error(message),
        _ => ExecutionProgress::activity(message),
    };
    callback(progress);
}

fn payload_message(payload: &Value, fallback: &str) -> String {
    payload
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| fallback.to_owned())
}

fn validate_completed_payload(
    payload: &Value,
    output_json: &Path,
    bytes: &[u8],
    observed_segment_count: u64,
) -> CoreResult<()> {
    let reported_path = payload
        .get("output_path")
        .and_then(Value::as_str)
        .ok_or_else(|| external_error("worker_protocol", "output_path absent de completed"))?;
    if Path::new(reported_path) != output_json {
        return Err(external_error(
            "worker_protocol",
            "le chemin annoncé par completed ne correspond pas à la destination demandée",
        ));
    }
    let reported_count =
        payload.get("segments_processed").and_then(Value::as_u64).ok_or_else(|| {
            external_error("worker_protocol", "segments_processed absent de completed")
        })?;
    if reported_count != observed_segment_count {
        return Err(external_error(
            "worker_protocol",
            format!(
                "completed annonce {reported_count} segments, mais le flux JSONL en confirme {observed_segment_count}"
            ),
        ));
    }
    let raw: Value = serde_json::from_slice(bytes).map_err(|error| {
        external_error("parse_output", format!("JSON worker invalide : {error}"))
    })?;
    let actual_count = raw
        .get("transcription")
        .and_then(Value::as_array)
        .map_or(0, |segments| segments.len() as u64);
    if reported_count != actual_count {
        return Err(external_error(
            "worker_protocol",
            format!(
                "completed annonce {reported_count} segments, mais le JSON en contient {actual_count}"
            ),
        ));
    }
    Ok(())
}

fn is_unsupported_worker_protocol(exit_code: i32, stderr: &[u8]) -> bool {
    exit_code == 16
        || (exit_code == 2
            && String::from_utf8_lossy(stderr).contains("unrecognized arguments")
            && String::from_utf8_lossy(stderr).contains("--protocol-version"))
}

fn bounded_stderr(stderr: &[u8]) -> String {
    String::from_utf8_lossy(stderr).trim().to_owned()
}

fn external_error(operation: &'static str, message: impl Into<String>) -> CoreError {
    CoreError::External { component: "faster-whisper worker", operation, message: message.into() }
}

#[cfg(test)]
mod tests {
    use super::{
        FasterWhisperEngine, is_unsupported_worker_protocol, new_request_id, path_to_utf8,
        validate_completed_payload,
    };
    use nemo_core::TranscriptionEngine;
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn private_runtime_worker_is_found_only_at_the_documented_layout()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::fs;

        let directory = tempfile::tempdir()?;
        let current =
            directory.path().join("runtime").join("asr").join("faster-whisper").join("current");
        let executable = if cfg!(windows) {
            current.join("nemo-faster-whisper-worker.exe")
        } else {
            current.join("bin").join("nemo-faster-whisper-worker")
        };
        let executable_parent = executable
            .parent()
            .ok_or_else(|| std::io::Error::other("worker fixture path has no parent"))?;
        fs::create_dir_all(executable_parent)?;
        fs::write(&executable, b"worker fixture")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&executable, fs::Permissions::from_mode(0o700))?;
        }

        assert_eq!(super::private_runtime_worker_in(directory.path()), Some(executable));
        Ok(())
    }

    #[test]
    fn private_runtime_worker_rejects_a_missing_or_symlinked_launcher()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::fs;

        let directory = tempfile::tempdir()?;
        assert!(super::private_runtime_worker_in(directory.path()).is_none());

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let current = directory.path().join("runtime/asr/faster-whisper/current/bin");
            fs::create_dir_all(&current)?;
            let real_worker = directory.path().join("real-worker");
            fs::write(&real_worker, b"worker fixture")?;
            symlink(&real_worker, current.join("nemo-faster-whisper-worker"))?;
            assert!(super::private_runtime_worker_in(directory.path()).is_none());
        }
        Ok(())
    }

    #[test]
    fn worker_architecture_aliases_match_supported_rust_targets() {
        assert_eq!(super::normalize_worker_architecture("aarch64"), "arm64");
        assert_eq!(super::normalize_worker_architecture("arm64"), "arm64");
        assert_eq!(super::normalize_worker_architecture("amd64"), "x86_64");
        assert_eq!(super::normalize_worker_architecture("x86_64"), "x86_64");
    }

    #[test]
    fn request_ids_are_unique_for_sequential_invocations() {
        assert_ne!(new_request_id(), new_request_id());
    }

    #[test]
    fn completed_payload_must_match_output_file_and_json_segments() {
        let bytes = br#"{"result":{"language":"fr"},"transcription":[{"offsets":{"from":0,"to":1000},"text":"Bonjour"}]}"#;
        let payload = json!({"output_path":"/tmp/result.json","segments_processed":1});
        assert!(
            validate_completed_payload(&payload, Path::new("/tmp/result.json"), bytes, 1).is_ok()
        );
        let invalid = json!({"output_path":"/tmp/other.json","segments_processed":1});
        assert!(
            validate_completed_payload(&invalid, Path::new("/tmp/result.json"), bytes, 1).is_err()
        );
        let wrong_count = json!({"output_path":"/tmp/result.json","segments_processed":2});
        assert!(
            validate_completed_payload(&wrong_count, Path::new("/tmp/result.json"), bytes, 1)
                .is_err()
        );
        assert!(
            validate_completed_payload(&payload, Path::new("/tmp/result.json"), bytes, 0).is_err()
        );
    }

    #[test]
    fn old_worker_cli_rejection_is_classified_as_protocol_obsolescence() {
        assert!(is_unsupported_worker_protocol(
            16,
            b"error[unsupported_protocol]: unsupported Nemo protocol 1"
        ));
        assert!(is_unsupported_worker_protocol(
            2,
            b"error: unrecognized arguments: --protocol-version 1"
        ));
        assert!(!is_unsupported_worker_protocol(2, b"invalid input file"));
    }

    #[cfg(unix)]
    fn executable_script(
        body: &str,
    ) -> Result<(tempfile::TempDir, std::path::PathBuf), Box<dyn std::error::Error>> {
        use std::{fs, os::unix::fs::PermissionsExt};

        let directory = tempfile::tempdir()?;
        let path = directory.path().join("worker-fixture.sh");
        // Publier le script seulement une fois écrit et exécutable, comme les
        // autres fixtures du crate, pour limiter les `ETXTBSY` transitoires.
        let staging = directory.path().join("worker-fixture.sh.tmp");
        fs::write(&staging, format!("#!/bin/sh\nset -eu\n{body}\n"))?;
        let mut permissions = fs::metadata(&staging)?.permissions();
        permissions.set_mode(0o700);
        fs::set_permissions(&staging, permissions)?;
        fs::rename(&staging, &path)?;
        Ok((directory, path))
    }

    #[cfg(unix)]
    #[test]
    fn preserves_partial_json_when_worker_exits_with_an_error()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::fs;
        use std::time::Duration;

        let directory = tempfile::tempdir()?;
        let input = directory.path().join("audio.wav");
        let model = directory.path().join("model");
        let output = directory.path().join("transcript.json");
        fs::write(&input, b"RIFF fixture")?;
        fs::create_dir_all(&model)?;
        fs::write(model.join("config.json"), b"{}")?;
        fs::write(model.join("model.bin"), b"model")?;
        let output_path = output.display().to_string();
        let body = format!(
            "cat >/dev/null\nprintf '%s' '{{\"transcription\":[{{\"offsets\":{{\"from\":0,\"to\":1000}},\"text\":\"Bonjour\"}},{{' > '{output_path}'\nexit 17"
        );
        let (_worker_directory, worker) = executable_script(&body)?;
        let engine =
            FasterWhisperEngine::with_program(worker.into_os_string(), Duration::from_secs(3));

        let result =
            engine.transcribe(&input, &model, &output, nemo_core::TranscriptionOptions::default());

        assert!(result.is_err());
        let preserved = fs::read_to_string(output)?;
        assert!(preserved.contains("Bonjour"));
        assert!(preserved.ends_with("{"));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn version_probe_is_bounded_by_the_configured_timeout() -> Result<(), Box<dyn std::error::Error>>
    {
        use std::time::{Duration, Instant};

        let (_directory, program) = executable_script("while true; do :; done")?;
        let engine =
            FasterWhisperEngine::with_program(program.into_os_string(), Duration::from_millis(50));
        let started = Instant::now();
        assert!(engine.version().is_err());
        assert!(started.elapsed() < Duration::from_secs(2));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn process_runner_accepts_a_complete_jsonl_exchange_and_counts_segments()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::run_worker_process;
        use serde_json::json;
        use std::{process::Command, time::Duration};

        let events = [
            json!({"protocol_version":1,"request_id":"request-1","sequence":1,"event":"started","timestamp_monotonic_ms":0,"payload":{}}),
            json!({"protocol_version":1,"request_id":"request-1","sequence":2,"event":"model_loading","timestamp_monotonic_ms":1,"payload":{}}),
            json!({"protocol_version":1,"request_id":"request-1","sequence":3,"event":"model_loaded","timestamp_monotonic_ms":2,"payload":{"model_load_seconds":0.1}}),
            json!({"protocol_version":1,"request_id":"request-1","sequence":4,"event":"transcription_started","timestamp_monotonic_ms":3,"payload":{"language":"fr","threads":2,"compute_type":"int8","audio_duration_seconds":2.0}}),
            json!({"protocol_version":1,"request_id":"request-1","sequence":5,"event":"segment_processed","timestamp_monotonic_ms":4,"payload":{"segments_processed":1,"audio_position_seconds":1.0,"audio_duration_seconds":2.0,"percent":50}}),
            json!({"protocol_version":1,"request_id":"request-1","sequence":6,"event":"result_writing","timestamp_monotonic_ms":5,"payload":{}}),
            json!({"protocol_version":1,"request_id":"request-1","sequence":7,"event":"completed","timestamp_monotonic_ms":6,"payload":{"output_path":"/tmp/result.json","segments_processed":1,"model_load_seconds":0.1,"transcription_seconds":0.2,"audio_duration_seconds":2.0}}),
        ];
        let output =
            events.iter().map(|event| format!("printf '%s\\n' '{}'\n", event)).collect::<String>();
        let (_directory, script) = executable_script(&format!("cat >/dev/null\n{output}"))?;
        let command = Command::new(script);
        let mut received = Vec::new();
        let run = {
            let mut callback = |event: nemo_core::ExecutionProgress| received.push(event);
            run_worker_process(
                command,
                br#"{"request":"payload"}"#,
                Duration::from_secs(5),
                "request-1",
                Some(&mut callback),
            )?
        };

        assert_eq!(run.observed_segment_count, 1);
        assert!(run.completed_payload.is_some());
        assert!(received.iter().any(|event| event.percent == Some(50)));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn process_runner_continues_when_progress_position_exceeds_audio_duration()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::run_worker_process;
        use serde_json::json;
        use std::{process::Command, time::Duration};

        let events = [
            json!({"protocol_version":1,"request_id":"request-1","sequence":1,"event":"started","timestamp_monotonic_ms":0,"payload":{}}),
            json!({"protocol_version":1,"request_id":"request-1","sequence":2,"event":"transcription_started","timestamp_monotonic_ms":1,"payload":{"language":"fr","threads":2,"compute_type":"int8","audio_duration_seconds":2.0}}),
            json!({"protocol_version":1,"request_id":"request-1","sequence":3,"event":"segment_processed","timestamp_monotonic_ms":2,"payload":{"segments_processed":1,"audio_position_seconds":2.5,"audio_duration_seconds":2.0,"percent":99}}),
            json!({"protocol_version":1,"request_id":"request-1","sequence":4,"event":"completed","timestamp_monotonic_ms":3,"payload":{"output_path":"/tmp/result.json","segments_processed":1,"model_load_seconds":0.1,"transcription_seconds":0.2,"audio_duration_seconds":2.0}}),
        ];
        let output =
            events.iter().map(|event| format!("printf '%s\\n' '{}';\n", event)).collect::<String>();
        let (_directory, script) = executable_script(&format!("cat >/dev/null\n{output}"))?;
        let command = Command::new(script);
        let mut received = Vec::new();
        let run = {
            let mut callback = |event: nemo_core::ExecutionProgress| received.push(event);
            run_worker_process(
                command,
                br#"{"request":"payload"}"#,
                Duration::from_secs(5),
                "request-1",
                Some(&mut callback),
            )?
        };

        assert_eq!(run.observed_segment_count, 1);
        assert!(run.completed_payload.is_some());
        assert!(received.iter().any(|event| {
            event.kind == nemo_core::ExecutionProgressKind::Warning
                && event.message.contains("dépasse la durée")
        }));
        assert!(!received.iter().any(|event| event.percent == Some(99)));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn process_runner_emits_rust_heartbeat_when_worker_is_silent()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::run_worker_process;
        use std::{process::Command, time::Duration};

        let (_directory, script) = executable_script("cat >/dev/null\nexec sleep 1.5")?;
        let mut received = Vec::new();
        let result = {
            let mut callback = |event: nemo_core::ExecutionProgress| received.push(event);
            run_worker_process(
                Command::new(script),
                b"{}",
                Duration::from_secs(4),
                "request-1",
                Some(&mut callback),
            )
        };
        assert!(result.is_err());
        let error = result.err().ok_or("worker without completed event unexpectedly succeeded")?;

        assert!(error.to_string().contains("completed"));
        assert!(received.iter().any(|event| {
            event.message.contains("Processus faster-whisper toujours actif")
                && event.percent.is_none()
        }));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn process_runner_rejects_zero_timeout_without_spawning()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::run_worker_process;
        use std::{process::Command, time::Duration};

        let (directory, script) = executable_script("touch worker-was-started")?;
        let mut command = Command::new(script);
        command.current_dir(directory.path());
        let result = run_worker_process(command, b"{}", Duration::ZERO, "request-1", None);
        assert!(result.is_err());
        let error = result.err().ok_or("zero timeout unexpectedly launched the worker")?;

        assert!(error.to_string().contains("timeout"));
        assert!(!directory.path().join("worker-was-started").exists());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn process_timeout_also_covers_a_worker_that_never_reads_stdin()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::run_worker_process;
        use std::{
            process::Command,
            time::{Duration, Instant},
        };

        let (_directory, script) = executable_script("while :; do :; done")?;
        let started = Instant::now();
        let request_bytes = vec![b'x'; 1024 * 1024];
        let result = run_worker_process(
            Command::new(script),
            &request_bytes,
            Duration::from_millis(150),
            "request-1",
            None,
        );
        assert!(result.is_err());
        let error = result.err().ok_or("worker that ignores stdin unexpectedly succeeded")?;

        assert!(error.to_string().contains("timeout"));
        assert!(started.elapsed() < Duration::from_secs(3));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn process_runner_requires_jsonl_stdout_to_be_opted_in()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::run_worker_process;
        use std::{process::Command, time::Duration};

        let (_directory, script) = executable_script("cat >/dev/null\nprintf 'not-json\\n'")?;
        let result = run_worker_process(
            Command::new(script),
            b"{}",
            Duration::from_secs(3),
            "request-1",
            None,
        );
        assert!(result.is_err());
        let error = result.err().ok_or("worker stdout unexpectedly accepted without progress")?;

        assert!(error.to_string().contains("stdout non vide"));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn startup_request_paths_must_be_utf8_representable() {
        use std::os::unix::ffi::OsStrExt;
        let path = Path::new(std::ffi::OsStr::from_bytes(b"/tmp/audio-\xff.wav"));
        assert!(path_to_utf8(path, "audio").is_err());
    }
}
