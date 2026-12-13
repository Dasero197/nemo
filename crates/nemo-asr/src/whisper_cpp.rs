//! Adaptateur du moteur `whisper-cli` (whisper.cpp) : options, lancement et lecture du JSON.

use std::{
    ffi::OsString,
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use nemo_core::{
    CoreResult, ExecutionProgress, ProgressCallback, TranscriptionEngine, TranscriptionOptions,
    TranscriptionOutput,
};
use serde_json::Value;

use crate::{
    paths::{validate_output_path, validate_regular_file},
    process::{CommandOutput, external_error, run_command, run_command_with_progress},
    resources,
    whisper_json::parse_whisper_json_with_diagnostics,
};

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
    /// Utilise `whisper-cli` résolu par le gestionnaire de ressources
    /// (`NEMO_WHISPER_CLI_BIN`, version gérée, binaire voisin, `~/.local/bin`,
    /// `PATH`), sinon le programme configuré.
    #[must_use]
    pub fn new() -> Self {
        Self {
            program: resources::locate_program(nemo_deps::ResourceId::WhisperCli).map_or_else(
                || OsString::from(nemo_config::defaults().transcription.program.as_str()),
                PathBuf::into_os_string,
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

#[cfg(all(test, unix))]
mod tests;
