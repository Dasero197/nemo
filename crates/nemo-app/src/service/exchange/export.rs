//! Export : fermeture des dépendances d'une portée et écriture du package.
use super::*;
use nemo_fs::ReadablePath;

/// Colonnes de rattachement entre lignes portables : (table, colonne, tables cibles).
/// Une référence n'est inscrite dans le package que si sa cible y figure.
pub(super) const FOREIGN_KEYS: &[(ExchangeTable, &str, &[ExchangeTable])] = &[
    (ExchangeTable::Courses, "academic_year_id", &[ExchangeTable::AcademicYears]),
    (ExchangeTable::Sessions, "course_id", &[ExchangeTable::Courses]),
    (ExchangeTable::Materials, "course_id", &[ExchangeTable::Courses]),
    (ExchangeTable::SessionMaterials, "session_id", &[ExchangeTable::Sessions]),
    (ExchangeTable::SessionMaterials, "material_id", &[ExchangeTable::Materials]),
    (
        ExchangeTable::ProcessingJobs,
        "target_id",
        &[ExchangeTable::Sessions, ExchangeTable::Materials],
    ),
    (ExchangeTable::ProcessingRuns, "job_id", &[ExchangeTable::ProcessingJobs]),
    (ExchangeTable::Topics, "course_id", &[ExchangeTable::Courses]),
    (ExchangeTable::Topics, "parent_id", &[ExchangeTable::Topics]),
    (ExchangeTable::TopicRelations, "source_topic_id", &[ExchangeTable::Topics]),
    (ExchangeTable::TopicRelations, "target_topic_id", &[ExchangeTable::Topics]),
    (ExchangeTable::SessionTopics, "session_id", &[ExchangeTable::Sessions]),
    (ExchangeTable::SessionTopics, "topic_id", &[ExchangeTable::Topics]),
    (ExchangeTable::MaterialTopics, "material_id", &[ExchangeTable::Materials]),
    (ExchangeTable::MaterialTopics, "topic_id", &[ExchangeTable::Topics]),
    (ExchangeTable::QuizQuestions, "course_id", &[ExchangeTable::Courses]),
    (ExchangeTable::QuestionVersions, "question_id", &[ExchangeTable::QuizQuestions]),
    (ExchangeTable::QuizOptions, "question_version_id", &[ExchangeTable::QuestionVersions]),
    (ExchangeTable::QuestionTopics, "question_id", &[ExchangeTable::QuizQuestions]),
    (ExchangeTable::QuestionTopics, "topic_id", &[ExchangeTable::Topics]),
    (ExchangeTable::QuestionEvidence, "question_id", &[ExchangeTable::QuizQuestions]),
    (ExchangeTable::QuestionEvidence, "material_id", &[ExchangeTable::Materials]),
    (
        ExchangeTable::SearchDocuments,
        "target_id",
        &[ExchangeTable::Materials, ExchangeTable::ProcessingRuns],
    ),
];

/// Identifiant d'origine d'une ligne : son UUID, ou une empreinte de sa clé composée.
pub(super) fn origin_id(table: ExchangeTable, row: &ExchangeRow) -> String {
    if table.key_columns() == ["id"]
        && let Some(id) = column_text(row, "id")
    {
        return id;
    }
    let key = nemo_core::exchange_row_key(table, row);
    hex::encode(sha2::Sha256::digest(key.as_bytes()))[..32].to_owned()
}

fn unique_ids(rows: &[ExchangeRow], column: &str) -> Vec<String> {
    rows.iter()
        .filter_map(|row| column_text(row, column))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn exchange_bool(row: &ExchangeRow, column: &str) -> bool {
    row.get(column).is_some_and(|value| {
        value.as_bool().unwrap_or_else(|| value.as_i64().is_some_and(|number| number != 0))
    })
}

/// Lignes sélectionnées, par table.
#[derive(Default)]
pub(super) struct Selection {
    pub(super) rows: BTreeMap<ExchangeTable, Vec<ExchangeRow>>,
}

impl Selection {
    fn ids(&self, table: ExchangeTable) -> Vec<String> {
        self.rows.get(&table).map(|rows| unique_ids(rows, "id")).unwrap_or_default()
    }

    fn id_set(&self, table: ExchangeTable) -> BTreeSet<String> {
        self.ids(table).into_iter().collect()
    }

    /// Enregistre les lignes d'une table, une seule fois par clé : SQLite tolère des doublons
    /// dans une clé composite contenant `NULL` (preuves sans page ni minutage, par exemple).
    fn set(&mut self, table: ExchangeTable, rows: Vec<ExchangeRow>) {
        let mut seen = BTreeSet::new();
        let rows = rows
            .into_iter()
            .filter(|row| seen.insert(nemo_core::exchange_row_key(table, row)))
            .collect();
        self.rows.insert(table, rows);
    }
}

/// Fichiers ordinaires d'un répertoire du vault, récursivement, hors verrous et
/// fichiers de travail (`nemo_vault::is_scratch_path`). Les liens symboliques sont ignorés.
fn collect_files(
    vault: &Vault,
    relative: &Path,
    output: &mut Vec<(PathBuf, String)>,
) -> Result<(), AppError> {
    let absolute = vault.resolve_relative(relative)?;
    let Ok(entries) = fs::read_dir(&absolute) else {
        return Ok(());
    };
    let mut entries = entries.flatten().collect::<Vec<_>>();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        let child = relative.join(&name);
        // Fichiers de travail, dossiers compris : les fichiers d'un dossier de
        // DeepFilterNet portent des noms ordinaires (`source.wav`).
        if nemo_vault::is_scratch_path(&child) {
            continue;
        }
        if metadata.is_dir() {
            collect_files(vault, &child, output)?;
        } else if metadata.is_file()
            && !name.ends_with(".lock")
            && !name.ends_with(".partial")
            && !name.starts_with(".nemo-")
        {
            output.push((entry.path(), child.to_string_lossy().replace('\\', "/")));
        }
    }
    Ok(())
}

/// Identifiants d'opérations `nemo-ai` cités par les manifestes d'un run de digest.
pub(super) fn operation_ids(value: &serde_json::Value, output: &mut BTreeSet<String>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, child) in map {
                if key.ends_with("operation_id")
                    && let Some(id) = child.as_str()
                    && uuid::Uuid::parse_str(id).is_ok()
                {
                    output.insert(id.to_owned());
                }
                operation_ids(child, output);
            }
        }
        serde_json::Value::Array(items) => {
            items.iter().for_each(|item| operation_ids(item, output))
        }
        _ => {}
    }
}

/// Source de lignes portables : celles de `table` dont `column` vaut l'une des `values`.
pub(super) type RowSource<'a> =
    dyn Fn(ExchangeTable, &str, &[String]) -> Result<Vec<ExchangeRow>, AppError> + 'a;

/// Lignes d'une portée et de toutes ses dépendances, lues dans `rows`. La même règle
/// délimite un export (lignes du vault) et une sélection à l'import (lignes du package).
pub(super) fn select_rows(
    scope: ExchangeScope,
    root_id: &str,
    rows: &RowSource<'_>,
) -> Result<Selection, AppError> {
    let root = [root_id.to_owned()];
    let mut selection = Selection::default();
    match scope {
        ExchangeScope::AcademicYear => {
            selection.set(
                ExchangeTable::AcademicYears,
                rows(ExchangeTable::AcademicYears, "id", &root)?,
            );
            selection.set(
                ExchangeTable::Courses,
                rows(ExchangeTable::Courses, "academic_year_id", &root)?,
            );
        }
        ExchangeScope::Course => {
            selection.set(ExchangeTable::Courses, rows(ExchangeTable::Courses, "id", &root)?);
        }
        ExchangeScope::Session => {
            selection.set(ExchangeTable::Sessions, rows(ExchangeTable::Sessions, "id", &root)?);
            let links = rows(ExchangeTable::SessionMaterials, "session_id", &root)?;
            let materials = unique_ids(&links, "material_id");
            selection
                .set(ExchangeTable::Materials, rows(ExchangeTable::Materials, "id", &materials)?);
        }
        ExchangeScope::Document => {
            selection.set(ExchangeTable::Materials, rows(ExchangeTable::Materials, "id", &root)?);
        }
    }
    let courses = selection.ids(ExchangeTable::Courses);
    if !courses.is_empty() {
        for (table, column) in [
            (ExchangeTable::Sessions, "course_id"),
            (ExchangeTable::Materials, "course_id"),
            (ExchangeTable::Topics, "course_id"),
            (ExchangeTable::QuizQuestions, "course_id"),
        ] {
            selection.set(table, rows(table, column, &courses)?);
        }
    }
    // Une ressource retirée du catalogue (`nemo doc remove`) a perdu son original : elle
    // reste dans le vault comme trace historique mais ne voyage pas. Ses liens de séance,
    // preuves, notions, traitements et documents de recherche sont écartés avec elle.
    if let Some(materials) = selection.rows.remove(&ExchangeTable::Materials) {
        selection.set(
            ExchangeTable::Materials,
            materials.into_iter().filter(|row| column_text(row, "archived_at").is_none()).collect(),
        );
    }
    let sessions = selection.ids(ExchangeTable::Sessions);
    let materials = selection.ids(ExchangeTable::Materials);
    let material_set = selection.id_set(ExchangeTable::Materials);

    // Topics d'une séance ou d'un document : ceux qui leur sont associés.
    if scope == ExchangeScope::Session {
        let session_topics = rows(ExchangeTable::SessionTopics, "session_id", &sessions)?;
        let material_topics = rows(ExchangeTable::MaterialTopics, "material_id", &materials)?;
        let mut topic_ids = unique_ids(&session_topics, "topic_id");
        topic_ids.extend(unique_ids(&material_topics, "topic_id"));
        topic_ids.sort();
        topic_ids.dedup();
        selection.set(ExchangeTable::Topics, rows(ExchangeTable::Topics, "id", &topic_ids)?);
    }
    // Questions d'une séance ou d'un document : celles qui prouvent par ses ressources.
    if matches!(scope, ExchangeScope::Session | ExchangeScope::Document) {
        let evidence = rows(ExchangeTable::QuestionEvidence, "material_id", &materials)?;
        let questions = unique_ids(&evidence, "question_id");
        selection.set(
            ExchangeTable::QuizQuestions,
            rows(ExchangeTable::QuizQuestions, "id", &questions)?,
        );
    }
    let topic_set = selection.id_set(ExchangeTable::Topics);
    let topics = selection.ids(ExchangeTable::Topics);
    let questions = selection.ids(ExchangeTable::QuizQuestions);
    let keep = |rows: Vec<ExchangeRow>, column: &str, allowed: &BTreeSet<String>| {
        rows.into_iter()
            .filter(|row| column_text(row, column).is_some_and(|id| allowed.contains(&id)))
            .collect::<Vec<_>>()
    };

    selection.set(
        ExchangeTable::SessionMaterials,
        keep(
            rows(ExchangeTable::SessionMaterials, "session_id", &sessions)?,
            "material_id",
            &material_set,
        ),
    );
    let mut targets = sessions.clone();
    targets.extend(materials.iter().cloned());
    // Les captures audio n'exportent pas leur zone de travail : le document produit suffit.
    let jobs = rows(ExchangeTable::ProcessingJobs, "target_id", &targets)?
        .into_iter()
        .filter(|job| column_text(job, "job_type").as_deref() != Some("audio_capture"))
        .collect::<Vec<_>>();
    let job_ids = unique_ids(&jobs, "id");
    selection.set(ExchangeTable::ProcessingJobs, jobs);
    let runs = rows(ExchangeTable::ProcessingRuns, "job_id", &job_ids)?;
    let run_ids = unique_ids(&runs, "id");
    selection.set(ExchangeTable::ProcessingRuns, runs);
    selection.set(
        ExchangeTable::TopicRelations,
        keep(
            rows(ExchangeTable::TopicRelations, "source_topic_id", &topics)?,
            "target_topic_id",
            &topic_set,
        ),
    );
    selection.set(
        ExchangeTable::SessionTopics,
        keep(rows(ExchangeTable::SessionTopics, "session_id", &sessions)?, "topic_id", &topic_set),
    );
    selection.set(
        ExchangeTable::MaterialTopics,
        keep(
            rows(ExchangeTable::MaterialTopics, "material_id", &materials)?,
            "topic_id",
            &topic_set,
        ),
    );
    let versions = rows(ExchangeTable::QuestionVersions, "question_id", &questions)?;
    let version_ids = unique_ids(&versions, "id");
    selection.set(ExchangeTable::QuestionVersions, versions);
    selection.set(
        ExchangeTable::QuizOptions,
        rows(ExchangeTable::QuizOptions, "question_version_id", &version_ids)?,
    );
    selection.set(
        ExchangeTable::QuestionTopics,
        keep(
            rows(ExchangeTable::QuestionTopics, "question_id", &questions)?,
            "topic_id",
            &topic_set,
        ),
    );
    selection.set(
        ExchangeTable::QuestionEvidence,
        keep(
            rows(ExchangeTable::QuestionEvidence, "question_id", &questions)?,
            "material_id",
            &material_set,
        ),
    );

    // Documents de recherche : ressources, extractions, transcriptions et notes de digest.
    let run_set = run_ids.iter().cloned().collect::<BTreeSet<_>>();
    let mut search_targets = materials.clone();
    search_targets.extend(run_ids.iter().cloned());
    let mut documents = rows(ExchangeTable::SearchDocuments, "target_id", &search_targets)?
        .into_iter()
        .filter(|row| {
            matches!(
                column_text(row, "target_type").as_deref(),
                Some("material" | "extraction" | "transcript")
            )
        })
        .collect::<Vec<_>>();
    documents.extend(
        rows(ExchangeTable::SearchDocuments, "target_type", &["note".to_owned()])?
            .into_iter()
            .filter(|row| {
                column_text(row, "target_id")
                    .and_then(|target| target.split(':').next().map(str::to_owned))
                    .is_some_and(|run| run_set.contains(&run))
            }),
    );
    selection.set(ExchangeTable::SearchDocuments, documents);
    Ok(selection)
}

impl NemoApp {
    /// Sélectionne les lignes d'une portée et de toutes ses dépendances.
    pub(super) fn select_scope(
        &self,
        scope: ExchangeScope,
        root_id: &str,
    ) -> Result<Selection, AppError> {
        let exchange = self.exchange();
        select_rows(scope, root_id, &|table, column, values| {
            Ok(exchange.exchange_rows(table, column, values)?)
        })
    }

    /// Fichiers d'une séance : paquets préparés, runs de digest, notes et opérations IA.
    fn session_files(&self, session_id: &str) -> Result<Vec<(PathBuf, String)>, AppError> {
        let mut files = Vec::new();
        for base in [".nemo/digests/runs", ".nemo/digests/prepared"] {
            collect_files(&self.vault, &Path::new(base).join(session_id), &mut files)?;
        }
        if let Some(short) = nemo_domain::short_ref_from_str(session_id) {
            let suffix = format!("_{short}");
            let years = self.vault.resolve_relative("academic-years")?;
            for year in fs::read_dir(&years).into_iter().flatten().flatten() {
                for course in
                    fs::read_dir(year.path().join("courses")).into_iter().flatten().flatten()
                {
                    for session in
                        fs::read_dir(course.path().join("sessions")).into_iter().flatten().flatten()
                    {
                        let name = session.file_name().to_string_lossy().into_owned();
                        if name.ends_with(&suffix) {
                            let relative = Path::new("academic-years")
                                .join(year.file_name())
                                .join("courses")
                                .join(course.file_name())
                                .join("sessions")
                                .join(&name);
                            collect_files(&self.vault, &relative, &mut files)?;
                        }
                    }
                }
            }
        }
        let mut operations = BTreeSet::new();
        for (path, relative) in &files {
            if relative.starts_with(".nemo/digests/runs/")
                && (relative.ends_with("/manifest.json") || relative.ends_with("/request.json"))
                && let Ok(bytes) = fs::read(path)
                && let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes)
            {
                operation_ids(&value, &mut operations);
            }
        }
        for operation in operations {
            for base in ["ai/runs", "ai/checkpoints", "operations"] {
                collect_files(&self.vault, &Path::new(base).join(&operation), &mut files)?;
            }
        }
        Ok(files)
    }

    /// Résout la racine d'un export : identifiant, libellé et contexte d'origine.
    fn export_root(
        &self,
        scope: ExchangeScope,
        reference: &str,
    ) -> Result<(String, String, Option<serde_json::Value>), AppError> {
        Ok(match scope {
            ExchangeScope::AcademicYear => {
                let year = self.resolve_year(reference)?;
                (year.id.to_string(), year.label, None)
            }
            ExchangeScope::Course => {
                let course = self.resolve_course(reference)?;
                let year = self.repository.get_year(course.academic_year_id)?;
                let context = serde_json::json!({
                    "academic_year": year.map(|year| serde_json::json!({"id": year.id, "label": year.label})),
                });
                (course.id.to_string(), course.name, Some(context))
            }
            ExchangeScope::Session => {
                let session = self.resolve_session(reference)?;
                let course = self.repository.get_course(session.course_id)?;
                let context = serde_json::json!({
                    "course": course.map(|course| serde_json::json!({"id": course.id, "name": course.name})),
                });
                (
                    session.id.to_string(),
                    format!("{} — {}", session.session_date, session.title),
                    Some(context),
                )
            }
            ExchangeScope::Document => {
                let material = self.resolve_material(reference)?;
                let course = self.repository.get_course(material.course_id)?;
                let context = serde_json::json!({
                    "course": course.map(|course| serde_json::json!({"id": course.id, "name": course.name})),
                });
                (material.id.to_string(), material.original_name, Some(context))
            }
        })
    }

    /// Vérifie la destination d'un export avant toute saisie de phrase secrète, y compris
    /// le fichier déjà présent dans un dossier passé à `--output` : son nom dépend du libellé
    /// de la portée, résolu ici.
    pub fn check_export_destination(
        &self,
        scope: ExchangeScope,
        reference: &str,
        output: &Path,
        overwrite: bool,
    ) -> Result<(), AppError> {
        super::check_export_output(output, overwrite)?;
        let (root_id, label, _) = self.export_root(scope, reference)?;
        let target = super::package_output_path(output, &label, &root_id);
        if target.exists() && !overwrite {
            return Err(super::output_exists(&target));
        }
        Ok(())
    }

    /// Exporte une année, un cours, une séance ou un document dans un package `.nemo-pack`.
    pub fn export_package(
        &self,
        input: &ExportPackageInput,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ExportPackageReport, AppError> {
        let _privacy = crate::privacy_lock::shared_or_refuse(&self.vault)?;
        super::check_export_output(&input.output, input.overwrite)?;
        let _activity = nemo_shutdown::activity("export du package");
        let shutdown = nemo_shutdown::token();
        let (root_id, label, origin_context) = self.export_root(input.scope, &input.reference)?;
        let target = super::package_output_path(&input.output, &label, &root_id);
        if target.exists() && !input.overwrite {
            return Err(super::output_exists(&target));
        }
        progress(ExecutionProgress::step_started(format!(
            "Sélection des données ({} « {label} »)",
            input.scope.label()
        )));
        let selection = self.select_scope(input.scope, &root_id)?;
        if let Some(job) =
            selection.rows.get(&ExchangeTable::ProcessingJobs).into_iter().flatten().find(|job| {
                matches!(column_text(job, "state").as_deref(), Some("queued" | "running"))
            })
        {
            return Err(CoreError::Conflict(format!(
                "un traitement est en cours dans cette portée (job {}) ; attends sa fin avant d'exporter",
                column_text(job, "id").unwrap_or_default()
            ))
            .into());
        }

        let header = nemo_package::PackageHeader {
            scope: nemo_package::PackageScope {
                kind: input.scope.entity_type().to_owned(),
                root: nemo_package::record_id(input.scope.entity_type(), &root_id),
                label: Some(label.clone()),
            },
            source_vault_id: self.vault.config().vault_id.clone(),
            producer: nemo_package::Producer {
                application: "nemo".to_owned(),
                version: env!("CARGO_PKG_VERSION").to_owned(),
            },
            exclusions: EXCLUSIONS.iter().map(|value| (*value).to_owned()).collect(),
            origin_context,
        };
        let mut builder = nemo_package::PackageBuilder::new(header);
        if selection.rows.get(&ExchangeTable::Materials).into_iter().flatten().any(|row| {
            exchange_bool(row, "original_removed")
                || (exchange_bool(row, "sensitive") && !input.include_sensitive)
        }) {
            builder.require_format_minor(1);
            builder.require_feature("withheld-files");
        }
        let mut present: BTreeSet<String> = BTreeSet::new();
        for (table, rows) in &selection.rows {
            for row in rows {
                present
                    .insert(nemo_package::record_id(table.entity_type(), &origin_id(*table, row)));
            }
        }
        let mut counts: BTreeMap<String, u64> = BTreeMap::new();
        let mut withheld_sensitive = 0_usize;
        let total_records = selection.rows.values().map(Vec::len).sum::<usize>();
        let mut handled = 0_usize;
        for (table, rows) in &selection.rows {
            for row in rows {
                if shutdown.is_requested() {
                    return Err(package_error(nemo_package::PackageError::Cancelled));
                }
                let id = origin_id(*table, row);
                let mut data = row.clone();
                let withheld_original = *table == ExchangeTable::Materials
                    && (exchange_bool(row, "original_removed")
                        || (exchange_bool(row, "sensitive") && !input.include_sensitive));
                if *table == ExchangeTable::Materials {
                    data.insert(
                        "sensitive".to_owned(),
                        serde_json::Value::Bool(exchange_bool(row, "sensitive")),
                    );
                    data.insert(
                        "original_removed".to_owned(),
                        serde_json::Value::Bool(
                            withheld_original || exchange_bool(row, "original_removed"),
                        ),
                    );
                }
                if withheld_original && exchange_bool(row, "sensitive") {
                    withheld_sensitive = withheld_sensitive.saturating_add(1);
                }
                if *table == ExchangeTable::Materials
                    && let Some(stored) = column_text(row, "stored_path")
                {
                    data.insert(
                        "stored_path".to_owned(),
                        serde_json::Value::String(super::portable::portable_vault_path(&stored)),
                    );
                }
                let mut record = nemo_package::PackageRecord::new(
                    table.entity_type(),
                    &id,
                    serde_json::Value::Object(data),
                );
                for (fk_table, column, targets) in FOREIGN_KEYS {
                    if fk_table != table {
                        continue;
                    }
                    let Some(value) = column_text(row, column) else { continue };
                    if let Some(target) = targets.iter().find(|target| {
                        present.contains(&nemo_package::record_id(target.entity_type(), &value))
                    }) {
                        record.refs.insert(
                            (*column).to_owned(),
                            nemo_package::record_id(target.entity_type(), &value),
                        );
                    }
                }
                let files = match table {
                    ExchangeTable::Materials => {
                        let stored = column_text(row, "stored_path").unwrap_or_default();
                        let directory =
                            Path::new(&stored).parent().map(Path::to_path_buf).unwrap_or_default();
                        let mut files = Vec::new();
                        if !directory.as_os_str().is_empty() {
                            collect_files(&self.vault, &directory, &mut files)?;
                        }
                        if withheld_original {
                            files.retain(|(_, relative)| {
                                if relative == &stored {
                                    return false;
                                }
                                if row.get("media_kind").and_then(serde_json::Value::as_str)
                                    == Some("audio")
                                {
                                    let extension = Path::new(relative)
                                        .extension()
                                        .and_then(|value| value.to_str())
                                        .unwrap_or("")
                                        .to_ascii_lowercase();
                                    return !matches!(
                                        extension.as_str(),
                                        "wav"
                                            | "mp3"
                                            | "m4a"
                                            | "aac"
                                            | "flac"
                                            | "ogg"
                                            | "opus"
                                            | "wma"
                                            | "aiff"
                                            | "aif"
                                    );
                                }
                                true
                            });
                        }
                        if !withheld_original
                            && !files.iter().any(|(_, relative)| *relative == stored)
                        {
                            // Un original remplacé par un lien n'est pas listé : le dire avec
                            // le même diagnostic que l'export ZIP ou dossier, pas « absent ».
                            self.vault.resolve_relative(&stored)?;
                            return Err(AppError::Refused(format!(
                                "l'original de la ressource {id} est absent du vault ; restaure-le depuis une sauvegarde ou retire cette ressource, puis relance l'export (`nemo doctor` vérifie le vault)"
                            )));
                        }
                        // L'original doit encore être celui de la fiche : sinon le package
                        // serait refusé à l'import, chez le destinataire.
                        if !withheld_original
                            && let Some((path, _)) =
                                files.iter().find(|(_, relative)| *relative == stored)
                        {
                            super::documents::verify_original_content(
                                &column_text(row, "original_name").unwrap_or_else(|| id.clone()),
                                path,
                                &column_text(row, "sha256").unwrap_or_default(),
                                row.get("size_bytes").and_then(serde_json::Value::as_u64),
                            )?;
                        }
                        files
                            .into_iter()
                            .map(|(path, relative)| {
                                let role =
                                    if relative == stored { "original" } else { "material_file" };
                                (path, relative, role)
                            })
                            .collect::<Vec<_>>()
                    }
                    ExchangeTable::Sessions => self
                        .session_files(&id)?
                        .into_iter()
                        .map(|(path, relative)| (path, relative, "session_file"))
                        .collect(),
                    _ => Vec::new(),
                };
                if withheld_original && *table == ExchangeTable::Materials {
                    let stored = column_text(row, "stored_path").unwrap_or_default();
                    let stored = super::portable::portable_vault_path(&stored);
                    let sha256 = column_text(row, "sha256").unwrap_or_default();
                    let size =
                        row.get("size_bytes").and_then(serde_json::Value::as_u64).ok_or_else(
                            || AppError::Refused("taille de l'original retiré invalide".to_owned()),
                        )?;
                    record.files.push(
                        builder
                            .add_withheld_file("original", &sha256, size, Some(&stored))
                            .map_err(package_error)?,
                    );
                }
                for (path, relative, role) in files {
                    let relative = super::portable::portable_vault_path(&relative);
                    // Mêmes règles que l'import : un package que le destinataire
                    // refuserait n'est pas produit, et le fichier fautif est nommé.
                    let refused = if !super::portable::well_formed(&relative) {
                        Some(
                            "son nom n'est pas portable (caractère interdit, nom réservé Windows, point ou espace final)",
                        )
                    } else if super::portable::is_executable_name(&relative)
                        || super::portable::is_native_executable(&path)?
                    {
                        Some("c'est un programme ou un script exécutable, refusé à l'import")
                    } else {
                        None
                    };
                    if let Some(reason) = refused {
                        return Err(CoreError::Conflict(format!(
                            "export impossible : {relative} ne peut pas être exporté, {reason} ; retire ou renomme ce fichier"
                        ))
                        .into());
                    }
                    let file =
                        builder.add_file(&path, role, Some(&relative)).map_err(package_error)?;
                    record.files.push(file);
                }
                builder.add_record(record).map_err(package_error)?;
                {
                    let counter = counts.entry(table.entity_type().to_owned()).or_insert(0);
                    *counter = counter.saturating_add(1);
                }
                handled = handled.saturating_add(1);
                if handled.is_multiple_of(25) {
                    progress(ExecutionProgress::activity(format!(
                        "Préparation : {handled}/{total_records} enregistrements"
                    )));
                }
            }
        }
        progress(ExecutionProgress::step_started(format!(
            "Compression ({})",
            input.compression.profile().as_str()
        )));
        let mut relay = |event| relay_package_progress(progress, &shutdown, event);
        let output = super::package_output_path(&input.output, &label, &root_id);
        let summary = builder
            .write(
                &output,
                nemo_package::WriteOptions {
                    profile: input.compression.profile(),
                    overwrite: input.overwrite,
                    encryption: input.passphrase.clone().map(|passphrase| {
                        nemo_package::PackageEncryption { passphrase, work_factor: None }
                    }),
                },
                &mut relay,
            )
            .map_err(|error| super::package_write_error(error, &output))?;
        Ok(ExportPackageReport {
            path: summary.path.readable(),
            package_id: summary.manifest.package_id.clone(),
            scope: input.scope,
            label,
            records: counts,
            files: summary.manifest.blobs.len(),
            withheld_sensitive,
            uncompressed_bytes: summary.uncompressed_bytes,
            compressed_bytes: summary.compressed_bytes,
            size_percent: summary
                .compressed_bytes
                .saturating_mul(100)
                .checked_div(summary.uncompressed_bytes)
                .unwrap_or(100),
            check_code: nemo_package::check_code(&summary.sha256),
            encrypted: summary.encrypted,
            sha256: summary.sha256,
            compression: input.compression.profile().as_str().to_owned(),
            exclusions: summary.manifest.exclusions,
        })
    }
}
