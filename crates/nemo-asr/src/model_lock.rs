//! Verrous interprocessus par modèle logique afin d'empêcher une suppression
//! ou un remplacement pendant qu'un moteur charge/utilise l'artefact.

use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
};

use fs2::FileExt;
use nemo_core::{AsrEngineId, AsrModelId, CoreError, CoreResult};

use crate::model_catalog::AuxiliaryArtifact;

/// Garde interprocessus détenue pendant l'utilisation ou la mutation d'un modèle.
#[derive(Debug)]
pub struct AsrModelLock {
    _file: File,
}

impl AsrModelLock {
    /// Verrou partagé bloquant : plusieurs transcriptions peuvent utiliser le même modèle.
    pub fn lock_shared(
        cache_root: &Path,
        engine: AsrEngineId,
        model: AsrModelId,
    ) -> CoreResult<Self> {
        Self::shared(cache_root, engine, model.as_str())
    }

    /// Verrou exclusif non bloquant : utilisé avant suppression ou remplacement.
    pub fn try_lock_exclusive(
        cache_root: &Path,
        engine: AsrEngineId,
        model: AsrModelId,
    ) -> CoreResult<Self> {
        Self::exclusive(cache_root, engine, model.as_str())
    }

    /// Verrou partagé bloquant sur un artefact auxiliaire, pris par chaque
    /// transcription qui s'en sert.
    pub fn lock_shared_auxiliary(
        cache_root: &Path,
        artifact: &AuxiliaryArtifact,
    ) -> CoreResult<Self> {
        Self::shared(cache_root, artifact.engine, artifact.id)
    }

    /// Verrou exclusif non bloquant sur un artefact auxiliaire, avant son retrait
    /// ou sa réparation.
    pub fn try_lock_exclusive_auxiliary(
        cache_root: &Path,
        artifact: &AuxiliaryArtifact,
    ) -> CoreResult<Self> {
        Self::exclusive(cache_root, artifact.engine, artifact.id)
    }

    fn shared(cache_root: &Path, engine: AsrEngineId, name: &str) -> CoreResult<Self> {
        let file = open_lock_file(cache_root, engine, name)?;
        FileExt::lock_shared(&file).map_err(|error| lock_error(engine, name, error))?;
        Ok(Self { _file: file })
    }

    fn exclusive(cache_root: &Path, engine: AsrEngineId, name: &str) -> CoreResult<Self> {
        let file = open_lock_file(cache_root, engine, name)?;
        FileExt::try_lock_exclusive(&file).map_err(|error| {
            if error.kind() == io::ErrorKind::WouldBlock {
                CoreError::Conflict(format!(
                    "le modèle {engine} / {name} est actuellement utilisé par Nemo ; réessaie après la fin des transcriptions actives"
                ))
            } else {
                lock_error(engine, name, error)
            }
        })?;
        Ok(Self { _file: file })
    }
}

fn open_lock_file(cache_root: &Path, engine: AsrEngineId, name: &str) -> CoreResult<File> {
    nemo_fs::create_dir_all_private(cache_root).map_err(|error| {
        CoreError::Persistence(format!(
            "création du cache des modèles ASR {} : {error}",
            cache_root.display()
        ))
    })?;
    let root_metadata = fs::symlink_metadata(cache_root).map_err(|error| {
        CoreError::Conflict(format!(
            "cache des modèles ASR absent ou inaccessible {} : {error}",
            cache_root.display()
        ))
    })?;
    if !root_metadata.is_dir() || root_metadata.file_type().is_symlink() {
        return Err(CoreError::Conflict(format!(
            "le dossier des modèles ASR doit être un répertoire réel, non symbolique : {}",
            cache_root.display()
        )));
    }

    let lock_directory = cache_root.join(".locks");
    match fs::symlink_metadata(&lock_directory) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
        Ok(_) => {
            return Err(CoreError::Conflict(format!(
                "le répertoire de verrous ASR doit être réel et non symbolique : {}",
                lock_directory.display()
            )));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if let Err(source) = nemo_fs::create_dir_private(&lock_directory)
                && source.kind() != io::ErrorKind::AlreadyExists
            {
                return Err(CoreError::Persistence(format!(
                    "création du répertoire de verrous ASR {} : {source}",
                    lock_directory.display()
                )));
            }
        }
        Err(source) => {
            return Err(CoreError::Persistence(format!(
                "inspection du répertoire de verrous ASR {} : {source}",
                lock_directory.display()
            )));
        }
    }
    let lock_directory_metadata = fs::symlink_metadata(&lock_directory).map_err(|source| {
        CoreError::Persistence(format!(
            "inspection du répertoire de verrous ASR {} : {source}",
            lock_directory.display()
        ))
    })?;
    if !lock_directory_metadata.is_dir() || lock_directory_metadata.file_type().is_symlink() {
        return Err(CoreError::Conflict(format!(
            "le répertoire de verrous ASR doit être réel et non symbolique : {}",
            lock_directory.display()
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&lock_directory, fs::Permissions::from_mode(0o700)).map_err(
            |source| {
                CoreError::Persistence(format!(
                    "protection du répertoire de verrous ASR {} : {source}",
                    lock_directory.display()
                ))
            },
        )?;
    }

    let path = lock_path(&lock_directory, engine, name);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {}
        Ok(_) => {
            return Err(CoreError::Conflict(format!(
                "le fichier de verrou ASR doit être régulier et non symbolique : {}",
                path.display()
            )));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(CoreError::Persistence(format!(
                "inspection du verrou ASR {} : {error}",
                path.display()
            )));
        }
    }

    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&path).map_err(|source| {
        CoreError::Persistence(format!("ouverture du verrou ASR {} : {source}", path.display()))
    })?;
    let path_metadata = fs::symlink_metadata(&path).map_err(|source| {
        CoreError::Persistence(format!(
            "inspection du chemin de verrou ASR {} : {source}",
            path.display()
        ))
    })?;
    if path_metadata.file_type().is_symlink() || !path_metadata.is_file() {
        return Err(CoreError::Conflict(format!(
            "refus d'utiliser un verrou ASR symbolique ou non régulier : {}",
            path.display()
        )));
    }
    let metadata = file.metadata().map_err(|source| {
        CoreError::Persistence(format!("inspection du verrou ASR {} : {source}", path.display()))
    })?;
    if !metadata.is_file() {
        return Err(CoreError::Conflict(format!(
            "le verrou ASR n'est pas un fichier régulier : {}",
            path.display()
        )));
    }
    Ok(file)
}

fn lock_path(directory: &Path, engine: AsrEngineId, name: &str) -> PathBuf {
    directory.join(format!("{}-{name}.lock", engine.as_str()))
}

fn lock_error(engine: AsrEngineId, name: &str, error: io::Error) -> CoreError {
    CoreError::Persistence(format!("verrouillage du modèle {engine} / {name} : {error}"))
}

#[cfg(test)]
mod tests {
    use super::AsrModelLock;
    use crate::model_catalog::SILERO_VAD;
    use nemo_core::{AsrEngineId, AsrModelId};
    use std::fs;

    #[test]
    fn shared_model_lease_creates_a_private_lock_file() -> Result<(), Box<dyn std::error::Error>> {
        let temporary = tempfile::tempdir()?;
        let cache = temporary.path().join("models").join("asr");
        fs::create_dir_all(&cache)?;
        let lock =
            AsrModelLock::lock_shared(&cache, AsrEngineId::FasterWhisper, AsrModelId::Small)?;
        let lock_path = cache.join(".locks/faster-whisper-small.lock");
        assert!(lock_path.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&lock_path)?.permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        drop(lock);
        Ok(())
    }

    #[test]
    fn exclusive_model_lease_cannot_be_acquired_while_shared_lease_is_held()
    -> Result<(), Box<dyn std::error::Error>> {
        let temporary = tempfile::tempdir()?;
        let cache = temporary.path().join("models").join("asr");
        fs::create_dir_all(&cache)?;
        let shared =
            AsrModelLock::lock_shared(&cache, AsrEngineId::FasterWhisper, AsrModelId::Small)?;
        assert!(
            AsrModelLock::try_lock_exclusive(&cache, AsrEngineId::FasterWhisper, AsrModelId::Small)
                .is_err()
        );
        drop(shared);
        assert!(
            AsrModelLock::try_lock_exclusive(&cache, AsrEngineId::FasterWhisper, AsrModelId::Small)
                .is_ok()
        );
        Ok(())
    }

    /// Un artefact auxiliaire a son propre verrou : une transcription qui s'en
    /// sert bloque son retrait sans bloquer celui d'un modèle.
    #[test]
    fn an_auxiliary_artifact_has_its_own_lock() -> Result<(), Box<dyn std::error::Error>> {
        let temporary = tempfile::tempdir()?;
        let cache = temporary.path().join("models").join("asr");
        fs::create_dir_all(&cache)?;
        let shared = AsrModelLock::lock_shared_auxiliary(&cache, &SILERO_VAD)?;
        assert!(cache.join(".locks/whisper.cpp-silero-vad.lock").is_file());
        assert!(AsrModelLock::try_lock_exclusive_auxiliary(&cache, &SILERO_VAD).is_err());
        assert!(
            AsrModelLock::try_lock_exclusive(&cache, AsrEngineId::WhisperCpp, AsrModelId::Base)
                .is_ok()
        );
        drop(shared);
        assert!(AsrModelLock::try_lock_exclusive_auxiliary(&cache, &SILERO_VAD).is_ok());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn model_lock_rejects_a_symlinked_lock_directory() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;
        let temporary = tempfile::tempdir()?;
        let cache = temporary.path().join("cache");
        let outside = temporary.path().join("outside");
        fs::create_dir_all(&cache)?;
        fs::create_dir_all(&outside)?;
        symlink(&outside, cache.join(".locks"))?;
        assert!(
            AsrModelLock::lock_shared(&cache, AsrEngineId::WhisperCpp, AsrModelId::Base).is_err()
        );
        Ok(())
    }
}
