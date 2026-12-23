//! Écriture atomique des artefacts Digest (index racine réécrits, artefacts immuables).

use super::*;
use nemo_fs::ReadablePath;

impl NemoApp {
    /// Remplace atomiquement un artefact digest mutable tout en conservant
    /// les permissions privées (0600) utilisées par les artefacts immuables.
    /// Cette variante est réservée aux index racine qui reflètent la dernière
    /// réponse reçue et peuvent donc être réécrits au cours d'une reprise.
    pub(super) fn write_digest_artifact_atomic(
        &self,
        relative: &Path,
        contents: &[u8],
    ) -> Result<(), AppError> {
        let _guard = nemo_shutdown::protect("écriture d'un artefact de digest");
        let destination = self.vault.resolve_relative(relative)?;
        self.vault.ensure_available_space(contents.len() as u64)?;
        let parent = destination.parent().ok_or_else(|| {
            CoreError::Persistence(format!(
                "répertoire parent absent pour l'artefact digest {}",
                relative.readable()
            ))
        })?;
        nemo_fs::create_dir_all_private(parent).map_err(|error| {
            CoreError::Persistence(format!(
                "création du répertoire de l'artefact digest {} : {error}",
                parent.readable()
            ))
        })?;
        nemo_fs::write_atomic(&destination, contents, nemo_fs::Mode::Private).map_err(|error| {
            CoreError::Persistence(format!(
                "remplacement atomique de l'artefact digest {} : {error}",
                relative.readable()
            ))
        })?;
        Ok(())
    }

    pub(super) fn write_new_digest_artifact(
        &self,
        relative: &Path,
        contents: &[u8],
    ) -> Result<(), AppError> {
        let _guard = nemo_shutdown::protect("écriture d'un artefact de digest");
        // Fichier temporaire synchronisé puis publié sans écrasement : un arrêt
        // brutal ne laisse jamais d'artefact « immuable » tronqué.
        self.vault.write_new(relative, contents).map_err(|error| {
            CoreError::Persistence(format!(
                "création d'un artefact digest immuable {} : {error}",
                relative.readable()
            ))
        })?;
        Ok(())
    }
}
