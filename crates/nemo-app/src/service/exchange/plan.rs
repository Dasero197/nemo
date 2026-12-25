//! Plan d'import : validation stricte du package, destination, identités, réancrage des
//! dérivations, lignes finales et actions sur les fichiers.
//!
//! Le plan ne modifie que son propre répertoire de travail (`.nemo/imports/<plan>/`). Il est
//! recalculé à l'application et comparé par empreinte : si le vault a changé entre-temps,
//! l'application est refusée.
use aho_corasick::{AhoCorasick, MatchKind};
use nemo_core::{EntityOrigin, exchange_row_key};
use nemo_domain::{AcademicYear, TopicId, YearId};
use nemo_fs::ReadablePath;
use nemo_package::{ExtractedPackage, PackageRecord, RecordFile};

use super::export::{FOREIGN_KEYS, origin_id};
use super::portable::{TEXT_EXTENSIONS, extension_of, parent_directory, well_formed};
use super::*;

mod destination;
mod files;
mod materials;
mod rewrite;
mod validate;

pub(super) use files::{FileAction, FileActionKind, FileSource};
use materials::MaterialFate;
use rewrite::{MAX_REWRITE_BYTES, Rewriter, rewrite_contents};
pub(super) use validate::check_material_original;
use validate::{IMPORT_ZONES, index_package, is_parent_column};

/// Plan complet, recalculable à l'identique tant que le vault ne change pas.
pub(super) struct ComputedPlan {
    pub(super) report: ImportPlanReport,
    pub(super) rows: Vec<(ExchangeTable, ExchangeRow)>,
    pub(super) origins: Vec<EntityOrigin>,
    pub(super) files: Vec<FileAction>,
    pub(super) reactivate: Vec<String>,
    /// Documents retirés localement dont un package apporte à nouveau l'original complet.
    pub(super) restore_material_originals: Vec<String>,
    pub(super) target_key: String,
    pub(super) root_origin_id: String,
    pub(super) fingerprint: String,
}

fn object(record: &PackageRecord) -> ExchangeRow {
    record.data.as_object().cloned().unwrap_or_default()
}

/// Deux lignes portent le même nom pour l'utilisateur (règle commune des noms : casse,
/// accents, ligatures et caractères invisibles ignorés), même quand leurs slugs diffèrent.
fn same_name(left: &ExchangeRow, right: &ExchangeRow) -> bool {
    match (column_text(left, "name"), column_text(right, "name")) {
        (Some(left), Some(right)) => nemo_search::same_term(&left, &right),
        _ => false,
    }
}

/// Un manifeste peut différer uniquement parce que le retrait a modifié les deux
/// marqueurs de confidentialité. L'import restaure ensuite ces marqueurs avec la ligne
/// du document; toutes les autres différences restent des conflits ordinaires.
fn metadata_matches_except_privacy(local: &Path, incoming: &Path) -> bool {
    fn read(path: &Path) -> Option<serde_json::Value> {
        let metadata = fs::symlink_metadata(path).ok()?;
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || metadata.len() > 4 * 1024 * 1024
        {
            return None;
        }
        serde_json::from_slice(&fs::read(path).ok()?).ok()
    }
    let (Some(mut local), Some(mut incoming)) = (read(local), read(incoming)) else {
        return false;
    };
    for value in [&mut local, &mut incoming] {
        if let Some(object) = value.as_object_mut() {
            object.remove("sensitive");
            object.remove("original_removed");
        }
    }
    local == incoming
}

fn origin_of(record_id: &str) -> &str {
    record_id.split_once('/').map_or(record_id, |(_, origin)| origin)
}

pub(super) fn refuse(message: impl Into<String>) -> AppError {
    CoreError::Conflict(format!("package refusé : {}", message.into())).into()
}

/// Clés d'unicité (en plus de l'identifiant) que la base impose aux lignes d'une table.
const fn unique_columns(table: ExchangeTable) -> Option<(&'static [&'static str], &'static str)> {
    match table {
        ExchangeTable::Courses => {
            Some((&["academic_year_id", "slug"], "deux cours de la même année ont le même dossier"))
        }
        ExchangeTable::Topics => {
            Some((&["course_id", "slug"], "deux notions du même cours ont le même nom simplifié"))
        }
        ExchangeTable::Materials => {
            Some((&["course_id", "sha256"], "deux documents du même cours ont la même empreinte"))
        }
        ExchangeTable::QuestionVersions => Some((
            &["question_id", "version_no"],
            "deux versions d'une même question ont le même numéro",
        )),
        ExchangeTable::QuizOptions => Some((
            &["question_version_id", "option_key"],
            "deux options d'une même version ont la même lettre",
        )),
        _ => None,
    }
}

/// Texte lisible désignant une ligne dans un message : le dossier, le nom simplifié, l'empreinte
/// ou la lettre plutôt qu'un identifiant interne.
fn describe_row(table: ExchangeTable, row: &ExchangeRow) -> String {
    let text = |column: &str| match row.get(column) {
        Some(serde_json::Value::String(value)) => value.clone(),
        Some(serde_json::Value::Null) | None => "-".to_owned(),
        Some(other) => other.to_string(),
    };
    match table {
        ExchangeTable::Courses => format!("dossier « {} »", text("slug")),
        ExchangeTable::Topics => format!("notion « {} »", text("slug")),
        ExchangeTable::Materials => {
            let sha = text("sha256");
            format!("document d'empreinte {}", sha.get(..12).unwrap_or(&sha))
        }
        ExchangeTable::QuestionVersions => format!("version n° {}", text("version_no")),
        ExchangeTable::QuizOptions => format!("option « {} »", text("option_key")),
        _ => exchange_row_key(table, row),
    }
}

/// Refuse dès le plan un package dont les lignes à créer enfreignent entre elles une
/// contrainte d'unicité : sans ce contrôle, l'erreur n'apparaîtrait qu'à l'application.
fn refuse_duplicate_unique_keys(
    rows: &[(ExchangeTable, ExchangeRow)],
    existing: &BTreeMap<ExchangeTable, BTreeMap<String, ExchangeRow>>,
) -> Result<(), AppError> {
    let mut seen: BTreeMap<(ExchangeTable, String), (String, String)> = BTreeMap::new();
    for (table, row) in rows {
        let Some((columns, problem)) = unique_columns(*table) else { continue };
        let id = exchange_row_key(*table, row);
        if existing.get(table).is_some_and(|keys| keys.contains_key(&id)) {
            continue;
        }
        let key = columns
            .iter()
            .map(|column| match row.get(*column) {
                Some(serde_json::Value::String(value)) => value.clone(),
                Some(serde_json::Value::Null) | None => "-".to_owned(),
                Some(other) => other.to_string(),
            })
            .collect::<Vec<_>>()
            .join("\u{1f}");
        let label = describe_row(*table, row);
        if let Some((other_id, other_label)) =
            seen.insert((*table, key), (id.clone(), label.clone()))
            && other_id != id
        {
            return Err(refuse(format!(
                "{problem} ({other_label} et {label}) ; demande un package corrigé à la personne qui l'a exporté"
            )));
        }
    }
    Ok(())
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

impl NemoApp {
    /// Calcule le plan d'un package extrait vers une destination. N'écrit que les contenus
    /// réécrits, dans `rewritten_dir`.
    pub(super) fn compute_plan(
        &self,
        package: &ExtractedPackage,
        target: &ImportTargetInput,
        rewritten_dir: &Path,
    ) -> Result<ComputedPlan, AppError> {
        // `--only` : le plan porte sur la partie choisie, comme si elle avait été exportée
        // seule. Recalculé à l'identique à l'application.
        let narrowed;
        let mut selection = Vec::new();
        let package = if target.only.is_empty() {
            package
        } else {
            let reduced = super::select::narrow(
                &package.package.manifest,
                &package.package.records,
                &target.only,
            )?;
            selection = reduced.selection;
            narrowed = ExtractedPackage {
                root: package.root.clone(),
                package: nemo_package::VerifiedPackage {
                    manifest: reduced.manifest,
                    records: reduced.records,
                    sha256: package.package.sha256.clone(),
                    compressed_bytes: package.package.compressed_bytes,
                },
            };
            &narrowed
        };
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
                    (column_text(course, "slug") == column_text(&row, "slug")
                        || same_name(course, &row))
                        && column_text(course, "id") != Some(record.origin_id.clone())
                }) {
                    tokens.insert(
                        record.origin_id.clone(),
                        column_text(local, "id").unwrap_or_default(),
                    );
                    skip.insert(record.id.clone());
                    merges.push(format!(
                        "cours « {} » fusionné avec le cours local du même nom",
                        column_label(&row, "name").unwrap_or_default()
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
                    && (column_text(topic, "slug") == column_text(&row, "slug")
                        || same_name(topic, &row))
                    && column_text(topic, "id") != Some(record.origin_id.clone())
            }) {
                tokens
                    .insert(record.origin_id.clone(), column_text(local, "id").unwrap_or_default());
                skip.insert(record.id.clone());
                merges.push(format!(
                    "notion « {} » rapprochée de la notion locale du même nom",
                    column_label(&row, "name").unwrap_or_default()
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
                let (year_directory, slug, short) =
                    self.course_path_parts(&indexed, &course, &destination)?;
                let directory = format!(
                    "academic-years/{}/courses/{short}_{}/",
                    year_directory,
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
        let mut restore_material_originals = Vec::new();
        let mut restore_metadata_paths = BTreeSet::new();
        let mut skipped_files: BTreeSet<(String, String)> = BTreeSet::new();
        let mut reanchored = 0_usize;
        for record in &material_records {
            let row = object(record);
            let origin = record.origin_id.clone();
            let course = final_course(record, &tokens).unwrap_or_default();
            let sha = column_text(&row, "sha256").unwrap_or_default();
            let stored = column_text(&row, "stored_path").unwrap_or_default();
            let name = column_label(&row, "original_name").unwrap_or_default();
            let same_content = local_by_sha.iter().find(|local| {
                column_text(local, "course_id").as_deref() == Some(course.as_str())
                    && column_text(local, "sha256").as_deref() == Some(sha.as_str())
            });
            let same_id = local_by_id
                .iter()
                .find(|local| column_text(local, "id").as_deref() == Some(origin.as_str()));
            let fate = if let Some(local) = same_content {
                let local_id = column_text(local, "id").unwrap_or_default();
                let local_removed = local.get("original_removed").is_some_and(|value| {
                    value
                        .as_bool()
                        .unwrap_or_else(|| value.as_i64().is_some_and(|number| number != 0))
                });
                let incoming_removed = row.get("original_removed").is_some_and(|value| {
                    value
                        .as_bool()
                        .unwrap_or_else(|| value.as_i64().is_some_and(|number| number != 0))
                });
                let package_has_original = record.files.iter().any(|file| file.role == "original");
                if local_removed && !incoming_removed && package_has_original {
                    restore_material_originals.push(local_id.clone());
                    if let Some(stored) = column_text(local, "stored_path")
                        && let Some(parent) = Path::new(&stored).parent()
                    {
                        restore_metadata_paths.insert(
                            parent.join("metadata.json").to_string_lossy().replace('\\', "/"),
                        );
                    }
                }
                if local.get("archived_at").is_some_and(|value| !value.is_null()) {
                    reactivate.push(local_id.clone());
                    merges.push(format!("document « {name} » retiré localement : il est restauré"));
                }
                if local_id == origin {
                    MaterialFate::Present
                } else {
                    reanchored = reanchored.saturating_add(1);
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
                let (year_directory, course_slug, course_short) =
                    self.course_path_parts(&indexed, &course, &destination)?;
                let stored_path = super::super::resource_helpers::material_storage_path(
                    &year_directory,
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
                        let holder = self.course_label_of(column_text(local, "course_id"))?;
                        return Err(CoreError::Conflict(format!(
                            "une séance du package existe déjà dans {holder} ; importe le package sans --into-course ni --into-year pour la compléter à sa place, ou exclus cette séance avec --only"
                        ))
                        .into());
                    }
                    tokens.insert(record.origin_id.clone(), derived_id(&record.origin_id, &seed));
                    forked = forked.saturating_add(1);
                }
            }
        }
        if forked > 0 {
            merges.push(format!(
                "{forked} élément(s) déjà rattaché(s) ailleurs dans ce vault : copiés sous une nouvelle identité, l'existant reste intact"
            ));
        }
        // Parent hors du package (import vers --into-course ou --into-year) : les
        // fichiers texte qui citent le cours ou l'année d'origine (metadata.json)
        // citent désormais la destination.
        for table in ExchangeTable::ALL {
            let (column, destination_id) = match table {
                ExchangeTable::Courses => ("academic_year_id", destination.year.as_ref()),
                ExchangeTable::Sessions
                | ExchangeTable::Materials
                | ExchangeTable::Topics
                | ExchangeTable::QuizQuestions => ("course_id", destination.course.as_ref()),
                _ => continue,
            };
            let Some(destination_id) = destination_id else { continue };
            for record in indexed.records(table) {
                if record.refs.contains_key(column) {
                    continue;
                }
                if let Some(origin_parent) = column_text(&object(record), column)
                    && origin_parent != *destination_id
                    && uuid::Uuid::parse_str(&origin_parent).is_ok()
                {
                    tokens.entry(origin_parent).or_insert_with(|| destination_id.clone());
                }
            }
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
            .filter(|record| ExchangeTable::from_entity_type(&record.entity_type).is_some())
            .filter(|record| {
                !skip.contains(&record.id)
                    || matches!(fates.get(&record.origin_id), Some(MaterialFate::Reanchor { .. }))
            })
            .flat_map(|record| record.files.iter().map(move |file| (record, file)))
            .filter(|(_, file)| !file.withheld)
            .filter(|(record, file)| {
                !skipped_files.contains(&(record.id.clone(), file.name.clone().unwrap_or_default()))
            })
            .collect::<Vec<_>>();
        let rewritable = |file: &RecordFile| {
            // Un document original n'est jamais modifié : son empreinte fait foi.
            file.role != "original"
                && file.size <= MAX_REWRITE_BYTES
                && TEXT_EXTENSIONS
                    .contains(&extension_of(file.name.as_deref().unwrap_or_default()).as_str())
        };
        // Une empreinte portée aussi par un fichier non réécrit (un original au même
        // contenu qu'une dérivation texte) reste telle quelle : la réécrire ferait
        // annoncer à ce fichier une empreinte qu'il n'a pas.
        let fixed_shas = file_entries
            .iter()
            .filter(|(_, file)| !rewritable(file))
            .map(|(_, file)| file.sha256.clone())
            .collect::<BTreeSet<_>>();
        let text_candidates = file_entries
            .iter()
            .filter(|(_, file)| rewritable(file) && !fixed_shas.contains(&file.sha256))
            .map(|(_, file)| file.sha256.clone())
            .collect::<BTreeSet<_>>();
        let rewritten = rewrite_contents(package, &text_candidates, &mut map, rewritten_dir)?;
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
                {
                    let counter = present.entry(table.entity_type().to_owned()).or_insert(0);
                    *counter = counter.saturating_add(1);
                }
            } else {
                {
                    let counter = creates.entry(table.entity_type().to_owned()).or_insert(0);
                    *counter = counter.saturating_add(1);
                }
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

        refuse_duplicate_unique_keys(&rows, &existing_keys)?;

        // Cycle de vie des cours locaux touchés : un cours terminé n'accepte aucune
        // nouvelle source (ni réactivation), un cours archivé aucune écriture.
        self.ensure_import_respects_course_lifecycle(&rows, &existing_keys)?;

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
            // Défense en profondeur : après réécriture, un fichier reste dans une
            // zone que l'import a le droit d'écrire.
            if !well_formed(&path) || !IMPORT_ZONES.iter().any(|zone| path.starts_with(zone)) {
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
                    let same_bytes = Vault::fingerprint_file(&absolute)?.sha256 == sha256;
                    let privacy_metadata_only = restore_metadata_paths.contains(&path)
                        && package
                            .blob_path(&file.sha256)
                            .is_some_and(|blob| metadata_matches_except_privacy(&absolute, &blob));
                    if same_bytes || privacy_metadata_only {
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
            label: manifest.scope.label.as_deref().map(super::display_line),
            selection,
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
                .fold(0, u64::saturating_add),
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
            restore_material_originals,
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
        let path = fs::canonicalize(path)
            .map_err(|_| CoreError::NotFound { entity: "package", reference: path.readable() })?;
        let (archive_sha256, _) = nemo_package::sha256_file(&path)
            .map_err(|error| package_error(nemo_package::PackageError::Io(error)))?;
        let check_code = nemo_package::check_code(&archive_sha256);
        if let Some(expected) = &options.expect_code
            && !nemo_package::check_code_matches(expected, &check_code)
        {
            return Err(super::check_code_mismatch(expected, &check_code));
        }
        let reader = nemo_package::PackageReader::open(&path)
            .map_err(package_error)?
            .with_passphrase(options.passphrase.clone());
        let encrypted = reader.is_encrypted().map_err(package_error)?;
        // Avec `--only`, la sélection est contrôlée avant toute extraction, sur les seuls
        // enregistrements (début de l'archive), et seuls ses contenus seront écrits.
        // La destination l'est aussi : une faute de frappe ne coûte pas la
        // vérification complète d'un gros package.
        let (scope_kind, needed_bytes) = if target.only.is_empty() {
            let manifest = reader.manifest().map_err(package_error)?;
            (manifest.scope.kind.clone(), manifest.uncompressed_bytes())
        } else {
            let (manifest, records) = reader.records().map_err(package_error)?;
            let narrowed = super::select::narrow(&manifest, &records, &target.only)?;
            (narrowed.manifest.scope.kind.clone(), narrowed.manifest.uncompressed_bytes())
        };
        if let Some(scope) = ExchangeScope::from_entity_type(&scope_kind) {
            self.precheck_destination(scope, target)?;
        }
        self.vault.ensure_available_space(needed_bytes.saturating_mul(2))?;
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
            let extracted = if target.only.is_empty() {
                reader.extract(&staging, &mut relay)
            } else {
                let mut select = |manifest: &nemo_package::PackageManifest,
                                  records: &[PackageRecord]| {
                    let narrowed = super::select::narrow(manifest, records, &target.only)
                        .map_err(|error| nemo_package::PackageError::Invalid(error.to_string()))?;
                    Ok(narrowed.manifest.blobs.into_iter().map(|blob| blob.sha256).collect())
                };
                reader.extract_selected(&staging, &mut select, &mut relay)
            }
            .map_err(package_error)?;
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

impl NemoApp {
    /// Refuse un import qui écrirait dans un cours local figé :
    /// - archivé : aucune ligne nouvelle (séance, document, notion, question,
    ///   traitement…) ni réactivation de document ;
    /// - terminé : ni nouvelle source (document, réactivation, association à une
    ///   séance) ni nouvelle séance ; le reste (notions, questions…) est permis,
    ///   comme les traitements.
    ///
    /// L'import n'insère que des lignes absentes : une ligne déjà présente n'est
    /// jamais modifiée. Les cours créés par l'import ne sont pas concernés.
    fn ensure_import_respects_course_lifecycle(
        &self,
        rows: &[(ExchangeTable, ExchangeRow)],
        existing_keys: &BTreeMap<ExchangeTable, BTreeMap<String, ExchangeRow>>,
    ) -> Result<(), AppError> {
        let owners = ImportedOwners::index(rows);
        let mut writes = BTreeSet::new();
        let mut source_writes = BTreeSet::new();
        let mut session_writes = BTreeSet::new();
        for (table, row) in rows {
            let local =
                existing_keys.get(table).and_then(|keys| keys.get(&exchange_row_key(*table, row)));
            let reactivated = *table == ExchangeTable::Materials
                && local.is_some_and(|local| {
                    local.get("archived_at").is_some_and(|value| !value.is_null())
                });
            if local.is_some() && !reactivated {
                continue;
            }
            let Some(course) = self.imported_row_course(*table, row, &owners)? else { continue };
            match table {
                ExchangeTable::Materials | ExchangeTable::SessionMaterials => {
                    source_writes.insert(course.clone());
                }
                ExchangeTable::Sessions => {
                    session_writes.insert(course.clone());
                }
                _ => {}
            }
            writes.insert(course);
        }
        for id in &writes {
            let Some(course) = CourseId::from_str(id)
                .ok()
                .map(|id| self.repository.get_course(id))
                .transpose()?
                .flatten()
            else {
                continue;
            };
            ensure_course_accepts_operations(&course)?;
            if source_writes.contains(id) {
                ensure_course_accepts_sources(&course)?;
            }
            if session_writes.contains(id) {
                ensure_course_accepts_sessions(&course)?;
            }
        }
        Ok(())
    }

    /// Cours auquel appartient une ligne importée : d'après le package d'abord,
    /// puis d'après le vault local pour les entités déjà présentes.
    fn imported_row_course(
        &self,
        table: ExchangeTable,
        row: &ExchangeRow,
        owners: &ImportedOwners,
    ) -> Result<Option<String>, AppError> {
        if let Some(course) = column_text(row, "course_id") {
            return Ok(Some(course));
        }
        let owner = match table {
            ExchangeTable::AcademicYears | ExchangeTable::Courses => return Ok(None),
            ExchangeTable::SessionMaterials | ExchangeTable::SessionTopics => {
                column_text(row, "session_id").map(|id| ("session".to_owned(), id))
            }
            ExchangeTable::MaterialTopics => {
                column_text(row, "material_id").map(|id| ("material".to_owned(), id))
            }
            ExchangeTable::TopicRelations => {
                column_text(row, "source_topic_id").map(|id| ("topic".to_owned(), id))
            }
            ExchangeTable::QuestionVersions
            | ExchangeTable::QuestionTopics
            | ExchangeTable::QuestionEvidence => {
                column_text(row, "question_id").map(|id| ("question".to_owned(), id))
            }
            ExchangeTable::QuizOptions => column_text(row, "question_version_id")
                .map(|id| ("question_version".to_owned(), id)),
            ExchangeTable::ProcessingJobs | ExchangeTable::SearchDocuments => {
                column_text(row, "target_type").zip(column_text(row, "target_id"))
            }
            ExchangeTable::ProcessingRuns => {
                column_text(row, "job_id").map(|id| ("job".to_owned(), id))
            }
            ExchangeTable::Sessions
            | ExchangeTable::Materials
            | ExchangeTable::Topics
            | ExchangeTable::QuizQuestions => None,
        };
        let Some((kind, id)) = owner else { return Ok(None) };
        self.owner_course(&kind, &id, owners, 0)
    }

    fn owner_course(
        &self,
        kind: &str,
        id: &str,
        owners: &ImportedOwners,
        depth: u8,
    ) -> Result<Option<String>, AppError> {
        if depth > 4 {
            return Ok(None);
        }
        if let Some(course) = owners.courses.get(&(kind.to_owned(), id.to_owned())) {
            return Ok(Some(course.clone()));
        }
        if let Some((parent_kind, parent_id)) =
            owners.parents.get(&(kind.to_owned(), id.to_owned()))
        {
            return self.owner_course(parent_kind, parent_id, owners, depth + 1);
        }
        let local = match kind {
            "course" => Some(id.to_owned()),
            "session" => SessionId::from_str(id)
                .ok()
                .map(|id| self.repository.get_session(id))
                .transpose()?
                .flatten()
                .map(|session| session.course_id.to_string()),
            "material" => MaterialId::from_str(id)
                .ok()
                .map(|id| self.repository.get_material(id))
                .transpose()?
                .flatten()
                .map(|material| material.course_id.to_string()),
            "topic" => TopicId::from_str(id)
                .ok()
                .map(|id| self.repository.get_topic(id))
                .transpose()?
                .flatten()
                .map(|topic| topic.course_id.to_string()),
            "question" => QuestionId::from_str(id)
                .ok()
                .map(|id| self.repository.get_question(id))
                .transpose()?
                .flatten()
                .map(|question| question.course_id.to_string()),
            "question_version" => {
                let question = QuestionVersionId::from_str(id)
                    .ok()
                    .map(|id| self.repository.get_question_version(id))
                    .transpose()?
                    .flatten()
                    .map(|version| version.question_id.to_string());
                return match question {
                    Some(question) => self.owner_course("question", &question, owners, depth + 1),
                    None => Ok(None),
                };
            }
            "job" => {
                let target = JobId::from_str(id)
                    .ok()
                    .map(|id| self.repository.get_processing_job(id))
                    .transpose()?
                    .flatten()
                    .map(|job| (job.target.target_type().to_owned(), job.target.target_id()));
                return match target {
                    Some((kind, id)) => self.owner_course(&kind, &id, owners, depth + 1),
                    None => Ok(None),
                };
            }
            _ => None,
        };
        Ok(local)
    }
}

/// Rattachements connus d'après les lignes du package lui-même.
#[derive(Default)]
struct ImportedOwners {
    /// (genre, id) → cours.
    courses: BTreeMap<(String, String), String>,
    /// (genre, id) → entité parente (genre, id), pour les lignes sans cours direct.
    parents: BTreeMap<(String, String), (String, String)>,
}

impl ImportedOwners {
    fn index(rows: &[(ExchangeTable, ExchangeRow)]) -> Self {
        let mut owners = Self::default();
        for (table, row) in rows {
            let Some(id) = column_text(row, "id") else { continue };
            let kind = match table {
                ExchangeTable::Sessions => "session",
                ExchangeTable::Materials => "material",
                ExchangeTable::Topics => "topic",
                ExchangeTable::QuizQuestions => "question",
                ExchangeTable::QuestionVersions => {
                    if let Some(question) = column_text(row, "question_id") {
                        owners.parents.insert(
                            ("question_version".to_owned(), id),
                            ("question".to_owned(), question),
                        );
                    }
                    continue;
                }
                ExchangeTable::ProcessingJobs => {
                    if let Some(target) =
                        column_text(row, "target_type").zip(column_text(row, "target_id"))
                    {
                        owners.parents.insert(("job".to_owned(), id), target);
                    }
                    continue;
                }
                _ => continue,
            };
            if let Some(course) = column_text(row, "course_id") {
                owners.courses.insert((kind.to_owned(), id), course);
            }
        }
        owners
    }
}

#[cfg(test)]
mod duplicate_key_tests {
    use super::*;

    type Case<'a> = (ExchangeTable, &'a [(&'a str, &'a str)], &'a str);

    fn row(fields: &[(&str, &str)]) -> ExchangeRow {
        fields.iter().map(|(k, v)| ((*k).to_owned(), serde_json::json!(v))).collect()
    }

    #[test]
    fn every_unique_table_refuses_duplicates_naming_the_entity() {
        let cases: [Case; 5] = [
            (ExchangeTable::Courses, &[("academic_year_id", "y"), ("slug", "algebre")], "algebre"),
            (ExchangeTable::Topics, &[("course_id", "c"), ("slug", "limites")], "limites"),
            (
                ExchangeTable::Materials,
                &[("course_id", "c"), ("sha256", "abcdef0123456789")],
                "abcdef012345",
            ),
            (ExchangeTable::QuestionVersions, &[("question_id", "q"), ("version_no", "2")], "n° 2"),
            (
                ExchangeTable::QuizOptions,
                &[("question_version_id", "v"), ("option_key", "B")],
                "« B »",
            ),
        ];
        for (table, fields, expected) in cases {
            let mut rows = Vec::new();
            for index in 0..2 {
                let mut value = row(fields);
                for column in table.key_columns() {
                    if !fields.iter().any(|(name, _)| name == column) {
                        value
                            .insert((*column).to_owned(), serde_json::json!(format!("id-{index}")));
                    }
                }
                value.insert("id".to_owned(), serde_json::json!(format!("id-{index}")));
                rows.push((table, value));
            }
            let message = refuse_duplicate_unique_keys(&rows, &BTreeMap::new())
                .err()
                .map(|error| error.to_string())
                .unwrap_or_default();
            assert!(message.contains(expected), "{table:?}: {message}");
            assert!(!message.contains("id-"), "{table:?}: {message}");
        }
    }
}
