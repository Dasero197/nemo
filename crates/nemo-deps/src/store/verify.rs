//! Manifeste des fichiers d'une version : parcours et empreintes.

use super::*;
use nemo_fs::ReadablePath;

type Manifest = (Vec<ReceiptFile>, Vec<(String, String)>);

pub(super) fn manifest(root: &Path) -> Result<Manifest> {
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
        .map_err(|error| DepsError::io(format!("lecture de {}", directory.readable()), &error))?;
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
                    format!("nom de fichier non UTF-8 : {}", path.readable()),
                )
            })?;
        let kind = entry
            .file_type()
            .map_err(|error| DepsError::io(format!("inspection de {}", path.readable()), &error))?;
        if kind.is_symlink() {
            let target = std::fs::read_link(&path).map_err(|error| {
                DepsError::io(format!("lecture du lien {}", path.readable()), &error)
            })?;
            links.push((relative, target.to_string_lossy().into_owned()));
        } else if kind.is_dir() {
            walk(root, &path, files, links)?;
        } else if kind.is_file() {
            let size = entry
                .metadata()
                .map_err(|error| {
                    DepsError::io(format!("inspection de {}", path.readable()), &error)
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

impl ResourceStore {
    /// Revérifie la présence, la taille et l'empreinte de chaque fichier.
    pub fn verify(&self, key: &ResourceKey) -> Result<Option<VerifyReport>> {
        self.check_files(key, true)
    }

    /// Contrôle rapide : présence et taille de chaque fichier du reçu, sans
    /// recalculer d'empreinte. Pour un diagnostic fréquent ; `verify` reste le
    /// contrôle complet.
    pub fn check(&self, key: &ResourceKey) -> Result<Option<VerifyReport>> {
        self.check_files(key, false)
    }

    fn check_files(&self, key: &ResourceKey, hash: bool) -> Result<Option<VerifyReport>> {
        let Some(installed) = self.current(key)? else {
            return Ok(None);
        };
        let mut problems = Vec::new();
        for file in &installed.receipt.files {
            let path = installed.directory.join(&file.path);
            match std::fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.is_file() && metadata.len() == file.size => {
                    if !hash {
                        continue;
                    }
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
}
