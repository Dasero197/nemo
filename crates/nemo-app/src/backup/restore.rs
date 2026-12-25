use super::*;

/// Prévalide ou restaure un snapshot vers un nouveau dossier, sans écraser une destination.
pub(crate) fn restore_backup(
    backup_path: impl AsRef<Path>,
    destination: impl AsRef<Path>,
    dry_run: bool,
) -> Result<BackupRestoreReport, BackupError> {
    let backup_root = backup_path.as_ref();
    let _maintenance = backup_read_lock(backup_root)?;
    let verification = verify_backup(backup_root)?;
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
            source_path: nemo_fs::without_verbatim_prefix(backup_root),
            destination: nemo_fs::without_verbatim_prefix(&destination),
            dry_run: true,
            files_count: manifest.files.len(),
            total_bytes: manifest.total_bytes,
            media_included: manifest.media_included,
            database_migration_version: migration_version,
            search_documents_reindexed: reindexed_documents,
            missing_originals: verification.missing_originals.clone(),
        });
    }

    let destination_parent = destination
        .parent()
        .ok_or_else(|| BackupError::InvalidDestinationParent(destination.clone()))?;
    let required_space = estimated_space_with_overhead(manifest.total_bytes, manifest.files.len())?;
    Vault::ensure_available_space_at(destination_parent, required_space)?;

    // create_dir réserve la destination atomiquement et refuse tout chemin préexistant.
    create_private_directory(&destination).map_err(|source| {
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
        let mut marker = nemo_fs::private_create_new()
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
        let final_store = open_backup_database(&final_vault.database_path())?;
        ensure_database_health(&final_store)?;
        drop(final_store);

        Ok(BackupRestoreReport {
            backup_id: manifest.backup_id.clone(),
            source_path: nemo_fs::without_verbatim_prefix(backup_root),
            destination: nemo_fs::without_verbatim_prefix(&destination),
            dry_run: false,
            files_count: manifest.files.len(),
            total_bytes: manifest.total_bytes,
            media_included: manifest.media_included,
            database_migration_version: final_migration_version,
            search_documents_reindexed: final_reindexed_documents,
            missing_originals: verification.missing_originals.clone(),
        })
    })();

    if restore_result.is_err() {
        // Ce dossier a été créé par cette invocation : aucun contenu antérieur n'est supprimé.
        let _ = fs::remove_dir_all(&destination);
    }
    restore_result
}

/// Sérialise la lecture/restauration d'un snapshot Nemo avec sa rétention.
/// Un dossier copié hors d'un catalogue `.nemo/backups` reste autonome.
fn backup_read_lock(path: &Path) -> Result<Option<nemo_fs::lock::LockGuard>, BackupError> {
    let Some(backups) = path.parent() else { return Ok(None) };
    let Some(internal) = backups.parent() else { return Ok(None) };
    if backups.file_name().is_none_or(|name| name != "backups")
        || internal.file_name().is_none_or(|name| name != ".nemo")
    {
        return Ok(None);
    }
    for directory in [internal, backups] {
        let metadata =
            fs::symlink_metadata(directory).map_err(|source| io_error(directory, source))?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(BackupError::UnsafeEntry(directory.to_path_buf()));
        }
    }
    let lock_path = backups.join(".maintenance.lock");
    nemo_fs::lock::try_shared(&lock_path)
        .map_err(|source| io_error(&lock_path, source))?
        .map(Some)
        .ok_or(BackupError::MaintenanceBusy)
}
