//! Chemins et fichiers du magasin de modèles ASR : validation sans suivre les liens symboliques.

use nemo_fs::ReadablePath;
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

use nemo_core::{CoreResult, ResolvedModelArtifact};

use crate::{ModelArtifactDescriptor, model_download::model_error};

pub(crate) fn target_directory(
    descriptor: ModelArtifactDescriptor,
    cache_root: &Path,
) -> CoreResult<PathBuf> {
    match descriptor.resolve_path(cache_root) {
        ResolvedModelArtifact::Directory { path, .. } => Ok(path),
        ResolvedModelArtifact::File { path, .. } => path
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| model_error("chemin du fichier GGML sans répertoire parent")),
    }
}

pub(crate) fn resolved_path(descriptor: ModelArtifactDescriptor, cache_root: &Path) -> PathBuf {
    match descriptor.resolve_path(cache_root) {
        ResolvedModelArtifact::File { path, .. }
        | ResolvedModelArtifact::Directory { path, .. } => path,
    }
}

pub(crate) fn validate_cache_directory(root: &Path, target: &Path) -> CoreResult<()> {
    let relative = target
        .strip_prefix(root)
        .map_err(|_| model_error("le répertoire du modèle sort du dossier des modèles ASR"))?;
    let root_metadata = fs::symlink_metadata(root).map_err(|error| {
        model_error(format!("inspection du dossier des modèles ASR {} : {error}", root.readable()))
    })?;
    if !root_metadata.is_dir() || root_metadata.file_type().is_symlink() {
        return Err(model_error(format!("dossier des modèles ASR non sûr : {}", root.readable())));
    }
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err(model_error(
                "composant de chemin non autorisé dans le dossier des modèles ASR",
            ));
        };
        current.push(part);
        let metadata = fs::symlink_metadata(&current).map_err(|error| {
            model_error(format!("inspection du répertoire ASR {} : {error}", current.readable()))
        })?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(model_error(format!("répertoire ASR non sûr : {}", current.readable())));
        }
    }
    Ok(())
}

pub(crate) fn ensure_directory_tree(root: &Path, target: &Path) -> CoreResult<()> {
    let relative = target.strip_prefix(root).map_err(|_| {
        model_error("création de répertoire hors du dossier des modèles ASR refusée")
    })?;
    let root_metadata = fs::symlink_metadata(root).map_err(|error| {
        model_error(format!("inspection du dossier des modèles ASR {} : {error}", root.readable()))
    })?;
    if !root_metadata.is_dir() || root_metadata.file_type().is_symlink() {
        return Err(model_error(format!(
            "dossier des modèles ASR non répertoire ou symbolique : {}",
            root.readable()
        )));
    }
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err(model_error(
                "composant de chemin non autorisé dans le dossier des modèles ASR",
            ));
        };
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => {
                return Err(model_error(format!(
                    "répertoire non sûr dans le dossier des modèles ASR : {}",
                    current.readable()
                )));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&current).map_err(|create_error| {
                    model_error(format!("création de {} : {create_error}", current.readable()))
                })?;
                set_private_directory_permissions(&current)?;
            }
            Err(error) => {
                return Err(model_error(format!("inspection de {} : {error}", current.readable())));
            }
        }
    }
    Ok(())
}

pub(crate) fn set_private_directory_permissions(path: &Path) -> CoreResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|error| {
            model_error(format!("protection du répertoire {} : {error}", path.readable()))
        })?;
    }
    Ok(())
}

pub(crate) fn path_exists_no_follow(path: &Path) -> CoreResult<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(model_error(format!("inspection de {} : {error}", path.readable()))),
    }
}

pub(crate) fn remove_regular_file(path: &Path) -> CoreResult<()> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| model_error(format!("inspection de {} : {error}", path.readable())))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(model_error(format!(
            "refus de supprimer un fichier non régulier : {}",
            path.readable()
        )));
    }
    fs::remove_file(path)
        .map_err(|error| model_error(format!("suppression de {} : {error}", path.readable())))
}

pub(crate) fn validate_file_name(name: &str) -> CoreResult<()> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.chars().any(char::is_control)
    {
        return Err(model_error(format!("nom de fichier de modèle non autorisé : `{name}`")));
    }
    Ok(())
}
