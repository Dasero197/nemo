//! Implémentation FFmpeg/FFprobe du port AudioEngine.

use nemo_fs::ReadablePath;
use std::{
    ffi::OsString,
    fs::{self, File},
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
    DeepFilterSettings, ExecutionProgress, ProgressCallback, RnnoiseModel, RnnoiseSettings,
    VoiceEnhancement, VoiceEnhancementMethod, VoiceEnhancementTool,
};

use crate::voice_enhancement::{
    DEEP_FILTER_SAMPLE_RATE_HZ, VoiceEnhancementInspection, VoiceEnhancementResourceState,
    deep_filter_arguments, inspect_deep_filter_resources, inspect_rnnoise_models,
    lease_deep_filter, lease_rnnoise_models, rnnoise_model_version, user_resources_root,
    verify_deep_filter, verify_rnnoise_model,
};
use nemo_shutdown::process::{CapturePolicy, HeadTailCapture, failure_message, spawn_capture};
use serde_json::Value;

mod smoke;
pub use smoke::DeepFilterSmokeTest;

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

/// Dossier de travail de repli, à côté de la sortie, quand aucun dossier n'est donné.
const FALLBACK_WORK_DIRECTORY: &str = ".nemo-work";

/// Plafond du délai de l'étape de débruitage, quelle que soit la durée de
/// l'enregistrement : au-delà, un `deep-filter` bloqué ne serait plus détecté.
const DEEP_FILTER_TIMEOUT_CAP: Duration = Duration::from_secs(86_400);

/// Part de la progression (en %) de chaque étape de DeepFilterNet3. Seule la
/// vérification de la sortie, après la dernière étape, émet 100.
const STAGE_CONVERSION: (u8, u8) = (0, 15);
const STAGE_DENOISE_END: u8 = 85;
const STAGE_FINAL: (u8, u8) = (STAGE_DENOISE_END, 99);
/// Les modes sans étapes (FFmpeg seul, RNNoise) occupent toute l'échelle sauf 100.
const STAGE_SINGLE: (u8, u8) = (0, 99);

/// Marge ajoutée à l'estimation d'espace de travail, en pour cent.
const SCRATCH_MARGIN_PERCENT: u128 = 5;

/// Fichiers de travail d'une normalisation : la sortie temporaire et le dossier
/// du groupe qui la contient.
#[derive(Clone, Copy)]
struct WorkFiles<'a> {
    /// Sortie temporaire, publiée à la fin.
    output: &'a Path,
    /// Dossier du groupe de travail, réservé à cette exécution.
    directory: &'a Path,
}

/// Adaptateur audio local fondé sur les binaires système FFmpeg et FFprobe.
#[derive(Debug, Clone)]
pub struct FfmpegAudioEngine {
    ffmpeg_program: OsString,
    ffprobe_program: OsString,
    probe_timeout: Duration,
    normalization_timeout: Duration,
    /// Multiplicateur de la durée de l'enregistrement pour le délai de l'étape
    /// `deep-filter` : une borne prudente, pas une vitesse mesurée.
    deep_filter_timeout_factor: u64,
    /// Magasin de ressources des modèles de débruitage vocal ; absent, celui
    /// de l'utilisateur.
    resources_root: Option<PathBuf>,
    /// Exécutable `deep-filter` imposé ; absent, résolu par `nemo-deps`.
    deep_filter_program: Option<PathBuf>,
    /// Dossier des fichiers de travail (un groupe verrouillé par exécution) ;
    /// absent, un dossier `.nemo-work` à côté de la sortie.
    work_root: Option<PathBuf>,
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
            deep_filter_timeout_factor: nemo_config::defaults()
                .audio
                .deep_filter_timeout_realtime_factor,
            resources_root: None,
            deep_filter_program: None,
            work_root: None,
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
            deep_filter_timeout_factor: nemo_config::defaults()
                .audio
                .deep_filter_timeout_realtime_factor,
            resources_root: None,
            deep_filter_program: None,
            work_root: None,
        }
    }

    /// Fixe le multiplicateur de la durée de l'enregistrement qui sert de délai à
    /// l'étape `deep-filter` (le délai de normalisation reste un plancher).
    #[must_use]
    pub fn with_deep_filter_timeout_factor(mut self, factor: u64) -> Self {
        self.deep_filter_timeout_factor = factor;
        self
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

    /// Range les fichiers de travail d'une normalisation sous ce dossier, dans un
    /// groupe verrouillé par exécution. Une exécution tuée en laisse un, que la
    /// normalisation suivante retire. Sans cet appel, le groupe est créé dans un
    /// dossier `.nemo-work` à côté de la sortie.
    #[must_use]
    pub fn with_work_root(mut self, work_root: impl Into<PathBuf>) -> Self {
        self.work_root = Some(work_root.into());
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

    /// État d'un débruiteur vocal : la seule inspection, partagée par
    /// `nemo deps`, `nemo config audio`, `nemo doctor` et le contrôle avant un
    /// travail. RNNoise n'est `Installed` que si FFmpeg a le filtre `arnndn`
    /// (sondé en premier : sans lui, les modèles ne servent à rien) et que les
    /// six modèles sont intègres.
    pub fn inspect_voice_enhancement(
        &self,
        method: VoiceEnhancementMethod,
    ) -> CoreResult<VoiceEnhancementInspection> {
        let root = self.resources_root()?;
        Ok(match method {
            VoiceEnhancementMethod::Rnnoise => self.inspect_rnnoise(&root, None),
            VoiceEnhancementMethod::DeepFilter => {
                inspect_deep_filter_resources(self.deep_filter_program.as_deref(), &root)
            }
        })
    }

    /// RNNoise : le filtre d'abord, puis les modèles (tous, ou le seul
    /// `model` quand c'est le contrôle d'un travail).
    fn inspect_rnnoise(
        &self,
        root: &Path,
        model: Option<RnnoiseModel>,
    ) -> VoiceEnhancementInspection {
        let mut inspection = inspect_rnnoise_models(root, model);
        let unusable = match self.has_filter("arnndn") {
            Ok(true) => return inspection,
            Ok(false) => "ce FFmpeg n'a pas le filtre arnndn (RNNoise) ; installe un FFmpeg 4.3 \
                          ou plus récent compilé avec ses filtres standard"
                .to_owned(),
            Err(error) => error.to_string(),
        };
        inspection.state = VoiceEnhancementResourceState::Unusable;
        inspection.detail = unusable;
        inspection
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
        work: WorkFiles<'_>,
        options: AudioNormalizationOptions,
        input_duration_ms: u64,
        progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<Option<VoiceEnhancementTool>> {
        let temporary_output = work.output;
        if let Some(settings) = options.voice_enhancement.and_then(VoiceEnhancement::deep_filter) {
            return self.normalize_with_deep_filter(
                input,
                work,
                options,
                settings,
                input_duration_ms,
                progress,
            );
        }
        let rnnoise = options.voice_enhancement.and_then(VoiceEnhancement::rnnoise);
        // Le bail couvre toute l'exécution de FFmpeg : `install` et `remove`
        // refusent de toucher aux modèles pendant qu'il les lit.
        let _rnnoise_lease = match rnnoise {
            Some(_) => lease_rnnoise_models(&self.resources_root()?)?,
            None => None,
        };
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
                            format!("chemin absolu de {} : {error}", path.readable()),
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
        let mut scaled = scaled_progress(progress, STAGE_SINGLE);
        let _output = run_command_with_progress(
            command,
            self.normalization_timeout,
            "ffmpeg",
            "normalize",
            input_duration_ms,
            &mut scaled,
        )?;
        Ok(rnnoise.map(|settings| rnnoise_tool(settings.model)))
    }

    /// DeepFilterNet3 hors de FFmpeg : conversion en 48 kHz, débruitage par
    /// `deep-filter`, puis fin de chaîne du préréglage et format de sortie.
    /// Les fichiers intermédiaires (un cours entier en 48 kHz pèse plusieurs
    /// centaines de Mo) vivent dans `<scratch>/deepfilter`, avec la sortie
    /// temporaire ; le groupe de travail les retire à la fin, réussite ou échec.
    fn normalize_with_deep_filter(
        &self,
        input: &Path,
        work: WorkFiles<'_>,
        options: AudioNormalizationOptions,
        settings: DeepFilterSettings,
        input_duration_ms: u64,
        progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<Option<VoiceEnhancementTool>> {
        let resources_root = self.resources_root()?;
        // Le bail couvre toute la normalisation : `install` et `remove` refusent
        // de toucher la copie pendant qu'elle s'exécute. L'outil est vérifié
        // sous le bail, et c'est celui-là que le résultat déclare.
        let _lease = lease_deep_filter(self.deep_filter_program.as_deref(), &resources_root)?;
        let program = verify_deep_filter(self.deep_filter_program.as_deref(), &resources_root)?;
        let temporary_output = work.output;
        let deep_filter_directory = work.directory.join("deepfilter");
        nemo_fs::create_dir_private(&deep_filter_directory).map_err(|error| {
            external_error(
                "deep-filter",
                "prepare",
                format!(
                    "création du dossier de travail {} : {error}",
                    deep_filter_directory.readable()
                ),
            )
        })?;
        let source = deep_filter_directory.join("source.wav");
        let denoised_directory = deep_filter_directory.join("denoised");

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
            &mut scaled_progress(progress, STAGE_CONVERSION),
        )?;

        let denoise_timeout = deep_filter_stage_timeout(
            self.normalization_timeout,
            input_duration_ms,
            self.deep_filter_timeout_factor,
        );
        progress(ExecutionProgress::percentage(
            STAGE_CONVERSION.1,
            format!("Débruitage DeepFilterNet3 (délai {})", format_timeout(denoise_timeout)),
        ));
        // Le dossier de sortie existe avant l'appel : Nemo ne compte pas sur
        // deep-filter pour le créer.
        nemo_fs::create_dir_private(&denoised_directory).map_err(|error| {
            external_error(
                "deep-filter",
                "denoise",
                format!("création de {} : {error}", denoised_directory.readable()),
            )
        })?;
        let mut command = Command::new(&program.program);
        command
            .args(deep_filter_arguments(settings))
            .arg("-o")
            .arg(&denoised_directory)
            .arg(&source);
        // deep-filter écrit sa progression sur stdout : son volume ne doit jamais
        // faire échouer le débruitage.
        let output = run_command_with_activity(
            command,
            denoise_timeout,
            "deep-filter",
            "denoise",
            CapturePolicy::Discard { keep_tail: DISCARDED_STDOUT_TAIL_BYTES },
            progress,
        )?;
        // `deep-filter` écrit le fichier débruité sous le même nom dans le dossier de sortie.
        let denoised = denoised_directory.join("source.wav");
        ensure_deep_filter_output(&denoised, &denoised_directory, &output.stderr)?;

        progress(ExecutionProgress::percentage(
            STAGE_DENOISE_END,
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
            &mut scaled_progress(progress, STAGE_FINAL),
        )?;
        Ok(Some(program.tool()))
    }
}

/// Outil consigné pour un débruitage RNNoise avec ce modèle.
fn rnnoise_tool(model: RnnoiseModel) -> VoiceEnhancementTool {
    VoiceEnhancementTool {
        name: "rnnoise (ffmpeg arnndn)".to_owned(),
        version: rnnoise_model_version(model),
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
                let inspection =
                    self.inspect_rnnoise(&self.resources_root()?, Some(settings.model));
                match inspection.state {
                    VoiceEnhancementResourceState::Installed => {}
                    VoiceEnhancementResourceState::Unusable => {
                        return Err(external_error("ffmpeg", "rnnoise", inspection.detail));
                    }
                    VoiceEnhancementResourceState::Missing
                    | VoiceEnhancementResourceState::Damaged => {
                        return Err(CoreError::Conflict(inspection.detail));
                    }
                }
                progress(ExecutionProgress::activity("Débruitage RNNoise prêt"));
                Ok(rnnoise_tool(settings.model))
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
                Ok(program.tool())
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
                    format!("la destination existe déjà : {}", output.readable()),
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(external_error(
                    "ffmpeg",
                    "normalize",
                    format!("vérification de la destination {} : {error}", output.readable()),
                ));
            }
        }

        // Le travail vit dans un groupe verrouillé : s'il est tué, le groupe reste
        // sans propriétaire et la prochaine normalisation le retire.
        let work_root =
            self.work_root.clone().unwrap_or_else(|| parent.join(FALLBACK_WORK_DIRECTORY));
        let swept = nemo_fs::scratch::sweep(&work_root, nemo_fs::scratch::UNLOCKED_GROUP_MIN_AGE);
        if swept.removed > 0 {
            tracing::info!(
                groups = swept.removed,
                bytes = swept.bytes,
                "dossiers de travail audio abandonnés retirés"
            );
        }
        if options.voice_enhancement.and_then(VoiceEnhancement::deep_filter).is_some() {
            ensure_scratch_space(
                &work_root,
                deep_filter_scratch_estimate_bytes(
                    input_info.duration_ms,
                    options.channels,
                    options.sample_rate_hz,
                ),
            )?;
        }
        let group = nemo_fs::scratch::ScratchGroup::create(&work_root)
            .map_err(|error| work_directory_error(&work_root, &error))?;
        let temporary_output = group.path().join("output.partial.wav");
        nemo_fs::private_create_new().open(&temporary_output).map_err(|error| {
            external_error(
                "ffmpeg",
                "prepare_output",
                format!("création du fichier temporaire : {error}"),
            )
        })?;

        let conversion_result = (|| {
            let voice_enhancement_tool = self.normalize_to_temp(
                input,
                WorkFiles { output: &temporary_output, directory: group.path() },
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
                    format!("publication de {} : {error}", output.readable()),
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
                voice_enhancement_tool,
            })
        })();

        // Le groupe retire la sortie temporaire et les fichiers de DeepFilterNet,
        // réussite ou échec.
        drop(group);
        if self.work_root.is_none() {
            // Dossier de repli : ne laisse rien à côté de la sortie s'il est vide.
            let _remove_fallback_root = fs::remove_dir(&work_root);
        }
        if conversion_result.is_ok() {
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
        external_error("ffprobe", operation, format!("accès à {} : {error}", path.readable()))
    })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(external_error(
            "ffprobe",
            operation,
            format!("la source n'est pas un fichier régulier : {}", path.readable()),
        ));
    }
    if metadata.len() == 0 {
        return Err(external_error(
            "ffprobe",
            operation,
            format!("le fichier audio est vide : {}", path.readable()),
        ));
    }
    Ok(())
}

/// Le fichier que `deep-filter` devait écrire existe, est régulier et non vide.
/// Sinon, l'erreur nomme deep-filter et cite la fin de son stderr : l'outil a pu
/// terminer avec succès sans rien produire.
fn ensure_deep_filter_output(denoised: &Path, directory: &Path, stderr: &[u8]) -> CoreResult<()> {
    let problem = match fs::symlink_metadata(denoised) {
        Ok(metadata) if metadata.is_file() && metadata.len() > 0 => return Ok(()),
        Ok(metadata) if metadata.is_file() => {
            format!("deep-filter a produit un fichier vide : {}", denoised.readable())
        }
        Ok(_) => {
            format!("deep-filter n'a pas produit de fichier régulier : {}", denoised.readable())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            format!("deep-filter n'a produit aucun fichier dans {}", directory.readable())
        }
        Err(error) => format!("accès à {} : {error}", denoised.readable()),
    };
    let detail = stderr_tail(stderr);
    let message = if detail.is_empty() {
        format!("{problem} (stderr vide)")
    } else {
        format!("{problem} ; fin de son stderr : {detail}")
    };
    Err(external_error("deep-filter", "denoise", message))
}

/// Fin lisible d'un stderr, bornée en caractères.
fn stderr_tail(stderr: &[u8]) -> String {
    const MAX_CHARS: usize = 400;
    let text = String::from_utf8_lossy(stderr);
    let text = text.trim();
    let count = text.chars().count();
    if count <= MAX_CHARS {
        return text.to_owned();
    }
    let tail: String = text.chars().skip(count - MAX_CHARS).collect();
    format!("…{tail}")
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
            format!("répertoire de destination {} : {error}", parent.readable()),
        )
    })?;
    if !metadata.is_dir() {
        return Err(external_error(
            "ffmpeg",
            "normalize",
            format!("la destination n'est pas un répertoire : {}", parent.readable()),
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
            format!("lecture des métadonnées de {} : {error}", input.readable()),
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

/// Rapporte la progression d'une étape dans la tranche `(from, to)` de
/// l'échelle globale ; un événement sans pourcentage passe tel quel.
fn scaled_progress<'a>(
    progress: &'a mut ProgressCallback<'_>,
    (from, to): (u8, u8),
) -> impl FnMut(ExecutionProgress) + 'a {
    move |mut event: ExecutionProgress| {
        if let Some(percent) = event.percent {
            let span = u16::from(to.saturating_sub(from));
            let scaled = u16::from(from) + u16::from(percent.min(100)) * span / 100;
            event.percent = Some(u8::try_from(scaled).unwrap_or(to));
        }
        progress(event);
    }
}

/// Délai de l'étape `deep-filter` : le plus grand du délai de normalisation et de
/// la durée de l'enregistrement multipliée par `factor`, plafonné à 24 h sans
/// jamais descendre sous le délai configuré. Le facteur livré est une borne
/// prudente, pas une vitesse mesurée.
fn deep_filter_stage_timeout(base: Duration, duration_ms: u64, factor: u64) -> Duration {
    let scaled_ms = u128::from(duration_ms).saturating_mul(u128::from(factor));
    let scaled_seconds = scaled_ms.div_ceil(1_000);
    let scaled = Duration::from_secs(u64::try_from(scaled_seconds).unwrap_or(u64::MAX));
    base.max(scaled.min(DEEP_FILTER_TIMEOUT_CAP))
}

fn format_timeout(timeout: Duration) -> String {
    let minutes = timeout.as_secs().div_ceil(60);
    match (minutes / 60, minutes % 60) {
        (0..=1, _) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, rest) => format!("{hours} h {rest} min"),
    }
}

/// Octets de travail d'un débruitage DeepFilterNet3 : `source.wav` et sa version
/// débruitée (WAV 16 bits à 48 kHz chacune, environ 345 Mo par heure et par
/// canal), la sortie temporaire, plus une marge. Hypothèse : `deep-filter` écrit
/// en 16 bits comme son entrée ; à revérifier avec une mesure.
fn deep_filter_scratch_estimate_bytes(
    duration_ms: u64,
    channels: u16,
    output_sample_rate_hz: u32,
) -> u64 {
    let bytes_per_second = |rate_hz: u32| u128::from(rate_hz) * 2 * u128::from(channels);
    let per_second =
        2 * bytes_per_second(DEEP_FILTER_SAMPLE_RATE_HZ) + bytes_per_second(output_sample_rate_hz);
    let total = u128::from(duration_ms).saturating_mul(per_second) / 1_000;
    let with_margin = total.saturating_add(total * SCRATCH_MARGIN_PERCENT / 100);
    u64::try_from(with_margin).unwrap_or(u64::MAX)
}

/// Refuse la normalisation si le volume du dossier de travail n'a pas la place
/// pour les fichiers intermédiaires.
fn ensure_scratch_space(work_root: &Path, required_bytes: u64) -> CoreResult<()> {
    let available = nemo_fs::available_space_near(work_root).map_err(|error| {
        external_error(
            "deep-filter",
            "scratch_space",
            format!("lecture de l'espace libre près de {} : {error}", work_root.readable()),
        )
    })?;
    check_scratch_space(work_root, required_bytes, available)
}

fn check_scratch_space(
    work_root: &Path,
    required_bytes: u64,
    available_bytes: u64,
) -> CoreResult<()> {
    if required_bytes <= available_bytes {
        return Ok(());
    }
    let gigabytes = |bytes: u64| format!("{:.1}", bytes as f64 / 1_000_000_000.0).replace('.', ",");
    Err(external_error(
        "deep-filter",
        "scratch_space",
        format!(
            "espace disque insuffisant dans {} : il faut environ {} Go libres et {} Go \
             le sont ; libère de l'espace sur ce volume ou choisis un autre débruiteur : \
             `--voice-enhancement rnnoise` pour cette commande, ou \
             `nemo config audio voice-enhancement set rnnoise` pour tous les audios",
            work_root.readable(),
            gigabytes(required_bytes),
            gigabytes(available_bytes),
        ),
    ))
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
            guard.terminate();
            let _wait_result = child.wait();
            return Err(external_error(component, operation, "flux stdout indisponible"));
        }
    };
    let stderr = match child.stderr.take() {
        Some(stderr) => stderr,
        None => {
            guard.terminate();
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
            let cause = if job_cancelled && !shutdown.is_requested() {
                "traitement annulé"
            } else {
                "arrêt demandé"
            };
            return Err(external_error(
                component,
                operation,
                format!("{cause} : {program} interrompu"),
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
                guard.terminate();
                break child.wait().map_err(|error| {
                    external_error(
                        component,
                        operation,
                        format!("arrêt après délai dépassé : {error}"),
                    )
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
                    component,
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
            return Err(external_error(
                component,
                operation,
                format!("arrêt demandé : {program} interrompu"),
            ));
        }
        nemo_shutdown::process::ReaderWait::TimedOut
        | nemo_shutdown::process::ReaderWait::Abandoned => {
            return Err(external_error(
                component,
                operation,
                format!("un processus lancé par {program} garde sa sortie ouverte après sa fin"),
            ));
        }
    }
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
            format!("{:.1} s", timeout.as_secs_f64()).replace('.', ",")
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

/// Message de l'échec de création du dossier de travail audio : il nomme le
/// dossier, la cause en français et la correction, sans nom d'étape interne.
fn work_directory_error(work_root: &Path, error: &io::Error) -> CoreError {
    let cause = nemo_fs::io_cause(error);
    CoreError::Conflict(format!(
        "le dossier de travail audio {} n'est pas utilisable ({cause}) ; rends-le accessible en écriture à ton compte (`chmod u+rwx <dossier>`), puis relance la normalisation ; `nemo doctor` vérifie ce dossier",
        work_root.readable()
    ))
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

    use super::DeepFilterSmokeTest;

    use super::{
        DEEP_FILTER_TIMEOUT_CAP, FfmpegAudioEngine, VoiceStage, check_scratch_space,
        deep_filter_scratch_estimate_bytes, deep_filter_stage_timeout, format_timeout,
        parse_duration_ms, parse_ffmpeg_progress, parse_probe_output, scaled_progress,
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

    #[test]
    fn a_descendant_holding_the_pipes_does_not_hang_the_call()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let tool = dir.path().join("fake-ffmpeg");
        // Le descendant hérite de stdout et stderr puis survit à l'outil.
        write_executable(&tool, "#!/bin/sh\nsleep 30 &\necho ok\n")?;
        let started = std::time::Instant::now();
        let outcome = super::run_command(
            std::process::Command::new(&tool),
            Duration::from_secs(60),
            "ffmpeg",
            "t",
        );
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "l'attente des flux doit être bornée, pas suivre le descendant (30 s)"
        );
        outcome?;
        Ok(())
    }

    #[test]
    fn a_timeout_ends_the_whole_group_without_waiting_for_the_grace()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let tool = dir.path().join("fake-ffmpeg");
        // Un descendant tient les flux ouverts pendant que l'outil dépasse son délai.
        write_executable(&tool, "#!/bin/sh\nsleep 30 &\nsleep 30\n")?;
        let started = std::time::Instant::now();
        let outcome = super::run_command(
            std::process::Command::new(&tool),
            Duration::from_millis(300),
            "ffmpeg",
            "t",
        );
        assert!(
            started.elapsed() < Duration::from_millis(1800),
            "tout le groupe doit être terminé au délai, sans attendre la grâce des flux"
        );
        assert!(outcome.is_err());
        Ok(())
    }

    #[test]
    fn a_cancelled_job_stops_ffmpeg_at_once() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let tool = dir.path().join("fake-ffmpeg");
        write_executable(&tool, "#!/bin/sh\nexec sleep 30\n")?;
        // `nemo jobs cancel` est constaté par la surveillance du job.
        let _watch = nemo_shutdown::task::watch(Duration::from_millis(20), || true);
        let started = std::time::Instant::now();
        let outcome = super::run_command(
            std::process::Command::new(&tool),
            Duration::from_secs(60),
            "ffmpeg",
            "t",
        );
        assert!(started.elapsed() < Duration::from_secs(10), "FFmpeg doit être arrêté");
        let message = outcome.err().ok_or("FFmpeg annulé doit échouer")?.to_string();
        assert!(message.contains("traitement annulé"), "{message}");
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
    fn rnnoise_inspection_probes_the_filter_first_and_agrees_with_the_preflight()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::voice_enhancement::{RNNOISE_INSTALL_COMMAND, VoiceEnhancementResourceState};
        use nemo_core::{RnnoiseSettings, VoiceEnhancement, VoiceEnhancementMethod};
        let dir = tempfile::tempdir()?;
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
        let enhancement = VoiceEnhancement::Rnnoise(RnnoiseSettings::default());
        let rnnoise = VoiceEnhancementMethod::Rnnoise;

        let without_filter = dir.path().join("ffmpeg-sans-arnndn");
        write_executable(&without_filter, "#!/bin/sh\necho ' TS afftdn A->A Denoise.'\n")?;
        let with_filter = dir.path().join("ffmpeg-avec-arnndn");
        write_executable(&with_filter, "#!/bin/sh\necho ' TS arnndn A->A RNN.'\n")?;
        let absent = dir.path().join("absent").join("ffmpeg");

        // Filtre d'abord : sans lui, les modèles (absents ici) ne comptent pas.
        for ffmpeg in [&without_filter, &absent] {
            let inspection = engine(ffmpeg).inspect_voice_enhancement(rnnoise)?;
            assert_eq!(inspection.state, VoiceEnhancementResourceState::Unusable);
            let preflight = engine(ffmpeg).check_voice_enhancement(enhancement, &mut no_progress);
            assert!(preflight.is_err());
        }
        let inspection = engine(&without_filter).inspect_voice_enhancement(rnnoise)?;
        assert!(inspection.detail.contains("arnndn"), "{}", inspection.detail);

        // Le filtre est là : l'état dépend des modèles.
        let inspection = engine(&with_filter).inspect_voice_enhancement(rnnoise)?;
        assert_eq!(inspection.state, VoiceEnhancementResourceState::Missing);
        assert!(inspection.detail.contains(RNNOISE_INSTALL_COMMAND));
        assert!(
            engine(&with_filter).check_voice_enhancement(enhancement, &mut no_progress).is_err()
        );

        let models =
            crate::voice_enhancement::rnnoise_models_directory(&dir.path().join("resources"));
        fs::create_dir_all(&models)?;
        fs::write(models.join("std.rnnn"), b"altere")?;
        // Sans reçu d'installation, le dossier se lit « absent » ; avec lui, altéré.
        let inspection = engine(&with_filter).inspect_voice_enhancement(rnnoise)?;
        assert_eq!(inspection.state, VoiceEnhancementResourceState::Missing);
        crate::voice_enhancement::mark_models_managed(&dir.path().join("resources"))?;
        let inspection = engine(&with_filter).inspect_voice_enhancement(rnnoise)?;
        assert_eq!(inspection.state, VoiceEnhancementResourceState::Damaged);
        let error = engine(&with_filter)
            .check_voice_enhancement(enhancement, &mut no_progress)
            .err()
            .ok_or("un modèle altéré doit être refusé")?;
        assert!(error.to_string().contains(RNNOISE_INSTALL_COMMAND), "{error}");
        assert!(!error.to_string().contains("conflit : conflit"), "{error}");
        Ok(())
    }

    #[test]
    fn deep_filter_inspection_maps_the_program_state() -> Result<(), Box<dyn std::error::Error>> {
        use crate::voice_enhancement::{
            DEEP_FILTER_INSTALL_COMMAND, VoiceEnhancementResourceState,
        };
        use nemo_core::VoiceEnhancementMethod;
        let dir = tempfile::tempdir()?;
        let log = dir.path().join("df.log");
        let method = VoiceEnhancementMethod::DeepFilter;

        let absent = dir.path().join("absent").join("deep-filter");
        let (engine, _log) = deep_filter_engine(dir.path(), &absent)?;
        let inspection = engine.inspect_voice_enhancement(method)?;
        assert_eq!(inspection.state, VoiceEnhancementResourceState::Unusable);
        assert!(inspection.detail.contains(DEEP_FILTER_INSTALL_COMMAND), "{}", inspection.detail);

        let old = dir.path().join("deep-filter-ancien");
        fake_deep_filter(&old, "deep_filter 0.5.5", &log, 0)?;
        let (engine, _log) = deep_filter_engine(dir.path(), &old)?;
        assert_eq!(
            engine.inspect_voice_enhancement(method)?.state,
            VoiceEnhancementResourceState::Unusable,
            "un deep-filter trop ancien n'est pas altéré : Nemo n'a rien modifié"
        );

        let current = dir.path().join("deep-filter");
        fake_deep_filter(&current, "deep_filter 0.5.6", &log, 0)?;
        let (engine, _log) = deep_filter_engine(dir.path(), &current)?;
        let inspection = engine.inspect_voice_enhancement(method)?;
        assert_eq!(inspection.state, VoiceEnhancementResourceState::Installed);
        assert_eq!(inspection.source, "deep_filter 0.5.6 (chemin imposé, non épinglé)");
        assert!(!inspection.pinned);
        assert!(
            inspection
                .detail
                .contains(crate::voice_enhancement::DEEP_FILTER_INSTALL_MANAGED_COMMAND),
            "{}",
            inspection.detail
        );
        assert_eq!(inspection.directory, dir.path());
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
    /// fichier d'entrée sous le même nom dans le dossier `-o`, qui doit déjà
    /// exister (le vrai outil n'est pas tenu de le créer).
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
                 if [ ! -d \"$out\" ]; then echo \"dossier de sortie absent : $out\" >&2; exit 9; fi\n\
                 cp \"$last\" \"$out/$(basename \"$last\")\"\n",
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

    /// La branche RNNoise de la normalisation : FFmpeg tourne dans le dossier
    /// des modèles, entrée et sortie en chemins absolus, le filtre cite le modèle
    /// par son nom, et l'outil déclaré est celui du préflight.
    #[test]
    fn rnnoise_normalization_runs_in_the_models_directory_with_absolute_paths()
    -> Result<(), Box<dyn std::error::Error>> {
        use nemo_core::{RnnoiseSettings, VoiceEnhancement};
        let dir = tempfile::tempdir()?;
        let resources = dir.path().join("resources");
        crate::voice_enhancement::pin_fake_models(&resources)?;
        let source = dir.path().join("cours.m4a");
        fs::write(&source, b"source-audio-original")?;
        let ffprobe = dir.path().join("fake-ffprobe");
        write_executable(&ffprobe, &format!("#!/bin/sh\ncat <<'JSON'\n{OUTPUT_PROBE}\nJSON\n"))?;
        let ffmpeg = dir.path().join("fake-ffmpeg");
        let ffmpeg_log = dir.path().join("ffmpeg.log");
        write_executable(
            &ffmpeg,
            &format!(
                "#!/bin/sh\ncase \"$*\" in *-filters*) echo ' TS arnndn A->A RNN.'; exit 0;; esac\n\
                 echo \"$PWD|$*\" >> '{}'\nfor last do :; done\n\
                 printf 'RIFF0000WAVE' > \"$last\"\n",
                ffmpeg_log.display()
            ),
        )?;
        let engine = FfmpegAudioEngine::with_programs(
            ffmpeg.into_os_string(),
            ffprobe.into_os_string(),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .with_resources_root(&resources);
        let enhancement = VoiceEnhancement::Rnnoise(RnnoiseSettings::default());
        let options = AudioNormalizationOptions {
            voice_enhancement: Some(enhancement),
            ..AudioNormalizationOptions::default()
        };
        let mut no_progress = |_event: nemo_core::ExecutionProgress| {};
        let preflight = engine.check_voice_enhancement(enhancement, &mut no_progress)?;

        let output = dir.path().join("normalized.wav");
        let result = engine.normalize(&source, &output, options)?;

        assert_eq!(result.voice_enhancement_tool, Some(preflight));
        assert_eq!(fs::read(&output)?, b"RIFF0000WAVE");
        let log = fs::read_to_string(&ffmpeg_log)?;
        let call = log.lines().last().ok_or("FFmpeg n'a pas été lancé")?;
        let (current_dir, arguments) = call.split_once('|').ok_or("journal mal formé")?;
        let models =
            fs::canonicalize(crate::voice_enhancement::rnnoise_models_directory(&resources))?;
        assert_eq!(fs::canonicalize(current_dir)?, models, "{call}");
        let words = arguments.split(' ').collect::<Vec<_>>();
        let input_argument = words
            .iter()
            .position(|word| *word == "-i")
            .and_then(|index| words.get(index + 1))
            .ok_or("-i absent")?;
        assert!(Path::new(input_argument).is_absolute(), "{call}");
        assert!(input_argument.ends_with("cours.m4a"), "{call}");
        let output_argument = words.last().ok_or("sortie absente")?;
        assert!(Path::new(output_argument).is_absolute(), "{call}");
        assert!(
            output_argument.contains(".nemo-") || output_argument.contains("partial"),
            "{call}"
        );
        assert!(arguments.contains("arnndn=m=sh.rnnn"), "{call}");
        Ok(())
    }

    /// Une installation ou un retrait en cours tient le verrou exclusif des
    /// modèles : la normalisation RNNoise échoue tout de suite, sans lancer FFmpeg.
    #[test]
    fn rnnoise_normalization_refuses_models_being_installed_or_removed()
    -> Result<(), Box<dyn std::error::Error>> {
        use nemo_core::{RnnoiseSettings, VoiceEnhancement};
        let dir = tempfile::tempdir()?;
        let resources = dir.path().join("resources");
        crate::voice_enhancement::pin_fake_models(&resources)?;
        let source = dir.path().join("cours.m4a");
        fs::write(&source, b"source-audio-original")?;
        let ffprobe = dir.path().join("fake-ffprobe");
        write_executable(&ffprobe, &format!("#!/bin/sh\ncat <<'JSON'\n{OUTPUT_PROBE}\nJSON\n"))?;
        let ffmpeg = dir.path().join("fake-ffmpeg");
        let ffmpeg_log = dir.path().join("ffmpeg.log");
        write_executable(
            &ffmpeg,
            &format!("#!/bin/sh\necho \"$*\" >> '{}'\n", ffmpeg_log.display()),
        )?;
        let engine = FfmpegAudioEngine::with_programs(
            ffmpeg.into_os_string(),
            ffprobe.into_os_string(),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .with_resources_root(&resources);
        let options = AudioNormalizationOptions {
            voice_enhancement: Some(VoiceEnhancement::Rnnoise(RnnoiseSettings::default())),
            ..AudioNormalizationOptions::default()
        };
        let store = nemo_deps::ResourceStore::new(resources.clone());
        let key = nemo_deps::ResourceKey::new(crate::voice_enhancement::RNNOISE_STORE_KEY)?;
        let held = store.lock(&key)?;
        let output = dir.path().join("normalized.wav");
        let refused = engine.normalize(&source, &output, options).err();
        assert!(matches!(refused, Some(nemo_core::CoreError::Conflict(_))), "{refused:?}");
        assert!(!ffmpeg_log.exists(), "FFmpeg ne devait pas être lancé");
        drop(held);
        Ok(())
    }

    /// Ligne de journal d'un faux outil : les chemins qu'elle contient portent des
    /// identifiants aléatoires, qui peuvent contenir « -af » ou « -ar ». On compare donc
    /// des arguments entiers, jamais des morceaux de texte.
    fn has_argument(line: &str, argument: &str) -> bool {
        line.split_whitespace().any(|candidate| candidate == argument)
    }

    fn has_argument_pair(line: &str, option: &str, value: &str) -> bool {
        let arguments = line.split_whitespace().collect::<Vec<_>>();
        arguments.windows(2).any(|pair| pair == [option, value])
    }

    #[test]
    fn a_log_line_is_searched_by_whole_arguments_not_by_text_fragments() {
        let line = "-i /tmp/x/01a2-afe7/cours.m4a -ar 48000 /tmp/x/01a2-afe7/source.wav";
        assert!(line.contains("-af"), "le chemin d'un identifiant contient « -af »");
        assert!(!has_argument(line, "-af"));
        assert!(has_argument(line, "-ar"));
        assert!(has_argument_pair(line, "-ar", "48000"));
        assert!(!has_argument_pair(line, "-ar", "16000"));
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
        assert!(
            has_argument_pair(to_48k, "-ar", "48000") && !has_argument(to_48k, "-af"),
            "{to_48k}"
        );
        assert!(to_48k.ends_with("/source.wav"), "{to_48k}");
        assert!(end.contains("/denoised/source.wav -map"), "{end}");
        assert!(has_argument_pair(end, "-ar", "16000"), "{end}");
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
            .filter(|name| name.starts_with(".nemo-"))
            .collect::<Vec<_>>();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        Ok(())
    }

    const SMOKE_PROBE: &str = r#"{
        "streams": [{
            "index": 0, "codec_name": "pcm_s16le", "sample_rate": "48000",
            "channels": 1, "channel_layout": "mono", "sample_fmt": "s16"
        }],
        "format": {"format_name": "wav", "duration": "1.000000"}
    }"#;

    /// FFmpeg qui écrit le silence demandé et FFprobe qui répond `probe`.
    fn smoke_engine(
        dir: &Path,
        probe: &str,
    ) -> Result<(FfmpegAudioEngine, std::path::PathBuf), Box<dyn std::error::Error>> {
        let ffmpeg = dir.join("fake-ffmpeg");
        let ffprobe = dir.join("fake-ffprobe");
        let ffmpeg_log = dir.join("ffmpeg.log");
        write_executable(
            &ffmpeg,
            &format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\nfor last do :; done\nprintf 'RIFF0000WAVE' > \"$last\"\n",
                ffmpeg_log.display()
            ),
        )?;
        write_executable(&ffprobe, &format!("#!/bin/sh\ncat <<'JSON'\n{probe}\nJSON\n"))?;
        let engine = FfmpegAudioEngine::with_programs(
            ffmpeg.into_os_string(),
            ffprobe.into_os_string(),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .with_resources_root(dir.join("resources"));
        Ok((engine, ffmpeg_log))
    }

    #[test]
    fn deep_filter_smoke_test_passes_with_a_working_binary()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let deep_filter = dir.path().join("deep-filter");
        let log = dir.path().join("deep-filter.log");
        fake_deep_filter(&deep_filter, "deep_filter 0.5.6", &log, 0)?;
        let (engine, ffmpeg_log) = smoke_engine(dir.path(), SMOKE_PROBE)?;

        assert_eq!(engine.smoke_test_deep_filter(&deep_filter)?, DeepFilterSmokeTest::Passed);

        let ffmpeg_call = fs::read_to_string(&ffmpeg_log)?;
        assert!(ffmpeg_call.contains("anullsrc=r=48000:cl=mono"), "{ffmpeg_call}");
        assert!(ffmpeg_call.contains("-t 1"), "{ffmpeg_call}");
        let call = fs::read_to_string(&log)?;
        assert!(call.starts_with("-D -a 6 -o "), "{call}");
        assert!(call.trim_end().ends_with("/silence.wav"), "{call}");
        let resources = dir.path().join("resources");
        assert!(!resources.join(".smoke").exists(), "le dossier de travail est retiré");
        Ok(())
    }

    #[test]
    fn deep_filter_smoke_test_failure_carries_the_stderr_and_cleans_up()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let deep_filter = dir.path().join("deep-filter");
        fake_deep_filter(&deep_filter, "deep_filter 0.5.6", &dir.path().join("log"), 1)?;
        let (engine, _) = smoke_engine(dir.path(), SMOKE_PROBE)?;

        let error = engine.smoke_test_deep_filter(&deep_filter).err().map(|e| e.to_string());

        let error = error.ok_or("le test devait échouer")?;
        assert!(error.contains("échec du débruitage"), "{error}");
        assert!(!dir.path().join("resources/.smoke").exists());
        Ok(())
    }

    #[test]
    fn deep_filter_smoke_test_rejects_an_empty_output() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let deep_filter = dir.path().join("deep-filter");
        write_executable(&deep_filter, "#!/bin/sh\nexit 0\n")?;
        let (engine, _) = smoke_engine(dir.path(), SMOKE_PROBE)?;

        let error = engine.smoke_test_deep_filter(&deep_filter).err().map(|e| e.to_string());

        let error = error.ok_or("une sortie absente doit échouer")?;
        assert!(error.contains("n'a produit aucun fichier"), "{error}");
        Ok(())
    }

    #[test]
    fn deep_filter_smoke_test_rejects_another_sample_rate() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = tempfile::tempdir()?;
        let deep_filter = dir.path().join("deep-filter");
        fake_deep_filter(&deep_filter, "deep_filter 0.5.6", &dir.path().join("log"), 0)?;
        let (engine, _) = smoke_engine(dir.path(), &SMOKE_PROBE.replace("48000", "16000"))?;

        let error = engine.smoke_test_deep_filter(&deep_filter).err().map(|e| e.to_string());

        assert!(error.ok_or("une autre fréquence doit échouer")?.contains("48000 Hz"));
        Ok(())
    }

    #[test]
    fn deep_filter_smoke_test_is_skipped_when_ffmpeg_is_missing()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let deep_filter = dir.path().join("deep-filter");
        fake_deep_filter(&deep_filter, "deep_filter 0.5.6", &dir.path().join("log"), 0)?;
        let engine = FfmpegAudioEngine::with_programs(
            dir.path().join("absent-ffmpeg").into_os_string(),
            dir.path().join("absent-ffprobe").into_os_string(),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .with_resources_root(dir.path().join("resources"));

        let outcome = engine.smoke_test_deep_filter(&deep_filter)?;

        assert!(
            matches!(outcome, DeepFilterSmokeTest::Skipped(reason) if reason.contains("ffmpeg"))
        );
        assert!(!dir.path().join("deep-filter.log").exists(), "deep-filter n'est pas lancé");
        Ok(())
    }

    #[test]
    fn deep_filter_smoke_test_ignores_a_chatty_stdout() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let deep_filter = dir.path().join("deep-filter");
        write_executable(
            &deep_filter,
            "#!/bin/sh\nout=''; previous=''\nfor argument do\n\
             if [ \"$previous\" = '-o' ]; then out=\"$argument\"; fi\n\
             previous=\"$argument\"; last=\"$argument\"\ndone\n\
             head -c 33554432 /dev/zero | tr '\\0' 'x'\n\
             cp \"$last\" \"$out/$(basename \"$last\")\"\n",
        )?;
        let (engine, _) = smoke_engine(dir.path(), SMOKE_PROBE)?;

        assert_eq!(engine.smoke_test_deep_filter(&deep_filter)?, DeepFilterSmokeTest::Passed);
        Ok(())
    }

    /// Le test tourne pendant que l'installation tient le verrou exclusif de la
    /// ressource : il ne doit jamais prendre le bail partagé de deep-filter.
    #[test]
    fn deep_filter_smoke_test_runs_while_the_resource_lock_is_held()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let resources = dir.path().join("resources");
        let store = nemo_deps::ResourceStore::new(&resources);
        let key = nemo_deps::ResourceId::DeepFilter;
        let _exclusive = store.lock(&nemo_deps::resource_key(key))?;
        let deep_filter = dir.path().join("deep-filter");
        fake_deep_filter(&deep_filter, "deep_filter 0.5.6", &dir.path().join("log"), 0)?;
        let (engine, _) = smoke_engine(dir.path(), SMOKE_PROBE)?;

        assert_eq!(engine.smoke_test_deep_filter(&deep_filter)?, DeepFilterSmokeTest::Passed);
        Ok(())
    }

    fn deep_filter_options() -> AudioNormalizationOptions {
        use nemo_core::{DeepFilterSettings, VoiceEnhancement};
        AudioNormalizationOptions {
            enhancement: AudioEnhancementPreset::LectureRoom,
            voice_enhancement: Some(VoiceEnhancement::DeepFilter(DeepFilterSettings::default())),
            ..AudioNormalizationOptions::default()
        }
    }

    #[test]
    fn deep_filter_stage_timeout_scales_with_duration_and_is_bounded() {
        let base = Duration::from_secs(7_200);
        let hour_ms = 3_600_000;
        assert_eq!(deep_filter_stage_timeout(base, hour_ms, 2), base);
        assert_eq!(deep_filter_stage_timeout(base, 10 * hour_ms, 2), Duration::from_secs(72_000));
        assert_eq!(deep_filter_stage_timeout(base, 100 * hour_ms, 100), DEEP_FILTER_TIMEOUT_CAP);
        assert_eq!(
            deep_filter_stage_timeout(Duration::from_secs(5), 1_000, 1),
            Duration::from_secs(5)
        );
        let above_cap = Duration::from_secs(90_000);
        assert_eq!(deep_filter_stage_timeout(above_cap, 100 * hour_ms, 100), above_cap);
        assert_eq!(deep_filter_stage_timeout(base, u64::MAX, 100), DEEP_FILTER_TIMEOUT_CAP);
    }

    #[test]
    fn deep_filter_scratch_estimate_matches_the_documented_cost() {
        let hour_ms = 3_600_000;
        let mono = deep_filter_scratch_estimate_bytes(hour_ms, 1, 16_000);
        // 2 x 345,6 Mo (48 kHz) + 115,2 Mo (16 kHz), marge de 5 % comprise.
        let expected = (2.0 * 345_600_000.0 + 115_200_000.0) * 1.05;
        assert!((mono as f64 - expected).abs() < expected * 0.01, "{mono}");
        assert_eq!(deep_filter_scratch_estimate_bytes(hour_ms, 2, 16_000), mono * 2);
        assert_eq!(deep_filter_scratch_estimate_bytes(u64::MAX, 8, 192_000), {
            let per_second = (2 * 48_000 + 192_000) as u128 * 2 * 8;
            let total = u128::from(u64::MAX) * per_second / 1_000;
            u64::try_from(total + total * 5 / 100).unwrap_or(u64::MAX)
        });
    }

    #[test]
    fn the_announced_timeout_never_exceeds_the_real_one_by_more_than_a_minute() {
        assert_eq!(format_timeout(Duration::from_secs(90)), "2 min");
        assert_eq!(format_timeout(Duration::from_secs(7_140)), "119 min");
        assert_eq!(format_timeout(Duration::from_secs(7_200)), "2 h");
        assert_eq!(format_timeout(Duration::from_secs(7_500)), "2 h 5 min");
        assert_eq!(format_timeout(Duration::from_secs(7_201)), "2 h 1 min");
    }

    #[test]
    fn scaled_progress_caps_a_stage_below_its_upper_bound_and_passes_activity_through() {
        let mut seen = Vec::new();
        {
            let mut callback = |event: nemo_core::ExecutionProgress| seen.push(event.percent);
            let mut scaled = scaled_progress(&mut callback, (0, 99));
            scaled(nemo_core::ExecutionProgress::percentage(100, "a"));
            scaled(nemo_core::ExecutionProgress::percentage(50, "b"));
            scaled(nemo_core::ExecutionProgress::activity("c"));
        }
        assert_eq!(seen, vec![Some(99), Some(49), None]);
    }

    #[test]
    fn a_shortage_of_scratch_space_names_the_directory_and_the_alternative() {
        let directory = Path::new("/vault/.nemo/work/audio");
        assert!(check_scratch_space(directory, 1_000, 1_000).is_ok());
        let error = check_scratch_space(directory, 3_000_000_000, 1_000_000_000)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        assert!(error.contains("espace disque insuffisant"), "{error}");
        assert!(error.contains("/vault/.nemo/work/audio"), "{error}");
        assert!(error.contains("3,0 Go") && error.contains("1,0 Go"), "{error}");
        assert!(error.contains("`--voice-enhancement rnnoise` pour cette commande"), "{error}");
        assert!(error.contains("`nemo config audio voice-enhancement set rnnoise`"), "{error}");
    }

    #[test]
    fn deep_filter_is_refused_before_any_work_when_space_is_insufficient()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("cours.m4a");
        fs::write(&source, b"source-audio-original")?;
        let deep_filter = dir.path().join("deep-filter");
        let deep_filter_log = dir.path().join("deep-filter.log");
        fake_deep_filter(&deep_filter, "deep_filter 0.5.6", &deep_filter_log, 0)?;
        let (engine, ffmpeg_log) = deep_filter_engine(dir.path(), &deep_filter)?;
        // Un enregistrement de mille milliards de secondes : aucun disque n'y suffit.
        write_executable(
            &dir.path().join("fake-ffprobe"),
            "#!/bin/sh\nif [ \"$1\" = \"-version\" ]; then echo 'ffprobe version test'; else \
             echo '{\"streams\":[{\"index\":0,\"codec_name\":\"aac\",\"sample_rate\":\"16000\",\
             \"channels\":1}],\"format\":{\"format_name\":\"mov\",\"duration\":\"1000000000000\"}}'; fi\n",
        )?;
        let work_root = dir.path().join("vault/.nemo/work/audio");
        let engine = engine.with_work_root(&work_root);

        let output = dir.path().join("normalized.wav");
        let error = engine.normalize(&source, &output, deep_filter_options()).err();
        let error = error.map(|error| error.to_string()).unwrap_or_default();

        assert!(error.contains("espace disque insuffisant"), "{error}");
        assert!(error.contains(&work_root.display().to_string()), "{error}");
        assert!(!output.exists());
        assert!(!work_root.exists(), "aucun dossier de travail créé");
        assert!(!ffmpeg_log.exists(), "ffmpeg n'a pas été lancé");
        assert!(!deep_filter_log.exists(), "deep-filter n'a pas été lancé");
        Ok(())
    }

    #[test]
    fn deep_filter_progress_is_monotonic_and_reaches_100_only_after_verification()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("cours.m4a");
        fs::write(&source, b"source-audio-original")?;
        let deep_filter = dir.path().join("deep-filter");
        fake_deep_filter(&deep_filter, "deep_filter 0.5.6", &dir.path().join("df.log"), 0)?;
        let (engine, _log) = deep_filter_engine(dir.path(), &deep_filter)?;

        let mut events = Vec::new();
        let output = dir.path().join("normalized.wav");
        engine.normalize_with_progress(
            &source,
            &output,
            deep_filter_options(),
            &mut |event: nemo_core::ExecutionProgress| events.push((event.percent, event.message)),
        )?;

        let percents = events.iter().filter_map(|(percent, _)| *percent).collect::<Vec<_>>();
        assert!(percents.windows(2).all(|pair| pair[0] <= pair[1]), "{percents:?}");
        assert!(percents.contains(&15) && percents.contains(&85), "{percents:?}");
        let hundreds = events.iter().filter(|(percent, _)| *percent == Some(100)).count();
        assert_eq!(hundreds, 1, "{percents:?}");
        let last = events.iter().rev().find(|(percent, _)| percent.is_some());
        assert_eq!(
            last.map(|(percent, message)| (*percent, message.as_str())),
            Some((Some(100), "Normalisation FFmpeg terminée et vérifiée"))
        );
        // Chaque étape reste dans sa tranche : la conversion sous 15, la fin de chaîne de 85 à 99,
        // et le seul 100 est l'événement final.
        let start = events
            .iter()
            .position(|(_, message)| message.starts_with("Démarrage de la fin de chaîne"))
            .ok_or("message de démarrage de la fin de chaîne absent")?;
        let tail = events[start..events.len() - 1]
            .iter()
            .filter_map(|(percent, _)| *percent)
            .collect::<Vec<_>>();
        assert!(!tail.is_empty() && tail.iter().all(|p| (85..=99).contains(p)), "{tail:?}");
        let conversion = events
            .iter()
            .take_while(|(percent, _)| *percent != Some(15))
            .filter_map(|(percent, _)| *percent)
            .collect::<Vec<_>>();
        assert!(conversion.iter().all(|p| *p < 15), "{conversion:?}");
        Ok(())
    }

    #[test]
    fn deep_filter_stage_uses_the_duration_scaled_timeout() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("cours.m4a");
        fs::write(&source, b"source-audio-original")?;
        let deep_filter = dir.path().join("deep-filter");
        write_executable(
            &deep_filter,
            "#!/bin/sh\n\
             if [ \"$1\" = \"--version\" ]; then echo 'deep_filter 0.5.6'; exit 0; fi\n\
             sleep 2\n\
             out=''; previous=''\n\
             for argument do\n\
               if [ \"$previous\" = '-o' ]; then out=\"$argument\"; fi\n\
               previous=\"$argument\"; last=\"$argument\"\n\
             done\n\
             cp \"$last\" \"$out/$(basename \"$last\")\"\n",
        )?;
        // Délai de base d'une seconde, enregistrement de 12,5 s : le débruitage de
        // 2 s n'aboutit que grâce au délai proportionnel à la durée.
        let (engine, _log) = deep_filter_engine(dir.path(), &deep_filter)?;
        let engine = FfmpegAudioEngine { normalization_timeout: Duration::from_secs(1), ..engine };

        let scaled = engine.clone().with_deep_filter_timeout_factor(1);
        scaled.normalize(&source, &dir.path().join("scaled.wav"), deep_filter_options())?;

        // Sans proportion (facteur nul), la seconde de base s'applique.
        let fixed = engine.with_deep_filter_timeout_factor(0);
        let error = fixed
            .normalize(&source, &dir.path().join("fixed.wav"), deep_filter_options())
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        assert!(error.contains("a dépassé le délai"), "{error}");
        Ok(())
    }

    /// Faux ffmpeg qui consigne le dernier argument (sa sortie) de chaque appel.
    fn recording_engine(
        dir: &Path,
        work_root: &Path,
        ffmpeg_script: &str,
    ) -> Result<FfmpegAudioEngine, Box<dyn std::error::Error>> {
        let ffprobe = dir.join("fake-ffprobe");
        let ffmpeg = dir.join("fake-ffmpeg");
        write_executable(
            &ffprobe,
            &format!(
                "#!/bin/sh\nif [ \"$1\" = \"-version\" ]; then echo 'ffprobe version test'; else cat <<'JSON'\n{OUTPUT_PROBE}\nJSON\nfi\n"
            ),
        )?;
        write_executable(&ffmpeg, ffmpeg_script)?;
        Ok(FfmpegAudioEngine::with_programs(
            ffmpeg.into_os_string(),
            ffprobe.into_os_string(),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .with_work_root(work_root))
    }

    fn entry_names(directory: &Path) -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let mut names = fs::read_dir(directory)?
            .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
            .collect::<Result<Vec<_>, _>>()?;
        names.sort();
        Ok(names)
    }

    #[test]
    fn with_work_root_keeps_scratch_out_of_the_output_directory()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("cours.m4a");
        fs::write(&source, b"source-audio-original")?;
        let work_root = dir.path().join("vault/.nemo/work/audio");
        let seen = dir.path().join("seen-output");
        let engine = recording_engine(
            dir.path(),
            &work_root,
            &format!(
                "#!/bin/sh\nfor last do :; done\necho \"$last\" > '{}'\nprintf 'RIFF0000WAVE' > \"$last\"\n",
                seen.display()
            ),
        )?;
        let run = dir.path().join("run");
        fs::create_dir(&run)?;
        let output = run.join("normalized.wav");

        engine.normalize(&source, &output, AudioNormalizationOptions::default())?;

        let temporary = fs::read_to_string(&seen)?;
        assert!(Path::new(temporary.trim()).starts_with(&work_root), "{temporary}");
        assert_eq!(entry_names(&run)?, ["normalized.wav"], "rien d'autre que la sortie publiée");
        assert!(entry_names(&work_root)?.is_empty(), "le groupe est retiré après le succès");
        Ok(())
    }

    #[test]
    fn a_failed_run_leaves_its_work_root_empty() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("cours.m4a");
        fs::write(&source, b"source-audio-original")?;
        let work_root = dir.path().join("work");
        let engine = recording_engine(dir.path(), &work_root, "#!/bin/sh\nexit 23\n")?;
        let output = dir.path().join("normalized.wav");
        assert!(engine.normalize(&source, &output, AudioNormalizationOptions::default()).is_err());
        assert!(entry_names(&work_root)?.is_empty());
        assert_eq!(entry_names(dir.path())?.iter().filter(|n| n.starts_with(".nemo-")).count(), 0);
        Ok(())
    }

    #[test]
    fn a_stale_group_under_the_work_root_is_swept_at_the_start_of_a_run()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("cours.m4a");
        fs::write(&source, b"source-audio-original")?;
        let work_root = dir.path().join("work");
        let abandoned = work_root.join("0198-abandonne");
        fs::create_dir_all(&abandoned)?;
        fs::write(abandoned.join("lock"), b"")?;
        fs::write(abandoned.join("output.partial.wav"), b"reste")?;
        let engine = recording_engine(
            dir.path(),
            &work_root,
            "#!/bin/sh\nfor last do :; done\nprintf 'RIFF0000WAVE' > \"$last\"\n",
        )?;

        engine.normalize(
            &source,
            &dir.path().join("normalized.wav"),
            AudioNormalizationOptions::default(),
        )?;

        assert!(!abandoned.exists());
        Ok(())
    }

    #[test]
    fn a_group_held_by_another_handle_survives_a_run() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("cours.m4a");
        fs::write(&source, b"source-audio-original")?;
        let work_root = dir.path().join("work");
        let other_run = nemo_fs::scratch::ScratchGroup::create(&work_root)?;
        fs::write(other_run.path().join("output.partial.wav"), b"en cours")?;
        let engine = recording_engine(
            dir.path(),
            &work_root,
            "#!/bin/sh\nfor last do :; done\nprintf 'RIFF0000WAVE' > \"$last\"\n",
        )?;

        engine.normalize(
            &source,
            &dir.path().join("normalized.wav"),
            AudioNormalizationOptions::default(),
        )?;

        assert_eq!(fs::read(other_run.path().join("output.partial.wav"))?, b"en cours");
        Ok(())
    }

    #[test]
    fn deep_filter_files_live_in_the_work_group_not_next_to_the_output()
    -> Result<(), Box<dyn std::error::Error>> {
        use nemo_core::{DeepFilterSettings, VoiceEnhancement};
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("cours.m4a");
        fs::write(&source, b"source-audio-original")?;
        let deep_filter = dir.path().join("deep-filter");
        let log = dir.path().join("df.log");
        fake_deep_filter(&deep_filter, "deep_filter 0.5.6", &log, 0)?;
        let work_root = dir.path().join("work");
        let (engine, _ffmpeg_log) = deep_filter_engine(dir.path(), &deep_filter)?;
        let engine = engine.with_work_root(&work_root);
        let options = AudioNormalizationOptions {
            voice_enhancement: Some(VoiceEnhancement::DeepFilter(DeepFilterSettings::default())),
            ..AudioNormalizationOptions::default()
        };
        let run = dir.path().join("run");
        fs::create_dir(&run)?;

        engine.normalize(&source, &run.join("normalized.wav"), options)?;

        let call = fs::read_to_string(&log)?;
        assert!(call.contains(&work_root.display().to_string()), "{call}");
        assert!(call.contains("/deepfilter/denoised"), "{call}");
        assert_eq!(entry_names(&run)?, ["normalized.wav"]);
        assert!(entry_names(&work_root)?.is_empty());
        Ok(())
    }

    #[test]
    fn a_run_returns_the_tool_it_executed_and_a_plain_run_none()
    -> Result<(), Box<dyn std::error::Error>> {
        use nemo_core::{DeepFilterSettings, VoiceEnhancement};
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("cours.m4a");
        fs::write(&source, b"source-audio-original")?;
        let deep_filter = dir.path().join("deep-filter");
        fake_deep_filter(&deep_filter, "deep_filter 0.5.6", &dir.path().join("df.log"), 0)?;
        let (engine, _ffmpeg_log) = deep_filter_engine(dir.path(), &deep_filter)?;
        let enhancement = VoiceEnhancement::DeepFilter(DeepFilterSettings::default());
        let options = AudioNormalizationOptions {
            voice_enhancement: Some(enhancement),
            ..AudioNormalizationOptions::default()
        };
        let mut no_progress = |_event: nemo_core::ExecutionProgress| {};
        let preflight = engine.check_voice_enhancement(enhancement, &mut no_progress)?;
        let result = engine.normalize(&source, &dir.path().join("a.wav"), options)?;
        assert_eq!(result.voice_enhancement_tool, Some(preflight));

        let plain = engine.normalize(
            &source,
            &dir.path().join("b.wav"),
            AudioNormalizationOptions::default(),
        )?;
        assert_eq!(plain.voice_enhancement_tool, None);
        Ok(())
    }

    #[test]
    fn a_deep_filter_run_with_an_imposed_program_ignores_the_managed_copy_lock()
    -> Result<(), Box<dyn std::error::Error>> {
        use nemo_core::{DeepFilterSettings, VoiceEnhancement};
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("cours.m4a");
        fs::write(&source, b"source-audio-original")?;
        let deep_filter = dir.path().join("deep-filter");
        let log = dir.path().join("df.log");
        fake_deep_filter(&deep_filter, "deep_filter 0.5.6", &log, 0)?;
        let (engine, _ffmpeg_log) = deep_filter_engine(dir.path(), &deep_filter)?;
        let options = AudioNormalizationOptions {
            voice_enhancement: Some(VoiceEnhancement::DeepFilter(DeepFilterSettings::default())),
            ..AudioNormalizationOptions::default()
        };
        let store = nemo_deps::ResourceStore::new(dir.path().join("resources"));
        let key = nemo_deps::resource_key(nemo_deps::ResourceId::DeepFilter);
        let _lock = store.lock(&key)?;
        let output = dir.path().join("normalized.wav");
        engine.normalize(&source, &output, options)?;
        assert!(output.exists());
        Ok(())
    }

    #[test]
    fn a_deep_filter_run_refuses_while_the_managed_copy_is_being_modified()
    -> Result<(), Box<dyn std::error::Error>> {
        use nemo_core::{CoreError, DeepFilterSettings, VoiceEnhancement};
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("cours.m4a");
        fs::write(&source, b"source-audio-original")?;
        let unused = dir.path().join("deep-filter");
        let (engine, ffmpeg_log) = deep_filter_engine(dir.path(), &unused)?;
        // Sans programme imposé : la copie gérée est celle qui s'exécuterait.
        let engine = FfmpegAudioEngine { deep_filter_program: None, ..engine };
        let options = AudioNormalizationOptions {
            voice_enhancement: Some(VoiceEnhancement::DeepFilter(DeepFilterSettings::default())),
            ..AudioNormalizationOptions::default()
        };
        let store = nemo_deps::ResourceStore::new(dir.path().join("resources"));
        let key = nemo_deps::resource_key(nemo_deps::ResourceId::DeepFilter);
        let _lock = store.lock(&key)?;
        let output = dir.path().join("normalized.wav");
        let error = engine
            .normalize(&source, &output, options)
            .err()
            .ok_or("une installation en cours doit refuser la normalisation")?;
        assert!(matches!(error, CoreError::Conflict(_)), "{error:?}");
        assert!(error.to_string().contains("en cours d'installation ou de retrait"), "{error}");
        assert!(!output.exists());
        assert!(!dir.path().join("normalized.deepfilter").exists());
        assert!(!ffmpeg_log.exists());
        let leftovers = fs::read_dir(dir.path())?
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".nemo-") || name.ends_with(".deepfilter"))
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
            .filter(|name| name.starts_with(".nemo-"))
            .collect::<Vec<_>>();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        Ok(())
    }

    #[test]
    fn a_deep_filter_that_writes_nothing_is_named_with_its_last_words()
    -> Result<(), Box<dyn std::error::Error>> {
        use nemo_core::{DeepFilterSettings, VoiceEnhancement};
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("cours.m4a");
        fs::write(&source, b"source-audio-original")?;
        let deep_filter = dir.path().join("deep-filter");
        write_executable(
            &deep_filter,
            "#!/bin/sh\n\
             if [ \"$1\" = \"--version\" ]; then echo 'deep_filter 0.5.6'; exit 0; fi\n\
             echo 'modèle introuvable, rien à écrire' >&2\n",
        )?;
        let (engine, _ffmpeg_log) = deep_filter_engine(dir.path(), &deep_filter)?;
        let options = AudioNormalizationOptions {
            voice_enhancement: Some(VoiceEnhancement::DeepFilter(DeepFilterSettings::default())),
            ..AudioNormalizationOptions::default()
        };
        let output = dir.path().join("normalized.wav");
        let error = engine
            .normalize(&source, &output, options)
            .err()
            .ok_or("une sortie absente doit arrêter la normalisation")?;
        let nemo_core::CoreError::External { component, message, .. } = &error else {
            return Err(format!("erreur inattendue : {error}").into());
        };
        assert_eq!(*component, "deep-filter");
        assert!(message.contains("n'a produit aucun fichier dans"), "{message}");
        assert!(message.contains("modèle introuvable, rien à écrire"), "{message}");
        assert!(!output.exists());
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
        assert_eq!(
            tool.version,
            format!("deep_filter 0.5.6 sha256:{digest} (non épinglé : chemin imposé)")
        );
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
        // Les 50 % de FFmpeg tiennent dans l'échelle 0..=99 ; le seul 100 vient
        // de la vérification de la sortie.
        assert!(progress_events.iter().any(|event| event.percent == Some(49)));
        assert_eq!(progress_events.iter().filter(|event| event.percent == Some(100)).count(), 1);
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
            entry.is_ok_and(|entry| !entry.file_name().to_string_lossy().starts_with(".nemo-"))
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

#[cfg(test)]
mod work_directory_tests {
    use std::{io, path::Path};

    use super::work_directory_error;

    #[test]
    fn an_unusable_work_directory_is_explained_in_french_with_its_fix() {
        let error = io::Error::from(io::ErrorKind::PermissionDenied);
        let message =
            work_directory_error(Path::new("/vault/.nemo/work/audio"), &error).to_string();
        assert!(message.contains("/vault/.nemo/work/audio"), "{message}");
        assert!(message.contains("droits insuffisants") && message.contains("chmod"), "{message}");
        for internal in ["prepare_output", "os error", "composant externe"] {
            assert!(!message.contains(internal), "{message}");
        }
    }
}
