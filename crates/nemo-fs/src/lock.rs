//! Verrous consultatifs inter-processus sur un fichier dédié.
//!
//! Le verrou porte sur un fichier réservé à cet usage (jamais sur les données) :
//! sous Windows, un verrou pose une plage d'octets qui bloquerait les écritures.
//! Le système libère le verrou à la fermeture du fichier, donc aussi quand le
//! processus meurt : aucun verrou périmé à nettoyer.

use crate::ReadablePath;
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io,
    path::Path,
    thread,
    time::{Duration, Instant},
};

/// Verrou tenu tant que la garde existe.
#[derive(Debug)]
pub struct LockGuard {
    // Fermer le fichier relâche le verrou.
    _file: File,
}

/// Prend le verrou exclusif s'il est libre ; `Ok(None)` s'il est tenu ailleurs.
pub fn try_exclusive(path: &Path) -> io::Result<Option<LockGuard>> {
    let file = open_lock_file(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(LockGuard { _file: file })),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Prend le verrou partagé s'il n'est pas tenu en exclusif ; `Ok(None)` sinon.
pub fn try_shared(path: &Path) -> io::Result<Option<LockGuard>> {
    let file = open_lock_file(path)?;
    match file.try_lock_shared() {
        Ok(()) => Ok(Some(LockGuard { _file: file })),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Tente le verrou exclusif d'un fichier déjà ouvert : `Ok(true)` s'il est pris,
/// `Ok(false)` quand un autre le tient. Toute autre erreur du système
/// (verrous non pris en charge, erreur d'entrée-sortie) est renvoyée telle
/// quelle, pour ne jamais la faire passer pour une opération concurrente.
pub fn try_lock_file(file: &File) -> io::Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Même chose pour le verrou partagé.
pub fn try_lock_file_shared(file: &File) -> io::Result<bool> {
    match file.try_lock_shared() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Attend le verrou exclusif au plus `timeout` ; `Ok(None)` s'il reste tenu.
pub fn exclusive_waiting(path: &Path, timeout: Duration) -> io::Result<Option<LockGuard>> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(guard) = try_exclusive(path)? {
            return Ok(Some(guard));
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(None);
        }
        thread::sleep(POLL_INTERVAL.min(deadline - now));
    }
}

const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Ouvre (ou crée, privé) le fichier de verrou, sans jamais suivre un lien.
fn open_lock_file(path: &Path) -> io::Result<File> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} doit être un fichier de verrou régulier", path.readable()),
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}
