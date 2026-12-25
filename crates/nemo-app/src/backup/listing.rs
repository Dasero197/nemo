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
        1 => Ok(nemo_fs::without_verbatim_prefix(&matches.remove(0).1)),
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

/// Prévisualise ou applique la rétention; les entrées invalides restent toujours en place.
pub(crate) fn prune_backups(
    vault: &Vault,
    keep_verified: usize,
    apply: bool,
) -> Result<BackupPruneReport, BackupError> {
    let _lock = apply.then(|| backup_maintenance_lock(vault)).transpose()?;
    // Backup creation and privacy changes hold this same exclusive lock. Take
    // the inventory only after acquiring it so a just-published backup cannot
    // be missed while deciding which verified snapshot is the newest one.
    let backups = list_backups(vault)?;
    if backups.is_empty() {
        return Ok(BackupPruneReport {
            retained: Vec::new(),
            candidates: Vec::new(),
            removed: Vec::new(),
            retained_verified: String::new(),
        });
    }
    let mut verified = Vec::new();
    for backup in backups {
        if backup.manifest_status != BackupManifestStatus::Valid {
            continue;
        }
        if verify_backup(&backup.path).is_ok() {
            verified.push(backup);
        }
    }
    if verified.is_empty() {
        return Err(BackupError::InvalidManifest(
            "aucune sauvegarde vérifiée ne peut être protégée ; aucune purge n'est possible"
                .to_owned(),
        ));
    }
    verified.sort_by(|left, right| {
        right.created_at.cmp(&left.created_at).then_with(|| right.backup_id.cmp(&left.backup_id))
    });
    let protected_count = keep_verified.max(1).min(verified.len());
    let retained: Vec<_> =
        verified[..protected_count].iter().map(|backup| backup.backup_id.clone()).collect();
    let candidates: Vec<_> =
        verified[protected_count..].iter().map(|backup| backup.backup_id.clone()).collect();
    let retained_verified = retained[0].clone();
    let mut removed = Vec::new();
    if apply {
        for backup in &verified[protected_count..] {
            // Verify again immediately before deleting. A changed or malformed
            // snapshot stays in place and makes the operation fail visibly.
            verify_backup(&backup.path)?;
            remove_backup_directory(vault, &backup.path)?;
            removed.push(backup.backup_id.clone());
        }
    }
    Ok(BackupPruneReport { retained, candidates, removed, retained_verified })
}

/// Retire une sauvegarde choisie, sauf la plus récente dont le contenu vérifie ses empreintes.
pub(crate) fn remove_backup(
    vault: &Vault,
    reference: &str,
    apply: bool,
) -> Result<BackupRemoveReport, BackupError> {
    let _lock = apply.then(|| backup_maintenance_lock(vault)).transpose()?;
    let target = resolve_backup_reference(vault, reference)?;
    let target_verification = verify_backup(&target)?;
    let backups = list_backups(vault)?;
    let mut verified = backups
        .into_iter()
        .filter(|backup| backup.manifest_status == BackupManifestStatus::Valid)
        .filter(|backup| verify_backup(&backup.path).is_ok())
        .collect::<Vec<_>>();
    verified.sort_by(|left, right| {
        right.created_at.cmp(&left.created_at).then_with(|| right.backup_id.cmp(&left.backup_id))
    });
    let Some(last_verified) = verified.first() else {
        return Err(BackupError::InvalidManifest(
            "aucune sauvegarde vérifiée ne peut être protégée".to_owned(),
        ));
    };
    if last_verified.backup_id == target_verification.backup_id {
        return Err(BackupError::InvalidManifest(
            "la dernière sauvegarde vérifiée est protégée".to_owned(),
        ));
    }
    if apply {
        verify_backup(&target)?;
        remove_backup_directory(vault, &target)?;
    }
    Ok(BackupRemoveReport {
        reference: target_verification.backup_id,
        retained_verified: last_verified.backup_id.clone(),
        removed: apply,
    })
}

fn backup_maintenance_lock(
    vault: &Vault,
) -> Result<(nemo_fs::lock::LockGuard, nemo_fs::lock::LockGuard), BackupError> {
    let privacy_path = crate::privacy_lock::path(vault);
    let privacy = nemo_fs::lock::try_exclusive(&privacy_path)
        .map_err(|source| io_error(&privacy_path, source))?
        .ok_or(BackupError::PrivacyBusy)?;
    let path = vault.root().join(".nemo/backups/.maintenance.lock");
    let maintenance = nemo_fs::lock::try_exclusive(&path)
        .map_err(|source| io_error(&path, source))?
        .ok_or(BackupError::MaintenanceBusy)?;
    Ok((privacy, maintenance))
}

fn remove_backup_directory(vault: &Vault, path: &Path) -> Result<(), BackupError> {
    let path = nemo_fs::without_verbatim_prefix(path);
    let backup_root = nemo_fs::without_verbatim_prefix(&vault.root().join(".nemo/backups"));
    if path.parent() != Some(backup_root.as_path()) {
        return Err(BackupError::UnsafeEntry(path));
    }
    let metadata = fs::symlink_metadata(&path).map_err(|source| io_error(&path, source))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(BackupError::UnsafeEntry(path));
    }
    fs::remove_dir_all(&path).map_err(|source| io_error(&path, source))
}
