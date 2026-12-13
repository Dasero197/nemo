//! Commandes `config asr show` et `config asr engine` : moteur par défaut et état du moteur distant.
use super::*;

/// Profil et modèle que le moteur distant utiliserait, sans appel réseau.
pub(super) fn remote_model_state(preferences: &AsrPreferences) -> serde_json::Value {
    let resolved = nemo_ai::AiEngine::load_user_default().and_then(|engine| {
        let resolved = engine.resolve_profile(
            nemo_ai::AiCapability::Transcription,
            preferences.remote_provider.as_deref(),
        )?;
        let profile = resolved.profile;
        if !profile.kind.supports_audio_transcription() {
            return Err(nemo_ai::AiError::Configuration(format!(
                "le profil `{}` ({}) ne transcrit pas d'audio",
                profile.id,
                profile.kind.as_str()
            )));
        }
        Ok(serde_json::json!({
            "status":"resolved",
            "engine":AsrEngineId::Remote,
            "provider_profile":profile.id,
            "provider_kind":profile.kind.as_str(),
            "model":profile.model,
            "segment_seconds":preferences.remote_segment_seconds,
        }))
    });
    resolved.unwrap_or_else(|error| {
        serde_json::json!({
            "status":"unresolved",
            "engine":AsrEngineId::Remote,
            "provider_profile":preferences.remote_provider,
            "error":error.to_string(),
            "guidance":"déclare un profil Gemini avec `nemo config providers add <id> --kind gemini --model <modèle> --capability transcription --default`",
        })
    })
}

pub(super) fn artifact_path(
    descriptor: nemo_asr::ModelArtifactDescriptor,
    cache_root: &Path,
) -> PathBuf {
    match descriptor.resolve_path(cache_root) {
        nemo_core::ResolvedModelArtifact::File { path, .. }
        | nemo_core::ResolvedModelArtifact::Directory { path, .. } => path,
    }
}

pub(super) fn artifact_is_structurally_installed(
    descriptor: nemo_asr::ModelArtifactDescriptor,
    cache_root: &Path,
) -> bool {
    descriptor.validate_local_structure(cache_root).is_ok()
}

pub(super) fn show_asr_configuration(json: bool) -> Result<()> {
    let defaults = defaults_registry()?;
    let preferences = resolved_preferences(&defaults)?;
    let cache_root = asr_cache_root()?;
    let active_model = if preferences.default_engine.uses_local_model() {
        let descriptor = descriptor_for(preferences.default_engine, preferences.default_model)?;
        serde_json::json!({
            "engine":descriptor.engine,
            "model":descriptor.model,
            "format":descriptor.format,
            "path":artifact_path(descriptor, &cache_root),
            "installed":artifact_is_structurally_installed(descriptor, &cache_root),
            "qualification":descriptor.qualification,
        })
    } else {
        remote_model_state(&preferences)
    };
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
    emit(
        json,
        &serde_json::json!({
            "status":"ok",
            "preferences":preferences,
            "active_model":active_model,
            "active_transcribe_set":set_state,
            "legacy_model_reference":legacy_model_reference,
            "migration_guidance":legacy_model_reference.as_ref().map(|_| "ancienne référence inactive : choisis un ID du catalogue avec `nemo config asr model set-default`"),
            "configuration_file":defaults_config_path()?,
            "transcribe_sets_directory":set_store.root(),
            "model_cache_directory":cache_root,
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
