use super::*;
use nemo_fs::ReadablePath;

/// Complète une erreur de sélection d'export (`--include`, `--exclude`, profil)
/// par la commande qui donne les noms valides ou qui approuve des éléments :
/// la crate d'export ne connaît aucune commande.
pub(crate) fn with_export_hint(error: anyhow::Error) -> anyhow::Error {
    let hint = error.chain().find_map(|cause| {
        let export = cause.downcast_ref::<nemo_export::ExportError>().or_else(|| {
            match cause.downcast_ref::<nemo_app::AppError>() {
                Some(nemo_app::AppError::Export(export)) => Some(export),
                _ => None,
            }
        })?;
        match export {
            nemo_export::ExportError::UnknownCategory(_)
            | nemo_export::ExportError::CategoryUnavailable(_) => {
                Some("liste les catégories de ce digest avec `nemo build list-elements`")
            }
            nemo_export::ExportError::EmptySelection => Some(
                "vérifie les catégories avec `nemo build list-elements`, ou approuve des éléments avec `nemo review <run> approve <item-id>`",
            ),
            nemo_export::ExportError::EmptyCategoryList
            | nemo_export::ExportError::MalformedCategoryList => Some(
                "donne des noms de catégories séparés par des virgules, sans élément vide (par exemple `--include definition,formula`) ; liste les noms valides avec `nemo build list-elements`",
            ),
            nemo_export::ExportError::TooManyCategories => Some(
                "garde au plus 64 catégories (il en existe moins que cela) ; liste les noms valides avec `nemo build list-elements`",
            ),
            nemo_export::ExportError::DuplicateCategory(_) => Some(
                "donne chaque catégorie une seule fois ; liste les noms valides avec `nemo build list-elements`",
            ),
            nemo_export::ExportError::MutuallyExclusiveFilters => Some(
                "garde une seule des deux options : `--include` pour ne prendre que ces catégories, `--exclude` pour retirer celles-ci",
            ),
            nemo_export::ExportError::TooManyItems => Some(
                "réduis la sélection avec `--include`, `--exclude` ou un profil plus court (`--profile essential`), ou construis plusieurs documents (voir `nemo build --help`)",
            ),
            nemo_export::ExportError::InvalidMetadata(_) => Some(
                "corrige le titre avec `nemo session rename <session> <titre>` ou `nemo course rename <course> <nom>` si c'est lui qui est en cause",
            ),
            _ => None,
        }
    });
    match hint {
        Some(hint) => anyhow::anyhow!("{} ; {hint}", error_text(&error)),
        None => error,
    }
}

pub(crate) fn emit_pdf_export_catalog(
    json: bool,
    catalog: &nemo_app::DigestExportCatalog,
    profile: PdfProfile,
    detail_level: &str,
    selected_categories: &[ElementCategory],
) -> Result<()> {
    let payload = serde_json::json!({
        "status": "catalog",
        "format": "pdf",
        "run_reference": catalog.run_reference,
        "session_id": catalog.session_id,
        "session_title": catalog.session_title,
        "review_revision": catalog.review_revision,
        "catalog": catalog.catalog,
        "profile": profile.as_str(),
        "detail_level": detail_level,
        "selected_categories": selected_categories.iter().map(|category| category.as_str()).collect::<Vec<_>>(),
    });
    let mut model =
        presentation_from_data(format!("Catalogue PDF — {}", catalog.session_title), &payload)?;

    let mut summary = presentation::KeyValueGroup::with_title("Digest sélectionné");
    summary
        .add("Run / révision", format!("{} · {}", catalog.run_reference, catalog.review_revision))
        .add(
            "Éléments",
            format!(
                "{} · {} en attente · {} · {}",
                count_noun(catalog.catalog.approved_item_count as u64, "approuvé", "approuvés"),
                catalog.catalog.pending_item_count,
                count_noun(catalog.catalog.rejected_item_count as u64, "rejeté", "rejetés"),
                count_noun(
                    catalog.catalog.unsupported_item_count as u64,
                    "non pris en charge",
                    "non pris en charge"
                )
            ),
        )
        .add(
            "Sélection",
            format!("profil {} · détail {}", profile.as_str(), detail_level_label(detail_level)),
        );
    model.add_key_values(summary);

    if catalog.catalog.entries.is_empty() {
        model.add_paragraph("Aucune catégorie approuvée pour le moment.");
    } else {
        let mut table =
            presentation::PresentationTable::new(["Catégorie", "Identifiant", "Approuvés"]);
        for entry in &catalog.catalog.entries {
            table.add_row([
                entry.label.clone(),
                entry.category.as_str().to_owned(),
                entry.approved_count.to_string(),
            ]);
        }
        model.add_table(table);
    }

    if selected_categories.is_empty() {
        model.add_paragraph("Aucune catégorie du profil n'est disponible dans ce digest.");
    } else {
        let mut selected = presentation::PresentationTable::new(["Catégories sélectionnées"]);
        for category in selected_categories {
            selected.add_row([category.as_str().to_owned()]);
        }
        model.add_table(selected);
    }

    emit_presentation(json, &model)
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
        .with_context(|| format!("résolution du fichier construit {}", output_path.readable()))?;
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
        output_path: output_path.readable(),
        manifest_path: manifest_path.map(|path| path.readable()),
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
        .with_context(|| format!("enregistrement du build dans {}", record_path.readable()))?;
    Ok(record_path)
}

/// Enregistrements de build lisibles d'un cours, et fichiers du catalogue écartés.
pub(crate) struct PdfBuildListing {
    pub(crate) records: Vec<PdfBuildCatalogRecord>,
    /// Entrées illisibles, trop grosses, invalides ou liens symboliques : jamais
    /// suivies ni listées, signalées à l'utilisateur.
    pub(crate) skipped: Vec<PathBuf>,
}

/// Liste les builds d'un cours. Un enregistrement abîmé n'empêche pas de lister
/// les autres : seul un dossier de catalogue invalide est une erreur.
pub(crate) fn list_pdf_builds(app: &NemoApp, course_id: &str) -> Result<PdfBuildListing> {
    let relative_directory = PathBuf::from(PDF_BUILD_CATALOG_DIRECTORY).join(course_id);
    let directory = app.vault().resolve_relative(&relative_directory)?;
    let metadata = match fs::symlink_metadata(&directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(PdfBuildListing { records: Vec::new(), skipped: Vec::new() });
        }
        Err(error) => {
            return Err(error)
                .with_context(|| format!("lecture du catalogue {}", directory.readable()));
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        bail!("le catalogue de builds doit être un dossier régulier : {}", directory.readable());
    }

    let mut records = Vec::new();
    let mut skipped = Vec::new();
    for entry in fs::read_dir(&directory)
        .with_context(|| format!("lecture du catalogue {}", directory.readable()))?
    {
        let entry = entry.context("lecture d'une entrée du catalogue de builds")?;
        let entry_path = entry.path();
        let metadata = fs::symlink_metadata(&entry_path)
            .with_context(|| format!("lecture des métadonnées de {}", entry_path.readable()))?;
        if metadata.file_type().is_symlink() {
            skipped.push(entry_path);
            continue;
        }
        if !metadata.is_file() || entry_path.extension().and_then(OsStr::to_str) != Some("json") {
            continue;
        }
        if metadata.len() > MAX_PDF_BUILD_RECORD_BYTES {
            skipped.push(entry_path);
            continue;
        }
        let Ok(bytes) = fs::read(&entry_path) else {
            skipped.push(entry_path);
            continue;
        };
        let Ok(record) = serde_json::from_slice::<PdfBuildCatalogRecord>(&bytes) else {
            skipped.push(entry_path);
            continue;
        };
        if record.schema_version != 1
            || record.artifact_kind != "nemo_build"
            || record.course_id != course_id
            || !matches!(record.format.as_str(), "pdf" | "typst")
            || !Path::new(&record.output_path).is_absolute()
            || record.session_id.trim().is_empty()
            || record.session_title.trim().is_empty()
        {
            skipped.push(entry_path);
            continue;
        }
        records.push(record);
    }
    records.sort_by(|left, right| right.generated_at.cmp(&left.generated_at));
    skipped.sort_unstable();
    Ok(PdfBuildListing { records, skipped })
}

/// Signale sur la sortie d'erreur les enregistrements de build écartés.
pub(crate) fn warn_skipped_builds(skipped: &[PathBuf]) {
    for path in skipped {
        crate::nemo_eprintln!(
            "Avertissement : enregistrement de build ignoré, illisible ou invalide : {} ; supprime-le s'il est abîmé.",
            path.readable()
        );
    }
}

pub(crate) fn build_file_exists(path: &str) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(metadata.is_file() && !metadata.file_type().is_symlink()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("vérification du fichier {path}")),
    }
}

pub(crate) fn open_command(path: &Path) -> String {
    crate::cli::hints::open(&path.readable()).to_string()
}

pub(crate) fn emit_pdf_builds(
    json: bool,
    course_id: &str,
    course_title: &str,
    records: &[PdfBuildCatalogRecord],
) -> Result<()> {
    let availability = records
        .iter()
        .map(|record| {
            Ok((
                build_file_exists(&record.output_path)?,
                open_command(Path::new(&record.output_path)),
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    let builds = records
        .iter()
        .zip(&availability)
        .map(|(record, (available, command))| {
            let mut value = serde_json::to_value(record)?;
            value["available"] = serde_json::Value::Bool(*available);
            value["open_command"] = serde_json::Value::String(command.clone());
            Ok(value)
        })
        .collect::<Result<Vec<_>>>()?;
    let payload = serde_json::json!({
        "status": "builds_listed",
        "course_id": course_id,
        "course_title": course_title,
        "count": builds.len(),
        "builds": builds,
    });
    let mut model =
        presentation_from_data(format!("Fichiers construits — {course_title}"), &payload)?;

    if records.is_empty() {
        model.add_paragraph("Aucun build Nemo enregistré pour ce cours.");
        return emit_presentation(json, &model);
    }

    let mut table = presentation::PresentationTable::new([
        "Format",
        "Séance",
        "Disponibilité",
        "Révision",
        "Profil",
        "Détail",
        "Fichier",
        "Manifeste",
        "Ouvrir",
    ])
    .with_status_columns([2]);
    for (record, (available, command)) in records.iter().zip(availability) {
        table.add_row([
            record.format.to_uppercase(),
            record.session_title.clone(),
            if available { "présent" } else { "introuvable" }.to_owned(),
            record.review_revision.to_string(),
            record.profile.clone(),
            detail_level_label(&record.detail_level),
            record.output_path.clone(),
            record.manifest_path.clone().unwrap_or_else(|| "—".to_owned()),
            command,
        ]);
    }
    model.add_table(table);
    emit_presentation(json, &model)
}
