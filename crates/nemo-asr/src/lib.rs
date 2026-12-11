//! Adaptateur ASR local pour `whisper-cli`.
//!
//! Le crate ne télécharge ni modèle ni binaire. Il exécute un `whisper-cli`
//! explicitement installé, sur un WAV PCM préparé par `nemo-media`.
#![forbid(unsafe_code)]

mod engine_factory;
mod faster_whisper;
mod migration;
mod model_catalog;
mod model_download;
mod model_lock;
mod progress_supervisor;
mod transcribe_set;
mod worker_protocol;

pub use engine_factory::AsrEngineFactory;
pub use faster_whisper::{FasterWhisperEngine, discover_faster_whisper_worker};
pub use migration::{AsrMigrationError, AsrMigrationReport, migrate_legacy_configuration};
pub use model_catalog::{
    ArtifactQualification, MODEL_ARTIFACTS, ModelArtifactDescriptor, artifact_for, logical_models,
};
pub use model_download::{
    ModelDownloadReport, download_model, download_model_with_progress, verify_model,
};
pub use model_lock::AsrModelLock;
pub use transcribe_set::{
    BUILTIN_STANDARD_ID, MAX_TRANSCRIBE_SET_BYTES, TRANSCRIBE_SET_SCHEMA_VERSION, TranscribeSet,
    TranscribeSetError, TranscribeSetStore, TranscribeSetSummary,
};

use progress_supervisor::{HEARTBEAT_INTERVAL, ProgressHeartbeat};

use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::mpsc::{self, SyncSender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use nemo_core::{
    CoreError, CoreResult, ExecutionProgress, ProgressCallback, TranscriptionDiagnostic,
    TranscriptionEngine, TranscriptionOptions, TranscriptionOutput, TranscriptionSegment,
};
use serde_json::Value;

const MAX_STDOUT_BYTES: usize = 128 * 1024;
const MAX_STDERR_BYTES: usize = 32 * 1024;
const MAX_JSON_BYTES: u64 = 64 * 1024 * 1024;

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
    /// Utilise `whisper-cli` depuis le `PATH` avec le délai de transcription configuré.
    #[must_use]
    pub fn new() -> Self {
        Self {
            program: Self::whisper_program(
                std::env::var_os("NEMO_WHISPER_CLI_BIN"),
                Self::installed_whisper(),
                OsString::from(nemo_config::defaults().transcription.program.as_str()),
            ),
            timeout: Duration::from_secs(nemo_config::defaults().transcription.timeout_seconds),
        }
    }

    /// Construit whisper-cli avec le délai explicite des préférences ASR.
    #[must_use]
    pub fn with_timeout(timeout: Duration) -> Self {
        let mut engine = Self::new();
        engine.timeout = timeout;
        engine
    }

    /// Constructeur déterministe, notamment destiné aux tests avec exécutable simulé.
    #[must_use]
    pub fn with_program(program: impl Into<OsString>, timeout: Duration) -> Self {
        Self { program: program.into(), timeout }
    }

    fn whisper_program(
        environment_override: Option<OsString>,
        sibling_binary: Option<PathBuf>,
        configured_program: OsString,
    ) -> OsString {
        environment_override
            .or_else(|| sibling_binary.map(|path| path.into_os_string()))
            .unwrap_or(configured_program)
    }

    fn installed_whisper() -> Option<PathBuf> {
        let executable = std::env::current_exe().ok()?;
        let name = if cfg!(windows) { "whisper-cli.exe" } else { "whisper-cli" };
        let sibling = executable.parent()?.join(name);
        let user_bin = if cfg!(windows) {
            None
        } else {
            Some(std::env::var_os("HOME").map(PathBuf::from)?.join(".local").join("bin").join(name))
        };
        Self::select_installed_whisper(&sibling, user_bin.as_deref())
    }

    fn select_installed_whisper(sibling: &Path, user_bin: Option<&Path>) -> Option<PathBuf> {
        if is_regular_non_symlink(sibling) {
            return Some(sibling.to_path_buf());
        }
        user_bin.filter(|path| is_regular_non_symlink(path)).map(Path::to_path_buf)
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
        validate_regular_file(model_path, "modèle")?;
        validate_output_path(output_json)?;

        let output_prefix = output_json.with_extension("");
        let mut command = Command::new(&self.program);
        command.arg("--no-gpu").arg("--no-prints");
        if progress.is_some() {
            command.arg("--print-progress");
        }
        command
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
        append_whisper_cpp_options(&mut command, &engine_options)?;

        command.arg("--model").arg(model_path).arg("--file").arg(input_audio);

        if let Some(callback) = progress.as_mut() {
            callback(ExecutionProgress::activity("Démarrage de Whisper et chargement du modèle"));
        }
        // Le résultat peut être partiel mais récupérable par nemo-app.
        // L'adaptateur ne décide jamais de sa suppression.
        run_command_with_progress(command, self.timeout, "transcribe", progress.as_deref_mut())?;
        if let Some(callback) = progress.as_mut() {
            callback(ExecutionProgress::activity(
                "Whisper a terminé ; lecture et validation du résultat JSON",
            ));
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
            return Err(external_error(
                "parse_output",
                "la sortie JSON de whisper-cli n'est pas un fichier régulier non vide",
            ));
        }
        if metadata.len() > MAX_JSON_BYTES {
            return Err(external_error(
                "parse_output",
                format!("la sortie JSON dépasse la limite de {MAX_JSON_BYTES} octets"),
            ));
        }

        // Le fichier peut évoluer entre le contrôle de métadonnées et la lecture.
        // Limiter aussi la lecture elle-même évite qu'une course ou un fichier local
        // inattendu fasse allouer plus que la borne annoncée.
        let file = fs::File::open(output_json).map_err(|error| {
            external_error(
                "read_output",
                format!("ouverture de {} : {error}", output_json.display()),
            )
        })?;
        let mut bytes = Vec::with_capacity(metadata.len().min(MAX_JSON_BYTES) as usize);
        if let Err(error) = file.take(MAX_JSON_BYTES + 1).read_to_end(&mut bytes) {
            return Err(external_error(
                "read_output",
                format!("lecture de {} : {error}", output_json.display()),
            ));
        }
        if bytes.len() as u64 > MAX_JSON_BYTES {
            return Err(external_error(
                "parse_output",
                format!("la sortie JSON dépasse la limite de {MAX_JSON_BYTES} octets"),
            ));
        }
        match parse_whisper_json_with_diagnostics(&bytes) {
            Ok((output, repaired_unicode)) => {
                if let Some(callback) = progress.as_mut() {
                    if repaired_unicode {
                        callback(ExecutionProgress::warning(
                            "La sortie Whisper contenait un substitut Unicode isolé ou une séquence UTF-8 invalide ; le caractère concerné a été remplacé par U+FFFD. Le JSON brut original est conservé.",
                        ));
                    }
                    if !output.diagnostics.is_empty() {
                        callback(ExecutionProgress::warning(format!(
                            "Whisper a produit {} anomalie(s) récupérable(s) : les segments exploitables sont conservés et les autres restent disponibles pour révision.",
                            output.diagnostics.len(),
                        )));
                    }
                    callback(ExecutionProgress::activity("Transcription Whisper validée"));
                }
                Ok(output)
            }
            // Conserver la sortie brute : elle permet d'inspecter une sortie upstream
            // malformée et de corriger le parseur sans devoir relancer une transcription longue.
            Err(error) => Err(error),
        }
    }
}

fn is_regular_non_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && !metadata.file_type().is_symlink())
}

impl TranscriptionEngine for WhisperCliEngine {
    fn version(&self) -> CoreResult<String> {
        let mut command = Command::new(&self.program);
        command.arg("--version");
        let output = run_command(command, self.timeout.min(Duration::from_secs(15)), "version")?;
        parse_version_output(&output)
    }

    fn version_with_progress(&self, progress: &mut ProgressCallback<'_>) -> CoreResult<String> {
        progress(ExecutionProgress::activity("Interrogation de whisper-cli --version"));
        let mut command = Command::new(&self.program);
        command.arg("--version");
        let output = run_command_with_progress(
            command,
            self.timeout.min(Duration::from_secs(15)),
            "version",
            Some(&mut *progress),
        )?;
        let version = parse_version_output(&output)?;
        progress(ExecutionProgress::activity(format!("Moteur Whisper détecté : {version}")));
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
        self.execute_transcription(input_audio, model_path, output_json, options, Value::Null, None)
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
            Value::Null,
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

fn append_whisper_cpp_options(command: &mut Command, options: &Value) -> CoreResult<()> {
    if options.is_null() {
        return Ok(());
    }
    let object = options.as_object().ok_or_else(|| {
        external_error("validate_options", "les options whisper.cpp doivent être un objet JSON")
    })?;
    let allowed = [
        "beam_size",
        "condition_on_previous_text",
        "temperature",
        "temperature_increment",
        "no_speech_threshold",
    ];
    if let Some(unknown) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(external_error(
            "validate_options",
            format!("option whisper.cpp inconnue : {unknown}"),
        ));
    }
    let beam_size = object
        .get("beam_size")
        .and_then(Value::as_u64)
        .filter(|value| (1..=20).contains(value))
        .ok_or_else(|| {
            external_error("validate_options", "beam_size whisper.cpp absent ou invalide")
        })?;
    command.arg("--beam-size").arg(beam_size.to_string());

    let condition_on_previous_text =
        object.get("condition_on_previous_text").and_then(Value::as_bool).ok_or_else(|| {
            external_error("validate_options", "condition_on_previous_text absent ou invalide")
        })?;
    if !condition_on_previous_text {
        command.arg("--no-context");
    }

    for (key, flag) in [
        ("temperature", "--temperature"),
        ("temperature_increment", "--temperature-inc"),
        ("no_speech_threshold", "--no-speech-thold"),
    ] {
        let number = object
            .get(key)
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
            .ok_or_else(|| {
                external_error("validate_options", format!("{key} absent ou invalide"))
            })?;
        command.arg(flag).arg(number.to_string());
    }
    Ok(())
}

fn parse_version_output(output: &CommandOutput) -> CoreResult<String> {
    let version_bytes =
        if output.stdout.bytes.is_empty() { &output.stderr.bytes } else { &output.stdout.bytes };
    let version =
        String::from_utf8_lossy(version_bytes).lines().next().unwrap_or_default().trim().to_owned();
    if version.is_empty() {
        return Err(external_error("version", "whisper-cli n'a retourné aucune version"));
    }
    Ok(version)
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
    let parent =
        output_json.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let parent_metadata = fs::metadata(parent).map_err(|error| {
        external_error(
            "validate_output",
            format!("dossier de sortie {} : {error}", parent.display()),
        )
    })?;
    if !parent_metadata.is_dir() {
        return Err(external_error(
            "validate_output",
            "le dossier de sortie n'est pas un répertoire",
        ));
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
///
/// Cette entrée publique sert également à récupérer une sortie brute conservée après un échec
/// de validation. Les segments localement incohérents sont mis en quarantaine dans les
/// diagnostics ; les segments valides restent disponibles sans relancer Whisper.
pub fn parse_whisper_json_for_recovery(bytes: &[u8]) -> CoreResult<TranscriptionOutput> {
    parse_whisper_json_with_diagnostics(bytes).map(|(output, _)| output)
}

#[cfg(test)]
fn parse_whisper_json(bytes: &[u8]) -> CoreResult<TranscriptionOutput> {
    parse_whisper_json_for_recovery(bytes)
}

/// Répare uniquement les séquences Unicode qui ne peuvent pas représenter un scalaire valide.
/// Les paires UTF-16 valides et les échappements JSON sans rapport sont copiés à l'identique.
fn sanitize_whisper_json(bytes: &[u8]) -> (Vec<u8>, bool) {
    let mut repaired = std::str::from_utf8(bytes).is_err();
    let decoded = String::from_utf8_lossy(bytes);
    let input = decoded.as_bytes();
    let mut output = Vec::with_capacity(input.len());
    let mut index = 0_usize;
    let mut inside_string = false;

    while index < input.len() {
        let byte = input[index];
        if !inside_string {
            output.push(byte);
            if byte == b'"' {
                inside_string = true;
            }
            index += 1;
            continue;
        }

        match byte {
            b'"' => {
                inside_string = false;
                output.push(byte);
                index += 1;
            }
            b'\\' if input.get(index + 1) == Some(&b'u') => {
                let Some(code_unit) = parse_json_hex_unit(input, index + 2) else {
                    // Laisser serde_json produire l'erreur précise pour un échappement invalide.
                    output.push(byte);
                    index += 1;
                    continue;
                };
                if (0xD800..=0xDBFF).contains(&code_unit) {
                    let low_start = index.saturating_add(6);
                    let low_unit = if input.get(low_start) == Some(&b'\\')
                        && input.get(low_start + 1) == Some(&b'u')
                    {
                        parse_json_hex_unit(input, low_start + 2)
                    } else {
                        None
                    };
                    if low_unit.is_some_and(|unit| (0xDC00..=0xDFFF).contains(&unit)) {
                        output.extend_from_slice(&input[index..index + 12]);
                        index += 12;
                    } else {
                        output.extend_from_slice(b"\\uFFFD");
                        index += 6;
                        repaired = true;
                    }
                } else if (0xDC00..=0xDFFF).contains(&code_unit) {
                    output.extend_from_slice(b"\\uFFFD");
                    index += 6;
                    repaired = true;
                } else {
                    output.extend_from_slice(&input[index..index + 6]);
                    index += 6;
                }
            }
            b'\\' if index + 1 < input.len() => {
                output.extend_from_slice(&input[index..index + 2]);
                index += 2;
            }
            _ => {
                output.push(byte);
                index += 1;
            }
        }
    }

    (output, repaired)
}

fn parse_json_hex_unit(input: &[u8], start: usize) -> Option<u16> {
    let digits = input.get(start..start.checked_add(4)?)?;
    let mut value = 0_u16;
    for digit in digits {
        let nibble = match *digit {
            b'0'..=b'9' => *digit - b'0',
            b'a'..=b'f' => *digit - b'a' + 10,
            b'A'..=b'F' => *digit - b'A' + 10,
            _ => return None,
        };
        value = value.checked_mul(16)?.checked_add(u16::from(nibble))?;
    }
    Some(value)
}

fn parse_whisper_json_with_diagnostics(bytes: &[u8]) -> CoreResult<(TranscriptionOutput, bool)> {
    let (sanitized_bytes, repaired_unicode) = sanitize_whisper_json(bytes);
    let document: Value = serde_json::from_slice(&sanitized_bytes).map_err(|error| {
        external_error("parse_output", format!("JSON Whisper invalide : {error}"))
    })?;
    let mut diagnostics = Vec::new();
    let raw_language = document
        .get("result")
        .and_then(|result| result.get("language"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_lowercase);
    let language = match raw_language {
        Some(language)
            if (2..=3).contains(&language.len())
                && language.bytes().all(|byte| byte.is_ascii_alphabetic()) =>
        {
            Some(language)
        }
        Some(language) => {
            diagnostics.push(whisper_diagnostic(
                "invalid_detected_language",
                0,
                None,
                None,
                Some(language),
                concat!(
                    "le code de langue retourné par Whisper est invalide ; ",
                    "la langue reste indéterminée"
                ),
            ));
            None
        }
        None => None,
    };
    let raw_segments = document
        .get("transcription")
        .and_then(Value::as_array)
        .ok_or_else(|| external_error("parse_output", "tableau `transcription` absent"))?;

    const MAX_PARSED_SEGMENTS: usize = 250_000;
    let parse_segment_count = raw_segments.len().min(MAX_PARSED_SEGMENTS);
    let mut segments = Vec::with_capacity(parse_segment_count);
    let mut source_segment_indices = Vec::with_capacity(parse_segment_count);
    let mut previous_start = None;

    for (index, raw_segment) in raw_segments.iter().take(parse_segment_count).enumerate() {
        let source_segment_index = index + 1;
        let raw_text_value = raw_segment.get("text");
        let raw_text = raw_text_value.and_then(Value::as_str);
        let text = raw_text.map(str::trim).filter(|value| !value.is_empty()).map(str::to_owned);
        let offsets = raw_segment.get("offsets");
        let start_ms = offsets.and_then(|value| parse_non_negative_integer(value.get("from")));
        let end_ms = offsets.and_then(|value| parse_non_negative_integer(value.get("to")));

        let Some(text_value) = text else {
            let (code, message, diagnostic_text) = match raw_text {
                Some(value) => (
                    "empty_segment_text",
                    "texte vide après suppression des espaces ; segment ignoré",
                    Some(value.to_owned()),
                ),
                None if raw_text_value.is_some() => (
                    "invalid_segment_text_type",
                    "le champ texte n'est pas une chaîne ; segment isolé",
                    None,
                ),
                None => ("missing_segment_text", "texte absent ; segment isolé", None),
            };
            diagnostics.push(whisper_diagnostic(
                code,
                source_segment_index,
                start_ms,
                end_ms,
                diagnostic_text,
                message,
            ));
            continue;
        };

        if text_value.chars().any(|character| character.is_control() && !character.is_whitespace())
        {
            diagnostics.push(whisper_diagnostic(
                "invalid_segment_text",
                source_segment_index,
                start_ms,
                end_ms,
                Some(text_value),
                "texte contenant un caractère de contrôle interdit ; segment isolé \
                 et texte conservé pour révision",
            ));
            continue;
        }
        let (Some(start_ms), Some(end_ms)) = (start_ms, end_ms) else {
            diagnostics.push(whisper_diagnostic(
                "invalid_segment_offsets",
                source_segment_index,
                start_ms,
                end_ms,
                Some(text_value),
                "horodatage absent ou invalide ; texte conservé pour révision",
            ));
            continue;
        };
        if start_ms >= end_ms {
            diagnostics.push(whisper_diagnostic(
                "invalid_segment_duration",
                source_segment_index,
                Some(start_ms),
                Some(end_ms),
                Some(text_value),
                concat!(
                    "la fin du segment doit être postérieure à son début ; ",
                    "texte conservé pour révision"
                ),
            ));
            continue;
        }
        if previous_start.is_some_and(|previous| start_ms < previous) {
            diagnostics.push(whisper_diagnostic(
                "out_of_order_segment",
                source_segment_index,
                Some(start_ms),
                Some(end_ms),
                Some(text_value),
                "segment hors de l'ordre chronologique ; texte conservé pour révision",
            ));
            continue;
        }

        previous_start = Some(start_ms);
        source_segment_indices.push(source_segment_index);
        segments.push(TranscriptionSegment {
            start_ms,
            end_ms,
            text: text_value,
            speaker_label: None,
            confidence: None,
        });
    }

    if raw_segments.len() > parse_segment_count {
        let omitted_count = raw_segments.len() - parse_segment_count;
        let mut diagnostic = whisper_diagnostic(
            "segment_limit_exceeded",
            parse_segment_count + 1,
            None,
            None,
            None,
            &format!(
                concat!(
                    "{} segment(s) supplémentaires non chargés : ",
                    "limite de sécurité de {} segments atteinte ; ",
                    "le JSON brut reste conservé"
                ),
                omitted_count, MAX_PARSED_SEGMENTS
            ),
        );
        diagnostic.source_segment_end_index = Some(raw_segments.len());
        diagnostics.push(diagnostic);
    }

    if repaired_unicode {
        diagnostics.push(whisper_diagnostic(
            "unicode_repaired",
            0,
            None,
            None,
            None,
            "des séquences Unicode invalides ont été remplacées par U+FFFD ; le JSON brut est conservé",
        ));
    }
    detect_repeated_segment_sequences(&segments, &source_segment_indices, &mut diagnostics);

    let output = TranscriptionOutput { detected_language: language, segments, diagnostics };
    // Les anomalies locales sont mises en quarantaine ; les blocs valides restent exploitables.
    output.validate().map_err(|error| {
        external_error("validate_output", format!("résultat ASR incohérent : {error}"))
    })?;
    Ok((output, repaired_unicode))
}

fn whisper_diagnostic(
    code: &str,
    source_segment_index: usize,
    start_ms: Option<u64>,
    end_ms: Option<u64>,
    text: Option<String>,
    message: &str,
) -> TranscriptionDiagnostic {
    const MAX_DIAGNOSTIC_TEXT_CHARS: usize = 2_000;
    let text = text.map(|value| {
        if value.chars().count() <= MAX_DIAGNOSTIC_TEXT_CHARS {
            value
        } else {
            value.chars().take(MAX_DIAGNOSTIC_TEXT_CHARS).collect()
        }
    });
    TranscriptionDiagnostic {
        code: code.to_owned(),
        source_segment_index,
        source_segment_end_index: None,
        start_ms,
        end_ms,
        text,
        message: message.to_owned(),
    }
}

fn detect_repeated_segment_sequences(
    segments: &[TranscriptionSegment],
    source_segment_indices: &[usize],
    diagnostics: &mut Vec<TranscriptionDiagnostic>,
) {
    let mut index = 0_usize;
    while index < segments.len() {
        let normalized = normalize_repeated_text(&segments[index].text);
        if normalized.is_empty() {
            index += 1;
            continue;
        }
        let mut end = index + 1;
        while end < segments.len()
            && source_segment_indices
                .get(end)
                .copied()
                .zip(source_segment_indices.get(end - 1).copied())
                .is_some_and(|(current, previous)| current == previous.saturating_add(1))
            && normalize_repeated_text(&segments[end].text) == normalized
        {
            end += 1;
        }
        if end - index >= 5 {
            let mut diagnostic = whisper_diagnostic(
                "repeated_segment_sequence",
                source_segment_indices.get(index).copied().unwrap_or(index + 1),
                Some(segments[index].start_ms),
                Some(segments[end - 1].end_ms),
                Some(segments[index].text.clone()),
                concat!(
                    "la même phrase apparaît dans au moins cinq segments consécutifs ; ",
                    "vérifier une éventuelle boucle de décodage"
                ),
            );
            diagnostic.source_segment_end_index =
                source_segment_indices.get(end - 1).copied().or(Some(end));
            diagnostics.push(diagnostic);
        }
        index = end;
    }

    // Détecte aussi les répétitions internes très visibles dans un même segment,
    // sans supprimer ni réécrire le texte source.
    for (index, segment) in segments.iter().enumerate() {
        if let Some(phrase) = repeated_phrase(&segment.text) {
            diagnostics.push(whisper_diagnostic(
                "repeated_phrase_in_segment",
                source_segment_indices.get(index).copied().unwrap_or(index + 1),
                Some(segment.start_ms),
                Some(segment.end_ms),
                Some(phrase),
                concat!(
                    "une courte séquence de mots est répétée de nombreuses fois dans le même ",
                    "segment ; vérifier le décodage"
                ),
            ));
        }
    }
}

fn normalize_repeated_text(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .trim_matches(|character: char| !character.is_alphanumeric())
        .to_owned()
}

fn repeated_phrase(value: &str) -> Option<String> {
    let words = value.split_whitespace().collect::<Vec<_>>();
    for phrase_len in 2..=5.min(words.len() / 5) {
        for start in 0..=words.len().saturating_sub(phrase_len * 5) {
            let phrase = words[start..start + phrase_len]
                .iter()
                .map(|word| word.trim_matches(|character: char| !character.is_alphanumeric()))
                .collect::<Vec<_>>();
            if phrase.iter().any(|word| word.is_empty()) {
                continue;
            }
            let mut repeats = 1_usize;
            let mut cursor = start + phrase_len;
            while cursor + phrase_len <= words.len() {
                let matches = words[cursor..cursor + phrase_len].iter().zip(&phrase).all(
                    |(actual, expected)| {
                        actual
                            .trim_matches(|character: char| !character.is_alphanumeric())
                            .eq_ignore_ascii_case(expected)
                    },
                );
                if !matches {
                    break;
                }
                repeats += 1;
                cursor += phrase_len;
            }
            if repeats >= 5 {
                return Some(phrase.join(" "));
            }
        }
    }
    None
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

fn run_command(
    command: Command,
    timeout: Duration,
    operation: &'static str,
) -> CoreResult<CommandOutput> {
    run_command_with_progress(command, timeout, operation, None)
}

fn run_command_with_progress(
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

fn parse_whisper_progress(line: &str) -> Option<u8> {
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

fn external_error(operation: &'static str, message: impl Into<String>) -> CoreError {
    CoreError::External { component: "whisper.cpp", operation, message: message.into() }
}

#[cfg(all(test, unix))]
mod tests {
    use std::{
        ffi::OsString,
        fs,
        io::Write,
        os::unix::fs::{PermissionsExt, symlink},
        path::{Path, PathBuf},
        time::Duration,
    };

    use nemo_core::{ExecutionProgress, TranscriptionEngine, TranscriptionOptions};

    use super::{WhisperCliEngine, parse_whisper_json, parse_whisper_progress};

    const WHISPER_JSON: &str = r#"{
        "result": {"language": "fr"},
        "transcription": [
            {"timestamps": {"from": "00:00:00.000", "to": "00:00:01.500"}, "offsets": {"from": 0, "to": 1500}, "text": " Bonjour Nemo."},
            {"timestamps": {"from": "00:00:01.500", "to": "00:00:02.300"}, "offsets": {"from": 1500, "to": 2300}, "text": " La transcription fonctionne."}
        ]
    }"#;

    #[test]
    fn whisper_program_prefers_explicit_override_then_sibling_binary() {
        let explicit = OsString::from("custom-whisper");
        let sibling = PathBuf::from("installed/whisper-cli");
        let configured = OsString::from("whisper-cli");
        assert_eq!(
            WhisperCliEngine::whisper_program(
                Some(explicit.clone()),
                Some(sibling.clone()),
                configured.clone(),
            ),
            explicit
        );
        assert_eq!(
            WhisperCliEngine::whisper_program(None, Some(sibling.clone()), configured.clone()),
            sibling.into_os_string()
        );
        assert_eq!(WhisperCliEngine::whisper_program(None, None, configured.clone()), configured);
    }

    #[test]
    fn installed_whisper_prefers_sibling_then_user_local_binary()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let sibling = directory.path().join("sibling").join("whisper-cli");
        let user_bin = directory.path().join("user-bin").join("whisper-cli");
        fs::create_dir_all(sibling.parent().ok_or("sibling parent absent")?)?;
        fs::create_dir_all(user_bin.parent().ok_or("user-bin parent absent")?)?;
        fs::write(&user_bin, "user binary")?;

        assert_eq!(
            WhisperCliEngine::select_installed_whisper(&sibling, Some(&user_bin)),
            Some(user_bin.clone())
        );
        fs::write(&sibling, "sibling binary")?;
        assert_eq!(
            WhisperCliEngine::select_installed_whisper(&sibling, Some(&user_bin)),
            Some(sibling)
        );
        Ok(())
    }

    fn write_executable(path: &Path, contents: &str) -> Result<(), Box<dyn std::error::Error>> {
        // Publish the script only after its contents and executable bit are ready.
        // This avoids a transient ETXTBSY when tests launch freshly-written scripts
        // on filesystems that expose the destination while it is still being created.
        let staging_path = path.with_extension("tmp");
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&staging_path)?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        let mut permissions = file.metadata()?.permissions();
        permissions.set_mode(0o755);
        file.set_permissions(permissions)?;
        drop(file);
        fs::rename(staging_path, path)?;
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
    fn repairs_isolated_unicode_surrogates_in_whisper_text()
    -> Result<(), Box<dyn std::error::Error>> {
        let malformed = r#"{"result":{"language":"fr"},"transcription":[{"offsets":{"from":0,"to":1000},"text":"Début \uD800 fin \uDC00"}]}"#.as_bytes();
        let (output, repaired) = super::parse_whisper_json_with_diagnostics(malformed)?;
        assert!(repaired);
        assert_eq!(output.segments[0].text, "Début � fin �");
        Ok(())
    }

    #[test]
    fn preserves_valid_unicode_surrogate_pairs() -> Result<(), Box<dyn std::error::Error>> {
        let valid = r#"{"result":{"language":"fr"},"transcription":[{"offsets":{"from":0,"to":1000},"text":"visage \uD83D\uDE00"}]}"#.as_bytes();
        let (output, repaired) = super::parse_whisper_json_with_diagnostics(valid)?;
        assert!(!repaired);
        assert_eq!(output.segments[0].text, "visage 😀");
        Ok(())
    }

    #[test]
    fn replaces_invalid_utf8_inside_whisper_text() -> Result<(), Box<dyn std::error::Error>> {
        let mut malformed = br#"{"result":{"language":"fr"},"transcription":[{"offsets":{"from":0,"to":1000},"text":"mot "# .to_vec();
        malformed.push(0xFF);
        malformed.extend_from_slice(br#" fin"}]}"#);
        let (output, repaired) = super::parse_whisper_json_with_diagnostics(&malformed)?;
        assert!(repaired);
        assert_eq!(output.segments[0].text, "mot � fin");
        Ok(())
    }

    #[test]
    fn version_probe_emits_a_heartbeat_when_the_external_command_is_slow()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let executable = dir.path().join("slow-whisper-version");
        write_executable(
            &executable,
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then sleep 1.2; echo 'whisper-cli test 1.0'; exit 0; fi\nexit 1\n",
        )?;
        let engine =
            WhisperCliEngine::with_program(executable.into_os_string(), Duration::from_secs(4));
        let mut events = Vec::new();
        let version = {
            let mut callback = |event| events.push(event);
            engine.version_with_progress(&mut callback)?
        };
        assert_eq!(version, "whisper-cli test 1.0");
        assert!(
            events
                .iter()
                .any(|event| event.percent.is_none() && event.message.contains("toujours actif"))
        );
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn version_probe_retries_transient_etxtbsy() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let executable = dir.path().join("temporarily-busy-whisper");
        write_executable(&executable, "#!/bin/sh\necho 'whisper-cli retry 1.0'\n")?;

        // Linux interdit l'exécution tant qu'un descripteur d'écriture est ouvert.
        // Le second thread le ferme pendant que le lanceur effectue ses retries.
        let writer = fs::OpenOptions::new().write(true).open(&executable)?;
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(75));
            drop(writer);
        });
        let engine =
            WhisperCliEngine::with_program(executable.into_os_string(), Duration::from_secs(2));
        let version = engine.version();
        assert!(releaser.join().is_ok(), "le thread de libération du fichier doit se terminer");

        assert_eq!(version?, "whisper-cli retry 1.0");
        Ok(())
    }

    #[test]
    fn preserves_partial_json_when_whisper_process_fails() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("audio.wav");
        let model = dir.path().join("model.bin");
        let output_json = dir.path().join("transcript.json");
        let executable = dir.path().join("fake-whisper-failure");
        fs::write(&input, b"RIFF test WAV")?;
        fs::write(&model, b"model fixture")?;
        write_executable(
            &executable,
            r#"#!/bin/sh
out=
while [ "$#" -gt 0 ]; do
  case "$1" in
    --output-file) out="$2"; shift 2 ;;
    *) shift ;;
  esac
done
printf '%s' '{"transcription":[{"offsets":{"from":0,"to":1000},"text":"Bonjour"},{' > "${out}.json"
exit 17
"#,
        )?;
        let engine =
            WhisperCliEngine::with_program(executable.into_os_string(), Duration::from_secs(3));

        let result =
            engine.transcribe(&input, &model, &output_json, TranscriptionOptions::default());

        assert!(result.is_err());
        assert!(output_json.is_file());
        let preserved = fs::read_to_string(output_json)?;
        assert!(preserved.contains("Bonjour"));
        assert!(preserved.ends_with("{"));
        Ok(())
    }

    #[test]
    fn parses_native_whisper_progress_without_accepting_invalid_values() {
        assert_eq!(
            parse_whisper_progress("whisper_print_progress_callback: progress =  45%"),
            Some(45),
        );
        assert_eq!(parse_whisper_progress("progress = 100%"), Some(100));
        assert_eq!(parse_whisper_progress("progress = 101%"), None);
        assert_eq!(parse_whisper_progress("unrelated diagnostic"), None);
    }

    #[test]
    fn reports_native_whisper_progress_and_process_heartbeats()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("audio.wav");
        let model = dir.path().join("model.bin");
        let output_json = dir.path().join("transcript.json");
        let executable = dir.path().join("fake-whisper-progress");
        fs::write(&input, b"RIFF test WAV")?;
        fs::write(&model, b"model fixture")?;
        write_executable(
            &executable,
            &format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'whisper-cli test 1.0'; exit 0; fi\nout=\nprint_progress=0\nno_prints=0\nwhile [ \"$#\" -gt 0 ]; do\n  case \"$1\" in\n    --output-file) out=\"$2\"; shift 2 ;;\n    --print-progress) print_progress=1; shift ;;\n    --no-prints) no_prints=1; shift ;;\n    *) shift ;;\n  esac\ndone\n[ \"$print_progress\" -eq 1 ] || exit 8\n[ \"$no_prints\" -eq 1 ] || exit 9\nprintf 'whisper_print_progress_callback: progress =  25%%\n' >&2\nsleep 2.5\nprintf 'whisper_print_progress_callback: progress =  75%%\n' >&2\ncat > \"${{out}}.json\" <<'JSON'\n{WHISPER_JSON}\nJSON\n"
            ),
        )?;
        let engine =
            WhisperCliEngine::with_program(executable.into_os_string(), Duration::from_secs(8));
        let mut events: Vec<ExecutionProgress> = Vec::new();
        let output = {
            let mut callback = |event| events.push(event);
            engine.transcribe_with_progress(
                &input,
                &model,
                &output_json,
                TranscriptionOptions::default(),
                &mut callback,
            )?
        };
        assert_eq!(output.segments.len(), 2);
        assert!(events.iter().any(|event| event.percent == Some(25)));
        assert!(events.iter().any(|event| event.percent == Some(75)));
        assert!(
            events
                .iter()
                .any(|event| event.percent.is_none() && event.message.contains("toujours actif"))
        );
        Ok(())
    }

    #[test]
    fn quarantines_invalid_segments_and_keeps_valid_neighbors()
    -> Result<(), Box<dyn std::error::Error>> {
        let output = parse_whisper_json(
            r#"{"result":{"language":"fr"},"transcription":[{"offsets":{"from":0,"to":1000},"text":"début"},{"offsets":{"from":2000,"to":2000},"text":"segment sans durée"},{"offsets":{"from":3000,"to":4000},"text":"fin"}]}"#.as_bytes(),
        )?;
        assert_eq!(output.segments.len(), 2);
        assert_eq!(output.segments[0].text, "début");
        assert_eq!(output.segments[1].text, "fin");
        assert_eq!(output.diagnostics.len(), 1);
        assert_eq!(output.diagnostics[0].code, "invalid_segment_duration");
        assert_eq!(output.diagnostics[0].text.as_deref(), Some("segment sans durée"));
        Ok(())
    }

    #[test]
    fn diagnoses_empty_and_non_text_segments_without_discarding_neighbors()
    -> Result<(), Box<dyn std::error::Error>> {
        let input = r#"{
            "transcription": [
                {"offsets":{"from":0,"to":1000},"text":"début"},
                {"offsets":{"from":1000,"to":1500},"text":"  "},
                {"offsets":{"from":1500,"to":2000},"text":42},
                {"offsets":{"from":2000,"to":3000},"text":"fin"}
            ]
        }"#;
        let output = parse_whisper_json(input.as_bytes())?;

        assert_eq!(output.segments.len(), 2);
        assert_eq!(output.segments[0].text, "début");
        assert_eq!(output.segments[1].text, "fin");
        assert!(output.diagnostics.iter().any(|item| item.code == "empty_segment_text"));
        assert!(output.diagnostics.iter().any(|item| item.code == "invalid_segment_text_type"));
        Ok(())
    }

    #[test]
    fn invalid_detected_language_does_not_discard_valid_segments()
    -> Result<(), Box<dyn std::error::Error>> {
        let input = r#"{
            "result":{"language":"français"},
            "transcription":[{"offsets":{"from":0,"to":1000},"text":"Bonjour"}]
        }"#;
        let output = parse_whisper_json(input.as_bytes())?;

        assert_eq!(output.detected_language, None);
        assert_eq!(output.segments.len(), 1);
        assert!(output.diagnostics.iter().any(|item| item.code == "invalid_detected_language"));
        Ok(())
    }

    #[test]
    fn quarantines_control_characters_without_losing_neighboring_segments()
    -> Result<(), Box<dyn std::error::Error>> {
        let input = r#"{
            "transcription": [
                {"offsets":{"from":0,"to":1000},"text":"début"},
                {"offsets":{"from":1000,"to":2000},"text":"texte\u0007corrompu"},
                {"offsets":{"from":2000,"to":3000},"text":"fin"}
            ]
        }"#;
        let output = parse_whisper_json(input.as_bytes())?;

        assert_eq!(output.segments.len(), 2);
        assert_eq!(output.segments[0].text, "début");
        assert_eq!(output.segments[1].text, "fin");
        let diagnostic = output
            .diagnostics
            .iter()
            .find(|item| item.code == "invalid_segment_text")
            .ok_or("diagnostic du segment malformé absent")?;
        assert_eq!(diagnostic.source_segment_index, 2);
        assert_eq!(diagnostic.text.as_deref(), Some("texte\u{0007}corrompu"));
        Ok(())
    }

    #[test]
    fn repeated_sequence_detection_does_not_bridge_a_quarantined_segment()
    -> Result<(), Box<dyn std::error::Error>> {
        let before = (0..3)
            .map(|index| {
                format!(
                    r#"{{"offsets":{{"from":{},"to":{}}},"text":"Phrase répétée"}}"#,
                    index * 1_000,
                    index * 1_000 + 800,
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let invalid = r#"{"offsets":{"from":3000,"to":3000},"text":"segment à isoler"}"#;
        let after = (0..3)
            .map(|index| {
                format!(
                    r#"{{"offsets":{{"from":{},"to":{}}},"text":"Phrase répétée"}}"#,
                    4_000 + index * 1_000,
                    4_800 + index * 1_000,
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let input = format!(r#"{{"transcription":[{before},{invalid},{after}]}}"#);
        let output = parse_whisper_json(input.as_bytes())?;

        assert_eq!(output.segments.len(), 6);
        assert!(output.diagnostics.iter().any(|item| item.code == "invalid_segment_duration"));
        assert!(!output.diagnostics.iter().any(|item| item.code == "repeated_segment_sequence"));
        Ok(())
    }

    #[test]
    fn bounds_segment_parsing_and_reports_the_unprocessed_tail()
    -> Result<(), Box<dyn std::error::Error>> {
        let segments = (0..250_001_usize)
            .map(|index| {
                format!(
                    r#"{{"offsets":{{"from":{},"to":{}}},"text":"segment {index}"}}"#,
                    index * 2,
                    index * 2 + 1,
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let input = format!(r#"{{"transcription":[{segments}]}}"#);
        let output = parse_whisper_json(input.as_bytes())?;

        assert_eq!(output.segments.len(), 250_000);
        let diagnostic = output
            .diagnostics
            .iter()
            .find(|item| item.code == "segment_limit_exceeded")
            .ok_or("diagnostic de dépassement absent")?;
        assert_eq!(diagnostic.source_segment_index, 250_001);
        assert_eq!(diagnostic.source_segment_end_index, Some(250_001));
        Ok(())
    }

    #[test]
    fn repeated_sequence_diagnostic_keeps_original_whisper_segment_indices()
    -> Result<(), Box<dyn std::error::Error>> {
        let invalid = r#"{"offsets":{"from":500,"to":500},"text":"segment à isoler"}"#;
        let repeated = (0..5)
            .map(|index| {
                format!(
                    r#"{{"offsets":{{"from":{} ,"to":{}}},"text":"Phrase répétée"}}"#,
                    1_000 + index * 1_000,
                    1_800 + index * 1_000
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let json = format!(r#"{{"transcription":[{invalid},{repeated}]}}"#);
        let output = parse_whisper_json(json.as_bytes())?;
        let diagnostic = output
            .diagnostics
            .iter()
            .find(|item| item.code == "repeated_segment_sequence")
            .ok_or("diagnostic de répétition absent")?;
        assert_eq!(diagnostic.source_segment_index, 2);
        assert_eq!(diagnostic.source_segment_end_index, Some(6));
        Ok(())
    }

    #[test]
    fn warns_about_repeated_segments_without_deleting_them()
    -> Result<(), Box<dyn std::error::Error>> {
        let repeated = (0..6)
            .map(|index| {
                format!(
                    r#"{{"offsets":{{"from":{},"to":{}}},"text":"Même phrase"}}"#,
                    index * 1_000,
                    index * 1_000 + 900
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let json = format!(r#"{{"transcription":[{repeated}]}}"#);
        let output = parse_whisper_json(json.as_bytes())?;
        assert_eq!(output.segments.len(), 6);
        assert!(output.diagnostics.iter().any(|item| item.code == "repeated_segment_sequence"));
        Ok(())
    }

    #[test]
    fn invokes_whisper_without_a_shell_and_persists_raw_json()
    -> Result<(), Box<dyn std::error::Error>> {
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
        let engine =
            WhisperCliEngine::with_program(executable.into_os_string(), Duration::from_secs(10));
        assert_eq!(engine.version()?, "whisper-cli test 1.0");
        let output_json = dir.path().join("run with spaces/transcript.json");
        fs::create_dir_all(output_json.parent().ok_or("parent absent")?)?;
        let output = engine.transcribe(
            &input,
            &model,
            &output_json,
            TranscriptionOptions {
                language: "auto".to_owned(),
                language_override: None,
                replace_initial_prompt: false,
                replace_lexicon: false,
                threads: 2,
                initial_prompt: Some("Sécurité réseaux".to_owned()),
                lexicon_terms: vec!["QoS".to_owned(), "VoIP".to_owned()],
            },
        )?;
        assert_eq!(output.segments.len(), 2);
        assert!(output_json.is_file());
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&fs::read(output_json)?)?["result"]["language"],
            "fr"
        );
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
        let engine =
            WhisperCliEngine::with_program(executable.into_os_string(), Duration::from_secs(1));
        assert!(
            engine
                .transcribe(
                    &input_link,
                    &model,
                    &dir.path().join("result.json"),
                    TranscriptionOptions::default(),
                )
                .is_err()
        );
        let output = dir.path().join("exists.json");
        fs::write(&output, b"existing")?;
        assert!(
            engine
                .transcribe(&real_input, &model, &output, TranscriptionOptions::default(),)
                .is_err()
        );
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
        let failing_engine =
            WhisperCliEngine::with_program(failing.into_os_string(), Duration::from_secs(1));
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
        let slow_engine =
            WhisperCliEngine::with_program(slow.into_os_string(), Duration::from_millis(80));
        assert!(
            slow_engine
                .transcribe(
                    &input,
                    &model,
                    &dir.path().join("timeout.json"),
                    TranscriptionOptions::default(),
                )
                .is_err()
        );
        Ok(())
    }
}
