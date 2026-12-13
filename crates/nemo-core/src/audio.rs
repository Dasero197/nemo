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

impl AudioNormalizationOptions {
    /// Format d'interopérabilité retenu pour le premier adaptateur Whisper.
    #[must_use]
    pub fn whisper_pcm16k_mono() -> Self {
        Self::default()
    }

    /// Vérifie les paramètres avant de les transmettre à un moteur externe.
    pub fn validate(self) -> CoreResult<Self> {
        if !(8_000..=192_000).contains(&self.sample_rate_hz) {
            return Err(crate::CoreError::Conflict(
                "la fréquence audio doit être comprise entre 8 000 et 192 000 Hz".to_owned(),
            ));
        }
        if !(1..=8).contains(&self.channels) {
            return Err(crate::CoreError::Conflict(
                "le nombre de canaux audio doit être compris entre 1 et 8".to_owned(),
            ));
        }
        if let Some(duration_ms) = self.noise_sample_duration_ms {
            if !matches!(duration_ms, 5_000 | 10_000 | 15_000 | 20_000) {
                return Err(crate::CoreError::Conflict(
                    "la durée du préambule de bruit doit être de 5, 10, 15 ou 20 secondes"
                        .to_owned(),
                ));
            }
        }
        Ok(self)
    }
}

impl Default for AudioNormalizationOptions {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().audio.normalization;
        let enhancement = match defaults.enhancement.as_str() {
            "minimal" | "passthrough" => AudioEnhancementPreset::Minimal,
            "speech" => AudioEnhancementPreset::Speech,
            "lecture_room" | "broadcast" => AudioEnhancementPreset::LectureRoom,
            // Valeur déjà refusée par la validation des defaults : repli sans panique.
            _ => AudioEnhancementPreset::default(),
        };
        Self {
            sample_rate_hz: defaults.sample_rate_hz,
            channels: defaults.channels,
            enhancement,
            noise_sample_duration_ms: None,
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
        AudioStreamInfo, AudioToolchainVersion,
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
            })
        }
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
    fn normalization_options_reject_unsupported_bounds() {
        assert!(
            AudioNormalizationOptions {
                sample_rate_hz: 7_999,
                channels: 1,
                enhancement: super::AudioEnhancementPreset::Minimal,
                noise_sample_duration_ms: None,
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
            }
            .validate()
            .is_err()
        );
    }
}
