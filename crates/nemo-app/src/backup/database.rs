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

pub(super) fn migrate_and_rebuild_database(database: &Path) -> Result<(i64, usize), BackupError> {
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
