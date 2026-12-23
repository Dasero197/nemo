//! Déplacement d'un fichier sans jamais écraser la destination.

use crate::ReadablePath;
use std::{
    fs::{self, OpenOptions},
    io::{self, ErrorKind},
    path::Path,
};

/// Déplace le fichier régulier `from` vers `to`, sans jamais remplacer `to`.
///
/// Garantie : si `to` existe déjà (fichier, dossier ou lien, même brisé), l'appel
/// échoue avec [`ErrorKind::AlreadyExists`] et les deux chemins restent intacts.
/// Un autre processus qui crée `to` en même temps ne peut pas être écrasé : la
/// création de la destination est atomique et exclusive.
///
/// Mécanisme, par plateforme :
/// - Unix et Windows, système de fichiers qui accepte les liens physiques :
///   `link(from, to)` échoue si `to` existe (`EEXIST`, `ERROR_ALREADY_EXISTS`),
///   puis `from` est retiré. Le contenu n'est jamais copié, le déplacement est
///   instantané et l'octet publié est celui de `from`.
/// - Système de fichiers sans liens physiques (FAT, exFAT, certains partages
///   réseau) : `to` est créé en exclusivité (`create_new`), le contenu est copié
///   et synchronisé, puis `from` est retiré. Si la copie échoue, le `to`
///   partiel créé par cet appel est retiré.
///
/// Dans les deux cas, les droits Unix de `from` sont conservés sur `to` (un fichier
/// privé reste privé) ; hors Unix, `to` reçoit les droits par défaut du dossier.
///
/// Le déplacement ne fait pas de renommage : il fonctionne donc aussi d'un volume
/// à l'autre en mode copie, mais pendant un court instant `from` et `to` coexistent.
/// Si le retrait de `from` échoue, `to` est retiré à son tour et l'erreur remontée :
/// il ne reste alors que `from`.
///
/// En mode copie, `to` peut être vu partiellement écrit par un autre processus ;
/// après un arrêt brutal (Ctrl+C, coupure), il peut rester tronqué alors que `from`
/// est intact. L'appelant doit alors comparer `to` à `from` avant de traiter un
/// [`ErrorKind::AlreadyExists`] comme « déjà déplacé ».
///
/// `from` doit être un fichier régulier (ni dossier, ni lien symbolique). Les
/// dossiers parents doivent exister.
pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(from)?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            format!(
                "« {} » n'est pas un fichier régulier : seul un fichier peut être déplacé ainsi",
                from.readable()
            ),
        ));
    }
    match fs::hard_link(from, to) {
        Ok(()) => finish(from, to),
        Err(error) if matches!(error.kind(), ErrorKind::AlreadyExists | ErrorKind::NotFound) => {
            Err(error)
        }
        // Liens physiques non pris en charge (ou refusés) : copie exclusive.
        Err(_) => copy_exclusive(from, to).and_then(|()| finish(from, to)),
    }
}

/// Publie un dossier complet sous son nom définitif, sans jamais remplacer la destination.
///
/// Le dossier est construit à côté sous un nom provisoire puis renommé en une seule
/// opération : un lecteur voit le dossier entier ou rien, et un arrêt brutal ne
/// laisse que le dossier provisoire. `from` et `to` doivent être sur le même volume.
///
/// # Errors
/// [`ErrorKind::AlreadyExists`] si `to` existe (même lien brisé) ;
/// [`ErrorKind::InvalidInput`] si `from` n'est pas un dossier ordinaire.
pub fn rename_dir_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(from)?;
    if !metadata.is_dir() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            format!("« {} » n'est pas un dossier ordinaire", from.readable()),
        ));
    }
    match fs::symlink_metadata(to) {
        Ok(_) => {
            return Err(io::Error::new(ErrorKind::AlreadyExists, "la destination existe déjà"));
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs::rename(from, to)
}

/// Retire la source ; en cas d'échec, annule la destination créée par l'appel.
fn finish(from: &Path, to: &Path) -> io::Result<()> {
    if let Err(error) = fs::remove_file(from) {
        let _ignored = fs::remove_file(to);
        return Err(error);
    }
    Ok(())
}

pub(crate) fn copy_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    let mut source = fs::File::open(from)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    // Sous Unix, la destination naît avec les droits de la source (le umask ne
    // peut que les restreindre) : un fichier privé n'est jamais lisible par
    // d'autres, même brièvement.
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(source.metadata()?.permissions().mode() & 0o777);
    }
    let mut destination = options.open(to)?;
    let copied = restore_permissions(&source, &destination)
        .and_then(|()| io::copy(&mut source, &mut destination))
        .and_then(|_| destination.sync_all());
    if copied.is_err() {
        drop(destination);
        let _ignored = fs::remove_file(to);
    }
    copied
}

/// Rétablit exactement les droits de la source (le umask les a peut-être réduits).
#[cfg(unix)]
fn restore_permissions(source: &fs::File, destination: &fs::File) -> io::Result<()> {
    destination.set_permissions(source.metadata()?.permissions())
}

#[cfg(not(unix))]
fn restore_permissions(_source: &fs::File, _destination: &fs::File) -> io::Result<()> {
    Ok(())
}
