//! Politique de versionnement : chemins et fichiers texte autorisés dans l'historique.
use super::*;
use nemo_fs::ReadablePath;

pub(super) const MAX_VERSIONED_FILE_BYTES: u64 = 4 * 1024 * 1024;

pub(super) fn is_versionable_path(path: &str) -> bool {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.chars().any(char::is_control)
    {
        return false;
    }
    if matches!(path, ".gitignore" | ".gitattributes") {
        return true;
    }
    let parts = path.split('/').collect::<Vec<_>>();
    if parts
        .iter()
        .any(|part| part.is_empty() || *part == "." || *part == ".." || part.starts_with('.'))
    {
        return false;
    }
    match parts.as_slice() {
        ["nemo-vault.toml" | ".gitignore" | ".gitattributes"] => true,
        ["prompts", rest @ ..] | ["schemas", rest @ ..] | ["glossary", rest @ ..] => {
            !rest.is_empty() && is_text_extension(rest.last().copied().unwrap_or_default())
        }
        ["academic-years", _year, "courses", _course, "sessions", _session, "notes", filename] => {
            Path::new(filename).extension().is_some_and(|extension| extension == "md")
        }
        ["academic-years", _year, "courses", _course, "materials", _material, "metadata.json"] => {
            true
        }
        ["backups-manifests", rest @ ..] => {
            !rest.is_empty() && is_text_extension(rest.last().copied().unwrap_or_default())
        }
        _ => false,
    }
}

pub(super) fn is_text_extension(filename: &str) -> bool {
    Path::new(filename).extension().is_some_and(|extension| {
        matches!(extension.to_str(), Some("md" | "json" | "toml" | "yaml" | "yml" | "txt"))
    })
}

pub(super) fn is_text_file_candidate(vault_root: &Path, relative: &str) -> Result<bool> {
    let components = relative.split('/').collect::<Vec<_>>();
    let mut path = vault_root.to_path_buf();
    for (index, component) in components.iter().enumerate() {
        path.push(component);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() => return Ok(false),
            Ok(metadata) if index + 1 < components.len() && !metadata.is_dir() => {
                return Ok(false);
            }
            Ok(metadata) if index + 1 == components.len() && !metadata.is_file() => {
                return Ok(false);
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => {
                return Err(error).with_context(|| format!("inspection de {}", path.readable()));
            }
        }
    }
    let metadata = fs::symlink_metadata(&path)?;
    if !metadata.is_file() || metadata.len() > MAX_VERSIONED_FILE_BYTES {
        return Ok(false);
    }
    let bytes = fs::read(&path).with_context(|| format!("lecture de {}", path.readable()))?;
    Ok(bytes.len() as u64 <= MAX_VERSIONED_FILE_BYTES
        && !bytes.contains(&0)
        && std::str::from_utf8(&bytes).is_ok())
}
