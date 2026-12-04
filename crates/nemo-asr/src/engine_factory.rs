//! Factory unique des adaptateurs ASR supportés par Nemo.

use std::{ffi::OsString, sync::Arc, time::Duration};

use nemo_core::{AsrEngineId, TranscriptionEngine};

use crate::{FasterWhisperEngine, WhisperCliEngine};

/// Construit un moteur à partir de l'identifiant canonique résolu par la configuration.
///
/// Aucun fallback silencieux n'est tenté : une panne du moteur sélectionné doit rester
/// visible, au lieu de changer les caractéristiques ou les résultats de la transcription.
pub struct AsrEngineFactory;

impl AsrEngineFactory {
    #[must_use]
    pub fn create(
        engine: AsrEngineId,
        timeout: Duration,
        whisper_cpp_program: &str,
    ) -> Arc<dyn TranscriptionEngine> {
        match engine {
            AsrEngineId::FasterWhisper => Arc::new(FasterWhisperEngine::with_timeout(timeout)),
            AsrEngineId::WhisperCpp => {
                let configured = std::env::var_os("NEMO_WHISPER_CLI_BIN");
                let engine = if let Some(program) = configured {
                    WhisperCliEngine::with_program(program, timeout)
                } else if whisper_cpp_program == "whisper-cli" {
                    // Conserve la résolution historique du binaire embarqué ou installé
                    // dans ~/.local/bin lorsque l'utilisateur n'a pas défini d'override.
                    WhisperCliEngine::with_timeout(timeout)
                } else {
                    WhisperCliEngine::with_program(OsString::from(whisper_cpp_program), timeout)
                };
                Arc::new(engine)
            }
        }
    }
}
