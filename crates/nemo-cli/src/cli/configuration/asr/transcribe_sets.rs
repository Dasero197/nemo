//! Commande `config asr local transcribe-set` : profils techniques de transcription.
use super::*;
use nemo_fs::ReadablePath;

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
            let data =
                serde_json::json!({"default":preferences.default_transcribe_set,"sets":rows});
            let mut model = presentation_from_data("Profils techniques", &data)?;
            let mut table = nemo_core::PresentationTable::new([
                "Identifiant",
                "Nom",
                "Origine",
                "Moteurs",
                "Défaut",
            ]);
            for set in &sets {
                let engines = [
                    set.supports_faster_whisper.then_some("faster-whisper"),
                    set.supports_whisper_cpp.then_some("whisper.cpp"),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(", ");
                table.add_row([
                    set.id.clone(),
                    set.name.clone(),
                    if set.builtin { "fourni" } else { "personnel" }.to_owned(),
                    engines,
                    if set.id == preferences.default_transcribe_set { "oui" } else { "" }
                        .to_owned(),
                ]);
            }
            model.add_table(table);
            emit_presentation(json, &model)
        }
        TranscribeSetCommand::Show { id } => {
            let set = load_transcribe_set(&store, &id, || {
                format!("chargement du profil technique `{id}`")
            })?;
            let mut sentences = vec![format!("Profil technique `{}` : {}.", set.id, set.name)];
            if !set.description.trim().is_empty() {
                sentences.push(capitalized_sentence(set.description.trim()));
            }
            let engines = [
                set.engines.faster_whisper.is_some().then_some("faster-whisper"),
                set.engines.whisper_cpp.is_some().then_some("whisper.cpp"),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
            sentences.push(if engines.is_empty() {
                "Aucun moteur n'a d'options dans ce set.".to_owned()
            } else {
                format!("Moteurs pris en charge : {}.", engines.join(", "))
            });
            sentences.push(format!(
                "Choisis-le par défaut avec `{}` ; le document complet est dans `--json`.",
                crate::cli::hints::asr_local_transcribe_set_default(&set.id)
            ));
            emit_presentation(
                json,
                &outcome_model(
                    format!("Profil technique {}", set.id),
                    nemo_core::PresentationBadge::success("OK"),
                    sentences,
                    &set,
                )?,
            )
        }
        TranscribeSetCommand::Clone { source, id } => {
            let set = store
                .clone_set(&source, &id)
                .with_context(|| format!("clonage du profil technique `{source}` vers `{id}`"))?;
            emit_saved(
                json,
                "Profil technique cloné",
                vec![
                    format!("Le set `{source}` est cloné en `{}`.", set.id),
                    format!(
                        "Contrôle-le avec `{}`.",
                        crate::cli::hints::asr_transcribe_set_validate(&set.id)
                    ),
                ],
                &serde_json::json!({"status":"created","set":set}),
            )
        }
        TranscribeSetCommand::Validate { id, engine } => {
            let defaults = defaults_registry()?;
            let preferences = resolved_preferences(&defaults)?;
            let set = load_transcribe_set(&store, &id, || {
                format!("chargement du profil technique `{id}`")
            })?;
            set.validate()?;
            let engines = match engine {
                Some(engine) => {
                    let engine = parse_asr_engine(&engine)?;
                    if !engine.uses_local_model() {
                        anyhow::bail!(
                            "un profil technique ne s'applique qu'aux moteurs locaux ; `--engine` accepte faster-whisper ou whisper.cpp, pas {engine}"
                        );
                    }
                    vec![engine]
                }
                None => vec![preferences.default_engine],
            };
            let mut warnings = Vec::new();
            for engine in &engines {
                set.validate_for_engine(*engine).with_context(|| {
                    format!("validation du profil technique `{id}` pour {engine}")
                })?;
                let _validated_options = set.engine_options(*engine)?;
                warnings.extend(super::auxiliary::required_auxiliaries_warning(&set, *engine)?);
            }
            let validated = engines.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
            let mut sentences =
                vec![format!("Le profil technique `{}` est valide pour {validated}.", set.id)];
            if !warnings.is_empty() {
                sentences.push(capitalized_sentence(&warnings.join(" ; ")));
            }
            emit_presentation(
                json,
                &outcome_model(
                    "Profil technique valide",
                    if warnings.is_empty() {
                        nemo_core::PresentationBadge::success("VALIDE")
                    } else {
                        nemo_core::PresentationBadge::warning("VALIDE, À COMPLÉTER")
                    },
                    sentences,
                    &serde_json::json!({
                        "status":"valid",
                        "id":set.id,
                        "engines_validated":engines,
                        "supports_faster_whisper":set.engines.faster_whisper.is_some(),
                        "supports_whisper_cpp":set.engines.whisper_cpp.is_some(),
                        "warning":(!warnings.is_empty()).then(|| warnings.join(" ; ")),
                    }),
                )?,
            )
        }
        TranscribeSetCommand::SetDefault { id } => {
            let defaults_path = defaults_config_path()?;
            let mut defaults = load_defaults(&defaults_path)?;
            let preferences = resolved_preferences(&defaults)?;
            let set = load_transcribe_set(&store, &id, || {
                format!("chargement du profil technique `{id}`")
            })?;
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
            let mut sentences = vec![format!(
                "Profil technique par défaut : `{}` (moteur {}).",
                updated.default_transcribe_set, updated.default_engine
            )];
            if let Some(warning) = &warning {
                sentences.push(capitalized_sentence(warning));
            }
            emit_saved(
                json,
                "Profil technique par défaut enregistré",
                sentences,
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
                format!("export du profil technique `{id}` vers {}", output.readable())
            })?;
            emit_saved(
                json,
                "Profil technique exporté",
                vec![format!("Le set `{id}` est exporté dans {}.", output.readable())],
                &serde_json::json!({"status":"exported","id":id,"path":output}),
            )
        }
        TranscribeSetCommand::Import { input } => {
            let set = store.import_file(&input).with_context(|| {
                format!("import du profil technique depuis {}", input.readable())
            })?;
            emit_saved(
                json,
                "Profil technique importé",
                vec![format!("Le set `{}` est importé depuis {}.", set.id, input.readable())],
                &serde_json::json!({"status":"imported","set":set}),
            )
        }
    }
}
