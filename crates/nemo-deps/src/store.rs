//! Stockage des ressources gérées par Nemo : `<racine>/<clé>/<version>/`,
//! reçu d'installation, verrou par ressource et bascule atomique de version.

use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{DepsError, ErrorKind, Result};
use crate::integrity::{DigestAlgorithm, hash_file};

const RECEIPT_FILE: &str = ".nemo-receipt.json";
const CURRENT_FILE: &str = "current.json";
const LOCK_FILE: &str = ".lock";
const STAGING_PREFIX: &str = ".staging-";
const DOWNLOADS_DIR: &str = ".downloads";
const RECEIPT_SCHEMA_VERSION: u32 = 1;

/// Clé d'une ressource dans le stockage : segments `[a-z0-9][a-z0-9._-]*`
/// séparés par `/` (au plus quatre).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ResourceKey(String);

impl ResourceKey {
    pub fn new(value: &str) -> Result<Self> {
        let valid_segment = |segment: &str| {
            let mut bytes = segment.bytes();
            bytes.next().is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit())
                && bytes.all(|byte| {
                    byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || matches!(byte, b'.' | b'_' | b'-')
                })
        };
        let segments = value.split('/').collect::<Vec<_>>();
        if segments.is_empty()
            || segments.len() > 4
            || !segments.iter().all(|segment| valid_segment(segment))
        {
            return Err(DepsError::new(
                ErrorKind::InvalidCatalog,
                format!("clé de ressource invalide : {value}"),
            ));
        }
        Ok(Self(value.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Clé issue d'un identifiant du catalogue compilé (déjà conforme).
    pub(crate) fn from_catalog(value: &'static str) -> Self {
        Self(value.to_owned())
    }
}

impl TryFrom<String> for ResourceKey {
    type Error = DepsError;

    fn try_from(value: String) -> Result<Self> {
        Self::new(&value)
    }
}

impl From<ResourceKey> for String {
    fn from(key: ResourceKey) -> Self {
        key.0
    }
}

impl std::fmt::Display for ResourceKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Valide un nom de version utilisable comme dossier.
pub fn validate_version(version: &str) -> Result<()> {
    let valid = !version.is_empty()
        && version.len() <= 128
        && version.bytes().next().is_some_and(|first| first.is_ascii_alphanumeric())
        && version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b'+'));
    if valid {
        Ok(())
    } else {
        Err(DepsError::new(ErrorKind::InvalidCatalog, format!("version invalide : {version}")))
    }
}

/// Origine d'une installation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptSource {
    /// `github_release`, `download`, `build`…
    pub kind: String,
    /// URL, dépôt et tag, ou commit.
    pub location: String,
    pub digest: Option<String>,
}

/// Fichier installé et son empreinte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

/// Reçu d'installation, écrit avant publication.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub schema_version: u32,
    pub key: ResourceKey,
    pub version: String,
    pub target: String,
    pub source: ReceiptSource,
    /// Secondes depuis l'époque Unix.
    pub installed_at: u64,
    /// Exécutable principal, relatif au dossier de version.
    pub entry_point: Option<String>,
    pub files: Vec<ReceiptFile>,
    /// Liens symboliques internes (chemin, cible).
    #[serde(default)]
    pub links: Vec<(String, String)>,
}

/// Ressource publiée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub key: ResourceKey,
    pub version: String,
    pub directory: PathBuf,
    pub entry_point: Option<PathBuf>,
    pub receipt: Receipt,
}

/// Ressource retirée du magasin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    pub key: ResourceKey,
    /// Version courante au moment du retrait, si son pointeur était lisible.
    pub version: Option<String>,
    pub directory: PathBuf,
}

/// Résultat d'une revérification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VerifyReport {
    pub key: ResourceKey,
    pub version: String,
    pub checked_files: usize,
    pub problems: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct CurrentPointer {
    version: String,
}

/// Verrou exclusif d'une ressource, libéré à la destruction.
#[derive(Debug)]
pub struct ResourceLock {
    key: ResourceKey,
    directory: PathBuf,
    file: File,
}

impl ResourceLock {
    #[must_use]
    pub fn directory(&self) -> &Path {
        &self.directory
    }
}

impl Drop for ResourceLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}

/// Dossier de préparation, supprimé s'il n'est pas publié.
#[derive(Debug)]
pub struct Staging {
    path: PathBuf,
    published: bool,
}

impl Staging {
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.published {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// Racine du stockage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceStore {
    root: PathBuf,
}

impl ResourceStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn resource_directory(&self, key: &ResourceKey) -> PathBuf {
        key.as_str().split('/').fold(self.root.clone(), |path, segment| path.join(segment))
    }

    /// Crée la racine et les dossiers de la clé sans traverser de lien.
    fn ensure_resource_directory(&self, key: &ResourceKey) -> Result<PathBuf> {
        std::fs::create_dir_all(&self.root).map_err(|error| {
            DepsError::io(format!("création de {}", self.root.display()), &error)
        })?;
        let mut current = self.root.clone();
        for segment in key.as_str().split('/') {
            current.push(segment);
            match std::fs::symlink_metadata(&current) {
                Ok(metadata) if metadata.is_dir() => {}
                Ok(_) => {
                    return Err(DepsError::new(
                        ErrorKind::Conflict,
                        format!("{} n'est pas un dossier ordinaire", current.display()),
                    ));
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    std::fs::create_dir(&current).map_err(|error| {
                        DepsError::io(format!("création de {}", current.display()), &error)
                    })?;
                }
                Err(error) => {
                    return Err(DepsError::io(
                        format!("inspection de {}", current.display()),
                        &error,
                    ));
                }
            }
        }
        Ok(current)
    }

    /// Verrou exclusif ; échoue immédiatement si une autre opération le tient.
    pub fn lock(&self, key: &ResourceKey) -> Result<ResourceLock> {
        let directory = self.ensure_resource_directory(key)?;
        let path = directory.join(LOCK_FILE);
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|error| DepsError::io(format!("ouverture de {}", path.display()), &error))?;
        file.try_lock_exclusive().map_err(|_| {
            DepsError::new(
                ErrorKind::Conflict,
                format!("une autre opération Nemo modifie déjà {key}"),
            )
        })?;
        Ok(ResourceLock { key: key.clone(), directory, file })
    }

    /// Dossier de préparation isolé, sur le même système de fichiers que la
    /// destination pour permettre un renommage atomique.
    pub fn staging(&self, lock: &ResourceLock) -> Result<Staging> {
        let directory = tempfile::Builder::new()
            .prefix(STAGING_PREFIX)
            .tempdir_in(&lock.directory)
            .map_err(|error| DepsError::io("création du dossier de préparation", &error))?;
        Ok(Staging { path: directory.keep(), published: false })
    }

    /// Dossier de travail temporaire de la ressource (extraction, compilation),
    /// supprimé à la destruction.
    pub fn work_directory(&self, lock: &ResourceLock) -> Result<tempfile::TempDir> {
        tempfile::Builder::new()
            .prefix(STAGING_PREFIX)
            .tempdir_in(&lock.directory)
            .map_err(|error| DepsError::io("création du dossier de travail", &error))
    }

    /// Adopte comme préparation un dossier situé dans le dossier de la
    /// ressource (par exemple la racine d'un bundle extrait).
    pub fn adopt(&self, lock: &ResourceLock, directory: &Path) -> Result<Staging> {
        if directory.parent().is_none_or(|parent| !parent.starts_with(&lock.directory)) {
            return Err(DepsError::new(
                ErrorKind::Conflict,
                format!("{} est hors du dossier de la ressource", directory.display()),
            ));
        }
        let staging = self.staging(lock)?;
        std::fs::remove_dir(staging.path())
            .map_err(|error| DepsError::io("préparation de l'adoption", &error))?;
        std::fs::rename(directory, staging.path()).map_err(|error| {
            DepsError::io(format!("adoption de {}", directory.display()), &error)
        })?;
        Ok(staging)
    }

    /// Dossier des téléchargements repris d'une tentative à l'autre.
    pub fn downloads(&self, lock: &ResourceLock) -> Result<PathBuf> {
        let path = lock.directory.join(DOWNLOADS_DIR);
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() => Ok(path),
            Ok(_) => Err(DepsError::new(
                ErrorKind::Conflict,
                format!("{} n'est pas un dossier", path.display()),
            )),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(&path).map_err(|error| {
                    DepsError::io(format!("création de {}", path.display()), &error)
                })?;
                Ok(path)
            }
            Err(error) => Err(DepsError::io(format!("inspection de {}", path.display()), &error)),
        }
    }

    /// Publie le contenu préparé comme nouvelle version courante.
    pub fn publish(
        &self,
        lock: &ResourceLock,
        staging: Staging,
        version: &str,
        target: &str,
        source: ReceiptSource,
        entry_point: Option<&str>,
    ) -> Result<Installed> {
        validate_version(version)?;
        if let Some(entry) = entry_point {
            let path = staging.path().join(entry);
            let metadata = std::fs::symlink_metadata(&path).map_err(|_| {
                DepsError::new(
                    ErrorKind::VerificationFailed,
                    format!("point d'entrée absent : {entry}"),
                )
            })?;
            if !metadata.is_file() {
                return Err(DepsError::new(
                    ErrorKind::VerificationFailed,
                    format!("le point d'entrée {entry} n'est pas un fichier ordinaire"),
                ));
            }
        }
        let (files, links) = manifest(staging.path())?;
        let receipt = Receipt {
            schema_version: RECEIPT_SCHEMA_VERSION,
            key: lock.key.clone(),
            version: version.to_owned(),
            target: target.to_owned(),
            source,
            installed_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_secs())
                .unwrap_or(0),
            entry_point: entry_point.map(str::to_owned),
            files,
            links,
        };
        write_json_synced(&staging.path().join(RECEIPT_FILE), &receipt)?;

        let destination = lock.directory.join(version);
        let displaced = if std::fs::symlink_metadata(&destination).is_ok() {
            let aside =
                lock.directory.join(format!(".replaced-{version}-{}", receipt.installed_at));
            std::fs::rename(&destination, &aside).map_err(|error| {
                DepsError::io(format!("mise de côté de {}", destination.display()), &error)
            })?;
            Some(aside)
        } else {
            None
        };
        let mut staging = staging;
        if let Err(error) = std::fs::rename(&staging.path, &destination) {
            if let Some(aside) = &displaced {
                let _ = std::fs::rename(aside, &destination);
            }
            return Err(DepsError::io(format!("publication de {}", destination.display()), &error));
        }
        staging.published = true;
        write_json_synced(
            &lock.directory.join(CURRENT_FILE),
            &CurrentPointer { version: version.to_owned() },
        )?;
        if let Some(aside) = displaced {
            let _ = std::fs::remove_dir_all(aside);
        }
        // La version précédente reste en place : `prune` la retire une fois la
        // nouvelle confirmée, `roll_back` la rétablit sinon.
        self.cleanup(lock, false)?;
        Ok(Installed {
            key: lock.key.clone(),
            version: version.to_owned(),
            entry_point: entry_point.map(|entry| destination.join(entry)),
            directory: destination,
            receipt,
        })
    }

    /// Version courante d'une ressource, si elle est publiée.
    pub fn current(&self, key: &ResourceKey) -> Result<Option<Installed>> {
        let directory = self.resource_directory(key);
        let pointer_path = directory.join(CURRENT_FILE);
        let pointer: CurrentPointer = match read_json(&pointer_path)? {
            Some(pointer) => pointer,
            None => return Ok(None),
        };
        validate_version(&pointer.version)?;
        let version_directory = directory.join(&pointer.version);
        let Some(receipt) = read_json::<Receipt>(&version_directory.join(RECEIPT_FILE))? else {
            return Ok(None);
        };
        if receipt.key != *key || receipt.version != pointer.version {
            return Err(DepsError::new(
                ErrorKind::Conflict,
                format!("reçu incohérent pour {key} ({})", version_directory.display()),
            ));
        }
        let entry_point = receipt.entry_point.as_deref().map(|entry| version_directory.join(entry));
        Ok(Some(Installed {
            key: key.clone(),
            version: pointer.version,
            directory: version_directory,
            entry_point,
            receipt,
        }))
    }

    /// Revérifie la présence, la taille et l'empreinte de chaque fichier.
    pub fn verify(&self, key: &ResourceKey) -> Result<Option<VerifyReport>> {
        let Some(installed) = self.current(key)? else {
            return Ok(None);
        };
        let mut problems = Vec::new();
        for file in &installed.receipt.files {
            let path = installed.directory.join(&file.path);
            match std::fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.is_file() && metadata.len() == file.size => {
                    match hash_file(&path, DigestAlgorithm::Sha256) {
                        Ok(hash) if hash == file.sha256 => {}
                        Ok(_) => problems.push(format!("{} modifié", file.path)),
                        Err(error) => problems.push(format!("{} illisible : {error}", file.path)),
                    }
                }
                Ok(_) => problems.push(format!("{} modifié ou remplacé", file.path)),
                Err(_) => problems.push(format!("{} absent", file.path)),
            }
        }
        for (link, target) in &installed.receipt.links {
            let path = installed.directory.join(link);
            if std::fs::read_link(&path).ok().as_deref() != Some(Path::new(target)) {
                problems.push(format!("lien {link} modifié ou absent"));
            }
        }
        Ok(Some(VerifyReport {
            key: key.clone(),
            version: installed.version,
            checked_files: installed.receipt.files.len(),
            problems,
        }))
    }

    /// Supprime une ressource gérée : seulement les dossiers dont le reçu
    /// confirme l'appartenance, jamais un fichier inconnu.
    pub fn remove(&self, key: &ResourceKey) -> Result<Option<Removal>> {
        let directory = self.resource_directory(key);
        if std::fs::symlink_metadata(&directory).is_err() {
            return Ok(None);
        }
        let lock = self.lock(key)?;
        // Un pointeur ou un reçu illisible ne doit pas empêcher le retrait.
        let version = self.current(key).ok().flatten().map(|installed| installed.version);
        let pointer = lock.directory.join(CURRENT_FILE);
        let mut removed = pointer.exists();
        if removed {
            std::fs::remove_file(&pointer).map_err(|error| {
                DepsError::io(format!("suppression de {}", pointer.display()), &error)
            })?;
        }
        let entries = std::fs::read_dir(&lock.directory).map_err(|error| {
            DepsError::io(format!("lecture de {}", lock.directory.display()), &error)
        })?;
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            // Seuls les dossiers de travail du magasin et les versions dont le
            // reçu nomme cette ressource sont retirés ; le reste n'est jamais touché.
            let work = name.starts_with(STAGING_PREFIX)
                || name.starts_with(".replaced-")
                || name == DOWNLOADS_DIR;
            let version = read_json::<Receipt>(&path.join(RECEIPT_FILE))
                .ok()
                .flatten()
                .is_some_and(|receipt| receipt.key == *key);
            if work || version {
                std::fs::remove_dir_all(&path).map_err(|error| {
                    DepsError::io(format!("suppression de {}", path.display()), &error)
                })?;
                removed |= !work;
            }
        }
        // Le verrou est retiré tant qu'il est tenu : une opération concurrente
        // échoue sur l'ancien fichier ou repart d'un nouveau, jamais les deux.
        let _ = std::fs::remove_file(lock.directory.join(LOCK_FILE));
        drop(lock);
        let _ = std::fs::remove_dir(&directory);
        Ok(removed.then(|| Removal { key: key.clone(), version, directory }))
    }

    /// Ressources publiées sous la racine.
    pub fn list(&self) -> Result<Vec<Installed>> {
        let mut installed = Vec::new();
        self.collect(&self.root, 0, &mut installed)?;
        installed.sort_by(|left, right| left.key.cmp(&right.key));
        Ok(installed)
    }

    fn collect(
        &self,
        directory: &Path,
        depth: usize,
        installed: &mut Vec<Installed>,
    ) -> Result<()> {
        if depth > 4 {
            return Ok(());
        }
        let Ok(entries) = std::fs::read_dir(directory) else {
            return Ok(());
        };
        if depth > 0 && directory.join(CURRENT_FILE).is_file() {
            let relative = directory
                .strip_prefix(&self.root)
                .ok()
                .and_then(Path::to_str)
                .map(|path| path.replace('\\', "/"));
            if let Some(key) = relative.and_then(|relative| ResourceKey::new(&relative).ok()) {
                if let Some(resource) = self.current(&key)? {
                    installed.push(resource);
                }
            }
            return Ok(());
        }
        for entry in entries.flatten() {
            let name = entry.file_name();
            if entry.file_type().is_ok_and(|kind| kind.is_dir())
                && !name.to_string_lossy().starts_with('.')
            {
                self.collect(&entry.path(), depth.saturating_add(1), installed)?;
            }
        }
        Ok(())
    }

    /// Retire les préparations abandonnées et les versions non courantes.
    /// Retire les versions qui ne sont plus courantes, après confirmation de
    /// la version publiée. Un binaire en cours d'exécution peut empêcher la
    /// suppression sous Windows : le nettoyage suivant s'en chargera.
    pub fn prune(&self, lock: &ResourceLock) -> Result<()> {
        self.cleanup(lock, true)
    }

    /// Annule une publication qui n'a pas passé sa vérification : la version
    /// précédente redevient courante si elle existe encore, puis la version
    /// refusée est retirée.
    pub fn roll_back(
        &self,
        lock: &ResourceLock,
        refused: &Installed,
        previous: Option<&str>,
    ) -> Result<()> {
        let pointer = lock.directory.join(CURRENT_FILE);
        let restorable = previous.filter(|version| {
            *version != refused.version
                && read_json::<Receipt>(&lock.directory.join(version).join(RECEIPT_FILE))
                    .ok()
                    .flatten()
                    .is_some_and(|receipt| receipt.key == lock.key)
        });
        match restorable {
            Some(version) => {
                write_json_synced(&pointer, &CurrentPointer { version: version.to_owned() })?;
            }
            None if pointer.exists() => std::fs::remove_file(&pointer).map_err(|error| {
                DepsError::io(format!("suppression de {}", pointer.display()), &error)
            })?,
            None => {}
        }
        std::fs::remove_dir_all(&refused.directory).map_err(|error| {
            DepsError::io(format!("suppression de {}", refused.directory.display()), &error)
        })
    }

    fn cleanup(&self, lock: &ResourceLock, stale_versions: bool) -> Result<()> {
        let current = self.current(&lock.key)?.map(|installed| installed.version);
        let Ok(entries) = std::fs::read_dir(&lock.directory) else {
            return Ok(());
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let stale_version = stale_versions
                && !name.starts_with('.')
                && current.as_deref() != Some(name.as_str())
                && read_json::<Receipt>(&entry.path().join(RECEIPT_FILE))
                    .ok()
                    .flatten()
                    .is_some_and(|receipt| receipt.key == lock.key);
            if name.starts_with(STAGING_PREFIX) || name.starts_with(".replaced-") || stale_version {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
        Ok(())
    }
}

type Manifest = (Vec<ReceiptFile>, Vec<(String, String)>);

fn manifest(root: &Path) -> Result<Manifest> {
    let mut files = Vec::new();
    let mut links = Vec::new();
    walk(root, root, &mut files, &mut links)?;
    files.sort_by(|left, right| left.path.cmp(&right.path));
    links.sort();
    Ok((files, links))
}

fn walk(
    root: &Path,
    directory: &Path,
    files: &mut Vec<ReceiptFile>,
    links: &mut Vec<(String, String)>,
) -> Result<()> {
    let entries = std::fs::read_dir(directory)
        .map_err(|error| DepsError::io(format!("lecture de {}", directory.display()), &error))?;
    for entry in entries {
        let entry = entry.map_err(|error| DepsError::io("lecture de l'arborescence", &error))?;
        let path = entry.path();
        let relative = path
            .strip_prefix(root)
            .ok()
            .and_then(Path::to_str)
            .map(|relative| relative.replace('\\', "/"))
            .ok_or_else(|| {
                DepsError::new(
                    ErrorKind::InvalidArchive,
                    format!("nom de fichier non UTF-8 : {}", path.display()),
                )
            })?;
        let kind = entry
            .file_type()
            .map_err(|error| DepsError::io(format!("inspection de {}", path.display()), &error))?;
        if kind.is_symlink() {
            let target = std::fs::read_link(&path).map_err(|error| {
                DepsError::io(format!("lecture du lien {}", path.display()), &error)
            })?;
            links.push((relative, target.to_string_lossy().into_owned()));
        } else if kind.is_dir() {
            walk(root, &path, files, links)?;
        } else if kind.is_file() {
            let size = entry
                .metadata()
                .map_err(|error| {
                    DepsError::io(format!("inspection de {}", path.display()), &error)
                })?
                .len();
            files.push(ReceiptFile {
                path: relative,
                size,
                sha256: hash_file(&path, DigestAlgorithm::Sha256)?,
            });
        }
    }
    Ok(())
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => {
            return Err(DepsError::new(
                ErrorKind::Conflict,
                format!("{} n'est pas un fichier ordinaire", path.display()),
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(DepsError::io(format!("inspection de {}", path.display()), &error));
        }
    }
    let bytes = std::fs::read(path)
        .map_err(|error| DepsError::io(format!("lecture de {}", path.display()), &error))?;
    serde_json::from_slice(&bytes).map(Some).map_err(|error| {
        DepsError::new(ErrorKind::Conflict, format!("{} illisible : {error}", path.display()))
    })
}

fn write_json_synced(path: &Path, value: &impl Serialize) -> Result<()> {
    let parent = path.parent().unwrap_or(path);
    let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(|error| {
        DepsError::io(format!("fichier temporaire dans {}", parent.display()), &error)
    })?;
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| {
        DepsError::new(ErrorKind::Io, format!("sérialisation de {} : {error}", path.display()))
    })?;
    temporary
        .write_all(&bytes)
        .map_err(|error| DepsError::io(format!("écriture de {}", path.display()), &error))?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|error| DepsError::io(format!("synchronisation de {}", path.display()), &error))?;
    temporary.persist(path).map_err(|error| {
        DepsError::io(format!("publication de {}", path.display()), &error.error)
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    fn source() -> ReceiptSource {
        ReceiptSource { kind: "test".to_owned(), location: "local".to_owned(), digest: None }
    }

    fn stage(store: &ResourceStore, lock: &ResourceLock, content: &[u8]) -> Result<Staging> {
        let staging = store.staging(lock)?;
        std::fs::create_dir(staging.path().join("bin"))
            .map_err(|error| DepsError::io("bin", &error))?;
        std::fs::write(staging.path().join("bin/tool"), content)
            .map_err(|error| DepsError::io("tool", &error))?;
        Ok(staging)
    }

    #[test]
    fn keys_and_versions_are_validated() {
        assert!(ResourceKey::new("typst").is_ok());
        assert!(ResourceKey::new("asr-models/faster-whisper/small").is_ok());
        for invalid in ["", "Typst", "../x", "a//b", "a/./b", ".hidden", "a b"] {
            assert!(ResourceKey::new(invalid).is_err(), "{invalid}");
        }
        assert!(validate_version("v0.15.1").is_ok());
        assert!(validate_version("1.0.0+build.2").is_ok());
        for invalid in ["", "..", ".v1", "v1/2", "v1 2"] {
            assert!(validate_version(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn publication_writes_a_receipt_and_switches_versions_atomically() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path().join("resources"));
        let key = ResourceKey::new("typst")?;
        let lock = store.lock(&key)?;
        let installed = store.publish(
            &lock,
            stage(&store, &lock, b"v1")?,
            "v1",
            "linux-x86_64-gnu",
            source(),
            Some("bin/tool"),
        )?;
        assert_eq!(
            installed.entry_point.as_deref().map(std::fs::read).transpose()?,
            Some(b"v1".to_vec())
        );
        assert_eq!(installed.receipt.files.len(), 1);

        let second = store.publish(
            &lock,
            stage(&store, &lock, b"v2")?,
            "v2",
            "linux-x86_64-gnu",
            source(),
            Some("bin/tool"),
        )?;
        assert_eq!(store.current(&key)?.map(|current| current.version), Some("v2".to_owned()));
        assert!(installed.directory.exists(), "l'ancienne version attend la confirmation");
        store.prune(&lock)?;
        drop(lock);
        assert!(!installed.directory.exists(), "l'ancienne version est retirée");
        assert!(second.directory.exists());
        // Aucune préparation abandonnée.
        let leftovers = std::fs::read_dir(store.root().join("typst"))?
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(STAGING_PREFIX))
            .count();
        assert_eq!(leftovers, 0);
        Ok(())
    }

    #[test]
    fn a_refused_publication_restores_the_previous_version() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path());
        let key = ResourceKey::new("tool")?;
        let lock = store.lock(&key)?;
        let first =
            store.publish(&lock, stage(&store, &lock, b"v1")?, "v1", "t", source(), None)?;
        let refused =
            store.publish(&lock, stage(&store, &lock, b"v2")?, "v2", "t", source(), None)?;
        store.roll_back(&lock, &refused, Some("v1"))?;
        drop(lock);
        assert_eq!(store.current(&key)?.map(|current| current.version), Some("v1".to_owned()));
        assert!(first.directory.exists());
        assert!(!refused.directory.exists());
        Ok(())
    }

    #[test]
    fn a_second_operation_cannot_take_the_lock() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path());
        let key = ResourceKey::new("worker")?;
        let lock = store.lock(&key)?;
        assert_eq!(
            store.lock(&key).map(|_| ()).map_err(|error| error.kind),
            Err(ErrorKind::Conflict)
        );
        drop(lock);
        assert!(store.lock(&key).is_ok());
        Ok(())
    }

    #[test]
    fn verification_detects_tampering_and_removal_keeps_unknown_files() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path());
        let key = ResourceKey::new("tool")?;
        let lock = store.lock(&key)?;
        let installed = store.publish(
            &lock,
            stage(&store, &lock, b"ok")?,
            "1.0.0",
            "t",
            source(),
            Some("bin/tool"),
        )?;
        drop(lock);
        assert_eq!(store.verify(&key)?.map(|report| report.problems.len()), Some(0));
        std::fs::write(installed.directory.join("bin/tool"), b"ko")?;
        assert_eq!(store.verify(&key)?.map(|report| report.problems.len()), Some(1));

        let unknown = store.root().join("tool/notes-utilisateur");
        std::fs::create_dir(&unknown)?;
        assert!(store.remove(&key)?.is_some());
        assert!(!installed.directory.exists());
        assert!(unknown.exists(), "un dossier sans reçu n'est jamais supprimé");
        assert!(store.current(&key)?.is_none());
        Ok(())
    }

    #[test]
    fn a_corrupted_pointer_does_not_prevent_removal() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path());
        let key = ResourceKey::new("tool")?;
        let lock = store.lock(&key)?;
        let installed =
            store.publish(&lock, stage(&store, &lock, b"ok")?, "1.0.0", "t", source(), None)?;
        drop(lock);
        std::fs::write(store.root().join("tool/current.json"), b"{tronqu")?;

        let removal = store.remove(&key)?;
        assert_eq!(removal.map(|removal| removal.version), Some(None));
        assert!(!installed.directory.exists());
        assert!(!store.root().join("tool").exists());
        Ok(())
    }

    #[test]
    fn missing_entry_point_prevents_publication() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path());
        let key = ResourceKey::new("tool")?;
        let lock = store.lock(&key)?;
        let result = store.publish(
            &lock,
            stage(&store, &lock, b"x")?,
            "1",
            "t",
            source(),
            Some("bin/absent"),
        );
        assert_eq!(
            result.map(|_| ()).map_err(|error| error.kind),
            Err(ErrorKind::VerificationFailed)
        );
        assert!(store.current(&key)?.is_none());
        Ok(())
    }

    #[test]
    fn list_finds_nested_keys() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path());
        for name in ["typst", "asr-models/faster-whisper/small"] {
            let key = ResourceKey::new(name)?;
            let lock = store.lock(&key)?;
            store.publish(&lock, stage(&store, &lock, b"x")?, "1", "t", source(), None)?;
        }
        let keys = store
            .list()?
            .into_iter()
            .map(|installed| installed.key.as_str().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(keys, ["asr-models/faster-whisper/small", "typst"]);
        Ok(())
    }
}
