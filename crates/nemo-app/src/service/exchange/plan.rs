//! Plan d'import : validation stricte du package, destination, identités, réancrage des
//! dérivations, lignes finales et actions sur les fichiers.
//!
//! Le plan ne modifie que son propre répertoire de travail (`.nemo/imports/<plan>/`). Il est
//! recalculé à l'application et comparé par empreinte : si le vault a changé entre-temps,
//! l'application est refusée.
use aho_corasick::{AhoCorasick, MatchKind};
use nemo_core::{EntityOrigin, exchange_row_key};
use nemo_domain::YearId;
use nemo_package::{ExtractedPackage, PackageRecord};

use super::export::{FOREIGN_KEYS, origin_id};
use super::*;

/// Taille maximale d'un fichier texte dont les références sont réécrites en mémoire.
const MAX_REWRITE_BYTES: u64 = 32 << 20;
/// Extensions des fichiers textuels susceptibles de contenir des références.
const TEXT_EXTENSIONS: &[&str] =
    &["json", "jsonl", "md", "txt", "csv", "toml", "yaml", "yml", "srt", "vtt"];
/// Extensions refusées : programmes et scripts qu'un double-clic exécuterait.
const EXECUTABLE_EXTENSIONS: &[&str] = &[
    "exe", "dll", "scr", "msi", "msix", "com", "bat", "cmd", "ps1", "psm1", "vbs", "vbe", "wsf",
    "lnk", "cpl", "sys", "jar", "apk", "appimage", "deb", "rpm", "dmg", "pkg", "so", "dylib",
];
/// Noms réservés par Windows, refusés partout pour garder des vaults portables.
const WINDOWS_RESERVED: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Action sur un fichier du package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum FileActionKind {
    /// Absent du vault : il sera écrit.
    Create,
    /// Déjà présent avec le même contenu : rien à faire.
    Identical,
    /// Présent avec un autre contenu : la version locale est gardée.
    Conflict,
}

/// Provenance du contenu à écrire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub(super) enum FileSource {
    /// Contenu tel qu'il figure dans le package.
    Package,
    /// Contenu réécrit pour le réancrage, rangé dans `.nemo/imports/<plan>/rewritten/`.
    Rewritten,
    /// Lien physique vers un fichier local identique (même SHA-256), copie à défaut.
    Link { from: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct FileAction {
    /// SHA-256 du contenu final.
    pub(super) sha256: String,
    /// SHA-256 du contenu dans le package (identique sauf réécriture).
    pub(super) package_sha256: String,
    pub(super) size: u64,
    pub(super) path: String,
    pub(super) kind: FileActionKind,
    pub(super) source: FileSource,
}

/// Plan complet, recalculable à l'identique tant que le vault ne change pas.
pub(super) struct ComputedPlan {
    pub(super) report: ImportPlanReport,
    pub(super) rows: Vec<(ExchangeTable, ExchangeRow)>,
    pub(super) origins: Vec<EntityOrigin>,
    pub(super) files: Vec<FileAction>,
    pub(super) reactivate: Vec<String>,
    pub(super) target_key: String,
    pub(super) root_origin_id: String,
    pub(super) fingerprint: String,
}

/// Contexte cible résolu.
#[derive(Default)]
struct Destination {
    year: Option<String>,
    course: Option<String>,
    session: Option<String>,
    description: String,
    target_key: String,
}

/// Décision prise pour un document du package.
enum MaterialFate {
    /// Créé tel quel.
    Create,
    /// Déjà présent sous le même identifiant dans le cours cible.
    Present,
    /// Même contenu déjà présent dans le cours cible sous un autre identifiant : les
    /// dérivations importées sont rattachées au document local.
    Reanchor { local: ExchangeRow },
    /// Identifiant déjà utilisé dans un autre cours : nouveau document dans le cours cible.
    NewIdentity { id: String, stored_path: String },
}

fn object(record: &PackageRecord) -> ExchangeRow {
    record.data.as_object().cloned().unwrap_or_default()
}

fn origin_of(record_id: &str) -> &str {
    record_id.split_once('/').map_or(record_id, |(_, origin)| origin)
}

fn refuse(message: impl Into<String>) -> AppError {
    CoreError::Conflict(format!("package refusé : {}", message.into())).into()
}

fn parent_directory(path: &str) -> String {
    path.rsplit_once('/').map(|(directory, _)| directory.to_owned()).unwrap_or_default()
}

fn extension_of(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map(|(_, extension)| extension.to_ascii_lowercase()).unwrap_or_default()
}

/// Chemin relatif bien formé, portable et sans élément dangereux.
fn well_formed(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && !path.starts_with('/')
        && path.split('/').all(|segment| {
            let lower = segment.to_ascii_lowercase();
            let stem = lower.split('.').next().unwrap_or_default();
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && !segment.ends_with('.')
                && !segment.ends_with(' ')
                && !segment.chars().any(|character| {
                    character.is_control()
                        || matches!(character, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                })
                && !WINDOWS_RESERVED.contains(&stem)
        })
}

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

/// Programme natif reconnu à sa signature (ELF, PE, Mach-O, classe Java).
fn is_native_executable(path: &Path) -> Result<bool, AppError> {
    use std::io::Read as _;
    let mut head = [0_u8; 512];
    let mut file = fs::File::open(path)
        .map_err(|error| CoreError::Persistence(format!("contenu extrait illisible : {error}")))?;
    let mut read = 0;
    while read < head.len() {
        match file.read(&mut head[read..]) {
            Ok(0) => break,
            Ok(count) => read += count,
            Err(error) => {
                return Err(
                    CoreError::Persistence(format!("contenu extrait illisible : {error}")).into()
                );
            }
        }
    }
    let head = &head[..read];
    let magic = |bytes: &[u8]| head.starts_with(bytes);
    if magic(b"\x7fELF")
        || magic(&[0xfe, 0xed, 0xfa, 0xce])
        || magic(&[0xfe, 0xed, 0xfa, 0xcf])
        || magic(&[0xce, 0xfa, 0xed, 0xfe])
        || magic(&[0xcf, 0xfa, 0xed, 0xfe])
        || magic(&[0xca, 0xfe, 0xba, 0xbe])
    {
        return Ok(true);
    }
    // PE : en-tête MZ puis signature PE à l'offset indiqué en 0x3c.
    if magic(b"MZ") && head.len() >= 0x40 {
        let offset = u32::from_le_bytes([head[0x3c], head[0x3d], head[0x3e], head[0x3f]]);
        let offset = usize::try_from(offset).unwrap_or(usize::MAX);
        if offset.checked_add(4).is_some_and(|end| end <= head.len())
            && head.get(offset..offset + 4) == Some(b"PE\0\0".as_slice())
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Identifiant stable d'un élément copié sous une nouvelle identité (son identifiant
/// d'origine est déjà pris ailleurs dans ce vault) : même horodatage UUIDv7, partie aléatoire
/// dérivée de l'origine et du cours (ou de l'année) de destination. Le même import vers la
/// même destination donne toujours le même identifiant.
fn derived_id(origin: &str, seed: &str) -> String {
    let digest = sha2::Sha256::digest(format!("nemo-import:{origin}:{seed}").as_bytes());
    let millis = uuid::Uuid::parse_str(origin)
        .map(|value| {
            let bytes = value.as_bytes();
            u64::from_be_bytes([0, 0, bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5]])
        })
        .unwrap_or(0);
    let mut random = [0_u8; 10];
    random.copy_from_slice(&digest[..10]);
    uuid::Builder::from_unix_timestamp_millis(millis, &random).into_uuid().to_string()
}

/// Remplacements simultanés, le plus long l'emportant (chemins avant identifiants). Une
/// correspondance identique est gardée : elle protège un emplacement d'une règle plus large.
struct Rewriter {
    patterns: Vec<String>,
    replacements: Vec<String>,
    automaton: Option<AhoCorasick>,
}

impl Rewriter {
    fn new(map: &BTreeMap<String, String>) -> Result<Self, AppError> {
        let (patterns, replacements): (Vec<_>, Vec<_>) = map
            .iter()
            .filter(|(from, _)| !from.is_empty())
            .map(|(from, to)| (from.clone(), to.clone()))
            .unzip();
        let automaton = if patterns.is_empty() {
            None
        } else {
            Some(
                AhoCorasick::builder()
                    .match_kind(MatchKind::LeftmostLongest)
                    .build(&patterns)
                    .map_err(|error| CoreError::Persistence(format!("réécriture : {error}")))?,
            )
        };
        Ok(Self { patterns, replacements, automaton })
    }

    fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }

    fn text(&self, value: &str) -> String {
        match &self.automaton {
            Some(automaton) => automaton.replace_all(value, &self.replacements),
            None => value.to_owned(),
        }
    }

    fn bytes(&self, value: &[u8]) -> Vec<u8> {
        match &self.automaton {
            Some(automaton) => automaton.replace_all_bytes(value, &self.replacements),
            None => value.to_vec(),
        }
    }

    fn row(&self, row: &mut ExchangeRow) {
        if self.is_empty() {
            return;
        }
        for value in row.values_mut() {
            if let serde_json::Value::String(text) = value {
                *text = self.text(text);
            }
        }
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
fn is_parent_column(table: ExchangeTable, column: &str) -> bool {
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
struct Indexed<'a> {
    scope: ExchangeScope,
    root: &'a PackageRecord,
    by_table: BTreeMap<ExchangeTable, Vec<&'a PackageRecord>>,
    by_id: BTreeMap<&'a str, &'a PackageRecord>,
    warnings: Vec<String>,
}

impl<'a> Indexed<'a> {
    fn records(&self, table: ExchangeTable) -> Vec<&'a PackageRecord> {
        self.by_table.get(&table).cloned().unwrap_or_default()
    }

    fn target(&self, record: &PackageRecord, column: &str) -> Option<&'a PackageRecord> {
        record.refs.get(column).and_then(|reference| self.by_id.get(reference.as_str()).copied())
    }
}

/// Contrôle structurel : portée, identifiants, références et fichiers. Un package qui
/// échoue ici n'a pas été produit par Nemo ou a été modifié.
fn index_package<'a>(extracted: &'a ExtractedPackage) -> Result<Indexed<'a>, AppError> {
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

fn validate_files(extracted: &ExtractedPackage, indexed: &Indexed<'_>) -> Result<(), AppError> {
    let mut paths: BTreeMap<&str, &str> = BTreeMap::new();
    for record in &extracted.package.records {
        if ExchangeTable::from_entity_type(&record.entity_type).is_none() {
            continue;
        }
        if record.entity_type == "material" {
            let row = object(record);
            let originals =
                record.files.iter().filter(|file| file.role == "original").collect::<Vec<_>>();
            let [original] = originals.as_slice() else {
                return Err(refuse("un document doit porter exactement un original"));
            };
            let size = row.get("size_bytes").and_then(serde_json::Value::as_u64);
            if original.name != column_text(&row, "stored_path")
                || Some(original.sha256.as_str()) != column_text(&row, "sha256").as_deref()
                || Some(original.size) != size
            {
                return Err(refuse("l'original d'un document ne correspond pas à sa fiche"));
            }
        } else if !record.files.is_empty() && record.entity_type != "session" {
            return Err(refuse(format!("des fichiers sont attachés à `{}`", record.entity_type)));
        }
        for file in &record.files {
            let path = file.name.as_deref().unwrap_or_default();
            if !allowed_path(record, path) {
                return Err(refuse(format!(
                    "chemin de fichier non autorisé pour `{}`",
                    record.entity_type
                )));
            }
            if EXECUTABLE_EXTENSIONS.contains(&extension_of(path).as_str()) {
                return Err(refuse("le package contient un programme ou un script exécutable"));
            }
            if let Some(previous) = paths.insert(path, file.sha256.as_str())
                && previous != file.sha256
            {
                return Err(refuse("deux contenus différents pour un même chemin"));
            }
        }
    }
    for blob in &extracted.package.manifest.blobs {
        let path = extracted.blob_path(&blob.sha256).ok_or_else(|| refuse("contenu absent"))?;
        if is_native_executable(&path)? {
            return Err(refuse("le package contient un programme exécutable"));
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

impl NemoApp {
    fn resolve_destination(
        &self,
        indexed: &Indexed<'_>,
        target: &ImportTargetInput,
        tokens: &mut BTreeMap<String, String>,
        merges: &mut Vec<String>,
    ) -> Result<Destination, AppError> {
        let scope = indexed.scope;
        let root_id = indexed.root.origin_id.clone();
        let data = object(indexed.root);
        let exchange = self.exchange();
        let existing = |table: ExchangeTable| -> Result<Option<ExchangeRow>, AppError> {
            Ok(exchange
                .exchange_rows(table, "id", std::slice::from_ref(&root_id))?
                .into_iter()
                .next())
        };
        let conflict =
            |message: &str| -> AppError { CoreError::Conflict(message.to_owned()).into() };
        let mut destination = Destination::default();
        match scope {
            ExchangeScope::AcademicYear => {
                if target.into_course.is_some() || target.into_session.is_some() {
                    return Err(conflict(
                        "une année s'importe avec --into-year (fusion) ou sans destination",
                    ));
                }
                let label = column_text(&data, "label").unwrap_or_default();
                if let Some(reference) = &target.into_year {
                    let year = self.resolve_year(reference)?;
                    if year.id.to_string() != root_id {
                        tokens.insert(root_id.clone(), year.id.to_string());
                        merges.push(format!("année « {label} » fusionnée dans « {} »", year.label));
                    }
                    destination.year = Some(year.id.to_string());
                    destination.description = format!("année existante « {} »", year.label);
                } else {
                    let already = existing(ExchangeTable::AcademicYears)?.is_some();
                    if !already
                        && let Some(year) = self
                            .repository
                            .list_years()?
                            .into_iter()
                            .find(|year| year.label.eq_ignore_ascii_case(&label))
                    {
                        return Err(CoreError::Conflict(format!(
                            "l'année « {} » existe déjà ; ajoute --into-year \"{}\" pour fusionner",
                            year.label, year.label
                        ))
                        .into());
                    }
                    destination.year = Some(root_id.clone());
                    destination.description = if already {
                        format!("année « {label} » déjà présente (import précédent)")
                    } else {
                        format!("nouvelle année « {label} » (non activée)")
                    };
                }
                destination.target_key =
                    format!("academic_year:{}", destination.year.clone().unwrap_or_default());
            }
            ExchangeScope::Course => {
                if target.into_session.is_some() {
                    return Err(conflict("--into-session ne s'applique qu'à un document"));
                }
                let name = column_text(&data, "name").unwrap_or_default();
                let slug = column_text(&data, "slug").unwrap_or_default();
                if let Some(reference) = &target.into_course {
                    let course = self.resolve_course(reference)?;
                    if let Some(year) = &target.into_year
                        && self.resolve_year(year)?.id != course.academic_year_id
                    {
                        return Err(conflict("le cours cible n'appartient pas à l'année indiquée"));
                    }
                    if course.id.to_string() != root_id {
                        tokens.insert(root_id.clone(), course.id.to_string());
                        merges.push(format!("cours « {name} » fusionné dans « {} »", course.name));
                    }
                    destination.course = Some(course.id.to_string());
                    destination.year = Some(course.academic_year_id.to_string());
                    destination.description = format!("cours existant « {} »", course.name);
                } else if let Some(local) = existing(ExchangeTable::Courses)? {
                    let year = column_text(&local, "academic_year_id").unwrap_or_default();
                    if let Some(reference) = &target.into_year
                        && self.resolve_year(reference)?.id.to_string() != year
                    {
                        return Err(conflict(
                            "ce cours existe déjà dans une autre année de ce vault ; importe-le avec --into-course",
                        ));
                    }
                    destination.course = Some(root_id.clone());
                    destination.year = Some(year);
                    destination.description = format!("cours déjà présent « {name} » (complété)");
                } else {
                    let reference = target.into_year.as_deref().ok_or_else(|| {
                        conflict("indique l'année de destination avec --into-year, ou un cours existant avec --into-course")
                    })?;
                    let year = self.resolve_year(reference)?;
                    if let Some(course) = self
                        .repository
                        .list_courses(Some(year.id))?
                        .into_iter()
                        .find(|course| course.slug == slug)
                    {
                        return Err(CoreError::Conflict(format!(
                            "un cours « {} » existe déjà dans « {} » ; ajoute --into-course \"{}\" pour fusionner",
                            course.name, year.label, course.name
                        ))
                        .into());
                    }
                    destination.course = Some(root_id.clone());
                    destination.year = Some(year.id.to_string());
                    destination.description =
                        format!("nouveau cours « {name} » dans « {} »", year.label);
                }
                destination.target_key =
                    format!("course:{}", destination.course.clone().unwrap_or_default());
            }
            ExchangeScope::Session | ExchangeScope::Document => {
                if scope == ExchangeScope::Session && target.into_session.is_some() {
                    return Err(conflict(
                        "la fusion de deux séances n'est pas prise en charge : la séance est importée comme séance du cours choisi",
                    ));
                }
                if target.into_year.is_some() {
                    return Err(conflict("--into-year ne s'applique qu'à une année ou un cours"));
                }
                let table = if scope == ExchangeScope::Session {
                    ExchangeTable::Sessions
                } else {
                    ExchangeTable::Materials
                };
                let local = existing(table)?;
                let course = match &target.into_course {
                    Some(reference) => self.resolve_course(reference)?,
                    None => {
                        let local_course = local
                            .as_ref()
                            .and_then(|row| column_text(row, "course_id"))
                            .and_then(|id| CourseId::from_str(&id).ok())
                            .ok_or_else(|| {
                                conflict("indique le cours de destination avec --into-course")
                            })?;
                        self.repository
                            .get_course(local_course)?
                            .ok_or_else(|| conflict("cours de l'élément local introuvable"))?
                    }
                };
                if scope == ExchangeScope::Session
                    && let Some(local) = &local
                    && column_text(local, "course_id") != Some(course.id.to_string())
                {
                    return Err(conflict(
                        "cette séance existe déjà dans un autre cours de ce vault",
                    ));
                }
                destination.course = Some(course.id.to_string());
                destination.year = Some(course.academic_year_id.to_string());
                destination.description = format!("cours « {} »", course.name);
                if let Some(reference) = &target.into_session {
                    let session = self.resolve_session(reference)?;
                    if session.course_id != course.id {
                        return Err(conflict(
                            "la séance cible n'appartient pas au cours de destination",
                        ));
                    }
                    destination.description.push_str(&format!(
                        ", séance du {} « {} »",
                        session.session_date, session.title
                    ));
                    destination.session = Some(session.id.to_string());
                }
                destination.target_key = format!(
                    "{}:{}:{}",
                    scope.entity_type(),
                    course.id,
                    destination.session.clone().unwrap_or_default()
                );
            }
        }
        Ok(destination)
    }

    /// Année (libellé) et cours (slug, référence courte) d'un cours de destination, local
    /// ou créé par ce même import.
    fn course_path_parts(
        &self,
        indexed: &Indexed<'_>,
        course_id: &str,
        destination: &Destination,
    ) -> Result<(String, String, String), AppError> {
        if let Ok(id) = CourseId::from_str(course_id)
            && let Some(course) = self.repository.get_course(id)?
        {
            let year = self.repository.get_year(course.academic_year_id)?.ok_or_else(|| {
                CoreError::NotFound {
                    entity: "année académique",
                    reference: course.academic_year_id.to_string(),
                }
            })?;
            return Ok((year.label, course.slug, course.id.short_ref()));
        }
        let record = indexed
            .records(ExchangeTable::Courses)
            .into_iter()
            .find(|record| record.origin_id == course_id)
            .ok_or_else(|| refuse("cours de destination inconnu"))?;
        let row = object(record);
        let year_id = indexed
            .target(record, "academic_year_id")
            .map(|year| year.origin_id.clone())
            .or_else(|| destination.year.clone())
            .unwrap_or_default();
        let label = match indexed
            .records(ExchangeTable::AcademicYears)
            .into_iter()
            .find(|year| year.origin_id == year_id)
        {
            Some(year) => column_text(&object(year), "label").unwrap_or_default(),
            None => YearId::from_str(&year_id)
                .ok()
                .and_then(|id| self.repository.get_year(id).ok().flatten())
                .map(|year| year.label)
                .unwrap_or_default(),
        };
        Ok((
            label,
            column_text(&row, "slug").unwrap_or_default(),
            nemo_domain::short_ref_from_str(course_id).unwrap_or_default(),
        ))
    }

    /// Calcule le plan d'un package extrait vers une destination. N'écrit que les contenus
    /// réécrits, dans `rewritten_dir`.
    pub(super) fn compute_plan(
        &self,
        package: &ExtractedPackage,
        target: &ImportTargetInput,
        rewritten_dir: &Path,
    ) -> Result<ComputedPlan, AppError> {
        let indexed = index_package(package)?;
        let manifest = &package.package.manifest;
        let scope = indexed.scope;
        let exchange = self.exchange();
        let mut tokens: BTreeMap<String, String> = BTreeMap::new();
        let mut merges = Vec::new();
        let destination = self.resolve_destination(&indexed, target, &mut tokens, &mut merges)?;
        let mut skip: BTreeSet<String> = BTreeSet::new();
        if tokens.contains_key(&indexed.root.origin_id) {
            skip.insert(indexed.root.id.clone());
        }
        // Cours final d'une ligne rattachée à un cours.
        let final_course = |record: &PackageRecord, tokens: &BTreeMap<String, String>| match indexed
            .target(record, "course_id")
        {
            Some(course) => Some(
                tokens.get(&course.origin_id).cloned().unwrap_or_else(|| course.origin_id.clone()),
            ),
            None => destination.course.clone(),
        };

        // Fusion d'année : un cours du même slug dans l'année cible est le même cours.
        if scope == ExchangeScope::AcademicYear && tokens.contains_key(&indexed.root.origin_id) {
            let year = destination.year.clone().unwrap_or_default();
            let local =
                exchange.exchange_rows(ExchangeTable::Courses, "academic_year_id", &[year])?;
            for record in indexed.records(ExchangeTable::Courses) {
                let row = object(record);
                if let Some(local) = local.iter().find(|course| {
                    column_text(course, "slug") == column_text(&row, "slug")
                        && column_text(course, "id") != Some(record.origin_id.clone())
                }) {
                    tokens.insert(
                        record.origin_id.clone(),
                        column_text(local, "id").unwrap_or_default(),
                    );
                    skip.insert(record.id.clone());
                    merges.push(format!(
                        "cours « {} » fusionné avec le cours local du même nom",
                        column_text(&row, "name").unwrap_or_default()
                    ));
                }
            }
        }
        // Notions : une notion du même slug dans le cours final est la même notion.
        let topic_records = indexed.records(ExchangeTable::Topics);
        let topic_courses = topic_records
            .iter()
            .filter_map(|record| final_course(record, &tokens))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let local_topics =
            exchange.exchange_rows(ExchangeTable::Topics, "course_id", &topic_courses)?;
        for record in &topic_records {
            let row = object(record);
            let course = final_course(record, &tokens);
            if let Some(local) = local_topics.iter().find(|topic| {
                column_text(topic, "course_id") == course
                    && column_text(topic, "slug") == column_text(&row, "slug")
                    && column_text(topic, "id") != Some(record.origin_id.clone())
            }) {
                tokens
                    .insert(record.origin_id.clone(), column_text(local, "id").unwrap_or_default());
                skip.insert(record.id.clone());
                merges.push(format!(
                    "notion « {} » rapprochée de la notion locale du même nom",
                    column_text(&row, "name").unwrap_or_default()
                ));
            }
        }

        // Dossiers de cours : un contenu rangé sous le dossier d'un cours du package va dans le
        // dossier du cours final (cours cible, cours fusionné, année renommée).
        let mut path_tokens: BTreeMap<String, String> = BTreeMap::new();
        let course_prefix = |path: &str| -> Option<String> {
            let segments = path.split('/').collect::<Vec<_>>();
            (segments.len() > 4
                && segments.first() == Some(&"academic-years")
                && segments.get(2) == Some(&"courses"))
            .then(|| format!("{}/", segments[..4].join("/")))
        };
        let mut course_dirs: BTreeMap<String, String> = BTreeMap::new();
        for record in indexed
            .records(ExchangeTable::Materials)
            .into_iter()
            .chain(indexed.records(ExchangeTable::Sessions))
        {
            let Some(course) = final_course(record, &tokens) else { continue };
            let paths = column_text(&object(record), "stored_path")
                .into_iter()
                .chain(record.files.iter().filter_map(|file| file.name.clone()));
            for path in paths {
                let Some(prefix) = course_prefix(&path) else { continue };
                let (year_label, slug, short) =
                    self.course_path_parts(&indexed, &course, &destination)?;
                let directory = format!(
                    "academic-years/{}/courses/{short}_{}/",
                    super::super::resource_helpers::safe_path_segment(&year_label),
                    super::super::resource_helpers::safe_path_segment(&slug)
                );
                if let Some(previous) = course_dirs.insert(prefix.clone(), directory.clone())
                    && previous != directory
                {
                    return Err(refuse("un même dossier de cours rattaché à deux cours"));
                }
                path_tokens.insert(prefix, directory);
            }
        }

        // Documents : une empreinte SHA-256 identifie un contenu ; jamais de doublon dans un cours.
        let material_records = indexed.records(ExchangeTable::Materials);
        let ids =
            material_records.iter().map(|record| record.origin_id.clone()).collect::<Vec<_>>();
        let shas = material_records
            .iter()
            .filter_map(|record| column_text(&object(record), "sha256"))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let local_by_id = exchange.exchange_rows(ExchangeTable::Materials, "id", &ids)?;
        let local_by_sha = exchange.exchange_rows(ExchangeTable::Materials, "sha256", &shas)?;
        let mut fates: BTreeMap<String, MaterialFate> = BTreeMap::new();
        let mut reactivate = Vec::new();
        let mut skipped_files: BTreeSet<(String, String)> = BTreeSet::new();
        let mut reanchored = 0_usize;
        for record in &material_records {
            let row = object(record);
            let origin = record.origin_id.clone();
            let course = final_course(record, &tokens).unwrap_or_default();
            let sha = column_text(&row, "sha256").unwrap_or_default();
            let stored = column_text(&row, "stored_path").unwrap_or_default();
            let name = column_text(&row, "original_name").unwrap_or_default();
            let same_content = local_by_sha.iter().find(|local| {
                column_text(local, "course_id").as_deref() == Some(course.as_str())
                    && column_text(local, "sha256").as_deref() == Some(sha.as_str())
            });
            let same_id = local_by_id
                .iter()
                .find(|local| column_text(local, "id").as_deref() == Some(origin.as_str()));
            let fate = if let Some(local) = same_content {
                let local_id = column_text(local, "id").unwrap_or_default();
                if local.get("archived_at").is_some_and(|value| !value.is_null()) {
                    reactivate.push(local_id.clone());
                    merges.push(format!("document « {name} » retiré localement : il est restauré"));
                }
                if local_id == origin {
                    MaterialFate::Present
                } else {
                    reanchored += 1;
                    merges.push(format!(
                        "document « {name} » déjà présent (même contenu) : ses dérivations importées sont rattachées au document local"
                    ));
                    MaterialFate::Reanchor { local: local.clone() }
                }
            } else if let Some(local) = same_id {
                if column_text(local, "course_id").as_deref() == Some(course.as_str()) {
                    return Err(refuse(
                        "un document local porte le même identifiant avec un autre contenu",
                    ));
                }
                let id = derived_id(&origin, &course);
                let (year_label, course_slug, course_short) =
                    self.course_path_parts(&indexed, &course, &destination)?;
                let stored_path = super::super::resource_helpers::material_storage_path(
                    &year_label,
                    &course_slug,
                    &course_short,
                    &id,
                    &extension_of(&stored),
                )
                .to_string_lossy()
                .replace('\\', "/");
                merges.push(format!(
                    "document « {name} » déjà rangé dans un autre cours : nouveau document dans le cours cible, original partagé"
                ));
                MaterialFate::NewIdentity { id, stored_path }
            } else {
                MaterialFate::Create
            };
            match &fate {
                MaterialFate::Reanchor { local } => {
                    let local_id = column_text(local, "id").unwrap_or_default();
                    let local_path = column_text(local, "stored_path").unwrap_or_default();
                    let local_dir = parent_directory(&local_path);
                    skip.insert(record.id.clone());
                    tokens.insert(origin.clone(), local_id);
                    path_tokens.insert(stored.clone(), local_path.clone());
                    path_tokens
                        .insert(format!("{}/", parent_directory(&stored)), format!("{local_dir}/"));
                    let metadata = format!("{}/metadata.json", parent_directory(&stored));
                    if self.vault.resolve_relative(format!("{local_dir}/metadata.json"))?.exists() {
                        skipped_files.insert((record.id.clone(), metadata));
                    }
                }
                MaterialFate::NewIdentity { id, stored_path } => {
                    tokens.insert(origin.clone(), id.clone());
                    path_tokens.insert(stored.clone(), stored_path.clone());
                    path_tokens.insert(
                        format!("{}/", parent_directory(&stored)),
                        format!("{}/", parent_directory(stored_path)),
                    );
                }
                MaterialFate::Present => {
                    // Le document local fait foi pour son emplacement.
                    let local_path = same_content
                        .and_then(|local| column_text(local, "stored_path"))
                        .unwrap_or_default();
                    if !local_path.is_empty() {
                        path_tokens.insert(stored.clone(), local_path.clone());
                        path_tokens.insert(
                            format!("{}/", parent_directory(&stored)),
                            format!("{}/", parent_directory(&local_path)),
                        );
                    }
                }
                MaterialFate::Create => {}
            }
            fates.insert(origin, fate);
        }

        // Éléments déjà présents ailleurs : une ligne locale de même identifiant mais rattachée
        // autrement (autre cours, autre document, autre traitement) n'est jamais modifiée ;
        // l'élément importé devient une copie sous identité dérivée. Les tables sont parcourues
        // parents d'abord, si bien qu'une copie entraîne celle de ses dépendants.
        let seed =
            destination.course.clone().or_else(|| destination.year.clone()).unwrap_or_default();
        let mut forked = 0_usize;
        for table in [
            ExchangeTable::Sessions,
            ExchangeTable::ProcessingJobs,
            ExchangeTable::ProcessingRuns,
            ExchangeTable::Topics,
            ExchangeTable::TopicRelations,
            ExchangeTable::QuizQuestions,
            ExchangeTable::QuestionVersions,
        ] {
            let records = indexed
                .records(table)
                .into_iter()
                .filter(|record| {
                    !skip.contains(&record.id) && !tokens.contains_key(&record.origin_id)
                })
                .collect::<Vec<_>>();
            let ids = records.iter().map(|record| record.origin_id.clone()).collect::<Vec<_>>();
            if ids.is_empty() {
                continue;
            }
            let local_rows = exchange.exchange_rows(table, "id", &ids)?;
            for record in records {
                let Some(local) = local_rows.iter().find(|row| {
                    column_text(row, "id").as_deref() == Some(record.origin_id.as_str())
                }) else {
                    continue;
                };
                let differs = FOREIGN_KEYS
                    .iter()
                    .filter(|(fk_table, _, _)| *fk_table == table)
                    .any(|(_, column, _)| {
                        let expected = match indexed.target(record, column) {
                            Some(target) => tokens
                                .get(&target.origin_id)
                                .cloned()
                                .unwrap_or_else(|| target.origin_id.clone()),
                            None if is_parent_column(table, column) => {
                                destination.course.clone().unwrap_or_default()
                            }
                            // Parent de notion hors du package : la notion locale garde le sien.
                            None => return false,
                        };
                        Some(expected) != column_text(local, column)
                    });
                if differs {
                    if table == ExchangeTable::Sessions {
                        return Err(CoreError::Conflict(
                            "une séance du package existe déjà dans un autre cours de ce vault ; import refusé".to_owned(),
                        )
                        .into());
                    }
                    tokens.insert(record.origin_id.clone(), derived_id(&record.origin_id, &seed));
                    forked += 1;
                }
            }
        }
        if forked > 0 {
            merges.push(format!(
                "{forked} élément(s) déjà rattaché(s) ailleurs dans ce vault : copiés sous une nouvelle identité, l'existant reste intact"
            ));
        }
        // Réécriture : identifiants fusionnés ou réancrés, chemins, puis empreintes des
        // fichiers dont le contenu change (point fixe : une révision cite l'empreinte de sa
        // transcription, un digest celle de la révision…).
        let mut map = tokens.clone();
        map.extend(path_tokens.clone());
        let file_entries = package
            .package
            .records
            .iter()
            .filter(|record| {
                !skip.contains(&record.id)
                    || matches!(fates.get(&record.origin_id), Some(MaterialFate::Reanchor { .. }))
            })
            .flat_map(|record| record.files.iter().map(move |file| (record, file)))
            .filter(|(record, file)| {
                !skipped_files.contains(&(record.id.clone(), file.name.clone().unwrap_or_default()))
            })
            .collect::<Vec<_>>();
        let text_candidates = file_entries
            .iter()
            .filter(|(_, file)| {
                // Un document original n'est jamais modifié : son empreinte fait foi.
                file.role != "original"
                    && file.size <= MAX_REWRITE_BYTES
                    && TEXT_EXTENSIONS
                        .contains(&extension_of(file.name.as_deref().unwrap_or_default()).as_str())
            })
            .map(|(_, file)| file.sha256.clone())
            .collect::<BTreeSet<_>>();
        let binary_shas = file_entries
            .iter()
            .map(|(_, file)| file.sha256.clone())
            .filter(|sha| !text_candidates.contains(sha))
            .collect::<BTreeSet<_>>();
        let read_blob = |sha: &str| -> Result<Vec<u8>, AppError> {
            let path = package.blob_path(sha).ok_or_else(|| refuse("contenu absent"))?;
            fs::read(&path).map_err(|error| {
                CoreError::Persistence(format!("contenu extrait illisible : {error}")).into()
            })
        };
        let mut rewritten: BTreeMap<String, (String, u64)> = BTreeMap::new();
        if !map.is_empty() {
            let mut stable = false;
            for _ in 0..16 {
                let rewriter = Rewriter::new(&map)?;
                let mut added = false;
                for sha in &text_candidates {
                    let bytes = read_blob(sha)?;
                    let output = rewriter.bytes(&bytes);
                    if output != bytes {
                        let new_sha = hex::encode(sha2::Sha256::digest(&output));
                        if !binary_shas.contains(sha) && map.get(sha) != Some(&new_sha) {
                            map.insert(sha.clone(), new_sha);
                            added = true;
                        }
                    }
                }
                if !added {
                    stable = true;
                    break;
                }
            }
            if !stable {
                return Err(refuse(
                    "références entre fichiers trop imbriquées pour être réécrites",
                ));
            }
            let rewriter = Rewriter::new(&map)?;
            for sha in &text_candidates {
                let bytes = read_blob(sha)?;
                let output = rewriter.bytes(&bytes);
                if output != bytes {
                    let new_sha = hex::encode(sha2::Sha256::digest(&output));
                    let target = rewritten_dir.join(&new_sha);
                    if !target.exists() {
                        fs::create_dir_all(rewritten_dir).map_err(|error| {
                            CoreError::Persistence(format!("répertoire de réécriture : {error}"))
                        })?;
                        fs::write(&target, &output).map_err(|error| {
                            CoreError::Persistence(format!(
                                "écriture d'un contenu réécrit : {error}"
                            ))
                        })?;
                    }
                    rewritten.insert(sha.clone(), (new_sha, output.len() as u64));
                }
            }
        }
        let rewriter = Rewriter::new(&map)?;

        // Lignes finales, dans l'ordre d'insertion.
        let mut rows = Vec::new();
        let mut row_records: Vec<&PackageRecord> = Vec::new();
        for table in ExchangeTable::ALL {
            for record in indexed.records(table) {
                if skip.contains(&record.id) {
                    continue;
                }
                let mut row = object(record);
                let parent = match table {
                    ExchangeTable::Courses => Some(("academic_year_id", destination.year.clone())),
                    ExchangeTable::Sessions
                    | ExchangeTable::Materials
                    | ExchangeTable::Topics
                    | ExchangeTable::QuizQuestions => {
                        Some(("course_id", destination.course.clone()))
                    }
                    _ => None,
                };
                if let Some((column, fallback)) = parent
                    && !record.refs.contains_key(column)
                {
                    let fallback = fallback.ok_or_else(|| {
                        CoreError::Conflict(format!(
                            "destination manquante pour `{}` ; précise --into-year ou --into-course",
                            record.entity_type
                        ))
                    })?;
                    row.insert(column.to_owned(), serde_json::Value::from(fallback));
                }
                if table == ExchangeTable::Topics && !record.refs.contains_key("parent_id") {
                    row.insert("parent_id".to_owned(), serde_json::Value::Null);
                }
                if table == ExchangeTable::AcademicYears {
                    row.insert("is_active".to_owned(), serde_json::Value::from(0));
                }
                if table == ExchangeTable::Materials
                    && let Some(MaterialFate::NewIdentity { id, stored_path }) =
                        fates.get(&record.origin_id)
                {
                    row.insert("id".to_owned(), serde_json::Value::from(id.clone()));
                    row.insert(
                        "stored_path".to_owned(),
                        serde_json::Value::from(stored_path.clone()),
                    );
                }
                rewriter.row(&mut row);
                if table == ExchangeTable::SearchDocuments {
                    let id = format!(
                        "{}:{}",
                        column_text(&row, "target_type").unwrap_or_default(),
                        column_text(&row, "target_id").unwrap_or_default()
                    );
                    row.insert("id".to_owned(), serde_json::Value::from(id));
                }
                rows.push((table, row));
                row_records.push(record);
            }
        }
        if scope == ExchangeScope::Document
            && let Some(session) = &destination.session
        {
            let material = tokens
                .get(&indexed.root.origin_id)
                .cloned()
                .unwrap_or_else(|| indexed.root.origin_id.clone());
            let mut link = ExchangeRow::new();
            link.insert("session_id".to_owned(), serde_json::Value::from(session.clone()));
            link.insert("material_id".to_owned(), serde_json::Value::from(material));
            link.insert("role".to_owned(), serde_json::Value::from("source"));
            link.insert(
                "linked_at".to_owned(),
                serde_json::Value::from(manifest.created_at.to_rfc3339()),
            );
            rows.push((ExchangeTable::SessionMaterials, link));
            row_records.push(indexed.root);
        }

        // Entités déjà présentes, et rattachement compatible des entités conservées.
        let mut existing_keys: BTreeMap<ExchangeTable, BTreeMap<String, ExchangeRow>> =
            BTreeMap::new();
        for table in ExchangeTable::ALL {
            let first = table.key_columns()[0];
            let values = rows
                .iter()
                .filter(|(row_table, _)| *row_table == table)
                .filter_map(|(_, row)| column_text(row, first))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>();
            if values.is_empty() {
                continue;
            }
            let local = exchange.exchange_rows(table, first, &values)?;
            existing_keys.insert(
                table,
                local.into_iter().map(|row| (exchange_row_key(table, &row), row)).collect(),
            );
        }
        let mut creates: BTreeMap<String, u64> = BTreeMap::new();
        let mut present: BTreeMap<String, u64> = BTreeMap::new();
        let mut origins = Vec::new();
        for ((table, row), record) in rows.iter().zip(&row_records) {
            let key = exchange_row_key(*table, row);
            if let Some(local) = existing_keys.get(table).and_then(|keys| keys.get(&key)) {
                for column in ["academic_year_id", "course_id"] {
                    if row.contains_key(column) && local.get(column) != row.get(column) {
                        return Err(CoreError::Conflict(format!(
                            "`{}` {} existe déjà dans ce vault avec un autre rattachement ; import refusé",
                            table.entity_type(),
                            column_text(row, "id").unwrap_or_default()
                        ))
                        .into());
                    }
                }
                *present.entry(table.entity_type().to_owned()).or_insert(0) += 1;
            } else {
                *creates.entry(table.entity_type().to_owned()).or_insert(0) += 1;
                if let Some(id) = column_text(row, "id")
                    && table.key_columns() == ["id"]
                {
                    origins.push(EntityOrigin {
                        entity_type: table.entity_type().to_owned(),
                        local_id: id,
                        origin_id: record.origin_id.clone(),
                    });
                }
            }
        }

        // Fichiers : jamais écrasés ; liens physiques vers un original local identique.
        let local_originals = local_by_sha
            .iter()
            .filter(|local| local.get("archived_at").is_none_or(serde_json::Value::is_null))
            .filter_map(|local| {
                Some((column_text(local, "sha256")?, column_text(local, "stored_path")?))
            })
            .collect::<BTreeMap<_, _>>();
        let mut files: Vec<FileAction> = Vec::new();
        let mut by_path: BTreeMap<String, String> = BTreeMap::new();
        for (_, file) in &file_entries {
            let original_path = file.name.clone().unwrap_or_default();
            let path = rewriter.text(&original_path);
            if !well_formed(&path) {
                return Err(refuse("chemin réécrit invalide"));
            }
            let rewritten_content =
                (file.role != "original").then(|| rewritten.get(&file.sha256)).flatten();
            let (sha256, size, source) = match rewritten_content {
                Some((new_sha, size)) => (new_sha.clone(), *size, FileSource::Rewritten),
                None => {
                    let link = (file.role == "original")
                        .then(|| local_originals.get(&file.sha256))
                        .flatten()
                        .filter(|from| **from != path)
                        .map(|from| FileSource::Link { from: from.clone() });
                    (file.sha256.clone(), file.size, link.unwrap_or(FileSource::Package))
                }
            };
            if let Some(previous) = by_path.insert(path.clone(), sha256.clone()) {
                if previous != sha256 {
                    return Err(refuse(
                        "deux contenus différents pour un même chemin après réancrage",
                    ));
                }
                continue;
            }
            let absolute = self.vault.resolve_relative(&path)?;
            let kind = match fs::symlink_metadata(&absolute) {
                Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
                    if Vault::fingerprint_file(&absolute)?.sha256 == sha256 {
                        FileActionKind::Identical
                    } else {
                        FileActionKind::Conflict
                    }
                }
                Ok(_) => FileActionKind::Conflict,
                Err(_) => FileActionKind::Create,
            };
            files.push(FileAction {
                sha256,
                package_sha256: file.sha256.clone(),
                size,
                path,
                kind,
                source,
            });
        }
        let conflicts = files
            .iter()
            .filter(|file| file.kind == FileActionKind::Conflict)
            .map(|file| ImportConflict {
                path: file.path.clone(),
                reason: "un fichier local différent occupe ce chemin".to_owned(),
            })
            .collect::<Vec<_>>();
        let fingerprint = {
            let material = serde_json::json!({
                "rows": rows.iter().map(|(table, row)| (table.entity_type(), row)).collect::<Vec<_>>(),
                "files": files,
                "reactivate": reactivate,
                "target_key": destination.target_key,
                "destination": [destination.year, destination.course, destination.session],
            });
            hex::encode(sha2::Sha256::digest(material.to_string().as_bytes()))
        };
        let creating = |file: &&FileAction| file.kind == FileActionKind::Create;
        let report = ImportPlanReport {
            plan_id: String::new(),
            package_id: manifest.package_id.clone(),
            scope,
            label: manifest.scope.label.clone(),
            destination: destination.description,
            creates,
            present,
            merges,
            files_new: files.iter().filter(creating).count(),
            files_new_bytes: files
                .iter()
                .filter(creating)
                .filter(|file| !matches!(file.source, FileSource::Link { .. }))
                .map(|file| file.size)
                .sum(),
            files_linked: files
                .iter()
                .filter(creating)
                .filter(|file| matches!(file.source, FileSource::Link { .. }))
                .count(),
            files_rewritten: files
                .iter()
                .filter(|file| file.source == FileSource::Rewritten)
                .count(),
            files_identical: files
                .iter()
                .filter(|file| file.kind == FileActionKind::Identical)
                .count(),
            conflicts,
            reanchored_documents: reanchored,
            warnings: indexed.warnings.clone(),
            previous_imports: self.previous_imports(&manifest.package_id)?,
            encrypted: false,
            check_code: String::new(),
            state: "planned".to_owned(),
        };
        Ok(ComputedPlan {
            report,
            rows,
            origins,
            files,
            reactivate,
            target_key: destination.target_key,
            root_origin_id: origin_of(&manifest.scope.root).to_owned(),
            fingerprint,
        })
    }

    /// Vérifie et extrait le package, puis calcule et enregistre le plan d'import.
    pub fn plan_import(
        &self,
        path: &Path,
        target: &ImportTargetInput,
        options: &ImportPackageOptions,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ImportPlanReport, AppError> {
        let _activity = nemo_shutdown::activity("préparation de l'import");
        let shutdown = nemo_shutdown::token();
        let path = fs::canonicalize(path).map_err(|_| CoreError::NotFound {
            entity: "package",
            reference: path.display().to_string(),
        })?;
        let (archive_sha256, _) = nemo_package::sha256_file(&path)
            .map_err(|error| package_error(nemo_package::PackageError::Io(error)))?;
        let check_code = nemo_package::check_code(&archive_sha256);
        if let Some(expected) = &options.expect_code
            && !nemo_package::check_code_matches(expected, &check_code)
        {
            return Err(CoreError::Conflict(format!(
                "code de contrôle différent : attendu {expected}, package {check_code}. Ce fichier n'est pas celui qui a été annoncé ; ne l'importe pas"
            ))
            .into());
        }
        let reader = nemo_package::PackageReader::open(&path)
            .map_err(package_error)?
            .with_passphrase(options.passphrase.clone());
        let encrypted = reader.is_encrypted().map_err(package_error)?;
        let manifest = reader.manifest().map_err(package_error)?;
        self.vault.ensure_available_space(manifest.uncompressed_bytes().saturating_mul(2))?;
        let _lock = self.acquire_import_lock()?;
        self.recover_interrupted_imports(progress)?;
        let plan_id = uuid::Uuid::now_v7().to_string();
        let staging_relative = imports_relative(&plan_id).join("staging");
        let staging = self.vault.ensure_directory(&staging_relative)?;
        let plan_directory = self.vault.resolve_relative(imports_relative(&plan_id))?;
        let rewritten_dir = plan_directory.join("rewritten");
        let result = (|| {
            progress(ExecutionProgress::step_started("Vérification et extraction du package"));
            let mut relay = |event| relay_package_progress(progress, &shutdown, event);
            let extracted = reader.extract(&staging, &mut relay).map_err(package_error)?;
            if extracted.package.sha256 != archive_sha256 {
                return Err(CoreError::Conflict(
                    "le package a changé pendant sa lecture ; relance l'import".to_owned(),
                )
                .into());
            }
            progress(ExecutionProgress::step_started("Calcul du plan d'import"));
            let computed = self.compute_plan(&extracted, target, &rewritten_dir)?;
            let mut report = computed.report;
            report.plan_id = plan_id.clone();
            report.encrypted = encrypted;
            report.check_code = check_code.clone();
            let stored = StoredPlan {
                plan_id: plan_id.clone(),
                package_path: path.clone(),
                archive_sha256: extracted.package.sha256.clone(),
                compressed_bytes: extracted.package.compressed_bytes,
                created_at: Utc::now().to_rfc3339(),
                target: target.clone(),
                fingerprint: computed.fingerprint,
                report: report.clone(),
                import_id: None,
            };
            self.save_plan(&stored)?;
            Ok::<_, AppError>(report)
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(&plan_directory);
        }
        result
    }
}
