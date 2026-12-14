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
                        try_open_created_file(&path, cli.json);
                    }
                    emit_audio_normalize_outcome(cli.json, &outcome)?;
                }
            };
            Ok(None)
        }
        Command::Transcribe(args) => {
            {
                let interactive = !cli.json
                    && !cli.no_interactive
                    && io::stdin().is_terminal()
                    && io::stdout().is_terminal();
                // Une transcription réussie existe déjà : tout recalculer coûte du
                // temps (local) ou des requêtes du quota (distant). L'utilisateur le
                // décide explicitement. Un run incomplet n'est pas concerné : sa
                // reprise réutilise les morceaux déjà reçus.
                if !args.recompute
                    && let Some(existing) =
                        app.existing_transcription_for_material(&args.reference)?
                    && !confirm_transcription_recompute(&args.reference, &existing, interactive)?
                {
                    return Ok(None);
                }
                // Le moteur, son runtime, le modèle et le Transcribe Set sont vérifiés
                // avant toute normalisation ou autre dérivation coûteuse de l'audio.
                let preflight = run_with_cli_operation_events(
                    "audio.transcribe.preflight",
                    cli.json,
                    |progress| app.preflight_transcription(args.model.as_deref(), progress),
                )?;
                let model_label = match preflight.model() {
                    nemo_app::AsrModelRequirement::Local { .. } => {
                        preflight.preferences().default_model.to_string()
                    }
                    nemo_app::AsrModelRequirement::Remote { identity } => {
                        format!("{} (profil {})", identity.model, identity.profile_id)
                    }
                };
                if let nemo_app::AsrModelRequirement::Remote { identity } = preflight.model() {
                    // Le moteur distant envoie l'audio hors de la machine : l'utilisateur
                    // le sait avant toute normalisation.
                    crate::nemo_eprintln!(
                        "Transcription distante : l'audio normalisé sera envoyé à {} via le profil `{}`.",
                        identity.provider_kind,
                        identity.profile_id
                    );
                }
                let threads =
                    args.threads.unwrap_or(preflight.transcribe_set().common.execution.threads);
                if !(1..=64).contains(&threads) {
                    anyhow::bail!("le nombre de threads doit être compris entre 1 et 64");
                }
                let lexicon_terms = match args.lexicon.as_deref() {
                    Some(path) => read_lexicon_file(path)?,
                    None => Vec::new(),
                };
                let options = TranscriptionOptions {
                    language: preflight.preferences().language.clone(),
                    language_override: args.language,
                    replace_initial_prompt: args.replace_prompt,
                    replace_lexicon: args.replace_lexicon,
                    threads,
                    initial_prompt: args.prompt,
                    lexicon_terms,
                };

                // Prépare une dérivation distincte après validation ASR. En terminal
                // interactif, l'utilisateur peut comparer l'original et la version préparée.
                // Le profil peut changer après l'écoute comparative : chaque nouvelle passe
                // repart toujours de l'original, jamais d'une dérivation précédente.
                let mut enhancement: nemo_core::AudioEnhancementPreset = args.enhance.into();
                let noise_sample_duration_ms =
                    args.noise_sample_seconds.map(|seconds| seconds * 1_000);
                let interactive_preview = interactive;
                let normalized = loop {
                    let audio_options = AudioNormalizationOptions {
                        enhancement,
                        noise_sample_duration_ms,
                        ..AudioNormalizationOptions::default()
                    };
                    // FFmpeg est déterministe : une normalisation réussie aux mêmes
                    // réglages, sur le même original, est réutilisée telle quelle.
                    let reusable = app.find_reusable_audio_normalization(
                        &args.reference,
                        audio_options,
                        &mut |_event| {},
                    )?;
                    let normalized = if let Some(existing) = reusable {
                        if !cli.json {
                            crate::nemo_eprintln!(
                                "Normalisation déjà faite avec ce profil (run {}) : réutilisée sans repasser FFmpeg.",
                                existing.run.id.short_ref()
                            );
                        }
                        existing
                    } else {
                        run_with_cli_operation_events("audio.normalize", cli.json, |progress| {
                            app.normalize_audio_use_case(
                                &NormalizeAudioInput {
                                    material_reference: args.reference.clone(),
                                    options: audio_options,
                                },
                                progress,
                            )
                            .map(|result| result.data)
                        })?
                    };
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
                        "Moteur retenu : {} · modèle {} · Transcribe Set {}",
                        preflight.preferences().default_engine,
                        model_label,
                        preflight.transcribe_set().id,
                    ));
                    preview.add_paragraph(format!(
                        "Profil audio appliqué : {:?}. Toute nouvelle passe repartira de l'original, jamais de cette dérivation.",
                        audio_options.enhancement
                    ));
                    preview.add_paragraph("Écoute les deux versions, puis accepte la dérivation ou demande une autre passe audio.");
                    emit_presentation(false, &preview)?;
                    if prompt_yes_no(
                        "L'audio préparé est-il suffisamment clair pour lancer le moteur ASR sélectionné ?",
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
                    preflight,
                    options,
                    normalization_run_reference: Some(normalized.run.id.short_ref()),
                };
                let outcome =
                    run_with_cli_operation_events("audio.transcribe", cli.json, |progress| {
                        app.transcribe_audio_use_case(&input, progress).map(|result| result.data)
                    })?;
                emit_transcription_summary(cli.json, app, &outcome)?;
            }
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}

/// Une transcription réussie existe déjà. En terminal, demande s'il faut la
/// recalculer ; sinon refuse et indique `--recompute`. `false` : ne rien faire.
fn confirm_transcription_recompute(
    reference: &str,
    existing: &nemo_app::ExistingTranscription,
    interactive: bool,
) -> Result<bool> {
    let state = if existing.approved { "approuvée" } else { "en attente de validation" };
    let model = existing.model.as_deref().map(|model| format!(" · {model}")).unwrap_or_default();
    let summary = format!(
        "Une transcription existe déjà pour {reference} : run {} ({}{model}) du {}, {state}.",
        existing.run_reference,
        existing.engine,
        existing.created_at.format("%Y-%m-%d %H:%M UTC"),
    );
    if !interactive {
        bail!(
            "{summary} Relance avec `--recompute` pour tout retranscrire ; pour la consulter : `nemo transcript show {reference}`."
        );
    }
    crate::nemo_eprintln!("{summary}");
    let options = [
        format!("Garder la transcription existante (consulter : nemo transcript show {reference})"),
        "Tout retranscrire : nouveau calcul complet (en distant, de nouvelles requêtes sur le quota)"
            .to_owned(),
    ];
    Ok(prompt_function_key_choice("Retranscrire cette ressource ?", &options)? == 1)
}
