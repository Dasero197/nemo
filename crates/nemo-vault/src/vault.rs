use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

use chrono::{NaiveDate, Utc};
use chrono_tz::Tz;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{VaultConfig, VaultError};

const CONFIG_FILE: &str = "nemo-vault.toml";
const GITIGNORE: &str = "# Généré par Nemo.\n.nemo/\n**/*.partial\n.env\n.env.*\n!.env.example\n**/materials/**/original.*\n**/materials/**/extracted/\n**/materials/**/derived/audio/\nmodels/\n.cache/\n";
const GITATTRIBUTES: &str = "* text=auto eol=lf\n*.png binary\n*.jpg binary\n*.jpeg binary\n*.m4a binary\n*.wav binary\n*.mp3 binary\n*.mp4 binary\n*.pdf binary\n";

/// Empreinte SHA-256 et taille d'un fichier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFingerprint {
    pub sha256: String,
    pub size_bytes: u64,
}

/// Racine portable d'un ensemble de données Nemo.
#[derive(Debug, Clone)]
pub struct Vault {
    root: PathBuf,
    config: VaultConfig,
    timezone: Tz,
}

impl Vault {
    /// Crée le layout sans écraser une configuration existante.
    pub fn initialize(path: impl AsRef<Path>, timezone: &str) -> Result<Self, VaultError> {
        let requested = path.as_ref();
        fs::create_dir_all(requested).map_err(|source| io_error(requested, source))?;
        let root = fs::canonicalize(requested).map_err(|source| io_error(requested, source))?;
        let restore_marker = root.join(".nemo-restore-in-progress");
        match fs::symlink_metadata(&restore_marker) {
            Ok(_) => return Err(VaultError::RestoreInProgress(restore_marker)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => return Err(io_error(&restore_marker, source)),
        }
        let config_path = root.join(CONFIG_FILE);
        if config_path.exists() {
            return Err(VaultError::AlreadyInitialized(root));
        }
        let parsed_timezone = Self::parse_timezone(timezone)?;
        for relative in [
            ".nemo",
            ".nemo/logs",
            "academic-years",
            "prompts",
            "schemas",
            "glossary",
            "backups-manifests",
        ] {
            let directory = root.join(relative);
            fs::create_dir_all(&directory).map_err(|source| io_error(&directory, source))?;
        }
        let config = VaultConfig {
            schema_version: VaultConfig::CURRENT_SCHEMA_VERSION,
            vault_id: Uuid::now_v7().to_string(),
            timezone: timezone.trim().to_owned(),
            initialized_at: Utc::now(),
        };
        let serialized =
            toml::to_string_pretty(&config).map_err(|error| VaultError::Toml(error.to_string()))?;
        write_new_file(&config_path, serialized.as_bytes())?;
        write_if_absent(&root.join(".gitignore"), GITIGNORE.as_bytes())?;
        write_if_absent(&root.join(".gitattributes"), GITATTRIBUTES.as_bytes())?;
        Ok(Self { root, config, timezone: parsed_timezone })
    }

    /// Ouvre un vault et valide la version de configuration.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, VaultError> {
        let requested = path.as_ref();
        let root = fs::canonicalize(requested).map_err(|source| io_error(requested, source))?;
        let restore_marker = root.join(".nemo-restore-in-progress");
        match fs::symlink_metadata(&restore_marker) {
            Ok(_) => return Err(VaultError::RestoreInProgress(restore_marker)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => return Err(io_error(&restore_marker, source)),
        }
        let config_path = root.join(CONFIG_FILE);
        let raw =
            fs::read_to_string(&config_path).map_err(|source| io_error(&config_path, source))?;
        let config: VaultConfig =
            toml::from_str(&raw).map_err(|error| VaultError::InvalidConfig(error.to_string()))?;
        if config.schema_version != VaultConfig::CURRENT_SCHEMA_VERSION {
            return Err(VaultError::InvalidConfig(format!(
                "version {} non prise en charge (attendue {})",
                config.schema_version,
                VaultConfig::CURRENT_SCHEMA_VERSION
            )));
        }
        let timezone = Self::parse_timezone(&config.timezone)?;
        Ok(Self { root, config, timezone })
    }

    /// Racine canonique du vault.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Configuration non secrète.
    #[must_use]
    pub const fn config(&self) -> &VaultConfig {
        &self.config
    }

    /// Date courante dans le fuseau IANA configuré pour ce vault.
    #[must_use]
    pub fn local_date(&self) -> NaiveDate {
        Utc::now().with_timezone(&self.timezone).date_naive()
    }

    /// Valide un identifiant de fuseau IANA avant de le persister.
    pub fn validate_timezone(value: &str) -> Result<(), VaultError> {
        Self::parse_timezone(value).map(|_| ())
    }

    fn parse_timezone(value: &str) -> Result<Tz, VaultError> {
        value.trim().parse::<Tz>().map_err(|_| {
            VaultError::InvalidConfig(format!("fuseau horaire IANA inconnu : `{}`", value.trim()))
        })
    }

    /// Chemin de la base SQLite active, exclue de Git.
    #[must_use]
    pub fn database_path(&self) -> PathBuf {
        self.root.join(".nemo").join("state.sqlite3")
    }

    /// Résout un chemin relatif en rejetant `..`, les chemins absolus et les symlinks.
    pub fn resolve_relative(&self, relative: impl AsRef<Path>) -> Result<PathBuf, VaultError> {
        let relative = relative.as_ref();
        if relative.is_absolute() {
            return Err(VaultError::UnsafePath(relative.display().to_string()));
        }
        let mut candidate = self.root.clone();
        for component in relative.components() {
            match component {
                Component::Normal(part) => candidate.push(part),
                Component::CurDir => continue,
                _ => return Err(VaultError::UnsafePath(relative.display().to_string())),
            }
            match fs::symlink_metadata(&candidate) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    return Err(VaultError::UnsafePath(relative.display().to_string()));
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => return Err(io_error(&candidate, source)),
            }
        }
        Ok(candidate)
    }

    /// Crée un répertoire interne après validation de tous ses segments.
    pub fn ensure_directory(&self, relative: impl AsRef<Path>) -> Result<PathBuf, VaultError> {
        let directory = self.resolve_relative(relative)?;
        fs::create_dir_all(&directory).map_err(|source| io_error(&directory, source))?;
        Ok(directory)
    }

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

    /// Supprime un fichier relatif au vault après revalidation du chemin.
    pub fn remove_file(&self, relative: impl AsRef<Path>) -> Result<(), VaultError> {
        let path = self.resolve_relative(relative)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(io_error(&path, source)),
        }
    }

    /// Calcule SHA-256 et taille sans altérer le fichier.
    pub fn fingerprint_file(path: impl AsRef<Path>) -> Result<FileFingerprint, VaultError> {
        let path = path.as_ref();
        let metadata = fs::symlink_metadata(path).map_err(|source| io_error(path, source))?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(VaultError::UnsafePath(path.display().to_string()));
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
            size_bytes = size_bytes.saturating_add(count as u64);
        }
        Ok(FileFingerprint { sha256: hex::encode(hasher.finalize()), size_bytes })
    }

    /// Vérifie que `.nemo` est inscriptible.
    pub fn writable_probe(&self) -> Result<(), VaultError> {
        let probe = self.root.join(".nemo").join(format!("doctor-{}.tmp", Uuid::now_v7()));
        write_new_file(&probe, b"nemo-doctor")?;
        fs::remove_file(&probe).map_err(|source| io_error(&probe, source))
    }

    /// Espace disponible pour les écritures sur le volume du vault.
    pub fn available_space_bytes(&self) -> Result<u64, VaultError> {
        Self::available_space_at(&self.root)
    }

    /// Refuse une écriture dont la taille estimée dépasse l'espace disponible.
    pub fn ensure_available_space(&self, required_bytes: u64) -> Result<(), VaultError> {
        Self::ensure_available_space_at(&self.root, required_bytes)
    }

    /// Espace disponible sur le volume contenant un chemin existant.
    pub fn available_space_at(path: impl AsRef<Path>) -> Result<u64, VaultError> {
        let path = path.as_ref();
        fs2::available_space(path).map_err(|source| io_error(path, source))
    }

    /// Vérifie un prérequis d'écriture sur le volume contenant `path`.
    pub fn ensure_available_space_at(
        path: impl AsRef<Path>,
        required_bytes: u64,
    ) -> Result<(), VaultError> {
        if required_bytes == 0 {
            return Ok(());
        }
        let path = path.as_ref();
        let available_bytes = Self::available_space_at(path)?;
        if required_bytes > available_bytes {
            return Err(VaultError::InsufficientSpace {
                path: path.to_path_buf(),
                required_bytes,
                available_bytes,
            });
        }
        Ok(())
    }
}

fn write_if_absent(path: &Path, contents: &[u8]) -> Result<(), VaultError> {
    if path.exists() {
        return Ok(());
    }
    write_new_file(path, contents)
}
fn write_new_file(path: &Path, contents: &[u8]) -> Result<(), VaultError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|source| io_error(path, source))?;
    file.write_all(contents).map_err(|source| io_error(path, source))?;
    file.sync_all().map_err(|source| io_error(path, source))
}
/// Publie `temp` sous `destination` sans jamais remplacer un fichier existant. Le lien
/// physique échoue atomiquement si la destination existe ; sans liens physiques, un contrôle
/// d'existence précède le renommage.
fn persist_new(temp: &Path, destination: &Path) -> Result<(), VaultError> {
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

fn io_error(path: &Path, source: std::io::Error) -> VaultError {
    VaultError::Io { path: path.to_path_buf(), source }
}

#[cfg(test)]
mod tests {
    use super::{Vault, VaultError};
    use std::path::Path;

    #[test]
    fn vault_layout_and_init_safety() -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = Vault::initialize(temp.path().join("vault"), "Africa/Porto-Novo")?;
        assert!(vault.database_path().parent().is_some_and(Path::exists));
        assert!(vault.root().join("academic-years").is_dir());
        assert!(matches!(
            Vault::initialize(vault.root(), "Africa/Porto-Novo"),
            Err(VaultError::AlreadyInitialized(_))
        ));
        Ok(())
    }

    #[test]
    fn rejects_unknown_timezone() -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        assert!(Vault::initialize(temp.path().join("vault"), "Mars/Olympus").is_err());
        Ok(())
    }

    #[test]
    fn refuses_to_open_a_vault_with_an_incomplete_restore_marker()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = Vault::initialize(temp.path().join("vault"), "Africa/Porto-Novo")?;
        let marker = vault.root().join(".nemo-restore-in-progress");
        std::fs::write(&marker, b"restore-id")?;
        assert!(matches!(Vault::open(vault.root()), Err(VaultError::RestoreInProgress(_))));
        std::fs::remove_file(marker)?;
        assert!(Vault::open(vault.root()).is_ok());

        let incomplete = temp.path().join("incomplete");
        std::fs::create_dir(&incomplete)?;
        std::fs::write(incomplete.join(".nemo-restore-in-progress"), b"restore-id")?;
        assert!(matches!(
            Vault::initialize(&incomplete, "Africa/Porto-Novo"),
            Err(VaultError::RestoreInProgress(_))
        ));
        Ok(())
    }

    #[test]
    fn rejects_path_traversal() -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = Vault::initialize(temp.path().join("vault"), "Africa/Porto-Novo")?;
        assert!(vault.resolve_relative("../outside").is_err());
        assert!(vault.resolve_relative("/etc/passwd").is_err());
        Ok(())
    }

    #[test]
    fn atomic_write_fingerprint_is_consistent() -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = Vault::initialize(temp.path().join("vault"), "Africa/Porto-Novo")?;
        vault.write_atomic("notes/test.md", b"Nemo")?;
        let fingerprint = Vault::fingerprint_file(vault.root().join("notes/test.md"))?;
        assert_eq!(fingerprint.size_bytes, 4);
        assert_eq!(fingerprint.sha256.len(), 64);
        Ok(())
    }

    #[test]
    fn no_clobber_copy_and_hard_link_never_replace_a_file() -> Result<(), Box<dyn std::error::Error>>
    {
        let temp = tempfile::tempdir()?;
        let vault = Vault::initialize(temp.path().join("vault"), "Africa/Porto-Novo")?;
        let source = temp.path().join("source.txt");
        std::fs::write(&source, b"contenu importe")?;
        let copied = vault.copy_file_new(&source, "a/copie.txt")?;
        assert_eq!(copied.size_bytes, 15);
        vault.write_atomic("a/local.txt", b"local")?;
        assert!(matches!(
            vault.copy_file_new(&source, "a/local.txt"),
            Err(VaultError::FileExists(_))
        ));
        assert_eq!(std::fs::read(vault.root().join("a/local.txt"))?, b"local");
        if vault.link_file_new("a/copie.txt", "b/lien.txt")? {
            assert_eq!(std::fs::read(vault.root().join("b/lien.txt"))?, b"contenu importe");
        }
        assert!(matches!(
            vault.link_file_new("a/copie.txt", "a/local.txt"),
            Err(VaultError::FileExists(_))
        ));
        assert_eq!(std::fs::read(vault.root().join("a/local.txt"))?, b"local");
        let leftovers = std::fs::read_dir(vault.root().join("a"))?
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".partial"))
            .count();
        assert_eq!(leftovers, 0);
        Ok(())
    }

    #[test]
    fn reports_available_space_and_rejects_an_impossible_write()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let vault = Vault::initialize(temp.path().join("vault"), "Africa/Porto-Novo")?;
        assert!(vault.available_space_bytes()? > 0);
        assert!(matches!(
            vault.ensure_available_space(u64::MAX),
            Err(VaultError::InsufficientSpace { .. })
        ));
        Ok(())
    }
}
