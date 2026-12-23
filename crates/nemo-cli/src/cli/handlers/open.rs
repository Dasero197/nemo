use super::*;
use nemo_fs::ReadablePath;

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
        .with_context(|| format!("ouverture du vault {}", vault_path.readable()))?;
    let material = app
        .show_material_use_case(&ShowMaterialInput { material_reference: target.to_owned() })
        .map(|result| result.data)
        .with_context(|| {
            format!("aucune ressource Nemo ne correspond à la référence `{target}`")
        })?;
    let path = material_original_path(&app, &material)?;
    Ok((path, Some(material.id.to_string())))
}

/// Chemin de l'original d'une ressource, ou un refus qui nomme les issues quand le
/// fichier a disparu du vault (supprimé à la main, dossier de cours renommé).
pub(crate) fn material_original_path(
    app: &NemoApp,
    material: &nemo_domain::Material,
) -> Result<PathBuf> {
    let path = app.vault().resolve_relative(&material.stored_path)?;
    if matches!(
        fs::symlink_metadata(&path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    ) {
        bail!(
            "l'original de « {name} » est absent du vault : restaure-le depuis une sauvegarde (`nemo backup list`, puis `nemo restore <sauvegarde> --to <dossier>`), ou retire le document avec `{remove}`",
            name = material.original_name,
            remove = crate::cli::hints::doc_remove(&material.id.short_ref())
        );
    }
    Ok(path)
}

pub(crate) fn validate_open_target(path: &Path) -> Result<PathBuf> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("lecture de la cible à ouvrir {}", path.readable()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!(
            "la cible doit être un fichier régulier et non un lien symbolique : {}",
            path.readable()
        );
    }
    fs::canonicalize(path)
        .with_context(|| format!("résolution de la cible à ouvrir {}", path.readable()))
}

pub(crate) fn open_in_system_app(path: &Path) -> Result<PathBuf> {
    let path = validate_open_target(path)?;
    #[cfg(target_os = "linux")]
    run_system_opener("xdg-open", &path, "l'application système")?;
    #[cfg(target_os = "macos")]
    run_system_opener("open", &path, "l'application système")?;
    #[cfg(target_os = "windows")]
    {
        // explorer.exe ne comprend pas le préfixe `\\?\` de `canonicalize` et renvoie 1 même
        // quand l'ouverture réussit : seul l'échec du lancement est une erreur. Aucun
        // interpréteur (`cmd /C start`) n'est utilisé, le nom du fichier n'est jamais analysé.
        let display_path = nemo_fs::without_verbatim_prefix(&path);
        let mut command = ProcessCommand::new("explorer.exe");
        nemo_shutdown::process::scrub_secrets(&mut command);
        command
            .arg(&display_path)
            .status()
            .context("impossible de lancer l'explorateur de fichiers")?;
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    bail!("l'ouverture par application système n'est pas prise en charge sur cette plateforme");
    Ok(path)
}

/// Ouverture facultative d'un fichier que la commande vient de produire : un échec est
/// signalé comme avertissement, sans annuler la commande ni masquer le chemin du fichier.
pub(crate) fn try_open_created_file(path: &Path, json: bool) -> bool {
    match open_in_system_app(path) {
        Ok(_) => true,
        Err(error) => {
            let message = format!(
                "ouverture impossible ({}) ; le fichier est disponible : {}",
                error_text(&error),
                path.readable()
            );
            if let Err(emit_error) = crate::cli::output::emit_notice_to_stderr(
                json,
                crate::cli::output::PresentationEventClass::Warning,
                &message,
                "Ouverture",
                presentation::BadgeTone::Warning,
            ) {
                tracing::warn!(%emit_error, "avertissement d'ouverture non affiché");
            }
            false
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn run_system_opener(program: &str, path: &Path, label: &str) -> Result<()> {
    let mut command = ProcessCommand::new(program);
    nemo_shutdown::process::scrub_secrets(&mut command);
    let output =
        command.arg(path).output().with_context(|| format!("impossible de lancer {program}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        let detail = detail.trim();
        if detail.is_empty() {
            bail!("{label} a refusé l'ouverture de {}", path.readable());
        }
        bail!("{label} a refusé l'ouverture de {} : {detail}", path.readable());
    }
    Ok(())
}
