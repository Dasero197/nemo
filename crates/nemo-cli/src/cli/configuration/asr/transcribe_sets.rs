//! Commande `config asr local transcribe-set` : profils techniques de transcription.
use super::*;

pub(super) fn run_transcribe_set_command(command: TranscribeSetCommand, json: bool) -> Result<()> {
    let store = transcribe_set_store()?;
    match command {
        TranscribeSetCommand::List => {
            let defaults = defaults_registry()?;
            let preferences = resolved_preferences(&defaults)?;
            let sets = store.list()?;
            let rows = sets
                .iter()
                .map(|set| {
                    serde_json::json!({
                        "id":set.id,
                        "name":set.name,
                        "description":set.description,
                        "builtin":set.builtin,
                        "supports_faster_whisper":set.supports_faster_whisper,
                        "supports_whisper_cpp":set.supports_whisper_cpp,
                        "default":set.id == preferences.default_transcribe_set,
                    })
                })
                .collect::<Vec<_>>();
            emit(
                json,
                &serde_json::json!({"default":preferences.default_transcribe_set,"sets":rows}),
            )
        }
        TranscribeSetCommand::Show { id } => {
            let set =
                store.load(&id).with_context(|| format!("chargement du Transcribe Set `{id}`"))?;
            emit(json, &set)
        }
        TranscribeSetCommand::Clone { source, id } => {
            let set = store
                .clone_set(&source, &id)
                .with_context(|| format!("clonage du Transcribe Set `{source}` vers `{id}`"))?;
            emit(json, &serde_json::json!({"status":"created","set":set}))
        }
        TranscribeSetCommand::Validate { id, engine } => {
            let defaults = defaults_registry()?;
            let preferences = resolved_preferences(&defaults)?;
            let set =
                store.load(&id).with_context(|| format!("chargement du Transcribe Set `{id}`"))?;
            set.validate()?;
            let engines = match engine {
                Some(engine) => vec![parse_asr_engine(&engine)?],
                None => vec![preferences.default_engine],
            };
            let mut warnings = Vec::new();
            for engine in &engines {
                set.validate_for_engine(*engine).with_context(|| {
                    format!("validation du Transcribe Set `{id}` pour {engine}")
                })?;
                let _validated_options = set.engine_options(*engine)?;
                warnings.extend(super::auxiliary::required_auxiliaries_warning(&set, *engine)?);
            }
            emit(
                json,
                &serde_json::json!({
                    "status":"valid",
                    "id":set.id,
                    "engines_validated":engines,
                    "supports_faster_whisper":set.engines.faster_whisper.is_some(),
                    "supports_whisper_cpp":set.engines.whisper_cpp.is_some(),
                    "warning":(!warnings.is_empty()).then(|| warnings.join(" ; ")),
                }),
            )
        }
        TranscribeSetCommand::SetDefault { id } => {
            let defaults_path = defaults_config_path()?;
            let mut defaults = load_defaults(&defaults_path)?;
            let preferences = resolved_preferences(&defaults)?;
            let set =
                store.load(&id).with_context(|| format!("chargement du Transcribe Set `{id}`"))?;
            set.validate_for_engine(preferences.default_engine).with_context(|| {
                format!(
                    "le set `{id}` n'est pas compatible avec le moteur actif {}",
                    preferences.default_engine
                )
            })?;
            defaults.values.insert("asr.default_transcribe_set".to_owned(), id.clone());
            let updated = resolved_preferences(&defaults)?;
            save_defaults(&defaults_path, &defaults)?;
            let warning =
                super::auxiliary::required_auxiliaries_warning(&set, updated.default_engine)?;
            emit(
                json,
                &serde_json::json!({
                    "status":"updated",
                    "default_transcribe_set":updated.default_transcribe_set,
                    "engine":updated.default_engine,
                    "warning":warning,
                }),
            )
        }
        TranscribeSetCommand::Export { id, output } => {
            store.export_file(&id, &output).with_context(|| {
                format!("export du Transcribe Set `{id}` vers {}", output.display())
            })?;
            emit(json, &serde_json::json!({"status":"exported","id":id,"path":output}))
        }
        TranscribeSetCommand::Import { input } => {
            let set = store
                .import_file(&input)
                .with_context(|| format!("import du Transcribe Set depuis {}", input.display()))?;
            emit(json, &serde_json::json!({"status":"imported","set":set}))
        }
    }
}
