//! Écriture atomique d'un petit fichier.

use crate::ReadablePath;
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

/// Droits du fichier publié.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Lisible par son seul propriétaire (0600 sous Unix) : configuration,
    /// registres, état. Le défaut pour tout fichier de l'utilisateur.
    Private,
    /// Droits par défaut du processus (umask) : fichiers destinés à être lus par
    /// d'autres programmes. Jamais pour ce que Nemo range dans le vault ou ses
    /// dossiers d'état : ceux-là sont privés.
    Shared,
}

/// Remplace `path` par `contents`, entièrement ou pas du tout.
///
/// Le fichier temporaire porte le nom unique que tout temporaire de Nemo reçoit
/// (`.nemo-write-<uuid>.partial`, voir [`crate::scratch::partial`]) et reste verrouillé
/// tant qu'il s'écrit : deux écrivains concurrents ne se mélangent jamais, le
/// dernier renommage gagne, et si Nemo meurt en route le prochain balayage retire
/// le reste. Il est créé sans jamais suivre un lien, écrit, synchronisé puis renommé ;
/// le dossier est ensuite synchronisé quand le système le permet. En cas d'échec,
/// le fichier temporaire est supprimé et la destination reste intacte.
///
/// Le dossier parent doit exister : le créer, et décider s'il est de confiance,
/// appartient à l'appelant.
pub fn write_atomic(path: &Path, contents: &[u8], mode: Mode) -> io::Result<()> {
    refuse_irregular_destination(path)?;
    let parent = parent_of(path);
    let temporary = temporary_path(path)?;
    let result = write_and_publish(&temporary, path, contents, mode);
    if result.is_err() {
        // Le temporaire peut ne pas exister (échec de création) : rien à signaler.
        let _ignored = fs::remove_file(&temporary);
        return result;
    }
    sync_directory(parent);
    Ok(())
}

fn write_and_publish(
    temporary: &Path,
    destination: &Path,
    contents: &[u8],
    mode: Mode,
) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if mode == Mode::Private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = mode;
    let mut file = options.open(temporary)?;
    // Un verrou indisponible (système de fichiers sans verrous) ne fait pas échouer
    // l'écriture : le temporaire reste alors protégé par son âge seulement.
    let _lock = crate::lock::try_lock_file(&file);
    file.write_all(contents)?;
    file.sync_all()?;
    drop(file);
    // Une destination devenue symbolique entre la vérification et le renommage
    // est remplacée par le fichier, jamais suivie : `rename` agit sur le lien.
    rename_replacing(temporary, destination)
}

/// Remplace `to` par le fichier `from` (renommage), avec les nouvelles tentatives de
/// [`write_atomic`] sous Windows quand un autre programme tient `to` ouvert un instant.
///
/// Pour publier un fichier écrit en flux (archive, copie volumineuse) dont le contenu ne
/// tient pas en mémoire. `from` et `to` doivent être sur le même volume ; le dossier n'est pas
/// synchronisé.
///
/// # Errors
/// Renvoie l'erreur d'E/S du renommage, après les nouvelles tentatives si elle est passagère.
pub fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    rename_replacing(from, to)
}

/// Renomme `from` en `to` (fichier ou dossier) en rejouant, sous Windows, les refus passagers
/// de quelques secondes au plus : un antivirus qui analyse un exécutable fraîchement extrait,
/// un programme encore lancé dans le dossier. Ailleurs, c'est `fs::rename`. Contrairement à
/// [`replace_file`], le renommage n'est pas fait pour écraser : un dossier destination non
/// vide reste refusé.
///
/// # Errors
/// Renvoie l'erreur d'E/S du renommage, après les nouvelles tentatives si elle est passagère.
pub fn rename_retrying(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        retry_replace(|| fs::rename(from, to), DIRECTORY_ATTEMPTS, DIRECTORY_PAUSE)
    }
    #[cfg(not(windows))]
    {
        fs::rename(from, to)
    }
}

/// Un refus passager, tel que [`rename_retrying`] le rejoue : accès refusé, violation de
/// partage ou de verrou. Sert aux appelants qui veulent l'expliquer à l'utilisateur ;
/// toujours faux hors Windows, où `PermissionDenied` est un vrai refus de droits et où
/// rien n'est rejoué.
#[must_use]
pub fn is_transient_rename_error(error: &io::Error) -> bool {
    cfg!(windows) && is_transient_replace_error(error)
}

#[cfg_attr(not(windows), allow(dead_code))]
const DIRECTORY_ATTEMPTS: u32 = 100;
#[cfg_attr(not(windows), allow(dead_code))]
const DIRECTORY_PAUSE: std::time::Duration = std::time::Duration::from_millis(50);

/// Sous Windows, un antivirus, l'indexeur ou un second écrivain qui remplace le
/// même fichier le tiennent ouvert un instant : le remplacement est alors refusé
/// (accès refusé, violation de partage ou de verrou). Quelques nouvelles
/// tentatives brèves suffisent.
#[cfg(windows)]
fn rename_replacing(from: &Path, to: &Path) -> io::Result<()> {
    retry_replace(|| fs::rename(from, to), REPLACE_ATTEMPTS, REPLACE_PAUSE)
}

#[cfg_attr(not(windows), allow(dead_code))]
const REPLACE_ATTEMPTS: u32 = 50;
#[cfg_attr(not(windows), allow(dead_code))]
const REPLACE_PAUSE: std::time::Duration = std::time::Duration::from_millis(10);

/// Rejoue `rename` tant que l'échec est passager, au plus `attempts` fois. Toute
/// autre erreur (dont `NotFound`) est rendue aussitôt. Portable pour être testée.
#[cfg_attr(not(windows), allow(dead_code))]
fn retry_replace(
    mut rename: impl FnMut() -> io::Result<()>,
    attempts: u32,
    pause: std::time::Duration,
) -> io::Result<()> {
    let mut attempt = 1;
    loop {
        match rename() {
            Err(error) if is_transient_replace_error(&error) && attempt < attempts => {
                attempt += 1;
                std::thread::sleep(pause);
            }
            result => return result,
        }
    }
}

/// Refus passager d'un remplacement : accès refusé (`PermissionDenied`), ou
/// violation de partage (code 32) et de verrou (code 33), que `std` range hors de
/// `PermissionDenied`. Seul Windows les produit ; le test reste portable.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_transient_replace_error(error: &io::Error) -> bool {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;
    error.kind() == io::ErrorKind::PermissionDenied
        || matches!(error.raw_os_error(), Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION))
}

#[cfg(not(windows))]
fn rename_replacing(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

/// Refuse d'écraser autre chose qu'un fichier régulier : un lien symbolique
/// redirigerait l'écriture, un dossier serait une erreur de chemin.
fn refuse_irregular_destination(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "refus de remplacer {} : ce n'est pas un fichier régulier",
                    path.readable()
                ),
            ))
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

pub(crate) fn parent_of(path: &Path) -> &Path {
    path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."))
}

fn temporary_path(path: &Path) -> io::Result<PathBuf> {
    if path.file_name().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("chemin sans nom de fichier : {}", path.readable()),
        ));
    }
    Ok(parent_of(path).join(crate::scratch::partial::new_name("write")))
}

/// Rend durable l'entrée renommée. Certains systèmes de fichiers (et Windows)
/// refusent d'ouvrir ou de synchroniser un dossier : l'écriture reste valide.
fn sync_directory(directory: &Path) {
    #[cfg(unix)]
    if let Ok(handle) = fs::File::open(directory) {
        let _best_effort = handle.sync_all();
    }
    #[cfg(not(unix))]
    let _ = directory;
}

#[cfg(test)]
mod replace_retry_tests {
    use super::*;

    #[test]
    fn rename_retrying_moves_a_directory_and_refuses_a_missing_source() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let from = directory.path().join("a");
        fs::create_dir(&from)?;
        fs::write(from.join("f"), b"x")?;
        let to = directory.path().join("b");
        rename_retrying(&from, &to)?;
        assert!(to.join("f").is_file() && !from.exists());
        let error = rename_retrying(&from, &to)
            .err()
            .ok_or_else(|| io::Error::other("source absente attendue"))?;
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(!is_transient_rename_error(&error));
        assert_eq!(is_transient_rename_error(&io::Error::from_raw_os_error(32)), cfg!(windows));
        Ok(())
    }

    #[test]
    fn sharing_and_lock_violations_are_retried_like_access_denied() {
        assert!(is_transient_replace_error(&io::Error::from(io::ErrorKind::PermissionDenied)));
        assert!(is_transient_replace_error(&io::Error::from_raw_os_error(32)));
        assert!(is_transient_replace_error(&io::Error::from_raw_os_error(33)));
        assert!(!is_transient_replace_error(&io::Error::from(io::ErrorKind::NotFound)));
        assert!(!is_transient_replace_error(&io::Error::from_raw_os_error(2)));
    }

    #[test]
    fn a_transient_failure_is_retried_until_it_succeeds() {
        let mut calls = 0;
        let result = retry_replace(
            || {
                calls += 1;
                if calls < 3 {
                    Err(io::Error::from(io::ErrorKind::PermissionDenied))
                } else {
                    Ok(())
                }
            },
            50,
            std::time::Duration::ZERO,
        );
        assert!(result.is_ok());
        assert_eq!(calls, 3);
    }

    #[test]
    fn a_persistent_sharing_violation_gives_up_after_the_attempt_limit() {
        let mut calls = 0;
        let result = retry_replace(
            || {
                calls += 1;
                Err(io::Error::from_raw_os_error(32))
            },
            5,
            std::time::Duration::ZERO,
        );
        assert!(result.is_err());
        assert_eq!(calls, 5);
    }

    #[test]
    fn a_non_transient_failure_is_returned_at_once() {
        let mut calls = 0;
        let result = retry_replace(
            || {
                calls += 1;
                Err(io::Error::from(io::ErrorKind::NotFound))
            },
            50,
            std::time::Duration::ZERO,
        );
        assert!(matches!(result, Err(ref error) if error.kind() == io::ErrorKind::NotFound));
        assert_eq!(calls, 1);
    }
}

#[cfg(test)]
mod temporary_name_tests {
    use super::*;

    #[test]
    fn the_temporary_of_an_atomic_write_has_the_name_every_sweep_recognises() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let destination = directory.path().join("config.toml");
        let temporary = temporary_path(&destination)?;
        let name = temporary.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        assert!(crate::scratch::partial::is_partial_name(name), "{name}");
        assert_eq!(temporary.parent(), Some(directory.path()));
        write_atomic(&destination, b"a = 1\n", Mode::Private)?;
        write_atomic(&destination, b"a = 2\n", Mode::Shared)?;
        assert_eq!(fs::read(&destination)?, b"a = 2\n");
        let entries = fs::read_dir(directory.path())?.count();
        assert_eq!(entries, 1, "aucun temporaire ne reste après une écriture réussie");
        Ok(())
    }
}
