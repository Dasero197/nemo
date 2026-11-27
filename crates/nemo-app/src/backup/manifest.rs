// Internal backup manifest operations.
use super::*;

/// Lit et valide le manifest sans relire les fichiers du payload.
pub(super) fn read_backup_manifest(backup_root: &Path) -> Result<BackupManifest, BackupError> {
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

pub(super) fn write_manifest(
    backup_root: &Path,
    manifest: &BackupManifest,
) -> Result<(), BackupError> {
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
