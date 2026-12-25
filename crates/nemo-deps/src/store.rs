//! Stockage des ressources gérées par Nemo : `<racine>/<clé>/<version>/`,
//! reçu d'installation, verrou par ressource et bascule atomique de version.

use fs2::FileExt;
use nemo_fs::ReadablePath;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{DepsError, ErrorKind, Result};
use crate::integrity::{DigestAlgorithm, hash_file};

const RECEIPT_FILE: &str = ".nemo-receipt.json";
const CURRENT_FILE: &str = "current.json";
const LOCK_FILE: &str = ".lock";
const STAGING_PREFIX: &str = ".staging-";
/// Nom de travail d'un dossier de version en cours de suppression : le
/// renommage est atomique, un dossier à moitié supprimé reste donc reconnaissable.
const REMOVING_PREFIX: &str = ".removing-";
const DOWNLOADS_DIR: &str = ".downloads";
const RECEIPT_SCHEMA_VERSION: u32 = 1;

mod key;
mod receipt;
mod record;
mod verify;

use receipt::CurrentPointer;
use verify::manifest;

pub use key::{ResourceKey, validate_version};
pub use receipt::{Installed, Receipt, ReceiptFile, ReceiptSource, Removal, VerifyReport};

/// Bail partagé sur une ressource : tant qu'il est tenu, `lock` (installation,
/// retrait) échoue au lieu de modifier ce qu'un traitement en cours exécute.
/// Plusieurs baux coexistent. Libéré à la destruction.
#[derive(Debug)]
pub struct ResourceLease {
    file: File,
}

impl Drop for ResourceLease {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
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

/// Traduit l'échec d'un bail partagé : un verrou tenu par une installation ou
/// un retrait est un conflit à réessayer ; toute autre erreur (volume sans
/// verrous, erreur d'E/S) en est une que réessayer ne change pas.
fn lease_lock_error(key: &ResourceKey, error: &std::fs::TryLockError) -> DepsError {
    match error {
        std::fs::TryLockError::WouldBlock => DepsError::new(
            ErrorKind::Conflict,
            format!(
                "{key} est en cours d'installation ou de retrait ; réessaie quand cette \
                 opération est terminée"
            ),
        ),
        std::fs::TryLockError::Error(error) => {
            DepsError::io(format!("verrou partagé de {key}"), error)
        }
    }
}

/// Racine du stockage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceStore {
    root: PathBuf,
}

/// Aperçu des dossiers qu'une purge retirerait pour une ressource gérée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PruneInventory {
    /// Dossiers reconnus par le magasin, sans suivre leurs liens symboliques.
    pub candidates: Vec<String>,
    /// Taille apparente estimée des entrées candidates.
    pub apparent_bytes: u64,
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
        nemo_fs::create_dir_all_private(&self.root).map_err(|error| {
            DepsError::io(format!("création de {}", self.root.readable()), &error)
        })?;
        let mut current = self.root.clone();
        for segment in key.as_str().split('/') {
            current.push(segment);
            match std::fs::symlink_metadata(&current) {
                Ok(metadata) if metadata.is_dir() => {}
                Ok(_) => {
                    return Err(DepsError::new(
                        ErrorKind::Conflict,
                        format!("{} n'est pas un dossier ordinaire", current.readable()),
                    ));
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    match nemo_fs::create_dir_private(&current) {
                        Ok(()) => {}
                        // Une autre opération Nemo vient de le créer : on
                        // vérifie qu'il s'agit bien d'un dossier ordinaire.
                        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                            accept_existing_directory(&current)?;
                        }
                        Err(error) => {
                            return Err(DepsError::io(
                                format!("création de {}", current.readable()),
                                &error,
                            ));
                        }
                    }
                }
                Err(error) => {
                    return Err(DepsError::io(
                        format!("inspection de {}", current.readable()),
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
        let file = open_lock_file(&directory.join(LOCK_FILE))?;
        let acquired = nemo_fs::lock::try_lock_file(&file)
            .map_err(|error| DepsError::io(format!("verrou de {key}"), &error))?;
        if !acquired {
            // Un verrou partagé encore acquérable prouve qu'aucun écrivain ne
            // tient la ressource : les bloqueurs sont des traitements qui
            // l'exécutent (baux). Le sondage est relâché aussitôt.
            let used_by_a_job = open_lock_file(&directory.join(LOCK_FILE))
                .is_ok_and(|probe| probe.try_lock_shared().is_ok());
            let message = if used_by_a_job {
                format!(
                    "{key} est utilisée par un traitement en cours ; relance la commande \
                     quand il est terminé"
                )
            } else {
                format!(
                    "une autre opération Nemo modifie déjà {key} ; relance la commande \
                     quand elle est terminée"
                )
            };
            return Err(DepsError::new(ErrorKind::Conflict, message));
        }
        Ok(ResourceLock { key: key.clone(), directory, file })
    }

    /// Bail partagé pour exécuter la ressource sans qu'elle soit modifiée.
    /// `None` quand rien n'est géré dans le magasin (le dossier est absent) :
    /// il n'y a alors rien à protéger et rien n'est créé. Échoue
    /// immédiatement si une installation ou un retrait tient le verrou : un
    /// traitement ne doit pas attendre derrière un long téléchargement.
    pub fn lease(&self, key: &ResourceKey) -> Result<Option<ResourceLease>> {
        let directory = self.resource_directory(key);
        match std::fs::symlink_metadata(&directory) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(DepsError::io(
                    format!("inspection de {}", directory.readable()),
                    &error,
                ));
            }
        }
        let file = open_lock_file(&directory.join(LOCK_FILE))?;
        file.try_lock_shared().map_err(|error| lease_lock_error(key, &error))?;
        Ok(Some(ResourceLease { file }))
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
                format!("{} est hors du dossier de la ressource", directory.readable()),
            ));
        }
        let staging = self.staging(lock)?;
        std::fs::remove_dir(staging.path())
            .map_err(|error| DepsError::io("préparation de l'adoption", &error))?;
        nemo_fs::rename_retrying(directory, staging.path()).map_err(|error| {
            DepsError::rename(format!("adoption de {}", directory.readable()), &error)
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
                format!("{} n'est pas un dossier", path.readable()),
            )),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                nemo_fs::create_dir_private(&path).map_err(|error| {
                    DepsError::io(format!("création de {}", path.readable()), &error)
                })?;
                Ok(path)
            }
            Err(error) => Err(DepsError::io(format!("inspection de {}", path.readable()), &error)),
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
        check_entry_point(staging.path(), entry_point)?;
        let (files, links) = manifest(staging.path())?;
        let receipt = new_receipt(lock, version, target, source, entry_point, files, links);
        write_json_synced(&staging.path().join(RECEIPT_FILE), &receipt)?;

        let destination = lock.directory.join(version);
        let displaced = if std::fs::symlink_metadata(&destination).is_ok() {
            let aside =
                lock.directory.join(format!(".replaced-{version}-{}", receipt.installed_at));
            nemo_fs::rename_retrying(&destination, &aside).map_err(|error| {
                DepsError::rename(format!("mise de côté de {}", destination.readable()), &error)
            })?;
            Some(aside)
        } else {
            None
        };
        let mut staging = staging;
        if let Err(error) = nemo_fs::rename_retrying(&staging.path, &destination) {
            if let Some(aside) = &displaced {
                let _ = nemo_fs::rename_retrying(aside, &destination);
            }
            return Err(DepsError::rename(
                format!("publication de {}", destination.readable()),
                &error,
            ));
        }
        staging.published = true;
        if let Err(error) = write_json_synced(
            &lock.directory.join(CURRENT_FILE),
            &CurrentPointer { version: version.to_owned() },
        ) {
            // Réinstallation de la même version : le pointeur nomme déjà cette
            // version, donc le contenu neuf, jamais confirmé, serait actif. La
            // copie mise de côté reprend sa place.
            if let Some(aside) = &displaced
                && retire_directory(&destination).is_ok()
            {
                let _ = nemo_fs::rename_retrying(aside, &destination);
            }
            return Err(error);
        }
        // La version précédente (ou la copie mise de côté d'une réinstallation de
        // la même version) reste en place : `prune` la retire une fois la nouvelle
        // confirmée, `roll_back` la rétablit sinon.
        let _ = displaced;
        self.cleanup(lock, false, false)?;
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
                format!("reçu incohérent pour {key} ({})", version_directory.readable()),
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
                DepsError::io(format!("suppression de {}", pointer.readable()), &error)
            })?;
        }
        let entries = std::fs::read_dir(&lock.directory).map_err(|error| {
            DepsError::io(format!("lecture de {}", lock.directory.readable()), &error)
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
                || name.starts_with(REMOVING_PREFIX)
                || name == DOWNLOADS_DIR;
            let version = read_json::<Receipt>(&path.join(RECEIPT_FILE))
                .ok()
                .flatten()
                .is_some_and(|receipt| receipt.key == *key);
            if work {
                std::fs::remove_dir_all(&path).map_err(|error| {
                    DepsError::io(format!("suppression de {}", path.readable()), &error)
                })?;
            } else if version {
                retire_directory(&path)?;
                removed = true;
            }
        }
        // Le fichier de verrou n'est jamais supprimé : retiré tant qu'il est
        // tenu, une opération concurrente pourrait verrouiller l'ancien inode
        // pendant qu'une autre en crée un nouveau, et les deux croiraient
        // posséder la ressource. Le dossier ne contient plus que ce fichier.
        drop(lock);
        Ok(removed.then(|| Removal { key: key.clone(), version, directory }))
    }

    /// Vrai si le magasin détient du contenu de cette ressource : un pointeur
    /// de version (même illisible) ou une version dont le reçu nomme la clé.
    /// Un dossier qui ne contient plus que son fichier de verrou (ressource
    /// retirée, installation qui a échoué) n'est pas une ressource installée.
    #[must_use]
    pub fn is_managed(&self, key: &ResourceKey) -> bool {
        let directory = self.resource_directory(key);
        if std::fs::symlink_metadata(directory.join(CURRENT_FILE)).is_ok() {
            return true;
        }
        let Ok(entries) = std::fs::read_dir(&directory) else {
            return false;
        };
        entries.flatten().any(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let work = name.starts_with(STAGING_PREFIX)
                || name.starts_with(".replaced-")
                || name.starts_with(REMOVING_PREFIX)
                || name == DOWNLOADS_DIR;
            !work
                && entry.file_type().is_ok_and(|kind| kind.is_dir())
                && read_json::<Receipt>(&entry.path().join(RECEIPT_FILE))
                    .ok()
                    .flatten()
                    .is_some_and(|receipt| receipt.key == *key)
        })
    }

    /// Ressources publiées sous la racine.
    pub fn list(&self) -> Result<Vec<Installed>> {
        let mut installed = Vec::new();
        let mut problems = Vec::new();
        self.collect(&self.root, 0, &mut installed, &mut problems);
        if let Some((_, error)) = problems.into_iter().next() {
            return Err(error);
        }
        installed.sort_by(|left, right| left.key.cmp(&right.key));
        Ok(installed)
    }

    /// Comme [`Self::list`], mais une ressource dont le pointeur ou le reçu est
    /// illisible ou incohérent est rendue à part, avec son erreur, au lieu
    /// d'interrompre le parcours : de quoi diagnostiquer le magasin.
    #[must_use]
    pub fn list_with_problems(&self) -> (Vec<Installed>, Vec<(ResourceKey, DepsError)>) {
        let mut installed = Vec::new();
        let mut problems = Vec::new();
        self.collect(&self.root, 0, &mut installed, &mut problems);
        installed.sort_by(|left, right| left.key.cmp(&right.key));
        problems.sort_by(|left, right| left.0.cmp(&right.0));
        (installed, problems)
    }

    /// Inventorie en lecture seule les préparations et versions périmées d'une ressource.
    /// L'application doit toujours reprendre le verrou et recalculer cet inventaire.
    pub fn prune_inventory(&self, key: &ResourceKey) -> Result<PruneInventory> {
        let directory = self.resource_directory(key);
        match std::fs::symlink_metadata(&directory) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => {
                return Err(DepsError::new(
                    ErrorKind::Conflict,
                    format!("le dossier de {key} n'est pas un dossier ordinaire"),
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(PruneInventory { candidates: Vec::new(), apparent_bytes: 0 });
            }
            Err(error) => {
                return Err(DepsError::io(
                    format!("inspection de {}", directory.readable()),
                    &error,
                ));
            }
        }
        let current = self.current(key)?.map(|installed| installed.version);
        let entries = std::fs::read_dir(&directory).map_err(|error| {
            DepsError::io(format!("inventaire de {}", directory.readable()), &error)
        })?;
        let mut candidates = Vec::new();
        let mut apparent_bytes = 0_u64;
        for entry in entries {
            let entry = entry.map_err(|error| {
                DepsError::io(format!("inventaire de {}", directory.readable()), &error)
            })?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let kind = entry.file_type().map_err(|error| {
                DepsError::io(format!("inspection de {}", entry.path().readable()), &error)
            })?;
            if !kind.is_dir() {
                continue;
            }
            let stale_version = !name.starts_with('.')
                && current.as_deref() != Some(name.as_str())
                && read_json::<Receipt>(&entry.path().join(RECEIPT_FILE))
                    .ok()
                    .flatten()
                    .is_some_and(|receipt| receipt.key == *key);
            let known = name.starts_with(STAGING_PREFIX)
                || name.starts_with(REMOVING_PREFIX)
                || name == DOWNLOADS_DIR
                || name.starts_with(".replaced-")
                || stale_version;
            if known {
                apparent_bytes = apparent_bytes.saturating_add(apparent_tree_bytes(&entry.path())?);
                candidates.push(name);
            }
        }
        candidates.sort();
        Ok(PruneInventory { candidates, apparent_bytes })
    }

    fn collect(
        &self,
        directory: &Path,
        depth: usize,
        installed: &mut Vec<Installed>,
        problems: &mut Vec<(ResourceKey, DepsError)>,
    ) {
        if depth > 4 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(directory) else {
            return;
        };
        if depth > 0 && directory.join(CURRENT_FILE).is_file() {
            let relative = directory
                .strip_prefix(&self.root)
                .ok()
                .and_then(Path::to_str)
                .map(|path| path.replace('\\', "/"));
            if let Some(key) = relative.and_then(|relative| ResourceKey::new(&relative).ok()) {
                match self.current(&key) {
                    Ok(Some(resource)) => installed.push(resource),
                    Ok(None) => {}
                    Err(error) => problems.push((key, error)),
                }
            }
            return;
        }
        for entry in entries.flatten() {
            let name = entry.file_name();
            if entry.file_type().is_ok_and(|kind| kind.is_dir())
                && !name.to_string_lossy().starts_with('.')
            {
                self.collect(&entry.path(), depth.saturating_add(1), installed, problems);
            }
        }
    }

    /// Retire les préparations abandonnées et les versions non courantes.
    /// Retire les versions qui ne sont plus courantes, après confirmation de
    /// la version publiée. Un binaire en cours d'exécution peut empêcher la
    /// suppression sous Windows : le nettoyage suivant s'en chargera.
    pub fn prune(&self, lock: &ResourceLock) -> Result<()> {
        self.cleanup(lock, true, true)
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
        // Réinstallation de la même version : la copie mise de côté par
        // `publish` reprend sa place, et le pointeur reste inchangé.
        if previous == Some(refused.version.as_str())
            && let Some(aside) = self.latest_replaced(lock, &refused.version)
        {
            retire_directory(&refused.directory)?;
            return nemo_fs::rename_retrying(&aside, &refused.directory).map_err(|error| {
                DepsError::rename(
                    format!("rétablissement de {}", refused.directory.readable()),
                    &error,
                )
            });
        }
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
                DepsError::io(format!("suppression de {}", pointer.readable()), &error)
            })?,
            None => {}
        }
        retire_directory(&refused.directory)
    }

    /// Copie la plus récente mise de côté par `publish` pour cette version.
    fn latest_replaced(&self, lock: &ResourceLock, version: &str) -> Option<PathBuf> {
        let prefix = format!(".replaced-{version}-");
        std::fs::read_dir(&lock.directory)
            .ok()?
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                let stamp = name.strip_prefix(&prefix)?.parse::<u64>().ok()?;
                Some((stamp, entry.path()))
            })
            .max_by_key(|(stamp, _)| *stamp)
            .map(|(_, path)| path)
    }

    fn cleanup(&self, lock: &ResourceLock, stale_versions: bool, strict: bool) -> Result<()> {
        let current = self.current(&lock.key)?.map(|installed| installed.version);
        let entries = match std::fs::read_dir(&lock.directory) {
            Ok(entries) => entries,
            Err(_) if !strict => return Ok(()),
            Err(error) => {
                return Err(DepsError::io(
                    format!("inventaire de {}", lock.directory.readable()),
                    &error,
                ));
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) if !strict => continue,
                Err(error) => {
                    return Err(DepsError::io(
                        format!("inventaire de {}", lock.directory.readable()),
                        &error,
                    ));
                }
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(_) if !strict => continue,
                Err(error) => {
                    return Err(DepsError::io(
                        format!("inspection de {}", entry.path().readable()),
                        &error,
                    ));
                }
            };
            if !kind.is_dir() {
                continue;
            }
            let stale_version = stale_versions
                && !name.starts_with('.')
                && current.as_deref() != Some(name.as_str())
                && read_json::<Receipt>(&entry.path().join(RECEIPT_FILE))
                    .ok()
                    .flatten()
                    .is_some_and(|receipt| receipt.key == lock.key);
            // Une copie mise de côté n'est retirée qu'avec les versions périmées :
            // `roll_back` doit pouvoir la rétablir jusque-là.
            let replaced = stale_versions && name.starts_with(".replaced-");
            let downloads = stale_versions && name == DOWNLOADS_DIR;
            if name.starts_with(STAGING_PREFIX)
                || name.starts_with(REMOVING_PREFIX)
                || replaced
                || downloads
                || stale_version
            {
                if stale_version {
                    let result = retire_directory(&entry.path());
                    if strict {
                        result?;
                    }
                } else {
                    let result = std::fs::remove_dir_all(entry.path());
                    if strict {
                        result.map_err(|error| {
                            DepsError::io(
                                format!("suppression de {}", entry.path().readable()),
                                &error,
                            )
                        })?;
                    }
                }
            }
        }
        Ok(())
    }
}

fn apparent_tree_bytes(path: &Path) -> Result<u64> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| DepsError::io(format!("inspection de {}", path.readable()), &error))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Ok(metadata.len());
    }
    let mut total = metadata.len();
    for entry in std::fs::read_dir(path)
        .map_err(|error| DepsError::io(format!("inventaire de {}", path.readable()), &error))?
    {
        let entry = entry
            .map_err(|error| DepsError::io(format!("inventaire de {}", path.readable()), &error))?;
        total = total.saturating_add(apparent_tree_bytes(&entry.path())?);
    }
    Ok(total)
}

/// Supprime un dossier de version : il est d'abord renommé en nom de travail
/// (`.removing-*`), car `remove_dir_all` peut détruire `receipt.json` avant la
/// fin ; interrompue, la suppression laisse un dossier que `remove`, `prune` et
/// `is_managed` reconnaissent et balaient.
fn retire_directory(path: &Path) -> Result<()> {
    let target = set_aside(path)?;
    std::fs::remove_dir_all(&target)
        .map_err(|error| DepsError::io(format!("suppression de {}", target.readable()), &error))
}

/// Renomme un dossier de version en dossier de travail `.removing-*`.
fn set_aside(path: &Path) -> Result<PathBuf> {
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let target = path.with_file_name(format!("{REMOVING_PREFIX}{name}-{stamp}"));
    nemo_fs::rename_retrying(path, &target).map_err(|error| {
        DepsError::rename(format!("mise de côté de {}", path.readable()), &error)
    })?;
    Ok(target)
}

/// Le point d'entrée annoncé doit être un fichier ordinaire de la version.
fn check_entry_point(root: &Path, entry_point: Option<&str>) -> Result<()> {
    let Some(entry) = entry_point else {
        return Ok(());
    };
    let metadata = std::fs::symlink_metadata(root.join(entry)).map_err(|_| {
        DepsError::new(ErrorKind::VerificationFailed, format!("point d'entrée absent : {entry}"))
    })?;
    if !metadata.is_file() {
        return Err(DepsError::new(
            ErrorKind::VerificationFailed,
            format!("le point d'entrée {entry} n'est pas un fichier ordinaire"),
        ));
    }
    Ok(())
}

fn new_receipt(
    lock: &ResourceLock,
    version: &str,
    target: &str,
    source: ReceiptSource,
    entry_point: Option<&str>,
    files: Vec<ReceiptFile>,
    links: Vec<(String, String)>,
) -> Receipt {
    Receipt {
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
    }
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => {
            return Err(DepsError::new(
                ErrorKind::Conflict,
                format!("{} n'est pas un fichier ordinaire", path.readable()),
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(DepsError::io(format!("inspection de {}", path.readable()), &error));
        }
    }
    let bytes = std::fs::read(path)
        .map_err(|error| DepsError::io(format!("lecture de {}", path.readable()), &error))?;
    serde_json::from_slice(&bytes).map(Some).map_err(|error| {
        DepsError::new(ErrorKind::Conflict, format!("{} illisible : {error}", path.readable()))
    })
}

fn write_json_synced(path: &Path, value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| {
        DepsError::new(ErrorKind::Io, format!("sérialisation de {} : {error}", path.readable()))
    })?;
    nemo_fs::write_atomic(path, &bytes, nemo_fs::Mode::Private)
        .map_err(|error| DepsError::io(format!("publication de {}", path.readable()), &error))
}

/// Un dossier créé entre-temps par une autre opération Nemo est accepté ; un lien
/// symbolique ou un fichier au même chemin est refusé.
fn accept_existing_directory(path: &Path) -> Result<()> {
    if std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir()) {
        return Ok(());
    }
    Err(DepsError::new(
        ErrorKind::Conflict,
        format!("{} n'est pas un dossier ordinaire", path.readable()),
    ))
}

fn open_lock_file(path: &Path) -> Result<File> {
    nemo_fs::private_lock_file()
        .open(path)
        .map_err(|error| DepsError::io(format!("ouverture de {}", path.readable()), &error))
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

    fn published(store: &ResourceStore, key: &ResourceKey) -> TestResult {
        let lock = store.lock(key)?;
        store.publish(&lock, stage(store, &lock, b"v1")?, "v1", "t", source(), Some("bin/tool"))?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn the_resource_lock_file_is_private() -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path().join("resources"));
        let key = ResourceKey::new("typst")?;
        let lock = store.lock(&key)?;
        let mode = std::fs::metadata(lock.directory.join(LOCK_FILE))?.permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        Ok(())
    }

    #[test]
    fn a_same_version_reinstall_whose_pointer_write_fails_keeps_the_old_content() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path().join("resources"));
        let key = ResourceKey::new("typst")?;
        published(&store, &key)?;
        let lock = store.lock(&key)?;
        let pointer = lock.directory.join(CURRENT_FILE);
        std::fs::remove_file(&pointer)?;
        std::fs::create_dir(&pointer)?;
        let staging = stage(&store, &lock, b"new")?;
        let result = store.publish(&lock, staging, "v1", "t", source(), Some("bin/tool"));
        assert!(result.is_err(), "l'écriture du pointeur doit échouer");
        let tool = lock.directory.join("v1/bin/tool");
        assert_eq!(std::fs::read(&tool)?, b"v1", "le contenu non confirmé ne reste pas actif");
        assert!(lock.directory.join("v1").join(RECEIPT_FILE).is_file());
        let leftovers = std::fs::read_dir(&lock.directory)?
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(".replaced-"))
            .count();
        assert_eq!(leftovers, 0, "la copie mise de côté a repris sa place");
        Ok(())
    }

    #[test]
    fn an_existing_path_is_accepted_only_when_it_is_a_real_directory() -> TestResult {
        let root = tempfile::tempdir()?;
        let directory = root.path().join("dir");
        std::fs::create_dir(&directory)?;
        accept_existing_directory(&directory)?;
        let file = root.path().join("file");
        std::fs::write(&file, b"x")?;
        #[cfg(unix)]
        let mut rejected = vec![file];
        #[cfg(not(unix))]
        let rejected = vec![file];
        #[cfg(unix)]
        {
            let link = root.path().join("link");
            std::os::unix::fs::symlink(&directory, &link)?;
            rejected.push(link);
        }
        for path in rejected {
            let error = accept_existing_directory(&path).err().ok_or("refus attendu")?;
            assert_eq!(error.kind, ErrorKind::Conflict);
        }
        Ok(())
    }

    #[test]
    fn sibling_nested_keys_can_be_locked_concurrently_on_a_fresh_store() -> TestResult {
        for round in 0..20 {
            let root = tempfile::tempdir()?;
            let store = std::sync::Arc::new(ResourceStore::new(root.path()));
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let handles: Vec<_> = ["asr-models/whisper-cpp/small", "asr-models/whisper-cpp/medium"]
                .into_iter()
                .map(|name| {
                    let store = store.clone();
                    let barrier = barrier.clone();
                    std::thread::spawn(move || -> Result<()> {
                        let key = ResourceKey::new(name)?;
                        barrier.wait();
                        let _lock = store.lock(&key)?;
                        Ok(())
                    })
                })
                .collect();
            for handle in handles {
                handle
                    .join()
                    .map_err(|_| "thread paniqué")?
                    .map_err(|error| format!("manche {round} : {error}"))?;
            }
        }
        Ok(())
    }

    #[test]
    fn prune_inventory_reports_only_managed_work_directories_without_following_links() -> TestResult
    {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path().join("resources"));
        let key = ResourceKey::new("typst")?;
        published(&store, &key)?;
        let lock = store.lock(&key)?;
        let staging = store.staging(&lock)?;
        std::fs::write(staging.path().join("large.bin"), vec![7; 4096])?;
        #[cfg(unix)]
        let outside = tempfile::tempdir()?;
        #[cfg(unix)]
        std::fs::write(outside.path().join("must-not-count.bin"), vec![8; 4 * 1024 * 1024])?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path(), staging.path().join("outside-link"))?;
        let inventory = store.prune_inventory(&key)?;
        assert_eq!(inventory.candidates.len(), 1);
        assert!(inventory.candidates[0].starts_with(STAGING_PREFIX));
        assert!(inventory.apparent_bytes >= 4096);
        #[cfg(unix)]
        assert!(
            inventory.apparent_bytes < 1024 * 1024,
            "la taille extérieure ne doit pas être suivie : {} octets",
            inventory.apparent_bytes
        );
        assert!(lock.directory.join("v1").exists(), "la version courante est protégée");
        drop(staging);
        Ok(())
    }

    #[test]
    fn a_lease_makes_lock_and_remove_fail_fast() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path().join("resources"));
        let key = ResourceKey::new("typst")?;
        published(&store, &key)?;
        let lease = store.lease(&key)?.ok_or("bail attendu")?;
        for error in [store.lock(&key).err(), store.remove(&key).err()] {
            let error = error.ok_or("refus attendu")?;
            assert_eq!(error.kind, ErrorKind::Conflict);
            assert!(error.message.contains("typst est utilisée par un traitement en cours"));
            assert!(!error.message.contains("modifie déjà"), "{}", error.message);
        }
        assert!(store.current(&key)?.is_some(), "la ressource reste en place");
        drop(lease);
        assert!(store.remove(&key)?.is_some());
        Ok(())
    }

    #[test]
    fn a_second_writer_is_told_another_operation_modifies_the_resource() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path().join("resources"));
        let key = ResourceKey::new("typst")?;
        let _lock = store.lock(&key)?;
        let error = store.lock(&key).err().ok_or("refus attendu")?;
        assert_eq!(error.kind, ErrorKind::Conflict);
        assert!(error.message.contains("modifie déjà typst"), "{}", error.message);
        assert!(!error.message.contains("traitement en cours"), "{}", error.message);
        Ok(())
    }

    #[test]
    fn a_lease_error_tells_a_held_lock_from_a_lock_that_cannot_be_taken() -> TestResult {
        let key = ResourceKey::new("deep-filter")?;
        let held = lease_lock_error(&key, &std::fs::TryLockError::WouldBlock);
        assert_eq!(held.kind, ErrorKind::Conflict);
        assert!(held.message.contains("en cours d'installation ou de retrait"), "{}", held.message);

        let unsupported =
            std::fs::TryLockError::Error(std::io::Error::other("verrou indisponible"));
        let failed = lease_lock_error(&key, &unsupported);
        assert_eq!(failed.kind, ErrorKind::Io);
        assert!(failed.message.contains("verrou partagé de deep-filter"), "{}", failed.message);
        assert!(!failed.message.contains("réessaie"), "{}", failed.message);
        Ok(())
    }

    #[test]
    fn leases_are_shared() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path().join("resources"));
        let key = ResourceKey::new("typst")?;
        published(&store, &key)?;
        let first = store.lease(&key)?;
        let second = store.lease(&key)?;
        assert!(first.is_some() && second.is_some());
        Ok(())
    }

    #[test]
    fn a_lease_on_an_absent_resource_is_none_and_creates_nothing() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path().join("resources"));
        let key = ResourceKey::new("typst")?;
        assert!(store.lease(&key)?.is_none());
        assert!(!store.root().exists());
        Ok(())
    }

    #[test]
    fn a_lease_fails_fast_while_an_install_holds_the_lock() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path().join("resources"));
        let key = ResourceKey::new("typst")?;
        let lock = store.lock(&key)?;
        let error = store.lease(&key).err().ok_or("refus attendu")?;
        assert_eq!(error.kind, ErrorKind::Conflict);
        assert!(error.message.contains("en cours d'installation ou de retrait"));
        drop(lock);
        assert!(store.lease(&key)?.is_some());
        Ok(())
    }

    #[test]
    fn keys_and_versions_are_validated() {
        assert!(ResourceKey::new("typst").is_ok());
        assert!(ResourceKey::new("asr-models/faster-whisper/small").is_ok());
        for invalid in [
            "", "Typst", "../x", "a//b", "a/./b", ".hidden", "a b", "con", "aux.txt", "com1",
            "lpt9", "a.", "tool.", "a/nul",
        ] {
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
    fn a_refused_reinstall_of_the_same_version_restores_the_working_copy() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path());
        let key = ResourceKey::new("tool")?;
        let lock = store.lock(&key)?;
        let first = store.publish(
            &lock,
            stage(&store, &lock, b"ancien")?,
            "v1",
            "t",
            source(),
            Some("bin/tool"),
        )?;
        let refused = store.publish(
            &lock,
            stage(&store, &lock, b"nouveau")?,
            "v1",
            "t",
            source(),
            Some("bin/tool"),
        )?;
        store.roll_back(&lock, &refused, Some("v1"))?;
        assert_eq!(store.current(&key)?.map(|current| current.version), Some("v1".to_owned()));
        assert_eq!(std::fs::read(first.directory.join("bin/tool"))?, b"ancien");

        // Une réinstallation confirmée retire la copie mise de côté.
        store.publish(
            &lock,
            stage(&store, &lock, b"nouveau")?,
            "v1",
            "t",
            source(),
            Some("bin/tool"),
        )?;
        store.prune(&lock)?;
        drop(lock);
        let replaced = std::fs::read_dir(store.root().join("tool"))?
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(".replaced-"))
            .count();
        assert_eq!(replaced, 0);
        assert_eq!(std::fs::read(first.directory.join("bin/tool"))?, b"nouveau");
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
    fn an_interrupted_removal_leaves_a_directory_that_prune_and_remove_sweep() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path());
        let key = ResourceKey::new("tool")?;
        let leftover = store.root().join("tool/.removing-1.0.0-42");
        std::fs::create_dir_all(leftover.join("bin"))?;
        std::fs::write(leftover.join("bin/tool"), b"partiel")?;
        assert!(!store.is_managed(&key), "un reste de suppression n'est pas une installation");
        let lock = store.lock(&key)?;
        store.prune(&lock)?;
        drop(lock);
        assert!(!leftover.exists(), "prune balaie le reste");

        std::fs::create_dir_all(&leftover)?;
        assert!(store.remove(&key)?.is_none());
        assert!(!leftover.exists(), "remove balaie le reste");
        Ok(())
    }

    #[test]
    fn removal_renames_the_version_before_deleting_it() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("1.0.0");
        std::fs::create_dir_all(path.join("bin"))?;
        std::fs::write(path.join("receipt.json"), b"{}")?;
        let aside = set_aside(&path)?;
        assert!(!path.exists());
        let name = aside.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        assert!(name.starts_with(REMOVING_PREFIX), "{name}");
        assert!(aside.join("receipt.json").is_file(), "le contenu n'est pas encore supprimé");
        std::fs::remove_dir_all(&aside)?;
        let path = directory.path().join("2.0.0");
        std::fs::create_dir_all(&path)?;
        retire_directory(&path)?;
        assert!(!path.exists());
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 0);
        Ok(())
    }

    #[test]
    fn a_pointer_without_a_receipt_reads_as_absent_and_a_new_publication_repairs_it() -> TestResult
    {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path());
        let key = ResourceKey::new("tool")?;
        let lock = store.lock(&key)?;
        let installed = store.publish(
            &lock,
            stage(&store, &lock, b"v1")?,
            "v1",
            "t",
            source(),
            Some("bin/tool"),
        )?;
        std::fs::remove_file(installed.directory.join(RECEIPT_FILE))?;
        assert!(store.current(&key)?.is_none(), "sans reçu, la version n'est pas installée");
        assert!(store.is_managed(&key), "le pointeur reste une trace à nettoyer");
        assert!(store.verify(&key)?.is_none());

        let repaired = store.publish(
            &lock,
            stage(&store, &lock, b"v1")?,
            "v1",
            "t",
            source(),
            Some("bin/tool"),
        )?;
        assert_eq!(store.current(&key)?.map(|current| current.version), Some("v1".to_owned()));
        assert!(repaired.directory.join(RECEIPT_FILE).is_file());
        store.publish(
            &lock,
            stage(&store, &lock, b"v2")?,
            "v2",
            "t",
            source(),
            Some("bin/tool"),
        )?;
        assert_eq!(store.current(&key)?.map(|current| current.version), Some("v2".to_owned()));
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
    fn removal_keeps_the_lock_file_so_exclusion_survives() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path());
        let key = ResourceKey::new("tool")?;
        let lock = store.lock(&key)?;
        store.publish(&lock, stage(&store, &lock, b"ok")?, "1.0.0", "t", source(), None)?;
        drop(lock);
        let lock_path = store.root().join("tool").join(LOCK_FILE);
        assert!(lock_path.is_file());
        assert!(store.remove(&key)?.is_some());
        assert!(lock_path.is_file(), "le fichier de verrou n'est jamais supprimé");
        let held = store.lock(&key)?;
        assert_eq!(store.lock(&key).err().map(|error| error.kind), Some(ErrorKind::Conflict));
        assert_eq!(store.lease(&key).err().map(|error| error.kind), Some(ErrorKind::Conflict));
        drop(held);
        assert!(store.remove(&key)?.is_none());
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
        assert!(!store.root().join("tool/1.0.0").exists());
        Ok(())
    }

    #[test]
    fn a_removed_resource_is_no_longer_managed() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path());
        let key = ResourceKey::new("tool")?;
        assert!(!store.is_managed(&key));
        let lock = store.lock(&key)?;
        assert!(!store.is_managed(&key), "un verrou seul ne fait pas une installation");
        store.publish(&lock, stage(&store, &lock, b"ok")?, "1.0.0", "t", source(), None)?;
        drop(lock);
        assert!(store.is_managed(&key));
        assert!(store.remove(&key)?.is_some());
        assert!(store.root().join("tool").exists(), "le verrou reste");
        assert!(!store.is_managed(&key));
        assert!(store.remove(&key)?.is_none());
        Ok(())
    }

    #[test]
    fn a_corrupted_entry_is_reported_next_to_the_healthy_ones() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path());
        for name in ["good", "bad"] {
            let key = ResourceKey::new(name)?;
            let lock = store.lock(&key)?;
            store.publish(&lock, stage(&store, &lock, b"ok")?, "1.0.0", "t", source(), None)?;
        }
        std::fs::write(store.root().join("bad/current.json"), b"{tronqu")?;
        assert!(store.list().is_err());
        let (installed, problems) = store.list_with_problems();
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].key.as_str(), "good");
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].0.as_str(), "bad");
        assert!(store.is_managed(&problems[0].0));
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

    #[test]
    fn the_quick_check_sees_missing_and_resized_files_without_hashing() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path());
        let key = ResourceKey::new("tool")?;
        let lock = store.lock(&key)?;
        let installed =
            store.publish(&lock, stage(&store, &lock, b"ok")?, "1", "t", source(), None)?;
        drop(lock);
        assert_eq!(store.check(&key)?.map(|report| report.problems.len()), Some(0));
        // Même taille, contenu différent : seul le contrôle complet le voit.
        std::fs::write(installed.directory.join("bin/tool"), b"ko")?;
        assert_eq!(store.check(&key)?.map(|report| report.problems.len()), Some(0));
        assert_eq!(store.verify(&key)?.map(|report| report.problems.len()), Some(1));
        std::fs::write(installed.directory.join("bin/tool"), b"plus long")?;
        assert_eq!(store.check(&key)?.map(|report| report.problems.len()), Some(1));
        std::fs::remove_file(installed.directory.join("bin/tool"))?;
        assert_eq!(store.check(&key)?.map(|report| report.problems.len()), Some(1));
        assert!(store.check(&ResourceKey::new("absent")?)?.is_none());
        Ok(())
    }

    #[test]
    fn a_version_in_place_is_recorded_without_moving_its_files() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path());
        let key = ResourceKey::new("asr-models/whisper-cpp/small")?;
        let lock = store.lock(&key)?;
        let version = lock.directory.join("rev1");
        std::fs::create_dir(&version)?;
        std::fs::write(version.join("model.bin"), b"poids")?;
        // Reçu orphelin d'une tentative interrompue : remplacé, jamais listé.
        std::fs::write(version.join(RECEIPT_FILE), b"{}")?;

        let installed = store.record_in_place(&lock, "rev1", "t", source(), Some("model.bin"))?;
        assert_eq!(installed.directory, version);
        assert_eq!(installed.entry_point.as_deref(), Some(version.join("model.bin").as_path()));
        let paths =
            installed.receipt.files.iter().map(|file| file.path.as_str()).collect::<Vec<_>>();
        assert_eq!(paths, ["model.bin"]);
        assert_eq!(std::fs::read(version.join("model.bin"))?, b"poids");
        assert_eq!(store.current(&key)?.map(|current| current.version), Some("rev1".to_owned()));
        assert_eq!(store.verify(&key)?.map(|report| report.problems.len()), Some(0));

        // Une version publiée n'est jamais réenregistrée par-dessus.
        let again = store.record_in_place(&lock, "rev1", "t", source(), None);
        assert_eq!(again.map(|_| ()).map_err(|error| error.kind), Err(ErrorKind::Conflict));
        Ok(())
    }

    #[test]
    fn recording_refuses_a_missing_version_or_entry_point() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path());
        let key = ResourceKey::new("tool")?;
        let lock = store.lock(&key)?;
        assert!(store.record_in_place(&lock, "absente", "t", source(), None).is_err());
        std::fs::create_dir(lock.directory.join("1"))?;
        let result = store.record_in_place(&lock, "1", "t", source(), Some("bin/tool"));
        assert_eq!(
            result.map(|_| ()).map_err(|error| error.kind),
            Err(ErrorKind::VerificationFailed)
        );
        assert!(store.current(&key)?.is_none(), "rien n'est publié après un refus");
        Ok(())
    }
}
