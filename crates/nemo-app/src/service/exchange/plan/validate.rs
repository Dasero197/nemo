//! Validation stricte d'un package : structure, lignes, fichiers et zones autorisées.

use super::super::portable::{
    is_executable_name, is_native_executable, parent_directory, refuse_path_collisions, well_formed,
};
use super::*;

fn is_uuid_segment(segment: Option<&str>) -> bool {
    segment.is_some_and(|value| uuid::Uuid::parse_str(value).is_ok())
}

/// Zone autorisée d'un fichier selon l'enregistrement qui le porte.
fn allowed_path(record: &PackageRecord, path: &str) -> bool {
    if !well_formed(path) {
        return false;
    }
    match record.entity_type.as_str() {
        "material" => {
            // academic-years/<année>/courses/<cours>/materials/<id>/<fichier>
            let stored = column_text(&object(record), "stored_path").unwrap_or_default();
            let segments = stored.split('/').collect::<Vec<_>>();
            let directory = parent_directory(&stored);
            segments.len() == 7
                && segments.first() == Some(&"academic-years")
                && segments.get(2) == Some(&"courses")
                && segments.get(4) == Some(&"materials")
                && segments.get(5) == Some(&record.origin_id.as_str())
                && path.starts_with(&format!("{directory}/"))
        }
        "session" => {
            let id = &record.origin_id;
            let segments = path.split('/').collect::<Vec<_>>();
            path.starts_with(&format!(".nemo/digests/runs/{id}/"))
                || path.starts_with(&format!(".nemo/digests/prepared/{id}/"))
                || ((path.starts_with("ai/runs/") || path.starts_with("ai/checkpoints/"))
                    && segments.len() > 3
                    && is_uuid_segment(segments.get(2).copied()))
                || (path.starts_with("operations/")
                    && segments.len() > 2
                    && is_uuid_segment(segments.get(1).copied()))
                || (path.starts_with("academic-years/")
                    && nemo_domain::short_ref_from_str(id).is_some_and(|short| {
                        segments.len() > 6
                            && segments.get(2) == Some(&"courses")
                            && segments.get(4) == Some(&"sessions")
                            && segments
                                .get(5)
                                .is_some_and(|name| name.ends_with(&format!("_{short}")))
                    }))
        }
        _ => false,
    }
}

/// Tables admises pour chaque portée.
fn table_allowed(scope: ExchangeScope, table: ExchangeTable) -> bool {
    match scope {
        ExchangeScope::AcademicYear => true,
        ExchangeScope::Course => table != ExchangeTable::AcademicYears,
        ExchangeScope::Session => {
            !matches!(table, ExchangeTable::AcademicYears | ExchangeTable::Courses)
        }
        ExchangeScope::Document => !matches!(
            table,
            ExchangeTable::AcademicYears
                | ExchangeTable::Courses
                | ExchangeTable::Sessions
                | ExchangeTable::SessionMaterials
                | ExchangeTable::SessionTopics
                | ExchangeTable::Topics
                | ExchangeTable::TopicRelations
                | ExchangeTable::MaterialTopics
                | ExchangeTable::QuestionTopics
        ),
    }
}

fn root_table(scope: ExchangeScope) -> ExchangeTable {
    match scope {
        ExchangeScope::AcademicYear => ExchangeTable::AcademicYears,
        ExchangeScope::Course => ExchangeTable::Courses,
        ExchangeScope::Session => ExchangeTable::Sessions,
        ExchangeScope::Document => ExchangeTable::Materials,
    }
}

/// Colonnes de rattachement remplacées par la destination quand le package n'en fournit
/// pas la cible.
pub(super) fn is_parent_column(table: ExchangeTable, column: &str) -> bool {
    matches!(
        (table, column),
        (ExchangeTable::Courses, "academic_year_id")
            | (
                ExchangeTable::Sessions
                    | ExchangeTable::Materials
                    | ExchangeTable::Topics
                    | ExchangeTable::QuizQuestions,
                "course_id"
            )
    )
}

/// Package indexé par table, après contrôle de sa structure.
pub(super) struct Indexed<'a> {
    pub(super) scope: ExchangeScope,
    pub(super) root: &'a PackageRecord,
    by_table: BTreeMap<ExchangeTable, Vec<&'a PackageRecord>>,
    by_id: BTreeMap<&'a str, &'a PackageRecord>,
    pub(super) warnings: Vec<String>,
}

impl<'a> Indexed<'a> {
    pub(super) fn records(&self, table: ExchangeTable) -> Vec<&'a PackageRecord> {
        self.by_table.get(&table).cloned().unwrap_or_default()
    }

    pub(super) fn target(&self, record: &PackageRecord, column: &str) -> Option<&'a PackageRecord> {
        record.refs.get(column).and_then(|reference| self.by_id.get(reference.as_str()).copied())
    }
}

/// Contrôle structurel : portée, identifiants, références et fichiers. Un package qui
/// échoue ici n'a pas été produit par Nemo ou a été modifié.
pub(super) fn index_package<'a>(extracted: &'a ExtractedPackage) -> Result<Indexed<'a>, AppError> {
    let package = &extracted.package;
    let manifest = &package.manifest;
    let scope = ExchangeScope::from_entity_type(&manifest.scope.kind)
        .ok_or_else(|| refuse(format!("portée inconnue `{}`", manifest.scope.kind)))?;
    let mut by_table: BTreeMap<ExchangeTable, Vec<&PackageRecord>> = BTreeMap::new();
    let mut warnings = BTreeSet::new();
    for record in &package.records {
        match ExchangeTable::from_entity_type(&record.entity_type) {
            Some(table) if table_allowed(scope, table) => {
                by_table.entry(table).or_default().push(record);
            }
            Some(_) => {
                return Err(refuse(format!(
                    "des enregistrements `{}` n'ont pas leur place dans un package de type {}",
                    record.entity_type,
                    scope.label()
                )));
            }
            None => {
                warnings.insert(format!(
                    "enregistrements `{}` ignorés : inconnus de cette version de Nemo",
                    record.entity_type
                ));
            }
        }
    }
    let by_id = package
        .records
        .iter()
        .map(|record| (record.id.as_str(), record))
        .collect::<BTreeMap<_, _>>();
    let root = by_id
        .get(manifest.scope.root.as_str())
        .copied()
        .ok_or_else(|| refuse("enregistrement racine absent"))?;
    if by_table.get(&root_table(scope)).map_or(0, Vec::len) != 1
        || ExchangeTable::from_entity_type(&root.entity_type) != Some(root_table(scope))
    {
        return Err(refuse(format!(
            "un package de type {} contient une seule racine",
            scope.label()
        )));
    }
    let indexed =
        Indexed { scope, root, by_table, by_id, warnings: warnings.into_iter().collect() };
    validate_rows(&indexed)?;
    validate_files(extracted, &indexed)?;
    Ok(indexed)
}

fn validate_rows(indexed: &Indexed<'_>) -> Result<(), AppError> {
    for (table, records) in &indexed.by_table {
        for record in records {
            let row = object(record);
            // Un traitement en cours dans le vault d'origine n'a pas de processus
            // ici : importé tel quel, il bloquerait retrait et export à jamais.
            let state = column_text(&row, "state");
            let unfinished = match table {
                ExchangeTable::ProcessingJobs => {
                    matches!(state.as_deref(), Some("queued" | "running"))
                }
                ExchangeTable::ProcessingRuns => state.as_deref() == Some("running"),
                _ => false,
            };
            if unfinished {
                return Err(refuse("le package contient un traitement inachevé"));
            }
            if table.key_columns() == ["id"] {
                // Une option de question a pour identifiant `<version>:<clé>`, le reste un UUID.
                let well_formed_id = if *table == ExchangeTable::QuizOptions {
                    column_text(&row, "question_version_id")
                        .zip(column_text(&row, "option_key"))
                        .is_some_and(|(version, key)| {
                            uuid::Uuid::parse_str(&version).is_ok()
                                && record.origin_id == format!("{version}:{key}")
                        })
                } else {
                    uuid::Uuid::parse_str(&record.origin_id).is_ok()
                };
                if column_text(&row, "id").as_deref() != Some(record.origin_id.as_str())
                    || !well_formed_id
                {
                    return Err(refuse(format!(
                        "identifiant incohérent dans `{}`",
                        record.entity_type
                    )));
                }
            } else if origin_id(*table, &row) != record.origin_id {
                return Err(refuse(format!("clé incohérente dans `{}`", record.entity_type)));
            }
            for (fk_table, column, targets) in FOREIGN_KEYS {
                if fk_table != table {
                    continue;
                }
                let value = column_text(&row, column);
                match indexed.target(record, column) {
                    Some(target) => {
                        let allowed = targets.iter().any(|candidate| {
                            ExchangeTable::from_entity_type(&target.entity_type) == Some(*candidate)
                        });
                        if !allowed || value.as_deref() != Some(target.origin_id.as_str()) {
                            return Err(refuse(format!(
                                "référence `{column}` incohérente dans `{}`",
                                record.entity_type
                            )));
                        }
                        if *table == ExchangeTable::ProcessingJobs {
                            let expected = if target.entity_type == "session" {
                                "session"
                            } else {
                                "material"
                            };
                            if column_text(&row, "target_type").as_deref() != Some(expected) {
                                return Err(refuse("cible de traitement incohérente"));
                            }
                        }
                    }
                    None if record.refs.contains_key(*column) => {
                        return Err(refuse("référence vers un enregistrement absent"));
                    }
                    None => {
                        let optional = *table == ExchangeTable::Topics && *column == "parent_id";
                        let search_note = *table == ExchangeTable::SearchDocuments
                            && column_text(&row, "target_type").as_deref() == Some("note");
                        if value.is_some()
                            && !optional
                            && !search_note
                            && !is_parent_column(*table, column)
                        {
                            return Err(refuse(format!(
                                "`{}` désigne `{column}` hors du package",
                                record.entity_type
                            )));
                        }
                    }
                }
            }
            if *table == ExchangeTable::AcademicYears
                && let Some(timezone) = column_text(&row, "timezone")
                && Vault::validate_timezone(&timezone).is_err()
            {
                // Une année importée avec un fuseau illisible daterait ses séances
                // dans le fuseau du vault, sans le dire : le package est refusé.
                let label =
                    column_label(&row, "label").unwrap_or_else(|| display_line(&record.origin_id));
                let timezone = display_line(&timezone);
                return Err(refuse(format!(
                    "l'année `{label}` porte le fuseau horaire IANA inconnu `{timezone}` ; \
                     demande un nouvel export à la source (fuseaux valides : Europe/Paris, UTC...)"
                )));
            }
            if *table == ExchangeTable::SearchDocuments {
                validate_search_document(indexed, record, &row)?;
            }
        }
    }
    Ok(())
}

fn validate_search_document(
    indexed: &Indexed<'_>,
    record: &PackageRecord,
    row: &ExchangeRow,
) -> Result<(), AppError> {
    let target_type = column_text(row, "target_type").unwrap_or_default();
    let target = indexed.target(record, "target_id");
    let valid = match target_type.as_str() {
        "material" => target.is_some_and(|target| target.entity_type == "material"),
        "extraction" | "transcript" => {
            target.is_some_and(|target| target.entity_type == "processing_run")
        }
        "note" => column_text(row, "target_id")
            .and_then(|id| id.split(':').next().map(str::to_owned))
            .is_some_and(|run| {
                indexed.by_id.contains_key(nemo_package::record_id("processing_run", &run).as_str())
            }),
        _ => false,
    };
    if valid { Ok(()) } else { Err(refuse("entrée d'index sans cible dans le package")) }
}

/// Seules zones du vault qu'un import peut écrire.
pub(super) const IMPORT_ZONES: [&str; 6] = [
    "academic-years/",
    ".nemo/digests/runs/",
    ".nemo/digests/prepared/",
    "ai/runs/",
    "ai/checkpoints/",
    "operations/",
];

/// Taille maximale d'un manifeste de digest lu pour retrouver les opérations citées.
const MAX_DIGEST_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;

/// N'admet sous `ai/runs/`, `ai/checkpoints/` et `operations/` que les opérations citées
/// par les manifestes de digest du package, comme à l'export : un package ne peut pas
/// déposer de fichiers dans une opération locale sans rapport avec son contenu.
fn refuse_uncited_operations(
    extracted: &ExtractedPackage,
    paths: &BTreeMap<&str, &str>,
) -> Result<(), AppError> {
    let mut cited = BTreeSet::new();
    for (path, sha) in paths {
        if !(path.starts_with(".nemo/digests/runs/")
            && (path.ends_with("/manifest.json") || path.ends_with("/request.json")))
        {
            continue;
        }
        let Some(blob) = extracted.blob_path(sha) else {
            return Err(refuse("contenu absent"));
        };
        let size = fs::metadata(&blob).map(|metadata| metadata.len()).unwrap_or(u64::MAX);
        if size > MAX_DIGEST_MANIFEST_BYTES {
            return Err(refuse(format!("manifeste de digest trop volumineux : {path}")));
        }
        let bytes = fs::read(&blob).map_err(|error| {
            CoreError::Persistence(format!("contenu extrait illisible : {error}"))
        })?;
        if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            super::export::operation_ids(&value, &mut cited);
        }
    }
    for path in paths.keys() {
        let segments = path.split('/').collect::<Vec<_>>();
        let operation = if path.starts_with("ai/runs/") || path.starts_with("ai/checkpoints/") {
            segments.get(2)
        } else if path.starts_with("operations/") {
            segments.get(1)
        } else {
            continue;
        };
        if !operation.is_some_and(|id| cited.contains(*id)) {
            return Err(refuse(format!(
                "fichier d'une opération que les digests du package ne citent pas : {path}"
            )));
        }
    }
    Ok(())
}

fn validate_files(extracted: &ExtractedPackage, indexed: &Indexed<'_>) -> Result<(), AppError> {
    let mut paths: BTreeMap<&str, &str> = BTreeMap::new();
    for record in &extracted.package.records {
        if ExchangeTable::from_entity_type(&record.entity_type).is_none() {
            // Un type inconnu est ignoré, mais jamais ses fichiers : ils
            // échapperaient au contrôle de zone et seraient écrits dans le vault.
            if !record.files.is_empty() {
                return Err(refuse(format!(
                    "des fichiers sont attachés au type inconnu `{}`",
                    record.entity_type
                )));
            }
            continue;
        }
        if record.entity_type == "material" {
            check_material_original(record, extracted.package.manifest.format_version.minor)?;
        } else if !record.files.is_empty() && record.entity_type != "session" {
            return Err(refuse(format!("des fichiers sont attachés à `{}`", record.entity_type)));
        }
        for file in &record.files {
            let path = file.name.as_deref().unwrap_or_default();
            if !allowed_path(record, path) {
                return Err(refuse(format!(
                    "chemin de fichier non autorisé pour `{}` : {path:?}",
                    record.entity_type
                )));
            }
            if is_executable_name(path) {
                return Err(refuse(format!(
                    "le package contient un programme ou un script exécutable : {path}"
                )));
            }
            if let Some(previous) = paths.insert(path, file.sha256.as_str())
                && previous != file.sha256
            {
                return Err(refuse(format!(
                    "deux contenus différents pour un même chemin : {path}"
                )));
            }
        }
    }
    refuse_path_collisions(paths.keys().copied())?;
    refuse_uncited_operations(extracted, &paths)?;
    for blob in &extracted.package.manifest.blobs {
        let path = extracted.blob_path(&blob.sha256).ok_or_else(|| refuse("contenu absent"))?;
        if is_native_executable(&path)? {
            let name = extracted
                .package
                .records
                .iter()
                .flat_map(|record| &record.files)
                .find(|file| file.sha256 == blob.sha256)
                .and_then(|file| file.name.as_deref())
                .unwrap_or("contenu sans nom");
            return Err(refuse(format!("le package contient un programme exécutable : {name}")));
        }
    }
    // Chemins des traitements : dans la zone de leur cible.
    for run in indexed.records(ExchangeTable::ProcessingRuns) {
        let row = object(run);
        let target = indexed
            .target(run, "job_id")
            .and_then(|job| indexed.target(job, "target_id"))
            .ok_or_else(|| refuse("traitement sans cible dans le package"))?;
        for column in ["input_manifest_path", "output_path"] {
            if let Some(path) = column_text(&row, column)
                && !allowed_path(target, &path)
            {
                return Err(refuse("chemin de traitement hors de la zone de sa cible"));
            }
        }
    }
    Ok(())
}

/// Un document porte exactement un original, et cet original est celui que décrit sa fiche
/// (chemin, empreinte, taille).
pub(in crate::service::exchange) fn check_material_original(
    record: &PackageRecord,
    format_minor: u32,
) -> Result<(), AppError> {
    let row = object(record);
    let originals = record.files.iter().filter(|file| file.role == "original").collect::<Vec<_>>();
    let removed = row.get("original_removed").and_then(serde_json::Value::as_bool).unwrap_or(false);
    if removed {
        let [original] = originals.as_slice() else {
            return Err(refuse(
                "un original retiré doit avoir une seule entrée descriptive dans le package",
            ));
        };
        let size = row.get("size_bytes").and_then(serde_json::Value::as_u64);
        if format_minor < 1
            || !original.withheld
            || original.name != column_text(&row, "stored_path")
            || Some(original.sha256.as_str()) != column_text(&row, "sha256").as_deref()
            || Some(original.size) != size
        {
            return Err(refuse(
                "un original retiré exige une entrée `withheld` cohérente et le format 1.1",
            ));
        }
        return Ok(());
    }
    let [original] = originals.as_slice() else {
        return Err(refuse("un document doit porter exactement un original"));
    };
    let size = row.get("size_bytes").and_then(serde_json::Value::as_u64);
    if original.withheld
        || original.name != column_text(&row, "stored_path")
        || Some(original.sha256.as_str()) != column_text(&row, "sha256").as_deref()
        || Some(original.size) != size
    {
        return Err(refuse("l'original d'un document ne correspond pas à sa fiche"));
    }
    Ok(())
}
