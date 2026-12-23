//! Enregistrement d'une version déjà en place, sans déplacer ses fichiers.

use super::*;
use nemo_fs::ReadablePath;

impl ResourceStore {
    /// Enregistre comme version courante un dossier déjà présent à sa place
    /// (`<ressource>/<version>`) et vérifié par l'appelant : le reçu est
    /// calculé sur place, puis le pointeur courant est écrit. Aucun fichier
    /// n'est déplacé ni supprimé, donc un échec ne perd rien. Refusé si une
    /// version est déjà publiée.
    pub fn record_in_place(
        &self,
        lock: &ResourceLock,
        version: &str,
        target: &str,
        source: ReceiptSource,
        entry_point: Option<&str>,
    ) -> Result<Installed> {
        validate_version(version)?;
        if let Some(current) = self.current(&lock.key)? {
            return Err(DepsError::new(
                ErrorKind::Conflict,
                format!("{} est déjà publiée (version {})", lock.key, current.version),
            ));
        }
        let directory = lock.directory.join(version);
        match std::fs::symlink_metadata(&directory) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => {
                return Err(DepsError::new(
                    ErrorKind::Conflict,
                    format!("{} n'est pas un dossier réel", directory.readable()),
                ));
            }
            Err(error) => {
                return Err(DepsError::io(
                    format!("inspection de {}", directory.readable()),
                    &error,
                ));
            }
        }
        check_entry_point(&directory, entry_point)?;
        // Un reçu laissé par une tentative interrompue ne se liste pas lui-même.
        let (mut files, links) = manifest(&directory)?;
        files.retain(|file| file.path != RECEIPT_FILE);
        let receipt = new_receipt(lock, version, target, source, entry_point, files, links);
        write_json_synced(&directory.join(RECEIPT_FILE), &receipt)?;
        write_json_synced(
            &lock.directory.join(CURRENT_FILE),
            &CurrentPointer { version: version.to_owned() },
        )?;
        let entry_point = receipt.entry_point.as_deref().map(|entry| directory.join(entry));
        Ok(Installed {
            key: lock.key.clone(),
            version: version.to_owned(),
            directory,
            entry_point,
            receipt,
        })
    }
}
