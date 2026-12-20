//! Implémentation FFmpeg/FFprobe du port AudioEngine.

use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::mpsc::{self, SyncSender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use nemo_core::{
    AudioEngine, AudioEnhancementPreset, AudioInspection, AudioNormalizationOptions,
    AudioNormalizationResult, AudioStreamInfo, AudioToolchainVersion, CoreError, CoreResult,
    DeepFilterSettings, ExecutionProgress, ProgressCallback, RnnoiseSettings, VoiceEnhancement,
    VoiceEnhancementTool,
};

use crate::voice_enhancement::{
    DEEP_FILTER_SAMPLE_RATE_HZ, deep_filter_arguments, rnnoise_model_version, user_resources_root,
    verify_deep_filter, verify_rnnoise_model,
};
use nemo_shutdown::process::{CapturePolicy, HeadTailCapture, failure_message, spawn_capture};
use serde_json::Value;
use uuid::Uuid;

/// Sortie que Nemo analyse (JSON de ffprobe, liste des filtres) : au-delà,
/// le résultat est refusé plutôt que lu à moitié.
const MAX_STDOUT_BYTES: usize = 16 * 1024 * 1024;
/// Fin gardée d'une sortie bavarde que Nemo n'analyse pas (deep-filter).
const DISCARDED_STDOUT_TAIL_BYTES: usize = 8 * 1024;
const PARSED_STDOUT: CapturePolicy = CapturePolicy::Complete { max: MAX_STDOUT_BYTES };

/// Chaîne de filtres d'un préréglage. La conversion au format de sortie vient
/// en tête : les filtres travaillent sur le signal final (16 kHz mono par
/// défaut) et non sur l'original, souvent 48 kHz stéréo.
///
/// Les préréglages ne normalisent pas le volume : Whisper normalise lui-même
/// son spectrogramme, et une normalisation dynamique remonte le bruit et les
/// voix lointaines dans les pauses, ce qui favorise les hallucinations. Le
/// limiteur final évite seulement l'écrêtage.
///
/// RNNoise, demandé explicitement, remplace la réduction de bruit `afftdn` du
/// préréglage. Il travaille à 48 kHz : le signal y est converti avant le
/// débruitage, puis ramené à la fréquence de sortie. Le modèle est désigné par
/// son seul nom de fichier ; FFmpeg s'exécute dans le dossier des modèles, ce
/// qui évite d'échapper un chemin dans le graphe de filtres. Un signal déjà
/// débruité par DeepFilterNet ne reçoit que la fin de chaîne du préréglage.
fn enhancement_filter_chain(
    preset: AudioEnhancementPreset,
    noise_sample_duration_ms: Option<u64>,
    sample_rate_hz: u32,
    channels: u16,
    voice: VoiceStage,
) -> Option<String> {
    let conversion_to = |rate: u32| {
        if channels == 1 {
            format!("aresample={rate},aformat=sample_fmts=fltp:channel_layouts=mono")
        } else {
            format!("aresample={rate}")
        }
    };
    // La parole utile à l'ASR s'arrête sous 8 kHz ; le passe-bas reste sous la
    // fréquence de Nyquist quelle que soit la fréquence de sortie.
    let lowpass_hz = 7_600.min(sample_rate_hz.saturating_mul(19) / 40);
    let band = format!("highpass=f=100:p=2,lowpass=f={lowpass_hz}:p=2");
    const LIMITER: &str = "alimiter=limit=0.95:level=false";
    if voice == VoiceStage::AlreadyDenoised {
        return match preset {
            AudioEnhancementPreset::Minimal => None,
            AudioEnhancementPreset::Speech | AudioEnhancementPreset::LectureRoom => {
                Some(format!("{},{band},{LIMITER}", conversion_to(sample_rate_hz)))
            }
        };
    }
    if let VoiceStage::Rnnoise(settings) = voice {
        let denoise = format!(
            "{},arnndn=m={}:mix={:.2},aresample={sample_rate_hz}",
            conversion_to(48_000),
            settings.model.file_name(),
            f64::from(settings.mix_percent) / 100.0
        );
        return Some(match preset {
            AudioEnhancementPreset::Minimal => denoise,
            AudioEnhancementPreset::Speech | AudioEnhancementPreset::LectureRoom => {
                format!("{denoise},{band},{LIMITER}")
            }
        });
    }
    let noise_reduction = match preset {
        AudioEnhancementPreset::Minimal => return None,
        AudioEnhancementPreset::Speech => "afftdn=nr=10:nf=-50:tn=1",
        AudioEnhancementPreset::LectureRoom => "afftdn=nr=14:nf=-45:tn=1",
    };
    let chain = format!("{},{band},{noise_reduction},{LIMITER}", conversion_to(sample_rate_hz));
    let Some(duration_ms) = noise_sample_duration_ms else {
        return Some(chain);
    };
    let seconds = format!("{:.3}", duration_ms as f64 / 1_000.0);
    // `asendcmd` pilote l'afftdn du même flux : le préambule reste intégralement
    // dans la sortie, sert à mesurer le bruit, puis le profil sert à traiter la suite.
    Some(format!("asendcmd=0.0 afftdn sn start,asendcmd={seconds} afftdn sn stop,{chain}"))
}

/// Débruitage vocal vu par la chaîne de filtres FFmpeg.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VoiceStage {
    /// Aucun : réduction de bruit `afftdn` du préréglage.
    Absent,
    /// RNNoise, dans le graphe de filtres.
    Rnnoise(RnnoiseSettings),
    /// Signal déjà débruité hors de FFmpeg (DeepFilterNet).
    AlreadyDenoised,
}

/// Dossier de travail retiré à la fin, réussite ou échec.
struct WorkDirectory(PathBuf);

impl WorkDirectory {
    fn create(path: PathBuf) -> CoreResult<Self> {
        fs::create_dir(&path).map_err(|error| {
            external_error(
                "deep-filter",
                "prepare",
                format!("création du dossier de travail {} : {error}", path.display()),
            )
        })?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for WorkDirectory {
    fn drop(&mut self) {
        let _remove_result = fs::remove_dir_all(&self.0);
    }
}

/// Adaptateur audio local fondé sur les binaires système FFmpeg et FFprobe.
#[derive(Debug, Clone)]
pub struct FfmpegAudioEngine {
    ffmpeg_program: OsString,
    ffprobe_program: OsString,
    probe_timeout: Duration,
    normalization_timeout: Duration,
    /// Magasin de ressources des modèles de débruitage vocal ; absent, celui
    /// de l'utilisateur.
    resources_root: Option<PathBuf>,
    /// Exécutable `deep-filter` imposé ; absent, résolu par `nemo-deps`.
    deep_filter_program: Option<PathBuf>,
}

impl Default for FfmpegAudioEngine {
    fn default() -> Self {
        Self {
            ffmpeg_program: OsString::from(nemo_config::defaults().audio.ffmpeg_program.as_str()),
            ffprobe_program: OsString::from(nemo_config::defaults().audio.ffprobe_program.as_str()),
            probe_timeout: Duration::from_secs(nemo_config::defaults().audio.probe_timeout_seconds),
            normalization_timeout: Duration::from_secs(
                nemo_config::defaults().audio.normalization_timeout_seconds,
            ),
            resources_root: None,
            deep_filter_program: None,
        }
    }
}

impl FfmpegAudioEngine {
    /// Construit l'adaptateur avec les exécutables présents dans `PATH`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Permet de configurer des chemins d'exécutables et des délais, notamment pour les tests.
    #[must_use]
    pub fn with_programs(
        ffmpeg_program: impl Into<OsString>,
        ffprobe_program: impl Into<OsString>,
        probe_timeout: Duration,
        normalization_timeout: Duration,
    ) -> Self {
        Self {
            ffmpeg_program: ffmpeg_program.into(),
            ffprobe_program: ffprobe_program.into(),
            probe_timeout,
            normalization_timeout,
            resources_root: None,
            deep_filter_program: None,
        }
    }

    /// Lit les modèles de débruitage vocal dans ce magasin de ressources.
    #[must_use]
    pub fn with_resources_root(mut self, resources_root: impl Into<PathBuf>) -> Self {
        self.resources_root = Some(resources_root.into());
        self
    }

    /// Utilise cet exécutable `deep-filter` au lieu de la résolution de `nemo-deps`.
    #[must_use]
    pub fn with_deep_filter_program(mut self, program: impl Into<PathBuf>) -> Self {
        self.deep_filter_program = Some(program.into());
        self
    }

    fn resources_root(&self) -> CoreResult<PathBuf> {
        match &self.resources_root {
            Some(root) => Ok(root.clone()),
            None => user_resources_root(),
        }
    }

    /// Vrai si FFmpeg fournit ce filtre (`ffmpeg -filters`).
    fn has_filter(&self, name: &str) -> CoreResult<bool> {
        let mut command = Command::new(&self.ffmpeg_program);
        command.arg("-hide_banner").arg("-filters");
        let output = run_command(command, self.probe_timeout, "ffmpeg", "list_filters")?;
        Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|line| line.split_whitespace().nth(1) == Some(name)))
    }

    fn inspect_with_probe(&self, input: &Path) -> CoreResult<AudioInspection> {
        self.inspect_with_probe_progress(input, None)
    }

    fn inspect_with_probe_progress(
        &self,
        input: &Path,
        mut progress: Option<&mut ProgressCallback<'_>>,
    ) -> CoreResult<AudioInspection> {
        validate_regular_file(input, "inspect")?;

        let mut command = Command::new(&self.ffprobe_program);
        command
            .arg("-v")
            .arg("error")
            .arg("-protocol_whitelist")
            .arg("file,pipe")
            .arg("-select_streams")
            .arg("a")
            .arg("-show_entries")
            .arg("format=format_name,duration:stream=index,codec_name,sample_rate,channels,channel_layout,sample_fmt,bit_rate,duration")
            .arg("-show_format")
            .arg("-show_streams")
            .arg("-of")
            .arg("json")
            .arg("-i")
            .arg(input);

        let output = match progress.as_mut() {
            Some(callback) => run_command_with_activity(
                command,
                self.probe_timeout,
                "ffprobe",
                "inspect",
                PARSED_STDOUT,
                callback,
            )?,
            None => run_command(command, self.probe_timeout, "ffprobe", "inspect")?,
        };
        parse_probe_output(&output.stdout, input)
    }

    fn normalize_to_temp(
        &self,
        input: &Path,
        temporary_output: &Path,
        options: AudioNormalizationOptions,
        input_duration_ms: u64,
        progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<()> {
        if let Some(settings) = options.voice_enhancement.and_then(VoiceEnhancement::deep_filter) {
            return self.normalize_with_deep_filter(
                input,
                temporary_output,
                options,
                settings,
                input_duration_ms,
                progress,
            );
        }
        let rnnoise = options.voice_enhancement.and_then(VoiceEnhancement::rnnoise);
        let mut command = Command::new(&self.ffmpeg_program);
        let (input, temporary_output) = match rnnoise {
            Some(settings) => {
                // FFmpeg lit le modèle par son nom dans son dossier courant :
                // les chemins de l'audio deviennent absolus.
                let model = verify_rnnoise_model(&self.resources_root()?, settings.model)?;
                let directory = model.parent().ok_or_else(|| {
                    external_error("ffmpeg", "rnnoise", "dossier du modèle RNNoise introuvable")
                })?;
                command.current_dir(directory);
                let absolute = |path: &Path| {
                    std::path::absolute(path).map_err(|error| {
                        external_error(
                            "ffmpeg",
                            "rnnoise",
                            format!("chemin absolu de {} : {error}", path.display()),
                        )
                    })
                };
                (absolute(input)?, absolute(temporary_output)?)
            }
            None => (input.to_path_buf(), temporary_output.to_path_buf()),
        };
        let voice = rnnoise.map_or(VoiceStage::Absent, VoiceStage::Rnnoise);
        let filter_chain = enhancement_filter_chain(
            options.enhancement,
            options.noise_sample_duration_ms,
            options.sample_rate_hz,
            options.channels,
            voice,
        );
        conversion_arguments(
            &mut command,
            &input,
            &temporary_output,
            options.channels,
            options.sample_rate_hz,
            filter_chain.as_deref(),
        );

        progress(ExecutionProgress::activity(if rnnoise.is_some() {
            "Démarrage de la normalisation FFmpeg avec débruitage RNNoise"
        } else {
            "Démarrage de la normalisation FFmpeg"
        }));
        let _output = run_command_with_progress(
            command,
            self.normalization_timeout,
            "ffmpeg",
            "normalize",
            input_duration_ms,
            progress,
        )?;
        Ok(())
    }

    /// DeepFilterNet3 hors de FFmpeg : conversion en 48 kHz, débruitage par
    /// `deep-filter`, puis fin de chaîne du préréglage et format de sortie.
    /// Les fichiers intermédiaires restent à côté de la sortie temporaire (un
    /// cours entier en 48 kHz pèse plusieurs centaines de Mo) et sont retirés
    /// à la fin, réussite ou échec.
    fn normalize_with_deep_filter(
        &self,
        input: &Path,
        temporary_output: &Path,
        options: AudioNormalizationOptions,
        settings: DeepFilterSettings,
        input_duration_ms: u64,
        progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<()> {
        let program =
            verify_deep_filter(self.deep_filter_program.as_deref(), &self.resources_root()?)?;
        let work = WorkDirectory::create(temporary_output.with_extension("deepfilter"))?;
        let source = work.path().join("source.wav");
        let denoised_directory = work.path().join("denoised");

        progress(ExecutionProgress::activity("Conversion en 48 kHz pour DeepFilterNet3"));
        let mut command = Command::new(&self.ffmpeg_program);
        conversion_arguments(
            &mut command,
            input,
            &source,
            options.channels,
            DEEP_FILTER_SAMPLE_RATE_HZ,
            None,
        );
        run_command_with_progress(
            command,
            self.normalization_timeout,
            "ffmpeg",
            "deep_filter_input",
            input_duration_ms,
            progress,
        )?;

        progress(ExecutionProgress::activity("Débruitage DeepFilterNet3"));
        let mut command = Command::new(&program.program);
        command
            .args(deep_filter_arguments(settings))
            .arg("-o")
            .arg(&denoised_directory)
            .arg(&source);
        // deep-filter écrit sa progression sur stdout : son volume ne doit jamais
        // faire échouer le débruitage.
        run_command_with_activity(
            command,
            self.normalization_timeout,
            "deep-filter",
            "denoise",
            CapturePolicy::Discard { keep_tail: DISCARDED_STDOUT_TAIL_BYTES },
            progress,
        )?;
        // `deep-filter` écrit le fichier débruité sous le même nom dans le dossier de sortie.
        let denoised = denoised_directory.join("source.wav");
        validate_regular_file(&denoised, "deep_filter_output")?;

        progress(ExecutionProgress::activity(
            "Démarrage de la fin de chaîne FFmpeg après DeepFilterNet3",
        ));
        let filter_chain = enhancement_filter_chain(
            options.enhancement,
            None,
            options.sample_rate_hz,
            options.channels,
            VoiceStage::AlreadyDenoised,
        );
        let mut command = Command::new(&self.ffmpeg_program);
        conversion_arguments(
            &mut command,
            &denoised,
            temporary_output,
            options.channels,
            options.sample_rate_hz,
            filter_chain.as_deref(),
        );
        run_command_with_progress(
            command,
            self.normalization_timeout,
            "ffmpeg",
            "normalize",
            input_duration_ms,
            progress,
        )?;
        Ok(())
    }
}

/// Arguments FFmpeg communs : premier flux audio, WAV PCM 16 bits signé à la
/// fréquence et au nombre de canaux demandés, sans métadonnées.
fn conversion_arguments(
    command: &mut Command,
    input: &Path,
    output: &Path,
    channels: u16,
    sample_rate_hz: u32,
    filter_chain: Option<&str>,
) {
    command
        .arg("-nostdin")
        .arg("-hide_banner")
        .arg("-loglevel")
        .arg("error")
        .arg("-progress")
        .arg("pipe:1")
        .arg("-nostats")
        .arg("-y")
        .arg("-protocol_whitelist")
        .arg("file,pipe")
        .arg("-i")
        .arg(input)
        .arg("-map")
        .arg("0:a:0")
        .arg("-vn")
        .arg("-ac")
        .arg(channels.to_string())
        .arg("-ar")
        .arg(sample_rate_hz.to_string())
        .arg("-c:a")
        .arg("pcm_s16le")
        .arg("-sample_fmt")
        .arg("s16")
        .arg("-map_metadata")
        .arg("-1");
    if let Some(filter_chain) = filter_chain {
        command.arg("-af").arg(filter_chain);
    }
    command.arg("-f").arg("wav").arg(output);
}

impl AudioEngine for FfmpegAudioEngine {
    fn versions(&self) -> CoreResult<AudioToolchainVersion> {
        let ffmpeg = read_version(&self.ffmpeg_program, "ffmpeg", self.probe_timeout)?;
        let ffprobe = read_version(&self.ffprobe_program, "ffprobe", self.probe_timeout)?;
        Ok(AudioToolchainVersion { ffmpeg, ffprobe })
    }

    fn versions_with_progress(
        &self,
        progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<AudioToolchainVersion> {
        progress(ExecutionProgress::activity("Vérification de la version FFmpeg"));
        let ffmpeg = read_version_with_activity(
            &self.ffmpeg_program,
            "ffmpeg",
            self.probe_timeout,
            progress,
        )?;
        progress(ExecutionProgress::activity("Vérification de la version FFprobe"));
        let ffprobe = read_version_with_activity(
            &self.ffprobe_program,
            "ffprobe",
            self.probe_timeout,
            progress,
        )?;
        progress(ExecutionProgress::activity("Versions FFmpeg et FFprobe vérifiées"));
        Ok(AudioToolchainVersion { ffmpeg, ffprobe })
    }

    fn inspect(&self, input: &Path) -> CoreResult<AudioInspection> {
        self.inspect_with_probe(input)
    }

    fn inspect_with_progress(
        &self,
        input: &Path,
        progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<AudioInspection> {
        progress(ExecutionProgress::activity("Lecture des métadonnées avec FFprobe"));
        let result = self.inspect_with_probe_progress(input, Some(&mut *progress))?;
        progress(ExecutionProgress::activity("Inspection FFprobe terminée"));
        Ok(result)
    }

    fn normalize(
        &self,
        input: &Path,
        output: &Path,
        options: AudioNormalizationOptions,
    ) -> CoreResult<AudioNormalizationResult> {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.normalize_with_progress(input, output, options, &mut no_progress)
    }

    fn check_voice_enhancement(
        &self,
        enhancement: VoiceEnhancement,
        progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<VoiceEnhancementTool> {
        match enhancement.validate()? {
            VoiceEnhancement::Rnnoise(settings) => {
                progress(ExecutionProgress::activity("Vérification du filtre RNNoise de FFmpeg"));
                if !self.has_filter("arnndn")? {
                    return Err(external_error(
                        "ffmpeg",
                        "rnnoise",
                        "ce FFmpeg n'a pas le filtre arnndn (RNNoise) ; installe un FFmpeg 4.3 \
                         ou plus récent compilé avec ses filtres standard",
                    ));
                }
                progress(ExecutionProgress::activity("Vérification du modèle RNNoise"));
                verify_rnnoise_model(&self.resources_root()?, settings.model)?;
                progress(ExecutionProgress::activity("Débruitage RNNoise prêt"));
                Ok(VoiceEnhancementTool {
                    name: "rnnoise (ffmpeg arnndn)".to_owned(),
                    version: rnnoise_model_version(settings.model),
                })
            }
            VoiceEnhancement::DeepFilter(_) => {
                progress(ExecutionProgress::activity(
                    "Vérification de deep-filter (DeepFilterNet3)",
                ));
                let program = verify_deep_filter(
                    self.deep_filter_program.as_deref(),
                    &self.resources_root()?,
                )?;
                progress(ExecutionProgress::activity("Débruitage DeepFilterNet3 prêt"));
                Ok(VoiceEnhancementTool {
                    name: "deepfilternet3 (deep-filter)".to_owned(),
                    version: program.provenance(),
                })
            }
        }
    }

    fn normalize_with_progress(
        &self,
        input: &Path,
        output: &Path,
        options: AudioNormalizationOptions,
        progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<AudioNormalizationResult> {
        progress(ExecutionProgress::activity("Inspection du fichier source avec FFprobe"));
        let options = options.validate()?;
        let input_info = self.inspect_with_probe_progress(input, Some(&mut *progress))?;
        if options
            .noise_sample_duration_ms
            .is_some_and(|duration_ms| duration_ms >= input_info.duration_ms)
        {
            return Err(external_error(
                "ffmpeg",
                "validate_noise_sample",
                "le préambule de bruit doit être plus court que l'enregistrement audio",
            ));
        }
        let parent = output_parent(output)?;
        match fs::symlink_metadata(output) {
            Ok(_) => {
                return Err(external_error(
                    "ffmpeg",
                    "normalize",
                    format!("la destination existe déjà : {}", output.display()),
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(external_error(
                    "ffmpeg",
                    "normalize",
                    format!("vérification de la destination {} : {error}", output.display()),
                ));
            }
        }

        let temporary_output = parent.join(format!(".nemo-audio-{}.partial.wav", Uuid::now_v7()));
        OpenOptions::new().write(true).create_new(true).open(&temporary_output).map_err(
            |error| {
                external_error(
                    "ffmpeg",
                    "prepare_output",
                    format!("création du fichier temporaire : {error}"),
                )
            },
        )?;

        let conversion_result = (|| {
            self.normalize_to_temp(
                input,
                &temporary_output,
                options,
                input_info.duration_ms,
                progress,
            )?;
            let output_info =
                self.inspect_with_probe_progress(&temporary_output, Some(&mut *progress))?;
            let output_stream = output_info.audio_streams.first().ok_or_else(|| {
                external_error("ffprobe", "validate_output", "aucun flux audio en sortie")
            })?;
            if !output_info.format_name.split(',').any(|format| format.trim() == "wav")
                || output_stream.codec_name != "pcm_s16le"
                || output_stream.sample_rate_hz != options.sample_rate_hz
                || output_stream.channels != options.channels
                || output_stream.sample_format.as_deref() != Some("s16")
            {
                return Err(external_error(
                    "ffprobe",
                    "validate_output",
                    "la sortie ne respecte pas le contrat WAV PCM signé demandé".to_owned(),
                ));
            }
            let duration_tolerance_ms = (input_info.duration_ms / 100).max(1_000);
            if output_info.duration_ms.abs_diff(input_info.duration_ms) > duration_tolerance_ms {
                return Err(external_error(
                    "ffprobe",
                    "validate_output",
                    format!(
                        "durée de sortie inattendue : {} ms au lieu de {} ms",
                        output_info.duration_ms, input_info.duration_ms
                    ),
                ));
            }

            let codec_name = output_stream.codec_name.clone();
            let sample_rate_hz = output_stream.sample_rate_hz;
            let channels = output_stream.channels;

            File::open(&temporary_output).and_then(|file| file.sync_all()).map_err(|error| {
                external_error(
                    "ffmpeg",
                    "sync_output",
                    format!("synchronisation du fichier temporaire : {error}"),
                )
            })?;

            // Publication sans écraser une destination apparue entre le contrôle
            // initial et la fin de la conversion (repli sans liens physiques).
            nemo_core::publish_file_new(&temporary_output, output).map_err(|error| {
                external_error(
                    "ffmpeg",
                    "publish_output",
                    format!("publication de {} : {error}", output.display()),
                )
            })?;
            if let Ok(directory) = File::open(parent) {
                let _sync_directory_result = directory.sync_all();
            }

            Ok(AudioNormalizationResult {
                format_name: output_info.format_name,
                duration_ms: output_info.duration_ms,
                size_bytes: output_info.size_bytes,
                codec_name,
                sample_rate_hz,
                channels,
            })
        })();

        if conversion_result.is_err() {
            let _remove_temp_result = fs::remove_file(&temporary_output);
        } else {
            progress(ExecutionProgress::percentage(
                100,
                "Normalisation FFmpeg terminée et vérifiée",
            ));
        }
        conversion_result
    }
}

fn validate_regular_file(path: &Path, operation: &'static str) -> CoreResult<()> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        external_error("ffprobe", operation, format!("accès à {} : {error}", path.display()))
    })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(external_error(
            "ffprobe",
            operation,
            format!("la source n'est pas un fichier régulier : {}", path.display()),
        ));
    }
    if metadata.len() == 0 {
        return Err(external_error(
            "ffprobe",
            operation,
            format!("le fichier audio est vide : {}", path.display()),
        ));
    }
    Ok(())
}

fn output_parent(output: &Path) -> CoreResult<&Path> {
    let parent =
        output.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or(Path::new("."));
    if output.file_name().is_none() {
        return Err(external_error("ffmpeg", "normalize", "nom de destination absent"));
    }
    let metadata = fs::metadata(parent).map_err(|error| {
        external_error(
            "ffmpeg",
            "normalize",
            format!("répertoire de destination {} : {error}", parent.display()),
        )
    })?;
    if !metadata.is_dir() {
        return Err(external_error(
            "ffmpeg",
            "normalize",
            format!("la destination n'est pas un répertoire : {}", parent.display()),
        ));
    }
    Ok(parent)
}

fn parse_probe_output(bytes: &[u8], input: &Path) -> CoreResult<AudioInspection> {
    let document: Value = serde_json::from_slice(bytes).map_err(|error| {
        external_error("ffprobe", "parse_output", format!("JSON invalide : {error}"))
    })?;
    let format = document
        .get("format")
        .ok_or_else(|| external_error("ffprobe", "parse_output", "champ format absent"))?;
    let format_name = required_string(format.get("format_name"), "format.format_name")?;
    let raw_streams = document
        .get("streams")
        .and_then(Value::as_array)
        .ok_or_else(|| external_error("ffprobe", "parse_output", "tableau streams absent"))?;

    let mut audio_streams = Vec::with_capacity(raw_streams.len());
    for (position, stream) in raw_streams.iter().enumerate() {
        let stream_index = parse_u64(stream.get("index"))
            .and_then(|value| u32::try_from(value).ok())
            .or_else(|| u32::try_from(position).ok())
            .ok_or_else(|| {
                external_error("ffprobe", "parse_output", "index de flux hors limites")
            })?;
        let codec_name = required_string(stream.get("codec_name"), "stream.codec_name")?;
        let sample_rate_hz = parse_u64(stream.get("sample_rate"))
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value > 0)
            .ok_or_else(|| {
                external_error("ffprobe", "parse_output", "sample_rate absent ou invalide")
            })?;
        let channels = parse_u64(stream.get("channels"))
            .and_then(|value| u16::try_from(value).ok())
            .filter(|value| *value > 0)
            .ok_or_else(|| {
                external_error("ffprobe", "parse_output", "channels absent ou invalide")
            })?;

        audio_streams.push(AudioStreamInfo {
            stream_index,
            codec_name,
            sample_rate_hz,
            channels,
            channel_layout: optional_string(stream.get("channel_layout")),
            sample_format: optional_string(stream.get("sample_fmt")),
            bit_rate_bps: parse_u64(stream.get("bit_rate")),
        });
    }
    if audio_streams.is_empty() {
        return Err(external_error("ffprobe", "parse_output", "aucun flux audio détecté"));
    }

    let duration_ms = parse_duration_ms(format.get("duration"))
        .or_else(|| raw_streams.iter().find_map(|stream| parse_duration_ms(stream.get("duration"))))
        .ok_or_else(|| {
            external_error("ffprobe", "parse_output", "durée audio absente ou invalide")
        })?;
    let metadata = fs::metadata(input).map_err(|error| {
        external_error(
            "ffprobe",
            "inspect",
            format!("lecture des métadonnées de {} : {error}", input.display()),
        )
    })?;

    Ok(AudioInspection { format_name, duration_ms, size_bytes: metadata.len(), audio_streams })
}

fn required_string(value: Option<&Value>, field: &str) -> CoreResult<String> {
    value
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            external_error("ffprobe", "parse_output", format!("{field} absent ou invalide"))
        })
}

fn optional_string(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).filter(|value| !value.trim().is_empty()).map(str::to_owned)
}

fn parse_u64(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    value.as_u64().or_else(|| value.as_str().and_then(|text| text.parse::<u64>().ok()))
}

fn parse_duration_ms(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    let seconds =
        value.as_f64().or_else(|| value.as_str().and_then(|text| text.parse::<f64>().ok()))?;
    if !seconds.is_finite() || seconds <= 0.0 || seconds > (u64::MAX as f64 / 1_000.0) {
        return None;
    }
    Some((seconds * 1_000.0).round() as u64)
}

fn read_version(
    program: &OsString,
    component: &'static str,
    timeout: Duration,
) -> CoreResult<String> {
    let mut command = Command::new(program);
    command.arg("-version");
    let output = run_command(command, timeout, component, "version")?;
    parse_version_output(&output, component)
}

fn read_version_with_activity(
    program: &OsString,
    component: &'static str,
    timeout: Duration,
    progress: &mut ProgressCallback<'_>,
) -> CoreResult<String> {
    let mut command = Command::new(program);
    command.arg("-version");
    let output =
        run_command_with_activity(command, timeout, component, "version", PARSED_STDOUT, progress)?;
    parse_version_output(&output, component)
}

fn parse_version_output(output: &CommandOutput, component: &'static str) -> CoreResult<String> {
    let version_bytes = if output.stdout.is_empty() { &output.stderr } else { &output.stdout };
    let line =
        String::from_utf8_lossy(version_bytes).lines().next().unwrap_or_default().trim().to_owned();
    if line.is_empty() {
        return Err(external_error(
            component,
            "version",
            "la commande n'a retourné aucune version",
        ));
    }
    Ok(line)
}

struct CommandOutput {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

// `ETXTBSY` peut être transitoire lorsqu'un exécutable est encore ouvert
// en écriture au moment de son lancement. Ne réessayer que cette erreur précise.
fn is_text_file_busy(error: &io::Error) -> bool {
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
    component: &'static str,
    operation: &'static str,
) -> CoreResult<CommandOutput> {
    run_command_observed(command, timeout, component, operation, PARSED_STDOUT, None, None)
}

fn run_command_with_activity(
    command: Command,
    timeout: Duration,
    component: &'static str,
    operation: &'static str,
    stdout: CapturePolicy,
    progress: &mut ProgressCallback<'_>,
) -> CoreResult<CommandOutput> {
    run_command_observed(command, timeout, component, operation, stdout, Some(progress), None)
}

fn run_command_with_progress(
    command: Command,
    timeout: Duration,
    component: &'static str,
    operation: &'static str,
    duration_ms: u64,
    progress: &mut ProgressCallback<'_>,
) -> CoreResult<CommandOutput> {
    // Le flux stdout ne porte que la progression : sa politique est sans objet.
    run_command_observed(
        command,
        timeout,
        component,
        operation,
        PARSED_STDOUT,
        Some(progress),
        Some(duration_ms),
    )
}

/// Exécute un sous-processus en drainant ses deux flux et en relayant sa progression.
/// Le pourcentage n'est activé que pour les outils qui fournissent un temps de sortie mesurable.
/// stdout suit `stdout_policy` ; stderr garde son début et sa fin, pour qu'un
/// échec cite la dernière ligne de l'outil.
fn run_command_observed(
    mut command: Command,
    timeout: Duration,
    component: &'static str,
    operation: &'static str,
    stdout_policy: CapturePolicy,
    mut progress: Option<&mut ProgressCallback<'_>>,
    progress_duration_ms: Option<u64>,
) -> CoreResult<CommandOutput> {
    let program = command.get_program().to_string_lossy().into_owned();
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // Ctrl+C n'atteint pas FFmpeg directement : Nemo décide de l'arrêter.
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
                return Err(external_error(
                    component,
                    operation,
                    format!("démarrage de {program} : {error}"),
                ));
            }
        }
    };
    let guard = nemo_shutdown::process::supervise(format!("processus {component}"), &child);
    let shutdown = nemo_shutdown::token();
    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            let _kill_result = child.kill();
            let _wait_result = child.wait();
            return Err(external_error(component, operation, "flux stdout indisponible"));
        }
    };
    let stderr = match child.stderr.take() {
        Some(stderr) => stderr,
        None => {
            let _kill_result = child.kill();
            let _wait_result = child.wait();
            return Err(external_error(component, operation, "flux stderr indisponible"));
        }
    };

    let (progress_sender, progress_receiver) = mpsc::sync_channel(64);
    let stdout_reader = if progress_duration_ms.is_some() {
        // Le flux stdout ne contient que les événements `-progress` dans ce mode.
        // On les parse en streaming sans conserver tout le journal en mémoire.
        spawn_progress_reader(stdout, progress_sender)
    } else {
        drop(progress_sender);
        spawn_capture(stdout, stdout_policy)
    };
    let stderr_reader = spawn_capture(stderr, CapturePolicy::Diagnostic);
    let started_at = Instant::now();
    let mut last_heartbeat = started_at;
    let deadline = started_at + timeout;
    let mut timed_out = false;

    let status: ExitStatus = loop {
        for line in progress_receiver.try_iter() {
            if let (Some(duration_ms), Some(callback)) = (progress_duration_ms, progress.as_mut())
                && let Some(percent) = parse_ffmpeg_progress(&line, duration_ms)
            {
                callback(ExecutionProgress::percentage(percent, "Normalisation audio FFmpeg"));
            }
        }

        if shutdown.is_requested() {
            guard.terminate();
            let _wait_result = child.wait();
            let _stdout_result = join_reader(stdout_reader, component, operation);
            let _stderr_result = join_reader(stderr_reader, component, operation);
            return Err(external_error(
                component,
                operation,
                format!("arrêt demandé : {program} interrompu"),
            ));
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                if let Some(callback) = progress.as_mut()
                    && last_heartbeat.elapsed() >= Duration::from_secs(1)
                {
                    callback(ExecutionProgress::activity(format!(
                        "Processus {component} toujours actif · temps écoulé {}",
                        format_elapsed(started_at.elapsed())
                    )));
                    last_heartbeat = Instant::now();
                }
                thread::sleep(Duration::from_millis(100));
            }
            Ok(None) => {
                timed_out = true;
                let _kill_result = child.kill();
                break child.wait().map_err(|error| {
                    external_error(
                        component,
                        operation,
                        format!("arrêt après délai dépassé : {error}"),
                    )
                })?;
            }
            Err(error) => {
                let _kill_result = child.kill();
                let _wait_result = child.wait();
                let _stdout_result = join_reader(stdout_reader, component, operation)?;
                let _stderr_result = join_reader(stderr_reader, component, operation)?;
                return Err(external_error(
                    component,
                    operation,
                    format!("surveillance de {program} : {error}"),
                ));
            }
        }
    };

    let stdout = join_reader(stdout_reader, component, operation)?;
    let stderr = join_reader(stderr_reader, component, operation)?;
    for line in progress_receiver.try_iter() {
        if let (Some(duration_ms), Some(callback)) = (progress_duration_ms, progress.as_mut())
            && let Some(percent) = parse_ffmpeg_progress(&line, duration_ms)
        {
            callback(ExecutionProgress::percentage(percent, "Normalisation audio FFmpeg"));
        }
    }
    if timed_out {
        let timeout_description = if timeout.as_millis() < 1_000 {
            format!("{} ms", timeout.as_millis())
        } else {
            format!("{:.1} s", timeout.as_secs_f64())
        };
        return Err(external_error(
            component,
            operation,
            format!("{program} a dépassé le délai de {timeout_description}"),
        ));
    }
    if !status.success() {
        return Err(external_error(
            component,
            operation,
            failure_message(&program, status, &stderr),
        ));
    }
    if matches!(stdout_policy, CapturePolicy::Complete { .. }) && !stdout.is_complete() {
        return Err(external_error(
            component,
            operation,
            format!("{program} a dépassé la limite de sortie stdout ({MAX_STDOUT_BYTES} octets)"),
        ));
    }
    if let Some(callback) = progress.as_mut() {
        if progress_duration_ms.is_some() {
            callback(ExecutionProgress::percentage(100, "FFmpeg a terminé"));
        } else {
            callback(ExecutionProgress::activity(format!("{component} terminé")));
        }
    }
    Ok(CommandOutput { stdout: stdout.bytes(), stderr: stderr.bytes() })
}

fn is_ffmpeg_progress_line(line: &str) -> bool {
    line.starts_with("out_time_us=")
        || line.starts_with("out_time_ms=")
        || line.trim() == "progress=end"
}

fn parse_ffmpeg_progress(line: &str, duration_ms: u64) -> Option<u8> {
    if line.trim() == "progress=end" {
        return Some(100);
    }
    if duration_ms == 0 {
        return None;
    }
    // FFmpeg expose ces deux champs en microsecondes ; out_time_us est le nom explicite.
    let value = line
        .strip_prefix("out_time_us=")
        .or_else(|| line.strip_prefix("out_time_ms="))?
        .trim()
        .parse::<u64>()
        .ok()?;
    let elapsed_ms = value / 1_000;
    Some(((elapsed_ms as u128 * 100) / u128::from(duration_ms)).min(99) as u8)
}

fn format_elapsed(duration: Duration) -> String {
    let seconds = duration.as_secs();
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

fn spawn_progress_reader<R>(
    mut reader: R,
    sender: SyncSender<String>,
) -> JoinHandle<io::Result<HeadTailCapture>>
where
    R: Read + Send + 'static,
{
    const MAX_LINE_BYTES: usize = 4 * 1024;
    thread::spawn(move || {
        let mut line = Vec::new();
        let mut buffer = [0_u8; 8 * 1024];
        loop {
            let count = reader.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            for byte in &buffer[..count] {
                if *byte == b'\n' || *byte == b'\r' {
                    if !line.is_empty() {
                        let message = String::from_utf8_lossy(&line).into_owned();
                        if is_ffmpeg_progress_line(&message) {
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
            if is_ffmpeg_progress_line(&message) {
                let _send_result = sender.try_send(message);
            }
        }
        Ok(HeadTailCapture::new(CapturePolicy::Discard { keep_tail: 0 }))
    })
}

fn join_reader(
    reader: JoinHandle<io::Result<HeadTailCapture>>,
    component: &'static str,
    operation: &'static str,
) -> CoreResult<HeadTailCapture> {
    reader
        .join()
        .map_err(|_| external_error(component, operation, "thread de lecture interrompu"))?
        .map_err(|error| {
            external_error(component, operation, format!("lecture du processus : {error}"))
        })
}

fn external_error(
    component: &'static str,
    operation: &'static str,
    message: impl Into<String>,
) -> CoreError {
    CoreError::External { component, operation, message: message.into() }
}

#[cfg(all(test, unix))]
mod tests {
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
        path::Path,
        time::Duration,
    };

    use nemo_core::{AudioEngine, AudioEnhancementPreset, AudioNormalizationOptions};

    use super::{
        FfmpegAudioEngine, VoiceStage, parse_duration_ms, parse_ffmpeg_progress, parse_probe_output,
    };

    const INPUT_PROBE: &str = r#"{
        "streams": [{
            "index": 1,
            "codec_name": "aac",
            "sample_rate": "44100",
            "channels": 2,
            "channel_layout": "stereo",
            "sample_fmt": "fltp",
            "bit_rate": "128000",
            "duration": "12.500000"
        }],
        "format": {"format_name": "mov,mp4,m4a", "duration": "12.500000"}
    }"#;

    const OUTPUT_PROBE: &str = r#"{
        "streams": [{
            "index": 0,
            "codec_name": "pcm_s16le",
            "sample_rate": "16000",
            "channels": 1,
            "channel_layout": "mono",
            "sample_fmt": "s16",
            "bit_rate": "256000"
        }],
        "format": {"format_name": "wav", "duration": "12.500000"}
    }"#;

    fn write_executable(path: &Path, contents: &str) -> Result<(), Box<dyn std::error::Error>> {
        // Publier le fixture seulement après écriture et chmod évite qu'un spawn
        // concurrent voie un exécutable encore ouvert en écriture (ETXTBSY).
        let temporary = path.with_extension("fixture-tmp");
        fs::write(&temporary, contents)?;
        let mut permissions = fs::metadata(&temporary)?.permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&temporary, permissions)?;
        fs::rename(temporary, path)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn only_text_file_busy_is_classified_as_a_transient_spawn_error() {
        assert!(super::is_text_file_busy(&std::io::Error::from_raw_os_error(26)));
        assert!(!super::is_text_file_busy(&std::io::Error::from_raw_os_error(2)));
        assert!(!super::is_text_file_busy(&std::io::Error::from_raw_os_error(13)));
    }

    #[test]
    fn enhancement_presets_have_distinct_safe_filter_chains() {
        use AudioEnhancementPreset::{LectureRoom, Minimal, Speech};
        let chain =
            |preset| super::enhancement_filter_chain(preset, None, 16_000, 1, VoiceStage::Absent);
        assert_eq!(chain(Minimal), None);
        for preset in [Speech, LectureRoom] {
            let filters = chain(preset).unwrap_or_default();
            // Conversion d'abord : les filtres travaillent à 16 kHz mono.
            assert!(
                filters
                    .starts_with("aresample=16000,aformat=sample_fmts=fltp:channel_layouts=mono,")
            );
            assert!(filters.contains("lowpass=f=7600"));
            assert!(filters.contains("afftdn"));
            // Pas de normalisation dynamique : elle remonte le bruit des pauses.
            assert!(!filters.contains("loudnorm"));
            assert!(!filters.contains("dynaudnorm"));
            assert!(filters.ends_with("alimiter=limit=0.95:level=false"));
        }
        assert_ne!(chain(Speech), chain(LectureRoom));
    }

    #[test]
    fn rnnoise_replaces_afftdn_at_48_khz_and_keeps_the_band_of_the_preset() {
        use nemo_core::{RnnoiseModel, RnnoiseSettings};
        let rnnoise =
            VoiceStage::Rnnoise(RnnoiseSettings { model: RnnoiseModel::Sh, mix_percent: 50 });
        let chain = |preset| super::enhancement_filter_chain(preset, None, 16_000, 1, rnnoise);
        let denoise = "aresample=48000,aformat=sample_fmts=fltp:channel_layouts=mono,\
                       arnndn=m=sh.rnnn:mix=0.50,aresample=16000";
        for preset in [AudioEnhancementPreset::Speech, AudioEnhancementPreset::LectureRoom] {
            assert_eq!(
                chain(preset).as_deref(),
                Some(
                    format!(
                        "{denoise},highpass=f=100:p=2,lowpass=f=7600:p=2,\
                         alimiter=limit=0.95:level=false"
                    )
                    .as_str()
                )
            );
        }
        // Sans préréglage, seule la conversion encadre le débruitage.
        assert_eq!(chain(AudioEnhancementPreset::Minimal).as_deref(), Some(denoise));
        let full = super::enhancement_filter_chain(
            AudioEnhancementPreset::Speech,
            None,
            16_000,
            1,
            VoiceStage::Rnnoise(RnnoiseSettings { model: RnnoiseModel::Std, mix_percent: 100 }),
        )
        .unwrap_or_default();
        assert!(full.contains("arnndn=m=std.rnnn:mix=1.00"));
        assert!(!full.contains("afftdn"));
    }

    #[test]
    fn voice_enhancement_check_requires_the_arnndn_filter_then_the_model()
    -> Result<(), Box<dyn std::error::Error>> {
        use nemo_core::{RnnoiseSettings, VoiceEnhancement};
        let dir = tempfile::tempdir()?;
        let enhancement = VoiceEnhancement::Rnnoise(RnnoiseSettings::default());
        let engine = |ffmpeg: &Path| {
            FfmpegAudioEngine::with_programs(
                ffmpeg.as_os_str(),
                ffmpeg.as_os_str(),
                Duration::from_secs(2),
                Duration::from_secs(2),
            )
            .with_resources_root(dir.path().join("resources"))
        };
        let mut no_progress = |_event: nemo_core::ExecutionProgress| {};

        let without_filter = dir.path().join("ffmpeg-sans-arnndn");
        write_executable(
            &without_filter,
            "#!/bin/sh\necho ' TS afftdn            A->A       Denoise audio samples using FFT.'\n",
        )?;
        let error = engine(&without_filter)
            .check_voice_enhancement(enhancement, &mut no_progress)
            .err()
            .ok_or("un FFmpeg sans arnndn doit être refusé")?;
        assert!(error.to_string().contains("arnndn"));

        let with_filter = dir.path().join("ffmpeg-avec-arnndn");
        write_executable(
            &with_filter,
            "#!/bin/sh\necho ' TS arnndn            A->A       Reduce noise from speech using Recurrent Neural Networks.'\n",
        )?;
        let error = engine(&with_filter)
            .check_voice_enhancement(enhancement, &mut no_progress)
            .err()
            .ok_or("un modèle RNNoise absent doit être refusé")?;
        assert!(
            error.to_string().contains(crate::voice_enhancement::RNNOISE_INSTALL_COMMAND),
            "{error}"
        );
        Ok(())
    }

    #[test]
    fn after_deep_filter_only_the_end_of_the_preset_chain_remains() {
        let chain = |preset| {
            super::enhancement_filter_chain(preset, None, 16_000, 1, VoiceStage::AlreadyDenoised)
        };
        for preset in [AudioEnhancementPreset::Speech, AudioEnhancementPreset::LectureRoom] {
            assert_eq!(
                chain(preset).as_deref(),
                Some(
                    "aresample=16000,aformat=sample_fmts=fltp:channel_layouts=mono,\
                     highpass=f=100:p=2,lowpass=f=7600:p=2,alimiter=limit=0.95:level=false"
                )
            );
        }
        // Minimal : la conversion de format suffit.
        assert_eq!(chain(AudioEnhancementPreset::Minimal), None);
    }

    #[test]
    fn deep_filter_arguments_compensate_the_delay_and_always_state_the_limit() {
        use nemo_core::DeepFilterSettings;
        assert_eq!(
            crate::voice_enhancement::deep_filter_arguments(DeepFilterSettings::default()),
            ["-D", "-a", "6"]
        );
        assert_eq!(
            crate::voice_enhancement::deep_filter_arguments(DeepFilterSettings {
                attenuation_limit_db: 100,
                post_filter: true,
            }),
            ["-D", "-a", "100", "--pf"]
        );
    }

    /// Faux `deep-filter` : version annoncée, journal des arguments, copie du
    /// fichier d'entrée sous le même nom dans le dossier `-o`.
    fn fake_deep_filter(
        path: &Path,
        version: &str,
        log: &Path,
        exit_code: u8,
    ) -> Result<(), Box<dyn std::error::Error>> {
        write_executable(
            path,
            &format!(
                "#!/bin/sh\n\
                 if [ \"$1\" = \"--version\" ]; then echo '{version}'; exit 0; fi\n\
                 echo \"$*\" >> '{log}'\n\
                 if [ {exit_code} -ne 0 ]; then echo 'échec du débruitage' >&2; exit {exit_code}; fi\n\
                 out=''; previous=''\n\
                 for argument do\n\
                   if [ \"$previous\" = '-o' ]; then out=\"$argument\"; fi\n\
                   previous=\"$argument\"; last=\"$argument\"\n\
                 done\n\
                 mkdir -p \"$out\" && cp \"$last\" \"$out/$(basename \"$last\")\"\n",
                log = log.display()
            ),
        )
    }

    fn deep_filter_engine(
        dir: &Path,
        deep_filter: &Path,
    ) -> Result<(FfmpegAudioEngine, std::path::PathBuf), Box<dyn std::error::Error>> {
        let ffprobe = dir.join("fake-ffprobe");
        let ffmpeg = dir.join("fake-ffmpeg");
        let ffmpeg_log = dir.join("ffmpeg.log");
        write_executable(
            &ffprobe,
            &format!(
                "#!/bin/sh\nif [ \"$1\" = \"-version\" ]; then echo 'ffprobe version test'; else cat <<'JSON'\n{OUTPUT_PROBE}\nJSON\nfi\n"
            ),
        )?;
        write_executable(
            &ffmpeg,
            &format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\nfor last do :; done\nprintf 'out_time_us=6250000\\nprogress=continue\\n'\nprintf 'RIFF0000WAVE' > \"$last\"\n",
                ffmpeg_log.display()
            ),
        )?;
        let engine = FfmpegAudioEngine::with_programs(
            ffmpeg.into_os_string(),
            ffprobe.into_os_string(),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .with_resources_root(dir.join("resources"))
        .with_deep_filter_program(deep_filter);
        Ok((engine, ffmpeg_log))
    }

    #[test]
    fn deep_filter_runs_between_a_48_khz_conversion_and_the_end_of_the_chain()
    -> Result<(), Box<dyn std::error::Error>> {
        use nemo_core::{DeepFilterSettings, VoiceEnhancement};
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("cours.m4a");
        fs::write(&source, b"source-audio-original")?;
        let deep_filter = dir.path().join("deep-filter");
        let deep_filter_log = dir.path().join("deep-filter.log");
        fake_deep_filter(&deep_filter, "deep_filter 0.5.6", &deep_filter_log, 0)?;
        let (engine, ffmpeg_log) = deep_filter_engine(dir.path(), &deep_filter)?;
        let options = AudioNormalizationOptions {
            enhancement: AudioEnhancementPreset::LectureRoom,
            voice_enhancement: Some(VoiceEnhancement::DeepFilter(DeepFilterSettings::default())),
            ..AudioNormalizationOptions::default()
        };

        let output = dir.path().join("normalized.wav");
        engine.normalize(&source, &output, options)?;

        assert_eq!(fs::read(&output)?, b"RIFF0000WAVE");
        assert_eq!(fs::read(&source)?, b"source-audio-original");
        let ffmpeg_calls = fs::read_to_string(&ffmpeg_log)?;
        let ffmpeg_calls = ffmpeg_calls.lines().collect::<Vec<_>>();
        assert_eq!(ffmpeg_calls.len(), 2, "{ffmpeg_calls:?}");
        let (to_48k, end) = (ffmpeg_calls[0], ffmpeg_calls[1]);
        assert!(to_48k.contains("-ar 48000") && !to_48k.contains("-af"), "{to_48k}");
        assert!(to_48k.ends_with("/source.wav"), "{to_48k}");
        assert!(end.contains("/denoised/source.wav -map"), "{end}");
        assert!(end.contains("-ar 16000"), "{end}");
        assert!(end.contains(
            "-af aresample=16000,aformat=sample_fmts=fltp:channel_layouts=mono,highpass"
        ));
        assert!(!end.contains("afftdn") && !end.contains("arnndn"), "{end}");
        let deep_filter_call = fs::read_to_string(&deep_filter_log)?;
        assert!(deep_filter_call.starts_with("-D -a 6 -o "), "{deep_filter_call}");
        assert!(deep_filter_call.trim_end().ends_with("/source.wav"), "{deep_filter_call}");
        // Fichiers intermédiaires et sortie temporaire retirés.
        let leftovers = fs::read_dir(dir.path())?
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".nemo-audio-"))
            .collect::<Vec<_>>();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        Ok(())
    }

    #[test]
    fn a_failing_deep_filter_stops_the_normalization_and_leaves_nothing_behind()
    -> Result<(), Box<dyn std::error::Error>> {
        use nemo_core::{DeepFilterSettings, VoiceEnhancement};
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("cours.m4a");
        fs::write(&source, b"source-audio-original")?;
        let deep_filter = dir.path().join("deep-filter");
        fake_deep_filter(&deep_filter, "deep_filter 0.5.6", &dir.path().join("df.log"), 3)?;
        let (engine, _ffmpeg_log) = deep_filter_engine(dir.path(), &deep_filter)?;
        let options = AudioNormalizationOptions {
            voice_enhancement: Some(VoiceEnhancement::DeepFilter(DeepFilterSettings::default())),
            ..AudioNormalizationOptions::default()
        };
        let output = dir.path().join("normalized.wav");
        let error = engine
            .normalize(&source, &output, options)
            .err()
            .ok_or("l'échec de deep-filter doit arrêter la normalisation")?;
        assert!(error.to_string().contains("deep-filter"), "{error}");
        assert!(!output.exists());
        let leftovers = fs::read_dir(dir.path())?
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".nemo-audio-"))
            .collect::<Vec<_>>();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        Ok(())
    }

    #[test]
    fn deep_filter_check_requires_a_recent_enough_program_and_traces_its_digest()
    -> Result<(), Box<dyn std::error::Error>> {
        use nemo_core::{DeepFilterSettings, VoiceEnhancement};
        let dir = tempfile::tempdir()?;
        let enhancement = VoiceEnhancement::DeepFilter(DeepFilterSettings::default());
        let mut no_progress = |_event: nemo_core::ExecutionProgress| {};
        let log = dir.path().join("df.log");

        let missing = dir.path().join("absent").join("deep-filter");
        let (engine, _log) = deep_filter_engine(dir.path(), &missing)?;
        let error = engine
            .check_voice_enhancement(enhancement, &mut no_progress)
            .err()
            .ok_or("un deep-filter absent doit être refusé")?;
        assert!(
            error.to_string().contains(crate::voice_enhancement::DEEP_FILTER_INSTALL_COMMAND),
            "{error}"
        );

        let old = dir.path().join("deep-filter-ancien");
        fake_deep_filter(&old, "deep_filter 0.5.5", &log, 0)?;
        let (engine, _log) = deep_filter_engine(dir.path(), &old)?;
        let error = engine
            .check_voice_enhancement(enhancement, &mut no_progress)
            .err()
            .ok_or("un deep-filter trop ancien doit être refusé")?;
        assert!(error.to_string().contains("0.5.6"), "{error}");

        let current = dir.path().join("deep-filter");
        fake_deep_filter(&current, "deep_filter 0.5.6", &log, 0)?;
        let (engine, _log) = deep_filter_engine(dir.path(), &current)?;
        let tool = engine.check_voice_enhancement(enhancement, &mut no_progress)?;
        assert_eq!(tool.name, "deepfilternet3 (deep-filter)");
        let digest = nemo_deps::integrity::hash_file(
            &current,
            nemo_deps::integrity::DigestAlgorithm::Sha256,
        )?;
        assert_eq!(tool.version, format!("deep_filter 0.5.6 sha256:{digest}"));
        Ok(())
    }

    #[test]
    fn the_lowpass_stays_below_nyquist_for_any_output_rate() {
        let filters = super::enhancement_filter_chain(
            AudioEnhancementPreset::Speech,
            None,
            8_000,
            2,
            VoiceStage::Absent,
        )
        .unwrap_or_default();
        assert!(filters.starts_with("aresample=8000,highpass"));
        assert!(filters.contains("lowpass=f=3800:"));
    }

    #[test]
    fn noise_sample_is_learned_without_trimming_the_audio_stream()
    -> Result<(), Box<dyn std::error::Error>> {
        // Les durées correspondent aux seules valeurs autorisées par le contrat
        // AudioNormalizationOptions. Vérifier les deux profils garantit que la
        // mesure du bruit n'est pas oubliée par le profil Lecture Room.
        for preset in [AudioEnhancementPreset::Speech, AudioEnhancementPreset::LectureRoom] {
            for duration_ms in [5_000_u64, 10_000, 15_000, 20_000] {
                let filters = super::enhancement_filter_chain(
                    preset,
                    Some(duration_ms),
                    16_000,
                    1,
                    VoiceStage::Absent,
                )
                .ok_or_else(|| {
                    std::io::Error::other(
                        "un profil avec amélioration doit produire une chaîne de filtres",
                    )
                })?;
                let expected_stop =
                    format!("asendcmd={:.3} afftdn sn stop", duration_ms as f64 / 1_000.0);

                assert!(filters.contains("asendcmd=0.0 afftdn sn start"));
                assert!(filters.contains(expected_stop.as_str()));
                assert!(filters.contains("afftdn"));
                // Aucun filtre atrim/aselect ne doit retirer le préambule du WAV final.
                assert!(!filters.contains("atrim"));
                assert!(!filters.contains("aselect"));
            }
        }

        // Minimal ne doit pas apprendre ni appliquer un filtre de bruit, même
        // si des métadonnées de préambule sont présentes sur la ressource.
        assert_eq!(
            super::enhancement_filter_chain(
                AudioEnhancementPreset::Minimal,
                Some(10_000),
                16_000,
                1,
                VoiceStage::Absent
            ),
            None
        );

        // Sans échantillon, les profils restent utilisables avec leur chaîne
        // statique et ne doivent pas tenter d'apprendre un profil inexistant.
        for preset in [AudioEnhancementPreset::Speech, AudioEnhancementPreset::LectureRoom] {
            let filters =
                super::enhancement_filter_chain(preset, None, 16_000, 1, VoiceStage::Absent)
                    .ok_or_else(|| {
                        std::io::Error::other(
                            "un profil avec amélioration doit produire une chaîne de filtres",
                        )
                    })?;
            assert!(!filters.contains("asendcmd"));
            assert!(filters.contains("afftdn"));
        }

        Ok(())
    }

    #[test]
    fn parses_ffmpeg_progress_using_microsecond_timestamps() {
        assert_eq!(parse_ffmpeg_progress("out_time_us=6250000", 12_500), Some(50));
        assert_eq!(parse_ffmpeg_progress("out_time_ms=6250000", 12_500), Some(50));
        assert_eq!(parse_ffmpeg_progress("progress=end", 12_500), Some(100));
        assert_eq!(parse_ffmpeg_progress("out_time_us=N/A", 12_500), None);
        assert_eq!(parse_ffmpeg_progress("out_time_us=6250000", 0), None);
    }

    #[test]
    fn parses_audio_metadata_and_duration() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("lecture.m4a");
        fs::write(&source, b"audio")?;
        let info = parse_probe_output(INPUT_PROBE.as_bytes(), &source)?;
        assert_eq!(info.format_name, "mov,mp4,m4a");
        assert_eq!(info.duration_ms, 12_500);
        assert_eq!(info.size_bytes, 5);
        assert_eq!(info.audio_streams[0].sample_rate_hz, 44_100);
        assert_eq!(info.audio_streams[0].channels, 2);
        assert_eq!(parse_duration_ms(Some(&serde_json::json!("nan"))), None);
        Ok(())
    }

    #[test]
    fn rejects_probe_output_without_audio_streams() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("silent.wav");
        fs::write(&source, b"not-empty")?;
        let output = br#"{"streams":[],"format":{"format_name":"wav","duration":"1.0"}}"#;
        assert!(parse_probe_output(output, &source).is_err());
        Ok(())
    }

    #[test]
    fn normalizes_with_argument_safe_subprocess_and_preserves_source()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("cours avec espaces; $important.m4a");
        fs::write(&source, b"source-audio-original")?;
        let ffprobe = dir.path().join("fake-ffprobe");
        let ffmpeg = dir.path().join("fake-ffmpeg");
        // Le stub ignore les arguments et renvoie une structure adaptée à la sortie WAV.
        write_executable(
            &ffprobe,
            &format!(
                "#!/bin/sh\nif [ \"$1\" = \"-version\" ]; then echo 'ffprobe version test'; else cat <<'JSON'\n{OUTPUT_PROBE}\nJSON\nfi\n"
            ),
        )?;
        write_executable(
            &ffmpeg,
            "#!/bin/sh\nfor last do :; done\nprintf 'out_time_us=6250000\\nprogress=continue\\n'\nprintf 'RIFF0000WAVE' > \"$last\"\n",
        )?;
        let engine = FfmpegAudioEngine::with_programs(
            ffmpeg.into_os_string(),
            ffprobe.into_os_string(),
            Duration::from_secs(2),
            Duration::from_secs(2),
        );
        let output = dir.path().join("normalized.wav");
        let mut progress_events = Vec::new();
        let result = {
            let mut progress = |event| progress_events.push(event);
            engine.normalize_with_progress(
                &source,
                &output,
                AudioNormalizationOptions::default(),
                &mut progress,
            )?
        };
        assert!(progress_events.iter().any(|event| event.percent == Some(50)));
        assert_eq!(result.codec_name, "pcm_s16le");
        assert_eq!(result.sample_rate_hz, 16_000);
        assert_eq!(result.channels, 1);
        assert_eq!(fs::read(&source)?, b"source-audio-original");
        assert_eq!(fs::read(&output)?, b"RIFF0000WAVE");
        assert!(engine.normalize(&source, &output, AudioNormalizationOptions::default()).is_err());
        Ok(())
    }

    #[test]
    fn ffmpeg_failure_is_reported_and_temporary_output_is_removed()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("lecture.m4a");
        let ffprobe = dir.path().join("fake-ffprobe");
        let ffmpeg = dir.path().join("failing-ffmpeg");
        fs::write(&source, b"source-audio-original")?;
        write_executable(&ffprobe, &format!("#!/bin/sh\ncat <<'JSON'\n{INPUT_PROBE}\nJSON\n"))?;
        write_executable(&ffmpeg, "#!/bin/sh\necho 'conversion fixture failure' >&2\nexit 23\n")?;
        let engine = FfmpegAudioEngine::with_programs(
            ffmpeg.into_os_string(),
            ffprobe.into_os_string(),
            Duration::from_secs(2),
            Duration::from_secs(2),
        );
        let output = dir.path().join("normalized.wav");
        let error = match engine.normalize(&source, &output, AudioNormalizationOptions::default()) {
            Err(error) => error,
            Ok(_) => {
                return Err(std::io::Error::other("la conversion aurait dû échouer").into());
            }
        };
        assert!(error.to_string().contains("conversion fixture failure"));
        assert!(!output.exists());
        assert_eq!(fs::read(&source)?, b"source-audio-original");
        assert!(fs::read_dir(dir.path())?.all(|entry| {
            entry.is_ok_and(|entry| !entry.file_name().to_string_lossy().ends_with(".partial.wav"))
        }));
        Ok(())
    }

    /// Un outil bavard écrit sa vraie erreur en dernier : elle doit figurer dans
    /// le message, avec le code de sortie lisible.
    #[test]
    fn a_chatty_failure_keeps_its_last_line() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("lecture.m4a");
        let ffprobe = dir.path().join("fake-ffprobe");
        let ffmpeg = dir.path().join("chatty-ffmpeg");
        fs::write(&source, b"source-audio-original")?;
        write_executable(&ffprobe, &format!("#!/bin/sh\ncat <<'JSON'\n{INPUT_PROBE}\nJSON\n"))?;
        write_executable(
            &ffmpeg,
            "#!/bin/sh\necho 'ffmpeg version test' >&2\nhead -c 20480 /dev/zero | tr '\\0' 'x' >&2\necho >&2\necho FINAL_ERROR >&2\nexit 23\n",
        )?;
        let engine = FfmpegAudioEngine::with_programs(
            ffmpeg.into_os_string(),
            ffprobe.into_os_string(),
            Duration::from_secs(5),
            Duration::from_secs(5),
        );
        let output = dir.path().join("normalized.wav");
        let Err(error) = engine.normalize(&source, &output, AudioNormalizationOptions::default())
        else {
            return Err(std::io::Error::other("la conversion aurait dû échouer").into());
        };
        let message = error.to_string();
        assert!(message.contains("a terminé avec le code 23"), "{message}");
        assert!(message.contains("ffmpeg version test"), "{message}");
        assert!(message.contains("octets omis"), "{message}");
        assert!(message.trim_end().ends_with("FINAL_ERROR"), "{message}");
        Ok(())
    }

    /// deep-filter écrit sa progression sur stdout : 32 Mio ne font pas échouer
    /// le débruitage.
    #[test]
    fn a_chatty_deep_filter_stdout_does_not_fail() -> Result<(), Box<dyn std::error::Error>> {
        use nemo_core::{DeepFilterSettings, VoiceEnhancement};
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("cours.m4a");
        fs::write(&source, b"source-audio-original")?;
        let quiet = dir.path().join("quiet-deep-filter");
        fake_deep_filter(&quiet, "deep_filter 0.5.6", &dir.path().join("deep-filter.log"), 0)?;
        let deep_filter = dir.path().join("deep-filter");
        write_executable(
            &deep_filter,
            &format!(
                "#!/bin/sh\nif [ \"$1\" != '--version' ]; then head -c 33554432 /dev/zero; fi\nexec '{}' \"$@\"\n",
                quiet.display()
            ),
        )?;
        let (engine, _ffmpeg_log) = deep_filter_engine(dir.path(), &deep_filter)?;
        let options = AudioNormalizationOptions {
            voice_enhancement: Some(VoiceEnhancement::DeepFilter(DeepFilterSettings::default())),
            ..AudioNormalizationOptions::default()
        };
        let output = dir.path().join("normalized.wav");
        engine.normalize(&source, &output, options)?;
        assert_eq!(fs::read(&output)?, b"RIFF0000WAVE");
        Ok(())
    }

    #[test]
    fn ffprobe_emits_liveness_heartbeats_without_fake_percentage()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("lecture.m4a");
        let ffprobe = dir.path().join("slow-ffprobe");
        let ffmpeg = dir.path().join("unused-ffmpeg");
        fs::write(&source, b"audio")?;
        write_executable(
            &ffprobe,
            &format!("#!/bin/sh\nsleep 1.2\ncat <<'JSON'\n{INPUT_PROBE}\nJSON\n"),
        )?;
        write_executable(&ffmpeg, "#!/bin/sh\nexit 0\n")?;
        let engine = FfmpegAudioEngine::with_programs(
            ffmpeg.into_os_string(),
            ffprobe.into_os_string(),
            Duration::from_secs(3),
            Duration::from_secs(3),
        );
        let mut events = Vec::new();
        let inspection = {
            let mut callback = |event| events.push(event);
            engine.inspect_with_progress(&source, &mut callback)?
        };
        assert_eq!(inspection.duration_ms, 12_500);
        assert!(
            events
                .iter()
                .any(|event| event.percent.is_none() && event.message.contains("toujours actif"))
        );
        assert!(events.iter().all(|event| event.percent.is_none()));
        Ok(())
    }

    #[test]
    fn subprocess_timeout_is_reported_and_child_is_stopped()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("lecture.wav");
        let ffprobe = dir.path().join("slow-ffprobe");
        let ffmpeg = dir.path().join("unused-ffmpeg");
        fs::write(&source, b"audio")?;
        write_executable(&ffprobe, "#!/bin/sh\nexec sleep 5\n")?;
        write_executable(&ffmpeg, "#!/bin/sh\nexit 0\n")?;
        let engine = FfmpegAudioEngine::with_programs(
            ffmpeg.into_os_string(),
            ffprobe.into_os_string(),
            Duration::from_millis(50),
            Duration::from_millis(50),
        );
        let error = match engine.inspect(&source) {
            Err(error) => error,
            Ok(_) => {
                return Err(
                    std::io::Error::other("la commande aurait dû dépasser son délai").into()
                );
            }
        };
        assert!(error.to_string().contains("dépassé le délai"));
        Ok(())
    }

    #[test]
    fn rejects_symlink_audio_inputs() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("source.wav");
        let link = dir.path().join("linked.wav");
        fs::write(&source, b"audio")?;
        symlink(&source, &link)?;
        let engine = FfmpegAudioEngine::new();
        assert!(engine.inspect(&link).is_err());
        Ok(())
    }
}
