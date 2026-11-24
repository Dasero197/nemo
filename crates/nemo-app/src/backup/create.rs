use super::*;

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
