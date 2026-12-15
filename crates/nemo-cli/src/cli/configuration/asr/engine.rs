//! Commandes communes à tous les moteurs : `config asr show`, `config asr engine`
//! et `config asr set-language`.
use super::*;

pub(super) fn show_asr_configuration(json: bool) -> Result<()> {
    let defaults = defaults_registry()?;
    let preferences = resolved_preferences(&defaults)?;
    let set_store = transcribe_set_store()?;
    let set_state = match set_store.load(&preferences.default_transcribe_set) {
        Ok(set) => match set.validate_for_engine(preferences.default_engine) {
            Ok(()) => serde_json::json!({
                "status":"valid",
                "id":set.id,
                "name":set.name,
                "threads":set.common.execution.threads,
            }),
            Err(error) => {
                serde_json::json!({"status":"incompatible","id":set.id,"error":error.to_string()})
            }
        },
        Err(error) => {
            serde_json::json!({"status":"invalid_or_missing","id":preferences.default_transcribe_set,"error":error.to_string()})
        }
    };
    let legacy_model_reference = defaults.values.get("asr.legacy_model_reference").cloned();
    let mut local = local_engines_state(&preferences)?;
    local["active_transcribe_set"] = set_state;
    local["transcribe_sets_directory"] = serde_json::json!(set_store.root());
    let mut remote = remote_model_state(&preferences);
    remote["active"] = serde_json::json!(preferences.default_engine == AsrEngineId::Remote);
    emit(
        json,
        &serde_json::json!({
            "status":"ok",
            "engine":preferences.default_engine,
            "language":preferences.language,
            "local":local,
            "remote":remote,
            "legacy_model_reference":legacy_model_reference,
            "migration_guidance":legacy_model_reference.as_ref().map(|_| "ancienne référence inactive : choisis un ID du catalogue avec `nemo config asr local model set-default`"),
            "configuration_file":defaults_config_path()?,
        }),
    )
}

pub(super) fn run_asr_engine_command(command: AsrEngineCommand, json: bool) -> Result<()> {
    match command {
        AsrEngineCommand::Show => {
            let defaults = defaults_registry()?;
            let preferences = resolved_preferences(&defaults)?;
            let set_status = match transcribe_set_store()?.load(&preferences.default_transcribe_set)
            {
                Ok(set) => match set.validate_for_engine(preferences.default_engine) {
                    Ok(()) => serde_json::json!({"status":"compatible","id":set.id}),
                    Err(error) => {
                        serde_json::json!({"status":"incompatible","id":set.id,"error":error.to_string()})
                    }
                },
                Err(error) => {
                    serde_json::json!({"status":"missing_or_invalid","id":preferences.default_transcribe_set,"error":error.to_string()})
                }
            };
            emit(
                json,
                &serde_json::json!({
                    "engine":preferences.default_engine,
                    "model":preferences.default_model,
                    "transcribe_set":set_status,
                }),
            )
        }
        AsrEngineCommand::Set { engine } => {
            let engine = parse_engine(&engine)?;
            let path = defaults_config_path()?;
            let mut defaults = load_defaults(&path)?;
            let mut candidate = defaults.clone();
            candidate.values.insert("asr.default_engine".to_owned(), engine.to_string());
            let preferences = resolved_preferences(&candidate)?;
            let set = transcribe_set_store()?
                .load(&preferences.default_transcribe_set)
                .with_context(|| {
                    format!("chargement du Transcribe Set `{}`", preferences.default_transcribe_set)
                })?;
            set.validate_for_engine(engine).with_context(|| {
                format!(
                    "impossible de sélectionner {engine} : le Transcribe Set `{}` ne contient pas ses options",
                    set.id
                )
            })?;
            // Le moteur distant exige un profil de transcription résolu : sans lui,
            // chaque transcription échouerait au préflight.
            let remote = (!engine.uses_local_model()).then(|| remote_model_state(&preferences));
            if let Some(state) = remote.as_ref().filter(|state| state["status"] != "resolved") {
                anyhow::bail!(
                    "impossible de sélectionner {engine} : {}",
                    state["error"].as_str().unwrap_or("profil de transcription introuvable")
                );
            }
            // La configuration n'est remplacée qu'après validation complète de la nouvelle combinaison.
            defaults.values.insert("asr.default_engine".to_owned(), engine.to_string());
            // Un moteur local par défaut est aussi le moteur local préféré.
            if engine.uses_local_model() {
                defaults.values.insert("asr.local.engine".to_owned(), engine.to_string());
            }
            save_defaults(&path, &defaults)?;
            emit(
                json,
                &serde_json::json!({
                    "status":"updated",
                    "default_engine":engine,
                    "default_model":preferences.default_model,
                    "remote_model":remote,
                    "default_transcribe_set":preferences.default_transcribe_set,
                    "note":"le moteur sera utilisé à la prochaine ouverture d'une instance NemoApp",
                }),
            )
        }
    }
}
