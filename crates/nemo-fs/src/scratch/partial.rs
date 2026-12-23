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

/// Nom d'un fichier partiel neuf pour l'usage `kind` (lettres, chiffres et
/// tirets) : `.nemo-<genre>-<uuid>.partial`. Tout fichier temporaire que Nemo
/// écrit à côté de sa destination porte un nom de cette forme, pour qu'un seul
/// balayage les reconnaisse tous.
#[must_use]
pub fn new_name(kind: &str) -> String {
    format!("{PREFIX}{kind}-{}{SUFFIX}", Uuid::now_v7().simple())
}

/// Vrai si `name` est un temporaire d'écriture atomique d'une version antérieure :
/// `.<nom>.<pid>.<uuid en 32 chiffres hexadécimaux>.partial`. Ces fichiers n'étaient
/// pas verrouillés : seul l'âge ([`MIN_AGE`]) dit qu'ils sont abandonnés.
#[must_use]
pub fn is_legacy_write_name(name: &str) -> bool {
    let Some(middle) = name.strip_prefix('.').and_then(|rest| rest.strip_suffix(SUFFIX)) else {
        return false;
    };
    let Some((rest, id)) = middle.rsplit_once('.') else {
        return false;
    };
    let Some((stem, pid)) = rest.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && !pid.is_empty()
        && pid.bytes().all(|byte| byte.is_ascii_digit())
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
        let path = directory.join(new_name(kind));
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

/// Comme [`sweep`], mais seuls les partiels de l'usage `kind` (`.nemo-<kind>-<uuid>.partial`,
/// voir [`new_name`]) sont retirés : pour un dossier que l'utilisateur a choisi, où
/// Nemo ne touche qu'à ses propres restes, jamais aux fichiers d'ancienne forme qui
/// pourraient y appartenir à un autre programme.
#[must_use]
pub fn sweep_kind(directory: &Path, kind: &str) -> SweepReport {
    scan_matching(directory, true, &|name| is_partial_of_kind(name, kind))
}

/// Vrai si `name` est un partiel de l'usage `kind` : `.nemo-<kind>-<uuid>.partial`.
#[must_use]
pub fn is_partial_of_kind(name: &str, kind: &str) -> bool {
    is_partial_name(name)
        && name
            .strip_prefix(PREFIX)
            .and_then(|rest| rest.strip_prefix(kind))
            .is_some_and(|rest| rest.starts_with('-') && rest.len() == 1 + 32 + SUFFIX.len())
}

/// Comme [`sweep`], sur `root` et ses sous-dossiers jusqu'à `max_depth` niveaux
/// sous `root` (sans suivre de lien symbolique). `skip` désigne les dossiers à ne
/// pas parcourir : les dossiers de travail à verrou propre, les sauvegardes, un
/// dépôt Git.
#[must_use]
pub fn sweep_tree(root: &Path, max_depth: usize, skip: &dyn Fn(&Path) -> bool) -> SweepReport {
    scan_tree(root, max_depth, skip, true)
}

/// Comme [`sweep_tree`], sans rien retirer : `removed` compte les orphelins.
#[must_use]
pub fn inspect_tree(root: &Path, max_depth: usize, skip: &dyn Fn(&Path) -> bool) -> SweepReport {
    scan_tree(root, max_depth, skip, false)
}

fn scan_tree(
    root: &Path,
    max_depth: usize,
    skip: &dyn Fn(&Path) -> bool,
    remove: bool,
) -> SweepReport {
    let mut total = SweepReport::default();
    let mut pending = vec![(root.to_path_buf(), 0_usize)];
    while let Some((directory, depth)) = pending.pop() {
        let report = scan(&directory, remove);
        total.removed += report.removed;
        total.bytes = total.bytes.saturating_add(report.bytes);
        total.kept += report.kept;
        if depth >= max_depth {
            continue;
        }
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        pending.extend(
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
                        && !skip(path)
                })
                .map(|path| (path, depth + 1)),
        );
    }
    total
}

fn scan(directory: &Path, remove: bool) -> SweepReport {
    scan_matching(directory, remove, &|name| is_partial_name(name) || is_legacy_write_name(name))
}

fn scan_matching(directory: &Path, remove: bool, accepts: &dyn Fn(&str) -> bool) -> SweepReport {
    let mut report = SweepReport::default();
    let Ok(entries) = fs::read_dir(directory) else {
        return report;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.file_name().and_then(|name| name.to_str()).is_some_and(accepts) {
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

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn age(path: &Path, by: Duration) -> io::Result<()> {
        File::options().write(true).open(path)?.set_modified(SystemTime::now() - by)
    }

    #[test]
    fn a_kind_sweep_removes_only_the_partials_of_that_kind() -> TestResult {
        let directory = tempfile::tempdir()?;
        let plant = |name: &str| -> TestResult<PathBuf> {
            let path = directory.path().join(name);
            fs::write(&path, b"x")?;
            age(&path, 2 * MIN_AGE)?;
            Ok(path)
        };
        let export = plant(".nemo-export-0198aabbccddeeff0011223344556601.partial")?;
        let other = plant(".nemo-pack-0198aabbccddeeff0011223344556602.partial")?;
        let longer = plant(".nemo-export-x-0198aabbccddeeff0011223344556603.partial")?;
        let legacy = plant(".notes.4242.01a2a31c76697293ac75281c8c1ade0f.partial")?;
        assert_eq!(sweep_kind(directory.path(), "export").removed, 1);
        assert!(!export.exists() && other.exists() && longer.exists() && legacy.exists());
        Ok(())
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

    #[test]
    fn write_temporaries_of_both_generations_are_recognised_and_swept() -> TestResult {
        assert!(is_partial_name(&new_name("write")));
        let legacy = ".providers.toml.623511.01a2a31c76697293ac75281c8c1ade0f.partial";
        assert!(is_legacy_write_name(legacy));
        for other in [
            "notes.partial",
            ".providers.toml.abc.01a2a31c76697293ac75281c8c1ade0f.partial",
            ".providers.toml.623511.01a2a31c.partial",
            "..623511.01a2a31c76697293ac75281c8c1ade0f.partial",
            ".providers.toml.623511.01a2a31c76697293ac75281c8c1ade0f.part",
        ] {
            assert!(!is_legacy_write_name(other), "{other}");
        }
        let directory = tempfile::tempdir()?;
        let old = directory.path().join(legacy);
        fs::write(&old, b"123")?;
        age(&old, 2 * MIN_AGE)?;
        let fresh = directory.path().join(".a.json.1.01a2a31c76697293ac75281c8c1ade0f.partial");
        fs::write(&fresh, b"x")?;
        assert_eq!(sweep(directory.path()), SweepReport { removed: 1, bytes: 3, kept: 1 });
        assert!(!old.exists() && fresh.exists());
        Ok(())
    }

    #[test]
    fn a_tree_sweep_honours_the_depth_limit_the_skipped_folders_and_links() -> TestResult {
        let root = tempfile::tempdir()?;
        let dead = |directory: &Path, id: char| -> io::Result<PathBuf> {
            fs::create_dir_all(directory)?;
            let path = directory.join(format!(".nemo-write-{}.partial", id.to_string().repeat(32)));
            fs::write(&path, b"12")?;
            age(&path, 2 * MIN_AGE)?;
            Ok(path)
        };
        let top = dead(root.path(), 'a')?;
        let deep = dead(&root.path().join("x/y/z"), 'b')?;
        let skipped = dead(&root.path().join("backups"), 'c')?;
        let skip = |path: &Path| path.file_name().is_some_and(|name| name == "backups");

        let shallow = sweep_tree(root.path(), 1, &skip);
        assert_eq!(shallow.removed, 1);
        assert!(!top.exists() && deep.exists() && skipped.exists());
        let full = inspect_tree(root.path(), usize::MAX, &skip);
        assert_eq!(full.removed, 1);
        assert_eq!(sweep_tree(root.path(), usize::MAX, &skip).removed, 1);
        assert!(!deep.exists() && skipped.exists(), "un dossier exclu n'est jamais parcouru");
        Ok(())
    }
}
