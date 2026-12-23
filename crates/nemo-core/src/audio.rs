use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{CoreResult, ExecutionProgress, ProgressCallback};

/// Métadonnées normalisées d'un flux audio rapportées par un adaptateur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioStreamInfo {
    pub stream_index: u32,
    pub codec_name: String,
    pub sample_rate_hz: u32,
    pub channels: u16,
    pub channel_layout: Option<String>,
    pub sample_format: Option<String>,
    pub bit_rate_bps: Option<u64>,
}

/// Inspection d'un fichier audio, indépendante de FFmpeg et de son format JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioInspection {
    pub format_name: String,
    pub duration_ms: u64,
    pub size_bytes: u64,
    pub audio_streams: Vec<AudioStreamInfo>,
}

/// Paramètres de normalisation interopérable utilisés avant la transcription.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioNormalizationOptions {
    pub sample_rate_hz: u32,
    pub channels: u16,
    #[serde(default)]
    pub enhancement: AudioEnhancementPreset,
    /// Durée du préambule de bruit ambiant utilisé pour apprendre le profil, sans le retirer de l’audio.
    /// Valeurs prises en charge : 5, 10, 15 ou 20 secondes.
    #[serde(default)]
    pub noise_sample_duration_ms: Option<u64>,
    /// Débruitage vocal neuronal, choisi pour la commande ou par défaut dans la
    /// configuration audio (aucun à l'installation). Il remplace la réduction de
    /// bruit `afftdn` du préréglage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_enhancement: Option<VoiceEnhancement>,
}

/// Débruiteur vocal neuronal demandé pour une normalisation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceEnhancementMethod {
    /// RNNoise, par le filtre `arnndn` de FFmpeg.
    Rnnoise,
    /// DeepFilterNet3, par l'exécutable `deep-filter`.
    DeepFilter,
}

impl VoiceEnhancementMethod {
    /// Tous les débruiteurs, dans l'ordre de la configuration.
    pub const ALL: [Self; 2] = [Self::Rnnoise, Self::DeepFilter];

    /// Nom interne, sérialisé dans les options persistées (`deep_filter`) ; la
    /// configuration et la CLI emploient `voice_enhancement_name`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rnnoise => "rnnoise",
            Self::DeepFilter => "deep_filter",
        }
    }
}

impl std::fmt::Display for VoiceEnhancementMethod {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Débruitage vocal neuronal et ses réglages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum VoiceEnhancement {
    Rnnoise(RnnoiseSettings),
    DeepFilter(DeepFilterSettings),
}

impl VoiceEnhancement {
    #[must_use]
    pub const fn method(self) -> VoiceEnhancementMethod {
        match self {
            Self::Rnnoise(_) => VoiceEnhancementMethod::Rnnoise,
            Self::DeepFilter(_) => VoiceEnhancementMethod::DeepFilter,
        }
    }

    /// Réglages RNNoise, si c'est la méthode demandée.
    #[must_use]
    pub const fn rnnoise(self) -> Option<RnnoiseSettings> {
        match self {
            Self::Rnnoise(settings) => Some(settings),
            Self::DeepFilter(_) => None,
        }
    }

    /// Réglages DeepFilterNet, si c'est la méthode demandée.
    #[must_use]
    pub const fn deep_filter(self) -> Option<DeepFilterSettings> {
        match self {
            Self::DeepFilter(settings) => Some(settings),
            Self::Rnnoise(_) => None,
        }
    }

    /// Vérifie les réglages avant de les transmettre à l'adaptateur audio.
    pub fn validate(self) -> CoreResult<Self> {
        match self {
            Self::Rnnoise(settings) => settings.validate().map(Self::Rnnoise),
            Self::DeepFilter(settings) => settings.validate().map(Self::DeepFilter),
        }
    }
}

/// Modèle RNNoise. `std` est le modèle d'origine de Xiph ; les autres ont été
/// entraînés par Gregor Richards sur d'autres couples voix/bruit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RnnoiseModel {
    Std,
    Sh,
    Bd,
    Cb,
    Lq,
    Mp,
}

impl RnnoiseModel {
    pub const ALL: [Self; 6] = [Self::Std, Self::Sh, Self::Bd, Self::Cb, Self::Lq, Self::Mp];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Std => "std",
            Self::Sh => "sh",
            Self::Bd => "bd",
            Self::Cb => "cb",
            Self::Lq => "lq",
            Self::Mp => "mp",
        }
    }

    /// Nom du fichier de modèle lu par `arnndn`.
    #[must_use]
    pub const fn file_name(self) -> &'static str {
        match self {
            Self::Std => "std.rnnn",
            Self::Sh => "sh.rnnn",
            Self::Bd => "bd.rnnn",
            Self::Cb => "cb.rnnn",
            Self::Lq => "lq.rnnn",
            Self::Mp => "mp.rnnn",
        }
    }
}

/// Réglages de RNNoise. Le mélange garde une part du signal d'origine : à
/// 100 %, la sortie est entièrement débruitée ; en dessous, les artefacts du
/// débruitage, qui gênent Whisper, s'atténuent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RnnoiseSettings {
    pub model: RnnoiseModel,
    /// Part du signal débruité dans la sortie, de 1 à 100 %.
    pub mix_percent: u8,
}

impl Default for RnnoiseSettings {
    /// Réglage doux retenu par les mesures (docs/asr-benchmarks.md).
    fn default() -> Self {
        Self { model: RnnoiseModel::Sh, mix_percent: 50 }
    }
}

impl RnnoiseSettings {
    pub fn validate(self) -> CoreResult<Self> {
        if !(1..=100).contains(&self.mix_percent) {
            return Err(crate::CoreError::InvalidArgument(
                "le mélange RNNoise doit être compris entre 1 et 100 %".to_owned(),
            ));
        }
        Ok(self)
    }
}

/// Réglages de DeepFilterNet3. La limite d'atténuation mélange la sortie au
/// signal d'origine : le bruit n'est jamais réduit de plus de ce nombre de
/// décibels, ce qui épargne à Whisper les artefacts d'un débruitage complet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeepFilterSettings {
    /// Réduction maximale du bruit, de 1 à 100 dB (100 : sans limite).
    pub attenuation_limit_db: u8,
    /// Post-filtre de DeepFilterNet, qui atténue davantage les trames bruitées.
    #[serde(default)]
    pub post_filter: bool,
}

impl Default for DeepFilterSettings {
    /// Réglage doux retenu par les mesures (docs/asr-benchmarks.md).
    fn default() -> Self {
        Self { attenuation_limit_db: 6, post_filter: false }
    }
}

impl DeepFilterSettings {
    pub fn validate(self) -> CoreResult<Self> {
        if !(1..=100).contains(&self.attenuation_limit_db) {
            return Err(crate::CoreError::InvalidArgument(
                "la limite d'atténuation de DeepFilterNet doit être comprise entre 1 et 100 dB"
                    .to_owned(),
            ));
        }
        Ok(self)
    }
}

/// Outil qui exécutera un débruitage vocal, vérifié avant usage : nom et
/// version exacte, consignés dans la trace de la normalisation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceEnhancementTool {
    pub name: String,
    pub version: String,
}

/// Amélioration déterministe optionnelle appliquée avant Whisper.
/// `Minimal` reste le repli de désérialisation pour les anciennes options
/// persistées qui ne contenaient pas encore le champ `enhancement`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AudioEnhancementPreset {
    /// Conversion technique sans amélioration acoustique.
    #[default]
    #[serde(rename = "minimal", alias = "passthrough")]
    Minimal,
    Speech,
    /// Réduction plus poussée du bruit, adaptée à une salle de cours difficile.
    #[serde(rename = "lecture_room", alias = "broadcast")]
    LectureRoom,
}

impl AudioEnhancementPreset {
    /// Tous les profils, du plus léger au plus poussé.
    pub const ALL: [Self; 3] = [Self::Minimal, Self::Speech, Self::LectureRoom];
}

impl AudioNormalizationOptions {
    /// Format d'interopérabilité retenu pour le premier adaptateur Whisper.
    #[must_use]
    pub fn whisper_pcm16k_mono() -> Self {
        Self::default()
    }

    /// Vérifie les paramètres avant de les transmettre à un moteur externe.
    pub fn validate(self) -> CoreResult<Self> {
        if !(8_000..=192_000).contains(&self.sample_rate_hz) {
            return Err(crate::CoreError::InvalidArgument(
                "la fréquence audio doit être comprise entre 8 000 et 192 000 Hz".to_owned(),
            ));
        }
        if !(1..=8).contains(&self.channels) {
            return Err(crate::CoreError::InvalidArgument(
                "le nombre de canaux audio doit être compris entre 1 et 8".to_owned(),
            ));
        }
        if let Some(duration_ms) = self.noise_sample_duration_ms
            && !matches!(duration_ms, 5_000 | 10_000 | 15_000 | 20_000)
        {
            return Err(crate::CoreError::InvalidArgument(
                "la durée du préambule de bruit doit être de 5, 10, 15 ou 20 secondes".to_owned(),
            ));
        }
        if let Some(voice_enhancement) = self.voice_enhancement {
            voice_enhancement.validate()?;
            if self.noise_sample_duration_ms.is_some() {
                return Err(crate::CoreError::InvalidArgument(
                    "le préambule de bruit règle la réduction de bruit afftdn, que le débruitage \
                     vocal remplace : ne demande pas les deux"
                        .to_owned(),
                ));
            }
            // DeepFilterNet3 n'a été vérifié que sur une piste mono : une sortie
            // multicanal ne serait pas garantie.
            if voice_enhancement.method() == VoiceEnhancementMethod::DeepFilter
                && self.channels != 1
            {
                return Err(crate::CoreError::InvalidArgument(format!(
                    "le débruitage DeepFilterNet3 ne traite qu'une piste mono, et la normalisation \
                     en demande {} (`audio.normalization.channels` de `defaults.json`, que \
                     `nemo config` ne règle pas) : remets-la à 1 dans ce fichier, ou choisis \
                     RNNoise avec `--voice-enhancement rnnoise` ou \
                     `nemo config audio voice-enhancement set rnnoise`",
                    self.channels
                )));
            }
        }
        Ok(self)
    }
}

impl Default for AudioNormalizationOptions {
    fn default() -> Self {
        let defaults = nemo_config::defaults();
        // Profil livré avec Nemo (`audio.profile`) ; les commandes appliquent celui
        // de l'utilisateur. Le chargement des defaults complète puis valide cette
        // clé avec le même analyseur : le repli `minimal` n'est jamais atteint.
        let enhancement = defaults
            .user_defaults
            .get(crate::audio_preferences::AUDIO_PROFILE_KEY)
            .and_then(|name| crate::audio_preferences::parse_audio_profile(name).ok())
            .unwrap_or_default();
        let defaults = &defaults.audio.normalization;
        Self {
            sample_rate_hz: defaults.sample_rate_hz,
            channels: defaults.channels,
            enhancement,
            noise_sample_duration_ms: None,
            voice_enhancement: None,
        }
    }
}

/// Résultat vérifié d'une conversion audio non destructive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioNormalizationResult {
    pub format_name: String,
    pub duration_ms: u64,
    pub size_bytes: u64,
    pub codec_name: String,
    pub sample_rate_hz: u32,
    pub channels: u16,
    /// Outil de débruitage vocal réellement exécuté, relevé sous le bail de la
    /// ressource ; `None` sans débruitage vocal. L'appelant le compare à
    /// celui vérifié avant le job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_enhancement_tool: Option<VoiceEnhancementTool>,
}

/// Versions effectivement interrogées des outils de la chaîne audio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioToolchainVersion {
    pub ffmpeg: String,
    pub ffprobe: String,
}

/// Port d'inspection et de normalisation audio.
///
/// Les types FFmpeg/FFprobe ne franchissent jamais cette frontière. Les chemins
/// désignent des fichiers locaux ; l'adaptateur doit refuser les entrées qui ne
/// sont pas des fichiers réguliers et ne doit jamais écraser la source.
pub trait AudioEngine: Send + Sync {
    fn versions(&self) -> CoreResult<AudioToolchainVersion>;

    /// Variante observable des contrôles de version des outils externes.
    fn versions_with_progress(
        &self,
        progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<AudioToolchainVersion> {
        progress(ExecutionProgress::activity("Vérification des versions des outils audio"));
        let versions = self.versions()?;
        progress(ExecutionProgress::activity("Versions des outils audio vérifiées"));
        Ok(versions)
    }

    fn inspect(&self, input: &Path) -> CoreResult<AudioInspection>;

    /// Variante observable pour les outils d'inspection qui peuvent être lents.
    fn inspect_with_progress(
        &self,
        input: &Path,
        progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<AudioInspection> {
        progress(ExecutionProgress::activity("Inspection audio en cours"));
        let result = self.inspect(input)?;
        progress(ExecutionProgress::activity("Inspection audio terminée"));
        Ok(result)
    }

    fn normalize(
        &self,
        input: &Path,
        output: &Path,
        options: AudioNormalizationOptions,
    ) -> CoreResult<AudioNormalizationResult>;

    /// Vérifie, avant toute normalisation, que le débruitage vocal demandé est
    /// exécutable : outil présent, modèle installé et intègre. Retourne l'outil
    /// qui l'exécutera. Un adaptateur sans débruitage vocal le refuse.
    fn check_voice_enhancement(
        &self,
        enhancement: VoiceEnhancement,
        _progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<VoiceEnhancementTool> {
        Err(crate::CoreError::InvalidArgument(format!(
            "le débruitage vocal {} n'est pas pris en charge par cet adaptateur audio",
            enhancement.method()
        )))
    }

    /// Variante observable. Les adaptateurs qui disposent d'une progression native
    /// la publient ; les autres annoncent au minimum le démarrage et la fin.
    fn normalize_with_progress(
        &self,
        input: &Path,
        output: &Path,
        options: AudioNormalizationOptions,
        progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<AudioNormalizationResult> {
        progress(ExecutionProgress::activity("Démarrage de la normalisation audio"));
        let result = self.normalize(input, output, options)?;
        progress(ExecutionProgress::activity("Normalisation audio terminée"));
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        AudioEngine, AudioInspection, AudioNormalizationOptions, AudioNormalizationResult,
        AudioStreamInfo, AudioToolchainVersion, DeepFilterSettings, RnnoiseModel, RnnoiseSettings,
        VoiceEnhancement,
    };
    use crate::{CoreResult, ExecutionProgress};

    struct FakeAudioEngine;

    impl AudioEngine for FakeAudioEngine {
        fn versions(&self) -> CoreResult<AudioToolchainVersion> {
            Ok(AudioToolchainVersion {
                ffmpeg: "ffmpeg test".to_owned(),
                ffprobe: "ffprobe test".to_owned(),
            })
        }

        fn inspect(&self, _input: &Path) -> CoreResult<AudioInspection> {
            Ok(AudioInspection {
                format_name: "wav".to_owned(),
                duration_ms: 1_000,
                size_bytes: 44,
                audio_streams: vec![AudioStreamInfo {
                    stream_index: 0,
                    codec_name: "pcm_s16le".to_owned(),
                    sample_rate_hz: 16_000,
                    channels: 1,
                    channel_layout: Some("mono".to_owned()),
                    sample_format: Some("s16".to_owned()),
                    bit_rate_bps: Some(256_000),
                }],
            })
        }

        fn normalize(
            &self,
            _input: &Path,
            _output: &Path,
            options: AudioNormalizationOptions,
        ) -> CoreResult<AudioNormalizationResult> {
            Ok(AudioNormalizationResult {
                format_name: "wav".to_owned(),
                duration_ms: 1_000,
                size_bytes: 44,
                codec_name: "pcm_s16le".to_owned(),
                sample_rate_hz: options.sample_rate_hz,
                channels: options.channels,
                voice_enhancement_tool: None,
            })
        }
    }

    #[test]
    fn a_result_without_a_voice_tool_reads_and_writes_without_the_field()
    -> Result<(), serde_json::Error> {
        let json = r#"{"format_name":"wav","duration_ms":1,"size_bytes":2,"codec_name":"pcm_s16le","sample_rate_hz":16000,"channels":1}"#;
        let result: AudioNormalizationResult = serde_json::from_str(json)?;
        assert_eq!(result.voice_enhancement_tool, None);
        assert!(!serde_json::to_string(&result)?.contains("voice_enhancement_tool"));
        Ok(())
    }

    #[test]
    fn fallback_normalization_reports_activity_without_inventing_percentages() {
        let mut events = Vec::<ExecutionProgress>::new();
        let result = {
            let mut callback = |event| events.push(event);
            FakeAudioEngine.normalize_with_progress(
                Path::new("input.wav"),
                Path::new("output.wav"),
                AudioNormalizationOptions::default(),
                &mut callback,
            )
        };
        assert!(result.is_ok());
        assert!(events.len() >= 2);
        assert!(events.iter().all(|event| event.percent.is_none()));
    }

    #[test]
    fn whisper_default_is_pcm_interoperability_format() {
        let options = AudioNormalizationOptions::default();
        assert_eq!(options.sample_rate_hz, 16_000);
        assert_eq!(options.channels, 1);
        assert!(options.validate().is_ok());
    }

    #[test]
    fn noise_sample_duration_accepts_only_supported_preambles() {
        for duration_ms in [5_000, 10_000, 15_000, 20_000] {
            assert!(
                AudioNormalizationOptions {
                    noise_sample_duration_ms: Some(duration_ms),
                    ..AudioNormalizationOptions::default()
                }
                .validate()
                .is_ok()
            );
        }
        for duration_ms in [0, 1_000, 4_999, 25_000] {
            assert!(
                AudioNormalizationOptions {
                    noise_sample_duration_ms: Some(duration_ms),
                    ..AudioNormalizationOptions::default()
                }
                .validate()
                .is_err()
            );
        }
    }

    #[test]
    fn enhancement_presets_default_and_serialize() -> Result<(), Box<dyn std::error::Error>> {
        let options = AudioNormalizationOptions::default();
        assert_eq!(options.enhancement, super::AudioEnhancementPreset::Speech);
        let serialized = serde_json::to_string(&options)?;
        assert!(serialized.contains("\"enhancement\":\"speech\""));
        let legacy = r#"{"sample_rate_hz":16000,"channels":1}"#;
        let deserialized: AudioNormalizationOptions = serde_json::from_str(legacy)?;
        assert_eq!(deserialized.enhancement, super::AudioEnhancementPreset::Minimal);
        Ok(())
    }

    #[test]
    fn voice_enhancement_is_absent_by_default_and_round_trips()
    -> Result<(), Box<dyn std::error::Error>> {
        let default = AudioNormalizationOptions::default();
        assert_eq!(default.voice_enhancement, None);
        // Absent, le champ n'est pas sérialisé : les traces existantes restent identiques.
        assert!(!serde_json::to_string(&default)?.contains("voice_enhancement"));

        let options = AudioNormalizationOptions {
            voice_enhancement: Some(VoiceEnhancement::Rnnoise(RnnoiseSettings::default())),
            ..default
        };
        let json = serde_json::to_value(options)?;
        assert_eq!(
            json["voice_enhancement"],
            serde_json::json!({"method": "rnnoise", "model": "sh", "mix_percent": 50})
        );
        let back: AudioNormalizationOptions = serde_json::from_value(json)?;
        assert_eq!(back, options);
        assert!(options.validate().is_ok());

        let deep_filter = AudioNormalizationOptions {
            voice_enhancement: Some(VoiceEnhancement::DeepFilter(DeepFilterSettings::default())),
            ..default
        };
        let json = serde_json::to_value(deep_filter)?;
        assert_eq!(
            json["voice_enhancement"],
            serde_json::json!({
                "method": "deep_filter",
                "attenuation_limit_db": 6,
                "post_filter": false
            })
        );
        let back: AudioNormalizationOptions = serde_json::from_value(json)?;
        assert_eq!(back, deep_filter);
        assert!(deep_filter.validate().is_ok());
        Ok(())
    }

    #[test]
    fn voice_enhancement_rejects_an_empty_mix_and_a_noise_preamble() {
        for mix_percent in [0, 101] {
            let options = AudioNormalizationOptions {
                voice_enhancement: Some(VoiceEnhancement::Rnnoise(RnnoiseSettings {
                    model: RnnoiseModel::Std,
                    mix_percent,
                })),
                ..AudioNormalizationOptions::default()
            };
            assert!(options.validate().is_err());
        }
        for attenuation_limit_db in [0, 101] {
            let options = AudioNormalizationOptions {
                voice_enhancement: Some(VoiceEnhancement::DeepFilter(DeepFilterSettings {
                    attenuation_limit_db,
                    post_filter: false,
                })),
                ..AudioNormalizationOptions::default()
            };
            assert!(options.validate().is_err());
        }
        for enhancement in [
            VoiceEnhancement::Rnnoise(RnnoiseSettings::default()),
            VoiceEnhancement::DeepFilter(DeepFilterSettings::default()),
        ] {
            let both = AudioNormalizationOptions {
                noise_sample_duration_ms: Some(10_000),
                voice_enhancement: Some(enhancement),
                ..AudioNormalizationOptions::default()
            };
            assert!(both.validate().is_err());
        }
    }

    #[test]
    fn deep_filter_requires_a_mono_normalization() {
        let stereo = |enhancement| AudioNormalizationOptions {
            channels: 2,
            voice_enhancement: Some(enhancement),
            ..AudioNormalizationOptions::default()
        };
        let error = stereo(VoiceEnhancement::DeepFilter(DeepFilterSettings::default()))
            .validate()
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        assert!(error.contains("mono") && error.contains("en demande 2"), "{error}");
        assert!(error.contains("--voice-enhancement rnnoise"), "{error}");
        assert!(error.contains("nemo config audio voice-enhancement set rnnoise"), "{error}");
        assert!(stereo(VoiceEnhancement::Rnnoise(RnnoiseSettings::default())).validate().is_ok());
    }

    #[test]
    fn an_adapter_without_voice_enhancement_refuses_it() {
        let mut no_progress = |_event: ExecutionProgress| {};
        let result = FakeAudioEngine.check_voice_enhancement(
            VoiceEnhancement::Rnnoise(RnnoiseSettings::default()),
            &mut no_progress,
        );
        assert!(result.is_err());
    }

    #[test]
    fn normalization_options_reject_unsupported_bounds() {
        assert!(
            AudioNormalizationOptions {
                sample_rate_hz: 7_999,
                channels: 1,
                enhancement: super::AudioEnhancementPreset::Minimal,
                noise_sample_duration_ms: None,
                voice_enhancement: None,
            }
            .validate()
            .is_err()
        );
        assert!(
            AudioNormalizationOptions {
                sample_rate_hz: 192_001,
                channels: 1,
                enhancement: super::AudioEnhancementPreset::Minimal,
                noise_sample_duration_ms: None,
                voice_enhancement: None,
            }
            .validate()
            .is_err()
        );
        assert!(
            AudioNormalizationOptions {
                sample_rate_hz: 16_000,
                channels: 0,
                enhancement: super::AudioEnhancementPreset::Minimal,
                noise_sample_duration_ms: None,
                voice_enhancement: None,
            }
            .validate()
            .is_err()
        );
        assert!(
            AudioNormalizationOptions {
                sample_rate_hz: 16_000,
                channels: 9,
                enhancement: super::AudioEnhancementPreset::Minimal,
                noise_sample_duration_ms: None,
                voice_enhancement: None,
            }
            .validate()
            .is_err()
        );
    }
}
