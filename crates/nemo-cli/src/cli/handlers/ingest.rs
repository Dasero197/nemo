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
        let uploaded = nemo_web::receive_file_over_lan(json_output, transport)?;
        let original_name = uploaded.original_name().to_owned();
        return match app.ingest_add(
            uploaded.path(),
            &source,
            args.course.as_deref(),
            args.session.as_deref(),
        ) {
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
    app.ingest_add(path, &source, args.course.as_deref(), args.session.as_deref())
        .map_err(Into::into)
}

pub(crate) fn prompt_ingest_source() -> Result<String> {
    loop {
        println!("Provenance de la ressource :");
        println!("  professor_lecture · professor_material · exercise · lab_report");
        println!("  personal_note · external_reference · other");
        print!("Source > ");
        io::stdout().flush()?;
        let mut source = String::new();
        if io::stdin().read_line(&mut source)? == 0 {
            bail!("saisie de la provenance annulée");
        }
        match validate_ingest_source(&source) {
            Ok(source) => return Ok(source),
            Err(error) => eprintln!("{error}"),
        }
    }
}
