//! Adaptateur du moteur `whisper-cli` (whisper.cpp) : options, lancement et lecture du JSON.

use nemo_fs::ReadablePath;
use std::{
    ffi::OsString,
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use nemo_core::{
    AsrEngineId, AuxiliaryFile, CoreResult, EngineInvocation, ExecutionProgress, ProgressCallback,
    PromptDelivery, TranscriptionEngine, TranscriptionOptions, TranscriptionOutput,
};
use serde_json::Value;

use crate::{
    paths::{validate_output_path, validate_regular_file},
    process::{CommandOutput, external_error, run_command, run_command_with_progress},
    resources,
    whisper_json::parse_whisper_json,
};

const MAX_JSON_BYTES: u64 = 64 * 1024 * 1024;

/// Adaptateur de l'exécutable `whisper-cli` livré par whisper.cpp.
#[derive(Debug, Clone)]
pub struct WhisperCliEngine {
    program: OsString,
    timeout: Duration,
    /// Racine des modèles ASR, où se trouve le modèle VAD exigé par `--vad`.
    models_root: Option<PathBuf>,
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
            models_root: None,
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
        Self { program: program.into(), timeout, models_root: None }
    }

    /// Racine des modèles ASR où chercher le modèle VAD quand le set active `--vad`.
    #[must_use]
    pub fn with_models_root(mut self, models_root: impl Into<PathBuf>) -> Self {
        self.models_root = Some(models_root.into());
        self
    }

    /// Chemin vérifié du modèle VAD ; sans racine configurée, celle du magasin.
    fn vad_model_path(&self) -> CoreResult<PathBuf> {
        let root = match &self.models_root {
            Some(root) => root.clone(),
            None => resources::models_root()?,
        };
        crate::auxiliary::verify_auxiliary(&root, &crate::model_catalog::SILERO_VAD)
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
        let vad_model = || self.vad_model_path();
        let paths = WhisperCliPaths {
            audio: input_audio,
            model: model_path,
            output_prefix: &output_prefix,
            vad_model: &vad_model,
        };
        let line = whisper_cli_arguments(&paths, &options, &engine_options, progress.is_some())?;
        let mut command = Command::new(&self.program);
        command.args(&line.arguments);

        if let Some(callback) = progress.as_mut() {
            callback(ExecutionProgress::activity("Démarrage de Whisper et chargement du modèle"));
        }
        // Le résultat peut être partiel mais récupérable par nemo-app.
        // L'adaptateur ne décide jamais de sa suppression.
        let run =
            run_command_with_progress(command, self.timeout, "transcribe", progress.as_deref_mut());
        // whisper-cli crée son JSON selon l'umask, y compris partiel : il devient privé.
        nemo_fs::restrict_existing_file(output_json).map_err(|error| {
            external_error("read_output", format!("droits de {} : {error}", output_json.readable()))
        })?;
        run?;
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
                        output_json.readable()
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
                format!("ouverture de {} : {error}", output_json.readable()),
            )
        })?;
        let mut bytes = Vec::with_capacity(metadata.len().min(MAX_JSON_BYTES) as usize);
        if let Err(error) = file.take(MAX_JSON_BYTES + 1).read_to_end(&mut bytes) {
            return Err(external_error(
                "read_output",
                format!("lecture de {} : {error}", output_json.readable()),
            ));
        }
        if bytes.len() as u64 > MAX_JSON_BYTES {
            return Err(external_error(
                "parse_output",
                format!("la sortie JSON dépasse la limite de {MAX_JSON_BYTES} octets"),
            ));
        }
        // Conserver la sortie brute en cas d'échec : elle permet d'inspecter une
        // sortie upstream malformée et de corriger le parseur sans relancer une
        // transcription longue. Le nettoyage des défauts de décodage revient à
        // `nemo-app`, qui relit ce JSON brut.
        let parsed = parse_whisper_json(&bytes)?;
        if let Some(callback) = progress.as_mut() {
            if parsed.repaired_unicode {
                callback(ExecutionProgress::warning(
                    "La sortie Whisper contenait un substitut Unicode isolé ou une séquence UTF-8 invalide ; le caractère concerné a été remplacé par U+FFFD. Le JSON brut original est conservé.",
                ));
            }
            if !parsed.output.diagnostics.is_empty() {
                callback(ExecutionProgress::warning(format!(
                    "Whisper a produit {} anomalie(s) récupérable(s) : les segments exploitables sont conservés et les autres restent disponibles pour révision.",
                    parsed.output.diagnostics.len(),
                )));
            }
            callback(ExecutionProgress::activity("Transcription Whisper validée"));
        }
        Ok(parsed.output)
    }
}

impl TranscriptionEngine for WhisperCliEngine {
    /// whisper.cpp lit Silero VAD dans un fichier à part : son absence arrête la
    /// commande avant la normalisation, pas au milieu de la transcription.
    fn preflight_engine_options(
        &self,
        engine_options: &Value,
        progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<Vec<AuxiliaryFile>> {
        let vad = engine_options.get("vad_filter").and_then(Value::as_bool).unwrap_or(false);
        if !vad {
            return Ok(Vec::new());
        }
        progress(ExecutionProgress::activity("Vérification du modèle VAD de whisper.cpp"));
        let vad = crate::model_catalog::SILERO_VAD;
        Ok(vec![AuxiliaryFile {
            id: vad.id.to_owned(),
            revision: vad.revision.to_owned(),
            sha256: vad.sha256.to_owned(),
            size_bytes: vad.size_bytes,
            path: self.vad_model_path()?,
        }])
    }

    /// La ligne de commande exacte du run, avec des repères à la place des
    /// chemins, et le sort du prompt.
    fn invocation(
        &self,
        options: &TranscriptionOptions,
        engine_options: &Value,
    ) -> CoreResult<EngineInvocation> {
        let vad_model = || Ok(PathBuf::from("<modèle-vad>"));
        let paths = WhisperCliPaths {
            audio: Path::new("<audio>"),
            model: Path::new("<modèle>"),
            output_prefix: Path::new("<sortie>"),
            vad_model: &vad_model,
        };
        let line = whisper_cli_arguments(&paths, options, engine_options, true)?;
        Ok(EngineInvocation {
            prompt_delivery: line.prompt_delivery,
            arguments: Some(
                line.arguments
                    .iter()
                    .map(|argument| argument.to_string_lossy().into_owned())
                    .collect(),
            ),
        })
    }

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

/// Chemins d'une invocation de `whisper-cli`. Le modèle VAD n'est résolu que
/// si le profil technique active le VAD.
pub(crate) struct WhisperCliPaths<'a> {
    pub(crate) audio: &'a Path,
    pub(crate) model: &'a Path,
    pub(crate) output_prefix: &'a Path,
    pub(crate) vad_model: &'a dyn Fn() -> CoreResult<PathBuf>,
}

/// Ligne de commande `whisper-cli` et sort du prompt du cours.
pub(crate) struct WhisperCliLine {
    pub(crate) arguments: Vec<OsString>,
    pub(crate) prompt_delivery: PromptDelivery,
}

/// Seul constructeur de la ligne de commande `whisper-cli` : la transcription
/// exécute exactement cette liste, le run la consigne (chemins remplacés par
/// des repères), et le test des options épinglées la contrôle en entier.
/// `--prompt` n'est passé que si le modèle le reçoit vraiment.
pub(crate) fn whisper_cli_arguments(
    paths: &WhisperCliPaths<'_>,
    options: &TranscriptionOptions,
    engine_options: &Value,
    print_progress: bool,
) -> CoreResult<WhisperCliLine> {
    let mut arguments = vec![OsString::from("--no-gpu"), OsString::from("--no-prints")];
    if print_progress {
        arguments.push("--print-progress".into());
    }
    arguments.push("--output-json".into());
    push_pair(&mut arguments, "--output-file", paths.output_prefix);
    push_pair(&mut arguments, "--threads", options.threads.to_string());
    push_pair(&mut arguments, "--language", options.language.as_str());
    let prompt = options.effective_prompt();
    let prompt_delivery =
        crate::prompt_delivery(AsrEngineId::WhisperCpp, engine_options, prompt.as_deref());
    if let Some(prompt) = prompt_delivery.submitted(prompt.as_deref()) {
        push_pair(&mut arguments, "--prompt", prompt);
    }
    if append_whisper_cpp_options(&mut arguments, engine_options)? {
        push_pair(&mut arguments, "--vad-model", (paths.vad_model)()?);
    }
    push_pair(&mut arguments, "--model", paths.model);
    push_pair(&mut arguments, "--file", paths.audio);
    Ok(WhisperCliLine { arguments, prompt_delivery })
}

/// Ajoute une option et sa valeur.
fn push_pair(arguments: &mut Vec<OsString>, flag: &str, value: impl Into<OsString>) {
    arguments.push(flag.into());
    arguments.push(value.into());
}

/// Traduit les options du profil technique en arguments `whisper-cli`. Retourne
/// vrai si le VAD est demandé : l'appelant ajoute alors `--vad-model`.
fn append_whisper_cpp_options(arguments: &mut Vec<OsString>, options: &Value) -> CoreResult<bool> {
    if options.is_null() {
        return Ok(false);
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
        "best_of",
        "entropy_threshold",
        "log_prob_threshold",
        "suppress_non_speech_tokens",
        "vad_filter",
        "vad_parameters",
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
    push_pair(arguments, "--beam-size", beam_size.to_string());

    let condition_on_previous_text =
        object.get("condition_on_previous_text").and_then(Value::as_bool).ok_or_else(|| {
            external_error("validate_options", "condition_on_previous_text absent ou invalide")
        })?;
    if !condition_on_previous_text {
        // `whisper-cli` n'a pas d'option `--no-context` : sans contexte textuel
        // conservé, le texte précédent ne conditionne plus la fenêtre suivante.
        // Le prompt initial passe par ce même contexte et cesse donc aussi de
        // s'appliquer (comportement de whisper-cli 1.9.6, documenté).
        push_pair(arguments, "--max-context", "0");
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
        push_pair(arguments, flag, number.to_string());
    }

    // Options facultatives : absentes, `whisper-cli` garde sa valeur par défaut.
    if let Some(value) = object.get("best_of") {
        let best_of = value
            .as_u64()
            .filter(|value| (1..=10).contains(value))
            .ok_or_else(|| external_error("validate_options", "best_of whisper.cpp invalide"))?;
        push_pair(arguments, "--best-of", best_of.to_string());
    }
    for (key, flag, bounds) in [
        ("entropy_threshold", "--entropy-thold", 0.0..=10.0),
        ("log_prob_threshold", "--logprob-thold", -20.0..=0.0),
    ] {
        if let Some(value) = object.get(key) {
            let number = value
                .as_f64()
                .filter(|value| value.is_finite() && bounds.contains(value))
                .ok_or_else(|| external_error("validate_options", format!("{key} invalide")))?;
            push_pair(arguments, flag, number.to_string());
        }
    }
    if optional_flag(object, "suppress_non_speech_tokens")? {
        arguments.push("--suppress-nst".into());
    }
    let vad = optional_flag(object, "vad_filter")?;
    if vad {
        arguments.push("--vad".into());
        if let Some(parameters) = object.get("vad_parameters") {
            append_vad_parameters(arguments, parameters)?;
        }
    } else if object.contains_key("vad_parameters") {
        return Err(external_error(
            "validate_options",
            "vad_parameters whisper.cpp exige vad_filter",
        ));
    }
    Ok(vad)
}

fn optional_flag(object: &serde_json::Map<String, Value>, key: &str) -> CoreResult<bool> {
    match object.get(key) {
        None => Ok(false),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| external_error("validate_options", format!("{key} invalide"))),
    }
}

/// Réglages Silero VAD de `whisper-cli`, mêmes noms que ceux de faster-whisper.
fn append_vad_parameters(arguments: &mut Vec<OsString>, parameters: &Value) -> CoreResult<()> {
    let object = parameters.as_object().ok_or_else(|| {
        external_error("validate_options", "vad_parameters whisper.cpp doit être un objet")
    })?;
    let threshold = object
        .get("threshold")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
        .ok_or_else(|| external_error("validate_options", "vad_parameters.threshold invalide"))?;
    push_pair(arguments, "--vad-threshold", threshold.to_string());
    for (key, flag) in [
        ("min_speech_duration_ms", "--vad-min-speech-duration-ms"),
        ("min_silence_duration_ms", "--vad-min-silence-duration-ms"),
        ("speech_pad_ms", "--vad-speech-pad-ms"),
    ] {
        let value =
            object.get(key).and_then(Value::as_u64).filter(|value| *value <= 60_000).ok_or_else(
                || external_error("validate_options", format!("vad_parameters.{key} invalide")),
            )?;
        push_pair(arguments, flag, value.to_string());
    }
    if let Some(value) = object.get("max_speech_duration_s") {
        let seconds = value
            .as_f64()
            .filter(|value| value.is_finite() && (1.0..=3600.0).contains(value))
            .ok_or_else(|| {
                external_error("validate_options", "vad_parameters.max_speech_duration_s invalide")
            })?;
        push_pair(arguments, "--vad-max-speech-duration-s", seconds.to_string());
    }
    if let Some(unknown) = object.keys().find(|key| {
        ![
            "threshold",
            "min_speech_duration_ms",
            "min_silence_duration_ms",
            "speech_pad_ms",
            "max_speech_duration_s",
        ]
        .contains(&key.as_str())
    }) {
        return Err(external_error(
            "validate_options",
            format!("réglage VAD whisper.cpp inconnu : {unknown}"),
        ));
    }
    Ok(())
}

fn parse_version_output(output: &CommandOutput) -> CoreResult<String> {
    let version_bytes = if output.stdout.total_bytes() == 0 {
        output.stderr.bytes()
    } else {
        output.stdout.bytes()
    };
    let version = String::from_utf8_lossy(&version_bytes)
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

#[cfg(all(test, unix))]
mod tests;
