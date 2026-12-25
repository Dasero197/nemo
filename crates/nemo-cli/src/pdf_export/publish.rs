//! Chemins de sortie, écriture de fichiers et publication atomique sans écrasement.

use nemo_fs::ReadablePath;
#[cfg(unix)]
use std::fs::File;
use std::{
    ffi::OsStr,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};

pub(super) fn pdf_manifest_path(output: &Path) -> Result<PathBuf> {
    let (output, _) = resolve_pdf_output(output)?;
    let mut manifest_name =
        output.file_name().context("le chemin PDF doit désigner un fichier")?.to_os_string();
    manifest_name.push(".manifest.json");
    Ok(output.with_file_name(manifest_name))
}

pub(super) fn ensure_output_absent(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => bail!(
            "le fichier existe déjà et ne sera pas écrasé : {} ; choisis un autre nom avec `--output`, ou supprime ce fichier (et son manifeste `.manifest.json`) pour le remplacer",
            path.readable()
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => {
            Err(error).with_context(|| format!("vérification du fichier {}", path.readable()))
        }
    }
}

/// L'extension du chemin est `extension`, sans tenir compte de la casse : sous
/// Windows et macOS, `Cours.PDF` désigne le même fichier que `Cours.pdf`.
pub(crate) fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|actual| actual.eq_ignore_ascii_case(extension))
}

pub(super) fn resolve_pdf_output(path: &Path) -> Result<(PathBuf, PathBuf)> {
    if !has_extension(path, "pdf") {
        bail!("le fichier de sortie PDF doit porter l'extension .pdf");
    }
    let file_name = path.file_name().context("le chemin de sortie PDF doit désigner un fichier")?;
    let parent =
        path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let parent = parent
        .canonicalize()
        .with_context(|| format!("répertoire de sortie introuvable : {}", parent.readable()))?;
    if !parent.is_dir() {
        bail!("le répertoire de sortie PDF n'est pas un dossier : {}", parent.readable());
    }
    Ok((parent.join(file_name), parent))
}

/// Publie le fichier provisoire `temporary` sous `output` sans jamais remplacer un fichier existant
/// (lien physique, ou copie exclusive sans liens), puis synchronise le dossier.
pub(super) fn publish_without_overwrite(temporary: &Path, output: &Path) -> Result<()> {
    // Le dossier de travail peut être sur un autre volume que la sortie : `publish_file_new`
    // copie alors à côté de la destination sous un nom de partiel reconnaissable, sans jamais
    // montrer un PDF à moitié écrit ni écraser un fichier existant.
    nemo_core::publish_file_new(temporary, output)
        .with_context(|| format!("publication atomique du PDF {}", output.readable()))?;
    #[cfg(unix)]
    File::open(output.parent().unwrap_or(Path::new(".")))
        .and_then(|directory| directory.sync_all())
        .with_context(|| format!("synchronisation du répertoire {}", output.readable()))?;
    Ok(())
}

pub(super) fn write_stage_file(path: PathBuf, contents: &[u8]) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&path)
        .with_context(|| format!("création du fichier de staging {}", path.readable()))?;
    file.write_all(contents)
        .and_then(|()| file.sync_all())
        .with_context(|| format!("écriture du fichier de staging {}", path.readable()))?;
    Ok(())
}

pub(super) fn write_new_file(path: &Path, contents: &[u8]) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file =
        options.open(path).with_context(|| format!("création du fichier {}", path.readable()))?;
    file.write_all(contents)
        .and_then(|()| file.sync_all())
        .with_context(|| format!("écriture du fichier {}", path.readable()))?;
    Ok(())
}
