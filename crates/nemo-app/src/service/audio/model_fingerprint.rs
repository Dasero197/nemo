//! Empreinte stable d'un artefact de modèle ASR (fichier ou arbre CTranslate2).

use super::*;
use nemo_fs::ReadablePath;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ModelArtifactFingerprint {
    pub(super) sha256: String,
    pub(super) size_bytes: u64,
}

const MAX_MODEL_ARTIFACT_ENTRIES: usize = 100_000;
const MAX_MODEL_ARTIFACT_BYTES: u64 = 64 * 1024 * 1024 * 1024;
const MAX_MODEL_ARTIFACT_DEPTH: usize = 64;

/// Empreinte stable d'un fichier modèle ou de l'arbre CTranslate2 complet.
/// Les liens symboliques et fichiers spéciaux sont refusés pour ne jamais suivre
/// silencieusement une cible extérieure au modèle.
pub(super) fn fingerprint_model_artifact(
    path: &Path,
) -> Result<ModelArtifactFingerprint, AppError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        CoreError::Persistence(format!(
            "inspection de l'artefact modèle {} : {error}",
            path.readable()
        ))
    })?;
    if metadata.file_type().is_symlink() {
        return Err(CoreError::Conflict(
            "l'artefact modèle ne peut pas être un lien symbolique".to_owned(),
        )
        .into());
    }
    if metadata.is_file() {
        if metadata.len() == 0 || metadata.len() > MAX_MODEL_ARTIFACT_BYTES {
            return Err(CoreError::Conflict(format!(
                "la taille du modèle fichier doit être comprise entre 1 octet et {} Gio",
                MAX_MODEL_ARTIFACT_BYTES / (1024 * 1024 * 1024)
            ))
            .into());
        }
        let fingerprint = Vault::fingerprint_file(path)?;
        let final_metadata = fs::symlink_metadata(path).map_err(|error| {
            CoreError::Persistence(format!("réinspection du modèle fichier : {error}"))
        })?;
        if !final_metadata.is_file()
            || final_metadata.file_type().is_symlink()
            || final_metadata.len() != metadata.len()
            || fingerprint.size_bytes != metadata.len()
        {
            return Err(CoreError::Conflict(
                "le fichier modèle a changé pendant son empreinte".to_owned(),
            )
            .into());
        }
        return Ok(ModelArtifactFingerprint {
            sha256: fingerprint.sha256,
            size_bytes: fingerprint.size_bytes,
        });
    }
    if !metadata.is_dir() {
        return Err(CoreError::Conflict(
            "l'artefact modèle doit être un fichier GGML ou un répertoire CTranslate2".to_owned(),
        )
        .into());
    }

    let mut hasher = Sha256::new();
    hasher.update(b"NEMO-ASR-MODEL-TREE-V1\0");
    let mut total_size = 0_u64;
    let mut entry_count = 0_usize;
    fingerprint_model_directory(path, path, 0, &mut hasher, &mut total_size, &mut entry_count)?;
    if total_size == 0 {
        return Err(CoreError::Conflict("le répertoire modèle est vide".to_owned()).into());
    }
    Ok(ModelArtifactFingerprint { sha256: hex::encode(hasher.finalize()), size_bytes: total_size })
}

fn fingerprint_model_directory(
    root: &Path,
    directory: &Path,
    depth: usize,
    hasher: &mut Sha256,
    total_size: &mut u64,
    entry_count: &mut usize,
) -> Result<(), AppError> {
    if depth > MAX_MODEL_ARTIFACT_DEPTH {
        return Err(CoreError::Conflict(format!(
            "l'arborescence du modèle dépasse {MAX_MODEL_ARTIFACT_DEPTH} niveaux"
        ))
        .into());
    }
    let read_dir = fs::read_dir(directory).map_err(|error| {
        CoreError::Persistence(format!(
            "lecture du répertoire modèle {} : {error}",
            directory.readable()
        ))
    })?;
    let mut entries = Vec::new();
    for entry in read_dir {
        let entry = entry.map_err(|error| {
            CoreError::Persistence(format!(
                "lecture d'une entrée modèle {} : {error}",
                directory.readable()
            ))
        })?;
        *entry_count = (*entry_count).checked_add(1).ok_or_else(|| {
            CoreError::Conflict("nombre d'entrées du modèle non représentable".to_owned())
        })?;
        if *entry_count > MAX_MODEL_ARTIFACT_ENTRIES {
            return Err(CoreError::Conflict(format!(
                "le modèle dépasse la limite de {MAX_MODEL_ARTIFACT_ENTRIES} entrées"
            ))
            .into());
        }
        entries.push(entry.path());
    }
    entries.sort_by(|left, right| left.file_name().cmp(&right.file_name()));

    for entry_path in entries {
        let relative = entry_path.strip_prefix(root).map_err(|error| {
            CoreError::Persistence(format!("chemin de modèle incohérent : {error}"))
        })?;
        let relative = relative.to_str().ok_or_else(|| {
            CoreError::Conflict(
                "un nom de fichier du modèle n'est pas représentable en UTF-8".to_owned(),
            )
        })?;
        let relative = relative.replace('\\', "/");
        let metadata = fs::symlink_metadata(&entry_path).map_err(|error| {
            CoreError::Persistence(format!(
                "inspection de l'entrée modèle {} : {error}",
                entry_path.readable()
            ))
        })?;
        if metadata.file_type().is_symlink() {
            return Err(CoreError::Conflict(format!(
                "le modèle contient un lien symbolique interdit : {relative}"
            ))
            .into());
        }
        let entry_kind = if metadata.is_dir() {
            b'D'
        } else if metadata.is_file() {
            b'F'
        } else {
            return Err(CoreError::Conflict(format!(
                "le modèle contient un fichier spécial interdit : {relative}"
            ))
            .into());
        };
        hasher.update([entry_kind]);
        let relative_bytes = relative.as_bytes();
        let relative_size = u64::try_from(relative_bytes.len()).map_err(|error| {
            CoreError::Persistence(format!("longueur de chemin modèle non représentable : {error}"))
        })?;
        hasher.update(relative_size.to_le_bytes());
        hasher.update(relative_bytes);

        if metadata.is_dir() {
            fingerprint_model_directory(
                root,
                &entry_path,
                depth + 1,
                hasher,
                total_size,
                entry_count,
            )?;
            continue;
        }

        let next_total = total_size.checked_add(metadata.len()).ok_or_else(|| {
            CoreError::Conflict("taille totale du modèle non représentable".to_owned())
        })?;
        if next_total > MAX_MODEL_ARTIFACT_BYTES {
            return Err(CoreError::Conflict(format!(
                "le modèle dépasse la limite de {} Gio",
                MAX_MODEL_ARTIFACT_BYTES / (1024 * 1024 * 1024)
            ))
            .into());
        }
        hasher.update(metadata.len().to_le_bytes());
        let mut file = File::open(&entry_path).map_err(|error| {
            CoreError::Persistence(format!(
                "ouverture du fichier modèle {} : {error}",
                entry_path.readable()
            ))
        })?;
        let opened_metadata = file.metadata().map_err(|error| {
            CoreError::Persistence(format!("inspection du fichier modèle ouvert : {error}"))
        })?;
        if !opened_metadata.is_file() || opened_metadata.len() != metadata.len() {
            return Err(CoreError::Conflict(format!(
                "le fichier modèle a changé pendant son ouverture : {relative}"
            ))
            .into());
        }
        let mut bytes_read = 0_u64;
        let mut buffer = [0_u8; 1024 * 1024];
        loop {
            let count = file.read(&mut buffer).map_err(|error| {
                CoreError::Persistence(format!("lecture du fichier modèle {relative} : {error}"))
            })?;
            if count == 0 {
                break;
            }
            let count_u64 = u64::try_from(count).map_err(|error| {
                CoreError::Persistence(format!("taille lue du modèle non représentable : {error}"))
            })?;
            bytes_read = bytes_read.checked_add(count_u64).ok_or_else(|| {
                CoreError::Conflict("taille lue du modèle non représentable".to_owned())
            })?;
            if bytes_read > metadata.len() {
                return Err(CoreError::Conflict(format!(
                    "le fichier modèle a grandi pendant sa lecture : {relative}"
                ))
                .into());
            }
            hasher.update(&buffer[..count]);
        }
        if bytes_read != metadata.len() {
            return Err(CoreError::Conflict(format!(
                "le fichier modèle a changé pendant sa lecture : {relative}"
            ))
            .into());
        }
        let final_metadata = fs::symlink_metadata(&entry_path).map_err(|error| {
            CoreError::Persistence(format!("réinspection du fichier modèle {relative} : {error}"))
        })?;
        if !final_metadata.is_file()
            || final_metadata.file_type().is_symlink()
            || final_metadata.len() != metadata.len()
        {
            return Err(CoreError::Conflict(format!(
                "le fichier modèle a changé pendant son empreinte : {relative}"
            ))
            .into());
        }
        *total_size = next_total;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn ctranslate2_fingerprint_is_stable_and_covers_the_full_tree()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let model = root.path().join("model");
        fs::create_dir(&model)?;
        fs::write(model.join("config.json"), br#"{"model_type":"whisper"}"#)?;
        fs::write(model.join("model.bin"), b"weights")?;

        let first = fingerprint_model_artifact(&model)?;
        let second = fingerprint_model_artifact(&model)?;
        assert_eq!(first, second);
        assert_eq!(first.size_bytes, br#"{"model_type":"whisper"}"#.len() as u64 + 7);

        fs::write(model.join("tokenizer.json"), b"tokenizer")?;
        let with_tokenizer = fingerprint_model_artifact(&model)?;
        assert_ne!(first.sha256, with_tokenizer.sha256);
        assert_eq!(with_tokenizer.size_bytes, first.size_bytes + 9);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn ctranslate2_fingerprint_rejects_symbolic_links() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir()?;
        let model = root.path().join("model");
        fs::create_dir(&model)?;
        fs::write(model.join("config.json"), b"config")?;
        fs::write(model.join("model.bin"), b"weights")?;
        let outside = root.path().join("outside.bin");
        fs::write(&outside, b"outside")?;
        symlink(&outside, model.join("linked.bin"))?;

        assert!(fingerprint_model_artifact(&model).is_err());
        Ok(())
    }
}
