//! Commandes `config asr local` : moteurs locaux (faster-whisper, whisper.cpp),
//! leurs modèles, leurs profils techniques, leur délai et l'exécutable whisper.cpp.
use super::*;

/// Moteurs qui exécutent un modèle local, dans l'ordre d'affichage.
const LOCAL_ENGINES: [AsrEngineId; 2] = [AsrEngineId::FasterWhisper, AsrEngineId::WhisperCpp];

/// État des moteurs locaux : modèle par défaut installé ou non pour chacun.
pub(super) fn local_engines_state(preferences: &AsrPreferences) -> Result<serde_json::Value> {
    let cache_root = asr_cache_root()?;
    let engines = LOCAL_ENGINES
        .iter()
        .map(|engine| {
            let descriptor = descriptor_for(*engine, preferences.default_model)?;
            Ok(serde_json::json!({
                "engine":engine,
                "active":*engine == preferences.default_engine,
                "model":descriptor.model,
                "format":descriptor.format,
                "path":artifact_path(descriptor, &cache_root),
                "installed":artifact_is_structurally_installed(descriptor, &cache_root),
                "qualification":descriptor.qualification,
            }))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(serde_json::json!({
        "default_model":preferences.default_model,
        "default_transcribe_set":preferences.default_transcribe_set,
        "timeout_seconds":preferences.timeout_seconds,
        "whisper_cpp_program":preferences.whisper_cpp_program,
        "engines":engines,
        "model_cache_directory":cache_root,
    }))
}

pub(super) fn run_asr_local_command(
    command: AsrLocalCommand,
    json: bool,
    no_interactive: bool,
    yes: bool,
) -> Result<()> {
    match command {
        AsrLocalCommand::Show => {
            let preferences = resolved_preferences(&defaults_registry()?)?;
            emit(json, &local_engines_state(&preferences)?)
        }
        AsrLocalCommand::Model { command } => {
            run_asr_model_command(command, json, no_interactive, yes)
        }
        AsrLocalCommand::TranscribeSet { command } => run_transcribe_set_command(command, json),
        AsrLocalCommand::SetTimeout { seconds } => {
            save_asr_value("asr.timeout_seconds", &seconds.to_string(), json)
        }
        AsrLocalCommand::SetWhisperCppProgram { program } => {
            save_asr_value("asr.whisper_cpp_program", &program, json)
        }
    }
}
