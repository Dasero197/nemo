//! Partie d'un package : aperçu de son contenu (années, cours, séances, documents) et
//! réduction aux éléments choisis avec `--only`, avant le calcul du plan d'import.
//!
//! La réduction applique aux enregistrements du package la règle qui délimite un export
//! ([`select_rows`]) : importer une séance d'un package de cours donne exactement ce
//! qu'aurait contenu l'export de cette séance. Plusieurs éléments d'un même cours gardent
//! ce cours pour racine ; des éléments de cours différents gardent l'année.
use nemo_package::{PackageManifest, PackageRecord};

use super::export::{origin_id, select_rows};
use super::*;

/// Élément d'un package affiché par `nemo import inspect`, avec ses descendants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageOutlineNode {
    pub kind: ExchangeScope,
    /// Référence courte, à passer à `--only`.
    pub reference: String,
    pub id: String,
    pub label: String,
    /// Volume des fichiers de l'élément et de ses descendants, chaque contenu compté une fois.
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<PackageOutlineNode>,
}

/// Tables de rattachement : gardées quand toutes leurs cibles sont gardées.
const LINK_TABLES: &[ExchangeTable] = &[
    ExchangeTable::SessionMaterials,
    ExchangeTable::SessionTopics,
    ExchangeTable::MaterialTopics,
    ExchangeTable::QuestionTopics,
    ExchangeTable::QuestionEvidence,
    ExchangeTable::TopicRelations,
];

fn data(record: &PackageRecord) -> ExchangeRow {
    record.data.as_object().cloned().unwrap_or_default()
}

fn reference_of(record: &PackageRecord) -> String {
    nemo_domain::short_ref_from_str(&record.origin_id).unwrap_or_else(|| record.origin_id.clone())
}

/// Libellé lisible d'une année, d'un cours, d'une séance ou d'un document.
fn label_of(scope: ExchangeScope, record: &PackageRecord) -> String {
    let row = data(record);
    let text = |column: &str| column_text(&row, column).unwrap_or_default();
    let label = match scope {
        ExchangeScope::AcademicYear => text("label"),
        ExchangeScope::Course => text("name"),
        ExchangeScope::Session => {
            let (date, title) = (text("session_date"), text("title"));
            if title.is_empty() { date } else { format!("{date} — {title}") }
        }
        ExchangeScope::Document => text("original_name"),
    };
    let label = super::display_line(&label);
    if label.is_empty() { reference_of(record) } else { label }
}

/// Éléments sélectionnables, par portée.
fn selectable(record: &PackageRecord) -> Option<ExchangeScope> {
    match ExchangeTable::from_entity_type(&record.entity_type)? {
        ExchangeTable::AcademicYears => Some(ExchangeScope::AcademicYear),
        ExchangeTable::Courses => Some(ExchangeScope::Course),
        ExchangeTable::Sessions => Some(ExchangeScope::Session),
        ExchangeTable::Materials => Some(ExchangeScope::Document),
        _ => None,
    }
}

/// Contenus d'un élément, comptés par empreinte.
fn add_files(record: &PackageRecord, files: &mut BTreeMap<String, u64>) {
    for file in &record.files {
        files.insert(file.sha256.clone(), file.size);
    }
}

fn node(
    scope: ExchangeScope,
    record: &PackageRecord,
    children: Vec<PackageOutlineNode>,
    files: &BTreeMap<String, u64>,
) -> PackageOutlineNode {
    PackageOutlineNode {
        kind: scope,
        reference: reference_of(record),
        id: record.origin_id.clone(),
        label: label_of(scope, record),
        bytes: files.values().fold(0_u64, |total, size| total.saturating_add(*size)),
        children,
    }
}

/// Arborescence d'un package : années, cours, séances et documents. Un document lié à
/// une séance apparaît sous elle ; les autres documents d'un cours, sous le cours.
pub(super) fn outline(records: &[PackageRecord]) -> Vec<PackageOutlineNode> {
    let by_id =
        records.iter().map(|record| (record.id.as_str(), record)).collect::<BTreeMap<_, _>>();
    let of = |table: ExchangeTable| {
        records
            .iter()
            .filter(move |record| record.entity_type == table.entity_type())
            .collect::<Vec<_>>()
    };
    let parent = |record: &PackageRecord, column: &str| {
        record.refs.get(column).filter(|target| by_id.contains_key(target.as_str())).cloned()
    };
    let mut links: BTreeMap<String, Vec<&PackageRecord>> = BTreeMap::new();
    let mut linked = BTreeSet::new();
    for link in of(ExchangeTable::SessionMaterials) {
        let session = link.refs.get("session_id");
        let material = link.refs.get("material_id").and_then(|id| by_id.get(id.as_str()));
        if let (Some(session), Some(material)) = (session, material) {
            links.entry(session.clone()).or_default().push(material);
            linked.insert(material.id.clone());
        }
    }
    let document = |material: &PackageRecord, files: &mut BTreeMap<String, u64>| {
        let mut own = BTreeMap::new();
        add_files(material, &mut own);
        files.extend(own.clone());
        node(ExchangeScope::Document, material, Vec::new(), &own)
    };
    let session_node = |session: &PackageRecord, files: &mut BTreeMap<String, u64>| {
        let mut own = BTreeMap::new();
        add_files(session, &mut own);
        let mut materials = links.get(&session.id).cloned().unwrap_or_default();
        materials.sort_by_key(|material| label_of(ExchangeScope::Document, material));
        let children = materials.into_iter().map(|material| document(material, &mut own)).collect();
        files.extend(own.clone());
        node(ExchangeScope::Session, session, children, &own)
    };
    let course_node = |course: &PackageRecord, files: &mut BTreeMap<String, u64>| {
        let mut own = BTreeMap::new();
        let mut sessions = of(ExchangeTable::Sessions)
            .into_iter()
            .filter(|session| parent(session, "course_id").as_deref() == Some(course.id.as_str()))
            .collect::<Vec<_>>();
        sessions.sort_by_key(|session| label_of(ExchangeScope::Session, session));
        let mut children =
            sessions.into_iter().map(|session| session_node(session, &mut own)).collect::<Vec<_>>();
        for material in of(ExchangeTable::Materials) {
            if parent(material, "course_id").as_deref() != Some(course.id.as_str()) {
                continue;
            }
            if linked.contains(&material.id) {
                add_files(material, &mut own);
            } else {
                children.push(document(material, &mut own));
            }
        }
        files.extend(own.clone());
        node(ExchangeScope::Course, course, children, &own)
    };

    let mut roots = Vec::new();
    let mut ignored = BTreeMap::new();
    for year in of(ExchangeTable::AcademicYears) {
        let mut own = BTreeMap::new();
        let children = of(ExchangeTable::Courses)
            .into_iter()
            .filter(|course| {
                parent(course, "academic_year_id").as_deref() == Some(year.id.as_str())
            })
            .map(|course| course_node(course, &mut own))
            .collect();
        roots.push(node(ExchangeScope::AcademicYear, year, children, &own));
    }
    for course in of(ExchangeTable::Courses) {
        if parent(course, "academic_year_id").is_none() {
            roots.push(course_node(course, &mut ignored));
        }
    }
    for session in of(ExchangeTable::Sessions) {
        if parent(session, "course_id").is_none() {
            roots.push(session_node(session, &mut ignored));
        }
    }
    for material in of(ExchangeTable::Materials) {
        if parent(material, "course_id").is_none() && !linked.contains(&material.id) {
            roots.push(document(material, &mut ignored));
        }
    }
    roots
}

/// Élément désigné par `--only`.
struct Item<'a> {
    scope: ExchangeScope,
    record: &'a PackageRecord,
}

/// Résout chaque référence (identifiant complet ou référence courte, insensible à la
/// casse) vers une année, un cours, une séance ou un document du package.
fn resolve_items<'a>(
    records: &'a [PackageRecord],
    only: &[String],
) -> Result<Vec<Item<'a>>, AppError> {
    let mut items: Vec<Item<'a>> = Vec::new();
    for reference in only {
        let wanted = reference.trim();
        if wanted.is_empty() {
            return Err(
                CoreError::Conflict("--only attend une référence non vide".to_owned()).into()
            );
        }
        let matches = records
            .iter()
            .filter_map(|record| selectable(record).map(|scope| Item { scope, record }))
            .filter(|item| {
                item.record.origin_id.eq_ignore_ascii_case(wanted)
                    || reference_of(item.record).eq_ignore_ascii_case(wanted)
            })
            .collect::<Vec<_>>();
        let mut matches = matches.into_iter();
        let item = match (matches.next(), matches.next()) {
            (Some(item), None) => item,
            (None, _) => {
                return Err(CoreError::Conflict(format!(
                    "« {wanted} » ne désigne aucune année, aucun cours, aucune séance ni aucun document de ce package ; `nemo import inspect <package>` en affiche le contenu"
                ))
                .into());
            }
            (Some(_), Some(_)) => {
                return Err(CoreError::Conflict(format!(
                    "« {wanted} » désigne plusieurs éléments du package ; utilise l'identifiant complet"
                ))
                .into());
            }
        };
        if !items.iter().any(|known| known.record.id == item.record.id) {
            items.push(item);
        }
    }
    Ok(items)
}

/// Package réduit aux éléments choisis.
pub(super) struct Narrowed {
    pub(super) manifest: PackageManifest,
    pub(super) records: Vec<PackageRecord>,
    /// Éléments choisis, en clair.
    pub(super) selection: Vec<String>,
}

/// Réduit un package aux éléments désignés par `only` et à leurs dépendances. La portée
/// devient celle de l'élément choisi, ou du cours (de l'année) qui réunit les éléments.
pub(super) fn narrow(
    manifest: &PackageManifest,
    records: &[PackageRecord],
    only: &[String],
) -> Result<Narrowed, AppError> {
    let package_scope = ExchangeScope::from_entity_type(&manifest.scope.kind).ok_or_else(|| {
        CoreError::Conflict(format!("portée de package inconnue : {}", manifest.scope.kind))
    })?;
    let items = resolve_items(records, only)?;
    let selection = items
        .iter()
        .map(|item| format!("{} « {} »", item.scope.label(), label_of(item.scope, item.record)))
        .collect::<Vec<_>>();
    if items.is_empty() || items.iter().any(|item| item.record.id == manifest.scope.root) {
        return Ok(Narrowed { manifest: manifest.clone(), records: records.to_vec(), selection });
    }

    let mut rows_by_table: BTreeMap<ExchangeTable, Vec<ExchangeRow>> = BTreeMap::new();
    for record in records {
        if let Some(table) = ExchangeTable::from_entity_type(&record.entity_type) {
            rows_by_table.entry(table).or_default().push(data(record));
        }
    }
    let source = |table: ExchangeTable, column: &str, values: &[String]| {
        let wanted = values.iter().map(String::as_str).collect::<BTreeSet<_>>();
        Ok(rows_by_table
            .get(&table)
            .into_iter()
            .flatten()
            .filter(|row| {
                column_text(row, column).is_some_and(|value| wanted.contains(value.as_str()))
            })
            .cloned()
            .collect())
    };
    let mut kept = BTreeSet::new();
    for item in &items {
        let closure = select_rows(item.scope, &item.record.origin_id, &source)?;
        for (table, rows) in &closure.rows {
            for row in rows {
                kept.insert(nemo_package::record_id(table.entity_type(), &origin_id(*table, row)));
            }
        }
    }

    // Racine : l'élément seul, sinon le cours qui les réunit, sinon la racine du package.
    let by_id =
        records.iter().map(|record| (record.id.as_str(), record)).collect::<BTreeMap<_, _>>();
    let course_of = |item: &Item<'_>| match item.scope {
        ExchangeScope::Course => Some(item.record.id.clone()),
        _ => item
            .record
            .refs
            .get("course_id")
            .filter(|course| by_id.contains_key(course.as_str()))
            .cloned(),
    };
    let package_root = by_id.get(manifest.scope.root.as_str()).copied().ok_or_else(|| {
        CoreError::Conflict("package refusé : enregistrement racine absent".to_owned())
    })?;
    let (scope, root) = match items.as_slice() {
        [item] => (item.scope, item.record),
        _ => {
            let courses = items.iter().map(course_of).collect::<BTreeSet<_>>();
            let common = match courses.iter().next() {
                Some(Some(course)) if courses.len() == 1 => by_id.get(course.as_str()).copied(),
                _ => None,
            };
            match common {
                Some(course) => (ExchangeScope::Course, course),
                None => (package_scope, package_root),
            }
        }
    };
    kept.insert(root.id.clone());
    if scope == ExchangeScope::AcademicYear {
        kept.extend(items.iter().filter_map(course_of));
    }
    for record in records {
        let is_link = ExchangeTable::from_entity_type(&record.entity_type)
            .is_some_and(|table| LINK_TABLES.contains(&table));
        if is_link
            && !record.refs.is_empty()
            && record.refs.values().all(|target| kept.contains(target))
        {
            kept.insert(record.id.clone());
        }
    }

    // Comme à l'export, une référence n'est gardée que si sa cible l'est.
    let narrowed = records
        .iter()
        .filter(|record| kept.contains(&record.id))
        .map(|record| {
            let mut record = record.clone();
            record.refs.retain(|_, target| kept.contains(target));
            record
        })
        .collect::<Vec<_>>();
    let contents = narrowed
        .iter()
        .flat_map(|record| record.files.iter().map(|file| file.sha256.as_str()))
        .collect::<BTreeSet<_>>();
    let mut counts: BTreeMap<&str, u64> = BTreeMap::new();
    for record in &narrowed {
        let count = counts.entry(record.entity_type.as_str()).or_default();
        *count = count.saturating_add(1);
    }
    let mut reduced = manifest.clone();
    reduced.scope.kind = scope.entity_type().to_owned();
    reduced.scope.root.clone_from(&root.id);
    reduced.scope.label = Some(label_of(scope, root));
    reduced.blobs.retain(|blob| contents.contains(blob.sha256.as_str()));
    reduced.record_sets.retain_mut(|set| {
        set.count = counts.get(set.entity_type.as_str()).copied().unwrap_or(0);
        set.count > 0
    });
    Ok(Narrowed { manifest: reduced, records: narrowed, selection })
}
