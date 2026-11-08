//! Adaptateur ASR local pour `whisper-cli`.
//!
//! Le crate ne télécharge ni modèle ni binaire. Il exécute un `whisper-cli`
//! explicitement installé, sur un WAV PCM préparé par `nemo-media`.
#![forbid(unsafe_code)]

use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Read},
    path::Path,
    process::{Command, ExitStatus, Stdio},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use nemo_core::{
    CoreError, CoreResult, TranscriptionEngine, TranscriptionOptions, TranscriptionOutput,
    TranscriptionSegment,
};
use serde_json::Value;

const MAX_STDOUT_BYTES: usize = 128 * 1024;
const MAX_STDERR_BYTES: usize = 32 * 1024;
const MAX_JSON_BYTES: u64 = 64 * 1024 * 1024;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(6 * 60 * 60);

/// Adaptateur de l'exécutable `whisper-cli` livré par whisper.cpp.
#[derive(Debug, Clone)]
pub struct WhisperCliEngine {
    program: OsString,
    timeout: Duration,
}

impl Default for WhisperCliEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl WhisperCliEngine {
    /// Utilise `whisper-cli` depuis le `PATH` avec un délai maximal de six heures.
    #[must_use]
    pub fn new() -> Self {
        Self {
            program: OsString::from("whisper-cli"),
            timeout: DEFAULT_TIMEOUT,
        }
    }

    /// Constructeur déterministe, notamment destiné aux tests avec exécutable simulé.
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
    ) -> CoreResult<TranscriptionOutput> {
        validate_regular_file(input_audio, "audio")?;
        validate_regular_file(model_path, "modèle")?;
        validate_output_path(output_json)?;

        let output_prefix = output_json.with_extension("");
        let mut command = Command::new(&self.program);
        command
            .arg("--no-gpu")
            .arg("--no-prints")
            .arg("--output-json")
            .arg("--output-file")
            .arg(&output_prefix)
            .arg("--threads")
            .arg(options.threads.to_string())
            .arg("--language")
            .arg(&options.language);

        if let Some(prompt) = options.effective_prompt() {
            command.arg("--prompt").arg(prompt);
        }

        command
            .arg("--model")
            .arg(model_path)
            .arg("--file")
            .arg(input_audio);

        if let Err(error) = run_command(command, self.timeout, "transcribe") {
            let _remove_partial_result = fs::remove_file(output_json);
            return Err(error);
        }

        let metadata = match fs::symlink_metadata(output_json) {
            Ok(metadata) => metadata,
            Err(error) => {
                return Err(external_error(
                    "transcribe",
                    format!(
                        "whisper-cli n'a pas créé le JSON attendu {} : {error}",
                        output_json.display()
                    ),
                ));
            }
        };
        if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() == 0 {
            let _remove_invalid_result = fs::remove_file(output_json);
            return Err(external_error(
                "parse_output",
                "la sortie JSON de whisper-cli n'est pas un fichier régulier non vide",
            ));
        }
        if metadata.len() > MAX_JSON_BYTES {
            let _remove_oversized_result = fs::remove_file(output_json);
            return Err(external_error(
                "parse_output",
                format!("la sortie JSON dépasse la limite de {MAX_JSON_BYTES} octets"),
            ));
        }

        // Le fichier peut évoluer entre le contrôle de métadonnées et la lecture.
        // Limiter aussi la lecture elle-même évite qu'une course ou un fichier local
        // inattendu fasse allouer plus que la borne annoncée.
        let file = fs::File::open(output_json).map_err(|error| {
            let _remove_unreadable_result = fs::remove_file(output_json);
            external_error(
                "read_output",
                format!("ouverture de {} : {error}", output_json.display()),
            )
        })?;
        let mut bytes = Vec::with_capacity(metadata.len().min(MAX_JSON_BYTES) as usize);
        if let Err(error) = file.take(MAX_JSON_BYTES + 1).read_to_end(&mut bytes) {
            let _remove_unreadable_result = fs::remove_file(output_json);
            return Err(external_error(
                "read_output",
                format!("lecture de {} : {error}", output_json.display()),
            ));
        }
        if bytes.len() as u64 > MAX_JSON_BYTES {
            let _remove_oversized_result = fs::remove_file(output_json);
            return Err(external_error(
                "parse_output",
                format!("la sortie JSON dépasse la limite de {MAX_JSON_BYTES} octets"),
            ));
        }
        match parse_whisper_json(&bytes) {
            Ok(output) => Ok(output),
            Err(error) => {
                let _remove_invalid_result = fs::remove_file(output_json);
                Err(error)
            }
        }
    }
}

impl TranscriptionEngine for WhisperCliEngine {
    fn version(&self) -> CoreResult<String> {
        let mut command = Command::new(&self.program);
        command.arg("--version");
        let output = run_command(command, self.timeout.min(Duration::from_secs(15)), "version")?;
        let version_bytes = if output.stdout.bytes.is_empty() { &output.stderr.bytes } else { &output.stdout.bytes };
        let version = String::from_utf8_lossy(version_bytes)
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned();
        if version.is_empty() {
            return Err(external_error("version", "whisper-cli n'a retourné aucune version"));
        }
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
        self.execute_transcription(input_audio, model_path, output_json, options)
    }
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

fn validate_output_path(output_json: &Path) -> CoreResult<()> {
    if !output_json
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
    {
        return Err(external_error("validate_output", "la sortie doit porter l'extension `.json`"));
    }
    let parent = output_json.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let parent_metadata = fs::metadata(parent).map_err(|error| {
        external_error("validate_output", format!("dossier de sortie {} : {error}", parent.display()))
    })?;
    if !parent_metadata.is_dir() {
        return Err(external_error("validate_output", "le dossier de sortie n'est pas un répertoire"));
    }
    match fs::symlink_metadata(output_json) {
        Ok(_) => Err(external_error(
            "validate_output",
            format!("la sortie existe déjà : {}", output_json.display()),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(external_error(
            "validate_output",
            format!("vérification de {} : {error}", output_json.display()),
        )),
    }
}

/// Parse le JSON officiel `--output-json` ; les offsets numériques upstream sont déjà en millisecondes.
fn parse_whisper_json(bytes: &[u8]) -> CoreResult<TranscriptionOutput> {
    let document: Value = serde_json::from_slice(bytes).map_err(|error| {
        external_error("parse_output", format!("JSON Whisper invalide : {error}"))
    })?;
    let language = document
        .get("result")
        .and_then(|result| result.get("language"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_lowercase);
    let raw_segments = document
        .get("transcription")
        .and_then(Value::as_array)
        .ok_or_else(|| external_error("parse_output", "tableau `transcription` absent"))?;
    let mut segments = Vec::with_capacity(raw_segments.len());
    for (index, raw_segment) in raw_segments.iter().enumerate() {
        let offsets = raw_segment
            .get("offsets")
            .ok_or_else(|| external_error("parse_output", format!("offsets absents au segment {}", index + 1)))?;
        let start_units = parse_non_negative_integer(offsets.get("from")).ok_or_else(|| {
            external_error("parse_output", format!("offset de début invalide au segment {}", index + 1))
        })?;
        let end_units = parse_non_negative_integer(offsets.get("to")).ok_or_else(|| {
            external_error("parse_output", format!("offset de fin invalide au segment {}", index + 1))
        })?;
        // whisper.cpp récupère des timestamps internes en centisecondes,
        // puis écrit explicitement `t0 * 10` dans le JSON : les nombres
        // `offsets.from/to` du fichier sont donc déjà des millisecondes.
        let start_ms = start_units;
        let end_ms = end_units;
        let text = raw_segment
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| external_error("parse_output", format!("texte absent au segment {}", index + 1)))?
            .trim()
            .to_owned();
        if text.is_empty() {
            continue;
        }
        segments.push(TranscriptionSegment {
            start_ms,
            end_ms,
            text,
            speaker_label: None,
            confidence: None,
        });
    }

    let output = TranscriptionOutput { detected_language: language, segments };
    output.validate().map_err(|error| {
        external_error("validate_output", format!("résultat ASR incohérent : {error}"))
    })?;
    Ok(output)
}

fn parse_non_negative_integer(value: Option<&Value>) -> Option<u64> {
    value?.as_u64().or_else(|| value?.as_str()?.parse::<u64>().ok())
}

struct CapturedBytes {
    bytes: Vec<u8>,
    truncated: bool,
}

struct CommandOutput {
    stdout: CapturedBytes,
    stderr: CapturedBytes,
}

fn run_command(mut command: Command, timeout: Duration, operation: &'static str) -> CoreResult<CommandOutput> {
    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| external_error(operation, format!("démarrage de {program} : {error}")))?;
    let stdout = child.stdout.take().ok_or_else(|| {
        let _kill_result = child.kill();
        external_error(operation, "flux stdout indisponible")
    })?;
    let stderr = child.stderr.take().ok_or_else(|| {
        let _kill_result = child.kill();
        external_error(operation, "flux stderr indisponible")
    })?;
    let stdout_reader = spawn_reader(stdout, MAX_STDOUT_BYTES);
    let stderr_reader = spawn_reader(stderr, MAX_STDERR_BYTES);
    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status: ExitStatus = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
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
                return Err(external_error(operation, format!("surveillance de {program} : {error}")));
            }
        }
    };
    let stdout = join_reader(stdout_reader, operation)?;
    let stderr = join_reader(stderr_reader, operation)?;
    if timed_out {
        return Err(external_error(
            operation,
            format!("{program} a dépassé le délai de {:.1} s", timeout.as_secs_f64()),
        ));
    }
    // La sortie standard peut contenir la transcription texte complète : elle est
    // drainée mais volontairement bornée en mémoire et sa troncature n'invalide pas
    // le JSON écrit dans le fichier. Seul stderr sert au diagnostic d'un échec.
    if !status.success() {
        let stderr_text = String::from_utf8_lossy(&stderr.bytes).trim().to_owned();
        let detail = if stderr_text.is_empty() { "aucun détail stderr" } else { &stderr_text };
        let truncation_note = if stderr.truncated { " [stderr tronqué]" } else { "" };
        return Err(external_error(
            operation,
            format!("{program} a terminé avec le code {:?} : {detail}{truncation_note}", status.code()),
        ));
    }
    Ok(CommandOutput { stdout, stderr })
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

fn external_error(operation: &'static str, message: impl Into<String>) -> CoreError {
    CoreError::External { component: "whisper.cpp", operation, message: message.into() }
}

#[cfg(all(test, unix))]
mod tests {
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
        path::Path,
        time::Duration,
    };

    use nemo_core::{TranscriptionEngine, TranscriptionOptions};

    use super::{WhisperCliEngine, parse_whisper_json};

    const WHISPER_JSON: &str = r#"{
        "result": {"language": "fr"},
        "transcription": [
            {"timestamps": {"from": "00:00:00.000", "to": "00:00:01.500"}, "offsets": {"from": 0, "to": 1500}, "text": " Bonjour Nemo."},
            {"timestamps": {"from": "00:00:01.500", "to": "00:00:02.300"}, "offsets": {"from": 1500, "to": 2300}, "text": " La transcription fonctionne."}
        ]
    }"#;

    fn write_executable(path: &Path, contents: &str) -> Result<(), Box<dyn std::error::Error>> {
        fs::write(path, contents)?;
        let mut permissions = fs::metadata(path)?.permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions)?;
        Ok(())
    }

    #[test]
    fn parses_official_json_offsets_as_milliseconds() -> Result<(), Box<dyn std::error::Error>> {
        let output = parse_whisper_json(WHISPER_JSON.as_bytes())?;
        assert_eq!(output.detected_language.as_deref(), Some("fr"));
        assert_eq!(output.segments.len(), 2);
        assert_eq!(output.segments[0].start_ms, 0);
        assert_eq!(output.segments[0].end_ms, 1_500);
        assert_eq!(output.segments[1].start_ms, 1_500);
        assert_eq!(output.segments[1].end_ms, 2_300);
        assert_eq!(output.segments[0].text, "Bonjour Nemo.");
        Ok(())
    }

    #[test]
    fn accepts_a_valid_empty_transcription_for_silence() -> Result<(), Box<dyn std::error::Error>> {
        let output = parse_whisper_json(br#"{"result":{"language":"fr"},"transcription":[]}"#)?;
        assert!(output.segments.is_empty());
        Ok(())
    }

    #[test]
    fn rejects_missing_offsets_and_invalid_segment_ranges() {
        assert!(parse_whisper_json(br#"{"transcription":[{"text":"x"}]}"#).is_err());
        assert!(parse_whisper_json(
            br#"{"transcription":[{"offsets":{"from":200,"to":100},"text":"x"}]}"#
        ).is_err());
    }

    #[test]
    fn invokes_whisper_without_a_shell_and_persists_raw_json() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("audio avec espaces; $source.wav");
        let model = dir.path().join("ggml-small-q5_1.bin");
        fs::write(&input, b"RIFF test WAV")?;
        fs::write(&model, b"model fixture")?;
        let executable = dir.path().join("fake-whisper-cli");
        write_executable(
            &executable,
            &format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'whisper-cli test 1.0'; exit 0; fi\ni=0\nwhile [ \"$i\" -lt 20000 ]; do printf '%s\\n' 'long stdout transcript line'; i=$((i + 1)); done\nout=\nprompt=\nwhile [ \"$#\" -gt 0 ]; do\n  case \"$1\" in\n    --output-file) out=\"$2\"; shift 2 ;;\n    --prompt) prompt=\"$2\"; shift 2 ;;\n    *) shift ;;\n  esac\ndone\n[ \"$prompt\" = 'Sécurité réseaux. Noms propres et termes techniques : QoS, VoIP' ] || {{ echo 'prompt initial absent ou incorrect' >&2; exit 9; }}\ncat > \"${{out}}.json\" <<'JSON'\n{WHISPER_JSON}\nJSON\n"
            ),
        )?;
        let engine = WhisperCliEngine::with_program(executable.into_os_string(), Duration::from_secs(10));
        assert_eq!(engine.version()?, "whisper-cli test 1.0");
        let output_json = dir.path().join("run with spaces/transcript.json");
        fs::create_dir_all(output_json.parent().ok_or("parent absent")?)?;
        let output = engine.transcribe(
            &input,
            &model,
            &output_json,
            TranscriptionOptions {
                language: "auto".to_owned(),
                threads: 2,
                initial_prompt: Some("Sécurité réseaux".to_owned()),
                lexicon_terms: vec!["QoS".to_owned(), "VoIP".to_owned()],
            },
        )?;
        assert_eq!(output.segments.len(), 2);
        assert!(output_json.is_file());
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&fs::read(output_json)?)?["result"]["language"], "fr");
        Ok(())
    }

    #[test]
    fn rejects_symlink_input_and_existing_output() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let real_input = dir.path().join("real.wav");
        let input_link = dir.path().join("linked.wav");
        let model = dir.path().join("model.bin");
        let executable = dir.path().join("unused-whisper-cli");
        fs::write(&real_input, b"audio")?;
        fs::write(&model, b"model")?;
        write_executable(&executable, "#!/bin/sh\nexit 0\n")?;
        symlink(&real_input, &input_link)?;
        let engine = WhisperCliEngine::with_program(executable.into_os_string(), Duration::from_secs(1));
        assert!(engine.transcribe(
            &input_link,
            &model,
            &dir.path().join("result.json"),
            TranscriptionOptions::default(),
        ).is_err());
        let output = dir.path().join("exists.json");
        fs::write(&output, b"existing")?;
        assert!(engine.transcribe(
            &real_input,
            &model,
            &output,
            TranscriptionOptions::default(),
        ).is_err());
        assert_eq!(fs::read(output)?, b"existing");
        Ok(())
    }

    #[test]
    fn reports_process_failure_and_timeout() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("input.wav");
        let model = dir.path().join("model.bin");
        fs::write(&input, b"audio")?;
        fs::write(&model, b"model")?;
        let failing = dir.path().join("failing-whisper-cli");
        write_executable(&failing, "#!/bin/sh\necho 'model load failed' >&2\nexit 7\n")?;
        let failing_engine = WhisperCliEngine::with_program(failing.into_os_string(), Duration::from_secs(1));
        let failed_output = dir.path().join("failed.json");
        let failure = failing_engine.transcribe(
            &input,
            &model,
            &failed_output,
            TranscriptionOptions::default(),
        );
        assert!(failure.is_err());
        assert!(!failed_output.exists());

        let slow = dir.path().join("slow-whisper-cli");
        write_executable(&slow, "#!/bin/sh\nwhile :; do :; done\n")?;
        let slow_engine = WhisperCliEngine::with_program(slow.into_os_string(), Duration::from_millis(80));
        assert!(slow_engine.transcribe(
            &input,
            &model,
            &dir.path().join("timeout.json"),
            TranscriptionOptions::default(),
        ).is_err());
        Ok(())
    }
}
