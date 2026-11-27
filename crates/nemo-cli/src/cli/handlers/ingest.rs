use super::*;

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
) -> Result<nemo_app::IngestOutcome> {
    let source = validate_ingest_source(&args.source)?;
    if args.upload {
        let transport = if args.upload_tunnel {
            nemo_web::DeviceUploadTransport::CloudflareQuickTunnel
        } else {
            nemo_web::DeviceUploadTransport::Lan
        };
        let uploaded = nemo_web::receive_file_over_lan(transport, |ready| {
            let transport = match ready.transport {
                nemo_web::DeviceUploadTransport::Lan => "lan",
                nemo_web::DeviceUploadTransport::CloudflareQuickTunnel => "cloudflare_quick_tunnel",
            };
            let mut model = nemo_core::PresentationModel::with_title("Import depuis un appareil");
            let mut details = nemo_core::KeyValueGroup::with_title("Serveur temporaire");
            details
                .add("Adresse", ready.access_url.clone())
                .add("Transport", transport)
                .add("Expiration", format!("{} seconde(s)", ready.expires_in_seconds))
                .add("Taille maximale", format!("{} octets", ready.max_bytes));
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
        })?;
        let original_name = uploaded.original_name().to_owned();
        let input = IngestAddInput {
            source_path: uploaded.path().to_path_buf(),
            source_kind: source,
            course_reference: args.course.clone(),
            session_reference: args.session.clone(),
        };
        let imported = run_with_cli_operation_events("ingest.add", json_output, |progress| {
            app.ingest_add_use_case(&input, progress).map(|result| result.data)
        });
        return match imported {
            Ok(outcome) => Ok(outcome),
            Err(error) => {
                let retained_path = uploaded.retain();
                Err(error).context(format!(
                    "fichier `{original_name}` reçu, mais l'import dans le vault a échoué ; fichier conservé à `{}` pour réessayer",
                    retained_path.display(),
                ))
            }
        };
    }

    let path = args.path.as_deref().context("indique un chemin local ou utilise --upload")?;
    let input = IngestAddInput {
        source_path: path.to_path_buf(),
        source_kind: source,
        course_reference: args.course.clone(),
        session_reference: args.session.clone(),
    };
    run_with_cli_operation_events("ingest.add", json_output, |progress| {
        app.ingest_add_use_case(&input, progress).map(|result| result.data)
    })
}

pub(crate) fn prompt_ingest_source() -> Result<String> {
    let mut model = PresentationModel::with_title("Provenance de la ressource");
    model.add_list(PresentationList::bullet([
        "professor_lecture",
        "professor_material",
        "exercise",
        "lab_report",
        "personal_note",
        "external_reference",
        "other",
    ]));
    emit_presentation(false, &model)?;
    loop {
        let source = prompt_line("Source > ")?;
        match validate_ingest_source(&source) {
            Ok(source) => return Ok(source),
            Err(error) => {
                let mut model = PresentationModel::with_title("Provenance invalide")
                    .with_badge(PresentationBadge::warning("Valeur refusée"));
                model.add_paragraph(format!("{error}"));
                emit_presentation(false, &model)?;
            }
        }
    }
}
