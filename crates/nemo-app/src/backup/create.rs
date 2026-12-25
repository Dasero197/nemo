use super::filesystem::SensitiveExclusion;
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
    let privacy_path = crate::privacy_lock::path(vault);
    let _privacy = nemo_fs::lock::try_exclusive(&privacy_path)
        .map_err(|source| io_error(&privacy_path, source))?
        .ok_or(BackupError::PrivacyBusy)?;

    // Un reste mort d'un arrêt brutal ferait refuser la sauvegarde : le balayage ordinaire
    // ne parcourt le vault qu'à intervalle, la sauvegarde le fait toujours d'abord.
    let _swept = vault.sweep_crash_leftovers();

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

    let mut excluded_sensitive_paths = std::collections::BTreeSet::new();
    if options.exclude_sensitive {
        for (stored, media_kind) in SqliteStore::sensitive_material_paths(&database_source)? {
            let stored = PathBuf::from(stored);
            if media_kind == "audio" {
                if let Some(parent) = stored.parent() {
                    excluded_sensitive_paths.insert(parent.to_path_buf());
                }
            } else {
                excluded_sensitive_paths.insert(stored);
            }
        }
    }

    let mut sensitive = SensitiveExclusion { paths: excluded_sensitive_paths, count: 0 };
    let (payload_bytes, payload_files) =
        estimate_backup_payload(vault.root(), Path::new(""), options, &sensitive.paths)?;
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
            create_private_directory(&backups_directory)
                .map_err(|source| io_error(&backups_directory, source))?;
        }
        Err(source) => return Err(io_error(&backups_directory, source)),
    }

    sweep_abandoned_partial_backups(&backups_directory);

    // La sauvegarde se construit dans un dossier provisoire, publié d'un seul
    // renommage une fois le manifest écrit : un arrêt brutal ne laisse jamais un
    // dossier à moitié rempli sous le nom d'une sauvegarde.
    let backup_id = Uuid::now_v7().to_string();
    let backup_root = backups_directory.join(&backup_id);
    let partial_root = backups_directory.join(format!("{PARTIAL_PREFIX}{backup_id}"));
    let lock_path = partial_lock_path(&partial_root);
    let lock = nemo_fs::lock::try_exclusive(&lock_path)
        .map_err(|source| io_error(&lock_path, source))?
        .ok_or_else(|| {
            BackupError::InvalidManifest(
                "une autre sauvegarde porte le même identifiant provisoire".to_owned(),
            )
        })?;
    create_private_directory(&partial_root).map_err(|source| io_error(&partial_root, source))?;

    let result = (|| {
        let payload_root = partial_root.join("payload");
        create_private_directory(&payload_root)
            .map_err(|source| io_error(&payload_root, source))?;

        // La base est prise AVANT les fichiers : un fichier est toujours écrit avant sa
        // ligne en base, donc tout ce que la base référence existe déjà quand on copie
        // les fichiers. Dans l'autre ordre, un import lancé entre les deux donnait une
        // base qui citait des fichiers absents de la sauvegarde.
        let database_destination = payload_root.join(DATABASE_RELATIVE_PATH);
        store.backup_to(&database_destination)?;
        if options.exclude_sensitive {
            let snapshot = SqliteStore::open_existing(&database_destination)?;
            snapshot.mark_sensitive_originals_removed()?;
        }

        let mut files = Vec::new();
        let mut excluded_media_count = 0_usize;
        copy_directory(
            vault.root(),
            Path::new(""),
            &payload_root,
            options,
            &mut files,
            &mut excluded_media_count,
            &mut sensitive,
        )?;
        // Un original absent de la copie mais présent dans le vault trahit une course avec un
        // import : la sauvegarde est refusée. Absent du vault lui-même, c'est une perte déjà
        // présente : elle est sauvegardée telle quelle et signalée.
        let missing = missing_database_files(&payload_root, !options.exclude_media)?;
        let (racing, missing_originals) = split_racing_files(vault.root(), missing);
        if let Some(example) = racing.first() {
            return Err(BackupError::DatabaseFilesMissing {
                count: racing.len(),
                example: example.clone(),
            });
        }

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
            excluded_sensitive_count: sensitive.count,
            excluded_media_count,
            total_bytes,
            files: files.clone(),
        };
        write_manifest(&partial_root, &manifest)?;
        nemo_fs::rename_dir_no_replace(&partial_root, &backup_root)
            .map_err(|source| io_error(&backup_root, source))?;

        Ok(BackupSummary {
            backup_id: backup_id.clone(),
            path: nemo_fs::without_verbatim_prefix(&backup_root),
            created_at,
            files_count: files.len(),
            excluded_media_count,
            excluded_sensitive_count: sensitive.count,
            total_bytes,
            media_included: !options.exclude_media,
            missing_originals: missing_originals.clone(),
        })
    })();

    if result.is_err() {
        let _ = fs::remove_dir_all(&partial_root);
        let _ = fs::remove_dir_all(&backup_root);
    }
    // Libérer le verrou avant de supprimer son fichier : Windows refuse de retirer
    // un fichier encore ouvert.
    drop(lock);
    let _ = fs::remove_file(&lock_path);
    result
}

/// Préfixe des sauvegardes en cours de construction.
pub(super) const PARTIAL_PREFIX: &str = ".partial-";

/// Fichier de verrou d'une sauvegarde provisoire, à côté de son dossier : le
/// dossier doit pouvoir être renommé pendant que le verrou est tenu.
pub(super) fn partial_lock_path(partial_root: &Path) -> PathBuf {
    let mut path = partial_root.as_os_str().to_os_string();
    path.push(".lock");
    PathBuf::from(path)
}

/// État d'un dossier provisoire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PartialState {
    /// Une commande Nemo l'écrit en ce moment.
    Running,
    /// Son processus a disparu : le dossier ne sera jamais publié.
    Abandoned,
}

pub(super) fn partial_state(partial_root: &Path) -> PartialState {
    let lock_path = partial_lock_path(partial_root);
    if fs::symlink_metadata(&lock_path).is_ok_and(|metadata| metadata.is_file()) {
        match nemo_fs::lock::try_exclusive(&lock_path) {
            Ok(Some(_guard)) => PartialState::Abandoned,
            Ok(None) | Err(_) => PartialState::Running,
        }
    } else {
        // Sans fichier de verrou, le créateur est entre deux étapes ou a disparu :
        // seul l'âge du dossier tranche.
        let old = fs::metadata(partial_root)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age >= std::time::Duration::from_secs(3600));
        if old { PartialState::Abandoned } else { PartialState::Running }
    }
}

/// Retire les sauvegardes provisoires dont la commande a disparu (arrêt brutal,
/// coupure de courant). Meilleur effort : un échec laisse le dossier pour la
/// prochaine sauvegarde.
fn sweep_abandoned_partial_backups(backups_directory: &Path) {
    let Ok(entries) = fs::read_dir(backups_directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_partial = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(PARTIAL_PREFIX) && !name.ends_with(".lock"));
        if !is_partial || !fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_dir()) {
            continue;
        }
        if partial_state(&path) == PartialState::Abandoned && fs::remove_dir_all(&path).is_ok() {
            let _ = fs::remove_file(partial_lock_path(&path));
        }
    }
}

/// Sépare les fichiers absents de la copie en (présents dans le vault : course avec un
/// import, absents du vault : perte déjà présente).
pub(super) fn split_racing_files(
    vault_root: &Path,
    missing: Vec<String>,
) -> (Vec<String>, Vec<String>) {
    missing.into_iter().partition(|stored| {
        parse_manifest_path(stored).is_ok_and(|relative| {
            fs::symlink_metadata(vault_root.join(relative)).is_ok_and(|metadata| metadata.is_file())
        })
    })
}
