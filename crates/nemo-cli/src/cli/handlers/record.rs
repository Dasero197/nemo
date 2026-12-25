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
                || record.args.sensitive
                || record.args.device.is_some()
                || record.args.duration_seconds.is_some()
                || record.args.noise_sample_seconds.is_some()
            {
                bail!("`ingest record devices` ne prend pas les options de capture");
            }
            let devices =
                app.list_audio_input_devices_use_case(&ListAudioInputDevicesInput {})?.data;
            emit_audio_input_devices(json, &devices)?;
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
    let noise_sample_duration_ms = resolve_record_noise_sample(
        args.noise_sample_seconds,
        json,
        no_interactive,
        bounded_duration,
    )?;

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
                let choices = devices
                    .iter()
                    .map(|device| {
                        format!(
                            "{} · {}",
                            device.name,
                            device.id.as_deref().unwrap_or("identifiant indisponible")
                        )
                    })
                    .collect::<Vec<_>>();
                let index = prompt_function_key_choice(
                    "Aucun périphérique par défaut · sélectionne une entrée",
                    &choices,
                )?;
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
        preparation.add_paragraph(bounded_capture_notice(duration));
    }
    if !json {
        emit_presentation(false, &preparation)?;
    }
    if !bounded && !prompt_yes_no("Démarrer la capture audio maintenant ?")? {
        bail!("capture annulée avant démarrage");
    }

    let selected_device_id = args.device.as_deref().or(selected_device.id.as_deref());
    let (started, mut capture) =
        run_with_cli_operation_events("audio.capture.start", json, |progress| {
            app.begin_audio_capture_with_noise_sample_and_progress(
                &session.id.to_string(),
                &source_kind,
                selected_device_id,
                noise_sample_duration_ms,
                args.sensitive,
                progress,
            )
        })?;

    // Après Ctrl+C ou SIGTERM, la finalisation est protégée mais le processus quitterait dès
    // qu'elle se termine, avant que la ressource importée soit affichée : la retenue garde
    // le processus jusqu'à l'affichage du résultat.
    let exit_hold = crate::cli::shutdown::ExitHold::arm("Affichage de la capture importée");
    // Toute erreur après le démarrage tente quand même de finaliser la capture : ce qui a
    // été enregistré est importé, ou reste récupérable par `nemo ingest recover`.
    let control = run_capture_until_stop(
        app,
        &mut capture,
        &started,
        noise_sample_duration_ms,
        bounded_duration,
        json,
    );
    let event_json = json && bounded_duration.is_some();
    let stopped = run_with_cli_operation_events("audio.capture.stop", event_json, |_progress| {
        app.stop_audio_capture(capture)
    });
    let outcome = match (control, stopped) {
        (Ok(()), stopped) => stopped?,
        (Err(error), Ok(outcome)) => {
            if let Err(emit_error) = emit_recorded_capture(app, event_json, &outcome) {
                tracing::warn!(%emit_error, "résultat de la capture finalisée non affiché");
            }
            exit_hold.release();
            return Err(error.context(
                "capture interrompue par une erreur ; l'enregistrement déjà capturé a été finalisé et importé",
            ));
        }
        (Err(error), Err(stop_error)) => {
            return Err(error.context(format!(
                "capture interrompue ; sa finalisation a aussi échoué ({}) : elle reste récupérable avec `nemo ingest recover`",
                error_text(&stop_error)
            )));
        }
    };
    app.use_reference_use_case(&UseReferenceInput { reference: session.id.to_string() })?;
    show_result_then_leave(
        || emit_recorded_capture(app, event_json, &outcome),
        || exit_hold.release(),
        nemo_shutdown::token().is_requested(),
    )
}

/// Temps de capture exacte à zéro au bout duquel Nemo prévient que le microphone est muet.
const SILENCE_WARNING_AFTER: Duration = Duration::from_secs(5);

/// Conseil pour une capture qui ne contient que des zéros : l'autorisation d'accès au
/// microphone refusée par le système, la cause la plus courante, avec le réglage de la
/// plateforme. `os` est `std::env::consts::OS`.
fn silent_capture_advice(os: &str) -> String {
    let cause = match os {
        "macos" => {
            "macOS refuse sans doute le microphone à ton terminal : ouvre Réglages Système, \
             Confidentialité et sécurité, Microphone, et autorise l'application de terminal \
             qui lance Nemo."
        }
        "windows" => {
            "Windows refuse sans doute le microphone aux applications de bureau : ouvre \
             Paramètres, Confidentialité et sécurité, Microphone, et autorise l'accès des \
             applications de bureau."
        }
        _ => {
            "Le microphone est sans doute coupé (interrupteur, volume à zéro) ou le mauvais \
             périphérique est choisi : liste-les avec `nemo ingest record devices`."
        }
    };
    format!("Le microphone ne fournit que du silence exact. {cause}")
}

/// Surveille la capture pendant son déroulement : vérifie que le writer et le périphérique
/// vivent, et prévient une seule fois quand le système ne fournit que des zéros.
struct CaptureWatch {
    started: Instant,
    warned: bool,
    json: bool,
}

impl CaptureWatch {
    fn new(json: bool) -> Self {
        Self { started: Instant::now(), warned: false, json }
    }

    fn poll(&mut self, app: &NemoApp, capture: &nemo_app::ActiveAudioCapture) -> Result<u64> {
        let frames = app.audio_capture_frames_written(capture)?;
        if !self.warned
            && self.started.elapsed() >= SILENCE_WARNING_AFTER
            && app.audio_capture_is_silent(capture)
        {
            self.warned = true;
            tracing::warn!("la capture ne contient que des zéros depuis plusieurs secondes");
            if !self.json {
                super::output::finish_transient_stderr()?;
                let mut model = PresentationModel::with_title("Capture muette")
                    .with_badge(PresentationBadge::warning("Silence"));
                model.add_paragraph(format!(
                    "{} Arrête la capture, corrige le réglage, puis relance `nemo ingest record`.",
                    silent_capture_advice(std::env::consts::OS)
                ));
                emit_presentation(false, &model)?;
            }
        }
        Ok(frames)
    }
}

/// Affiche le résultat, libère la retenue de sortie, puis rend le code d'une interruption
/// quand l'arrêt a été demandé : la capture est bien importée, mais la commande n'a pas
/// été menée jusqu'à la fin voulue. L'ordre compte : libérer avant d'afficher laisserait
/// le superviseur quitter le processus avant que le résultat soit écrit.
fn show_result_then_leave(
    show: impl FnOnce() -> Result<()>,
    release: impl FnOnce(),
    stop_requested: bool,
) -> Result<()> {
    let shown = show();
    release();
    shown?;
    if stop_requested {
        return Err(anyhow::Error::from(nemo_shutdown::Interrupted));
    }
    Ok(())
}

/// Phase active d'une capture démarrée : préambule de bruit, panneau, puis attente de la
/// durée fixée ou des commandes de l'utilisateur. Ne finalise jamais la capture.
fn run_capture_until_stop(
    app: &NemoApp,
    capture: &mut nemo_app::ActiveAudioCapture,
    started: &nemo_app::AudioCaptureStarted,
    noise_sample_duration_ms: Option<u64>,
    bounded_duration: Option<Duration>,
    json: bool,
) -> Result<()> {
    let bounded = bounded_duration.is_some();
    let mut watch = CaptureWatch::new(json);
    if let Some(sample_duration_ms) = noise_sample_duration_ms {
        if !json {
            let mut model = PresentationModel::with_title("Mesure du bruit ambiant")
                .with_badge(PresentationBadge::info("Préambule en cours"));
            model.add_paragraph(format!(
                "Reste silencieux pendant {}. Le préambule sera conservé dans l'enregistrement et servira uniquement à calibrer la réduction du bruit.",
                count_noun(sample_duration_ms / 1_000, "seconde", "secondes")
            ));
            emit_presentation(false, &model)?;
        }
        wait_for_noise_sample(app, capture, &mut watch, sample_duration_ms, json)?;
    }

    // Détermine le mode de contrôle avant d'afficher le panneau : celui-ci doit
    // annoncer uniquement les commandes réellement disponibles sur ce terminal.
    let function_key_reader = if bounded { None } else { FunctionKeyReader::try_new()? };

    let mut started_model = PresentationModel::with_title("Capture NEMO prête")
        .with_badge(PresentationBadge::success("Capture active"));
    let mut started_details = KeyValueGroup::with_title("Enregistrement");
    started_details
        .add("Cours", started.course_name.clone())
        .add("Séance", format!("{} ({})", started.session_title, started.session_reference))
        .add("Source", started.source_kind.clone())
        .add("Périphérique", started.device.name.clone())
        .add("Job / run", format!("{} / {}", started.job_reference, short_or_full(&started.run_id)))
        .add("Manifeste", started.manifest_path.clone());
    started_model.add_key_values(started_details);
    if bounded {
        started_model
            .add_paragraph(bounded_capture_started_notice(bounded_duration.unwrap_or_default()));
    } else {
        started_model.add_paragraph(capture_controls_hint(function_key_reader.is_some()));
    }
    if !json {
        emit_presentation(false, &started_model)?;
    }

    if let Some(duration) = bounded_duration {
        return wait_for_bounded_capture(app, capture, &mut watch, duration, json);
    }
    run_capture_control_loop(app, capture, &mut watch, function_key_reader)
}

fn resolve_record_noise_sample(
    explicit_seconds: Option<u64>,
    json_output: bool,
    no_interactive: bool,
    bounded_duration: Option<Duration>,
) -> Result<Option<u64>> {
    let seconds = match explicit_seconds {
        Some(seconds) => Some(seconds),
        None if json_output
            || no_interactive
            || !io::stdin().is_terminal()
            || !io::stdout().is_terminal() =>
        {
            None
        }
        None => {
            if !prompt_yes_no_or_cancel(
                "Enregistrer un préambule de bruit ambiant avant le début du cours ?",
            )? {
                None
            } else {
                let choices = ["5 secondes", "10 secondes", "15 secondes", "20 secondes"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                let selected = prompt_function_key_choice("Durée du préambule de bruit", &choices)?;
                Some(
                    [5_u64, 10, 15, 20]
                        .get(selected)
                        .copied()
                        .context("durée de préambule sélectionnée indisponible")?,
                )
            }
        }
    };

    seconds
        .map(|seconds| validate_record_noise_sample_seconds(seconds, bounded_duration))
        .transpose()
}

fn validate_record_noise_sample_seconds(
    seconds: u64,
    bounded_duration: Option<Duration>,
) -> Result<u64> {
    if !matches!(seconds, 5 | 10 | 15 | 20) {
        bail!("la durée du préambule de bruit doit être 5, 10, 15 ou 20 secondes");
    }
    if bounded_duration.is_some_and(|duration| duration <= Duration::from_secs(seconds)) {
        bail!("la durée de capture du cours doit être supérieure au préambule de bruit");
    }
    seconds.checked_mul(1_000).context("durée du préambule de bruit trop grande")
}

fn wait_for_noise_sample(
    app: &NemoApp,
    capture: &mut nemo_app::ActiveAudioCapture,
    watch: &mut CaptureWatch,
    sample_duration_ms: u64,
    json_output: bool,
) -> Result<()> {
    let started = Instant::now();
    let expected = Duration::from_millis(sample_duration_ms);
    let mut last_render = Instant::now();
    while started.elapsed() < expected {
        if capture.shutdown_requested() {
            if !json_output {
                super::output::finish_transient_stderr()?;
            }
            return Ok(());
        }
        // Vérifie régulièrement que le writer est toujours vivant pendant le préambule.
        watch.poll(app, capture)?;
        if !json_output && last_render.elapsed() >= Duration::from_millis(250) {
            let remaining = expected.saturating_sub(started.elapsed()).as_secs_f64().ceil() as u64;
            super::output::render_transient_progress_stderr(
                &format!("REC · mesure du bruit ambiant · encore {remaining} s"),
                "Préambule audio",
                nemo_core::BadgeTone::Info,
                true,
            )?;
            last_render = Instant::now();
        }
        thread::sleep(Duration::from_millis(100));
    }
    if !json_output {
        super::output::finish_transient_stderr()?;
    }
    // Le writer peut avoir démarré légèrement après la création de la session.
    // On attend une marge courte et on vérifie la quantité réellement écrite.
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match app.complete_audio_capture_noise_sample(capture) {
            Ok(()) => break,
            Err(error) if Instant::now() < deadline => {
                let _ = error;
                thread::sleep(Duration::from_millis(100));
            }
            Err(error) => return Err(error.into()),
        }
    }
    if !json_output {
        let mut model = PresentationModel::with_title("Préambule audio terminé")
            .with_badge(PresentationBadge::success("Bruit de référence capturé"));
        model.add_paragraph(
            "Le préambule reste dans le fichier audio. Il sera utilisé uniquement pour apprendre le profil de bruit pendant la normalisation.",
        );
        emit_presentation(false, &model)?;
    }
    Ok(())
}

fn run_capture_control_loop(
    app: &NemoApp,
    capture: &mut nemo_app::ActiveAudioCapture,
    watch: &mut CaptureWatch,
    function_key_reader: Option<FunctionKeyReader>,
) -> Result<()> {
    // La capture est pilotée par l'utilisateur : son temps ne compte pas comme
    // une tâche longue à notifier.
    let _interaction = nemo_notify::interaction();
    if let Some(mut reader) = function_key_reader {
        return run_capture_function_key_loop(app, capture, watch, &mut reader);
    }
    run_capture_line_loop(app, capture, watch)
}

/// Avis avant le démarrage d'une capture bornée : Ctrl+C arrête et importe, il ne laisse
/// rien à récupérer. `nemo ingest recover` ne sert qu'après un arrêt brutal.
fn bounded_capture_notice(duration: Duration) -> String {
    format!(
        "Capture bornée : arrêt automatique après {} seconde(s). Ctrl+C arrête la capture plus tôt : elle est alors finalisée et importée comme ressource. `nemo ingest recover` ne sert qu'après un arrêt brutal (processus tué, coupure de courant).",
        duration.as_secs(),
    )
}

fn bounded_capture_started_notice(duration: Duration) -> String {
    format!(
        "Arrêt automatique dans {} seconde(s). Ctrl+C avant la fin arrête la capture, qui est finalisée et importée comme ressource ; `nemo ingest recover` ne sert qu'après un arrêt brutal.",
        duration.as_secs(),
    )
}

fn capture_controls_hint(function_keys_available: bool) -> &'static str {
    if function_keys_available {
        "Contrôles : F1 = pause/reprise · F2 = arrêter et importer · Échap/Ctrl+C = arrêter et importer."
    } else {
        "Contrôles texte : saisir « pause », « reprendre » ou « arrêter » puis Entrée. L'arrêt finalise et importe la capture."
    }
}

fn run_capture_function_key_loop(
    app: &NemoApp,
    capture: &mut nemo_app::ActiveAudioCapture,
    watch: &mut CaptureWatch,
    reader: &mut FunctionKeyReader,
) -> Result<()> {
    let mut paused = false;
    let mut last_render = Instant::now();
    let mut first_render = true;
    let mut tick = 0_usize;
    let spinner = ["|", "/", "-", "\\"];

    loop {
        if capture.shutdown_requested() {
            break;
        }
        match reader.read_key()? {
            TerminalKey::Function(1) => {
                toggle_capture_pause(app, capture, &mut paused)?;
            }
            TerminalKey::Function(2) | TerminalKey::Escape | TerminalKey::Interrupt => break,
            TerminalKey::Timeout
            | TerminalKey::Enter
            | TerminalKey::Up
            | TerminalKey::Down
            | TerminalKey::Other(_)
            | TerminalKey::Function(_) => {}
        }

        if first_render || last_render.elapsed() >= Duration::from_millis(250) {
            // Vérifie le writer même lorsque le renderer masque le statut visuel.
            watch.poll(app, capture)?;
            let status = if paused { "PAUSE" } else { "REC" };
            let action = if paused { "F1 reprendre" } else { "F1 pause" };
            let message = format!(
                "{} {status} · {action} · F2 arrêter/importer · Échap arrêter/importer",
                spinner[tick % spinner.len()],
            );
            tick = tick.wrapping_add(1);
            super::output::render_transient_progress_stderr(
                &message,
                "Capture",
                nemo_core::BadgeTone::Info,
                true,
            )?;
            last_render = Instant::now();
            first_render = false;
        }
    }
    super::output::finish_transient_stderr()?;
    Ok(())
}

fn run_capture_line_loop(
    app: &NemoApp,
    capture: &mut nemo_app::ActiveAudioCapture,
    watch: &mut CaptureWatch,
) -> Result<()> {
    let mut paused = false;
    let lines = super::interactions::spawn_stdin_line_reader()?;
    loop {
        let state = if paused { "pause" } else { "capture" };
        super::interactions::render_prompt(&format!(
            "[{state}] Commande (pause / reprendre / arrêter) > "
        ))?;
        // Attend la commande sans bloquer : un arrêt demandé (Ctrl+C, SIGTERM)
        // ou une panne du périphérique sont vus en moins d'une seconde.
        let line = loop {
            if capture.shutdown_requested() {
                return Ok(());
            }
            match lines.recv_timeout(Duration::from_millis(200)) {
                Ok(line) => break line,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    watch.poll(app, capture)?;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            }
        };
        match line.trim().to_ascii_lowercase().as_str() {
            "pause" if !paused => {
                toggle_capture_pause(app, capture, &mut paused)?;
            }
            "pause" => emit_presentation(
                false,
                &PresentationModel::with_title("La capture est déjà en pause"),
            )?,
            "reprendre" if paused => {
                toggle_capture_pause(app, capture, &mut paused)?;
            }
            "reprendre" => emit_presentation(
                false,
                &PresentationModel::with_title("La capture est déjà active"),
            )?,
            "stop" | "arrêter" => break,
            "" => continue,
            _ => {
                let mut model = PresentationModel::with_title("Commande inconnue")
                    .with_badge(PresentationBadge::warning("Entrée invalide"));
                model.add_paragraph("Utilise pause, reprendre ou arrêter.");
                emit_presentation(false, &model)?;
            }
        }
    }
    Ok(())
}

fn toggle_capture_pause(
    app: &NemoApp,
    capture: &mut nemo_app::ActiveAudioCapture,
    paused: &mut bool,
) -> Result<()> {
    // Un refus du périphérique n'arrête pas l'enregistrement : il est signalé et la capture
    // continue dans son état actuel.
    let warn_and_continue = |action: &str, error: anyhow::Error| {
        let mut model = PresentationModel::with_title(format!("{action} impossible"))
            .with_badge(PresentationBadge::warning("Capture inchangée"));
        model.add_paragraph(error_text(&error));
        emit_presentation(false, &model)
    };
    if *paused {
        if let Err(error) =
            run_with_cli_operation_events("audio.capture.resume", false, |_progress| {
                app.resume_audio_capture(capture)
            })
        {
            return warn_and_continue("Reprise", error);
        }
        *paused = false;
        emit_presentation(
            false,
            &PresentationModel::with_title("Capture reprise")
                .with_badge(PresentationBadge::success("Active")),
        )?;
    } else {
        if let Err(error) =
            run_with_cli_operation_events("audio.capture.pause", false, |_progress| {
                app.pause_audio_capture(capture)
            })
        {
            return warn_and_continue("Pause", error);
        }
        *paused = true;
        emit_presentation(
            false,
            &PresentationModel::with_title("Capture en pause")
                .with_badge(PresentationBadge::warning("En pause")),
        )?;
    }
    Ok(())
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
    watch: &mut CaptureWatch,
    duration: Duration,
    json: bool,
) -> Result<()> {
    let started_at = Instant::now();
    let stderr_is_terminal = super::super::support::stderr_is_tty();
    let mut tick = 0_usize;
    let poll_interval = Duration::from_secs(1);
    let mut last_bucket = None;

    loop {
        let elapsed = started_at.elapsed();
        if elapsed >= duration || capture.shutdown_requested() {
            break;
        }
        // Vérifie régulièrement le writer/le périphérique au lieu d'attendre la fin
        // de la durée si le backend a déjà signalé une erreur.
        watch.poll(app, capture)?;
        let percent = bounded_capture_percent(elapsed, duration);
        let bucket = percent / 10;
        if (stderr_is_terminal && !json) || last_bucket != Some(bucket) {
            render_progress_event(
                ExecutionProgress::percentage(percent, "Capture audio"),
                &mut tick,
                json,
                stderr_is_terminal,
            );
            last_bucket = Some(bucket);
        }
        thread::sleep(
            poll_interval.min(duration.saturating_sub(elapsed)).min(Duration::from_millis(200)),
        );
    }

    let message = if capture.shutdown_requested() {
        "Arrêt demandé · finalisation du fichier audio"
    } else {
        "Durée de capture atteinte · finalisation du fichier audio"
    };
    render_progress_event(
        ExecutionProgress::percentage(100, message),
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
    let silent = outcome.audio.is_silent();
    let mut completed = PresentationModel::with_title(if silent {
        "Capture importée, mais muette"
    } else {
        "Capture importée avec succès"
    })
    .with_badge(if silent {
        PresentationBadge::warning("Capture muette")
    } else {
        PresentationBadge::success("Import terminé")
    });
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
    if silent {
        completed.add_paragraph(format!(
            "{} Le fichier ne contient aucun son : corrige le réglage, puis relance `nemo ingest record`.",
            silent_capture_advice(std::env::consts::OS)
        ));
    }
    emit_presentation(false, &completed)?;
    emit_ingest_next_actions(app, &outcome.ingest.material)
}

/// Périphériques d'entrée audio : un tableau français ; le document `--json` garde la liste brute.
fn emit_audio_input_devices(json: bool, devices: &[nemo_core::AudioInputDevice]) -> Result<()> {
    let mut model = presentation_from_data("Périphériques d'entrée audio", devices)?;
    if devices.is_empty() {
        model.add_paragraph("Aucun périphérique d'entrée audio détecté.");
        return emit_presentation(json, &model);
    }
    let mut table = presentation::PresentationTable::new(["Nom", "Par défaut", "Configuration"]);
    for device in devices {
        let configuration = match (&device.default_config, &device.configuration_error) {
            (Some(config), _) => format!(
                "{} Hz, {} {}, {}",
                config.sample_rate_hz,
                config.channels,
                if config.channels == 1 { "canal" } else { "canaux" },
                config.sample_format
            ),
            (None, Some(error)) => format!("indisponible : {error}"),
            (None, None) => "—".to_owned(),
        };
        table.add_row([
            device.name.clone(),
            if device.is_default { "oui" } else { "non" }.to_owned(),
            configuration,
        ]);
    }
    model.add_table(table);
    emit_presentation(json, &model)
}

#[cfg(test)]
mod tests {
    use super::{
        bounded_capture_notice, bounded_capture_started_notice, capture_controls_hint,
        silent_capture_advice, validate_record_noise_sample_seconds,
    };
    use std::time::Duration;

    #[test]
    fn a_silent_capture_names_the_platform_setting() {
        let mac = silent_capture_advice("macos");
        assert!(mac.contains("Confidentialité et sécurité") && mac.contains("terminal"), "{mac}");
        let windows = silent_capture_advice("windows");
        assert!(windows.contains("applications de bureau"), "{windows}");
        let other = silent_capture_advice("linux");
        assert!(other.contains("nemo ingest record devices"), "{other}");
    }

    #[test]
    fn bounded_capture_notices_say_that_ctrl_c_imports_the_capture() {
        for notice in [
            bounded_capture_notice(Duration::from_secs(20)),
            bounded_capture_started_notice(Duration::from_secs(20)),
        ] {
            assert!(notice.contains("20 seconde(s)"), "{notice}");
            assert!(notice.contains("importée"), "{notice}");
            assert!(notice.contains("après un arrêt brutal"), "{notice}");
            assert!(!notice.contains("laisse les artefacts"), "{notice}");
            assert!(!notice.contains("restera proposée"), "{notice}");
        }
    }

    #[test]
    fn the_result_is_shown_before_the_exit_is_released_then_the_stop_is_reported() {
        let log = std::cell::RefCell::new(Vec::new());
        let outcome = super::show_result_then_leave(
            || {
                log.borrow_mut().push("affiché");
                Ok(())
            },
            || log.borrow_mut().push("libéré"),
            true,
        );
        assert_eq!(*log.borrow(), vec!["affiché", "libéré"]);
        let error = outcome.err().map(|error| error.is::<nemo_shutdown::Interrupted>());
        assert_eq!(error, Some(true));

        let calm = super::show_result_then_leave(|| Ok(()), || (), false);
        assert!(calm.is_ok());
    }

    #[test]
    fn record_noise_sample_accepts_supported_durations_and_converts_to_milliseconds() {
        for (seconds, expected_milliseconds) in
            [(5, 5_000), (10, 10_000), (15, 15_000), (20, 20_000)]
        {
            assert_eq!(
                validate_record_noise_sample_seconds(seconds, None).ok(),
                Some(expected_milliseconds),
            );
        }
    }

    #[test]
    fn record_noise_sample_rejects_unsupported_durations() {
        for seconds in [0, 1, 4, 6, 14, 21, u64::MAX] {
            assert!(validate_record_noise_sample_seconds(seconds, None).is_err());
        }
    }

    #[test]
    fn bounded_capture_must_extend_beyond_the_noise_sample() {
        assert!(validate_record_noise_sample_seconds(5, Some(Duration::from_secs(5)),).is_err());
        assert!(validate_record_noise_sample_seconds(10, Some(Duration::from_secs(9)),).is_err());
        assert_eq!(
            validate_record_noise_sample_seconds(5, Some(Duration::from_millis(5_500))).ok(),
            Some(5_000),
        );
    }

    #[test]
    fn capture_panel_only_lists_controls_supported_by_the_active_terminal_mode() {
        let direct = capture_controls_hint(true);
        assert!(direct.contains("F1"));
        assert!(direct.contains("F2"));
        assert!(direct.contains("Échap"));
        assert!(!direct.contains("p = pause"));
        assert!(!direct.contains("r = reprise"));

        let line = capture_controls_hint(false);
        assert!(line.contains("« pause »"));
        assert!(line.contains("« reprendre »"));
        assert!(line.contains("« arrêter »"));
        assert!(line.contains("Entrée"));
        assert!(!line.contains("p/r/s"));
        assert!(!line.contains("F1"));
        assert!(!line.contains("F2"));
        assert!(!line.contains("Échap"));
    }
}
