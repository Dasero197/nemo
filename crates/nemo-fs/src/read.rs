//! Lecture bornée d'un fichier régulier.

use crate::ReadablePath;
use std::{
    fs::{self, File},
    io::{self, Read},
    path::Path,
};

/// Lit `path` s'il existe : `Ok(None)` quand il est absent.
///
/// Refuse un lien symbolique, un dossier, un tube ou tout fichier non régulier,
/// ainsi qu'un contenu de plus de `max_bytes` octets, même s'il grandit pendant
/// la lecture.
pub fn read_bounded(path: &Path, max_bytes: u64) -> io::Result<Option<Vec<u8>>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(irregular(path));
    }
    if metadata.len() > max_bytes {
        return Err(too_large(path, max_bytes));
    }
    let file = File::open(path)?;
    // Le chemin a pu être remplacé entre l'inspection et l'ouverture.
    if !file.metadata()?.is_file() {
        return Err(irregular(path));
    }
    let mut contents = Vec::new();
    file.take(max_bytes.saturating_add(1)).read_to_end(&mut contents)?;
    if contents.len() as u64 > max_bytes {
        return Err(too_large(path, max_bytes));
    }
    Ok(Some(contents))
}

/// Comme [`read_bounded`], mais un fichier absent est une erreur `NotFound`.
pub fn read_bounded_required(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
    read_bounded(path, max_bytes)?.ok_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, format!("{} est introuvable", path.readable()))
    })
}

/// Comme [`read_bounded`], pour un fichier texte UTF-8.
pub fn read_bounded_to_string(path: &Path, max_bytes: u64) -> io::Result<Option<String>> {
    read_bounded(path, max_bytes)?
        .map(|bytes| {
            String::from_utf8(bytes).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{} n'est pas un texte UTF-8", path.readable()),
                )
            })
        })
        .transpose()
}

fn irregular(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("{} doit être un fichier régulier non symbolique", path.readable()),
    )
}

fn too_large(path: &Path, max_bytes: u64) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("{} dépasse la limite de {max_bytes} octets", path.readable()),
    )
}
