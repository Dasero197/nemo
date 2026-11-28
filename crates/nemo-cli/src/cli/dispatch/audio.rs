//! Dispatch des commandes audio de Nemo.
use super::*;

pub(super) fn dispatch(
    app: &NemoApp,
    cli: &DispatchOptions,
    command: Command,
) -> Result<Option<Command>> {
    match command {
        Command::Audio { command } => {
            match command {
                AudioCommand::Devices => {
                    let devices =
                        app.list_audio_input_devices_use_case(&ListAudioInputDevicesInput {})?.data;
                    emit_audio_devices(cli.json, &devices)?;
                }
                AudioCommand::List { session, course, year } => {
                    let resources = app
                        .list_audio_resources_use_case(&ListAudioResourcesInput {
                            session_reference: session,
                            course_reference: course,
                            year_reference: year,
                        })?
                        .data;
                    emit_audio_resources(cli.json, &resources)?;
                }
                AudioCommand::Show { audio_id, session, course, year } => {
                    let resources = app
                        .list_audio_resources_use_case(&ListAudioResourcesInput {
                            session_reference: session,
                            course_reference: course,
                            year_reference: year,
                        })?
                        .data;
                    if !resources.iter().any(|entry| {
                        entry.material.id.short_ref() == audio_id
                            || entry.material.id.to_string() == audio_id
                    }) {
                        bail!("ressource audio introuvable : {audio_id}");
                    }
                    let outcome = app
                        .show_audio_resource_use_case(&ShowMaterialInput {
                            material_reference: audio_id,
                        })?
                        .data;
                    emit(cli.json, &outcome)?;
                }
                AudioCommand::Inspect { reference } => {
                    let input = InspectAudioInput { material_reference: reference };
                    let result = run_with_cli_operation_events(
                        "audio.inspect",
                        cli.json,
                        |progress| {
                            app.inspect_audio_use_case(&input, progress).map(|result| result.data)
                        },
                    )?;
                    emit_audio_inspect_outcome(cli.json, &result)?;
                }
                AudioCommand::Play { reference, normalized } => {
                    let path = app.resolve_audio_playback_path(&reference, normalized)?;
                    let opened = open_in_system_app(&path)?;
                    emit(
                        cli.json,
                        &serde_json::json!({
                            "status": "opened",
                            "kind": if normalized { "normalized" } else { "original" },
                            "path": opened.display().to_string(),
                        }),
                    )?;
                }
                AudioCommand::Normalize { reference, enhance, open } => {
                    let options = AudioNormalizationOptions {
                        enhancement: enhance.into(),
                        ..AudioNormalizationOptions::default()
                    };
                    let input = NormalizeAudioInput { material_reference: reference, options };
                    let outcome = run_with_cli_operation_events(
                        "audio.normalize",
                        cli.json,
                        |progress| {
                            app.normalize_audio_use_case(&input, progress).map(|result| result.data)
                        },
                    )?;
                    if open {
                        let path = app.vault().resolve_relative(&outcome.output_path)?;
                        open_in_system_app(&path)?;
                    }
                    emit_audio_normalize_outcome(cli.json, &outcome)?;
                }
            };
            Ok(None)
        }
        Command::Transcribe(args) => {
            {
                let defaults = load_defaults(&defaults_config_path()?)?;
                let model = args.model
                    .or_else(|| defaults.values.get("transcription.model").map(PathBuf::from))
                    .or_else(|| std::env::var_os("NEMO_WHISPER_MODEL").map(PathBuf::from))
                    .context("modèle Whisper absent ; passe --model PATH ou configure `nemo config defaults set transcription.model PATH`")?;
                let language = args
                    .language
                    .or_else(|| defaults.values.get("transcription.language").cloned())
                    .unwrap_or_else(|| nemo_config::defaults().transcription.language.clone());
                let threads = args
                    .threads
                    .or_else(|| {
                        defaults
                            .values
                            .get("transcription.threads")
                            .and_then(|value| value.parse::<usize>().ok())
                    })
                    .unwrap_or(nemo_config::defaults().transcription.threads);
                if !(1..=64).contains(&threads) {
                    anyhow::bail!("le nombre de threads doit être compris entre 1 et 64");
                }
                let lexicon_terms = match args.lexicon.as_deref() {
                    Some(path) => read_lexicon_file(path)?,
                    None => Vec::new(),
                };
                let options = TranscriptionOptions {
                    language,
                    threads,
                    initial_prompt: args.prompt,
                    lexicon_terms,
                };
                let input = TranscribeAudioInput {
                    material_reference: args.reference,
                    model_path: model,
                    options,
                };
                let outcome = run_with_cli_operation_events(
                    "audio.transcribe",
                    cli.json,
                    |progress| {
                        app.transcribe_audio_use_case(&input, progress).map(|result| result.data)
                    },
                )?;
                emit_transcription_summary(cli.json, app, &outcome)?;
            };
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}
