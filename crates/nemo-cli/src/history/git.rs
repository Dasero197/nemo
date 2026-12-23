//! Appels à Git : vérification du dépôt du vault, capture de sortie et lancement interactif.
use nemo_fs::ReadablePath;
use std::ffi::{OsStr, OsString};

use super::*;

/// Commande sans les clés d'API héritées : Git n'en a pas besoin.
pub(super) fn scrubbed(mut command: Command) -> Command {
    nemo_shutdown::process::scrub_secrets(&mut command);
    command
}

pub(super) fn ensure_repository(vault_root: &Path) -> Result<()> {
    let output = scrubbed(Command::new("git"))
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(vault_root)
        .output()
        .context("impossible de lancer Git pour détecter le dépôt")?;
    if !output.status.success() {
        bail!(
            "le vault n'est pas la racine d'un dépôt Git ; initialise-le avec `nemo history -- init`"
        );
    }
    let top = fs::canonicalize(output_text(&output.stdout).trim())
        .context("résolution de la racine du dépôt Git")?;
    let vault = fs::canonicalize(vault_root).context("résolution de la racine du vault")?;
    if top != vault {
        bail!(
            "le vault doit être la racine de son propre dépôt Git (racine détectée : {}) ; initialise-le avec `nemo history -- init`",
            top.readable()
        );
    }
    Ok(())
}

pub(super) fn git<I, S>(vault_root: &Path, args: I, action: &str) -> Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    // Chemins candidats passés tels quels : `*`, `?` ou `[` ne sont jamais des motifs.
    let output = scrubbed(Command::new("git"))
        .args(args)
        .env("GIT_LITERAL_PATHSPECS", "1")
        .current_dir(vault_root)
        .output()
        .with_context(|| format!("impossible de lancer Git pour {action}"))?;
    if !output.status.success() {
        render_captured_stderr(&output)?;
        bail!("Git a échoué pendant {action} (code {})", output.status.code().unwrap_or(1));
    }
    Ok(output)
}

/// Lance Git sans relayer son message d'erreur : pour les cas où l'échec est une
/// réponse (`None`) que l'appelant explique lui-même, en nommant la commande qui
/// débloque, au lieu du `fatal :` brut de Git.
pub(super) fn git_probe<I, S>(vault_root: &Path, args: I) -> Result<Option<Output>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let output = scrubbed(Command::new("git"))
        .args(args)
        .env("GIT_LITERAL_PATHSPECS", "1")
        .current_dir(vault_root)
        .output()
        .context("impossible de lancer Git")?;
    Ok(output.status.success().then_some(output))
}

/// Vrai si le dépôt a déjà un commit (`HEAD` existe).
pub(super) fn has_commit(vault_root: &Path) -> Result<bool> {
    Ok(git_probe(vault_root, ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])?.is_some())
}

/// Erreur d'un dépôt sans checkpoint, avec la commande qui en crée un.
pub(super) fn no_checkpoint_error(action: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "{action} : le dépôt n'a encore aucun checkpoint ; `nemo history checkpoint` en crée un"
    )
}

pub(super) fn git_bytes<I, S>(vault_root: &Path, args: I, action: &str) -> Result<Vec<u8>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    Ok(git(vault_root, args, action)?.stdout)
}

pub(super) fn output_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

pub(crate) fn run_git_history(vault_root: &Path, git_args: &[OsString]) -> Result<ExitCode> {
    run_git_history_with_binary(vault_root, git_args, OsStr::new("git"))
}

pub(crate) fn run_git_history_with_binary(
    vault_root: &Path,
    git_args: &[OsString],
    binary: &OsStr,
) -> Result<ExitCode> {
    // Git hérite des trois flux : éditeur, pager, invites (`add -p`) et couleurs restent
    // ceux du terminal, et rien n'est retenu en mémoire.
    let mut command = std::process::Command::new(binary);
    // Git ne remonte jamais au-dessus du vault : sans dépôt propre, il refuse au lieu
    // d'agir sur un dépôt englobant (`init` reste possible).
    if let Some(parent) = fs::canonicalize(vault_root).ok().as_deref().and_then(Path::parent) {
        command.env("GIT_CEILING_DIRECTORIES", parent);
    }
    command
        .args(git_args)
        .current_dir(vault_root)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    nemo_shutdown::process::scrub_secrets(&mut command);
    // Au premier plan : Git, son éditeur et son pager gardent le terminal et son
    // Ctrl+C ; Nemo attend leur fin et rend leur code.
    let outcome = nemo_shutdown::process::foreground_child("Git", &mut command)
        .with_context(|| format!("impossible de lancer Git depuis {}", vault_root.readable()))?;
    let code = match outcome {
        nemo_shutdown::process::ChildOutcome::Success => 0,
        nemo_shutdown::process::ChildOutcome::Failed(code) => code,
        nemo_shutdown::process::ChildOutcome::Interrupted => nemo_shutdown::Interrupted::EXIT_CODE,
    };
    Ok(ExitCode::from(u8::try_from(code).unwrap_or(1)))
}
