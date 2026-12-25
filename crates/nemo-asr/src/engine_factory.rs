//! Factory unique des adaptateurs ASR supportés par Nemo.

use std::{ffi::OsString, path::Path, sync::Arc, time::Duration};

use nemo_core::{AsrEngineId, AsrPreferences, TranscriptionEngine};

use crate::{FasterWhisperEngine, NemoAiTranscriptionService, RemoteAsrEngine, WhisperCliEngine};

/// Construit un moteur à partir de l'identifiant canonique résolu par la configuration.
///
/// Aucun fallback silencieux n'est tenté : une panne du moteur sélectionné doit rester
/// visible, au lieu de changer les caractéristiques ou les résultats de la transcription.
pub struct AsrEngineFactory;

impl AsrEngineFactory {
    /// `remote_work_root` reçoit les morceaux déjà transcrits du moteur
    /// `remote`, pour reprendre une transcription interrompue. `models_root`
    /// est la racine des modèles ASR, où whisper.cpp trouve son modèle VAD.
    #[must_use]
    pub fn create(
        preferences: &AsrPreferences,
        remote_work_root: &Path,
        models_root: &Path,
    ) -> Arc<dyn TranscriptionEngine> {
        let timeout = Duration::from_secs(preferences.timeout_seconds);
        let whisper_cpp_program = preferences.whisper_cpp_program.as_str();
        match preferences.default_engine {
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
                Arc::new(engine.with_models_root(models_root))
            }
            AsrEngineId::Remote => Arc::new(RemoteAsrEngine::new(
                Arc::new(NemoAiTranscriptionService::new()),
                preferences.remote_segment_seconds,
                remote_work_root.to_path_buf(),
            )),
        }
    }
}
