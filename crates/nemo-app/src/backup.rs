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

const MANIFEST_FILE: &str = "manifest.json";
const MANIFEST_FORMAT_VERSION: u32 = 1;
const DATABASE_RELATIVE_PATH: &str = ".nemo/state.sqlite3";
const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
const SPACE_ESTIMATE_MARGIN_PERCENT: u64 = 5;
const SPACE_ESTIMATE_PER_FILE_OVERHEAD_BYTES: u64 = 4 * 1024;

/// Options de la sauvegarde d'un vault.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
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

/// Crée une image complète du vault, en sauvegardant SQLite via son API Backup.
pub(crate) fn create_backup(
    vault: &Vault,
    store: &SqliteStore,
    options: BackupOptions,
    active_jobs: &[String],
) -> Result<BackupSummary, BackupError> {
    if !active_jobs.is_empty() {
        return Err(BackupError::ActiveJobs(active_jobs.join(", ")));
    }

    let internal_directory = vault.root().join(".nemo");
    let internal_metadata = fs::symlink_metadata(&internal_directory)
        .map_err(|source| io_error(&internal_directory, source))?;
    if !internal_metadata.is_dir() || internal_metadata.file_type().is_symlink() {
        return Err(BackupError::UnsafeEntry(internal_directory));
    }
    let database_source = vault.database_path();
    let database_metadata = fs::symlink_metadata(&database_source)
        .map_err(|source| io_error(&database_source, source))?;
    if !database_metadata.is_file() || database_metadata.file_type().is_symlink() {
        return Err(BackupError::UnsafeEntry(database_source));
    }

    let (payload_bytes, payload_files) =
        estimate_backup_payload(vault.root(), Path::new(""), options)?;
    let database_wal = vault.root().join(".nemo/state.sqlite3-wal");
    let database_bytes = database_metadata
        .len()
        .checked_add(optional_file_size(&database_wal)?)
        .ok_or_else(|| BackupError::InvalidManifest("taille estimée hors limites".to_owned()))?;
    let estimated_bytes = payload_bytes
        .checked_add(database_bytes)
        .ok_or_else(|| BackupError::InvalidManifest("taille estimée hors limites".to_owned()))?;
    let total_files = payload_files.checked_add(1).ok_or_else(|| {
        BackupError::InvalidManifest("nombre de fichiers estimé hors limites".to_owned())
    })?;
    let required_space = estimated_space_with_overhead(estimated_bytes, total_files)?;
    vault.ensure_available_space(required_space)?;

    let backups_directory = internal_directory.join("backups");
    match fs::symlink_metadata(&backups_directory) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
        Ok(_) => return Err(BackupError::UnsafeEntry(backups_directory)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(&backups_directory)
                .map_err(|source| io_error(&backups_directory, source))?;
        }
        Err(source) => return Err(io_error(&backups_directory, source)),
    }

    let backup_id = Uuid::now_v7().to_string();
    let backup_root = backups_directory.join(&backup_id);
    fs::create_dir(&backup_root).map_err(|source| io_error(&backup_root, source))?;

    let result = (|| {
        let payload_root = backup_root.join("payload");
        fs::create_dir(&payload_root).map_err(|source| io_error(&payload_root, source))?;

        let mut files = Vec::new();
        let mut excluded_media_count = 0_usize;
        copy_directory(
            vault.root(),
            Path::new(""),
            &payload_root,
            options,
            &mut files,
            &mut excluded_media_count,
        )?;

        let database_destination = payload_root.join(DATABASE_RELATIVE_PATH);
        store.backup_to(&database_destination)?;
        files.push(fingerprint_entry(&database_destination, DATABASE_RELATIVE_PATH)?);
        files.sort_by(|left, right| left.path.cmp(&right.path));

        let total_bytes = files.iter().try_fold(0_u64, |total, file| {
            total.checked_add(file.size_bytes).ok_or_else(|| {
                BackupError::InvalidManifest("taille totale hors limites".to_owned())
            })
        })?;

        let created_at = Utc::now();
        let manifest = BackupManifest {
            format_version: MANIFEST_FORMAT_VERSION,
            backup_id: backup_id.clone(),
            vault_id: vault.config().vault_id.clone(),
            created_at,
            media_included: !options.exclude_media,
            excluded_media_count,
            total_bytes,
            files: files.clone(),
        };
        write_manifest(&backup_root, &manifest)?;

        Ok(BackupSummary {
            backup_id: backup_id.clone(),
            path: backup_root.clone(),
            created_at,
            files_count: files.len(),
            excluded_media_count,
            total_bytes,
            media_included: !options.exclude_media,
        })
    })();

    if result.is_err() {
        let _ = fs::remove_dir_all(&backup_root);
    }
    result
}

/// Liste les snapshots sans recalculer les empreintes de leurs payloads.
pub(crate) fn list_backups(vault: &Vault) -> Result<Vec<BackupListEntry>, BackupError> {
    let internal_directory = vault.root().join(".nemo");
    let internal_metadata = fs::symlink_metadata(&internal_directory)
        .map_err(|source| io_error(&internal_directory, source))?;
    if !internal_metadata.is_dir() || internal_metadata.file_type().is_symlink() {
        return Err(BackupError::UnsafeEntry(internal_directory));
    }
    let backups_directory = internal_directory.join("backups");
    let directory_metadata = match fs::symlink_metadata(&backups_directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(io_error(&backups_directory, source)),
    };
    if !directory_metadata.is_dir() || directory_metadata.file_type().is_symlink() {
        return Err(BackupError::UnsafeEntry(backups_directory));
    }

    let mut paths = fs::read_dir(&backups_directory)
        .map_err(|source| io_error(&backups_directory, source))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source| io_error(&backups_directory, source))?;
    paths.sort();

    let mut backups = Vec::new();
    for path in paths {
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        let metadata = fs::symlink_metadata(&path).map_err(|source| io_error(&path, source))?;
        if metadata.file_type().is_symlink() {
            backups.push(BackupListEntry {
                backup_id: name.to_owned(),
                path,
                created_at: None,
                files_count: None,
                total_bytes: None,
                media_included: None,
                manifest_status: BackupManifestStatus::Unsafe,
                issue: Some("entrée symbolique refusée".to_owned()),
            });
            continue;
        }
        if !metadata.is_dir() {
            continue;
        }

        match read_backup_manifest(&path) {
            Ok(manifest) => backups.push(BackupListEntry {
                backup_id: manifest.backup_id,
                path,
                created_at: Some(manifest.created_at),
                files_count: Some(manifest.files.len()),
                total_bytes: Some(manifest.total_bytes),
                media_included: Some(manifest.media_included),
                manifest_status: BackupManifestStatus::Valid,
                issue: None,
            }),
            Err(error) => backups.push(BackupListEntry {
                backup_id: name.to_owned(),
                path,
                created_at: None,
                files_count: None,
                total_bytes: None,
                media_included: None,
                manifest_status: if matches!(&error, BackupError::UnsafeEntry(_)) {
                    BackupManifestStatus::Unsafe
                } else {
                    BackupManifestStatus::Invalid
                },
                issue: Some(error.to_string()),
            }),
        }
    }

    backups.sort_by(|left, right| match (&left.created_at, &right.created_at) {
        (Some(left_time), Some(right_time)) => {
            right_time.cmp(left_time).then_with(|| right.backup_id.cmp(&left.backup_id))
        }
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => right.backup_id.cmp(&left.backup_id),
    });
    Ok(backups)
}

/// Résout une référence UUID complète ou un préfixe non ambigu dans le catalogue du vault.
pub(crate) fn resolve_backup_reference(
    vault: &Vault,
    reference: &str,
) -> Result<PathBuf, BackupError> {
    let normalized = reference.trim().to_ascii_lowercase();
    if !(8..=36).contains(&normalized.len())
        || !normalized.bytes().all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
        || normalized.starts_with('-')
        || normalized.ends_with('-')
    {
        return Err(BackupError::InvalidReference(reference.to_owned()));
    }

    let internal_directory = vault.root().join(".nemo");
    let internal_metadata = fs::symlink_metadata(&internal_directory)
        .map_err(|source| io_error(&internal_directory, source))?;
    if !internal_metadata.is_dir() || internal_metadata.file_type().is_symlink() {
        return Err(BackupError::UnsafeEntry(internal_directory));
    }
    let backups_directory = internal_directory.join("backups");
    let directory_metadata = match fs::symlink_metadata(&backups_directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(BackupError::BackupNotFound(reference.to_owned()));
        }
        Err(source) => return Err(io_error(&backups_directory, source)),
    };
    if !directory_metadata.is_dir() || directory_metadata.file_type().is_symlink() {
        return Err(BackupError::UnsafeEntry(backups_directory));
    }

    let mut matches = Vec::new();
    for entry in
        fs::read_dir(&backups_directory).map_err(|source| io_error(&backups_directory, source))?
    {
        let path = entry.map_err(|source| io_error(&backups_directory, source))?.path();
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        let metadata = fs::symlink_metadata(&path).map_err(|source| io_error(&path, source))?;
        if metadata.is_dir()
            && !metadata.file_type().is_symlink()
            && name.to_ascii_lowercase().starts_with(&normalized)
        {
            matches.push((name.to_owned(), path));
        }
    }
    match matches.len() {
        0 => Err(BackupError::BackupNotFound(reference.to_owned())),
        1 => Ok(matches.remove(0).1),
        _ => Err(BackupError::AmbiguousReference {
            reference: reference.to_owned(),
            matches: matches.into_iter().map(|(name, _)| name).collect::<Vec<_>>().join(", "),
        }),
    }
}

/// Vérifie chaque fichier, sa taille, son SHA-256 et l'inventaire complet du payload.
pub(crate) fn verify_backup(path: impl AsRef<Path>) -> Result<BackupVerification, BackupError> {
    let backup_root = path.as_ref();
    let manifest = read_backup_manifest(backup_root)?;
    let payload_root = backup_root.join("payload");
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

    let actual_files = collect_payload_files(&payload_root)?;
    if actual_files != expected {
        return Err(BackupError::InvalidManifest(
            "l'inventaire du payload diffère du manifest".to_owned(),
        ));
    }

    Ok(BackupVerification {
        backup_id: manifest.backup_id,
        files_checked: manifest.files.len(),
        total_bytes: manifest.total_bytes,
        database_present: true,
    })
}

/// Prévalide ou restaure un snapshot vers un nouveau dossier, sans écraser une destination.
pub(crate) fn restore_backup(
    backup_path: impl AsRef<Path>,
    destination: impl AsRef<Path>,
    dry_run: bool,
) -> Result<BackupRestoreReport, BackupError> {
    let backup_root = backup_path.as_ref();
    let _verification = verify_backup(backup_root)?;
    let manifest = read_backup_manifest(backup_root)?;
    const RESTORE_MARKER: &str = ".nemo-restore-in-progress";
    if manifest.files.iter().any(|entry| entry.path == RESTORE_MARKER) {
        return Err(BackupError::ReservedRestoreEntry(PathBuf::from(RESTORE_MARKER)));
    }

    let payload_root = backup_root.join("payload");
    let source_vault = Vault::open(&payload_root)?;
    if source_vault.config().vault_id != manifest.vault_id {
        return Err(BackupError::VaultIdentityMismatch);
    }
    let destination = validate_restore_destination(destination.as_ref(), backup_root)?;
    let (migration_version, reindexed_documents) =
        validate_database_in_temporary_directory(&payload_root.join(DATABASE_RELATIVE_PATH))?;

    if dry_run {
        return Ok(BackupRestoreReport {
            backup_id: manifest.backup_id,
            source_path: backup_root.to_path_buf(),
            destination,
            dry_run: true,
            files_count: manifest.files.len(),
            total_bytes: manifest.total_bytes,
            media_included: manifest.media_included,
            database_migration_version: migration_version,
            search_documents_reindexed: reindexed_documents,
        });
    }

    let destination_parent = destination
        .parent()
        .ok_or_else(|| BackupError::InvalidDestinationParent(destination.clone()))?;
    let required_space = estimated_space_with_overhead(manifest.total_bytes, manifest.files.len())?;
    Vault::ensure_available_space_at(destination_parent, required_space)?;

    // create_dir réserve la destination atomiquement et refuse tout chemin préexistant.
    fs::create_dir(&destination).map_err(|source| {
        if source.kind() == std::io::ErrorKind::AlreadyExists {
            BackupError::DestinationExists(destination.clone())
        } else {
            io_error(&destination, source)
        }
    })?;

    let restore_result = (|| {
        // Le marqueur empêche NemoApp::open d'accepter un dossier si le processus est
        // interrompu au milieu de la copie ou des migrations.
        let marker_path = destination.join(RESTORE_MARKER);
        let mut marker = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker_path)
            .map_err(|source| io_error(&marker_path, source))?;
        marker
            .write_all(manifest.backup_id.as_bytes())
            .map_err(|source| io_error(&marker_path, source))?;
        marker.sync_all().map_err(|source| io_error(&marker_path, source))?;
        drop(marker);

        copy_restore_directory(&payload_root, Path::new(""), &destination)?;
        verify_payload_tree(&destination, &manifest)?;

        let database_path = destination.join(DATABASE_RELATIVE_PATH);
        let (final_migration_version, final_reindexed_documents) =
            migrate_and_rebuild_database(&database_path)?;
        let marker_metadata =
            fs::symlink_metadata(&marker_path).map_err(|source| io_error(&marker_path, source))?;
        if !marker_metadata.is_file() || marker_metadata.file_type().is_symlink() {
            return Err(BackupError::UnsafeEntry(marker_path));
        }
        let marker_contents =
            fs::read_to_string(&marker_path).map_err(|source| io_error(&marker_path, source))?;
        if marker_contents != manifest.backup_id {
            return Err(BackupError::InvalidManifest(
                "le marqueur de restauration a été modifié pendant l'opération".to_owned(),
            ));
        }
        fs::remove_file(&marker_path).map_err(|source| io_error(&marker_path, source))?;

        // Réouverture depuis le chemin final : on valide aussi la disposition publiée.
        let final_vault = Vault::open(&destination)?;
        if final_vault.config().vault_id != manifest.vault_id {
            return Err(BackupError::VaultIdentityMismatch);
        }
        let final_store = SqliteStore::open(final_vault.database_path())?;
        ensure_database_health(&final_store)?;
        drop(final_store);

        Ok(BackupRestoreReport {
            backup_id: manifest.backup_id.clone(),
            source_path: backup_root.to_path_buf(),
            destination: destination.clone(),
            dry_run: false,
            files_count: manifest.files.len(),
            total_bytes: manifest.total_bytes,
            media_included: manifest.media_included,
            database_migration_version: final_migration_version,
            search_documents_reindexed: final_reindexed_documents,
        })
    })();

    if restore_result.is_err() {
        // Ce dossier a été créé par cette invocation : aucun contenu antérieur n'est supprimé.
        let _ = fs::remove_dir_all(&destination);
    }
    restore_result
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

#[cfg(test)]
mod tests {
    use super::{BackupError, BackupOptions, create_backup, verify_backup};
    use chrono::NaiveDate;
    use nemo_core::{AcademicRepository, SearchRepository};
    use nemo_domain::AcademicYear;
    use nemo_store::SqliteStore;
    use nemo_vault::Vault;
    use std::fs;

    fn fixture() -> Result<(tempfile::TempDir, Vault, SqliteStore), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "Africa/Porto-Novo")?;
        let store = SqliteStore::open(vault.database_path())?;
        let year = AcademicYear::new(
            "2026-2027",
            Some(NaiveDate::from_ymd_opt(2026, 9, 1).ok_or("date invalide")?),
            Some(NaiveDate::from_ymd_opt(2027, 7, 31).ok_or("date invalide")?),
            "Africa/Porto-Novo",
        )?;
        store.create_year(&year)?;
        Ok((directory, vault, store))
    }

    #[test]
    fn backup_space_estimate_accounts_for_file_overhead_and_safety_margin() {
        assert_eq!(super::estimated_space_with_overhead(100, 2).ok(), Some(8_297));
        assert!(super::estimated_space_with_overhead(u64::MAX, 1).is_err());
    }

    #[test]
    fn full_backup_contains_sqlite_and_all_vault_resources()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_directory, vault, store) = fixture()?;
        fs::create_dir_all(
            vault.root().join("academic-years/2026-2027/courses/course/materials/one"),
        )?;
        fs::write(
            vault.root().join("academic-years/2026-2027/courses/course/materials/one/original.pdf"),
            b"PDF source",
        )?;
        fs::write(
            vault.root().join("academic-years/2026-2027/courses/course/notes.md"),
            b"Notes approuvees",
        )?;

        let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
        let payload = summary.path.join("payload");
        assert!(payload.join("nemo-vault.toml").is_file());
        assert_eq!(
            fs::read(
                payload.join("academic-years/2026-2027/courses/course/materials/one/original.pdf")
            )?,
            b"PDF source"
        );
        assert_eq!(
            fs::read(payload.join("academic-years/2026-2027/courses/course/notes.md"))?,
            b"Notes approuvees"
        );

        let verification = verify_backup(&summary.path)?;
        assert_eq!(verification.files_checked, summary.files_count);
        let restored_store = SqliteStore::open(payload.join(".nemo/state.sqlite3"))?;
        let years = restored_store.list_years()?;
        assert_eq!(years.len(), 1);
        assert_eq!(years[0].label, "2026-2027");

        assert!(verification.database_present);
        assert_eq!(verification.backup_id, summary.backup_id);
        Ok(())
    }

    #[test]
    fn exclude_media_keeps_text_and_omits_originals_and_audio_derivations()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_directory, vault, store) = fixture()?;
        let material = vault.root().join("academic-years/year/courses/course/materials/one");
        fs::create_dir_all(material.join("derived/audio"))?;
        fs::create_dir_all(material.join("extracted"))?;
        fs::write(material.join("original.pdf"), b"PDF")?;
        fs::write(material.join("derived/audio/normalized.wav"), b"WAV")?;
        fs::write(material.join("extracted/content.md"), b"Texte extrait")?;
        fs::write(vault.root().join("notes.md"), b"Notes")?;

        let summary = create_backup(&vault, &store, BackupOptions { exclude_media: true }, &[])?;
        let payload = summary.path.join("payload");
        assert!(
            !payload.join("academic-years/year/courses/course/materials/one/original.pdf").exists()
        );
        assert!(
            !payload
                .join(
                    "academic-years/year/courses/course/materials/one/derived/audio/normalized.wav"
                )
                .exists()
        );
        assert_eq!(
            fs::read(
                payload
                    .join("academic-years/year/courses/course/materials/one/extracted/content.md")
            )?,
            b"Texte extrait"
        );
        assert_eq!(fs::read(payload.join("notes.md"))?, b"Notes");
        assert_eq!(summary.excluded_media_count, 2);
        assert!(!summary.media_included);
        verify_backup(&summary.path)?;
        Ok(())
    }

    #[test]
    fn backup_refuses_active_jobs_before_creating_a_snapshot()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_directory, vault, store) = fixture()?;
        let error =
            create_backup(&vault, &store, BackupOptions::default(), &["job-123".to_owned()]);
        assert!(matches!(error, Err(BackupError::ActiveJobs(_))));
        assert!(!vault.root().join(".nemo/backups").exists());
        Ok(())
    }

    #[test]
    fn backup_refuses_partial_files_and_cleans_the_incomplete_snapshot()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_directory, vault, store) = fixture()?;
        fs::write(vault.root().join("audio.capture.partial"), b"partial")?;
        assert!(matches!(
            create_backup(&vault, &store, BackupOptions::default(), &[]),
            Err(BackupError::IncompleteFile(_))
        ));
        let backups = vault.root().join(".nemo/backups");
        assert!(!backups.exists());
        Ok(())
    }

    #[test]
    fn verification_detects_tampering_and_unlisted_files() -> Result<(), Box<dyn std::error::Error>>
    {
        let (_directory, vault, store) = fixture()?;
        fs::write(vault.root().join("notes.md"), b"Notes originales")?;
        let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
        let payload_file = summary.path.join("payload/notes.md");
        fs::write(&payload_file, b"Notes modifiees")?;
        assert!(matches!(verify_backup(&summary.path), Err(BackupError::IntegrityMismatch(_))));

        fs::write(&payload_file, b"Notes originales")?;
        fs::write(summary.path.join("payload/extra.txt"), b"extra")?;
        assert!(matches!(verify_backup(&summary.path), Err(BackupError::InvalidManifest(_))));
        Ok(())
    }

    #[test]
    fn verification_rejects_unlisted_entries_outside_the_payload()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_directory, vault, store) = fixture()?;
        let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
        fs::write(summary.path.join("unexpected.txt"), b"not covered by manifest")?;
        assert!(matches!(verify_backup(&summary.path), Err(BackupError::InvalidManifest(_))));
        Ok(())
    }

    #[test]
    fn manifest_paths_reject_traversal_absolute_and_platform_separators() {
        assert!(super::parse_manifest_path("../outside").is_err());
        assert!(super::parse_manifest_path("/etc/passwd").is_err());
        assert!(super::parse_manifest_path("C:\\windows\\system.ini").is_err());
        assert_eq!(
            super::parse_manifest_path(".nemo/state.sqlite3").ok(),
            Some(std::path::PathBuf::from(".nemo/state.sqlite3"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn backup_refuses_a_symlinked_backup_destination() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;
        let (directory, vault, store) = fixture()?;
        let outside = directory.path().join("outside-backups");
        fs::create_dir(&outside)?;
        symlink(&outside, vault.root().join(".nemo/backups"))?;
        assert!(matches!(
            create_backup(&vault, &store, BackupOptions::default(), &[]),
            Err(BackupError::UnsafeEntry(_))
        ));
        assert!(fs::read_dir(outside)?.next().is_none());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn backup_refuses_symlinks_in_the_vault() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;
        let (_directory, vault, store) = fixture()?;
        let outside = vault.root().parent().ok_or("parent absent")?.join("outside.txt");
        fs::write(&outside, b"outside")?;
        symlink(&outside, vault.root().join("linked.txt"))?;
        assert!(matches!(
            create_backup(&vault, &store, BackupOptions::default(), &[]),
            Err(BackupError::UnsafeEntry(_))
        ));
        Ok(())
    }

    #[test]
    fn backup_catalogue_lists_manifests_without_claiming_payload_integrity()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::{BackupManifestStatus, list_backups};

        let (_directory, vault, store) = fixture()?;
        fs::write(vault.root().join("notes.md"), b"Notes")?;
        let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
        fs::write(summary.path.join("payload/notes.md"), "altération".as_bytes())?;

        let entries = list_backups(&vault)?;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].backup_id, summary.backup_id);
        assert_eq!(entries[0].manifest_status, BackupManifestStatus::Valid);
        assert_eq!(entries[0].files_count, Some(summary.files_count));
        assert!(entries[0].issue.is_none());
        assert!(matches!(verify_backup(&summary.path), Err(BackupError::IntegrityMismatch(_))));
        Ok(())
    }

    #[test]
    fn backup_catalogue_keeps_invalid_manifests_visible() -> Result<(), Box<dyn std::error::Error>>
    {
        use super::{BackupManifestStatus, list_backups};

        let (_directory, vault, store) = fixture()?;
        let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
        fs::write(summary.path.join("manifest.json"), b"not-json")?;

        let entries = list_backups(&vault)?;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].manifest_status, BackupManifestStatus::Invalid);
        assert!(entries[0].issue.as_deref().is_some_and(|issue| issue.contains("manifest")));
        Ok(())
    }

    #[test]
    fn backup_reference_verification_accepts_unique_prefix_and_rejects_paths()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::resolve_backup_reference;

        let (_directory, vault, store) = fixture()?;
        let summary = create_backup(&vault, &store, BackupOptions::default(), &[])?;
        let prefix = &summary.backup_id[..8];
        let resolved = resolve_backup_reference(&vault, prefix)?;
        assert_eq!(resolved, summary.path);
        assert_eq!(verify_backup(&resolved)?.backup_id, summary.backup_id);

        assert!(matches!(
            resolve_backup_reference(&vault, "../outside"),
            Err(BackupError::InvalidReference(_))
        ));
        assert!(matches!(
            resolve_backup_reference(&vault, "ffffffff"),
            Err(BackupError::BackupNotFound(_))
        ));
        Ok(())
    }

    #[test]
    fn backup_reference_rejects_ambiguous_prefixes() -> Result<(), Box<dyn std::error::Error>> {
        use super::{BackupError, resolve_backup_reference};

        let (_directory, vault, _store) = fixture()?;
        let backups = vault.root().join(".nemo/backups");
        fs::create_dir(&backups)?;
        let first = "12345678-0000-7000-8000-000000000001";
        let second = "12345678-0000-7000-8000-000000000002";
        fs::create_dir(backups.join(first))?;
        fs::create_dir(backups.join(second))?;

        assert!(matches!(
            resolve_backup_reference(&vault, "12345678"),
            Err(BackupError::AmbiguousReference { .. })
        ));
        Ok(())
    }

    #[test]
    fn backup_catalogue_sorts_snapshots_by_manifest_date_descending()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::list_backups;

        let (_directory, vault, store) = fixture()?;
        let older = create_backup(&vault, &store, BackupOptions::default(), &[])?;
        let newer = create_backup(&vault, &store, BackupOptions::default(), &[])?;

        for (path, timestamp) in [
            (older.path.join("manifest.json"), "2026-01-01T00:00:00Z"),
            (newer.path.join("manifest.json"), "2026-02-01T00:00:00Z"),
        ] {
            let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
            manifest["created_at"] = serde_json::Value::String(timestamp.to_owned());
            fs::write(path, serde_json::to_vec_pretty(&manifest)?)?;
        }

        let entries = list_backups(&vault)?;
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].backup_id, newer.backup_id);
        assert_eq!(entries[1].backup_id, older.backup_id);
        Ok(())
    }

    #[test]
    fn backup_catalogue_returns_empty_when_no_snapshot_exists()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::list_backups;

        let (_directory, vault, _store) = fixture()?;
        assert!(list_backups(&vault)?.is_empty());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn backup_catalogue_marks_symlinked_snapshots_unsafe_without_following_them()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::{BackupManifestStatus, list_backups};
        use std::os::unix::fs::symlink;

        let (directory, vault, _store) = fixture()?;
        let backups = vault.root().join(".nemo/backups");
        fs::create_dir(&backups)?;
        let outside = directory.path().join("outside-snapshot");
        fs::create_dir(&outside)?;
        fs::write(outside.join("secret.txt"), b"secret")?;
        symlink(&outside, backups.join("linked-backup"))?;

        let entries = list_backups(&vault)?;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].manifest_status, BackupManifestStatus::Unsafe);
        assert_eq!(fs::read(outside.join("secret.txt"))?, b"secret");
        Ok(())
    }

    #[test]
    fn restore_dry_run_validates_snapshot_without_creating_destination()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::restore_backup;

        let (directory, vault, store) = fixture()?;
        store.index_document(
            "note",
            "note-1",
            "Notes de restauration",
            "contenu restaurationunique",
        )?;
        fs::write(vault.root().join("notes.md"), b"document restaure")?;
        let snapshot = create_backup(&vault, &store, BackupOptions::default(), &[])?;
        let destination = directory.path().join("restore-dry-run");

        let report = restore_backup(&snapshot.path, &destination, true)?;
        assert!(report.dry_run);
        assert_eq!(report.backup_id, snapshot.backup_id);
        assert!(report.search_documents_reindexed >= 1);
        assert!(!destination.exists());
        assert!(snapshot.path.join("payload/notes.md").is_file());
        Ok(())
    }

    #[test]
    fn restore_copies_vault_migrates_sqlite_and_rebuilds_fts_index()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::restore_backup;
        use nemo_vault::Vault as RestoredVault;

        let (directory, vault, store) = fixture()?;
        store.index_document(
            "note",
            "note-restore-1",
            "Titre restauré",
            "terme restaurationunique",
        )?;
        fs::create_dir_all(vault.root().join("academic-years/2026-2027/courses/course"))?;
        fs::write(
            vault.root().join("academic-years/2026-2027/courses/course/notes.md"),
            "Cours à restaurer".as_bytes(),
        )?;
        let snapshot = create_backup(&vault, &store, BackupOptions::default(), &[])?;
        let destination = directory.path().join("restored-vault");

        let report = restore_backup(&snapshot.path, &destination, false)?;
        assert!(!report.dry_run);
        assert_eq!(report.backup_id, snapshot.backup_id);
        assert!(destination.join("nemo-vault.toml").is_file());
        assert_eq!(
            fs::read(destination.join("academic-years/2026-2027/courses/course/notes.md"))?,
            "Cours à restaurer".as_bytes()
        );
        assert!(!destination.join(".nemo-restore-in-progress").exists());

        let restored_vault = RestoredVault::open(&destination)?;
        let restored_store = SqliteStore::open(restored_vault.database_path())?;
        let years = restored_store.list_years()?;
        assert_eq!(years.len(), 1);
        let hits = restored_store.search_documents("restaurationunique", 10)?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "note-restore-1");
        assert_eq!(restored_store.integrity_check()?, "ok");
        assert_eq!(restored_store.foreign_key_violations()?, 0);
        Ok(())
    }

    #[test]
    fn restore_refuses_existing_destination_without_modifying_it()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::{BackupError, restore_backup};

        let (directory, vault, store) = fixture()?;
        let snapshot = create_backup(&vault, &store, BackupOptions::default(), &[])?;
        let destination = directory.path().join("already-exists");
        fs::create_dir(&destination)?;
        fs::write(destination.join("sentinel.txt"), b"keep this")?;

        assert!(matches!(
            restore_backup(&snapshot.path, &destination, false),
            Err(BackupError::DestinationExists(_))
        ));
        assert_eq!(fs::read(destination.join("sentinel.txt"))?, b"keep this");
        Ok(())
    }

    #[test]
    fn restore_refuses_corrupted_payload_before_creating_destination()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::{BackupError, restore_backup};

        let (directory, vault, store) = fixture()?;
        fs::write(vault.root().join("notes.md"), b"original")?;
        let snapshot = create_backup(&vault, &store, BackupOptions::default(), &[])?;
        fs::write(snapshot.path.join("payload/notes.md"), b"tampered")?;
        let destination = directory.path().join("must-not-exist");

        assert!(matches!(
            restore_backup(&snapshot.path, &destination, false),
            Err(BackupError::IntegrityMismatch(_))
        ));
        assert!(!destination.exists());
        Ok(())
    }

    #[test]
    fn restore_rejects_sqlite_payload_that_is_hash_consistent_but_not_a_database()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::restore_backup;
        use sha2::{Digest, Sha256};

        let (directory, vault, store) = fixture()?;
        let snapshot = create_backup(&vault, &store, BackupOptions::default(), &[])?;
        let database = snapshot.path.join("payload/.nemo/state.sqlite3");
        fs::write(&database, b"not a sqlite database")?;
        let manifest_path = snapshot.path.join("manifest.json");
        let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(&manifest_path)?)?;
        let database_entry = manifest["files"]
            .as_array_mut()
            .ok_or("manifest files absent")?
            .iter_mut()
            .find(|entry| entry["path"] == ".nemo/state.sqlite3")
            .ok_or("entrée SQLite absente")?;
        let bytes = fs::read(&database)?;
        database_entry["size_bytes"] = serde_json::Value::from(bytes.len() as u64);
        database_entry["sha256"] = serde_json::Value::String(hex::encode(Sha256::digest(&bytes)));
        let total_bytes = manifest["files"]
            .as_array()
            .ok_or("manifest files absent")?
            .iter()
            .map(|entry| entry["size_bytes"].as_u64().unwrap_or(0))
            .sum::<u64>();
        manifest["total_bytes"] = serde_json::Value::from(total_bytes);
        fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest)?)?;

        let destination = directory.path().join("invalid-db-restore");
        assert!(restore_backup(&snapshot.path, &destination, true).is_err());
        assert!(!destination.exists());
        Ok(())
    }

    #[test]
    fn restore_rejects_manifest_vault_identity_mismatch() -> Result<(), Box<dyn std::error::Error>>
    {
        use super::{BackupError, restore_backup};

        let (directory, vault, store) = fixture()?;
        let snapshot = create_backup(&vault, &store, BackupOptions::default(), &[])?;
        let manifest_path = snapshot.path.join("manifest.json");
        let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(&manifest_path)?)?;
        manifest["vault_id"] = serde_json::Value::String("different-vault-identity".to_owned());
        fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest)?)?;

        let destination = directory.path().join("wrong-identity-restore");
        assert!(matches!(
            restore_backup(&snapshot.path, &destination, true),
            Err(BackupError::VaultIdentityMismatch)
        ));
        assert!(!destination.exists());
        Ok(())
    }

    #[test]
    fn restore_rejects_a_missing_destination_parent_without_creating_it()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::{BackupError, restore_backup};

        let (directory, vault, store) = fixture()?;
        let snapshot = create_backup(&vault, &store, BackupOptions::default(), &[])?;
        let missing_parent = directory.path().join("missing-parent");
        let destination = missing_parent.join("restored-vault");
        assert!(matches!(
            restore_backup(&snapshot.path, &destination, true),
            Err(BackupError::InvalidDestinationParent(_))
        ));
        assert!(!missing_parent.exists());
        Ok(())
    }

    #[test]
    fn restore_rejects_destination_inside_the_source_snapshot()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::{BackupError, restore_backup};

        let (_directory, vault, store) = fixture()?;
        let snapshot = create_backup(&vault, &store, BackupOptions::default(), &[])?;
        let nested_parent = snapshot.path.join("payload");
        let destination = nested_parent.join("nested-restore");
        assert!(matches!(
            restore_backup(&snapshot.path, &destination, true),
            Err(BackupError::DestinationInsideBackup(_))
        ));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn restore_refuses_symlink_destination_without_following_it()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::{BackupError, restore_backup};
        use std::os::unix::fs::symlink;

        let (directory, vault, store) = fixture()?;
        let snapshot = create_backup(&vault, &store, BackupOptions::default(), &[])?;
        let outside = directory.path().join("outside-restore");
        fs::create_dir(&outside)?;
        fs::write(outside.join("sentinel.txt"), b"untouched")?;
        let destination = directory.path().join("restore-link");
        symlink(&outside, &destination)?;

        assert!(matches!(
            restore_backup(&snapshot.path, &destination, false),
            Err(BackupError::DestinationExists(_))
        ));
        assert_eq!(fs::read(outside.join("sentinel.txt"))?, b"untouched");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn restore_refuses_symlink_in_snapshot_payload() -> Result<(), Box<dyn std::error::Error>> {
        use super::{BackupError, restore_backup};
        use std::os::unix::fs::symlink;

        let (directory, vault, store) = fixture()?;
        let snapshot = create_backup(&vault, &store, BackupOptions::default(), &[])?;
        let external = directory.path().join("external-secret.txt");
        fs::write(&external, b"secret")?;
        symlink(&external, snapshot.path.join("payload/linked.txt"))?;
        let destination = directory.path().join("symlink-payload-restore");

        assert!(matches!(
            restore_backup(&snapshot.path, &destination, true),
            Err(BackupError::UnsafeEntry(_))
        ));
        assert!(!destination.exists());
        assert_eq!(fs::read(&external)?, b"secret");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn backup_reference_never_follows_a_symlinked_snapshot()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::{BackupError, resolve_backup_reference};
        use std::os::unix::fs::symlink;

        let (directory, vault, _store) = fixture()?;
        let backups = vault.root().join(".nemo/backups");
        fs::create_dir(&backups)?;
        let outside = directory.path().join("outside-snapshot");
        fs::create_dir(&outside)?;
        let linked_id = "12345678-0000-7000-8000-000000000001";
        symlink(&outside, backups.join(linked_id))?;

        assert!(matches!(
            resolve_backup_reference(&vault, "12345678"),
            Err(BackupError::BackupNotFound(_))
        ));
        Ok(())
    }
}
