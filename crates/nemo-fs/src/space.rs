//! Espace libre d'un volume.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// Octets disponibles pour une écriture sur le volume qui contient `path`.
///
/// `path` doit exister.
pub fn available_space(path: &Path) -> io::Result<u64> {
    // GetDiskFreeSpaceEx (Windows) accepte un chemin inexistant et renvoie l'espace
    // du volume. Garder le contrat commun : le chemin fourni doit exister.
    fs::metadata(path)?;
    fs2::available_space(path)
}

/// Octets disponibles sur le volume où `path` serait créé : celui de son plus
/// proche ancêtre existant. Utile pour un dossier de travail pas encore créé.
pub fn available_space_near(path: &Path) -> io::Result<u64> {
    let mut candidate: PathBuf = path.to_path_buf();
    loop {
        match available_space(&candidate) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if !candidate.pop() || candidate.as_os_str().is_empty() {
                    return available_space(Path::new("."));
                }
            }
            other => return other,
        }
    }
}
