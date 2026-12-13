//! Manifeste des fichiers d'une version : parcours et empreintes.

use super::*;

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
        .map_err(|error| DepsError::io(format!("lecture de {}", directory.display()), &error))?;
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
                    format!("nom de fichier non UTF-8 : {}", path.display()),
                )
            })?;
        let kind = entry
            .file_type()
            .map_err(|error| DepsError::io(format!("inspection de {}", path.display()), &error))?;
        if kind.is_symlink() {
            let target = std::fs::read_link(&path).map_err(|error| {
                DepsError::io(format!("lecture du lien {}", path.display()), &error)
            })?;
            links.push((relative, target.to_string_lossy().into_owned()));
        } else if kind.is_dir() {
            walk(root, &path, files, links)?;
        } else if kind.is_file() {
            let size = entry
                .metadata()
                .map_err(|error| {
                    DepsError::io(format!("inspection de {}", path.display()), &error)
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
