//! Droits privés de tout ce que Nemo crée (Unix : dossiers 0700, fichiers 0600).
//!
//! Une seule politique sert tous les crates : les dossiers se créent avec
//! [`create_dir_all_private`] et [`create_dir_private`], les fichiers avec
//! [`private_create_new`] (ou [`crate::write_atomic`] en [`crate::Mode::Private`]).
//! Les droits sont posés à la création, sans fenêtre où le fichier serait lisible
//! par d'autres comptes. Sous Windows, les droits sont hérités du dossier parent
//! (ACL du profil de l'utilisateur) : il n'y a rien à poser et ces fonctions se
//! comportent comme leurs équivalents de `std::fs`.
//!
//! [`find_exposed`] sert `nemo doctor` : il repère, sans rien modifier, ce qu'un
//! vault créé par une version antérieure laisse lisible par d'autres comptes.

use std::{
    fs::{self, OpenOptions},
    io,
    path::{Path, PathBuf},
};

/// Droits des dossiers privés.
#[cfg(unix)]
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
/// Droits des fichiers privés.
#[cfg(unix)]
const PRIVATE_FILE_MODE: u32 = 0o600;

fn private_directory_builder(recursive: bool) -> fs::DirBuilder {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(recursive);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(PRIVATE_DIRECTORY_MODE);
    }
    builder
}

/// Crée `path` et ses parents manquants, privés pour leur seul propriétaire.
///
/// Un dossier déjà présent garde ses droits : Nemo ne durcit jamais en silence
/// ce qu'il n'a pas créé.
///
/// # Errors
/// L'erreur du système si un dossier ne peut être créé.
pub fn create_dir_all_private(path: impl AsRef<Path>) -> io::Result<()> {
    private_directory_builder(true).create(path.as_ref())
}

/// Crée le seul dossier `path` (son parent doit exister), privé ; échoue s'il
/// existe déjà, comme `std::fs::create_dir`.
///
/// # Errors
/// L'erreur du système, dont `AlreadyExists`.
pub fn create_dir_private(path: impl AsRef<Path>) -> io::Result<()> {
    private_directory_builder(false).create(path.as_ref())
}

/// Options pour créer un fichier neuf en écriture, privé pour son seul
/// propriétaire (0600 sous Unix), sans jamais suivre un lien ni remplacer un
/// fichier existant.
#[must_use]
pub fn private_create_new() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(PRIVATE_FILE_MODE);
    }
    options
}

/// Options pour ouvrir en écriture à la fin un fichier qui peut exister (journal),
/// créé privé s'il est absent.
#[must_use]
pub fn private_append() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(PRIVATE_FILE_MODE);
    }
    options
}

/// Options pour ouvrir un fichier de verrou qui peut déjà exister (sans jamais
/// le tronquer), créé privé s'il est absent.
#[must_use]
pub fn private_lock_file() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(PRIVATE_FILE_MODE);
    }
    options
}

/// Crée un dossier temporaire neuf, nommé `<prefix>XXXXXX`, privé pour son seul
/// propriétaire (0700 sous Unix) dès sa création, dans le dossier temporaire du
/// système. `tempfile` suit sinon l'umask pour les dossiers : un dossier de
/// pages rendues ou un document reçu y serait listable par les autres comptes.
///
/// # Errors
/// L'erreur du système si le dossier ne peut être créé.
pub fn private_tempdir(prefix: &str) -> io::Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE));
    }
    builder.tempdir()
}

/// Crée un fichier vide privé s'il est absent, sans toucher à son contenu s'il
/// existe. Sert à poser les droits d'un fichier qu'une bibliothèque ouvrira
/// ensuite (la base SQLite et ses fichiers annexes en héritent).
///
/// # Errors
/// L'erreur du système si le fichier ne peut être créé.
pub fn ensure_private_file(path: &Path) -> io::Result<()> {
    match private_create_new().open(path) {
        Ok(_file) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

/// Rend privé (0600) un fichier existant qu'un outil externe a créé selon
/// l'umask. Sans effet si le fichier n'existe pas ; sans effet hors Unix.
///
/// # Errors
/// L'erreur du système si les droits ne peuvent être changés.
pub fn restrict_existing_file(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        match std::fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_file() => {
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            }
            Ok(_) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// Un élément lisible ou accessible par le groupe ou les autres comptes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExposedEntry {
    /// Chemin de l'élément.
    pub path: PathBuf,
    /// Droits Unix (`mode & 0o777`).
    pub mode: u32,
}

/// Résultat de [`find_exposed`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Exposure {
    /// Éléments examinés.
    pub examined: usize,
    /// Nombre d'éléments exposés trouvés.
    pub exposed: usize,
    /// Premiers éléments exposés (au plus `sample` demandés).
    pub samples: Vec<ExposedEntry>,
    /// `false` quand la borne d'examen a été atteinte : la vérification est partielle.
    pub complete: bool,
}

/// Cherche sous `root` (racine comprise) les dossiers et fichiers dont le
/// groupe ou les autres comptes ont un droit, en examinant au plus `limit`
/// éléments. Les liens symboliques ne sont ni suivis ni comptés ; le contenu
/// d'un dossier `.git` (écrit par git) n'est pas examiné, le dossier lui-même l'est.
///
/// Sous Windows (droits hérités), rien n'est jamais exposé et la vérification
/// est complète.
#[must_use]
pub fn find_exposed(root: &Path, limit: usize, sample: usize) -> Exposure {
    #[cfg(unix)]
    let mut report = Exposure { complete: true, ..Exposure::default() };
    #[cfg(not(unix))]
    let report = Exposure { complete: true, ..Exposure::default() };
    #[cfg(unix)]
    {
        let mut pending = vec![root.to_path_buf()];
        while let Some(path) = pending.pop() {
            if report.examined >= limit {
                report.complete = false;
                break;
            }
            let Ok(metadata) = fs::symlink_metadata(&path) else { continue };
            if metadata.file_type().is_symlink() {
                continue;
            }
            report.examined += 1;
            record_if_exposed(&mut report, &path, &metadata, sample);
            // Le contenu d'un dépôt git est écrit par git, hors de la politique de
            // Nemo (objets en 0444, dossiers selon l'umask) : un dossier `.git`
            // privé suffit à le fermer aux autres comptes.
            if path.file_name().is_some_and(|name| name == ".git") {
                continue;
            }
            if metadata.is_dir()
                && let Ok(entries) = fs::read_dir(&path)
            {
                let mut children: Vec<PathBuf> =
                    entries.flatten().map(|entry| entry.path()).collect();
                children.sort();
                pending.extend(children.into_iter().rev());
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (root, limit, sample);
    }
    report
}

#[cfg(unix)]
fn record_if_exposed(report: &mut Exposure, path: &Path, metadata: &fs::Metadata, sample: usize) {
    use std::os::unix::fs::PermissionsExt;
    let mode = metadata.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        report.exposed += 1;
        if report.samples.len() < sample {
            report.samples.push(ExposedEntry { path: path.to_path_buf(), mode });
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn mode(path: &Path) -> io::Result<u32> {
        Ok(fs::metadata(path)?.permissions().mode() & 0o777)
    }

    #[test]
    fn created_directories_and_files_are_private_whatever_the_umask() -> TestResult {
        let root = tempfile::tempdir()?;
        let nested = root.path().join("a/b/c");
        create_dir_all_private(&nested)?;
        for directory in ["a", "a/b", "a/b/c"] {
            assert_eq!(mode(&root.path().join(directory))?, 0o700, "{directory}");
        }
        let single = root.path().join("single");
        create_dir_private(&single)?;
        assert_eq!(mode(&single)?, 0o700);
        assert!(create_dir_private(&single).is_err());

        let file = nested.join("file");
        private_create_new().open(&file)?;
        assert_eq!(mode(&file)?, 0o600);
        assert!(private_create_new().open(&file).is_err(), "jamais de remplacement");
        let journal = nested.join("journal");
        private_append().open(&journal)?;
        assert_eq!(mode(&journal)?, 0o600);
        let database = nested.join("db");
        ensure_private_file(&database)?;
        ensure_private_file(&database)?;
        assert_eq!(mode(&database)?, 0o600);
        Ok(())
    }

    #[test]
    fn lock_files_and_temporary_directories_are_private_whatever_the_umask() -> TestResult {
        let root = tempfile::tempdir()?;
        let lock = root.path().join("a.lock");
        private_lock_file().open(&lock)?;
        assert_eq!(mode(&lock)?, 0o600);
        fs::write(&lock, b"kept")?;
        private_lock_file().open(&lock)?;
        assert_eq!(fs::read(&lock)?, b"kept", "un verrou existant n'est jamais tronqué");

        let directory = private_tempdir("nemo-test-")?;
        assert_eq!(mode(directory.path())?, 0o700);
        let name = directory.path().file_name().map(|name| name.to_string_lossy().into_owned());
        assert!(name.is_some_and(|name| name.starts_with("nemo-test-")));
        Ok(())
    }

    #[test]
    fn an_existing_directory_keeps_its_rights() -> TestResult {
        let root = tempfile::tempdir()?;
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o755))?;
        create_dir_all_private(root.path())?;
        assert_eq!(mode(root.path())?, 0o755);
        Ok(())
    }

    #[test]
    fn exposure_lists_group_and_other_access_and_never_follows_links() -> TestResult {
        let root = tempfile::tempdir()?;
        let vault = root.path().join("vault");
        create_dir_all_private(vault.join("inner"))?;
        private_create_new().open(vault.join("inner/secret"))?;
        assert_eq!(
            find_exposed(&vault, 100, 5),
            Exposure { examined: 3, exposed: 0, samples: Vec::new(), complete: true }
        );

        let open_file = vault.join("inner/open");
        fs::write(&open_file, b"x")?;
        fs::set_permissions(&open_file, fs::Permissions::from_mode(0o644))?;
        fs::set_permissions(vault.join("inner"), fs::Permissions::from_mode(0o750))?;
        let outside = root.path().join("outside");
        fs::create_dir(&outside)?;
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o755))?;
        symlink(&outside, vault.join("link"))?;

        let report = find_exposed(&vault, 100, 1);
        assert_eq!(report.exposed, 2);
        assert_eq!(report.samples.len(), 1);
        assert!(report.complete);
        Ok(())
    }

    #[test]
    fn git_content_is_not_examined_but_the_git_folder_is() -> TestResult {
        let root = tempfile::tempdir()?;
        let vault = root.path().join("vault");
        create_dir_all_private(vault.join(".git/objects"))?;
        let object = vault.join(".git/objects/aa");
        fs::write(&object, b"x")?;
        fs::set_permissions(&object, fs::Permissions::from_mode(0o444))?;
        assert_eq!(find_exposed(&vault, 100, 5).exposed, 0);
        fs::set_permissions(vault.join(".git"), fs::Permissions::from_mode(0o755))?;
        assert_eq!(find_exposed(&vault, 100, 5).exposed, 1);
        Ok(())
    }

    #[test]
    fn a_partial_scan_says_so() -> TestResult {
        let root = tempfile::tempdir()?;
        for index in 0..5 {
            private_create_new().open(root.path().join(format!("f{index}")))?;
        }
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))?;
        let report = find_exposed(root.path(), 3, 1);
        assert!(!report.complete);
        assert_eq!(report.examined, 3);
        Ok(())
    }
}
