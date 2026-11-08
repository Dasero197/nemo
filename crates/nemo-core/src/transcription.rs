use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{CoreError, CoreResult};

/// Options portables d'une transcription ASR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptionOptions {
    /// `auto` laisse Whisper détecter la langue ; sinon code ISO à deux ou trois lettres.
    pub language: String,
    /// Nombre de threads CPU demandés au moteur.
    pub threads: usize,
}

impl TranscriptionOptions {
    /// Valide les options avant tout appel à un moteur externe.
    pub fn validate(self) -> CoreResult<Self> {
        let language = self.language.trim().to_ascii_lowercase();
        let valid_language = language == "auto"
            || ((2..=3).contains(&language.len()) && language.bytes().all(|byte| byte.is_ascii_alphabetic()));
        if !valid_language {
            return Err(CoreError::Conflict(
                "la langue doit être `auto` ou un code ISO de deux ou trois lettres".to_owned(),
            ));
        }
        if !(1..=64).contains(&self.threads) {
            return Err(CoreError::Conflict(
                "le nombre de threads ASR doit être compris entre 1 et 64".to_owned(),
            ));
        }
        Ok(Self { language, threads: self.threads })
    }
}

impl Default for TranscriptionOptions {
    fn default() -> Self {
        Self { language: "auto".to_owned(), threads: 4 }
    }
}

/// Segment de transcription avec horodatage relatif à l'audio source normalisé.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptionSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    pub speaker_label: Option<String>,
    pub confidence: Option<f32>,
}

/// Résultat ASR indépendant du format de sortie de Whisper.cpp.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptionOutput {
    pub detected_language: Option<String>,
    pub segments: Vec<TranscriptionSegment>,
}

impl TranscriptionOutput {
    /// Vérifie les invariants minimaux avant adoption par l'application.
    pub fn validate(&self) -> CoreResult<()> {
        if self.segments.len() > 250_000 {
            return Err(CoreError::Conflict(
                "la transcription contient trop de segments".to_owned(),
            ));
        }
        if let Some(language) = &self.detected_language {
            let language = language.trim();
            if !(2..=3).contains(&language.len())
                || !language.bytes().all(|byte| byte.is_ascii_alphabetic())
            {
                return Err(CoreError::Conflict(
                    "le moteur a retourné un code de langue invalide".to_owned(),
                ));
            }
        }
        let mut previous_start = 0_u64;
        for (index, segment) in self.segments.iter().enumerate() {
            if segment.start_ms >= segment.end_ms {
                return Err(CoreError::Conflict(format!(
                    "horodatage invalide pour le segment {}",
                    index + 1
                )));
            }
            if index > 0 && segment.start_ms < previous_start {
                return Err(CoreError::Conflict(
                    "les segments de transcription ne sont pas chronologiques".to_owned(),
                ));
            }
            if segment.text.trim().is_empty() {
                return Err(CoreError::Conflict(format!(
                    "le texte du segment {} est vide",
                    index + 1
                )));
            }
            if segment.confidence.is_some_and(|value| !value.is_finite() || !(0.0..=1.0).contains(&value)) {
                return Err(CoreError::Conflict(format!(
                    "confiance invalide pour le segment {}",
                    index + 1
                )));
            }
            previous_start = segment.start_ms;
        }
        Ok(())
    }
}

/// Port ASR ; aucun type, chemin de modèle ou format JSON Whisper ne fuit dans le domaine.
pub trait TranscriptionEngine: Send + Sync {
    /// Version du moteur effectivement exécuté.
    fn version(&self) -> CoreResult<String>;

    /// Transcrit un WAV PCM normalisé et écrit la sortie brute du moteur dans `output_json`.
    /// La destination doit être un nouveau fichier `.json` dans un dossier existant.
    fn transcribe(
        &self,
        input_audio: &Path,
        model_path: &Path,
        output_json: &Path,
        options: TranscriptionOptions,
    ) -> CoreResult<TranscriptionOutput>;
}

#[cfg(test)]
mod tests {
    use super::{TranscriptionOptions, TranscriptionOutput, TranscriptionSegment};

    #[test]
    fn defaults_to_auto_language_and_four_cpu_threads() {
        let options = TranscriptionOptions::default();
        assert_eq!(options.language, "auto");
        assert_eq!(options.threads, 4);
        assert!(options.validate().is_ok());
    }

    #[test]
    fn options_reject_invalid_languages_and_thread_counts() {
        assert!(TranscriptionOptions { language: "fr;touch".to_owned(), threads: 4 }.validate().is_err());
        assert!(TranscriptionOptions { language: "f".to_owned(), threads: 4 }.validate().is_err());
        assert!(TranscriptionOptions { language: "fr".to_owned(), threads: 0 }.validate().is_err());
        assert!(TranscriptionOptions { language: "fr".to_owned(), threads: 65 }.validate().is_err());
    }

    #[test]
    fn output_rejects_invalid_or_out_of_order_segments() {
        let output = TranscriptionOutput {
            detected_language: Some("fr".to_owned()),
            segments: vec![
                TranscriptionSegment {
                    start_ms: 1_000,
                    end_ms: 2_000,
                    text: "deuxième".to_owned(),
                    speaker_label: None,
                    confidence: None,
                },
                TranscriptionSegment {
                    start_ms: 500,
                    end_ms: 800,
                    text: "premier".to_owned(),
                    speaker_label: None,
                    confidence: None,
                },
            ],
        };
        assert!(output.validate().is_err());
    }
}
