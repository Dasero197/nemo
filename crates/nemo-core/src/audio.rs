use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::CoreResult;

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
}

impl AudioNormalizationOptions {
    /// Format d'interopérabilité retenu pour le premier adaptateur Whisper.
    #[must_use]
    pub const fn whisper_pcm16k_mono() -> Self {
        Self { sample_rate_hz: 16_000, channels: 1 }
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
        Ok(self)
    }
}

impl Default for AudioNormalizationOptions {
    fn default() -> Self {
        Self::whisper_pcm16k_mono()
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

    fn inspect(&self, input: &Path) -> CoreResult<AudioInspection>;

    fn normalize(
        &self,
        input: &Path,
        output: &Path,
        options: AudioNormalizationOptions,
    ) -> CoreResult<AudioNormalizationResult>;
}

#[cfg(test)]
mod tests {
    use super::AudioNormalizationOptions;

    #[test]
    fn whisper_default_is_pcm_interoperability_format() {
        let options = AudioNormalizationOptions::default();
        assert_eq!(options.sample_rate_hz, 16_000);
        assert_eq!(options.channels, 1);
        assert!(options.validate().is_ok());
    }

    #[test]
    fn normalization_options_reject_unsupported_bounds() {
        assert!(AudioNormalizationOptions { sample_rate_hz: 7_999, channels: 1 }.validate().is_err());
        assert!(AudioNormalizationOptions { sample_rate_hz: 192_001, channels: 1 }.validate().is_err());
        assert!(AudioNormalizationOptions { sample_rate_hz: 16_000, channels: 0 }.validate().is_err());
        assert!(AudioNormalizationOptions { sample_rate_hz: 16_000, channels: 9 }.validate().is_err());
    }
}
