// Internal backup database operations.
use super::*;

pub(super) fn validate_database_in_temporary_directory(
    source_database: &Path,
) -> Result<(i64, usize), BackupError> {
    let temporary = TemporaryRestoreDirectory::create()?;
    let database = temporary.path().join("state.sqlite3");
    copy_private_file(source_database, &database)?;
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

/// Chemins des originaux cités par la base d'une sauvegarde et absents de son contenu. La
/// base est prise avant la copie des fichiers : un fichier est toujours écrit avant sa ligne
/// en base. Un fichier absent est donc soit une copie faite pendant un import (à la création,
/// l'appelant le distingue en regardant le vault), soit une perte déjà présente dans le vault
/// d'origine : la sauvegarde la reproduit fidèlement et la signale, elle ne la refuse pas.
pub(super) fn missing_database_files(
    payload_root: &Path,
    media_included: bool,
) -> Result<Vec<String>, BackupError> {
    let database = payload_root.join(DATABASE_RELATIVE_PATH);
    let mut missing = Vec::new();
    for stored in SqliteStore::referenced_material_paths(&database)? {
        let relative = parse_manifest_path(&stored)?;
        if !media_included && is_media_file(&relative) {
            continue;
        }
        let present = fs::symlink_metadata(payload_root.join(&relative))
            .is_ok_and(|metadata| metadata.is_file());
        if !present {
            missing.push(stored);
        }
    }
    missing.sort();
    Ok(missing)
}

/// Dossier de travail de la validation d'une restauration (copie complète de la base).
/// C'est un groupe verrouillé du dossier de travail de l'utilisateur
/// (`<données>/work/restore-check/<uuid>`) : si Nemo meurt en route, la commande suivante
/// le retire (`nemo_config::sweep_user_leftovers`) et `nemo doctor` le compte.
struct TemporaryRestoreDirectory {
    group: nemo_fs::scratch::ScratchGroup,
}

impl TemporaryRestoreDirectory {
    fn create() -> Result<Self, BackupError> {
        let root = restore_check_root();
        // Dossier privé : la copie de la base contient les titres, les textes indexés et
        // les transcriptions, qu'aucun autre compte ne doit lire.
        let group = nemo_fs::scratch::ScratchGroup::create(&root)
            .map_err(|source| io_error(&root, source))?;
        Ok(Self { group })
    }

    fn path(&self) -> &Path {
        self.group.path()
    }
}

/// Racine des copies de validation. Les tests restent dans le dossier temporaire du système,
/// jamais dans les dossiers de l'utilisateur.
fn restore_check_root() -> PathBuf {
    let fallback = || std::env::temp_dir().join("nemo-restore-check");
    if cfg!(test) {
        return fallback();
    }
    nemo_config::user_work_directory()
        .map_or_else(|_| fallback(), |directory| directory.join("restore-check"))
}

/// Copie un fichier en créant la destination en mode 0600 (la copie standard
/// conserverait les droits, parfois plus larges, de la source).
fn copy_private_file(source: &Path, destination: &Path) -> Result<(), BackupError> {
    let mut input = fs::File::open(source).map_err(|error| io_error(source, error))?;
    let mut output = nemo_fs::private_create_new()
        .open(destination)
        .map_err(|error| io_error(destination, error))?;
    std::io::copy(&mut input, &mut output).map_err(|error| io_error(destination, error))?;
    Ok(())
}

#[cfg(all(test, unix))]
mod private_tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn temporary_restore_directory_and_copy_are_private() -> Result<(), Box<dyn std::error::Error>>
    {
        let source = tempfile::tempdir()?;
        let database = source.path().join("state.sqlite3");
        fs::write(&database, b"contenu")?;
        fs::set_permissions(&database, fs::Permissions::from_mode(0o644))?;
        let temporary = TemporaryRestoreDirectory::create()?;
        assert_eq!(fs::metadata(temporary.path())?.permissions().mode() & 0o777, 0o700);
        let copy = temporary.path().join("state.sqlite3");
        copy_private_file(&database, &copy)?;
        assert_eq!(fs::metadata(&copy)?.permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read(&copy)?, b"contenu");
        Ok(())
    }
}
