//! Sauvegarde cohérente et vérifiable d'un vault Nemo.
#![forbid(unsafe_code)]

use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

use chrono::{DateTime, Utc};
use nemo_core::SearchRepository;
use nemo_store::SqliteStore;
use nemo_vault::Vault;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

mod create;
mod listing;
mod restore;

#[cfg(test)]
mod tests;

pub(crate) use create::create_backup;
pub(crate) use listing::{list_backups, resolve_backup_reference, verify_backup};
pub(crate) use restore::restore_backup;

const MANIFEST_FILE: &str = "manifest.json";
const MANIFEST_FORMAT_VERSION: u32 = 1;
const DATABASE_RELATIVE_PATH: &str = ".nemo/state.sqlite3";
const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
const SPACE_ESTIMATE_MARGIN_PERCENT: u64 = 5;
const SPACE_ESTIMATE_PER_FILE_OVERHEAD_BYTES: u64 = 4 * 1024;

/// Options de la sauvegarde d'un vault.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupOptions {
    /// Exclut les fichiers médias d'origine et les dérivations audio.
    /// Par défaut, aucune ressource n'est exclue.
    pub exclude_media: bool,
}

/// Résumé public d'une sauvegarde créée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BackupSummary {
    pub backup_id: String,
    pub path: PathBuf,
    pub created_at: DateTime<Utc>,
    pub files_count: usize,
    pub excluded_media_count: usize,
    pub total_bytes: u64,
    pub media_included: bool,
}

/// État du manifest affiché par `nemo backup list`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupManifestStatus {
    /// Le manifest est structurellement valide ; les empreintes n'ont pas été recalculées.
    Valid,
    /// Le manifest ou la structure du snapshot est invalide.
    Invalid,
    /// Une entrée symbolique ou un chemin dangereux a été détecté.
    Unsafe,
}

/// Entrée du catalogue des sauvegardes. `list` inspecte le manifest sans relire tous les médias.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BackupListEntry {
    pub backup_id: String,
    pub path: PathBuf,
    pub created_at: Option<DateTime<Utc>>,
    pub files_count: Option<usize>,
    pub total_bytes: Option<u64>,
    pub media_included: Option<bool>,
    pub manifest_status: BackupManifestStatus,
    pub issue: Option<String>,
}

/// Résultat d'une vérification indépendante d'une sauvegarde.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BackupVerification {
    pub backup_id: String,
    pub files_checked: usize,
    pub total_bytes: u64,
    pub database_present: bool,
}

/// Résultat d'une prévalidation ou d'une restauration effective.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BackupRestoreReport {
    pub backup_id: String,
    pub source_path: PathBuf,
    pub destination: PathBuf,
    pub dry_run: bool,
    pub files_count: usize,
    pub total_bytes: u64,
    pub media_included: bool,
    pub database_migration_version: i64,
    pub search_documents_reindexed: usize,
}

/// Erreur de création, de vérification ou de restauration d'une sauvegarde.
#[derive(Debug, Error)]
pub enum BackupError {
    #[error("erreur de fichier `{path}` : {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Store(#[from] nemo_store::StoreError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("sauvegarde refusée : des traitements sont encore actifs ({0})")]
    ActiveJobs(String),
    #[error(
        "fichier incomplet détecté : `{0}` ; termine ou récupère ce traitement avant la sauvegarde"
    )]
    IncompleteFile(PathBuf),
    #[error("entrée non prise en charge ou chemin dangereux dans le vault : `{0}`")]
    UnsafeEntry(PathBuf),
    #[error("le fichier source a changé pendant sa copie : `{0}`")]
    SourceChanged(PathBuf),
    #[error("manifest de sauvegarde invalide : {0}")]
    InvalidManifest(String),
    #[error("empreinte ou taille incorrecte pour `{0}`")]
    IntegrityMismatch(PathBuf),
    #[error(
        "référence de sauvegarde invalide : `{0}` (utilise au moins 8 caractères hexadécimaux)"
    )]
    InvalidReference(String),
    #[error("aucune sauvegarde ne correspond à la référence `{0}`")]
    BackupNotFound(String),
    #[error("référence de sauvegarde ambiguë `{reference}` : {matches}")]
    AmbiguousReference { reference: String, matches: String },
    #[error("la destination existe déjà ; la restauration ne remplace jamais un dossier : `{0}`")]
    DestinationExists(PathBuf),
    #[error("le répertoire parent de destination doit déjà exister : `{0}`")]
    InvalidDestinationParent(PathBuf),
    #[error("la destination ne peut pas se trouver dans la sauvegarde source : `{0}`")]
    DestinationInsideBackup(PathBuf),
    #[error("l'identité du vault dans le manifest ne correspond pas à sa configuration")]
    VaultIdentityMismatch,
    #[error("la base restaurée ne passe pas les contrôles SQLite : {0}")]
    InvalidDatabase(String),
    #[error("SQLite FTS5 n'est pas disponible dans cette version de Nemo")]
    Fts5Unavailable,
    #[error("la restauration a rencontré une entrée réservée : `{0}`")]
    ReservedRestoreEntry(PathBuf),
    #[error(transparent)]
    Vault(#[from] nemo_vault::VaultError),
    #[error(transparent)]
    Core(#[from] nemo_core::CoreError),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BackupManifest {
    format_version: u32,
    backup_id: String,
    vault_id: String,
    created_at: DateTime<Utc>,
    media_included: bool,
    excluded_media_count: usize,
    total_bytes: u64,
    files: Vec<BackupFileEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BackupFileEntry {
    path: String,
    size_bytes: u64,
    sha256: String,
}

fn validate_restore_destination(
    requested: &Path,
    backup_root: &Path,
) -> Result<PathBuf, BackupError> {
    let name = requested
        .file_name()
        .ok_or_else(|| BackupError::InvalidDestinationParent(requested.to_path_buf()))?;
    let requested_parent = requested
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent = fs::canonicalize(requested_parent)
        .map_err(|_| BackupError::InvalidDestinationParent(requested_parent.to_path_buf()))?;
    let parent_metadata = fs::metadata(&parent).map_err(|source| io_error(&parent, source))?;
    if !parent_metadata.is_dir() {
        return Err(BackupError::InvalidDestinationParent(parent));
    }
    let destination = parent.join(name);
    match fs::symlink_metadata(&destination) {
        Ok(_) => return Err(BackupError::DestinationExists(destination)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => return Err(io_error(&destination, source)),
    }
    let source = fs::canonicalize(backup_root).map_err(|source| io_error(backup_root, source))?;
    if destination.starts_with(&source) {
        return Err(BackupError::DestinationInsideBackup(destination));
    }
    Ok(destination)
}

fn validate_database_in_temporary_directory(
    source_database: &Path,
) -> Result<(i64, usize), BackupError> {
    let temporary = TemporaryRestoreDirectory::create("nemo-restore-check")?;
    let database = temporary.path.join("state.sqlite3");
    fs::copy(source_database, &database).map_err(|source| io_error(&database, source))?;
    migrate_and_rebuild_database(&database)
}

fn migrate_and_rebuild_database(database: &Path) -> Result<(i64, usize), BackupError> {
    let store = SqliteStore::open(database)?;
    ensure_database_health(&store)?;
    if !store.fts5_available()? {
        return Err(BackupError::Fts5Unavailable);
    }
    let reindexed = store.rebuild_search_index()?;
    let version = store.migration_version()?;
    let integrity = store.integrity_check()?;
    if integrity != "ok" {
        return Err(BackupError::InvalidDatabase(integrity));
    }
    let foreign_key_violations = store.foreign_key_violations()?;
    if foreign_key_violations != 0 {
        return Err(BackupError::InvalidDatabase(format!(
            "{foreign_key_violations} violation(s) de clés étrangères"
        )));
    }
    drop(store);
    Ok((version, reindexed))
}

fn ensure_database_health(store: &SqliteStore) -> Result<(), BackupError> {
    let integrity = store.integrity_check()?;
    if integrity != "ok" {
        return Err(BackupError::InvalidDatabase(integrity));
    }
    let foreign_key_violations = store.foreign_key_violations()?;
    if foreign_key_violations != 0 {
        return Err(BackupError::InvalidDatabase(format!(
            "{foreign_key_violations} violation(s) de clés étrangères"
        )));
    }
    Ok(())
}

fn copy_restore_directory(
    source_root: &Path,
    relative_directory: &Path,
    destination_root: &Path,
) -> Result<(), BackupError> {
    let source_directory = source_root.join(relative_directory);
    if !relative_directory.as_os_str().is_empty() {
        let destination_directory = destination_root.join(relative_directory);
        fs::create_dir(&destination_directory)
            .map_err(|error| io_error(&destination_directory, error))?;
    }
    let mut entries = fs::read_dir(&source_directory)
        .map_err(|error| io_error(&source_directory, error))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| io_error(&source_directory, error))?;
    entries.sort();
    for source_path in entries {
        let relative = source_path
            .strip_prefix(source_root)
            .map_err(|_| BackupError::UnsafeEntry(source_path.clone()))?;
        let metadata =
            fs::symlink_metadata(&source_path).map_err(|error| io_error(&source_path, error))?;
        if metadata.file_type().is_symlink() {
            return Err(BackupError::UnsafeEntry(source_path));
        }
        let destination_path = destination_root.join(relative);
        if metadata.is_dir() {
            copy_restore_directory(source_root, relative, destination_root)?;
        } else if metadata.is_file() {
            let _ = copy_and_fingerprint(&source_path, &destination_path, relative)?;
        } else {
            return Err(BackupError::UnsafeEntry(source_path));
        }
    }
    Ok(())
}

fn verify_payload_tree(payload_root: &Path, manifest: &BackupManifest) -> Result<(), BackupError> {
    let mut expected = BTreeSet::new();
    for entry in &manifest.files {
        let relative = parse_manifest_path(&entry.path)?;
        expected.insert(relative.clone());
        let file_path = payload_root.join(&relative);
        let actual = fingerprint_entry(&file_path, &entry.path)?;
        if actual.size_bytes != entry.size_bytes || actual.sha256 != entry.sha256 {
            return Err(BackupError::IntegrityMismatch(file_path));
        }
    }
    let mut actual = collect_payload_files(payload_root)?;
    actual.remove(Path::new(".nemo-restore-in-progress"));
    if actual != expected {
        return Err(BackupError::InvalidManifest(
            "l'inventaire du payload diffère du manifest après copie".to_owned(),
        ));
    }
    Ok(())
}

struct TemporaryRestoreDirectory {
    path: PathBuf,
}

impl TemporaryRestoreDirectory {
    fn create(prefix: &str) -> Result<Self, BackupError> {
        let path = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::now_v7()));
        fs::create_dir(&path).map_err(|source| io_error(&path, source))?;
        Ok(Self { path })
    }
}

impl Drop for TemporaryRestoreDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Lit et valide le manifest sans relire les fichiers du payload.
fn read_backup_manifest(backup_root: &Path) -> Result<BackupManifest, BackupError> {
    let root_metadata =
        fs::symlink_metadata(backup_root).map_err(|source| io_error(backup_root, source))?;
    if !root_metadata.is_dir() || root_metadata.file_type().is_symlink() {
        return Err(BackupError::UnsafeEntry(backup_root.to_path_buf()));
    }

    let manifest_path = backup_root.join(MANIFEST_FILE);
    let manifest_metadata =
        fs::symlink_metadata(&manifest_path).map_err(|source| io_error(&manifest_path, source))?;
    if !manifest_metadata.is_file() || manifest_metadata.file_type().is_symlink() {
        return Err(BackupError::UnsafeEntry(manifest_path));
    }
    if manifest_metadata.len() > MAX_MANIFEST_BYTES {
        return Err(BackupError::InvalidManifest("manifest trop volumineux".to_owned()));
    }
    let raw_manifest =
        fs::read(&manifest_path).map_err(|source| io_error(&manifest_path, source))?;
    let manifest: BackupManifest = serde_json::from_slice(&raw_manifest)
        .map_err(|error| BackupError::InvalidManifest(error.to_string()))?;

    if manifest.format_version != MANIFEST_FORMAT_VERSION {
        return Err(BackupError::InvalidManifest(format!(
            "version de format {} non prise en charge",
            manifest.format_version
        )));
    }
    let directory_id = backup_root.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    if manifest.backup_id != directory_id || Uuid::parse_str(&manifest.backup_id).is_err() {
        return Err(BackupError::InvalidManifest(
            "l'identifiant du manifest ne correspond pas au dossier".to_owned(),
        ));
    }
    if manifest.vault_id.trim().is_empty() {
        return Err(BackupError::InvalidManifest("identifiant de vault vide".to_owned()));
    }

    let mut expected = BTreeSet::new();
    let mut total_bytes = 0_u64;
    let mut database_present = false;
    for entry in &manifest.files {
        let relative = parse_manifest_path(&entry.path)?;
        if !expected.insert(relative) {
            return Err(BackupError::InvalidManifest(format!("chemin dupliqué : {}", entry.path)));
        }
        if entry.path == DATABASE_RELATIVE_PATH {
            database_present = true;
        }
        if entry.sha256.len() != 64 || !entry.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(BackupError::InvalidManifest(format!(
                "empreinte SHA-256 invalide pour {}",
                entry.path
            )));
        }
        total_bytes = total_bytes
            .checked_add(entry.size_bytes)
            .ok_or_else(|| BackupError::InvalidManifest("taille totale hors limites".to_owned()))?;
    }
    if !database_present || total_bytes != manifest.total_bytes || manifest.files.is_empty() {
        return Err(BackupError::InvalidManifest(
            "base SQLite absente ou taille totale incohérente".to_owned(),
        ));
    }

    let payload_root = backup_root.join("payload");
    let payload_metadata =
        fs::symlink_metadata(&payload_root).map_err(|source| io_error(&payload_root, source))?;
    if !payload_metadata.is_dir() || payload_metadata.file_type().is_symlink() {
        return Err(BackupError::UnsafeEntry(payload_root));
    }

    let mut root_entries = fs::read_dir(backup_root)
        .map_err(|source| io_error(backup_root, source))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source| io_error(backup_root, source))?;
    root_entries.sort();
    for entry in root_entries {
        let Some(name) = entry.file_name().and_then(|value| value.to_str()).map(str::to_owned)
        else {
            return Err(BackupError::UnsafeEntry(entry));
        };
        let metadata = fs::symlink_metadata(&entry).map_err(|source| io_error(&entry, source))?;
        if metadata.file_type().is_symlink() {
            return Err(BackupError::UnsafeEntry(entry));
        }
        let expected_type = match name.as_str() {
            MANIFEST_FILE => metadata.is_file(),
            "payload" => metadata.is_dir(),
            _ => false,
        };
        if !expected_type {
            return Err(BackupError::InvalidManifest(format!(
                "entrée non déclarée à la racine de la sauvegarde : {name}"
            )));
        }
    }
    Ok(manifest)
}

fn copy_directory(
    source_root: &Path,
    relative_directory: &Path,
    payload_root: &Path,
    options: BackupOptions,
    files: &mut Vec<BackupFileEntry>,
    excluded_media_count: &mut usize,
) -> Result<(), BackupError> {
    let source_directory = source_root.join(relative_directory);
    if !relative_directory.as_os_str().is_empty() {
        let destination_directory = payload_root.join(relative_directory);
        fs::create_dir_all(&destination_directory)
            .map_err(|source| io_error(&destination_directory, source))?;
    }
    let mut entries = fs::read_dir(&source_directory)
        .map_err(|source| io_error(&source_directory, source))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source| io_error(&source_directory, source))?;
    entries.sort();

    for source_path in entries {
        let relative = source_path
            .strip_prefix(source_root)
            .map_err(|_| BackupError::UnsafeEntry(source_path.clone()))?;
        let name = source_path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        let depth = relative.components().count();
        if depth == 1 && matches!(name, ".nemo" | ".git" | ".cache" | "models") {
            continue;
        }
        if name == ".env" || (name.starts_with(".env.") && name != ".env.example") {
            continue;
        }

        let metadata =
            fs::symlink_metadata(&source_path).map_err(|source| io_error(&source_path, source))?;
        if metadata.file_type().is_symlink() {
            return Err(BackupError::UnsafeEntry(source_path));
        }
        if metadata.is_dir() {
            copy_directory(
                source_root,
                relative,
                payload_root,
                options,
                files,
                excluded_media_count,
            )?;
            continue;
        }
        if !metadata.is_file() {
            return Err(BackupError::UnsafeEntry(source_path));
        }
        if is_partial_file(&source_path) {
            return Err(BackupError::IncompleteFile(source_path));
        }
        if options.exclude_media && is_media_file(relative) {
            *excluded_media_count = (*excluded_media_count).saturating_add(1);
            continue;
        }

        let destination = payload_root.join(relative);
        let entry = copy_and_fingerprint(&source_path, &destination, relative)?;
        files.push(entry);
    }
    Ok(())
}

fn estimate_backup_payload(
    source_root: &Path,
    relative_directory: &Path,
    options: BackupOptions,
) -> Result<(u64, usize), BackupError> {
    let source_directory = source_root.join(relative_directory);
    let mut entries = fs::read_dir(&source_directory)
        .map_err(|source| io_error(&source_directory, source))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source| io_error(&source_directory, source))?;
    entries.sort();
    let mut total_bytes = 0_u64;
    let mut files_count = 0_usize;

    for source_path in entries {
        let relative = source_path
            .strip_prefix(source_root)
            .map_err(|_| BackupError::UnsafeEntry(source_path.clone()))?;
        let name = source_path.file_name().and_then(|value| value.to_str()).unwrap_or_default();
        let depth = relative.components().count();
        if depth == 1 && matches!(name, ".nemo" | ".git" | ".cache" | "models") {
            continue;
        }
        if name == ".env" || (name.starts_with(".env.") && name != ".env.example") {
            continue;
        }

        let metadata =
            fs::symlink_metadata(&source_path).map_err(|source| io_error(&source_path, source))?;
        if metadata.file_type().is_symlink() {
            return Err(BackupError::UnsafeEntry(source_path));
        }
        if metadata.is_dir() {
            let (directory_bytes, directory_files) =
                estimate_backup_payload(source_root, relative, options)?;
            total_bytes = total_bytes.checked_add(directory_bytes).ok_or_else(|| {
                BackupError::InvalidManifest("taille estimée hors limites".to_owned())
            })?;
            files_count = files_count.checked_add(directory_files).ok_or_else(|| {
                BackupError::InvalidManifest("nombre de fichiers estimé hors limites".to_owned())
            })?;
            continue;
        }
        if !metadata.is_file() {
            return Err(BackupError::UnsafeEntry(source_path));
        }
        if is_partial_file(&source_path) {
            return Err(BackupError::IncompleteFile(source_path));
        }
        if options.exclude_media && is_media_file(relative) {
            continue;
        }
        total_bytes = total_bytes.checked_add(metadata.len()).ok_or_else(|| {
            BackupError::InvalidManifest("taille estimée hors limites".to_owned())
        })?;
        files_count = files_count.checked_add(1).ok_or_else(|| {
            BackupError::InvalidManifest("nombre de fichiers estimé hors limites".to_owned())
        })?;
    }

    Ok((total_bytes, files_count))
}

fn optional_file_size(path: &Path) -> Result<u64, BackupError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            Ok(metadata.len())
        }
        Ok(_) => Err(BackupError::UnsafeEntry(path.to_path_buf())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(source) => Err(io_error(path, source)),
    }
}

fn estimated_space_with_overhead(bytes: u64, files_count: usize) -> Result<u64, BackupError> {
    let file_overhead = u64::try_from(files_count)
        .ok()
        .and_then(|count| count.checked_mul(SPACE_ESTIMATE_PER_FILE_OVERHEAD_BYTES))
        .ok_or_else(|| BackupError::InvalidManifest("espace estimé hors limites".to_owned()))?;
    let margin = bytes
        .checked_mul(SPACE_ESTIMATE_MARGIN_PERCENT)
        .map(|value| value / 100)
        .ok_or_else(|| BackupError::InvalidManifest("espace estimé hors limites".to_owned()))?;
    bytes
        .checked_add(file_overhead)
        .and_then(|value| value.checked_add(margin))
        .ok_or_else(|| BackupError::InvalidManifest("espace estimé hors limites".to_owned()))
}

fn copy_and_fingerprint(
    source: &Path,
    destination: &Path,
    relative: &Path,
) -> Result<BackupFileEntry, BackupError> {
    let before = fs::metadata(source).map_err(|error| io_error(source, error))?;
    let parent =
        destination.parent().ok_or_else(|| BackupError::UnsafeEntry(destination.to_path_buf()))?;
    fs::create_dir_all(parent).map_err(|error| io_error(parent, error))?;

    let result = (|| {
        let mut input = File::open(source).map_err(|error| io_error(source, error))?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)
            .map_err(|error| io_error(destination, error))?;
        let mut hasher = Sha256::new();
        let mut size_bytes = 0_u64;
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let count = input.read(&mut buffer).map_err(|error| io_error(source, error))?;
            if count == 0 {
                break;
            }
            output.write_all(&buffer[..count]).map_err(|error| io_error(destination, error))?;
            hasher.update(&buffer[..count]);
            size_bytes = size_bytes.checked_add(count as u64).ok_or_else(|| {
                BackupError::InvalidManifest("taille de fichier hors limites".to_owned())
            })?;
        }
        output.sync_all().map_err(|error| io_error(destination, error))?;
        let after = fs::metadata(source).map_err(|error| io_error(source, error))?;
        if before.len() != after.len()
            || before.modified().ok() != after.modified().ok()
            || size_bytes != before.len()
        {
            return Err(BackupError::SourceChanged(source.to_path_buf()));
        }
        Ok(BackupFileEntry {
            path: manifest_path(relative)?,
            size_bytes,
            sha256: hex::encode(hasher.finalize()),
        })
    })();

    if result.is_err() {
        let _ = fs::remove_file(destination);
    }
    result
}

fn fingerprint_entry(path: &Path, relative: &str) -> Result<BackupFileEntry, BackupError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| io_error(path, source))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(BackupError::UnsafeEntry(path.to_path_buf()));
    }
    let mut file = File::open(path).map_err(|source| io_error(path, source))?;
    let mut hasher = Sha256::new();
    let mut size_bytes = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).map_err(|source| io_error(path, source))?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
        size_bytes = size_bytes.checked_add(count as u64).ok_or_else(|| {
            BackupError::InvalidManifest("taille de fichier hors limites".to_owned())
        })?;
    }
    Ok(BackupFileEntry {
        path: relative.to_owned(),
        size_bytes,
        sha256: hex::encode(hasher.finalize()),
    })
}

fn collect_payload_files(root: &Path) -> Result<BTreeSet<PathBuf>, BackupError> {
    let mut files = BTreeSet::new();
    collect_payload_directory(root, root, &mut files)?;
    Ok(files)
}

fn collect_payload_directory(
    root: &Path,
    directory: &Path,
    files: &mut BTreeSet<PathBuf>,
) -> Result<(), BackupError> {
    let mut entries = fs::read_dir(directory)
        .map_err(|source| io_error(directory, source))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source| io_error(directory, source))?;
    entries.sort();
    for path in entries {
        let metadata = fs::symlink_metadata(&path).map_err(|source| io_error(&path, source))?;
        if metadata.file_type().is_symlink() {
            return Err(BackupError::UnsafeEntry(path));
        }
        if metadata.is_dir() {
            collect_payload_directory(root, &path, files)?;
        } else if metadata.is_file() {
            let relative =
                path.strip_prefix(root).map_err(|_| BackupError::UnsafeEntry(path.clone()))?;
            if is_partial_file(&path) {
                return Err(BackupError::IncompleteFile(path));
            }
            files.insert(relative.to_path_buf());
        } else {
            return Err(BackupError::UnsafeEntry(path));
        }
    }
    Ok(())
}

fn parse_manifest_path(value: &str) -> Result<PathBuf, BackupError> {
    if value.is_empty() || value.contains('\\') || value.starts_with('/') {
        return Err(BackupError::InvalidManifest(format!("chemin dangereux : {value}")));
    }
    let path = Path::new(value);
    if path.components().any(|component| !matches!(component, Component::Normal(_))) {
        return Err(BackupError::InvalidManifest(format!("chemin dangereux : {value}")));
    }
    Ok(path.to_path_buf())
}

fn manifest_path(path: &Path) -> Result<String, BackupError> {
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => parts
                .push(part.to_str().ok_or_else(|| BackupError::UnsafeEntry(path.to_path_buf()))?),
            _ => return Err(BackupError::UnsafeEntry(path.to_path_buf())),
        }
    }
    if parts.is_empty() {
        return Err(BackupError::UnsafeEntry(path.to_path_buf()));
    }
    Ok(parts.join("/"))
}

fn is_partial_file(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.ends_with(".partial"))
}

fn is_media_file(path: &Path) -> bool {
    let components = path.components().filter_map(|part| part.as_os_str().to_str());
    let parts = components.collect::<Vec<_>>();
    if parts.windows(2).any(|pair| pair.len() == 2 && pair[0] == "derived" && pair[1] == "audio") {
        return true;
    }
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    if name.starts_with("original.") {
        return true;
    }
    let extension = path.extension().and_then(|value| value.to_str()).unwrap_or_default();
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "aac"
            | "aiff"
            | "alac"
            | "avi"
            | "bmp"
            | "flac"
            | "gif"
            | "jpeg"
            | "jpg"
            | "m4a"
            | "mkv"
            | "mov"
            | "mp3"
            | "mp4"
            | "ogg"
            | "opus"
            | "pdf"
            | "png"
            | "tif"
            | "tiff"
            | "wav"
            | "webm"
            | "webp"
            | "wma"
    )
}

fn write_manifest(backup_root: &Path, manifest: &BackupManifest) -> Result<(), BackupError> {
    let destination = backup_root.join(MANIFEST_FILE);
    let temporary = backup_root.join(format!(".{MANIFEST_FILE}.partial"));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|source| io_error(&temporary, source))?;
        serde_json::to_writer_pretty(&mut file, manifest)?;
        file.write_all(b"\n").map_err(|source| io_error(&temporary, source))?;
        file.sync_all().map_err(|source| io_error(&temporary, source))?;
        fs::rename(&temporary, &destination).map_err(|source| io_error(&destination, source))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn io_error(path: &Path, source: std::io::Error) -> BackupError {
    BackupError::Io { path: path.to_path_buf(), source }
}
