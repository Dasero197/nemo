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
                    let result =
                        run_with_cli_operation_events("audio.inspect", cli.json, |progress| {
                            app.inspect_audio_use_case(&input, progress).map(|result| result.data)
                        })?;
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
                AudioCommand::Normalize { reference, enhance, open, noise_sample_seconds } => {
                    let options = AudioNormalizationOptions {
                        enhancement: enhance.into(),
                        noise_sample_duration_ms: noise_sample_seconds
                            .map(|seconds| seconds * 1_000),
                        ..AudioNormalizationOptions::default()
                    };
                    let input = NormalizeAudioInput { material_reference: reference, options };
                    let outcome =
                        run_with_cli_operation_events("audio.normalize", cli.json, |progress| {
                            app.normalize_audio_use_case(&input, progress).map(|result| result.data)
                        })?;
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
                let default_language = defaults
                    .values
                    .get("transcription.language")
                    .cloned()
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
                    language: default_language,
                    language_override: args.language,
                    replace_initial_prompt: args.replace_prompt,
                    replace_lexicon: args.replace_lexicon,
                    threads,
                    initial_prompt: args.prompt,
                    lexicon_terms,
                };
                // Prépare une dérivation distincte avant Whisper. En terminal interactif,
                // l'utilisateur peut écouter l'original et la version préparée puis refaire
                // une passe depuis l'original ; aucun traitement n'est empilé.
                // Le profil peut changer après l'écoute comparative. Construire les options
                // dans chaque itération évite une mutation partielle d'une valeur Default
                // et garantit que chaque dérivation repart de l'original.
                let mut enhancement: nemo_core::AudioEnhancementPreset = args.enhance.into();
                let noise_sample_duration_ms =
                    args.noise_sample_seconds.map(|seconds| seconds * 1_000);
                let interactive_preview = !cli.json
                    && !cli.no_interactive
                    && io::stdin().is_terminal()
                    && io::stdout().is_terminal();
                let normalized = loop {
                    let audio_options = AudioNormalizationOptions {
                        enhancement,
                        noise_sample_duration_ms,
                        ..AudioNormalizationOptions::default()
                    };
                    let normalized =
                        run_with_cli_operation_events("audio.normalize", cli.json, |progress| {
                            app.normalize_audio_use_case(
                                &NormalizeAudioInput {
                                    material_reference: args.reference.clone(),
                                    options: audio_options,
                                },
                                progress,
                            )
                            .map(|result| result.data)
                        })?;
                    if !interactive_preview {
                        break normalized;
                    }
                    let mut preview = PresentationModel::with_title(
                        "Vérification de l'audio avant transcription",
                    )
                    .with_badge(PresentationBadge::info("Écoute recommandée"));
                    preview.add_paragraph(format!("Original : nemo audio play {}", args.reference));
                    preview.add_paragraph(format!(
                        "Version préparée : nemo audio play {} --normalized",
                        args.reference
                    ));
                    preview.add_paragraph(format!(
                        "Profil appliqué : {:?}. Toute nouvelle passe repartira de l'original, jamais de cette dérivation.",
                        audio_options.enhancement
                    ));
                    preview.add_paragraph("Écoute les deux versions, puis accepte la dérivation ou demande une autre passe audio.");
                    emit_presentation(false, &preview)?;
                    if prompt_yes_no(
                        "L'audio préparé est-il suffisamment clair pour lancer Whisper ?",
                    )? {
                        break normalized;
                    }
                    let choices = vec![
                        "Minimal · conversion sans amélioration acoustique".to_owned(),
                        "Speech · amélioration équilibrée".to_owned(),
                        "Lecture Room · réduction du bruit renforcée".to_owned(),
                    ];
                    let selected = prompt_function_key_choice(
                        "Choisis un autre profil (il sera appliqué à l'original)",
                        &choices,
                    )?;
                    enhancement = match selected {
                        0 => nemo_core::AudioEnhancementPreset::Minimal,
                        1 => nemo_core::AudioEnhancementPreset::Speech,
                        2 => nemo_core::AudioEnhancementPreset::LectureRoom,
                        _ => bail!("profil audio sélectionné inconnu"),
                    };
                };
                let input = TranscribeAudioInput {
                    material_reference: args.reference,
                    model_path: model,
                    options,
                    normalization_run_reference: Some(normalized.run.id.short_ref()),
                };
                let outcome =
                    run_with_cli_operation_events("audio.transcribe", cli.json, |progress| {
                        app.transcribe_audio_use_case(&input, progress).map(|result| result.data)
                    })?;
                emit_transcription_summary(cli.json, app, &outcome)?;
            };
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}
