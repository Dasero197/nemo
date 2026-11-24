use super::*;

pub(crate) fn print_pdf_export_catalog(
    catalog: &nemo_app::DigestExportCatalog,
    profile: PdfProfile,
    detail_level: &str,
    selected_categories: &[ElementCategory],
) {
    print!("{}", pretty::heading(&format!("Catalogue PDF — {}", catalog.session_title)));
    print!(
        "{}",
        pretty::label_value(
            "Run / révision",
            &format!("{} · {}", catalog.run_reference, catalog.review_revision),
        )
    );
    print!(
        "{}",
        pretty::label_value(
            "Éléments",
            &format!(
                "{} approuvés · {} en attente · {} rejetés · {} non pris en charge",
                catalog.catalog.approved_item_count,
                catalog.catalog.pending_item_count,
                catalog.catalog.rejected_item_count,
                catalog.catalog.unsupported_item_count
            ),
        )
    );
    if catalog.catalog.entries.is_empty() {
        println!("Aucune catégorie approuvée pour le moment.");
    } else {
        let rows = catalog
            .catalog
            .entries
            .iter()
            .map(|entry| {
                vec![
                    entry.label.clone(),
                    entry.category.as_str().to_owned(),
                    entry.approved_count.to_string(),
                ]
            })
            .collect::<Vec<_>>();
        print!("{}", pretty::render_table(&["Catégorie", "Identifiant", "Approuvés"], &rows, &[]));
    }
    print!(
        "{}",
        pretty::label_value(
            "Sélection",
            &format!("profil {} · détail {}", profile.as_str(), detail_level),
        )
    );
    if selected_categories.is_empty() {
        println!("  Aucune catégorie du profil n'est disponible dans ce digest.");
    } else {
        let rows = selected_categories
            .iter()
            .map(|category| vec![category.as_str().to_owned()])
            .collect::<Vec<_>>();
        print!("{}", pretty::render_table(&["Catégorie sélectionnée"], &rows, &[]));
    }
}

pub(crate) fn record_pdf_build(
    app: &NemoApp,
    session: &nemo_domain::Session,
    document: &nemo_export::ApprovedDigestDocument,
    format: &str,
    output_path: &Path,
    manifest_path: Option<&Path>,
) -> Result<PathBuf> {
    let output_path = fs::canonicalize(output_path)
        .with_context(|| format!("résolution du fichier construit {}", output_path.display()))?;
    let manifest_path = manifest_path
        .map(fs::canonicalize)
        .transpose()
        .with_context(|| "résolution du manifeste PDF construit")?;
    let course_title = document
        .metadata
        .course_title
        .as_deref()
        .filter(|title| !title.trim().is_empty())
        .context("le document construit ne contient pas de titre de cours")?;
    let record = PdfBuildCatalogRecord {
        schema_version: 1,
        artifact_kind: "nemo_build".to_owned(),
        course_id: session.course_id.to_string(),
        course_title: course_title.to_owned(),
        session_id: session.id.to_string(),
        session_title: document
            .metadata
            .session_title
            .clone()
            .unwrap_or_else(|| session.title.clone()),
        format: format.to_owned(),
        output_path: output_path.display().to_string(),
        manifest_path: manifest_path.map(|path| path.display().to_string()),
        digest_run_reference: document.metadata.digest_run_ref.clone(),
        review_revision: document.metadata.review_revision,
        profile: document.profile.as_str().to_owned(),
        detail_level: match document.detail_level {
            DetailLevel::Compact => "compact",
            DetailLevel::Standard => "standard",
            DetailLevel::Detailed => "detailed",
        }
        .to_owned(),
        generated_at: Utc::now().to_rfc3339(),
    };
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("horloge système antérieure à l'époque Unix")?
        .as_nanos();
    let course_directory = PathBuf::from(PDF_BUILD_CATALOG_DIRECTORY).join(&record.course_id);
    app.vault().ensure_directory(&course_directory)?;
    let record_path = course_directory.join(format!("{}-{timestamp}.json", session.id.short_ref()));
    let bytes =
        serde_json::to_vec_pretty(&record).context("sérialisation du catalogue de builds")?;
    app.vault()
        .write_atomic(&record_path, &bytes)
        .with_context(|| format!("enregistrement du build dans {}", record_path.display()))?;
    Ok(record_path)
}

pub(crate) fn list_pdf_builds(app: &NemoApp, course_id: &str) -> Result<Vec<PdfBuildCatalogRecord>> {
    let relative_directory = PathBuf::from(PDF_BUILD_CATALOG_DIRECTORY).join(course_id);
    let directory = app.vault().resolve_relative(&relative_directory)?;
    let metadata = match fs::symlink_metadata(&directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("lecture du catalogue {}", directory.display()));
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        bail!("le catalogue de builds doit être un dossier régulier : {}", directory.display());
    }

    let mut records = Vec::new();
    for entry in fs::read_dir(&directory)
        .with_context(|| format!("lecture du catalogue {}", directory.display()))?
    {
        let entry = entry.context("lecture d'une entrée du catalogue de builds")?;
        let entry_path = entry.path();
        let metadata = fs::symlink_metadata(&entry_path)
            .with_context(|| format!("lecture des métadonnées de {}", entry_path.display()))?;
        if metadata.file_type().is_symlink() {
            bail!("lien symbolique interdit dans le catalogue : {}", entry_path.display());
        }
        if !metadata.is_file() || entry_path.extension().and_then(OsStr::to_str) != Some("json") {
            continue;
        }
        if metadata.len() > MAX_PDF_BUILD_RECORD_BYTES {
            bail!("entrée de catalogue trop volumineuse : {}", entry_path.display());
        }
        let bytes = fs::read(&entry_path)
            .with_context(|| format!("lecture de {}", entry_path.display()))?;
        let record: PdfBuildCatalogRecord = serde_json::from_slice(&bytes)
            .with_context(|| format!("catalogue invalide : {}", entry_path.display()))?;
        if record.schema_version != 1
            || record.artifact_kind != "nemo_build"
            || record.course_id != course_id
            || !matches!(record.format.as_str(), "pdf" | "typst")
            || !Path::new(&record.output_path).is_absolute()
            || record.session_id.trim().is_empty()
            || record.session_title.trim().is_empty()
        {
            bail!("entrée de build invalide : {}", entry_path.display());
        }
        records.push(record);
    }
    records.sort_by(|left, right| right.generated_at.cmp(&left.generated_at));
    Ok(records)
}

pub(crate) fn build_file_exists(path: &str) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(metadata.is_file() && !metadata.file_type().is_symlink()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("vérification du fichier {path}")),
    }
}

pub(crate) fn open_command(path: &Path) -> String {
    format!("nemo open {}", quote_shell_argument(&path.display().to_string()))
}

#[cfg(windows)]
pub(crate) fn quote_shell_argument(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\\\""))
}

#[cfg(not(windows))]
pub(crate) fn quote_shell_argument(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub(crate) fn print_pdf_builds(course_title: &str, records: &[PdfBuildCatalogRecord]) -> Result<()> {
    print!("{}", pretty::heading(&format!("Fichiers construits — {course_title}")));
    if records.is_empty() {
        println!("Aucun build Nemo enregistré pour ce cours.");
        return Ok(());
    }
    for (index, record) in records.iter().enumerate() {
        let availability =
            if build_file_exists(&record.output_path)? { "présent" } else { "introuvable" };
        if index > 0 {
            println!();
        }
        print!(
            "{}",
            pretty::label_value(
                &format!("{} · {}", record.format.to_uppercase(), record.session_title),
                &format!(
                    "{} · révision {} · {} · détail {}",
                    availability, record.review_revision, record.profile, record.detail_level
                ),
            )
        );
        println!("  Fichier : {}", record.output_path);
        if let Some(manifest_path) = &record.manifest_path {
            println!("  Manifeste : {manifest_path}");
        }
        println!("  Ouvrir : {}", open_command(Path::new(&record.output_path)));
    }
    Ok(())
}
