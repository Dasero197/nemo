//! Publication d'un fichier terminé sous son nom final, sans jamais écraser.

use std::fs;
use std::io;
use std::path::Path;

/// Déplace `source` vers `destination`, qui ne doit pas exister.
///
/// Un lien physique publie atomiquement et échoue si la destination existe,
/// même si elle apparaît pendant l'opération. Les systèmes de fichiers sans
/// liens physiques (exFAT, FAT, certains partages réseau) se rabattent sur un
/// renommage précédé d'un contrôle d'absence : seule une course avec un autre
/// processus pourrait alors remplacer la destination. Après un succès,
/// `source` n'existe plus (sa suppression après le lien est best-effort).
///
/// # Errors
/// `AlreadyExists` si la destination existe, sinon l'erreur du système.
pub fn publish_file_new(source: &Path, destination: &Path) -> io::Result<()> {
    match fs::hard_link(source, destination) {
        Ok(()) => {
            let _remove_source_link = fs::remove_file(source);
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(error),
        Err(link_error) => {
            if fs::symlink_metadata(destination).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} existe déjà", destination.display()),
                ));
            }
            fs::rename(source, destination).map_err(|rename_error| {
                io::Error::new(
                    rename_error.kind(),
                    format!(
                        "lien physique ({link_error}) puis renommage impossibles : {rename_error}"
                    ),
                )
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::publish_file_new;

    #[test]
    fn publishes_once_and_never_overwrites() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("a.partial");
        let destination = directory.path().join("a.wav");
        std::fs::write(&source, b"one")?;
        publish_file_new(&source, &destination)?;
        assert!(!source.exists());
        assert_eq!(std::fs::read(&destination)?, b"one");
        std::fs::write(&source, b"two")?;
        let refused = publish_file_new(&source, &destination);
        assert!(refused.is_err_and(|error| error.kind() == std::io::ErrorKind::AlreadyExists));
        assert_eq!(std::fs::read(&destination)?, b"one");
        Ok(())
    }
}
