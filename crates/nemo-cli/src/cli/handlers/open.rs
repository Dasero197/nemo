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
    if material.original_removed {
        bail!(
            "l'original de « {} » a été retiré volontairement ; réimporte un fichier de même SHA-256 avec `nemo ingest add <fichier> --source <type>`",
            material.original_name
        );
    }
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

/// Temps laissé à l'ouvreur système pour rendre la main. Passé ce délai (un ouvreur qui
/// ne rend la main qu'à la fermeture de la visionneuse), le fichier est réputé ouvert :
/// l'ouvreur est laissé en place, c'est l'application de l'utilisateur.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const OPENER_PATIENCE: std::time::Duration = std::time::Duration::from_secs(10);

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn run_system_opener(program: &str, path: &Path, label: &str) -> Result<()> {
    run_system_opener_within(program, path, label, OPENER_PATIENCE)
}

/// Lance l'ouvreur sans jamais dépendre de la durée de vie de la visionneuse : sa sortie
/// standard est ignorée et son diagnostic est lu par un fil borné, de sorte qu'une
/// visionneuse qui hérite des tubes ne suspend pas la commande.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn run_system_opener_within(
    program: &str,
    path: &Path,
    label: &str,
    patience: std::time::Duration,
) -> Result<()> {
    use nemo_shutdown::process::{CapturePolicy, join_within, spawn_capture};
    use std::process::Stdio;
    let mut command = ProcessCommand::new(program);
    nemo_shutdown::process::scrub_secrets(&mut command);
    command.arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    // Ctrl+C dans le terminal ne doit pas fermer la visionneuse de l'utilisateur.
    nemo_shutdown::process::isolate(&mut command);
    let mut child = command.spawn().with_context(|| format!("impossible de lancer {program}"))?;
    let stderr = child.stderr.take().map(|stream| spawn_capture(stream, CapturePolicy::Diagnostic));
    let started = std::time::Instant::now();
    let shutdown = nemo_shutdown::token();
    let status = loop {
        if let Some(status) = child.try_wait().with_context(|| format!("attente de {program}"))? {
            break status;
        }
        if started.elapsed() >= patience || shutdown.is_requested() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    if status.success() {
        return Ok(());
    }
    let detail = stderr
        .and_then(|reader| join_within(reader, std::time::Duration::from_millis(500)))
        .and_then(std::result::Result::ok)
        .and_then(std::result::Result::ok)
        .map(|capture| capture.render())
        .unwrap_or_default();
    let detail = detail.trim();
    if detail.is_empty() {
        bail!("{label} a refusé l'ouverture de {}", path.readable());
    }
    bail!("{label} a refusé l'ouverture de {} : {detail}", path.readable());
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::{Duration, Instant};

    fn fake(dir: &Path, body: &str) -> Result<std::path::PathBuf> {
        let path = dir.join("ouvreur");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n"))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        Ok(path)
    }

    /// Un ouvreur dont la visionneuse garde les tubes ouverts ne suspend pas la commande.
    #[test]
    fn a_viewer_holding_the_pipes_does_not_block_the_opener() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let program = fake(dir.path(), "sleep 20 &\nexit 0")?;
        let started = Instant::now();
        run_system_opener_within(
            program.to_str().context("chemin")?,
            Path::new("/x"),
            "l'application",
            Duration::from_secs(5),
        )?;
        assert!(started.elapsed() < Duration::from_secs(4), "la commande a suivi la visionneuse");
        Ok(())
    }

    /// Un ouvreur qui ne rend la main qu'à la fermeture de la visionneuse est réputé réussi.
    #[test]
    fn an_opener_that_waits_for_the_viewer_is_left_running() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let program = fake(dir.path(), "exec sleep 20")?;
        let started = Instant::now();
        run_system_opener_within(
            program.to_str().context("chemin")?,
            Path::new("/x"),
            "l'application",
            Duration::from_millis(300),
        )?;
        assert!(started.elapsed() < Duration::from_secs(4));
        Ok(())
    }

    #[test]
    fn a_refusal_keeps_the_diagnostic() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let program = fake(dir.path(), "echo 'pas de visionneuse' >&2\nexit 3")?;
        let error = run_system_opener_within(
            program.to_str().context("chemin")?,
            Path::new("/x"),
            "l'application",
            Duration::from_secs(5),
        )
        .err()
        .context("un refus doit échouer")?;
        assert!(error.to_string().contains("pas de visionneuse"), "{error}");
        Ok(())
    }
}
