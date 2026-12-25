//! Écritures de fichiers du vault : atomiques, sans écrasement, copies et liens physiques.

use nemo_fs::ReadablePath;
use nemo_fs::scratch::partial::PartialFile;

use super::*;

impl Vault {
    /// Écrit par fichier temporaire puis renommage dans le même dossier
    /// (`nemo_fs::write_atomic`), avec les droits par défaut du processus.
    pub fn write_atomic(
        &self,
        relative: impl AsRef<Path>,
        contents: &[u8],
    ) -> Result<PathBuf, VaultError> {
        let destination = self.resolve_relative(relative)?;
        self.ensure_available_space(contents.len() as u64)?;
        let parent =
            destination.parent().ok_or_else(|| VaultError::UnsafePath(destination.readable()))?;
        nemo_fs::create_dir_all_private(parent).map_err(|source| io_error(parent, source))?;
        nemo_fs::write_atomic(&destination, contents, nemo_fs::Mode::Private)
            .map_err(|source| io_error(&destination, source))?;
        Ok(destination)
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
        let parent =
            destination.parent().ok_or_else(|| VaultError::UnsafePath(destination.readable()))?;
        nemo_fs::create_dir_all_private(parent).map_err(|source| io_error(parent, source))?;
        if fs::symlink_metadata(&destination).is_ok() {
            return Err(VaultError::FileExists(destination));
        }
        // Partiel reconnaissable et verrouillé : retiré par le balayage si le processus meurt.
        let mut partial =
            PartialFile::create(parent, "new").map_err(|source| io_error(parent, source))?;
        partial
            .file_mut()
            .write_all(contents)
            .map_err(|source| io_error(partial.path(), source))?;
        partial.sync().map_err(|source| io_error(partial.path(), source))?;
        publish_new(partial, &destination)?;
        if let Ok(directory) = File::open(parent) {
            let _ = directory.sync_all();
        }
        Ok(destination)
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
            return Err(VaultError::refused_vault_file(&existing, &metadata));
        }
        let destination = self.resolve_relative(destination_relative)?;
        let parent =
            destination.parent().ok_or_else(|| VaultError::UnsafePath(destination.readable()))?;
        nemo_fs::create_dir_all_private(parent).map_err(|error| io_error(parent, error))?;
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
            return Err(VaultError::refused_source(source, &metadata));
        }
        let destination = self.resolve_relative(destination_relative)?;
        self.ensure_available_space(metadata.len())?;
        let parent =
            destination.parent().ok_or_else(|| VaultError::UnsafePath(destination.readable()))?;
        let created_parent = fs::symlink_metadata(parent).is_err();
        nemo_fs::create_dir_all_private(parent).map_err(|error| io_error(parent, error))?;
        let copied = Self::copy_into(source, &destination, parent, no_clobber);
        if copied.is_err() && created_parent {
            // Un échec (disque plein, destination existante) ne laisse pas le dossier
            // de ressource que cette copie vient de créer : `remove_dir` refuse un
            // dossier qui contient déjà autre chose.
            let _removed = fs::remove_dir(parent);
        }
        copied
    }

    fn copy_into(
        source: &Path,
        destination: &Path,
        parent: &Path,
        no_clobber: bool,
    ) -> Result<FileFingerprint, VaultError> {
        // Partiel reconnaissable et verrouillé tant que cette copie vit : après un arrêt
        // brutal, `sweep_crash_leftovers` le retire.
        let mut partial =
            PartialFile::create(parent, "copy").map_err(|error| io_error(parent, error))?;
        let mut input = File::open(source).map_err(|error| io_error(source, error))?;
        let mut hasher = Sha256::new();
        let mut size_bytes = 0_u64;
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let count = input.read(&mut buffer).map_err(|error| io_error(source, error))?;
            if count == 0 {
                break;
            }
            partial
                .file_mut()
                .write_all(&buffer[..count])
                .map_err(|error| io_error(partial.path(), error))?;
            hasher.update(&buffer[..count]);
            size_bytes = size_bytes.saturating_add(count as u64);
        }
        partial.sync().map_err(|error| io_error(partial.path(), error))?;
        if no_clobber {
            publish_new(partial, destination)?;
        } else {
            partial.publish_replacing(destination).map_err(|error| io_error(destination, error))?;
        }
        if let Ok(directory) = File::open(parent) {
            let _ = directory.sync_all();
        }
        Ok(FileFingerprint { sha256: hex::encode(hasher.finalize()), size_bytes })
    }
}

/// Publie le partiel sous `destination` sans jamais remplacer un fichier existant : le lien
/// physique échoue atomiquement si la destination existe ; sans liens physiques, la copie
/// est exclusive (`nemo_fs::rename_no_replace`).
pub(super) fn publish_new(partial: PartialFile, destination: &Path) -> Result<(), VaultError> {
    partial.publish_new(destination).map_err(|error| match error.kind() {
        std::io::ErrorKind::AlreadyExists => VaultError::FileExists(destination.to_path_buf()),
        _ => io_error(destination, error),
    })
}
