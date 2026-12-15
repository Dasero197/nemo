//! Écritures de fichiers du vault : atomiques, sans écrasement, copies et liens physiques.

use super::*;

impl Vault {
    /// Écrit par fichier temporaire puis renommage dans le même dossier.
    pub fn write_atomic(
        &self,
        relative: impl AsRef<Path>,
        contents: &[u8],
    ) -> Result<PathBuf, VaultError> {
        let destination = self.resolve_relative(relative)?;
        self.ensure_available_space(contents.len() as u64)?;
        let parent = destination
            .parent()
            .ok_or_else(|| VaultError::UnsafePath(destination.display().to_string()))?;
        fs::create_dir_all(parent).map_err(|source| io_error(parent, source))?;
        let temp = parent.join(format!(".nemo-{}.partial", Uuid::now_v7()));
        let result = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)
                .map_err(|source| io_error(&temp, source))?;
            file.write_all(contents).map_err(|source| io_error(&temp, source))?;
            file.sync_all().map_err(|source| io_error(&temp, source))?;
            fs::rename(&temp, &destination).map_err(|source| io_error(&destination, source))?;
            if let Ok(directory) = File::open(parent) {
                let _ = directory.sync_all();
            }
            Ok(destination.clone())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }

    /// Crée un fichier qui ne doit pas exister (artefact immuable), lisible par
    /// son seul propriétaire sous Unix. Le contenu est écrit et synchronisé dans un
    /// fichier temporaire du même dossier, puis publié sans jamais remplacer un
    /// fichier : un arrêt brutal ne laisse jamais de fichier final tronqué.
    pub fn write_new(
        &self,
        relative: impl AsRef<Path>,
        contents: &[u8],
    ) -> Result<PathBuf, VaultError> {
        let destination = self.resolve_relative(relative)?;
        self.ensure_available_space(contents.len() as u64)?;
        let parent = destination
            .parent()
            .ok_or_else(|| VaultError::UnsafePath(destination.display().to_string()))?;
        fs::create_dir_all(parent).map_err(|source| io_error(parent, source))?;
        if fs::symlink_metadata(&destination).is_ok() {
            return Err(VaultError::FileExists(destination));
        }
        let temp = parent.join(format!(".nemo-{}.partial", Uuid::now_v7()));
        let result = (|| {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temp).map_err(|source| io_error(&temp, source))?;
            file.write_all(contents).map_err(|source| io_error(&temp, source))?;
            file.sync_all().map_err(|source| io_error(&temp, source))?;
            drop(file);
            persist_new(&temp, &destination)?;
            if let Ok(directory) = File::open(parent) {
                let _ = directory.sync_all();
            }
            Ok(destination.clone())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }

    /// Copie un fichier vers un chemin du vault qui ne doit pas exister : le fichier final
    /// n'apparaît que complet, et un fichier apparu entre-temps n'est jamais remplacé.
    pub fn copy_file_new(
        &self,
        source: impl AsRef<Path>,
        destination_relative: impl AsRef<Path>,
    ) -> Result<FileFingerprint, VaultError> {
        self.copy_file(source.as_ref(), destination_relative.as_ref(), true)
    }

    /// Crée `destination_relative` comme lien physique vers `existing_relative`, sans jamais
    /// remplacer un fichier. Retourne `false` si le système de fichiers ne permet pas le lien
    /// (autre volume, système sans liens physiques) : l'appelant copie alors le fichier.
    pub fn link_file_new(
        &self,
        existing_relative: impl AsRef<Path>,
        destination_relative: impl AsRef<Path>,
    ) -> Result<bool, VaultError> {
        let existing = self.resolve_relative(existing_relative)?;
        let metadata =
            fs::symlink_metadata(&existing).map_err(|error| io_error(&existing, error))?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(VaultError::UnsafePath(existing.display().to_string()));
        }
        let destination = self.resolve_relative(destination_relative)?;
        let parent = destination
            .parent()
            .ok_or_else(|| VaultError::UnsafePath(destination.display().to_string()))?;
        fs::create_dir_all(parent).map_err(|error| io_error(parent, error))?;
        match fs::hard_link(&existing, &destination) {
            Ok(()) => {
                if let Ok(directory) = File::open(parent) {
                    let _ = directory.sync_all();
                }
                Ok(true)
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                Err(VaultError::FileExists(destination))
            }
            Err(_) => Ok(false),
        }
    }

    /// Copie un fichier vers le vault sans modifier l'original et calcule son empreinte.
    pub fn copy_file_atomic(
        &self,
        source: impl AsRef<Path>,
        destination_relative: impl AsRef<Path>,
    ) -> Result<FileFingerprint, VaultError> {
        self.copy_file(source.as_ref(), destination_relative.as_ref(), false)
    }

    fn copy_file(
        &self,
        source: &Path,
        destination_relative: &Path,
        no_clobber: bool,
    ) -> Result<FileFingerprint, VaultError> {
        let metadata = fs::symlink_metadata(source).map_err(|error| io_error(source, error))?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(VaultError::UnsafePath(source.display().to_string()));
        }
        let destination = self.resolve_relative(destination_relative)?;
        self.ensure_available_space(metadata.len())?;
        let parent = destination
            .parent()
            .ok_or_else(|| VaultError::UnsafePath(destination.display().to_string()))?;
        fs::create_dir_all(parent).map_err(|error| io_error(parent, error))?;
        let temp = parent.join(format!(".nemo-{}.partial", Uuid::now_v7()));
        let result = (|| {
            let mut input = File::open(source).map_err(|error| io_error(source, error))?;
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)
                .map_err(|error| io_error(&temp, error))?;
            let mut hasher = Sha256::new();
            let mut size_bytes = 0_u64;
            let mut buffer = [0_u8; 64 * 1024];
            loop {
                let count = input.read(&mut buffer).map_err(|error| io_error(source, error))?;
                if count == 0 {
                    break;
                }
                output.write_all(&buffer[..count]).map_err(|error| io_error(&temp, error))?;
                hasher.update(&buffer[..count]);
                size_bytes = size_bytes.saturating_add(count as u64);
            }
            output.sync_all().map_err(|error| io_error(&temp, error))?;
            drop(output);
            if no_clobber {
                persist_new(&temp, &destination)?;
            } else {
                fs::rename(&temp, &destination).map_err(|error| io_error(&destination, error))?;
            }
            if let Ok(directory) = File::open(parent) {
                let _ = directory.sync_all();
            }
            Ok(FileFingerprint { sha256: hex::encode(hasher.finalize()), size_bytes })
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }
}

/// Publie `temp` sous `destination` sans jamais remplacer un fichier existant. Le lien
/// physique échoue atomiquement si la destination existe ; sans liens physiques, un contrôle
/// d'existence précède le renommage.
pub(super) fn persist_new(temp: &Path, destination: &Path) -> Result<(), VaultError> {
    match fs::hard_link(temp, destination) {
        Ok(()) => {
            let _ = fs::remove_file(temp);
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(VaultError::FileExists(destination.to_path_buf()))
        }
        Err(_) => {
            if fs::symlink_metadata(destination).is_ok() {
                return Err(VaultError::FileExists(destination.to_path_buf()));
            }
            fs::rename(temp, destination).map_err(|error| io_error(destination, error))
        }
    }
}
