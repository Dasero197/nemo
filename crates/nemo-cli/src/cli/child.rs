//! Lancer Nemo lui-même au premier plan : la commande d'origine après l'accueil, les
//! téléchargements enchaînés. Un seul endroit décide de l'environnement de l'enfant.
use std::ffi::OsString;
use std::path::Path;
use std::process::Command as ProcessCommand;

use nemo_shutdown::process::ChildOutcome;

use super::onboarding::NO_ONBOARDING_ENV;

/// Variable qui coupe la vérification de mise à jour (lue par `update`).
pub(crate) const NO_UPDATE_CHECK_ENV: &str = "NEMO_NO_UPDATE_CHECK";

/// Lance `program` (Nemo) avec `arguments` tels quels, sans shell, au premier plan, sous
/// la protection de Ctrl+C de `nemo_shutdown`.
///
/// L'enfant garde le dossier courant, l'entrée et les sorties de Nemo (aucun
/// `--vault` relatif ne change de sens). Il reçoit `NEMO_NO_ONBOARDING=1`, pour ne pas
/// reproposer l'accueil, et `NEMO_NO_UPDATE_CHECK=1` : le parent a déjà vérifié la mise
/// à jour, l'enfant ne doit pas afficher la bannière une seconde fois.
///
/// # Errors
///
/// Lancement ou attente impossibles.
pub(crate) fn run_nemo_child(
    program: &Path,
    arguments: &[OsString],
    label: &str,
) -> std::io::Result<ChildOutcome> {
    let mut command = ProcessCommand::new(program);
    command.args(arguments).env(NO_ONBOARDING_ENV, "1").env(NO_UPDATE_CHECK_ENV, "1");
    nemo_shutdown::process::foreground_child(label, &mut command)
}

/// Les arguments de la commande en cours, tels que le système les a donnés (sans le
/// nom du programme) : c'est ce qui est relancé, jamais un texte réécrit.
pub(crate) fn current_nemo_args() -> Vec<OsString> {
    std::env::args_os().skip(1).collect()
}

/// [`run_nemo_child`] sur l'exécutable en cours.
pub(crate) fn run_current_nemo(
    arguments: &[OsString],
    label: &str,
) -> anyhow::Result<ChildOutcome> {
    use anyhow::Context as _;
    let program = std::env::current_exe().context("chemin de l'exécutable nemo introuvable")?;
    run_nemo_child(&program, arguments, label).with_context(|| format!("lancement de `{label}`"))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::PermissionsExt;

    /// Faux `nemo` : écrit ses arguments (un par ligne, octets bruts), ses deux variables
    /// et son dossier courant, puis sort avec 0.
    fn stub(dir: &Path, log: &Path) -> std::io::Result<std::path::PathBuf> {
        let path = dir.join("nemo");
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\n{{ for a in \"$@\"; do printf '%s\\n' \"$a\"; done; echo \"onboarding=$NEMO_NO_ONBOARDING update=$NEMO_NO_UPDATE_CHECK\"; pwd; }} > '{}'\nexit 0\n",
                log.display()
            ),
        )?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        Ok(path)
    }

    #[test]
    fn arguments_arrive_byte_for_byte_with_both_variables_and_the_same_folder()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let log = dir.path().join("log");
        let program = stub(dir.path(), &log)?;
        let arguments = vec![
            OsString::from("--vault"),
            OsString::from("relatif/vault"),
            OsString::from("a b"),
            OsString::from_vec(vec![b'x', 0xff, b'y']),
        ];
        let outcome = run_nemo_child(&program, &arguments, "nemo test")?;
        assert_eq!(outcome, ChildOutcome::Success);
        let written = std::fs::read(&log)?;
        let mut expected = b"--vault\nrelatif/vault\na b\nx\xffy\n".to_vec();
        expected.extend_from_slice(b"onboarding=1 update=1\n");
        expected.extend_from_slice(std::env::current_dir()?.as_os_str().as_encoded_bytes());
        expected.push(b'\n');
        assert_eq!(written, expected);
        Ok(())
    }

    #[test]
    fn the_exit_code_of_the_child_is_reported() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let log = dir.path().join("log");
        let program = dir.path().join("nemo");
        std::fs::write(&program, "#!/bin/sh\nexit 3\n")?;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))?;
        assert_eq!(run_nemo_child(&program, &[], "nemo test")?, ChildOutcome::Failed(3));
        assert!(!log.exists());
        Ok(())
    }
}
