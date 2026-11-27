use super::*;

pub(crate) fn resolve_open_target(
    target: &str,
    vault_path: Option<&Path>,
) -> Result<(PathBuf, Option<String>)> {
    let path = Path::new(target);
    if path.exists() || path.is_absolute() || target.contains(std::path::MAIN_SEPARATOR) {
        return Ok((path.to_path_buf(), None));
    }

    let vault_path = vault_path.context(
        "un vault Nemo est requis pour ouvrir une ressource par identifiant ; passe --vault ou utilise un chemin",
    )?;
    let app = NemoApp::open(vault_path)
        .with_context(|| format!("ouverture du vault {}", vault_path.display()))?;
    let material = app
        .show_material_use_case(&ShowMaterialInput { material_reference: target.to_owned() })
        .map(|result| result.data)
        .with_context(|| {
            format!("aucune ressource Nemo ne correspond à la référence `{target}`")
        })?;
    let path = app.vault().resolve_relative(&material.stored_path)?;
    Ok((path, Some(material.id.to_string())))
}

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
    run_system_opener("xdg-open", &path, "l'application système")?;
    #[cfg(target_os = "macos")]
    run_system_opener("open", &path, "l'application système")?;
    #[cfg(target_os = "windows")]
    run_system_opener("explorer.exe", &path, "l'explorateur de fichiers")?;
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    bail!("l'ouverture par application système n'est pas prise en charge sur cette plateforme");
    Ok(path)
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn run_system_opener(program: &str, path: &Path, label: &str) -> Result<()> {
    let output = ProcessCommand::new(program)
        .arg(path)
        .output()
        .with_context(|| format!("impossible de lancer {program}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        let detail = detail.trim();
        if detail.is_empty() {
            bail!("{label} a refusé l'ouverture de {}", path.display());
        }
        bail!("{label} a refusé l'ouverture de {} : {detail}", path.display());
    }
    Ok(())
}
