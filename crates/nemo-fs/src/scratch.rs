//! Dossiers de travail verrouillés, balayés après un arrêt brutal.
//!
//! Un [`ScratchGroup`] est un dossier `<racine>/<uuid>/` dont le fichier `lock`
//! reste verrouillé tant que son propriétaire vit. Le système libère le verrou
//! à la mort du processus (arrêt brutal, manque de mémoire, coupure de courant) :
//! un dossier dont le verrou est libre n'a plus de propriétaire, et [`sweep`] le
//! retire. Le verrou porte sur un fichier dédié, jamais sur les données, pour ne
//! pas bloquer les écritures d'un programme externe sous Windows.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use uuid::Uuid;

use crate::lock::{self, LockGuard};

pub mod partial;
pub mod stamp;

/// Nom du fichier de verrou d'un groupe.
const LOCK_FILE: &str = "lock";

/// Âge à partir duquel un groupe sans fichier de verrou est tenu pour abandonné :
/// avant, son créateur peut être entre la création du dossier et la prise du verrou.
pub const UNLOCKED_GROUP_MIN_AGE: Duration = Duration::from_secs(3600);

/// Nombre d'essais de création quand un balayage concurrent retire le groupe
/// naissant entre sa création et la prise de son verrou.
const CREATE_ATTEMPTS: usize = 4;

/// Dossier de travail privé à une exécution, retiré à sa fin.
#[derive(Debug)]
pub struct ScratchGroup {
    path: PathBuf,
    // Relâché après `Drop::drop` : le groupe est retiré tant qu'il est verrouillé.
    _lock: LockGuard,
}

impl ScratchGroup {
    /// Crée un groupe neuf sous `root` (créé au besoin) et en prend le verrou.
    ///
    /// # Errors
    /// L'erreur du système si le dossier ou le verrou ne peuvent être créés.
    pub fn create(root: &Path) -> io::Result<Self> {
        Self::create_with(root, &mut |_| {})
    }

    /// `create`, avec `after_lock` appelé juste après la prise du verrou : un
    /// test y retire le dossier, comme un balayage concurrent qui aurait gagné
    /// la course.
    fn create_with(root: &Path, after_lock: &mut dyn FnMut(&Path)) -> io::Result<Self> {
        let mut last_error = None;
        for _ in 0..CREATE_ATTEMPTS {
            // La racine est recréée à chaque essai : un appelant qui la retire quand elle
            // est vide (`remove_root_if_empty`) peut la retirer entre deux étapes.
            crate::create_dir_all_private(root)?;
            let path = root.join(Uuid::now_v7().to_string());
            match crate::create_dir_private(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    last_error = Some(error);
                    continue;
                }
                Err(error) => return Err(error),
            }
            match lock::try_exclusive(&path.join(LOCK_FILE)) {
                Ok(Some(guard)) => {
                    after_lock(&path);
                    // Un balayage qui a retiré le dossier entre l'ouverture du
                    // fichier et sa prise de verrou laisse un verrou valide sur
                    // un fichier supprimé : le groupe n'existe plus.
                    if fs::symlink_metadata(path.join(LOCK_FILE))
                        .is_ok_and(|metadata| metadata.is_file())
                    {
                        return Ok(Self { path, _lock: guard });
                    }
                    last_error = Some(io::Error::new(
                        io::ErrorKind::NotFound,
                        "le dossier de travail a été retiré par un balayage concurrent",
                    ));
                }
                // Un balayage a pris le verrou ou retiré le dossier : on recommence.
                Ok(None) => {
                    last_error = Some(io::Error::other(
                        "le verrou du dossier de travail est tenu par un autre processus",
                    ));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => last_error = Some(error),
                Err(error) => {
                    let _cleanup = fs::remove_dir_all(&path);
                    return Err(error);
                }
            }
        }
        Err(last_error.unwrap_or_else(|| io::Error::other("création du dossier de travail")))
    }

    /// Dossier du groupe.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Garde le dossier au lieu de le retirer, et rend son chemin. Dernier recours :
    /// le fichier de verrou est supprimé, donc un balayage ne retire le dossier
    /// qu'après [`UNLOCKED_GROUP_MIN_AGE`], jamais aussitôt que le processus meurt.
    #[must_use]
    pub fn detach(self) -> PathBuf {
        let _removed = fs::remove_file(self.path.join(LOCK_FILE));
        let path = self.path.clone();
        // Pas de `Drop` : le dossier reste. La poignée du verrou est fermée à la fin du processus.
        std::mem::forget(self);
        path
    }
}

impl Drop for ScratchGroup {
    fn drop(&mut self) {
        let _remove_result = fs::remove_dir_all(&self.path);
    }
}

/// Retire `root` s'il est vide : le dernier groupe parti, plus rien ne le justifie.
/// Meilleur effort ; un dossier non vide ou concurrent reste en place.
pub fn remove_root_if_empty(root: &Path) {
    let _ignored = fs::remove_dir(root);
}

/// Ce qu'un balayage a retiré (ou, en lecture seule, trouvé) et ce qu'il a gardé.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SweepReport {
    /// Éléments retirés ou, pour [`inspect`], orphelins.
    pub removed: usize,
    /// Octets qu'ils occupaient.
    pub bytes: u64,
    /// Éléments laissés en place (propriétaire vivant ou trop récents).
    pub kept: usize,
}

/// Retire les groupes de `root` dont le propriétaire est mort.
///
/// Un groupe sans fichier de verrou peut être en cours de création : il n'est
/// retiré que si son contenu est plus ancien que `min_age`. Les erreurs de
/// retrait sont ignorées (meilleur effort) : le groupe reste pour le prochain
/// balayage.
#[must_use]
pub fn sweep(root: &Path, min_age: Duration) -> SweepReport {
    scan(root, min_age, true)
}

/// Comme [`sweep`], sans rien retirer ni créer : `removed` compte les orphelins.
#[must_use]
pub fn inspect(root: &Path, min_age: Duration) -> SweepReport {
    scan(root, min_age, false)
}

fn scan(root: &Path, min_age: Duration, remove: bool) -> SweepReport {
    let mut report = SweepReport::default();
    let Ok(entries) = fs::read_dir(root) else {
        return report;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_dir()) {
            continue;
        }
        let lock_path = path.join(LOCK_FILE);
        // Un verrou ne se sonde que sur un fichier existant : sonder un fichier
        // absent le créerait, ce qui écrirait dans un groupe sans verrou.
        let guard = if fs::symlink_metadata(&lock_path).is_ok_and(|metadata| metadata.is_file()) {
            match lock::try_exclusive(&lock_path) {
                Ok(Some(guard)) => Some(guard),
                Ok(None) | Err(_) => {
                    report.kept += 1;
                    continue;
                }
            }
        } else if is_older_than(&path, min_age) {
            None
        } else {
            report.kept += 1;
            continue;
        };
        let bytes = tree_size(&path);
        if remove && fs::remove_dir_all(&path).is_err() {
            report.kept += 1;
            continue;
        }
        drop(guard);
        report.removed += 1;
        report.bytes = report.bytes.saturating_add(bytes);
    }
    report
}

/// Retire, parmi les enfants directs de `directory`, ceux que `matcher` désigne
/// et dont le fichier le plus récent a plus de `min_age`. Sert aux restes sans
/// verrou d'anciennes versions : l'âge est alors le seul indice d'abandon.
#[must_use]
pub fn sweep_stale_files(
    directory: &Path,
    matcher: impl Fn(&Path) -> bool,
    min_age: Duration,
) -> SweepReport {
    stale_scan(directory, &matcher, min_age, true)
}

/// Comme [`sweep_stale_files`], sans rien retirer.
#[must_use]
pub fn inspect_stale_files(
    directory: &Path,
    matcher: impl Fn(&Path) -> bool,
    min_age: Duration,
) -> SweepReport {
    stale_scan(directory, &matcher, min_age, false)
}

fn stale_scan(
    directory: &Path,
    matcher: &dyn Fn(&Path) -> bool,
    min_age: Duration,
    remove: bool,
) -> SweepReport {
    let mut report = SweepReport::default();
    let Ok(entries) = fs::read_dir(directory) else {
        return report;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !matcher(&path) {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !is_older_than(&path, min_age) {
            report.kept += 1;
            continue;
        }
        let bytes = tree_size(&path);
        if remove {
            let result =
                if metadata.is_dir() { fs::remove_dir_all(&path) } else { fs::remove_file(&path) };
            if result.is_err() {
                report.kept += 1;
                continue;
            }
        }
        report.removed += 1;
        report.bytes = report.bytes.saturating_add(bytes);
    }
    report
}

/// Retire, parmi `directories`, ceux qui sont vides et que rien n'a touchés depuis
/// `min_age` : le dossier d'une ressource dont l'écriture a été tuée, une fois son
/// partiel balayé. Un dossier non vide ou récent reste (`kept` compte les vides trop récents).
#[must_use]
pub fn sweep_empty_directories(directories: &[PathBuf], min_age: Duration) -> SweepReport {
    empty_directories(directories, min_age, true)
}

/// Comme [`sweep_empty_directories`], sans rien retirer.
#[must_use]
pub fn inspect_empty_directories(directories: &[PathBuf], min_age: Duration) -> SweepReport {
    empty_directories(directories, min_age, false)
}

fn empty_directories(directories: &[PathBuf], min_age: Duration, remove: bool) -> SweepReport {
    let mut report = SweepReport::default();
    for path in directories {
        if !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir()) {
            continue;
        }
        if fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_some()) {
            continue;
        }
        if !is_older_than(path, min_age) {
            report.kept += 1;
            continue;
        }
        // `remove_dir` refuse un dossier devenu non vide entre-temps.
        if remove && fs::remove_dir(path).is_err() {
            report.kept += 1;
            continue;
        }
        report.removed += 1;
    }
    report
}

/// Vrai si rien dans l'arbre de `path` n'a été modifié depuis `min_age`.
fn is_older_than(path: &Path, min_age: Duration) -> bool {
    let Some(cutoff) = SystemTime::now().checked_sub(min_age) else {
        return false;
    };
    newest_modification(path).is_some_and(|newest| newest <= cutoff)
}

fn newest_modification(path: &Path) -> Option<SystemTime> {
    let metadata = fs::symlink_metadata(path).ok()?;
    let mut newest = metadata.modified().ok()?;
    if metadata.is_dir() {
        for entry in fs::read_dir(path).ok()?.flatten() {
            if let Some(child) = newest_modification(&entry.path()) {
                newest = newest.max(child);
            }
        }
    }
    Some(newest)
}

/// Taille cumulée des fichiers réguliers de l'arbre, sans suivre de lien.
fn tree_size(path: &Path) -> u64 {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return 0;
    };
    if metadata.is_dir() {
        return fs::read_dir(path)
            .map(|entries| {
                entries
                    .flatten()
                    .fold(0_u64, |total, entry| total.saturating_add(tree_size(&entry.path())))
            })
            .unwrap_or(0);
    }
    if metadata.is_file() { metadata.len() } else { 0 }
}

#[cfg(test)]
mod tests {
    use std::{fs::File, time::SystemTime};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const HOUR: Duration = Duration::from_secs(3600);

    /// Un groupe dont le propriétaire est mort : dossier et fichier de verrou libre.
    fn abandoned_group(root: &Path, payload: &[u8]) -> io::Result<PathBuf> {
        let path = root.join(Uuid::now_v7().to_string());
        fs::create_dir_all(&path)?;
        fs::write(path.join(LOCK_FILE), b"")?;
        fs::write(path.join("output.partial.wav"), payload)?;
        Ok(path)
    }

    fn age(path: &Path, by: Duration) -> io::Result<()> {
        let mut options = File::options();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // Windows exige BACKUP_SEMANTICS pour ouvrir un dossier et régler son mtime.
            // WRITE_ATTRIBUTES suffit et évite de demander un accès en écriture au contenu.
            options.access_mode(0x0100).custom_flags(0x0200_0000);
        }
        #[cfg(not(windows))]
        options.read(true);
        let file = options.open(path)?;
        file.set_modified(SystemTime::now() - by)
    }

    #[test]
    fn a_group_with_a_free_lock_is_swept_and_a_held_one_is_kept() -> TestResult {
        let root = tempfile::tempdir()?;
        let dead = abandoned_group(root.path(), b"12345")?;
        let alive = ScratchGroup::create(root.path())?;
        fs::write(alive.path().join("output.partial.wav"), b"vivant")?;

        let report = sweep(root.path(), HOUR);

        assert_eq!(report, SweepReport { removed: 1, bytes: 5, kept: 1 });
        assert!(!dead.exists());
        assert!(alive.path().join("output.partial.wav").exists());
        Ok(())
    }

    #[test]
    fn a_detached_group_stays_and_is_only_swept_once_old() -> TestResult {
        let root = tempfile::tempdir()?;
        let group = ScratchGroup::create(root.path())?;
        fs::write(group.path().join("received"), b"recu")?;
        let path = group.detach();
        assert!(path.join("received").exists());
        assert!(!path.join(LOCK_FILE).exists());
        assert_eq!(sweep(root.path(), HOUR).removed, 0, "récent : gardé");
        age(&path.join("received"), 2 * HOUR)?;
        age(&path, 2 * HOUR)?;
        assert_eq!(sweep(root.path(), HOUR).removed, 1, "ancien : balayé");
        Ok(())
    }

    #[test]
    fn removing_an_empty_root_leaves_a_busy_one() -> TestResult {
        let base = tempfile::tempdir()?;
        let root = base.path().join("work");
        let group = ScratchGroup::create(&root)?;
        remove_root_if_empty(&root);
        assert!(root.exists(), "un groupe vivant garde sa racine");
        drop(group);
        remove_root_if_empty(&root);
        assert!(!root.exists());
        // La racine retirée est recréée à la création suivante.
        let again = ScratchGroup::create(&root)?;
        assert!(again.path().exists());
        Ok(())
    }

    #[test]
    fn a_group_removed_by_a_concurrent_sweep_is_created_again() -> TestResult {
        let root = tempfile::tempdir()?;
        let mut removed = Vec::new();
        let group = ScratchGroup::create_with(root.path(), &mut |path| {
            if removed.is_empty() {
                removed.push(path.to_path_buf());
                let _ = fs::remove_dir_all(path);
            }
        })?;

        assert_eq!(removed.len(), 1, "le premier essai a été sabordé");
        assert_ne!(group.path(), removed[0]);
        assert!(group.path().join(LOCK_FILE).is_file(), "le groupe retourné existe");
        Ok(())
    }

    #[test]
    fn dropping_a_group_removes_its_directory() -> TestResult {
        let root = tempfile::tempdir()?;
        let group = ScratchGroup::create(root.path().join("audio").as_path())?;
        let path = group.path().to_path_buf();
        fs::create_dir(path.join("deepfilter"))?;
        fs::write(path.join("deepfilter").join("source.wav"), b"x")?;
        assert!(path.join(LOCK_FILE).exists());
        drop(group);
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn sweep_ignores_files_and_missing_roots() -> TestResult {
        let root = tempfile::tempdir()?;
        fs::write(root.path().join("stray.txt"), b"x")?;
        assert_eq!(sweep(root.path(), HOUR), SweepReport::default());
        assert_eq!(sweep(&root.path().join("absent"), HOUR), SweepReport::default());
        assert!(root.path().join("stray.txt").exists());
        Ok(())
    }

    #[test]
    fn a_group_without_a_lock_file_is_kept_until_it_is_old() -> TestResult {
        let root = tempfile::tempdir()?;
        let fresh = root.path().join("fresh");
        fs::create_dir(&fresh)?;
        assert_eq!(sweep(root.path(), HOUR), SweepReport { removed: 0, bytes: 0, kept: 1 });
        assert!(!fresh.join(LOCK_FILE).exists(), "le balayage ne crée aucun verrou");

        age(&fresh, 2 * HOUR)?;
        assert_eq!(sweep(root.path(), HOUR).removed, 1);
        assert!(!fresh.exists());
        Ok(())
    }

    #[test]
    fn inspect_never_removes() -> TestResult {
        let root = tempfile::tempdir()?;
        let dead = abandoned_group(root.path(), b"abc")?;
        let report = inspect(root.path(), HOUR);
        assert_eq!(report, SweepReport { removed: 1, bytes: 3, kept: 0 });
        assert!(dead.join("output.partial.wav").exists());
        Ok(())
    }

    #[test]
    fn sweep_stale_files_keeps_recent_and_removes_old() -> TestResult {
        let directory = tempfile::tempdir()?;
        let old = directory.path().join(".nemo-old.partial.wav");
        let fresh = directory.path().join(".nemo-fresh.partial.wav");
        let other = directory.path().join("normalized.wav");
        let old_directory = directory.path().join(".nemo-dir.partial.deepfilter");
        fs::write(&old, b"1234")?;
        fs::write(&fresh, b"x")?;
        fs::write(&other, b"keep")?;
        fs::create_dir(&old_directory)?;
        let inside = old_directory.join("source.wav");
        fs::write(&inside, b"123456")?;
        age(&inside, 3 * HOUR)?;
        age(&old_directory, 3 * HOUR)?;
        age(&old, 3 * HOUR)?;
        age(&other, 3 * HOUR)?;
        let matcher = |path: &Path| {
            path.file_name().and_then(|name| name.to_str()).is_some_and(|n| n.starts_with(".nemo-"))
        };

        let report = sweep_stale_files(directory.path(), matcher, 2 * HOUR);

        assert_eq!(report, SweepReport { removed: 2, bytes: 10, kept: 1 });
        assert!(!old.exists() && !old_directory.exists());
        assert!(fresh.exists() && other.exists());
        Ok(())
    }

    #[test]
    fn inspecting_stale_files_removes_nothing() -> TestResult {
        let directory = tempfile::tempdir()?;
        let old = directory.path().join(".nemo-old.partial.wav");
        fs::write(&old, b"1234")?;
        age(&old, 3 * HOUR)?;
        let report = inspect_stale_files(directory.path(), |_| true, 2 * HOUR);
        assert_eq!(report, SweepReport { removed: 1, bytes: 4, kept: 0 });
        assert!(old.exists());
        Ok(())
    }

    #[test]
    fn a_directory_with_a_recent_file_inside_is_not_stale() -> TestResult {
        let directory = tempfile::tempdir()?;
        let group = directory.path().join(".nemo-dir.partial.deepfilter");
        fs::create_dir(&group)?;
        fs::write(group.join("source.wav"), b"recent")?;
        age(&group, 3 * HOUR)?;
        let report = sweep_stale_files(directory.path(), |_| true, 2 * HOUR);
        assert_eq!(report, SweepReport { removed: 0, bytes: 0, kept: 1 });
        assert!(group.exists());
        Ok(())
    }

    #[test]
    fn only_old_empty_directories_are_removed() -> TestResult {
        let root = tempfile::tempdir()?;
        let old_empty = root.path().join("old-empty");
        let fresh_empty = root.path().join("fresh-empty");
        let full = root.path().join("full");
        for directory in [&old_empty, &fresh_empty, &full] {
            fs::create_dir(directory)?;
        }
        fs::write(full.join("original.pdf"), b"x")?;
        age(&old_empty, HOUR)?;
        age(&full, HOUR)?;
        let all =
            vec![old_empty.clone(), fresh_empty.clone(), full.clone(), root.path().join("absent")];

        assert_eq!(inspect_empty_directories(&all, Duration::from_secs(60)).removed, 1);
        assert!(old_empty.exists(), "l'inventaire ne retire rien");
        let report = sweep_empty_directories(&all, Duration::from_secs(60));
        assert_eq!((report.removed, report.kept), (1, 1));
        assert!(!old_empty.exists() && fresh_empty.exists() && full.exists());
        Ok(())
    }
}
