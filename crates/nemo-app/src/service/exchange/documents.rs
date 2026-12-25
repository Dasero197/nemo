//! Export des seuls documents sources, hors format Nemo : une archive ZIP ou un
//! dossier, rangés par année, cours et séance, sous leur nom d'origine.
//!
//! Rien d'autre n'est exporté (ni transcription, ni extraction, ni digest) : le
//! résultat sert à récupérer ses fichiers, pas à transférer un cours entre vaults.

use nemo_fs::ReadablePath;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::super::*;
use super::ExchangeScope;

/// Dossier des documents d'un cours liés à aucune séance.
const COURSE_DOCUMENTS_FOLDER: &str = "Documents du cours";

/// Forme de l'export de documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentsExportFormat {
    /// Archive ZIP.
    Zip,
    /// Arborescence de dossiers.
    Folder,
}

/// Demande d'export des documents sources.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportDocumentsInput {
    pub scope: ExchangeScope,
    /// Année, cours, séance ou document à exporter.
    pub reference: String,
    /// Archive `.zip` (ou dossier qui la recevra), ou dossier de destination.
    pub output: PathBuf,
    pub format: DocumentsExportFormat,
    /// Remplace une archive ou des fichiers déjà présents.
    #[serde(default)]
    pub overwrite: bool,
    /// Inclut explicitement les originaux marqués confidentiels.
    #[serde(default)]
    pub include_sensitive: bool,
}

/// Bilan d'un export de documents.
#[derive(Debug, Clone, Serialize)]
pub struct ExportDocumentsReport {
    pub path: String,
    pub format: DocumentsExportFormat,
    pub scope: ExchangeScope,
    pub label: String,
    /// Fichiers écrits ; un document lié à plusieurs séances figure dans chacune.
    pub files: usize,
    /// Documents distincts exportés.
    pub documents: usize,
    /// Originaux confidentiels remplacés par un marqueur explicatif.
    pub withheld_sensitive: usize,
    pub total_bytes: u64,
    /// Chemins relatifs écrits, dans l'ordre.
    pub entries: Vec<String>,
}

/// Fichier à placer dans l'export.
struct PlannedFile {
    relative: String,
    material: Material,
    marker: Option<String>,
}

impl NemoApp {
    /// Exporte les documents sources d'une année, d'un cours, d'une séance ou d'un
    /// document, rangés `Année/Cours/AAAA-MM-JJ - Séance/nom d'origine`.
    pub fn export_documents(
        &self,
        input: &ExportDocumentsInput,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ExportDocumentsReport, AppError> {
        let _privacy = crate::privacy_lock::shared_or_refuse(&self.vault)?;
        let _activity = nemo_shutdown::activity("export des documents");
        progress(ExecutionProgress::activity("Inventaire des documents"));
        let (label, planned) = self.plan_documents_export(input.scope, &input.reference)?;
        if planned.is_empty() {
            return Err(CoreError::Conflict(format!(
                "aucun document à exporter dans « {label} » (les documents archivés ne sont pas exportés)"
            ))
            .into());
        }
        // Les originaux sont vérifiés avant d'écrire quoi que ce soit, une fois par
        // document même s'il figure dans plusieurs séances.
        let withheld_sensitive = planned
            .iter()
            .filter(|file| {
                file.material.original_removed
                    || (file.material.sensitive && !input.include_sensitive)
            })
            .map(|file| file.material.id)
            .collect::<BTreeSet<_>>()
            .len();
        let mut planned = planned.into_iter().flat_map(|file| {
            if file.material.original_removed
                || (file.material.sensitive && !input.include_sensitive)
            {
                let relative = format!("{}.nemo-retire.txt", file.relative);
                let message = if file.material.original_removed {
                    "Original déjà retiré du vault ; aucun fichier source n'est disponible pour cet export.\n".to_owned()
                } else {
                    "Original confidentiel omis de cet export. Pour inclure explicitement les originaux confidentiels, relance `nemo export` avec `--include-sensitive`.\n".to_owned()
                };
                vec![PlannedFile {
                    relative,
                    material: file.material,
                    marker: Some(message),
                }]
            } else {
                vec![PlannedFile { marker: None, ..file }]
            }
        }).collect::<Vec<_>>();
        make_planned_paths_unique(&mut planned);
        let mut verified = BTreeSet::new();
        let mut sources = Vec::with_capacity(planned.len());
        for file in &planned {
            if file.marker.is_some() {
                sources.push(None);
                continue;
            }
            let source = self.original_for(&file.material, OriginalUse::Open)?;
            if verified.insert(file.material.id) {
                verify_export_original(&file.material, &source)?;
            }
            sources.push(Some(source));
        }
        let documents = planned.iter().map(|file| file.material.id).collect::<BTreeSet<_>>().len();
        let total_bytes = planned
            .iter()
            .map(|file| {
                file.marker.as_ref().map_or(file.material.size_bytes, |marker| marker.len() as u64)
            })
            .sum();
        let path = match input.format {
            DocumentsExportFormat::Zip => {
                let archive = zip_destination(&input.output, &label)?;
                write_zip(&archive, &planned, &sources, input.overwrite, progress)?;
                archive
            }
            DocumentsExportFormat::Folder => {
                write_folder(&input.output, &planned, &sources, input.overwrite, progress)?;
                input.output.clone()
            }
        };
        Ok(ExportDocumentsReport {
            path: path.readable(),
            format: input.format,
            scope: input.scope,
            label,
            files: planned.len(),
            documents,
            withheld_sensitive,
            total_bytes,
            entries: planned.into_iter().map(|file| file.relative).collect(),
        })
    }

    fn plan_documents_export(
        &self,
        scope: ExchangeScope,
        reference: &str,
    ) -> Result<(String, Vec<PlannedFile>), AppError> {
        let mut planned = Vec::new();
        let label = match scope {
            ExchangeScope::AcademicYear => {
                let year = self.resolve_year(reference)?;
                let mut courses = self.repository.list_courses(Some(year.id))?;
                courses.sort_by(|left, right| (&left.name, left.id).cmp(&(&right.name, right.id)));
                let mut names = UniqueNames::default();
                for course in courses {
                    let folder = format!(
                        "{}/{}",
                        portable_segment(&year.label),
                        names.claim(&portable_segment(&course.name))
                    );
                    self.plan_course_documents(&course, &folder, None, &mut planned)?;
                }
                year.label
            }
            ExchangeScope::Course => {
                let course = self.resolve_course(reference)?;
                let folder = self.course_folder(&course)?;
                self.plan_course_documents(&course, &folder, None, &mut planned)?;
                course.name
            }
            ExchangeScope::Session => {
                let session = self.resolve_session(reference)?;
                let course = self.course_of(session.course_id)?;
                let folder = self.course_folder(&course)?;
                let only = BTreeSet::from([session.id]);
                self.plan_course_documents(&course, &folder, Some(&only), &mut planned)?;
                session.title
            }
            ExchangeScope::Document => {
                let material = self.resolve_material(reference)?;
                let course = self.course_of(material.course_id)?;
                let folder = self.course_folder(&course)?;
                // Même dossiers que dans l'export du cours, mais le document garde son
                // nom d'origine : seul, il n'a pas d'homonyme à départager.
                let mut course_plan = Vec::new();
                self.plan_course_documents(&course, &folder, None, &mut course_plan)?;
                let name = portable_segment(&material.original_name);
                planned.extend(
                    course_plan.into_iter().filter(|file| file.material.id == material.id).map(
                        |file| PlannedFile {
                            relative: match file.relative.rsplit_once('/') {
                                Some((folder, _)) => format!("{folder}/{name}"),
                                None => name.clone(),
                            },
                            material: file.material,
                            marker: None,
                        },
                    ),
                );
                material.original_name
            }
        };
        Ok((label, planned))
    }

    fn course_folder(&self, course: &Course) -> Result<String, AppError> {
        let year = self.repository.get_year(course.academic_year_id)?.ok_or_else(|| {
            CoreError::NotFound {
                entity: "année académique",
                reference: course.academic_year_id.to_string(),
            }
        })?;
        Ok(format!("{}/{}", portable_segment(&year.label), portable_segment(&course.name)))
    }

    /// Documents d'un cours : un dossier par séance, puis les documents liés à
    /// aucune séance. `only` restreint l'export à certaines séances.
    fn plan_course_documents(
        &self,
        course: &Course,
        course_folder: &str,
        only: Option<&BTreeSet<SessionId>>,
        planned: &mut Vec<PlannedFile>,
    ) -> Result<(), AppError> {
        let mut sessions = self.repository.list_sessions(Some(course.id))?;
        sessions.sort_by(|left, right| {
            (left.session_date, &left.title, left.id).cmp(&(
                right.session_date,
                &right.title,
                right.id,
            ))
        });
        let mut linked = BTreeSet::new();
        let mut session_names = UniqueNames::default();
        session_names.claim(COURSE_DOCUMENTS_FOLDER);
        for session in sessions {
            let materials = self.repository.list_session_materials(session.id)?;
            linked.extend(materials.iter().map(|material| material.id));
            if only.is_some_and(|only| !only.contains(&session.id)) {
                continue;
            }
            let folder = format!(
                "{course_folder}/{}",
                session_names.claim(&portable_segment(&format!(
                    "{} - {}",
                    session.session_date, session.title
                )))
            );
            plan_files(&folder, materials, planned);
        }
        if only.is_none() {
            let unlinked = self
                .repository
                .list_materials(Some(course.id))?
                .into_iter()
                .filter(|material| !linked.contains(&material.id))
                .collect::<Vec<_>>();
            plan_files(&format!("{course_folder}/{COURSE_DOCUMENTS_FOLDER}"), unlinked, planned);
        }
        Ok(())
    }
}

fn plan_files(folder: &str, mut materials: Vec<Material>, planned: &mut Vec<PlannedFile>) {
    materials.sort_by(|left, right| {
        (&left.original_name, left.created_at, left.id).cmp(&(
            &right.original_name,
            right.created_at,
            right.id,
        ))
    });
    let mut names = UniqueNames::default();
    for material in materials {
        let name = names.claim(&portable_segment(&material.original_name));
        planned.push(PlannedFile { relative: format!("{folder}/{name}"), material, marker: None });
    }
}

/// Les marqueurs ajoutent un suffixe après le premier classement des noms. Recalcule donc
/// l'unicité sur les chemins finaux afin qu'un marqueur ne puisse remplacer un document exporté.
fn make_planned_paths_unique(planned: &mut [PlannedFile]) {
    let mut names_by_folder = BTreeMap::<String, UniqueNames>::new();
    for file in planned {
        let (folder, name) = file.relative.rsplit_once('/').unwrap_or(("", &file.relative));
        let unique = names_by_folder.entry(folder.to_owned()).or_default().claim(name);
        file.relative = if folder.is_empty() { unique } else { format!("{folder}/{unique}") };
    }
}

/// Noms déjà pris dans un dossier ; un doublon reçoit ` (2)`, ` (3)`… avant
/// son extension. La comparaison ignore la casse et la forme de normalisation Unicode
/// (systèmes de fichiers macOS/Windows : `é` composé et décomposé sont le même nom).
#[derive(Default)]
struct UniqueNames(BTreeSet<String>);

impl UniqueNames {
    fn claim(&mut self, name: &str) -> String {
        let (stem, extension) = match name.rsplit_once('.') {
            Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
            _ => (name, String::new()),
        };
        let mut candidate = name.to_owned();
        let mut counter = 2_u32;
        while !self.0.insert(super::portable::collision_key(&candidate)) {
            candidate = format!("{stem} ({counter}){extension}");
            counter += 1;
        }
        candidate
    }
}

/// Nom de fichier ou de dossier utilisable partout (Linux, macOS, Windows), en
/// gardant le nom lisible : accents et espaces conservés, séparateurs et
/// caractères interdits remplacés.
pub(super) fn portable_segment(value: &str) -> String {
    let replaced = value
        .chars()
        .map(|character| match character {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            character if character.is_control() || nemo_search::is_invisible_format(character) => {
                '_'
            }
            character => character,
        })
        .collect::<String>();
    let mut segment = portable_trim(&replaced);
    // Un nom très long dépasse les limites usuelles (255 octets) : la fin du nom
    // est coupée, l'extension est gardée.
    if segment.len() > MAX_SEGMENT_BYTES {
        let (stem, extension) = match segment.rsplit_once('.') {
            Some((stem, extension)) if !stem.is_empty() && extension.len() <= 16 => {
                (stem.to_owned(), format!(".{extension}"))
            }
            _ => (segment.clone(), String::new()),
        };
        let mut stem = stem;
        while stem.len() + extension.len() > MAX_SEGMENT_BYTES {
            stem.pop();
        }
        segment = portable_trim(&format!("{}{extension}", stem.trim_end_matches(['.', ' '])));
    }
    let stem = segment.split('.').next().unwrap_or_default().trim_end().to_uppercase();
    if is_reserved_windows_stem(&stem) {
        segment.insert(0, '_');
    }
    segment
}

const MAX_SEGMENT_BYTES: usize = 200;

/// Nom (sans extension, en majuscules) qu'un périphérique Windows réserve : `CON`, `PRN`,
/// `AUX`, `NUL`, `COM` et `LPT` suivis d'un chiffre, y compris les exposants `¹ ² ³`.
fn is_reserved_windows_stem(stem: &str) -> bool {
    if matches!(stem, "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let Some(digit) = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT")) else {
        return false;
    };
    let mut characters = digit.chars();
    matches!(
        (characters.next(), characters.next()),
        (Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None)
    )
}

/// Retire espaces et points de tête et de fin (refusés en fin de nom par Windows).
fn portable_trim(value: &str) -> String {
    let trimmed = value.trim().trim_end_matches(['.', ' ']).trim_start_matches(['.', ' ']);
    if trimmed.is_empty() { "sans nom".to_owned() } else { trimmed.to_owned() }
}

/// Archive cible : le chemin `.zip` donné, ou `<dossier>/<élément>.zip`.
fn zip_destination(output: &Path, label: &str) -> Result<PathBuf, AppError> {
    let named_zip =
        output.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("zip"));
    let path = if named_zip {
        if output.is_dir() {
            return Err(CoreError::Conflict(format!(
                "{} est un dossier : donne un autre nom d'archive, ou un dossier sans extension .zip",
                output.readable()
            ))
            .into());
        }
        output.to_path_buf()
    } else if output.is_dir() {
        output.join(format!("{}.zip", portable_segment(label)))
    } else {
        let mut name = output.as_os_str().to_owned();
        name.push(".zip");
        PathBuf::from(name)
    };
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty())
        && !parent.is_dir()
    {
        return Err(CoreError::NotFound {
            entity: "dossier de destination",
            reference: parent.readable(),
        }
        .into());
    }
    Ok(path)
}

fn write_zip(
    archive: &Path,
    planned: &[PlannedFile],
    sources: &[Option<PathBuf>],
    overwrite: bool,
    progress: &mut ProgressCallback<'_>,
) -> Result<(), AppError> {
    if archive.is_dir() {
        return Err(CoreError::Conflict(format!("{} est un dossier", archive.readable())).into());
    }
    if archive.exists() && !overwrite {
        return Err(CoreError::Conflict(format!(
            "{} existe déjà ; ajoute --force pour le remplacer",
            archive.readable()
        ))
        .into());
    }
    let directory = archive
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    // Un arrêt brutal laisse un partiel reconnaissable (`.nemo-export-<id>.partial`), que le
    // prochain export dans ce dossier retire si son auteur est mort.
    let _swept = nemo_fs::scratch::partial::sweep_kind(directory, "export");
    let staged = nemo_fs::scratch::partial::PartialFile::create(directory, "export")
        .map_err(|error| io_error(directory, &error))?;
    let partial = staged.path().to_path_buf();
    {
        let file = staged.try_clone_file().map_err(|error| io_error(&partial, &error))?;
        let mut writer = zip::ZipWriter::new(io::BufWriter::new(file));
        let shutdown = nemo_shutdown::token();
        for (index, (file, source)) in planned.iter().zip(sources).enumerate() {
            if shutdown.is_requested() {
                return Err(CoreError::Conflict(
                    "export interrompu ; relance la commande pour le terminer".to_owned(),
                )
                .into());
            }
            // Audio, images et PDF sont déjà compressés : ils sont stockés tels quels.
            let method = match (file.marker.is_some(), file.material.media_kind) {
                (true, _) => zip::CompressionMethod::Deflated,
                (_, MediaKind::Text | MediaKind::Document | MediaKind::Other) => {
                    zip::CompressionMethod::Deflated
                }
                _ => zip::CompressionMethod::Stored,
            };
            let options =
                zip::write::SimpleFileOptions::default().compression_method(method).large_file(
                    file.marker.is_none() && file.material.size_bytes >= u64::from(u32::MAX),
                );
            writer
                .start_file(file.relative.as_str(), options)
                .map_err(|error| CoreError::Persistence(format!("archive ZIP : {error}")))?;
            if let Some(marker) = &file.marker {
                writer.write_all(marker.as_bytes()).map_err(|error| io_error(archive, &error))?;
            } else if let Some(source) = source {
                let mut input = File::open(source).map_err(|error| io_error(source, &error))?;
                let copied =
                    io::copy(&mut input, &mut writer).map_err(|error| io_error(source, &error))?;
                ensure_complete_copy(source, copied, file.material.size_bytes)?;
            }
            report_file(progress, index, planned.len(), &file.relative);
        }
        let mut inner = writer
            .finish()
            .map_err(|error| CoreError::Persistence(format!("archive ZIP : {error}")))?;
        inner.flush().map_err(|error| io_error(&partial, &error))?;
        inner
            .into_inner()
            .map_err(|error| io_error(&partial, error.error()))?
            .sync_all()
            .map_err(|error| io_error(&partial, &error))?;
    }
    staged.publish_replacing(archive).map_err(|error| publish_error(archive, &error))
}

fn write_folder(
    root: &Path,
    planned: &[PlannedFile],
    sources: &[Option<PathBuf>],
    overwrite: bool,
    progress: &mut ProgressCallback<'_>,
) -> Result<(), AppError> {
    // Tout conflit est signalé avant la première copie.
    if !overwrite {
        let existing = planned
            .iter()
            .map(|file| root.join(&file.relative))
            .filter(|path| path.exists())
            .map(|path| path.readable())
            .collect::<Vec<_>>();
        if let Some(first) = existing.first() {
            return Err(CoreError::Conflict(format!(
                "{first} existe déjà ({} fichier(s) en conflit) ; ajoute --force pour remplacer",
                existing.len()
            ))
            .into());
        }
    }
    // Les partiels d'un export précédent tué (`.nemo-export-<id>.partial`) sont retirés, mais
    // seulement dans les dossiers où cet export écrit : le dossier choisi peut être une
    // grande arborescence existante (clé USB, dossier personnel) que Nemo ne parcourt pas.
    let folders = planned
        .iter()
        .filter_map(|file| root.join(&file.relative).parent().map(Path::to_path_buf))
        .collect::<std::collections::BTreeSet<_>>();
    for folder in &folders {
        let _swept = nemo_fs::scratch::partial::sweep_kind(folder, "export");
    }
    let shutdown = nemo_shutdown::token();
    for (index, (file, source)) in planned.iter().zip(sources).enumerate() {
        if shutdown.is_requested() {
            return Err(CoreError::Conflict(
                "export interrompu ; relance la commande pour le terminer".to_owned(),
            )
            .into());
        }
        let target = root.join(&file.relative);
        if let Some(parent) = target.parent() {
            nemo_fs::create_dir_all_private(parent).map_err(|error| io_error(parent, &error))?;
        }
        let directory = target.parent().unwrap_or(root);
        let mut staged = nemo_fs::scratch::partial::PartialFile::create(directory, "export")
            .map_err(|error| io_error(directory, &error))?;
        if let Some(marker) = &file.marker {
            staged
                .file_mut()
                .write_all(marker.as_bytes())
                .map_err(|error| io_error(staged.path(), &error))?;
            staged.sync().map_err(|error| io_error(staged.path(), &error))?;
        } else if let Some(source) = source {
            copy_document(source, &mut staged, file.material.size_bytes)?;
        }
        staged.publish_replacing(&target).map_err(|error| publish_error(&target, &error))?;
        report_file(progress, index, planned.len(), &file.relative);
    }
    Ok(())
}

/// Copie un document du vault ; les permissions du vault ne sont pas reprises.
fn copy_document(
    source: &Path,
    staged: &mut nemo_fs::scratch::partial::PartialFile,
    expected: u64,
) -> Result<(), AppError> {
    let partial = staged.path().to_path_buf();
    let mut input = File::open(source).map_err(|error| io_error(source, &error))?;
    let mut output = io::BufWriter::new(staged.file_mut());
    let copied = io::copy(&mut input, &mut output).map_err(|error| io_error(&partial, &error))?;
    ensure_complete_copy(source, copied, expected)?;
    output.flush().map_err(|error| io_error(&partial, &error))?;
    drop(output);
    staged.sync().map_err(|error| io_error(&partial, &error))
}

/// Vérifie l'original d'un document avant l'export : absent, illisible ou modifié,
/// il est refusé avec un message qui nomme le document et le correctif, sans les
/// préfixes « conflit : » ou « erreur de persistance : » réservés aux autres cas.
fn verify_export_original(material: &Material, source: &Path) -> Result<(), AppError> {
    let unusable = |detail: String| {
        AppError::Refused(format!(
            "l'original de « {} » est absent ou illisible dans le vault ({detail}) ; restaure-le depuis une sauvegarde ou retire ce document, puis relance l'export (`nemo doctor` vérifie le vault)",
            material.original_name
        ))
    };
    let metadata = fs::symlink_metadata(source)
        .map_err(|error| unusable(format!("{} : {error}", source.readable())))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(unusable(format!("{} n'est plus un fichier régulier", source.readable())));
    }
    verify_original_content(
        &material.original_name,
        source,
        &material.sha256,
        Some(material.size_bytes),
    )
}

/// Contrôle que l'original d'un document a toujours l'empreinte et la taille de sa fiche.
/// Un original modifié à la main ferait produire un export que l'import refuserait.
pub(super) fn verify_original_content(
    name: &str,
    source: &Path,
    sha256: &str,
    size_bytes: Option<u64>,
) -> Result<(), AppError> {
    let fingerprint = Vault::fingerprint_file(source).map_err(|error| {
        AppError::Refused(format!(
            "l'original de « {name} » est absent ou illisible dans le vault ({} : {error}) ; restaure-le depuis une sauvegarde ou retire ce document, puis relance l'export (`nemo doctor` vérifie le vault)",
            source.readable()
        ))
    })?;
    if fingerprint.sha256 != sha256 || size_bytes.is_some_and(|size| fingerprint.size_bytes != size)
    {
        return Err(AppError::Refused(format!(
            "l'original de « {name} » a changé dans le vault depuis son import ; si tu l'as modifié volontairement, `nemo doc refresh <doc>` enregistre son contenu actuel ; sinon restaure-le depuis une sauvegarde (`nemo backup list`, puis `nemo restore <sauvegarde> --to <dossier>`) ; relance ensuite l'export"
        )));
    }
    Ok(())
}

/// Un original modifié entre sa vérification et sa copie n'est pas exporté.
fn ensure_complete_copy(source: &Path, copied: u64, expected: u64) -> Result<(), AppError> {
    if copied == expected {
        return Ok(());
    }
    Err(CoreError::Conflict(format!(
        "{} a changé pendant l'export ({copied} octets lus, {expected} attendus) ; relance l'export",
        source.readable()
    ))
    .into())
}

fn report_file(progress: &mut ProgressCallback<'_>, index: usize, total: usize, relative: &str) {
    let done = index + 1;
    let percent = u8::try_from(done.saturating_mul(100) / total.max(1)).unwrap_or(100);
    progress(ExecutionProgress::percentage(percent, format!("{done}/{total} · {relative}")));
}

fn io_error(path: &Path, error: &io::Error) -> AppError {
    CoreError::Persistence(format!("{} : {error}", path.readable())).into()
}

/// Vrai si l'erreur dit qu'un autre programme tient le fichier ouvert. Les codes 32 et 33 ne
/// veulent dire cela que sous Windows (ailleurs : tube cassé, hors domaine).
fn is_held_open(windows: bool, error: &io::Error) -> bool {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;
    windows
        && (matches!(error.raw_os_error(), Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION))
            || error.kind() == io::ErrorKind::PermissionDenied)
}

/// Erreur de publication d'un fichier exporté. Sous Windows, un fichier tenu ouvert par un autre
/// programme refuse le remplacement : le message le dit et indique quoi faire.
fn publish_error(path: &Path, error: &io::Error) -> AppError {
    if is_held_open(cfg!(windows), error) {
        return CoreError::Persistence(format!(
            "{} : {error} ; le fichier est sans doute ouvert dans un autre programme (explorateur, visionneuse, antivirus) : ferme-le, puis relance la commande",
            path.readable()
        ))
        .into();
    }
    io_error(path, error)
}

/// Regroupe les chemins par dossier (affichage).
#[must_use]
pub fn documents_by_folder(entries: &[String]) -> BTreeMap<String, Vec<String>> {
    let mut folders = BTreeMap::<String, Vec<String>>::new();
    for entry in entries {
        let (folder, name) = entry.rsplit_once('/').unwrap_or(("", entry.as_str()));
        folders.entry(folder.to_owned()).or_default().push(name.to_owned());
    }
    folders
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_segments_keep_readable_names() {
        assert_eq!(portable_segment("Cours d'anglais : été"), "Cours d'anglais _ été");
        assert_eq!(portable_segment("a/b\\c"), "a_b_c");
        assert_eq!(portable_segment("  ..caché. "), "caché");
        assert_eq!(portable_segment("CON.txt"), "_CON.txt");
        assert_eq!(portable_segment(""), "sans nom");
    }

    #[test]
    fn superscript_digits_make_reserved_device_names_too() {
        for name in ["COM\u{b9}.pdf", "com\u{b2}", "LPT\u{b3}.txt", "COM1", "lpt9.log", "Aux"] {
            assert!(portable_segment(name).starts_with('_'), "{name}");
        }
        for name in ["COM10", "COM", "COMA.txt", "LPT\u{b9}\u{b9}", "console.txt"] {
            assert!(!portable_segment(name).starts_with('_'), "{name}");
        }
    }

    #[test]
    fn exported_names_that_differ_only_by_unicode_form_get_a_suffix() {
        let mut names = UniqueNames::default();
        assert_eq!(names.claim("\u{e9}.txt"), "\u{e9}.txt");
        assert_eq!(names.claim("e\u{301}.txt"), "e\u{301} (2).txt");
        assert_eq!(names.claim("\u{c9}.TXT"), "\u{c9} (3).TXT");
    }

    #[test]
    fn a_file_held_open_gets_a_message_naming_the_fix() {
        for code in [32, 33] {
            let held = io::Error::from_raw_os_error(code);
            assert!(is_held_open(true, &held), "{code}");
            assert!(!is_held_open(false, &held), "{code}");
        }
        assert!(!is_held_open(true, &io::Error::from(io::ErrorKind::NotFound)));
        if cfg!(windows) {
            let held = io::Error::from_raw_os_error(32);
            let message = publish_error(Path::new("sortie.zip"), &held).to_string();
            assert!(
                message.contains("ouvert dans un autre programme") && message.contains("relance"),
                "{message}"
            );
        }
        let other =
            publish_error(Path::new("sortie.zip"), &io::Error::from(io::ErrorKind::NotFound))
                .to_string();
        assert!(!other.contains("ouvert dans un autre programme"), "{other}");
    }

    #[test]
    fn exports_only_source_documents_by_year_course_and_session()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let app = NemoApp::initialize(directory.path().join("vault"), None)?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Réseaux : bases", None)?;
        let date = chrono::NaiveDate::from_ymd_opt(2026, 11, 7).ok_or("date")?;
        let first =
            app.create_session(&course.id.short_ref(), Some(date), Some("Intro".to_owned()))?;
        let second =
            app.create_session(&course.id.short_ref(), Some(date), Some("TCP".to_owned()))?;
        let sources = directory.path().join("sources");
        std::fs::create_dir_all(sources.join("autre"))?;
        let write = |name: &str, content: &str| -> std::io::Result<PathBuf> {
            let path = sources.join(name);
            std::fs::write(&path, content)?;
            Ok(path)
        };
        let shared = write("support.txt", "Support commun.")?;
        let homonym = write("autre/support.txt", "Autre support du même nom.")?;
        let unlinked = write("lexique.txt", "Lexique du cours.")?;
        let imported =
            app.ingest_add(&shared, "professor_material", None, Some(&first.id.short_ref()))?;
        app.link_material(&imported.material.id.short_ref(), &[second.id.short_ref()], None)?;
        app.ingest_add(&homonym, "personal_note", None, Some(&first.id.short_ref()))?;
        app.ingest_add(&unlinked, "external_reference", Some(&course.id.short_ref()), None)?;

        let folder = directory.path().join("export");
        let input = ExportDocumentsInput {
            scope: ExchangeScope::Course,
            reference: course.id.short_ref(),
            output: folder.clone(),
            format: DocumentsExportFormat::Folder,
            overwrite: false,
            include_sensitive: false,
        };
        let report = app.export_documents(&input, &mut |_| {})?;
        let base = "2026-2027/Réseaux _ bases";
        // Homonymes départagés dans l'ordre d'import ; un document lié à deux
        // séances figure dans chacune.
        assert_eq!(
            report.entries,
            vec![
                format!("{base}/2026-11-07 - Intro/support.txt"),
                format!("{base}/2026-11-07 - Intro/support (2).txt"),
                format!("{base}/2026-11-07 - TCP/support.txt"),
                format!("{base}/Documents du cours/lexique.txt"),
            ]
        );
        assert_eq!((report.documents, report.files), (3, 4));
        assert_eq!(
            std::fs::read_to_string(folder.join(format!("{base}/2026-11-07 - TCP/support.txt")))?,
            "Support commun."
        );
        assert_eq!(
            std::fs::read_to_string(folder.join(format!("{base}/Documents du cours/lexique.txt")))?,
            "Lexique du cours."
        );
        // Ni transcription, ni extraction, ni métadonnées Nemo.
        assert!(!report.entries.iter().any(|entry| entry.ends_with(".json")));
        // Pas d'écrasement silencieux.
        assert!(app.export_documents(&input, &mut |_| {}).is_err());

        let zip_input = ExportDocumentsInput {
            scope: ExchangeScope::Session,
            reference: second.id.short_ref(),
            output: directory.path().to_path_buf(),
            format: DocumentsExportFormat::Zip,
            overwrite: false,
            include_sensitive: false,
        };
        let zipped = app.export_documents(&zip_input, &mut |_| {})?;
        assert!(zipped.path.ends_with("TCP.zip"), "{}", zipped.path);
        let mut archive = zip::ZipArchive::new(File::open(&zipped.path)?)?;
        assert_eq!(archive.len(), 1);
        let mut entry = archive.by_name(&format!("{base}/2026-11-07 - TCP/support.txt"))?;
        let mut content = String::new();
        std::io::Read::read_to_string(&mut entry, &mut content)?;
        assert_eq!(content, "Support commun.");
        // Une seule règle pour toutes les sorties : tout ce que Nemo écrit est privé.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| {
                std::fs::metadata(path).map(|metadata| metadata.permissions().mode() & 0o777)
            };
            assert_eq!(mode(Path::new(&zipped.path))?, 0o600);
            assert_eq!(mode(&folder)?, 0o700);
            assert_eq!(mode(&folder.join("2026-2027"))?, 0o700);
            assert_eq!(
                mode(&folder.join(format!("{base}/Documents du cours/lexique.txt")))?,
                0o600
            );
        }
        Ok(())
    }

    #[test]
    fn folder_and_zip_exports_keep_sensitive_markers_distinct_from_source_names()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let app = NemoApp::initialize(directory.path().join("vault"), None)?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Notes", None)?;
        let source = directory.path().join("cours.pdf");
        std::fs::write(&source, "contenu privé")?;
        let sensitive =
            app.ingest_add(&source, "personal_note", Some(&course.id.short_ref()), None)?;
        app.set_material_sensitive(&sensitive.material.id.short_ref(), true)?;
        let colliding_source = directory.path().join("cours.pdf.nemo-retire.txt");
        std::fs::write(&colliding_source, "document public")?;
        app.ingest_add(&colliding_source, "personal_note", Some(&course.id.short_ref()), None)?;
        let output = directory.path().join("export");
        let report = app.export_documents(
            &ExportDocumentsInput {
                scope: ExchangeScope::Course,
                reference: course.id.short_ref(),
                output: output.clone(),
                format: DocumentsExportFormat::Folder,
                overwrite: false,
                include_sensitive: false,
            },
            &mut |_| {},
        )?;
        assert_eq!(report.withheld_sensitive, 1);
        assert_eq!(report.entries.len(), 2);
        assert_ne!(report.entries[0], report.entries[1]);
        let marker_path = report
            .entries
            .iter()
            .find(|entry| {
                std::fs::read_to_string(output.join(entry))
                    .is_ok_and(|text| text.contains("--include-sensitive"))
            })
            .ok_or("marqueur de retrait absent")?;
        let marker = std::fs::read_to_string(output.join(marker_path))?;
        assert!(marker.contains("--include-sensitive"));
        let public_path = report
            .entries
            .iter()
            .find(|entry| {
                std::fs::read_to_string(output.join(entry))
                    .is_ok_and(|text| text == "document public")
            })
            .ok_or("document public absent")?;
        assert_eq!(std::fs::read_to_string(output.join(public_path))?, "document public");

        let zipped = app.export_documents(
            &ExportDocumentsInput {
                scope: ExchangeScope::Course,
                reference: course.id.short_ref(),
                output: directory.path().join("export.zip"),
                format: DocumentsExportFormat::Zip,
                overwrite: false,
                include_sensitive: false,
            },
            &mut |_| {},
        )?;
        let mut archive = zip::ZipArchive::new(File::open(&zipped.path)?)?;
        assert_eq!(archive.len(), 2);
        let names = (0..archive.len())
            .map(|index| {
                archive.by_index(index).and_then(|file| file.name().map(|name| name.into_owned()))
            })
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .collect::<BTreeSet<_>>();
        assert_eq!(names.len(), 2);
        let marker_name = names
            .iter()
            .find(|name| {
                archive.by_name(name).is_ok_and(|mut file| {
                    let mut text = String::new();
                    std::io::Read::read_to_string(&mut file, &mut text).is_ok()
                        && text.contains("--include-sensitive")
                })
            })
            .ok_or("marqueur absent du ZIP")?;
        assert!(archive.by_name(marker_name).is_ok());
        Ok(())
    }

    #[test]
    fn a_folder_export_sweeps_only_its_own_partials_in_the_folders_it_writes_to()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let app = NemoApp::initialize(directory.path().join("vault"), None)?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Chimie", None)?;
        let source = directory.path().join("notes.txt");
        std::fs::write(&source, "Notes.")?;
        app.ingest_add(&source, "external_reference", Some(&course.id.short_ref()), None)?;
        let folder = directory.path().join("export");
        let input = ExportDocumentsInput {
            scope: ExchangeScope::Course,
            reference: course.id.short_ref(),
            output: folder.clone(),
            format: DocumentsExportFormat::Folder,
            overwrite: true,
            include_sensitive: false,
        };
        let first = app.export_documents(&input, &mut |_| {})?;
        let written = folder.join(&first.entries[0]);
        let planned_folder = written.parent().ok_or("dossier")?.to_path_buf();

        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(300);
        let plant = |directory: &Path, name: &str| -> std::io::Result<PathBuf> {
            std::fs::create_dir_all(directory)?;
            let path = directory.join(name);
            std::fs::write(&path, b"x")?;
            File::options().write(true).open(&path)?.set_modified(old)?;
            Ok(path)
        };
        let export_name = ".nemo-export-0198aabbccddeeff0011223344556601.partial";
        let other_kind = ".nemo-pack-0198aabbccddeeff0011223344556602.partial";
        let legacy = ".notes.4242.01a2a31c76697293ac75281c8c1ade0f.partial";
        let previous = plant(&planned_folder, export_name)?;
        let unrelated_deep = folder.join("autre/profond/encore");
        let deep_export = plant(&unrelated_deep, export_name)?;
        let deep_legacy = plant(&unrelated_deep, legacy)?;
        let beside_legacy = plant(&planned_folder, legacy)?;
        let beside_other = plant(&planned_folder, other_kind)?;

        app.export_documents(&input, &mut |_| {})?;

        assert!(!previous.exists(), "le partiel d'un export précédent est retiré");
        for kept in [&deep_export, &deep_legacy, &beside_legacy, &beside_other] {
            assert!(kept.exists(), "{} n'est pas à Nemo dans ce dossier", kept.display());
        }
        Ok(())
    }

    #[test]
    fn long_and_spoofing_names_stay_portable() {
        let long = format!("{}.pdf", "a".repeat(300));
        let segment = portable_segment(&long);
        assert!(segment.len() <= MAX_SEGMENT_BYTES && segment.ends_with(".pdf"), "{segment}");
        // U+202E inverse l'affichage pour maquiller l'extension.
        assert_eq!(portable_segment("rapport\u{202E}fdp.exe"), "rapport_fdp.exe");
        assert_eq!(portable_segment("CON .txt"), "_CON .txt");
        assert_eq!(portable_segment(&format!("{}. ", "b".repeat(250))).len(), MAX_SEGMENT_BYTES);
    }

    #[test]
    fn a_zip_path_that_is_a_folder_is_refused() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("archive.zip");
        std::fs::create_dir(&folder)?;
        assert!(zip_destination(&folder, "Cours").is_err());
        assert_eq!(zip_destination(directory.path(), "Cours")?, directory.path().join("Cours.zip"));
        Ok(())
    }

    #[test]
    fn export_refuses_empty_scopes_and_tampered_originals() -> Result<(), Box<dyn std::error::Error>>
    {
        let directory = tempfile::tempdir()?;
        let app = NemoApp::initialize(directory.path().join("vault"), None)?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Chimie", None)?;
        let session = app.create_session(&course.id.short_ref(), None, Some("TP".to_owned()))?;
        let output = directory.path().join("export");
        let input = |scope, reference: String| ExportDocumentsInput {
            scope,
            reference,
            output: output.clone(),
            format: DocumentsExportFormat::Folder,
            overwrite: false,
            include_sensitive: false,
        };
        let empty =
            app.export_documents(&input(ExchangeScope::Course, course.id.short_ref()), &mut |_| {});
        assert!(empty.is_err_and(|error| error.to_string().contains("aucun document à exporter")));

        // Deux homonymes : exporté seul, le second garde son nom d'origine.
        let sources = directory.path().join("sources");
        std::fs::create_dir_all(sources.join("b"))?;
        std::fs::write(sources.join("notes.txt"), "Premier.")?;
        std::fs::write(sources.join("b/notes.txt"), "Second.")?;
        let session_ref = session.id.short_ref();
        app.ingest_add(sources.join("notes.txt"), "professor_material", None, Some(&session_ref))?;
        let second =
            app.ingest_add(sources.join("b/notes.txt"), "personal_note", None, Some(&session_ref))?;
        let single = app.export_documents(
            &input(ExchangeScope::Document, second.material.id.short_ref()),
            &mut |_| {},
        )?;
        assert_eq!(single.entries.len(), 1);
        assert!(single.entries[0].ends_with("/notes.txt"), "{:?}", single.entries);
        assert_eq!(
            std::fs::read_to_string(output.join(&single.entries[0]))?,
            "Second.",
            "le document exporté est bien le second"
        );

        // Un original modifié dans le vault n'est pas exporté.
        let stored = app.vault().resolve_relative(&second.material.stored_path)?;
        std::fs::write(&stored, "Altéré.")?;
        let tampered = app.export_documents(
            &ExportDocumentsInput { overwrite: true, ..input(ExchangeScope::Session, session_ref) },
            &mut |_| {},
        );
        let message = tampered.err().map(|error| error.to_string()).unwrap_or_default();
        assert!(message.contains("notes.txt") && message.contains("a changé"), "{message}");
        assert!(!message.contains("conflit :") && !message.contains("erreur de persistance"));

        // Un original absent est nommé, sans préfixe de conflit ni de persistance.
        std::fs::remove_file(&stored)?;
        let missing = app.export_documents(
            &input(ExchangeScope::Document, second.material.id.short_ref()),
            &mut |_| {},
        );
        let message = missing.err().map(|error| error.to_string()).unwrap_or_default();
        assert!(message.contains("notes.txt") && message.contains("est absent du vault"));
        assert!(!message.contains("conflit :") && !message.contains("erreur de persistance"));

        // Un original retiré reste omis même si l'export autorise les originaux
        // confidentiels : l'option ne peut pas recréer les octets supprimés.
        app.set_material_sensitive(&second.material.id.short_ref(), true)?;
        app.withhold_material_original(&second.material.id.short_ref())?;
        let withheld_output = directory.path().join("export-withheld");
        let withheld = app.export_documents(
            &ExportDocumentsInput {
                output: withheld_output.clone(),
                include_sensitive: true,
                ..input(ExchangeScope::Document, second.material.id.short_ref())
            },
            &mut |_| {},
        )?;
        assert_eq!(withheld.withheld_sensitive, 1);
        assert!(withheld.entries[0].ends_with(".nemo-retire.txt"));
        assert!(
            std::fs::read_to_string(withheld_output.join(&withheld.entries[0]))?
                .contains("déjà retiré")
        );
        Ok(())
    }

    #[test]
    fn duplicate_names_get_a_counter_before_the_extension() {
        let mut names = UniqueNames::default();
        assert_eq!(names.claim("support.pdf"), "support.pdf");
        assert_eq!(names.claim("Support.PDF"), "Support (2).PDF");
        assert_eq!(names.claim("support.pdf"), "support (3).pdf");
        assert_eq!(names.claim("notes"), "notes");
        assert_eq!(names.claim("notes"), "notes (2)");
    }
}
