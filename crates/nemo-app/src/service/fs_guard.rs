//! Lectures et vérifications de fichiers bornées, sans suivre de lien symbolique.

use super::*;
use nemo_fs::ReadablePath;

/// Ce que Nemo faisait de l'original quand son contrôle a échoué : le message
/// nomme l'opération, jamais celle d'un autre garde-fou.
#[derive(Debug, Clone, Copy)]
pub(super) enum OriginalUse {
    Extraction,
    AudioNormalization,
    AudioInspection,
    AudioPlayback,
    Open,
    PageCount,
    DigestPreparation,
    Removal,
}

impl OriginalUse {
    fn consequence(self) -> &'static str {
        match self {
            Self::Extraction => "l'extraction est interrompue",
            Self::AudioNormalization => "la préparation de l'audio est interrompue",
            Self::AudioInspection => "l'inspection de l'audio est interrompue",
            Self::AudioPlayback => "la lecture de l'audio est interrompue",
            Self::Open => "l'ouverture du document est interrompue",
            Self::PageCount => "le comptage des pages est interrompu",
            Self::DigestPreparation => "la préparation du digest est interrompue",
            Self::Removal => "le retrait est refusé pour éviter une perte accidentelle",
        }
    }
}

impl NemoApp {
    /// Seul point d'accès à un original : l'état retiré est vérifié avant toute résolution
    /// ou lecture du chemin enregistré.
    pub(super) fn original_for(
        &self,
        material: &Material,
        operation: OriginalUse,
    ) -> Result<PathBuf, AppError> {
        if material.original_removed {
            return Err(AppError::Refused(format!(
                "l'original de « {} » a été retiré volontairement : {}. Réimporte un fichier de même SHA-256 avec `nemo ingest add <fichier> --source <type>` pour le rétablir",
                material.original_name,
                operation.consequence(),
            )));
        }
        let path = self.vault.resolve_relative(&material.stored_path)?;
        inspect_original(material, &path, operation)?;
        Ok(path)
    }

    /// Résout et vérifie un original ouvert depuis la CLI.
    pub fn resolve_material_original_path(&self, reference: &str) -> Result<PathBuf, AppError> {
        let material = self.resolve_material(reference)?;
        let path = self.original_for(&material, OriginalUse::Open)?;
        verify_material_fingerprint(&material, &path, OriginalUse::Open)?;
        Ok(path)
    }
}

/// Sortie proposée quand un fichier du vault n'est plus un fichier ordinaire.
const RESTORE_OR_REPLACE: &str = "remets le fichier en place, ou restaure une sauvegarde saine avec `nemo backup list` puis `nemo restore <sauvegarde> --to <dossier>` ; `nemo doctor` vérifie le vault";

/// Refus d'un original dont l'empreinte n'est plus celle de sa fiche. Une
/// modification voulue s'accepte avec `nemo doc refresh` ; sinon on restaure.
pub(super) fn changed_original_error(material: &Material, operation: OriginalUse) -> AppError {
    AppError::Refused(format!(
        "l'original de « {name} » a changé depuis son import : {consequence}. Si tu l'as modifié volontairement, `nemo doc refresh {material_ref}` enregistre son contenu actuel ; sinon restaure-le depuis une sauvegarde (`nemo backup list`, puis `nemo restore <sauvegarde> --to <dossier>`)",
        name = material.original_name,
        consequence = operation.consequence(),
        material_ref = material.id.short_ref(),
    ))
}

/// Refus d'un original que le vault ne contient plus (supprimé à la main, dossier de
/// cours renommé) : le message dit ce qui manque et les deux issues, restaurer ou retirer.
pub(super) fn missing_original_error(material: &Material, operation: OriginalUse) -> AppError {
    AppError::Refused(format!(
        "l'original de « {name} » est absent du vault : {consequence}. Restaure-le depuis une sauvegarde (`nemo backup list`, puis `nemo restore <sauvegarde> --to <dossier>`), ou retire le document avec `nemo doc remove {material_ref} --yes`",
        name = material.original_name,
        consequence = operation.consequence(),
        material_ref = material.id.short_ref(),
    ))
}

/// Inspecte l'original sans suivre de lien : absent, remplacé par autre chose qu'un
/// fichier ordinaire ou illisible, le refus nomme l'opération et la sortie.
pub(super) fn inspect_original(
    material: &Material,
    path: &Path,
    operation: OriginalUse,
) -> Result<fs::Metadata, AppError> {
    if material.original_removed {
        return Err(AppError::Refused(format!(
            "l'original de « {} » a été retiré volontairement : {}. Pour le rétablir, réimporte un fichier ayant le même SHA-256 avec `nemo ingest add <fichier> --source <type>`",
            material.original_name,
            operation.consequence(),
        )));
    }
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(missing_original_error(material, operation));
        }
        Err(error) => {
            return Err(CoreError::Persistence(format!(
                "inspection de {} : {error}",
                path.readable()
            ))
            .into());
        }
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(AppError::Refused(format!(
            "l'original de « {} » n'est plus un fichier ordinaire du vault : {} ; {RESTORE_OR_REPLACE}",
            material.original_name,
            operation.consequence()
        )));
    }
    Ok(metadata)
}

pub(super) fn verify_material_fingerprint(
    material: &Material,
    path: &Path,
    operation: OriginalUse,
) -> Result<(), AppError> {
    inspect_original(material, path, operation)?;
    let fingerprint = Vault::fingerprint_file(path)?;
    if fingerprint.sha256 != material.sha256 || fingerprint.size_bytes != material.size_bytes {
        return Err(changed_original_error(material, operation));
    }
    Ok(())
}

pub(super) fn read_regular_file_limited(
    path: &Path,
    maximum_bytes: u64,
) -> nemo_core::CoreResult<Vec<u8>> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        CoreError::Persistence(format!("inspection de {} : {error}", path.readable()))
    })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(CoreError::Persistence(format!(
            "un fichier ordinaire est attendu : {} ; {RESTORE_OR_REPLACE}",
            path.readable()
        )));
    }
    if metadata.len() > maximum_bytes {
        return Err(CoreError::Persistence(format!(
            "{} dépasse la limite de {} octets",
            path.readable(),
            maximum_bytes
        )));
    }
    let file = fs::File::open(path).map_err(|error| {
        CoreError::Persistence(format!("ouverture de {} : {error}", path.readable()))
    })?;
    let opened_metadata = file.metadata().map_err(|error| {
        CoreError::Persistence(format!(
            "inspection du fichier ouvert {} : {error}",
            path.readable()
        ))
    })?;
    if !opened_metadata.is_file() {
        return Err(CoreError::Persistence(format!(
            "un fichier ordinaire est attendu : {} ; {RESTORE_OR_REPLACE}",
            path.readable()
        )));
    }
    if opened_metadata.len() > maximum_bytes {
        return Err(CoreError::Persistence(format!(
            "{} dépasse la limite de {} octets",
            path.readable(),
            maximum_bytes
        )));
    }
    let capacity = usize::try_from(opened_metadata.len()).map_err(|_| {
        CoreError::Persistence(format!(
            "la taille de {} n'est pas représentable sur cette plateforme",
            path.readable()
        ))
    })?;
    let metadata_handle = file.try_clone().map_err(|error| {
        CoreError::Persistence(format!(
            "duplication du descripteur de {} : {error}",
            path.readable()
        ))
    })?;
    let mut bytes = Vec::with_capacity(capacity);
    file.take(maximum_bytes.saturating_add(1)).read_to_end(&mut bytes).map_err(|error| {
        CoreError::Persistence(format!("lecture de {} : {error}", path.readable()))
    })?;
    let actual_size = u64::try_from(bytes.len()).map_err(|error| {
        CoreError::Persistence(format!(
            "taille lue de {} non représentable : {error}",
            path.readable()
        ))
    })?;
    let metadata_after_read = metadata_handle.metadata().map_err(|error| {
        CoreError::Persistence(format!(
            "réinspection de {} après lecture : {error}",
            path.readable()
        ))
    })?;
    let path_metadata_after_read = fs::symlink_metadata(path).map_err(|error| {
        CoreError::Persistence(format!(
            "réinspection du chemin {} après lecture : {error}",
            path.readable()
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
            path.readable(),
            maximum_bytes
        )));
    }
    Ok(bytes)
}
