//! Commandes `config asr local` : moteurs locaux (faster-whisper, whisper.cpp),
//! leur modèle par défaut, leurs profils techniques, leur délai et l'exécutable
//! whisper.cpp. Les modèles se téléchargent avec `nemo deps asr-models`.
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
            let incomplete = is_incomplete(descriptor, &cache_root);
            let repair = incomplete.then(|| {
                model_repair_advice(
                    &preferences.default_model.to_string(),
                    Some(&engine.to_string()),
                    true,
                )
            });
            Ok(serde_json::json!({
                "engine":engine,
                "active":*engine == preferences.default_engine,
                "model":descriptor.model,
                "format":descriptor.format,
                "path":artifact_path(descriptor, &cache_root),
                "installed":artifact_is_structurally_installed(descriptor, &cache_root),
                "incomplete":incomplete,
                "repair":repair,
                "qualification":descriptor.qualification,
            }))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(serde_json::json!({
        "engine":preferences.preferred_local_engine(),
        "default_model":preferences.default_model,
        "default_transcribe_set":preferences.default_transcribe_set,
        "timeout_seconds":preferences.timeout_seconds,
        "whisper_cpp_program":preferences.whisper_cpp_program,
        "engines":engines,
        "model_cache_directory":cache_root,
        "model_cache_directory_problem":nemo_asr::models_root_refusal(&cache_root),
    }))
}

pub(super) fn run_asr_local_command(command: AsrLocalCommand, json: bool) -> Result<()> {
    match command {
        AsrLocalCommand::Show => {
            let preferences = resolved_preferences(&defaults_registry()?)?;
            emit_presentation(json, &views::local(&local_engines_state(&preferences)?))
        }
        AsrLocalCommand::SetModel { model } => set_default_model(&model, json),
        AsrLocalCommand::Model(moved) => Err(moved::asr_model(&moved.args)),
        AsrLocalCommand::TranscribeSet { command } => run_transcribe_set_command(command, json),
        AsrLocalCommand::SetEngine { engine } => set_local_engine(&engine, json),
        AsrLocalCommand::SetTimeout { seconds } => {
            save_asr_value("asr.timeout_seconds", &seconds.to_string(), json)
        }
        AsrLocalCommand::SetWhisperCppProgram { program } => {
            save_asr_value("asr.whisper_cpp_program", &program, json)
        }
    }
}

/// Choisit le moteur local. Quand le moteur par défaut est local, il devient
/// ce moteur : les deux réglages ne se contredisent jamais.
fn set_local_engine(engine: &str, json: bool) -> Result<()> {
    let engine = parse_asr_engine(engine)?;
    if !engine.uses_local_model() {
        anyhow::bail!(
            "`{engine}` n'est pas un moteur local ; choisis faster-whisper ou whisper.cpp (le moteur distant se règle avec `nemo config asr engine set remote`)"
        );
    }
    let path = defaults_config_path()?;
    let mut defaults = load_defaults(&path)?;
    let current = resolved_preferences(&defaults)?;
    let set =
        load_transcribe_set(&transcribe_set_store()?, &current.default_transcribe_set, || {
            format!("chargement du profil technique `{}`", current.default_transcribe_set)
        })?;
    set.validate_for_engine(engine).with_context(|| {
        format!(
            "impossible de choisir {engine} : le profil technique `{}` ne contient pas ses options",
            set.id
        )
    })?;
    defaults
        .set("asr.local.engine", engine.as_str())
        .context("valeur refusée pour `asr.local.engine`")?;
    let default_follows = current.default_engine.uses_local_model();
    if default_follows {
        defaults
            .set("asr.default_engine", engine.as_str())
            .context("valeur refusée pour `asr.default_engine`")?;
    }
    resolved_preferences(&defaults)?.validate().context("préférences ASR refusées")?;
    save_defaults(&path, &defaults)?;
    let note = if default_follows {
        "le moteur par défaut étant local, il devient ce moteur"
    } else {
        "le moteur par défaut reste distant ; `nemo transcribe --engine local` utilisera ce moteur"
    };
    emit_saved(
        json,
        "Moteur local enregistré",
        vec![format!("Moteur local : {engine}."), capitalized_sentence(note)],
        &serde_json::json!({
            "status":"updated",
            "local_engine":engine,
            "default_engine": if default_follows { engine } else { current.default_engine },
            "note": note,
        }),
    )
}
