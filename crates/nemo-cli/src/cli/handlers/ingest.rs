use super::*;
use nemo_fs::ReadablePath;

pub(crate) fn validate_ingest_source(value: &str) -> Result<String> {
    let source = value.trim().to_ascii_lowercase();
    match source.as_str() {
        "professor_lecture" | "professor_material" | "exercise" | "lab_report"
        | "personal_note" | "external_reference" | "other" => Ok(source),
        _ => bail!(
            "source invalide `{value}` ; valeurs : professor_lecture, professor_material, exercise, lab_report, personal_note, external_reference, other"
        ),
    }
}

pub(crate) fn run_ingest_add(
    app: &NemoApp,
    args: &IngestAddArgs,
    json_output: bool,
    no_interactive: bool,
) -> Result<nemo_app::IngestOutcome> {
    let source = validate_ingest_source(&args.source)?;
    let pages = combine_page_selections(&args.pages)?;
    if args.upload {
        let transport = if args.upload_tunnel {
            nemo_web::DeviceUploadTransport::CloudflareQuickTunnel
        } else {
            nemo_web::DeviceUploadTransport::Lan
        };
        // Après un Ctrl+C confirmé, le processus ne doit pas sortir avant que le message
        // « aucun fichier reçu » et la commande à relancer soient affichés.
        let exit_hold = crate::cli::shutdown::ExitHold::arm("Annonce de l'envoi interrompu");
        let received = nemo_web::receive_file_over_lan(
            transport,
            &app.vault().scratch_root("upload"),
            |ready| {
                let transport = match ready.transport {
                    nemo_web::DeviceUploadTransport::Lan => "réseau local",
                    nemo_web::DeviceUploadTransport::CloudflareQuickTunnel => {
                        "tunnel Cloudflare temporaire"
                    }
                };
                let mut model =
                    nemo_core::PresentationModel::with_title("Import depuis un appareil");
                let mut details = nemo_core::KeyValueGroup::with_title("Serveur temporaire");
                details
                    .add("Adresse", ready.access_url.clone())
                    .add("Transport", transport)
                    .add("Expiration", format!("{} seconde(s)", ready.expires_in_seconds))
                    .add("Taille maximale", crate::cli::format_size_bytes(ready.max_bytes));
                model.add_key_values(details);
                if let Some(qr_code) = ready.qr_code {
                    model.add_heading("QR code");
                    model.add_paragraph(qr_code);
                } else {
                    model.add_paragraph(
                        "Terminal trop étroit pour afficher le QR ; utilise l'adresse ci-dessus.",
                    );
                }
                model.add_paragraph("Le serveur s'arrêtera dès que le transfert sera terminé ou à l'expiration du délai.");
                if json_output {
                    model = model.with_data(serde_json::json!({
                        "event": "device_upload_waiting",
                        "url": ready.access_url,
                        "expires_in_seconds": ready.expires_in_seconds,
                        "max_bytes": ready.max_bytes,
                        "transport": transport,
                    }));
                    crate::cli::output::emit_model_to_stderr(true, &model)
                        .map_err(|error| error.to_string())
                } else {
                    crate::cli::output::emit_model(false, &model).map_err(|error| error.to_string())
                }
            },
        );
        let uploaded = match received {
            Ok(uploaded) => {
                exit_hold.release();
                uploaded
            }
            Err(error) if nemo_shutdown::token().is_requested() => {
                let shown = crate::cli::output::emit_notice_to_stderr(
                    json_output,
                    crate::cli::output::PresentationEventClass::Warning,
                    &error.to_string(),
                    "Envoi interrompu",
                    nemo_core::BadgeTone::Warning,
                );
                exit_hold.release();
                shown?;
                return Err(
                    anyhow::Error::from(nemo_shutdown::Interrupted).context(error.to_string())
                );
            }
            Err(error) => return Err(error.into()),
        };
        let original_name = uploaded.original_name().to_owned();
        // Un fichier reçu (parfois lourd, envoyé depuis un téléphone) n'est jamais perdu :
        // toute erreur après la réception le conserve et donne son chemin.
        let noise_sample_duration_ms = match resolve_ingest_noise_sample(
            app,
            uploaded.path(),
            args.noise_sample_seconds,
            json_output,
            no_interactive,
        ) {
            Ok(value) => value,
            Err(error) => {
                let retained_path = uploaded.retain();
                return Err(error).context(format!(
                    "fichier `{original_name}` reçu, mais sa préparation a échoué ; fichier conservé à `{}` pour réessayer",
                    retained_path.readable(),
                ));
            }
        };
        let input = IngestAddInput {
            source_path: uploaded.path().to_path_buf(),
            source_kind: source,
            course_reference: args.course.clone(),
            session_reference: args.session.clone(),
            noise_sample_duration_ms,
            pages: pages.clone(),
        };
        let imported = run_with_cli_operation_events("ingest.add", json_output, |progress| {
            app.ingest_add_use_case(&input, progress).map(|result| result.data)
        });
        return match imported {
            Ok(mut outcome) => {
                if args.sensitive {
                    outcome.material =
                        app.set_material_sensitive(&outcome.material.id.to_string(), true)?;
                }
                Ok(outcome)
            }
            Err(error) => {
                let retained_path = uploaded.retain();
                Err(error).context(format!(
                    "fichier `{original_name}` reçu, mais l'import dans le vault a échoué ; fichier conservé à `{}` pour réessayer",
                    retained_path.readable(),
                ))
            }
        };
    }

    let path = args.path.as_deref().context("indique un chemin local ou utilise --upload")?;
    if !path.exists() {
        bail!("le fichier à importer est introuvable : {}", path.readable());
    }
    let noise_sample_duration_ms = resolve_ingest_noise_sample(
        app,
        path,
        args.noise_sample_seconds,
        json_output,
        no_interactive,
    )?;
    let input = IngestAddInput {
        source_path: path.to_path_buf(),
        source_kind: source,
        course_reference: args.course.clone(),
        session_reference: args.session.clone(),
        noise_sample_duration_ms,
        pages,
    };
    let mut outcome = run_with_cli_operation_events("ingest.add", json_output, |progress| {
        app.ingest_add_use_case(&input, progress).map(|result| result.data)
    })?;
    if args.sensitive {
        outcome.material = app.set_material_sensitive(&outcome.material.id.to_string(), true)?;
    }
    Ok(outcome)
}

fn resolve_ingest_noise_sample(
    app: &NemoApp,
    path: &std::path::Path,
    explicit_seconds: Option<u64>,
    json_output: bool,
    no_interactive: bool,
) -> Result<Option<u64>> {
    if !app.is_audio_import_source(path)? {
        if explicit_seconds.is_some() {
            bail!("--noise-sample-seconds ne s'applique qu'aux fichiers audio");
        }
        return Ok(None);
    }
    if let Some(seconds) = explicit_seconds {
        return Ok(Some(seconds.saturating_mul(1_000)));
    }
    if json_output || no_interactive || !crate::cli::output::is_interactive_terminal() {
        return Ok(None);
    }
    if !prompt_yes_no_or_cancel(
        "Le début de cet audio contient-il un échantillon de bruit ambiant sans parole ?",
    )? {
        return Ok(None);
    }
    let choices = ["5 secondes", "10 secondes", "15 secondes", "20 secondes"]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let selected = prompt_function_key_choice("Durée du préambule de bruit", &choices)?;
    let seconds = [5_u64, 10, 15, 20]
        .get(selected)
        .copied()
        .context("durée de préambule sélectionnée indisponible")?;
    Ok(Some(seconds * 1_000))
}

pub(crate) fn prompt_ingest_source() -> Result<String> {
    const SOURCES: [&str; 7] = [
        "professor_lecture",
        "professor_material",
        "exercise",
        "lab_report",
        "personal_note",
        "external_reference",
        "other",
    ];
    let options = SOURCES.iter().map(|source| (*source).to_owned()).collect::<Vec<_>>();
    let selected = prompt_function_key_choice("Provenance de la ressource", &options)?;
    SOURCES
        .get(selected)
        .map(|source| (*source).to_owned())
        .context("provenance sélectionnée indisponible")
}

/// Signale, après l'import, un texte dont seul le nom sera trouvé par `nemo search`.
pub(crate) fn emit_text_index_warning(
    json_output: bool,
    outcome: &nemo_app::IngestOutcome,
) -> Result<()> {
    if let Some(warning) = &outcome.text_index_warning {
        crate::cli::output::emit_notice_to_stderr(
            json_output,
            crate::cli::output::PresentationEventClass::Warning,
            warning,
            "Texte non indexé",
            nemo_core::BadgeTone::Warning,
        )?;
    }
    Ok(())
}
