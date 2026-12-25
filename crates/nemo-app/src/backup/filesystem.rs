// Internal backup filesystem operations.
use super::*;

pub(super) fn validate_restore_destination(
    requested: &Path,
    backup_root: &Path,
) -> Result<PathBuf, BackupError> {
    let name = requested
        .file_name()
        .ok_or_else(|| BackupError::InvalidDestinationParent(requested.to_path_buf()))?;
    let requested_parent = requested
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent = fs::canonicalize(requested_parent)
        .map_err(|_| BackupError::InvalidDestinationParent(requested_parent.to_path_buf()))?;
    let parent_metadata = fs::metadata(&parent).map_err(|source| io_error(&parent, source))?;
    if !parent_metadata.is_dir() {
        return Err(BackupError::InvalidDestinationParent(parent));
    }
    let destination = parent.join(name);
    match fs::symlink_metadata(&destination) {
        Ok(_) => return Err(BackupError::DestinationExists(destination)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => return Err(io_error(&destination, source)),
    }
    let source = fs::canonicalize(backup_root).map_err(|source| io_error(backup_root, source))?;
    if destination.starts_with(&source) {
        return Err(BackupError::DestinationInsideBackup(destination));
    }
    // Un vault restauré dans un vault serait recopié en entier par chaque
    // sauvegarde de l'autre : aucune destination ne doit se trouver dans un vault.
    if let Some(vault_root) =
        parent.ancestors().find(|directory| directory.join("nemo-vault.toml").is_file())
    {
        return Err(BackupError::DestinationInsideVault {
            destination,
            vault: vault_root.to_path_buf(),
        });
    }
    Ok(destination)
}

pub(super) fn copy_restore_directory(
    source_root: &Path,
    relative_directory: &Path,
    destination_root: &Path,
) -> Result<(), BackupError> {
    let source_directory = source_root.join(relative_directory);
    if !relative_directory.as_os_str().is_empty() {
        let destination_directory = destination_root.join(relative_directory);
        create_private_directory(&destination_directory)
            .map_err(|error| io_error(&destination_directory, error))?;
    }
    let mut entries = fs::read_dir(&source_directory)
        .map_err(|error| io_error(&source_directory, error))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| io_error(&source_directory, error))?;
    entries.sort();
    for source_path in entries {
        let relative = source_path
            .strip_prefix(source_root)
            .map_err(|_| BackupError::UnsafeEntry(source_path.clone()))?;
        let metadata =
            fs::symlink_metadata(&source_path).map_err(|error| io_error(&source_path, error))?;
        if metadata.file_type().is_symlink() {
            return Err(BackupError::UnsafeEntry(source_path));
        }
        let destination_path = destination_root.join(relative);
        if metadata.is_dir() {
            copy_restore_directory(source_root, relative, destination_root)?;
        } else if metadata.is_file() {
            let _ = copy_and_fingerprint(&source_path, &destination_path, relative)?;
        } else {
            return Err(BackupError::UnsafeEntry(source_path));
        }
    }
    Ok(())
}

pub(super) fn verify_payload_tree(
    payload_root: &Path,
    manifest: &BackupManifest,
) -> Result<(), BackupError> {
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
    let mut actual = collect_payload_files(payload_root)?;
    actual.remove(Path::new(".nemo-restore-in-progress"));
    if actual != expected {
        return Err(BackupError::InvalidManifest(
            "l'inventaire du payload diffère du manifest après copie".to_owned(),
        ));
    }
    Ok(())
}

/// Entrées de la racine du vault laissées hors du payload. `.nemo` est
/// parcouru, mais seuls les sous-dossiers de données utilisateur et résultats
/// payants ([`BACKUP_INCLUDED_INTERNAL_DIRS`]) sont retenus : la base y est
/// ajoutée par l'API Backup de SQLite, et les sauvegardes, journaux et
/// fichiers de travail n'ont pas à être copiés.
fn is_excluded_from_backup(relative: &Path, name: &str, depth: usize) -> bool {
    match depth {
        1 => matches!(name, ".git" | ".cache" | "models"),
        2 => relative.starts_with(".nemo") && !BACKUP_INCLUDED_INTERNAL_DIRS.contains(&name),
        _ => false,
    }
}

pub(super) fn copy_directory(
    source_root: &Path,
    relative_directory: &Path,
    payload_root: &Path,
    options: BackupOptions,
    files: &mut Vec<BackupFileEntry>,
    excluded_media_count: &mut usize,
    sensitive: &mut SensitiveExclusion,
) -> Result<(), BackupError> {
    let source_directory = source_root.join(relative_directory);
    if !relative_directory.as_os_str().is_empty() {
        let destination_directory = payload_root.join(relative_directory);
        create_private_directory_all(&destination_directory)
            .map_err(|source| io_error(&destination_directory, source))?;
    }
    let mut entries = fs::read_dir(&source_directory)
        .map_err(|source| io_error(&source_directory, source))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source| io_error(&source_directory, source))?;
    entries.sort();

    for source_path in entries {
        let relative = source_path
            .strip_prefix(source_root)
            .map_err(|_| BackupError::UnsafeEntry(source_path.clone()))?;
        let name = source_path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        let depth = relative.components().count();
        if is_excluded_from_backup(relative, name, depth) {
            continue;
        }
        if name == ".env" || (name.starts_with(".env.") && name != ".env.example") {
            continue;
        }
        // Fichiers de travail (dossiers compris) : jamais dans une sauvegarde.
        if nemo_vault::is_scratch_path(relative) {
            continue;
        }

        let metadata =
            fs::symlink_metadata(&source_path).map_err(|source| io_error(&source_path, source))?;
        if metadata.file_type().is_symlink() {
            return Err(BackupError::UnsafeEntry(source_path));
        }
        if metadata.is_dir() {
            copy_directory(
                source_root,
                relative,
                payload_root,
                options,
                files,
                excluded_media_count,
                sensitive,
            )?;
            continue;
        }
        if !metadata.is_file() {
            return Err(BackupError::UnsafeEntry(source_path));
        }
        if is_partial_file(&source_path) {
            return Err(BackupError::IncompleteFile(source_path));
        }
        if options.exclude_media && is_media_file(relative) {
            *excluded_media_count = (*excluded_media_count).saturating_add(1);
            continue;
        }
        if options.exclude_sensitive && is_sensitive_backup_file(relative, &sensitive.paths) {
            sensitive.count = sensitive.count.saturating_add(1);
            continue;
        }

        let destination = payload_root.join(relative);
        let entry = copy_and_fingerprint(&source_path, &destination, relative)?;
        files.push(entry);
    }
    Ok(())
}

pub(super) fn estimate_backup_payload(
    source_root: &Path,
    relative_directory: &Path,
    options: BackupOptions,
    excluded_sensitive_paths: &std::collections::BTreeSet<PathBuf>,
) -> Result<(u64, usize), BackupError> {
    let source_directory = source_root.join(relative_directory);
    let mut entries = fs::read_dir(&source_directory)
        .map_err(|source| io_error(&source_directory, source))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source| io_error(&source_directory, source))?;
    entries.sort();
    let mut total_bytes = 0_u64;
    let mut files_count = 0_usize;

    for source_path in entries {
        let relative = source_path
            .strip_prefix(source_root)
            .map_err(|_| BackupError::UnsafeEntry(source_path.clone()))?;
        let name = source_path.file_name().and_then(|value| value.to_str()).unwrap_or_default();
        let depth = relative.components().count();
        if is_excluded_from_backup(relative, name, depth) {
            continue;
        }
        if name == ".env" || (name.starts_with(".env.") && name != ".env.example") {
            continue;
        }
        // Fichiers de travail (dossiers compris) : jamais dans une sauvegarde.
        if nemo_vault::is_scratch_path(relative) {
            continue;
        }

        let metadata =
            fs::symlink_metadata(&source_path).map_err(|source| io_error(&source_path, source))?;
        if metadata.file_type().is_symlink() {
            return Err(BackupError::UnsafeEntry(source_path));
        }
        if metadata.is_dir() {
            let (directory_bytes, directory_files) =
                estimate_backup_payload(source_root, relative, options, excluded_sensitive_paths)?;
            total_bytes = total_bytes.checked_add(directory_bytes).ok_or_else(|| {
                BackupError::InvalidManifest("taille estimée hors limites".to_owned())
            })?;
            files_count = files_count.checked_add(directory_files).ok_or_else(|| {
                BackupError::InvalidManifest("nombre de fichiers estimé hors limites".to_owned())
            })?;
            continue;
        }
        if !metadata.is_file() {
            return Err(BackupError::UnsafeEntry(source_path));
        }
        if is_partial_file(&source_path) {
            return Err(BackupError::IncompleteFile(source_path));
        }
        if options.exclude_media && is_media_file(relative) {
            continue;
        }
        if options.exclude_sensitive && is_sensitive_backup_file(relative, excluded_sensitive_paths)
        {
            continue;
        }
        total_bytes = total_bytes.checked_add(metadata.len()).ok_or_else(|| {
            BackupError::InvalidManifest("taille estimée hors limites".to_owned())
        })?;
        files_count = files_count.checked_add(1).ok_or_else(|| {
            BackupError::InvalidManifest("nombre de fichiers estimé hors limites".to_owned())
        })?;
    }

    Ok((total_bytes, files_count))
}

pub(super) struct SensitiveExclusion {
    pub(super) paths: std::collections::BTreeSet<PathBuf>,
    pub(super) count: usize,
}

fn is_sensitive_backup_file(
    relative: &Path,
    excluded: &std::collections::BTreeSet<PathBuf>,
) -> bool {
    if excluded.contains(relative) {
        return true;
    }
    excluded.iter().any(|directory| relative.starts_with(directory) && is_audio_file(relative))
}

fn is_audio_file(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|value| value.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "wav" | "mp3" | "m4a" | "aac" | "flac" | "ogg" | "opus" | "wma" | "aiff" | "aif"
    )
}

pub(super) fn optional_file_size(path: &Path) -> Result<u64, BackupError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            Ok(metadata.len())
        }
        Ok(_) => Err(BackupError::UnsafeEntry(path.to_path_buf())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(source) => Err(io_error(path, source)),
    }
}

pub(super) fn estimated_space_with_overhead(
    bytes: u64,
    files_count: usize,
) -> Result<u64, BackupError> {
    let file_overhead = u64::try_from(files_count)
        .ok()
        .and_then(|count| count.checked_mul(SPACE_ESTIMATE_PER_FILE_OVERHEAD_BYTES))
        .ok_or_else(|| BackupError::InvalidManifest("espace estimé hors limites".to_owned()))?;
    let margin = bytes
        .checked_mul(SPACE_ESTIMATE_MARGIN_PERCENT)
        .map(|value| value / 100)
        .ok_or_else(|| BackupError::InvalidManifest("espace estimé hors limites".to_owned()))?;
    bytes
        .checked_add(file_overhead)
        .and_then(|value| value.checked_add(margin))
        .ok_or_else(|| BackupError::InvalidManifest("espace estimé hors limites".to_owned()))
}

pub(super) fn copy_and_fingerprint(
    source: &Path,
    destination: &Path,
    relative: &Path,
) -> Result<BackupFileEntry, BackupError> {
    let before = fs::metadata(source).map_err(|error| io_error(source, error))?;
    let parent =
        destination.parent().ok_or_else(|| BackupError::UnsafeEntry(destination.to_path_buf()))?;
    create_private_directory_all(parent).map_err(|error| io_error(parent, error))?;

    let result = (|| {
        let mut input = File::open(source).map_err(|error| io_error(source, error))?;
        // Une sauvegarde est au moins aussi privée que le vault : le prompt
        // complet d'une opération IA (0600 à la source) ne devient jamais lisible
        // par les autres comptes.
        let mut output = nemo_fs::private_create_new()
            .open(destination)
            .map_err(|error| io_error(destination, error))?;
        let mut hasher = Sha256::new();
        let mut size_bytes = 0_u64;
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let count = input.read(&mut buffer).map_err(|error| io_error(source, error))?;
            if count == 0 {
                break;
            }
            output.write_all(&buffer[..count]).map_err(|error| io_error(destination, error))?;
            hasher.update(&buffer[..count]);
            size_bytes = size_bytes.checked_add(count as u64).ok_or_else(|| {
                BackupError::InvalidManifest("taille de fichier hors limites".to_owned())
            })?;
        }
        output.sync_all().map_err(|error| io_error(destination, error))?;
        let after = fs::metadata(source).map_err(|error| io_error(source, error))?;
        if before.len() != after.len()
            || before.modified().ok() != after.modified().ok()
            || size_bytes != before.len()
        {
            return Err(BackupError::SourceChanged(source.to_path_buf()));
        }
        Ok(BackupFileEntry {
            path: manifest_path(relative)?,
            size_bytes,
            sha256: hex::encode(hasher.finalize()),
        })
    })();

    if result.is_err() {
        let _ = fs::remove_file(destination);
    }
    result
}

pub(super) fn fingerprint_entry(
    path: &Path,
    relative: &str,
) -> Result<BackupFileEntry, BackupError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| io_error(path, source))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(BackupError::UnsafeEntry(path.to_path_buf()));
    }
    let mut file = File::open(path).map_err(|source| io_error(path, source))?;
    let mut hasher = Sha256::new();
    let mut size_bytes = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).map_err(|source| io_error(path, source))?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
        size_bytes = size_bytes.checked_add(count as u64).ok_or_else(|| {
            BackupError::InvalidManifest("taille de fichier hors limites".to_owned())
        })?;
    }
    Ok(BackupFileEntry {
        path: relative.to_owned(),
        size_bytes,
        sha256: hex::encode(hasher.finalize()),
    })
}

pub(super) fn collect_payload_files(root: &Path) -> Result<BTreeSet<PathBuf>, BackupError> {
    let mut files = BTreeSet::new();
    collect_payload_directory(root, root, &mut files)?;
    Ok(files)
}

pub(super) fn collect_payload_directory(
    root: &Path,
    directory: &Path,
    files: &mut BTreeSet<PathBuf>,
) -> Result<(), BackupError> {
    let mut entries = fs::read_dir(directory)
        .map_err(|source| io_error(directory, source))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source| io_error(directory, source))?;
    entries.sort();
    for path in entries {
        let metadata = fs::symlink_metadata(&path).map_err(|source| io_error(&path, source))?;
        if metadata.file_type().is_symlink() {
            return Err(BackupError::UnsafeEntry(path));
        }
        if metadata.is_dir() {
            collect_payload_directory(root, &path, files)?;
        } else if metadata.is_file() {
            let relative =
                path.strip_prefix(root).map_err(|_| BackupError::UnsafeEntry(path.clone()))?;
            if is_partial_file(&path) {
                return Err(BackupError::IncompleteFile(path));
            }
            files.insert(relative.to_path_buf());
        } else {
            return Err(BackupError::UnsafeEntry(path));
        }
    }
    Ok(())
}

pub(super) fn parse_manifest_path(value: &str) -> Result<PathBuf, BackupError> {
    if value.is_empty() || value.contains('\\') || value.starts_with('/') {
        return Err(BackupError::InvalidManifest(format!("chemin dangereux : {value}")));
    }
    let path = Path::new(value);
    if path.components().any(|component| !matches!(component, Component::Normal(_))) {
        return Err(BackupError::InvalidManifest(format!("chemin dangereux : {value}")));
    }
    Ok(path.to_path_buf())
}

pub(super) fn manifest_path(path: &Path) -> Result<String, BackupError> {
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => parts
                .push(part.to_str().ok_or_else(|| BackupError::UnsafeEntry(path.to_path_buf()))?),
            _ => return Err(BackupError::UnsafeEntry(path.to_path_buf())),
        }
    }
    if parts.is_empty() {
        return Err(BackupError::UnsafeEntry(path.to_path_buf()));
    }
    Ok(parts.join("/"))
}

pub(super) fn is_partial_file(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.ends_with(".partial"))
}

pub(super) fn is_media_file(path: &Path) -> bool {
    let components = path.components().filter_map(|part| part.as_os_str().to_str());
    let parts = components.collect::<Vec<_>>();
    if parts.windows(2).any(|pair| pair.len() == 2 && pair[0] == "derived" && pair[1] == "audio") {
        return true;
    }
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    if name.starts_with("original.") {
        return true;
    }
    let extension = path.extension().and_then(|value| value.to_str()).unwrap_or_default();
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "aac"
            | "aiff"
            | "alac"
            | "avi"
            | "bmp"
            | "flac"
            | "gif"
            | "jpeg"
            | "jpg"
            | "m4a"
            | "mkv"
            | "mov"
            | "mp3"
            | "mp4"
            | "ogg"
            | "opus"
            | "pdf"
            | "png"
            | "tif"
            | "tiff"
            | "wav"
            | "webm"
            | "webp"
            | "wma"
    )
}

/// Crée un dossier privé (0700 sous Unix ; le dossier parent doit exister).
pub(super) fn create_private_directory(path: &Path) -> std::io::Result<()> {
    nemo_fs::create_dir_private(path)
}

/// Comme `create_private_directory`, en créant aussi les parents manquants.
pub(super) fn create_private_directory_all(path: &Path) -> std::io::Result<()> {
    nemo_fs::create_dir_all_private(path)
}
