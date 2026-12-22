// Internal backup database operations.
use super::*;

pub(super) fn validate_database_in_temporary_directory(
    source_database: &Path,
) -> Result<(i64, usize), BackupError> {
    let temporary = TemporaryRestoreDirectory::create("nemo-restore-check")?;
    let database = temporary.path.join("state.sqlite3");
    fs::copy(source_database, &database).map_err(|source| io_error(&database, source))?;
    migrate_and_rebuild_database(&database)
}

/// Ouvre la base d'une sauvegarde ou d'un vault restauré : elle doit exister et
/// contenir quelque chose, jamais être recréée vide.
pub(super) fn open_backup_database(database: &Path) -> Result<SqliteStore, BackupError> {
    SqliteStore::open_existing(database).map_err(|error| match error {
        nemo_store::StoreError::MissingDatabase { .. } => BackupError::InvalidDatabase(
            "la sauvegarde ne contient pas de base SQLite exploitable (fichier absent ou vide)"
                .to_owned(),
        ),
        other => other.into(),
    })
}

pub(super) fn migrate_and_rebuild_database(database: &Path) -> Result<(i64, usize), BackupError> {
    let store = open_backup_database(database)?;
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

pub(super) fn ensure_database_health(store: &SqliteStore) -> Result<(), BackupError> {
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
