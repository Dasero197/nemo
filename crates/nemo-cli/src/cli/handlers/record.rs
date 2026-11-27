use super::*;

pub(crate) fn run_ingest_record(
    app: &NemoApp,
    record: IngestRecordCommandArgs,
    json: bool,
    no_interactive: bool,
) -> Result<()> {
    let args = match record.command {
        Some(IngestRecordCommand::Devices) => {
            if record.args.session.is_some()
                || record.args.source.is_some()
                || record.args.device.is_some()
                || record.args.duration_seconds.is_some()
            {
                bail!("`ingest record devices` ne prend pas les options de capture");
            }
            let devices =
                app.list_audio_input_devices_use_case(&ListAudioInputDevicesInput {})?.data;
            emit(json, &devices)?;
            return Ok(());
        }
        None => record.args,
    };

    let is_terminal = io::stdin().is_terminal() && io::stdout().is_terminal();
    let bounded_duration = validate_ingest_record_mode(
        args.duration_seconds,
        args.source.is_some(),
        json,
        no_interactive,
        is_terminal,
    )?;
    let bounded = bounded_duration.is_some();

    let source_kind = match args.source.as_deref() {
        Some(source) => validate_ingest_source(source)?,
        None if bounded => bail!(
            "le mode de capture bornée exige --source ; utilise une valeur de provenance connue"
        ),
        None => prompt_ingest_source()?,
    };
    let session = app
        .resolve_session_for_context_use_case(&ResolveSessionForContextInput {
            session_reference: args.session.clone(),
        })?
        .data;
    let course = app
        .show_course_use_case(&ShowCourseInput { course_reference: session.course_id.short_ref() })?
        .data;
    let devices = app.list_audio_input_devices_use_case(&ListAudioInputDevicesInput {})?.data;
    if devices.is_empty() {
        bail!("aucun périphérique d'entrée audio détecté ; vérifie `nemo audio devices`");
    }

    let selected_device = match args.device.as_deref() {
        Some(device_id) => devices
            .iter()
            .find(|device| device.id.as_deref() == Some(device_id))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "périphérique d'entrée `{device_id}` introuvable ; exécute `nemo audio devices`"
                )
            })?,
        None => match devices.iter().find(|device| device.is_default) {
            Some(device) => device,
            None if bounded => {
                bail!("aucun périphérique audio par défaut ; indique un identifiant avec --device")
            }
            None => {
                let mut model = PresentationModel::with_title("Aucun périphérique par défaut")
                    .with_badge(PresentationBadge::warning("Sélection requise"));
                let mut table = PresentationTable::new(["#", "Périphérique", "ID"]);
                for (index, device) in devices.iter().enumerate() {
                    table.add_row([
                        (index + 1).to_string(),
                        device.name.clone(),
                        device.id.as_deref().unwrap_or("identifiant indisponible").to_owned(),
                    ]);
                }
                model.add_table(table);
                emit_presentation(false, &model)?;
                let selection = prompt_line("Numéro du périphérique > ")?;
                let index = selection
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .and_then(|value| value.checked_sub(1))
                    .filter(|index| *index < devices.len())
                    .ok_or_else(|| anyhow::anyhow!("numéro de périphérique invalide"))?;
                let device = &devices[index];
                if device.id.is_none() {
                    bail!(
                        "le périphérique choisi ne fournit pas d'identifiant stable ; sélectionne-le via un backend qui expose un ID ou indique --device"
                    );
                }
                device
            }
        },
    };
    if selected_device.default_config.is_none() {
        bail!(
            "configuration d'entrée indisponible pour `{}` : {}",
            selected_device.name,
            selected_device.configuration_error.as_deref().unwrap_or("raison inconnue")
        );
    }

    let mut preparation = PresentationModel::with_title("Préparation de la capture NEMO")
        .with_badge(PresentationBadge::info("Avant démarrage"));
    let mut details = KeyValueGroup::with_title("Source de capture");
    details
        .add("Cours", course.name.clone())
        .add("Séance", format!("{} ({})", session.title, session.id.short_ref()))
        .add("Périphérique", selected_device.name.clone())
        .add("Source", source_kind.clone());
    if let Some(config) = &selected_device.default_config {
        details.add(
            "Audio",
            format!(
                "{} Hz · {} canal(aux) · {}",
                config.sample_rate_hz, config.channels, config.sample_format
            ),
        );
    }
    preparation.add_key_values(details);
    preparation.add_paragraph(
        "Rappel : assure-toi d'avoir l'autorisation nécessaire avant d'enregistrer les participants.",
    );
    if let Some(duration) = bounded_duration {
        preparation.add_paragraph(format!(
            "Capture bornée : arrêt automatique après {} seconde(s). Ctrl+C interrompt le processus ; la capture restera proposée par `nemo ingest recover`.",
            duration.as_secs(),
        ));
    }
    if !json {
        emit_presentation(false, &preparation)?;
    }
    if !bounded {
        let _confirmation =
            prompt_line("Appuie sur Entrée pour démarrer la capture ; Ctrl+C pour annuler > ")?;
    }

    let selected_device_id = args.device.as_deref().or(selected_device.id.as_deref());
    let (started, mut capture) =
        run_with_cli_operation_events("audio.capture.start", json, |progress| {
            app.begin_audio_capture_with_progress(
                &session.id.to_string(),
                &source_kind,
                selected_device_id,
                progress,
            )
        })?;

    let mut started_model = PresentationModel::with_title("Capture NEMO prête")
        .with_badge(PresentationBadge::success("Capture active"));
    let mut started_details = KeyValueGroup::with_title("Enregistrement");
    started_details
        .add("Cours", started.course_name.clone())
        .add("Séance", format!("{} ({})", started.session_title, started.session_reference))
        .add("Source", started.source_kind.clone())
        .add("Périphérique", started.device.name.clone())
        .add("Job / run", format!("{} / {}", started.job_reference, started.run_id))
        .add("Manifeste", started.manifest_path.clone());
    started_model.add_key_values(started_details);
    if bounded {
        started_model.add_paragraph(format!(
            "Arrêt automatique dans {} seconde(s). Une interruption du processus laissera les artefacts disponibles pour `nemo ingest recover`.",
            bounded_duration.map_or(0, |duration| duration.as_secs()),
        ));
    } else {
        started_model.add_paragraph(
            "Contrôles : p + Entrée = pause ; r + Entrée = reprise ; s + Entrée = arrêt.",
        );
    }
    if !json {
        emit_presentation(false, &started_model)?;
    }

    if let Some(duration) = bounded_duration {
        wait_for_bounded_capture(app, &capture, duration, json)?;
        let outcome = run_with_cli_operation_events("audio.capture.stop", json, |_progress| {
            app.stop_audio_capture(capture)
        })?;
        app.use_reference_use_case(&UseReferenceInput { reference: session.id.to_string() })?;
        return emit_recorded_capture(app, json, &outcome);
    }

    let mut paused = false;
    let mut active_elapsed = Duration::ZERO;
    let mut active_since = Some(Instant::now());

    loop {
        let elapsed =
            active_elapsed + active_since.map(|started| started.elapsed()).unwrap_or_default();
        let seconds = elapsed.as_secs();
        let state = if paused { "pause" } else { "capture" };
        let line = prompt_line(&format!(
            "[{state} · {:02}:{:02}] Commande (p = pause, r = reprise, s = arrêt) > ",
            seconds / 60,
            seconds % 60
        ))?;
        match line.trim().to_ascii_lowercase().as_str() {
            "p" if !paused => {
                run_with_cli_operation_events("audio.capture.pause", false, |_progress| {
                    app.pause_audio_capture(&mut capture)
                })?;
                if let Some(started) = active_since.take() {
                    active_elapsed += started.elapsed();
                }
                paused = true;
                let mut model = PresentationModel::with_title("Capture en pause")
                    .with_badge(PresentationBadge::warning("En pause"));
                model.add_paragraph("La capture peut être reprise avec `r`.");
                emit_presentation(false, &model)?;
            }
            "p" => emit_presentation(
                false,
                &PresentationModel::with_title("La capture est déjà en pause"),
            )?,
            "r" if paused => {
                run_with_cli_operation_events("audio.capture.resume", false, |_progress| {
                    app.resume_audio_capture(&mut capture)
                })?;
                active_since = Some(Instant::now());
                paused = false;
                emit_presentation(
                    false,
                    &PresentationModel::with_title("Capture reprise")
                        .with_badge(PresentationBadge::success("Active")),
                )?;
            }
            "r" => emit_presentation(
                false,
                &PresentationModel::with_title("La capture est déjà active"),
            )?,
            "s" => break,
            "" => continue,
            _ => {
                let mut model = PresentationModel::with_title("Commande inconnue")
                    .with_badge(PresentationBadge::warning("Entrée invalide"));
                model.add_paragraph("Utilise p, r ou s.");
                emit_presentation(false, &model)?;
            }
        }
        let frames = app.audio_capture_frames_written(&capture)?;
        let elapsed =
            active_elapsed + active_since.map(|started| started.elapsed()).unwrap_or_default();
        let mut model = PresentationModel::new();
        let mut group = KeyValueGroup::new();
        group
            .add("Temps actif", format!("{} s", elapsed.as_secs()))
            .add("Frames PCM écrites", frames.to_string());
        model.add_key_values(group);
        emit_presentation(false, &model)?;
    }

    let outcome = run_with_cli_operation_events("audio.capture.stop", false, |_progress| {
        app.stop_audio_capture(capture)
    })?;
    app.use_reference_use_case(&UseReferenceInput { reference: session.id.to_string() })?;

    emit_recorded_capture(app, false, &outcome)
}

pub(crate) fn validate_ingest_record_mode(
    duration_seconds: Option<u64>,
    source_is_explicit: bool,
    json: bool,
    no_interactive: bool,
    is_terminal: bool,
) -> Result<Option<Duration>> {
    if let Some(seconds) = duration_seconds {
        if !(1..=86_400).contains(&seconds) {
            bail!("--duration doit être compris entre 1 et 86 400 secondes");
        }
        if !source_is_explicit {
            bail!("--source est obligatoire avec --duration");
        }
        return Ok(Some(Duration::from_secs(seconds)));
    }
    if json || no_interactive || !is_terminal {
        bail!(
            "`nemo ingest record` exige un terminal interactif ; en mode non interactif, indique --duration et --source"
        );
    }
    Ok(None)
}

fn wait_for_bounded_capture(
    app: &NemoApp,
    capture: &nemo_app::ActiveAudioCapture,
    duration: Duration,
    json: bool,
) -> Result<()> {
    let started_at = Instant::now();
    let stderr_is_terminal = io::stderr().is_terminal();
    let mut tick = 0_usize;
    let poll_interval = Duration::from_secs(1);
    let mut last_bucket = None;

    loop {
        let elapsed = started_at.elapsed();
        if elapsed >= duration {
            break;
        }
        // Vérifie régulièrement le writer/le périphérique au lieu d'attendre la fin
        // de la durée si le backend a déjà signalé une erreur.
        let frames_written = app.audio_capture_frames_written(capture)?;
        let percent = bounded_capture_percent(elapsed, duration);
        let bucket = percent / 10;
        if (stderr_is_terminal && !json) || last_bucket != Some(bucket) {
            let remaining = duration.saturating_sub(elapsed).as_secs();
            render_progress_event(
                ExecutionProgress::percentage(
                    percent,
                    format!(
                        "Capture audio · {} s écoulées · {} s restantes · {} frames",
                        elapsed.as_secs(),
                        remaining,
                        frames_written,
                    ),
                ),
                started_at,
                &mut tick,
                json,
                stderr_is_terminal,
            );
            last_bucket = Some(bucket);
        }
        thread::sleep(poll_interval.min(duration.saturating_sub(elapsed)));
    }

    render_progress_event(
        ExecutionProgress::percentage(
            100,
            "Durée de capture atteinte · finalisation du fichier audio",
        ),
        started_at,
        &mut tick,
        json,
        stderr_is_terminal,
    );
    finish_progress_line(stderr_is_terminal, json);
    Ok(())
}

pub(crate) fn bounded_capture_percent(elapsed: Duration, duration: Duration) -> u8 {
    if duration.is_zero() || elapsed >= duration {
        return 100;
    }
    let numerator = elapsed.as_millis().saturating_mul(100);
    let denominator = duration.as_millis().max(1);
    u8::try_from((numerator / denominator).min(99)).unwrap_or(99)
}

fn emit_recorded_capture(
    app: &NemoApp,
    json: bool,
    outcome: &nemo_app::AudioCaptureOutcome,
) -> Result<()> {
    if json {
        return emit(true, outcome);
    }
    let mut completed = PresentationModel::with_title("Capture importée avec succès")
        .with_badge(PresentationBadge::success("Import terminé"));
    let mut summary = KeyValueGroup::with_title("Ressource audio importée");
    summary
        .add("Capture", outcome.capture_id.clone())
        .add("Ressource", outcome.ingest.material.id.short_ref())
        .add(
            "Job / run",
            format!("{} / {}", outcome.job.id.short_ref(), outcome.run.id.short_ref()),
        )
        .add("Périphérique", outcome.audio.device_name.clone())
        .add(
            "Format",
            format!(
                "{} Hz · {} canal(aux) · {}",
                outcome.audio.sample_rate_hz,
                outcome.audio.channels,
                outcome.audio.input_sample_format
            ),
        )
        .add("Durée", format_duration_ms(outcome.audio.duration_ms))
        .add("Frames", outcome.audio.frames_written.to_string())
        .add("Taille", format_size_bytes(outcome.audio.size_bytes))
        .add("Association séance", if outcome.ingest.session_linked { "liée" } else { "non liée" })
        .add("SHA-256", outcome.ingest.material.sha256.clone())
        .add("Stockage", outcome.ingest.material.stored_path.clone());
    completed.add_key_values(summary);
    emit_presentation(false, &completed)?;
    emit_ingest_next_actions(app, &outcome.ingest.material)
}
