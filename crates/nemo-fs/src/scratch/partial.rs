//! Fichiers volumineux écrits à côté de leur destination, retirés quand leur auteur est mort.
//!
//! Une copie ou une archive de plusieurs centaines de Mo s'écrit dans un fichier
//! temporaire du dossier de destination (même volume : la publication est un
//! renommage). Si Nemo meurt en route (arrêt brutal, coupure de courant), ce
//! fichier reste. Il porte donc un nom reconnaissable (`.nemo-<genre>-<uuid>.partial`)
//! et son auteur le garde verrouillé tant qu'il vit ; le système libère le verrou
//! à la mort du processus, et [`sweep`] retire alors le fichier.
//!
//! Le verrou porte sur les données elles-mêmes : seuls des fichiers que Nemo écrit
//! lui-même se créent ainsi. Un fichier qu'un programme externe écrit (Typst) vit
//! dans un [`super::ScratchGroup`], dont le verrou est un fichier dédié.

use crate::ReadablePath;
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use uuid::Uuid;

use super::{SweepReport, is_older_than};
use crate::lock;

/// Début du nom d'un fichier partiel de Nemo.
pub const PREFIX: &str = ".nemo-";

/// Fin du nom d'un fichier partiel de Nemo.
pub const SUFFIX: &str = ".partial";

/// Âge sous lequel un fichier partiel n'est jamais retiré, même sans verrou
/// tenu : un fichier écrit par une version qui ne le verrouillait pas, ou un
/// système de fichiers sans verrous, ne doit pas être pris à un processus vivant.
/// Un auteur vivant écrit sans cesse : sa date de modification reste récente.
pub const MIN_AGE: Duration = Duration::from_secs(60);

/// Vrai si `name` est le nom d'un fichier partiel de Nemo :
/// `.nemo-<genre>-<uuid en 32 chiffres hexadécimaux>.partial`. Un fichier que
/// l'utilisateur a nommé à la main (`.nemo-notes.partial`) n'en est pas un.
#[must_use]
pub fn is_partial_name(name: &str) -> bool {
    let Some(middle) = name.strip_prefix(PREFIX).and_then(|rest| rest.strip_suffix(SUFFIX)) else {
        return false;
    };
    let Some((kind, id)) = middle.rsplit_once('-') else {
        return false;
    };
    !kind.is_empty()
        && kind.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        && id.len() == 32
        && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Fichier partiel en cours d'écriture : verrouillé tant qu'il existe, retiré à
/// la destruction s'il n'a pas été publié (erreur, annulation, panique).
#[derive(Debug)]
pub struct PartialFile {
    file: File,
    path: PathBuf,
    published: bool,
}

impl PartialFile {
    /// Crée un fichier partiel neuf, privé (0600 sous Unix), dans `directory`,
    /// qui doit exister. `kind` nomme l'usage (`pack`, `copy`) ; il ne contient
    /// que des lettres, des chiffres et des tirets.
    ///
    /// Un système de fichiers qui ne sait pas verrouiller ne fait pas échouer la
    /// création : le fichier reste alors protégé par [`MIN_AGE`] seulement.
    ///
    /// # Errors
    /// L'erreur du système si le fichier ne peut être créé.
    pub fn create(directory: &Path, kind: &str) -> io::Result<Self> {
        let path = directory.join(format!("{PREFIX}{kind}-{}{SUFFIX}", Uuid::now_v7().simple()));
        let file = crate::private_create_new().read(true).open(&path)?;
        if let Err(error) = lock::try_lock_file(&file) {
            tracing::debug!(%error, path = %path.readable(), "verrou du fichier partiel indisponible");
        }
        Ok(Self { file, path, published: false })
    }

    /// Chemin du fichier partiel.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Le fichier ouvert, pour y écrire.
    pub fn file_mut(&mut self) -> &mut File {
        &mut self.file
    }

    /// Une seconde poignée sur le même fichier (le verrou reste tenu par la
    /// première) : pour un écrivain qui prend la poignée en propriété.
    ///
    /// # Errors
    /// L'erreur du système si la poignée ne peut être dupliquée.
    pub fn try_clone_file(&self) -> io::Result<File> {
        self.file.try_clone()
    }

    /// Synchronise le contenu sur le disque.
    ///
    /// # Errors
    /// L'erreur du système.
    pub fn sync(&self) -> io::Result<()> {
        self.file.sync_all()
    }

    /// Publie le fichier sous `destination` sans jamais remplacer un fichier
    /// existant (voir [`crate::rename_no_replace`]).
    ///
    /// # Errors
    /// `AlreadyExists` si `destination` existe ; sinon l'erreur du système. Le
    /// fichier partiel est alors retiré.
    pub fn publish_new(mut self, destination: &Path) -> io::Result<()> {
        crate::rename_no_replace(&self.path, destination)?;
        self.published = true;
        Ok(())
    }

    /// Publie le fichier sous `destination`, qu'il remplace (voir
    /// [`crate::replace_file`]).
    ///
    /// # Errors
    /// L'erreur du système. Le fichier partiel est alors retiré.
    pub fn publish_replacing(mut self, destination: &Path) -> io::Result<()> {
        crate::replace_file(&self.path, destination)?;
        self.published = true;
        Ok(())
    }
}

impl Drop for PartialFile {
    fn drop(&mut self) {
        if !self.published {
            let _ignored = fs::remove_file(&self.path);
        }
    }
}

/// Retire les fichiers partiels de `directory` dont l'auteur est mort : verrou
/// libre et rien d'écrit depuis [`MIN_AGE`]. Meilleur effort : un échec laisse
/// le fichier pour le prochain balayage. `directory` n'est pas parcouru
/// récursivement.
#[must_use]
pub fn sweep(directory: &Path) -> SweepReport {
    scan(directory, true)
}

/// Comme [`sweep`], sans rien retirer : `removed` compte les orphelins.
#[must_use]
pub fn inspect(directory: &Path) -> SweepReport {
    scan(directory, false)
}

fn scan(directory: &Path, remove: bool) -> SweepReport {
    let mut report = SweepReport::default();
    let Ok(entries) = fs::read_dir(directory) else {
        return report;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.file_name().and_then(|name| name.to_str()).is_some_and(is_partial_name) {
            continue;
        }
        if !fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
            continue;
        }
        if !is_older_than(&path, MIN_AGE) {
            report.kept += 1;
            continue;
        }
        // Un verrou ne se sonde que sur un fichier existant : `File::open` ne crée rien.
        let Ok(file) = File::open(&path) else {
            continue;
        };
        if !matches!(lock::try_lock_file(&file), Ok(true)) {
            report.kept += 1;
            continue;
        }
        let bytes = file.metadata().map_or(0, |metadata| metadata.len());
        if remove && fs::remove_file(&path).is_err() {
            report.kept += 1;
            continue;
        }
        report.removed += 1;
        report.bytes = report.bytes.saturating_add(bytes);
    }
    report
}

#[cfg(test)]
mod tests {
    use std::{fs::File, io::Write, time::SystemTime};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn age(path: &Path, by: Duration) -> io::Result<()> {
        File::options().write(true).open(path)?.set_modified(SystemTime::now() - by)
    }

    #[test]
    fn a_partial_file_is_private_named_and_removed_when_dropped() -> TestResult {
        let directory = tempfile::tempdir()?;
        let partial = PartialFile::create(directory.path(), "copy")?;
        let path = partial.path().to_path_buf();
        let name = path.file_name().and_then(|name| name.to_str()).ok_or("nom")?;
        assert!(is_partial_name(name) && name.starts_with(".nemo-copy-"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        }
        drop(partial);
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn publishing_moves_the_file_and_never_replaces_with_publish_new() -> TestResult {
        let directory = tempfile::tempdir()?;
        let mut partial = PartialFile::create(directory.path(), "copy")?;
        partial.file_mut().write_all(b"contenu")?;
        partial.sync()?;
        let destination = directory.path().join("final.bin");
        partial.publish_new(&destination)?;
        assert_eq!(fs::read(&destination)?, b"contenu");
        assert_eq!(inspect(directory.path()), SweepReport::default());

        let mut second = PartialFile::create(directory.path(), "copy")?;
        second.file_mut().write_all(b"autre")?;
        let path = second.path().to_path_buf();
        let error = second.publish_new(&destination).err().ok_or("doit refuser")?;
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&destination)?, b"contenu");
        assert!(!path.exists(), "le partiel d'une publication refusée est retiré");

        let mut third = PartialFile::create(directory.path(), "copy")?;
        third.file_mut().write_all(b"remplacement")?;
        third.publish_replacing(&destination)?;
        assert_eq!(fs::read(&destination)?, b"remplacement");
        Ok(())
    }

    #[test]
    fn a_live_partial_is_kept_and_an_abandoned_one_is_swept() -> TestResult {
        let directory = tempfile::tempdir()?;
        let mut live = PartialFile::create(directory.path(), "pack")?;
        live.file_mut().write_all(b"vivant")?;
        age(live.path(), 2 * MIN_AGE)?;
        // Auteur mort : le fichier existe, son verrou est libre.
        let dead = directory.path().join(".nemo-pack-0198aabbccddeeff0011223344556677.partial");
        fs::write(&dead, b"12345")?;
        age(&dead, 2 * MIN_AGE)?;
        let fresh = directory.path().join(".nemo-copy-0198aabbccddeeff0011223344556688.partial");
        fs::write(&fresh, b"x")?;
        let ordinary = directory.path().join("notes.partial");
        fs::write(&ordinary, b"garde")?;
        let other = directory.path().join(".nemo-audio-1.partial.wav");
        fs::write(&other, b"garde")?;
        let by_hand = directory.path().join(".nemo-notes.partial");
        fs::write(&by_hand, b"garde")?;
        age(&ordinary, 2 * MIN_AGE)?;
        age(&other, 2 * MIN_AGE)?;
        age(&by_hand, 2 * MIN_AGE)?;

        let inventory = inspect(directory.path());
        assert_eq!(inventory, SweepReport { removed: 1, bytes: 5, kept: 2 });
        assert!(dead.exists(), "l'inventaire ne retire rien");

        let report = sweep(directory.path());

        assert_eq!(report, SweepReport { removed: 1, bytes: 5, kept: 2 });
        assert!(!dead.exists());
        assert!(live.path().exists() && fresh.exists() && ordinary.exists() && other.exists());
        assert!(by_hand.exists(), "un fichier nommé à la main n'est jamais retiré");
        Ok(())
    }

    #[test]
    fn sweeping_ignores_directories_links_and_missing_folders() -> TestResult {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join(".nemo-dir.partial");
        fs::create_dir(&folder)?;
        assert_eq!(sweep(directory.path()), SweepReport::default());
        assert_eq!(sweep(&directory.path().join("absent")), SweepReport::default());
        assert!(folder.exists());
        Ok(())
    }
}
