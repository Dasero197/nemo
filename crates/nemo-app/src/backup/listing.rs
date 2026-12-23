use super::*;
use nemo_fs::ReadablePath;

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
                path: nemo_fs::without_verbatim_prefix(&path),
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

        if name.starts_with(create::PARTIAL_PREFIX) {
            let issue = match create::partial_state(&path) {
                create::PartialState::Running => {
                    "sauvegarde en cours d'écriture par une autre commande".to_owned()
                }
                create::PartialState::Abandoned => format!(
                    "sauvegarde interrompue avant la fin : la prochaine `nemo backup` retire ce \
                     dossier ; tu peux aussi le supprimer toi-même : {}",
                    path.readable()
                ),
            };
            backups.push(BackupListEntry {
                backup_id: name.to_owned(),
                path: nemo_fs::without_verbatim_prefix(&path),
                created_at: None,
                files_count: None,
                total_bytes: None,
                media_included: None,
                manifest_status: BackupManifestStatus::Invalid,
                issue: Some(issue),
            });
            continue;
        }

        match read_backup_manifest(&path) {
            Ok(manifest) => backups.push(BackupListEntry {
                backup_id: manifest.backup_id,
                path: nemo_fs::without_verbatim_prefix(&path),
                created_at: Some(manifest.created_at),
                files_count: Some(manifest.files.len()),
                total_bytes: Some(manifest.total_bytes),
                media_included: Some(manifest.media_included),
                manifest_status: BackupManifestStatus::Valid,
                issue: None,
            }),
            Err(error) => backups.push(BackupListEntry {
                backup_id: name.to_owned(),
                issue: Some(error.to_string()),
                path: nemo_fs::without_verbatim_prefix(&path),
                created_at: None,
                files_count: None,
                total_bytes: None,
                media_included: None,
                manifest_status: if matches!(&error, BackupError::UnsafeEntry(_)) {
                    BackupManifestStatus::Unsafe
                } else {
                    BackupManifestStatus::Invalid
                },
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

/// Résout une référence dans le catalogue du vault : UUID complet, préfixe ou référence courte
/// (celle de `nemo backup list`), si elle ne désigne qu'une sauvegarde.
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
            && Uuid::parse_str(name).is_ok()
            && crate::reference_match::id_matches(name, &normalized)
        {
            matches.push((name.to_owned(), path));
        }
    }
    match matches.len() {
        0 => Err(BackupError::BackupNotFound(reference.to_owned())),
        1 => Ok(matches.remove(0).1),
        _ => Err(BackupError::AmbiguousReference {
            reference: reference.to_owned(),
            matches: matches
                .into_iter()
                .map(|(name, _)| nemo_domain::short_ref_from_str(&name).unwrap_or(name))
                .collect::<Vec<_>>()
                .join(", "),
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

    let missing_originals = missing_database_files(&payload_root, manifest.media_included)?;

    Ok(BackupVerification {
        backup_id: manifest.backup_id,
        files_checked: manifest.files.len(),
        total_bytes: manifest.total_bytes,
        database_present: true,
        missing_originals,
    })
}
