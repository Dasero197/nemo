//! Publication d'un fichier terminé sous son nom final, sans jamais écraser.

use nemo_fs::ReadablePath;
use std::fs;
use std::io;
use std::path::Path;

/// Déplace `source` vers `destination`, qui ne doit pas exister.
///
/// Un lien physique publie atomiquement et échoue si la destination existe,
/// même si elle apparaît pendant l'opération. Les systèmes de fichiers sans
/// liens physiques (exFAT, FAT, certains partages réseau) se rabattent sur un
/// renommage précédé d'un contrôle d'absence : seule une course avec un autre
/// processus pourrait alors remplacer la destination. Si la source et la
/// destination sont sur deux volumes, le fichier est copié à côté de la
/// destination puis publiée sans écraser. Après un succès,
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
                    format!("{} existe déjà", destination.readable()),
                ));
            }
            finish_after_rename(fs::rename(source, destination), source, destination, &link_error)
        }
    }
}

/// Suite du repli quand le lien physique a échoué : `rename_result` est le
/// résultat du renommage direct. Séparé pour tester le cas deux volumes.
fn finish_after_rename(
    rename_result: io::Result<()>,
    source: &Path,
    destination: &Path,
    link_error: &io::Error,
) -> io::Result<()> {
    match rename_result {
        Ok(()) => Ok(()),
        Err(rename_error) if rename_error.kind() == io::ErrorKind::CrossesDevices => {
            copy_then_publish(source, destination).map_err(|copy_error| {
                io::Error::new(
                    copy_error.kind(),
                    format!(
                        "lien physique ({link_error}) et renommage ({rename_error}) \
                         impossibles entre deux volumes, copie échouée : {copy_error}"
                    ),
                )
            })
        }
        Err(rename_error) => Err(io::Error::new(
            rename_error.kind(),
            format!("lien physique ({link_error}) puis renommage impossibles : {rename_error}"),
        )),
    }
}

/// Repli entre deux volumes : copie dans le dossier de destination sous un nom
/// de travail unique (`.nemo-*.partial`, écarté des sauvegardes), synchronise,
/// puis publie sans écraser : lien physique, sinon contrôle d'absence juste
/// avant le renommage. La destination n'apparaît jamais à moitié écrite.
fn copy_then_publish(source: &Path, destination: &Path) -> io::Result<()> {
    let name = destination.file_name().and_then(|name| name.to_str()).unwrap_or("sortie");
    let partial =
        destination.with_file_name(format!(".nemo-{name}.{}.partial", std::process::id()));
    let published = (|| {
        let mut input = fs::File::open(source)?;
        let mut output = nemo_fs::private_create_new().open(&partial)?;
        io::copy(&mut input, &mut output)?;
        output.sync_all()?;
        drop(output);
        match fs::hard_link(&partial, destination) {
            Ok(()) => {
                let _remove_partial = fs::remove_file(&partial);
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(error),
            Err(_no_hard_links) => {
                if fs::symlink_metadata(destination).is_ok() {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!("{} existe déjà", destination.readable()),
                    ));
                }
                fs::rename(&partial, destination)
            }
        }
    })();
    let _remove_partial = fs::remove_file(&partial);
    published?;
    let _remove_source = fs::remove_file(source);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{copy_then_publish, finish_after_rename, publish_file_new};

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

    #[test]
    fn cross_volume_fallback_copies_beside_the_destination()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("a.partial");
        let destination = directory.path().join("a.wav");
        std::fs::write(&source, b"one")?;
        let crossing = std::io::Error::from(std::io::ErrorKind::CrossesDevices);
        let link_error = std::io::Error::other("lien");
        finish_after_rename(Err(crossing), &source, &destination, &link_error)?;
        assert!(!source.exists());
        assert_eq!(std::fs::read(&destination)?, b"one");
        let leftovers = std::fs::read_dir(directory.path())?.count();
        assert_eq!(leftovers, 1);
        Ok(())
    }

    #[test]
    fn cross_volume_fallback_never_overwrites() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("a.partial");
        let destination = directory.path().join("a.wav");
        std::fs::write(&source, b"new")?;
        std::fs::write(&destination, b"old")?;
        let refused = copy_then_publish(&source, &destination);
        assert!(refused.is_err_and(|error| error.kind() == std::io::ErrorKind::AlreadyExists));
        assert_eq!(std::fs::read(&destination)?, b"old");
        assert!(source.exists());
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 2);
        Ok(())
    }
}
