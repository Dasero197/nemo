//! Dispatch des commandes audio de Nemo.
use super::*;
use nemo_fs::ReadablePath;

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
                        bail!(
                            "ressource audio introuvable : {audio_id} ; `nemo audio show` demande la référence affichée par `nemo audio list`, pas le nom du fichier"
                        );
                    }
                    let outcome = app
                        .show_audio_resource_use_case(&ShowMaterialInput {
                            material_reference: audio_id,
                        })?
                        .data;
                    let jobs = app.list_processing_jobs_for_material(outcome.material_id)?;
                    emit_audio_show(cli.json, &outcome, &jobs)?;
                }
                AudioCommand::Inspect { references } => {
                    batch::for_each(cli, "Inspection audio", &references, |reference| {
                        let input = InspectAudioInput { material_reference: reference.to_owned() };
                        let result =
                            run_with_cli_operation_events("audio.inspect", cli.json, |progress| {
                                app.inspect_audio_use_case(&input, progress)
                                    .map(|result| result.data)
                            })?;
                        emit_audio_inspect_outcome(cli.json, &result)
                    })?;
                }
                AudioCommand::Play { reference, normalized } => {
                    let path = app.resolve_audio_playback_path(&reference, normalized)?;
                    let opened = open_in_system_app(&path)?;
                    let path_text = opened.readable();
                    emit_outcome(
                        cli.json,
                        "Audio ouvert",
                        nemo_core::PresentationBadge::success("OUVERT"),
                        vec![format!(
                            "L'audio {} est ouvert dans l'application du système : {path_text}.",
                            if normalized { "normalisé" } else { "d'origine" }
                        )],
                        &serde_json::json!({
                            "status": "opened",
                            "kind": if normalized { "normalized" } else { "original" },
                            "path": path_text,
                        }),
                    )?;
                }
                AudioCommand::Normalize {
                    references,
                    enhance,
                    open,
                    noise_sample_seconds,
                    voice_enhancement,
                } => {
                    let (enhancement, voice_enhancement) = resolve_audio_choice(
                        app,
                        cli,
                        enhance,
                        voice_enhancement,
                        noise_sample_seconds,
                    )?;
                    let options = AudioNormalizationOptions {
                        enhancement,
                        noise_sample_duration_ms: noise_sample_seconds
                            .map(|seconds| seconds * 1_000),
                        voice_enhancement,
                        ..AudioNormalizationOptions::default()
                    };
                    batch::for_each_restartable(
                        cli,
                        "Normalisation audio",
                        &references,
                        |reference| hints::audio_normalize(reference).to_string(),
                        |reference| {
                            let input = NormalizeAudioInput {
                                material_reference: reference.to_owned(),
                                options,
                            };
                            let outcome = run_with_cli_operation_events(
                                "audio.normalize",
                                cli.json,
                                |progress| {
                                    app.normalize_audio_use_case(&input, progress)
                                        .map(|result| result.data)
                                },
                            )?;
                            if open {
                                let path = app.vault().resolve_relative(&outcome.output_path)?;
                                try_open_created_file(&path, cli.json);
                            }
                            emit_audio_normalize_outcome(cli.json, &outcome)
                        },
                    )?;
                }
            };
            Ok(None)
        }
        Command::Transcribe(args) => {
            // Moteur ponctuel : le runtime ASR de cette commande est construit
            // avec lui ; la configuration n'est pas modifiée.
            if let Some(requested) = args.engine {
                let engine = app.use_asr_engine_for_this_run(requested.into())?;
                if !cli.json {
                    let _shown = output::emit_notice_to_stderr(
                        false,
                        output::PresentationEventClass::Notification,
                        &format!("{engine} pour cette commande (configuration inchangée)"),
                        "Moteur ASR",
                        nemo_core::BadgeTone::Info,
                    );
                }
            }
            batch::for_each_restartable(
                cli,
                "Transcription",
                &args.references,
                |reference| hints::transcribe(reference).to_string(),
                |reference| transcribe_material(app, cli, &args, reference),
            )?;
            Ok(None)
        }
        other => Ok(Some(other)),
    }
}

/// Transcrit une ressource audio : garde de recalcul, vérification ASR,
/// normalisation (réutilisée si possible), puis transcription.
fn transcribe_material(
    app: &NemoApp,
    cli: &DispatchOptions,
    args: &TranscribeArgs,
    reference: &str,
) -> Result<()> {
    let interactive = can_ask(cli.json, cli.no_interactive);
    // Une transcription réussie existe déjà : tout recalculer coûte du
    // temps (local) ou des requêtes du quota (distant). L'utilisateur le
    // décide explicitement. Un run incomplet n'est pas concerné : sa
    // reprise réutilise les morceaux déjà reçus.
    // `--yes` vaut accord, comme pour les autres confirmations.
    if !args.recompute
        && !cli.yes
        && let Some(existing) = app.existing_transcription_for_material(reference)?
        && !confirm_transcription_recompute(reference, &existing, interactive)?
    {
        crate::nemo_eprintln!("Transcription existante conservée pour {reference}.");
        return Ok(());
    }
    // Le moteur, son runtime, le modèle et le profil technique sont vérifiés
    // avant toute normalisation ou autre dérivation coûteuse de l'audio.
    let preflight =
        run_with_cli_operation_events("audio.transcribe.preflight", cli.json, |progress| {
            app.preflight_transcription(args.model.as_deref(), progress)
        })?;
    let model_label =
        preflight_model_label(preflight.model(), &preflight.preferences().default_model);
    if let Some(notice) = remote_audio_notice(preflight.model()) {
        // Le moteur distant envoie l'audio hors de la machine : l'utilisateur
        // le sait avant toute normalisation.
        crate::nemo_eprintln!("{notice}");
    }
    let threads = args.threads.unwrap_or(preflight.transcribe_set().common.execution.threads);
    if !(1..=64).contains(&threads) {
        anyhow::bail!("le nombre de threads doit être compris entre 1 et 64");
    }
    let lexicon_terms = match args.lexicon.as_deref() {
        Some(path) => read_lexicon_file(path)?,
        None => Vec::new(),
    };
    // Profil audio et débruitage vocal : options de la commande, sinon
    // `nemo config audio` ; le débruiteur est vérifié avant toute normalisation.
    let (mut enhancement, voice_enhancement) = resolve_audio_choice(
        app,
        cli,
        args.enhance,
        args.voice_enhancement,
        args.noise_sample_seconds,
    )?;
    let options = TranscriptionOptions {
        language: preflight.preferences().language.clone(),
        language_override: args.language.clone(),
        replace_initial_prompt: args.replace_prompt,
        replace_lexicon: args.replace_lexicon,
        threads,
        initial_prompt: args.prompt.clone(),
        lexicon_terms,
    };

    // Prépare une dérivation distincte après validation ASR. En terminal
    // interactif, l'utilisateur peut comparer l'original et la version préparée.
    // Le profil peut changer après l'écoute comparative : chaque nouvelle passe
    // repart toujours de l'original, jamais d'une dérivation précédente.
    let noise_sample_duration_ms = args.noise_sample_seconds.map(|seconds| seconds * 1_000);
    let interactive_preview = interactive;
    let normalized = loop {
        let audio_options = AudioNormalizationOptions {
            enhancement,
            noise_sample_duration_ms,
            voice_enhancement,
            ..AudioNormalizationOptions::default()
        };
        // FFmpeg est déterministe : une normalisation réussie aux mêmes
        // réglages, sur le même original, est réutilisée telle quelle.
        let reusable =
            app.find_reusable_audio_normalization(reference, audio_options, &mut |_event| {})?;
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
                        material_reference: reference.to_owned(),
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
        let mut preview =
            PresentationModel::with_title("Vérification de l'audio avant transcription")
                .with_badge(PresentationBadge::info("Écoute recommandée"));
        preview.add_paragraph(format!(
            "Original : `{}`",
            crate::cli::hints::audio_play(reference, false)
        ));
        preview.add_paragraph(format!(
            "Version préparée : `{}`",
            crate::cli::hints::audio_play(reference, true)
        ));
        preview.add_paragraph(preflight_engine_line(
            preflight.preferences().default_engine,
            &model_label,
            &preflight.transcribe_set().id,
        ));
        preview.add_paragraph(format!(
            "Profil audio appliqué : {}. Toute nouvelle passe repartira de l'original, jamais de cette dérivation.",
            nemo_core::audio_profile_name(audio_options.enhancement)
        ));
        if let Some(enhancement) = audio_options.voice_enhancement {
            preview.add_paragraph(format!(
                "Débruitage vocal : {}, à la place de la réduction de bruit du profil.",
                describe_voice_enhancement(enhancement)
            ));
        }
        preview.add_paragraph("Écoute les deux versions, puis accepte la dérivation ou demande une autre passe audio.");
        emit_presentation(false, &preview)?;
        if prompt_yes_no_or_cancel(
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
        material_reference: reference.to_owned(),
        preflight,
        options,
        normalization_run_reference: Some(normalized.run.id.short_ref()),
        allow_sensitive_remote: args.allow_sensitive_remote,
    };
    let outcome = run_with_cli_operation_events("audio.transcribe", cli.json, |progress| {
        app.transcribe_audio_use_case(&input, progress).map(|result| result.data)
    })?;
    emit_transcription_summary(cli.json, app, &outcome)?;
    Ok(())
}

/// Profil audio et débruitage vocal d'une normalisation : options de la
/// commande, sinon `nemo config audio`. Le débruiteur retenu est vérifié (outil,
/// modèle) avant toute normalisation.
fn resolve_audio_choice(
    app: &NemoApp,
    cli: &DispatchOptions,
    enhance: Option<AudioEnhancementArg>,
    voice_enhancement: Option<VoiceEnhancementChoice>,
    noise_sample_seconds: Option<u64>,
) -> Result<(nemo_core::AudioEnhancementPreset, Option<nemo_core::VoiceEnhancement>)> {
    let preferences = super::super::configuration::audio_preferences()?;
    let (profile, selected) =
        select_audio_choice(&preferences, enhance, voice_enhancement, noise_sample_seconds)?;
    let Some((method, origin)) = selected else {
        return Ok((profile, None));
    };
    let enhancement = preferences.voice_enhancement_with(method);
    let tool =
        run_with_cli_progress_only("audio.voice_enhancement.preflight", cli.json, |progress| {
            app.preflight_voice_enhancement(enhancement, progress)
        })?;
    if !cli.json {
        crate::nemo_eprintln!(
            "Débruitage vocal : {} ({}, {origin}).",
            describe_voice_enhancement(enhancement),
            tool.version
        );
    }
    Ok((profile, Some(enhancement)))
}

/// Profil audio et débruiteur retenus (avec l'origine du débruiteur) : l'option
/// de la commande l'emporte sur `nemo config audio`. `--noise-sample-seconds`
/// règle la réduction de bruit du profil, que remplace tout débruiteur : le
/// combiner à l'un d'eux est refusé plutôt qu'ignoré.
fn select_audio_choice(
    preferences: &nemo_core::AudioPreferences,
    enhance: Option<AudioEnhancementArg>,
    voice_enhancement: Option<VoiceEnhancementChoice>,
    noise_sample_seconds: Option<u64>,
) -> Result<(
    nemo_core::AudioEnhancementPreset,
    Option<(nemo_core::VoiceEnhancementMethod, &'static str)>,
)> {
    let profile = enhance.map_or(preferences.profile, Into::into);
    let (method, origin) = match voice_enhancement {
        Some(choice) => (choice.into(), "demandé pour cette commande"),
        None => (preferences.voice_enhancement, "défaut de `nemo config audio`"),
    };
    let Some(method) = method else {
        return Ok((profile, None));
    };
    let name = nemo_core::voice_enhancement_name(Some(method));
    if noise_sample_seconds.is_some() {
        if voice_enhancement.is_none() {
            bail!(
                "--noise-sample-seconds règle la réduction de bruit du profil, que remplace le débruitage vocal par défaut ({name}) ; ajoute `--voice-enhancement none` pour l'utiliser"
            );
        }
        bail!(
            "--noise-sample-seconds et `--voice-enhancement {name}` s'excluent : le débruiteur remplace la réduction de bruit du profil"
        );
    }
    Ok((profile, Some((method, origin))))
}

fn describe_voice_enhancement(enhancement: nemo_core::VoiceEnhancement) -> String {
    match enhancement {
        nemo_core::VoiceEnhancement::Rnnoise(settings) => format!(
            "RNNoise, modèle {}, mélange {} %",
            settings.model.as_str(),
            settings.mix_percent
        ),
        nemo_core::VoiceEnhancement::DeepFilter(settings) => format!(
            "DeepFilterNet3, atténuation limitée à {} dB{}",
            settings.attenuation_limit_db,
            if settings.post_filter { ", post-filtre" } else { "" }
        ),
    }
}

/// Ce que change un recalcul pour la révision approuvée d'un run existant : le
/// nouveau run devient la cible de `transcript show`, `edit`, `validate` et
/// `reconcile`, alors que les digests gardent l'ancienne révision jusqu'à la
/// validation du nouveau run.
fn recompute_consequence(reference: &str, approved: bool) -> String {
    if !approved {
        return String::new();
    }
    let validate = crate::cli::hints::transcript_validate(reference);
    format!(
        " Les digests gardent la révision approuvée actuelle tant que le nouveau run n'est pas validé (`{validate}`)."
    )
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
        crate::cli::format_instant(&existing.created_at),
    );
    let show = crate::cli::hints::transcript_show(reference);
    let consequence = recompute_consequence(reference, existing.approved_in_any_run);
    if !interactive {
        bail!(
            "{summary} Relance avec `--recompute` (ou `--yes`) pour tout retranscrire ; pour la consulter : `{show}`.{consequence}"
        );
    }
    crate::nemo_eprintln!("{summary}");
    let options = [
        format!("Garder la transcription existante (consulter : `{show}`)"),
        format!(
            "Tout retranscrire : nouveau calcul complet (en distant, de nouvelles requêtes sur le quota).{consequence}"
        ),
    ];
    Ok(prompt_function_key_choice("Retranscrire cette ressource ?", &options)? == 1)
}

/// Modèle annoncé par le préflight : le modèle local par défaut, ou le modèle
/// du profil distant avec son identifiant.
fn preflight_model_label(
    requirement: &nemo_app::AsrModelRequirement,
    local_model: &impl std::fmt::Display,
) -> String {
    match requirement {
        nemo_app::AsrModelRequirement::Local { .. } => local_model.to_string(),
        nemo_app::AsrModelRequirement::Remote { identity } => {
            format!("{} (profil {})", identity.model, identity.profile_id)
        }
    }
}

/// Avertissement du moteur distant, qui envoie l'audio hors de la machine ;
/// `None` pour un moteur local.
fn remote_audio_notice(requirement: &nemo_app::AsrModelRequirement) -> Option<String> {
    let nemo_app::AsrModelRequirement::Remote { identity } = requirement else {
        return None;
    };
    Some(format!(
        "Transcription distante : l'audio normalisé sera envoyé à {} via le profil `{}`.",
        identity.provider_kind, identity.profile_id
    ))
}

/// Ligne « moteur retenu » de la vérification avant transcription.
fn preflight_engine_line(
    engine: impl std::fmt::Display,
    model_label: &str,
    transcribe_set: &str,
) -> String {
    format!("Moteur retenu : {engine} · modèle {model_label} · profil technique {transcribe_set}")
}

#[cfg(test)]
mod preflight_summary_tests {
    use super::*;

    fn local() -> nemo_app::AsrModelRequirement {
        nemo_app::AsrModelRequirement::Local {
            path: std::path::PathBuf::from("modele.bin"),
            sha256: "0".repeat(64),
            size_bytes: 1,
        }
    }

    fn remote() -> nemo_app::AsrModelRequirement {
        nemo_app::AsrModelRequirement::Remote {
            identity: nemo_core::RemoteModelIdentity {
                profile_id: "gem-a".to_owned(),
                provider_kind: "gemini".to_owned(),
                model: "gemini-test".to_owned(),
            },
        }
    }

    #[test]
    fn a_local_engine_names_its_model_and_warns_of_nothing() {
        assert_eq!(preflight_model_label(&local(), &"large-v3"), "large-v3");
        assert_eq!(remote_audio_notice(&local()), None);
        assert_eq!(
            preflight_engine_line("whisper-cpp", "large-v3", "defaut"),
            "Moteur retenu : whisper-cpp · modèle large-v3 · profil technique defaut"
        );
    }

    #[test]
    fn a_remote_engine_names_its_profile_and_warns_that_audio_leaves_the_machine() {
        assert_eq!(preflight_model_label(&remote(), &"large-v3"), "gemini-test (profil gem-a)");
        let notice = remote_audio_notice(&remote()).unwrap_or_default();
        assert_eq!(
            notice,
            "Transcription distante : l'audio normalisé sera envoyé à gemini via le profil `gem-a`."
        );
    }
}

#[cfg(test)]
mod recompute_tests {
    use super::{
        AudioEnhancementArg, VoiceEnhancementChoice, recompute_consequence, select_audio_choice,
    };
    use nemo_core::{AudioEnhancementPreset, AudioPreferences, VoiceEnhancementMethod};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn preferences(
        voice_enhancement: Option<VoiceEnhancementMethod>,
    ) -> Result<AudioPreferences, Box<dyn std::error::Error>> {
        let mut preferences = AudioPreferences::from_layers(
            &nemo_config::defaults().user_defaults,
            &std::collections::BTreeMap::new(),
        )?;
        preferences.voice_enhancement = voice_enhancement;
        Ok(preferences)
    }

    #[test]
    fn a_noise_preamble_is_refused_with_any_voice_enhancer() -> TestResult {
        // Défaut de `nemo config audio` : le message propose `none`.
        let defaults = preferences(Some(VoiceEnhancementMethod::Rnnoise))?;
        let error = select_audio_choice(&defaults, None, None, Some(3))
            .err()
            .ok_or("refus attendu")?
            .to_string();
        assert!(error.contains("--voice-enhancement none"), "{error}");
        // Option de la commande : les deux options s'excluent.
        let error = select_audio_choice(
            &preferences(None)?,
            None,
            Some(VoiceEnhancementChoice::DeepFilter),
            Some(3),
        )
        .err()
        .ok_or("refus attendu")?
        .to_string();
        assert!(error.contains("s'excluent"), "{error}");
        // Sans débruiteur, le préambule reste permis.
        let (_, selected) =
            select_audio_choice(&defaults, None, Some(VoiceEnhancementChoice::None), Some(3))?;
        assert!(selected.is_none());
        assert!(select_audio_choice(&preferences(None)?, None, None, Some(3)).is_ok());
        Ok(())
    }

    #[test]
    fn the_command_options_win_over_the_configured_defaults() -> TestResult {
        let defaults = preferences(Some(VoiceEnhancementMethod::Rnnoise))?;
        let method = |choice| -> Result<_, Box<dyn std::error::Error>> {
            let (_, selected) = select_audio_choice(&defaults, None, choice, None)?;
            Ok(selected.map(|(method, _)| method))
        };
        assert_eq!(method(None)?, Some(VoiceEnhancementMethod::Rnnoise));
        assert_eq!(
            method(Some(VoiceEnhancementChoice::DeepFilter))?,
            Some(VoiceEnhancementMethod::DeepFilter)
        );
        assert_eq!(method(Some(VoiceEnhancementChoice::None))?, None);
        let (profile, _) =
            select_audio_choice(&defaults, Some(AudioEnhancementArg::Minimal), None, None)?;
        assert_eq!(profile, AudioEnhancementPreset::Minimal);
        Ok(())
    }

    #[test]
    fn recompute_consequence_warns_only_when_a_run_is_approved() {
        assert_eq!(recompute_consequence("cours", false), "");
        let text = recompute_consequence("cours", true);
        assert!(text.contains("digests gardent la révision approuvée"), "{text}");
        assert!(text.contains("`nemo transcript validate"), "{text}");
    }
}
