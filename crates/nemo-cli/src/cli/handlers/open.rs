use super::*;

pub(crate) fn validate_open_target(path: &Path) -> Result<PathBuf> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("lecture de la cible à ouvrir {}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!(
            "la cible doit être un fichier régulier et non un lien symbolique : {}",
            path.display()
        );
    }
    fs::canonicalize(path)
        .with_context(|| format!("résolution de la cible à ouvrir {}", path.display()))
}

pub(crate) fn open_in_system_app(path: &Path) -> Result<PathBuf> {
    let path = validate_open_target(path)?;
    #[cfg(target_os = "linux")]
    {
        let status = ProcessCommand::new("xdg-open")
            .arg(&path)
            .status()
            .context("impossible de lancer xdg-open")?;
        if !status.success() {
            bail!("l'application système a refusé l'ouverture de {}", path.display());
        }
    }
    #[cfg(target_os = "macos")]
    {
        let status =
            ProcessCommand::new("open").arg(&path).status().context("impossible de lancer open")?;
        if !status.success() {
            bail!("l'application système a refusé l'ouverture de {}", path.display());
        }
    }
    #[cfg(target_os = "windows")]
    {
        let status = ProcessCommand::new("explorer.exe")
            .arg(&path)
            .status()
            .context("impossible de lancer l'explorateur de fichiers")?;
        if !status.success() {
            bail!("l'application système a refusé l'ouverture de {}", path.display());
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    bail!("l'ouverture par application système n'est pas prise en charge sur cette plateforme");
    Ok(path)
}
