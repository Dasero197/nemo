//! Commande finale : les téléchargements choisis, enchaînés, puis `nemo doctor`.
//!
//! Chaque téléchargement est une commande `nemo deps …` ordinaire. La commande
//! finale est écrite pour le shell de l'utilisateur ; « Lancer maintenant » lance
//! ces mêmes commandes, l'une après l'autre.
use super::*;

use nemo_app::external_resources::{DependencySelection, ResourceContext, dependency_plan};
use nemo_onboarding::{Shell, render_final_command};

/// Téléchargements à lancer : les outils requis que Nemo sait installer, puis les
/// choix des sections.
pub(crate) fn final_downloads(chosen: &[Vec<String>]) -> Result<Vec<Vec<String>>> {
    let mut downloads = Vec::new();
    if required_tools()?.installable {
        downloads
            .push(["deps", "tools", "install", "--needed", "--yes"].map(str::to_owned).to_vec());
    }
    for command in chosen {
        if !downloads.contains(command) {
            downloads.push(command.clone());
        }
    }
    Ok(downloads)
}

/// Outils requis par les fonctions configurées (FFmpeg, Poppler, moteur ASR…) qui
/// manquent.
struct RequiredTools {
    /// `nemo deps tools install --needed` en installe au moins un.
    installable: bool,
    /// Ceux qu'il faut installer à la main : la commande finale ne peut pas les
    /// installer, et ne doit pas s'arrêter sur eux.
    manual: Vec<&'static str>,
}

fn required_tools() -> Result<RequiredTools> {
    let context = ResourceContext::detect().context("détection de la plateforme")?;
    let engine = asr_preferences()?.default_engine;
    let plan = dependency_plan(&context.inspector(), engine, DependencySelection::Needed)
        .context("résolution des dépendances")?;
    Ok(RequiredTools {
        installable: plan.steps().next().is_some(),
        manual: plan.manual().map(|node| node.name).collect(),
    })
}

/// Ce qu'installe une commande de téléchargement.
fn describe(arguments: &[String]) -> String {
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["deps", "tools", "install", "--needed", ..] => {
            "outils requis qui manquent (FFmpeg, Poppler, moteur de transcription…)".to_owned()
        }
        ["deps", "tools", "install", tools @ ..] => {
            let names: Vec<&str> =
                tools.iter().copied().filter(|tool| !tool.starts_with("--")).collect();
            format!("outils : {}", names.join(", "))
        }
        ["deps", "asr-models", "download", model, "--engine", engine, ..] => {
            format!("modèle de transcription {model} pour {engine}")
        }
        ["deps", "voice-enhancement", "install", method, ..] => {
            format!("ressources du débruiteur {method}")
        }
        _ => "—".to_owned(),
    }
}

/// Affiche la commande finale et propose de la lancer ; retourne `true` si elle a été lancée.
pub(crate) fn offer_downloads(downloads: &[Vec<String>]) -> Result<bool> {
    crate::nemo_println!();
    let mut model =
        PresentationModel::with_title("Téléchargements").with_badge(PresentationBadge::info(
            format!("{} commande{}", downloads.len(), if downloads.len() > 1 { "s" } else { "" }),
        ));
    if downloads.is_empty() {
        model.add_paragraph("Rien à télécharger : il reste à vérifier l'installation.");
    } else {
        model.add_paragraph(
            "Tes choix demandent ces téléchargements. Chaque commande ne part que si la précédente a réussi ; `nemo doctor` vérifie tout à la fin.",
        );
        model.add_list(PresentationList::numbered(
            downloads.iter().map(|arguments| describe(arguments)),
        ));
    }
    let manual = required_tools()?.manual;
    if !manual.is_empty() {
        model.add_paragraph(format!(
            "À installer toi-même, Nemo ne sait pas le faire sur cette machine : {}. `nemo deps list` dit comment.",
            manual.join(", ")
        ));
    }
    let shells: &[Shell] =
        if cfg!(windows) { &[Shell::PowerShell, Shell::Cmd] } else { &[Shell::Posix] };
    for shell in shells {
        model.add_heading(format!("À copier dans {}", shell.label()));
        model.add_paragraph(render_final_command(downloads, *shell));
    }
    emit_presentation(false, &model)?;

    let choices = ["Lancer maintenant".to_owned(), "Afficher la commande seulement".to_owned()];
    if prompt_function_key_choice("Téléchargements", &choices)? == 1 {
        let mut later = PresentationModel::new();
        later.add_paragraph(
            "Lance la commande ci-dessus quand tu veux : elle finit par `nemo doctor`, qui dit ce qui est prêt et ce qui manque encore.",
        );
        emit_presentation(false, &later)?;
        return Ok(false);
    }
    run_downloads(downloads)?;
    Ok(true)
}

/// Lance chaque téléchargement au premier plan, s'arrête au premier échec, puis
/// lance `nemo doctor`. Ctrl+C appartient à la commande en cours : interrompue,
/// elle arrête la chaîne sans diagnostic, et l'étape reste à refaire.
fn run_downloads(downloads: &[Vec<String>]) -> Result<()> {
    let program = std::env::current_exe().context("chemin de l'exécutable nemo introuvable")?;
    run_downloads_with(&program, downloads)
}

/// [`run_downloads`] avec l'exécutable `nemo` donné (un faux dans les tests).
fn run_downloads_with(program: &Path, downloads: &[Vec<String>]) -> Result<()> {
    use nemo_shutdown::process::ChildOutcome;
    let run = |arguments: &[String]| -> Result<ChildOutcome> {
        let line = format!("nemo {}", arguments.join(" "));
        let mut step = PresentationModel::new();
        step.add_heading(line.clone());
        emit_presentation(false, &step)?;
        let mut command = ProcessCommand::new(program);
        command.args(arguments).env(crate::cli::onboarding::NO_ONBOARDING_ENV, "1");
        nemo_shutdown::process::foreground_child(line.clone(), &mut command)
            .with_context(|| format!("lancement de `{line}`"))
    };
    let interrupted = || -> Result<()> {
        let mut stopped = PresentationModel::with_title("Téléchargements interrompus")
            .with_badge(PresentationBadge::warning("Interrompu"));
        stopped.add_paragraph("Relance la commande ci-dessus quand tu veux.");
        emit_presentation(false, &stopped)?;
        Err(nemo_shutdown::Interrupted.into())
    };
    for arguments in downloads {
        match run(arguments)? {
            ChildOutcome::Success => {}
            ChildOutcome::Interrupted => return interrupted(),
            ChildOutcome::Failed(_) => {
                let mut stopped = PresentationModel::with_title("Téléchargements interrompus")
                    .with_badge(PresentationBadge::warning("Attention"));
                stopped.add_paragraph(format!(
                    "`nemo {}` a échoué : les commandes suivantes n'ont pas été lancées. Corrige le problème indiqué, puis relance la commande finale.",
                    arguments.join(" ")
                ));
                emit_presentation(false, &stopped)?;
                break;
            }
        }
    }
    // Le diagnostic signale lui-même ses erreurs : son code de sortie ne fait pas
    // échouer la configuration.
    if run(&["doctor".to_owned()])? == ChildOutcome::Interrupted {
        return interrupted();
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Faux `nemo` : note chaque appel, se tue par SIGINT sur `stop`, échoue sur `fail`.
    fn fake_nemo(dir: &Path, log: &Path) -> std::io::Result<PathBuf> {
        let path = dir.join("nemo");
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\n[ \"$1\" = stop ] && kill -INT $$\n[ \"$1\" = fail ] && exit 1\nexit 0\n",
                log.display()
            ),
        )?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        Ok(path)
    }

    fn command(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    #[test]
    fn an_interrupted_download_stops_the_chain_without_doctor()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let log = dir.path().join("calls.log");
        let nemo = fake_nemo(dir.path(), &log)?;
        let downloads = [command(&["deps", "a"]), command(&["stop"]), command(&["deps", "b"])];
        let error = run_downloads_with(&nemo, &downloads).err().ok_or("interruption attendue")?;
        assert!(error.is::<nemo_shutdown::Interrupted>(), "{error:#}");
        assert_eq!(std::fs::read_to_string(&log)?, "deps a\nstop\n");
        Ok(())
    }

    #[test]
    fn a_failed_download_stops_the_chain_and_still_runs_doctor()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let log = dir.path().join("calls.log");
        let nemo = fake_nemo(dir.path(), &log)?;
        let downloads = [command(&["fail"]), command(&["deps", "b"])];
        run_downloads_with(&nemo, &downloads)?;
        assert_eq!(std::fs::read_to_string(&log)?, "fail\ndoctor\n");
        Ok(())
    }
}
