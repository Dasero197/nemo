//! Sauvegarde cohérente et vérifiable d'un vault Nemo.
#![forbid(unsafe_code)]

use nemo_fs::ReadablePath;
use std::{
    collections::BTreeSet,
    fs::{self, File},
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
mod database;
mod filesystem;
mod listing;
mod manifest;
mod restore;

#[cfg(test)]
mod tests;

pub(crate) use create::create_backup;
pub(crate) use listing::{
    list_backups, prune_backups, remove_backup, resolve_backup_reference, verify_backup,
};
pub(crate) use restore::restore_backup;

use database::{
    ensure_database_health, migrate_and_rebuild_database, missing_database_files,
    open_backup_database, validate_database_in_temporary_directory,
};
use filesystem::{
    collect_payload_files, copy_directory, copy_restore_directory, create_private_directory,
    estimate_backup_payload, estimated_space_with_overhead, fingerprint_entry, is_media_file,
    optional_file_size, parse_manifest_path, validate_restore_destination, verify_payload_tree,
};
use manifest::{read_backup_manifest, write_manifest};

const MANIFEST_FILE: &str = "manifest.json";
const MANIFEST_FORMAT_VERSION: u32 = 1;
const DATABASE_RELATIVE_PATH: &str = ".nemo/state.sqlite3";
/// Sous-dossiers de `.nemo/` contenant des données utilisateur ou des résultats
/// payants qui doivent suivre chaque sauvegarde. Les autres (`backups`, `work`,
/// `logs`, `asr-remote`, caches) restent exclus.
const BACKUP_INCLUDED_INTERNAL_DIRS: &[&str] =
    &["transcript-workspaces", "digests", "compactions", "assistance", "captures", "imports"];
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
    /// Exclut les originaux confidentiels et les dérivations audio de même nature.
    pub exclude_sensitive: bool,
}

/// Résumé public d'une sauvegarde créée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BackupSummary {
    pub backup_id: String,
    pub path: PathBuf,
    pub created_at: DateTime<Utc>,
    pub files_count: usize,
    pub excluded_media_count: usize,
    pub excluded_sensitive_count: usize,
    pub total_bytes: u64,
    pub media_included: bool,
    /// Originaux de documents actifs déjà absents du vault au moment de la sauvegarde.
    pub missing_originals: Vec<String>,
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
    /// Originaux cités par la base mais absents de la sauvegarde (perte antérieure à la copie).
    pub missing_originals: Vec<String>,
}

/// Aperçu ou résultat d'une purge de sauvegardes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BackupPruneReport {
    pub retained: Vec<String>,
    pub candidates: Vec<String>,
    pub removed: Vec<String>,
    pub retained_verified: String,
}

/// Aperçu ou résultat de la suppression d'une sauvegarde précise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BackupRemoveReport {
    pub reference: String,
    pub retained_verified: String,
    pub removed: bool,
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
    /// Originaux cités par la base mais absents de la sauvegarde, restaurés tels quels.
    pub missing_originals: Vec<String>,
}

/// Erreur de création, de vérification ou de restauration d'une sauvegarde.
#[derive(Debug, Error)]
pub enum BackupError {
    // Le champ ne s'appelle pas `source` : la cause est déjà dans le message, la
    // chaîne d'erreurs ne la répéterait pas.
    #[error("erreur de fichier `{}` : {cause}", path.readable())]
    Io { path: PathBuf, cause: std::io::Error },
    #[error(transparent)]
    Store(#[from] nemo_store::StoreError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("sauvegarde refusée : des traitements sont encore actifs ({0})")]
    ActiveJobs(String),
    #[error("une opération sur le contenu du vault est déjà en cours ; réessaie après sa fin")]
    PrivacyBusy,
    #[error("une sauvegarde est en cours de restauration ; réessaie après sa fin")]
    MaintenanceBusy,
    #[error(
        "fichier incomplet détecté : `{}` ; termine ou récupère ce traitement avant la sauvegarde ; si aucun traitement n'est en cours, c'est le reste d'un arrêt brutal. La prochaine commande Nemo le retire dès qu'il a plus d'une minute et que son auteur n'existe plus ; `nemo doctor` dit s'il en reste. Sinon, supprime ce fichier à la main", .0.readable()
    )]
    IncompleteFile(PathBuf),
    #[error(
        "entrée non prise en charge dans le vault : `{}` (lien symbolique, périphérique ou chemin dangereux) ; Nemo ne suit jamais les liens : remplace-la par le vrai fichier ou retire-la, puis relance la commande ; si c'est l'original d'un document, `nemo doctor` le signale", .0.readable()
    )]
    UnsafeEntry(PathBuf),
    #[error("le fichier source a changé pendant sa copie : `{}`", .0.readable())]
    SourceChanged(PathBuf),
    #[error(
        "sauvegarde incomplète (manifest.json absent), sans doute interrompue : supprime le dossier {}", .0.readable()
    )]
    MissingManifest(PathBuf),
    #[error("manifest de sauvegarde invalide : {0}")]
    InvalidManifest(String),
    #[error("empreinte ou taille incorrecte pour `{}`", .0.readable())]
    IntegrityMismatch(PathBuf),
    #[error(
        "référence de sauvegarde invalide : `{0}` (utilise au moins 8 caractères hexadécimaux)"
    )]
    InvalidReference(String),
    #[error("aucune sauvegarde ne correspond à la référence `{0}`")]
    BackupNotFound(String),
    #[error("référence de sauvegarde ambiguë `{reference}` : {matches}")]
    AmbiguousReference { reference: String, matches: String },
    #[error("la destination existe déjà ; la restauration ne remplace jamais un dossier : `{}`", .0.readable())]
    DestinationExists(PathBuf),
    #[error("le répertoire parent de destination doit déjà exister : `{}`", .0.readable())]
    InvalidDestinationParent(PathBuf),
    #[error("la destination ne peut pas se trouver dans la sauvegarde source : `{}`", .0.readable())]
    DestinationInsideBackup(PathBuf),
    #[error(
        "la destination `{}` se trouve dans le vault `{}` : les sauvegardes de ce vault la recopieraient en entier ; choisis un dossier hors de tout vault avec `nemo restore <sauvegarde> --to <dossier>`",
        destination.readable(),
        vault.readable()
    )]
    DestinationInsideVault { destination: PathBuf, vault: PathBuf },
    #[error(
        "la base de la sauvegarde référence {count} fichier(s) présent(s) dans le vault mais absent(s) de la copie, par exemple `{example}` : un import a sans doute eu lieu pendant la copie ; relance `nemo backup`"
    )]
    DatabaseFilesMissing { count: usize, example: String },
    #[error("l'identité du vault dans le manifest ne correspond pas à sa configuration")]
    VaultIdentityMismatch,
    #[error("la base restaurée ne passe pas les contrôles SQLite : {0}")]
    InvalidDatabase(String),
    #[error("SQLite FTS5 n'est pas disponible dans cette version de Nemo")]
    Fts5Unavailable,
    #[error("la restauration a rencontré une entrée réservée : `{}`", .0.readable())]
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
    #[serde(default)]
    excluded_sensitive_count: usize,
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

fn io_error(path: &Path, source: std::io::Error) -> BackupError {
    BackupError::Io { path: path.to_path_buf(), cause: source }
}
