//! Lectures et vérifications de fichiers bornées, sans suivre de lien symbolique.

use super::*;

pub(super) fn verify_material_fingerprint(
    material: &Material,
    path: &Path,
) -> Result<(), AppError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        CoreError::Persistence(format!("inspection de {} : {error}", path.display()))
    })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(CoreError::Conflict(format!(
            "la ressource `{}` n'est plus un fichier régulier",
            material.original_name
        ))
        .into());
    }
    let fingerprint = Vault::fingerprint_file(path)?;
    if fingerprint.sha256 != material.sha256 || fingerprint.size_bytes != material.size_bytes {
        return Err(CoreError::Conflict(format!(
            "la ressource `{}` a changé depuis son import ; le paquet digest est interrompu",
            material.original_name
        ))
        .into());
    }
    Ok(())
}

pub(super) fn read_regular_file_limited(
    path: &Path,
    maximum_bytes: u64,
) -> nemo_core::CoreResult<Vec<u8>> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        CoreError::Persistence(format!("inspection de {} : {error}", path.display()))
    })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(CoreError::Persistence(format!(
            "un fichier régulier est attendu : {}",
            path.display()
        )));
    }
    if metadata.len() > maximum_bytes {
        return Err(CoreError::Persistence(format!(
            "{} dépasse la limite de {} octets",
            path.display(),
            maximum_bytes
        )));
    }
    let file = fs::File::open(path).map_err(|error| {
        CoreError::Persistence(format!("ouverture de {} : {error}", path.display()))
    })?;
    let opened_metadata = file.metadata().map_err(|error| {
        CoreError::Persistence(format!("inspection du fichier ouvert {} : {error}", path.display()))
    })?;
    if !opened_metadata.is_file() {
        return Err(CoreError::Persistence(format!(
            "un fichier régulier est attendu : {}",
            path.display()
        )));
    }
    if opened_metadata.len() > maximum_bytes {
        return Err(CoreError::Persistence(format!(
            "{} dépasse la limite de {} octets",
            path.display(),
            maximum_bytes
        )));
    }
    let capacity = usize::try_from(opened_metadata.len()).map_err(|_| {
        CoreError::Persistence(format!(
            "la taille de {} n'est pas représentable sur cette plateforme",
            path.display()
        ))
    })?;
    let metadata_handle = file.try_clone().map_err(|error| {
        CoreError::Persistence(format!(
            "duplication du descripteur de {} : {error}",
            path.display()
        ))
    })?;
    let mut bytes = Vec::with_capacity(capacity);
    file.take(maximum_bytes.saturating_add(1)).read_to_end(&mut bytes).map_err(|error| {
        CoreError::Persistence(format!("lecture de {} : {error}", path.display()))
    })?;
    let actual_size = u64::try_from(bytes.len()).map_err(|error| {
        CoreError::Persistence(format!(
            "taille lue de {} non représentable : {error}",
            path.display()
        ))
    })?;
    let metadata_after_read = metadata_handle.metadata().map_err(|error| {
        CoreError::Persistence(format!(
            "réinspection de {} après lecture : {error}",
            path.display()
        ))
    })?;
    let path_metadata_after_read = fs::symlink_metadata(path).map_err(|error| {
        CoreError::Persistence(format!(
            "réinspection du chemin {} après lecture : {error}",
            path.display()
        ))
    })?;
    if actual_size > maximum_bytes
        || metadata_after_read.len() != actual_size
        || !path_metadata_after_read.is_file()
        || path_metadata_after_read.file_type().is_symlink()
        || path_metadata_after_read.len() != actual_size
    {
        return Err(CoreError::Persistence(format!(
            "{} a changé ou dépassé la limite de {} octets pendant sa lecture",
            path.display(),
            maximum_bytes
        )));
    }
    Ok(bytes)
}
