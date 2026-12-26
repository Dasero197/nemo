//! Commande finale : les téléchargements choisis, enchaînés, puis `nemo doctor`.
//!
//! Chaque téléchargement est une commande `nemo deps …` ordinaire. La commande
//! finale est écrite pour le shell de l'utilisateur ; « Lancer maintenant » lance
//! ces mêmes commandes, l'une après l'autre.
use super::*;

use crate::cli::shell::{ShellKind, doctor_arguments, render_chain_then_doctor, render_nemo};
use nemo_app::external_resources::{DependencySelection, ResourceContext, dependency_plan};

/// Téléchargements à lancer : les outils requis que Nemo sait installer, puis les
/// choix des sections.
pub(crate) fn final_downloads(chosen: &[Vec<String>]) -> Result<Vec<Vec<String>>> {
    let needed = if required_tools()?.installable {
        crate::cli::hints::tools_install_needed(true).arguments()
    } else {
        None
    };
    assemble_downloads(needed, chosen)
}

/// Les téléchargements sans doublon, chacun avec `--yes` : la commande finale ne doit
/// jamais s'arrêter sur une confirmation, ni relancer la proposition de l'accueil.
fn assemble_downloads(
    needed: Option<Vec<String>>,
    chosen: &[Vec<String>],
) -> Result<Vec<Vec<String>>> {
    let mut downloads = Vec::new();
    for command in needed.iter().chain(chosen) {
        if !command.iter().any(|argument| argument == "--yes") {
            bail!("téléchargement sans --yes dans la commande finale : {}", command.join(" "));
        }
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
///
/// Le `nemo doctor` final vise `vault` (celui de la session) : un `--vault` donné à
/// `nemo setup` n'est enregistré que si la section Vault a tourné, et l'enfant ne
/// l'hérite pas de la ligne de commande.
pub(crate) fn offer_downloads(
    downloads: &[Vec<String>],
    vault: Option<&Path>,
) -> Result<DownloadsOutcome> {
    show_downloads(downloads, vault)?;
    let choices = ["Lancer maintenant".to_owned(), "Afficher la commande seulement".to_owned()];
    if prompt_function_key_choice("Téléchargements", &choices)? == 1 {
        let mut later = PresentationModel::new();
        later.add_paragraph(
            "Lance la commande ci-dessus quand tu veux : elle finit par `nemo doctor`, qui dit ce qui est prêt et ce qui manque encore.",
        );
        emit_presentation(false, &later)?;
        return Ok(DownloadsOutcome::Declined);
    }
    Ok(match run_downloads(downloads, vault)? {
        Some(command) => DownloadsOutcome::Failed(command),
        None => DownloadsOutcome::Succeeded,
    })
}

/// Ce qu'est devenue la proposition de lancer les téléchargements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DownloadsOutcome {
    /// Rien n'a été lancé : l'utilisateur copie la commande.
    Declined,
    /// Toutes les commandes ont réussi.
    Succeeded,
    /// Cette commande a échoué : la chaîne s'est arrêtée là.
    Failed(String),
}

/// Affiche les téléchargements et la commande à copier, sans rien proposer de lancer.
pub(crate) fn show_downloads(downloads: &[Vec<String>], vault: Option<&Path>) -> Result<()> {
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
    for shell in ShellKind::for_copy() {
        model.add_heading(format!("À copier dans {}", shell.label()));
        model.add_paragraph(render_chain_then_doctor(downloads, vault, *shell));
    }
    emit_presentation(false, &model)
}

/// Lance chaque téléchargement au premier plan, s'arrête au premier échec, puis
/// lance `nemo doctor`. Ctrl+C appartient à la commande en cours : interrompue,
/// elle arrête la chaîne sans diagnostic, et l'étape reste à refaire. Rend la
/// commande qui a échoué, s'il y en a une.
fn run_downloads(downloads: &[Vec<String>], vault: Option<&Path>) -> Result<Option<String>> {
    let program = std::env::current_exe().context("chemin de l'exécutable nemo introuvable")?;
    run_downloads_with(&program, downloads, vault)
}

/// [`run_downloads`] avec l'exécutable `nemo` donné (un faux dans les tests).
fn run_downloads_with(
    program: &Path,
    downloads: &[Vec<String>],
    vault: Option<&Path>,
) -> Result<Option<String>> {
    use nemo_shutdown::process::ChildOutcome;
    let run = |arguments: &[String]| -> Result<ChildOutcome> {
        let line = render_nemo(arguments, ShellKind::for_hints());
        let mut step = PresentationModel::new();
        step.add_heading(line.clone());
        emit_presentation(false, &step)?;
        let arguments: Vec<std::ffi::OsString> =
            arguments.iter().map(std::ffi::OsString::from).collect();
        crate::cli::child::run_nemo_child(program, &arguments, &line)
            .with_context(|| format!("lancement de `{line}`"))
    };
    let interrupted = || -> Result<Option<String>> {
        let mut stopped = PresentationModel::with_title("Téléchargements interrompus")
            .with_badge(PresentationBadge::warning("Interrompu"));
        stopped.add_paragraph("Relance la commande ci-dessus quand tu veux.");
        emit_presentation(false, &stopped)?;
        Err(nemo_shutdown::Interrupted.into())
    };
    let mut failed = None;
    for arguments in downloads {
        match run(arguments)? {
            ChildOutcome::Success => {}
            ChildOutcome::Interrupted => return interrupted(),
            ChildOutcome::Failed(_) => {
                let line = render_nemo(arguments, ShellKind::for_hints());
                let mut stopped = PresentationModel::with_title("Téléchargements interrompus")
                    .with_badge(PresentationBadge::warning("Attention"));
                stopped.add_paragraph(format!(
                    "`{line}` a échoué : les commandes suivantes n'ont pas été lancées. Corrige le problème indiqué, puis relance la commande finale."
                ));
                emit_presentation(false, &stopped)?;
                failed = Some(line);
                break;
            }
        }
    }
    // Le diagnostic signale lui-même ses erreurs : son code de sortie ne fait pas
    // échouer la configuration.
    if run(&doctor_arguments(vault))? == ChildOutcome::Interrupted {
        return interrupted();
    }
    Ok(failed)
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
    fn every_final_download_carries_yes() -> Result<(), Box<dyn std::error::Error>> {
        use crate::cli::hints;
        let chosen: Vec<Vec<String>> = [
            hints::asr_model_download("large-v3", Some("whisper-cpp"), true),
            hints::voice_enhancement_install("deepfilternet", true),
            hints::tools_install(&["ffmpeg", "pdftoppm"], true),
        ]
        .iter()
        .filter_map(hints::NemoCommand::arguments)
        .collect();
        assert_eq!(chosen.len(), 3);
        let all = assemble_downloads(hints::tools_install_needed(true).arguments(), &chosen)?;
        assert_eq!(all.len(), 4);
        for download in &all {
            assert!(download.iter().any(|argument| argument == "--yes"), "{download:?}");
        }
        Ok(())
    }

    #[test]
    fn a_download_without_yes_is_refused() {
        let unconfirmed = [command(&["deps", "tools", "install", "--needed"])];
        let error = assemble_downloads(None, &unconfirmed).err().map(|error| error.to_string());
        assert!(error.as_deref().is_some_and(|text| text.contains("sans --yes")), "{error:?}");
    }

    #[test]
    fn an_interrupted_download_stops_the_chain_without_doctor()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let log = dir.path().join("calls.log");
        let nemo = fake_nemo(dir.path(), &log)?;
        let downloads = [command(&["deps", "a"]), command(&["stop"]), command(&["deps", "b"])];
        let error =
            run_downloads_with(&nemo, &downloads, None).err().ok_or("interruption attendue")?;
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
        let failed = run_downloads_with(&nemo, &downloads, None)?;
        assert!(failed.is_some_and(|line| line.contains("fail")));
        assert_eq!(std::fs::read_to_string(&log)?, "fail\ndoctor\n");
        Ok(())
    }

    #[test]
    fn the_final_doctor_receives_the_session_vault() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let log = dir.path().join("calls.log");
        let nemo = fake_nemo(dir.path(), &log)?;
        let failed =
            run_downloads_with(&nemo, &[command(&["deps", "a"])], Some(Path::new("/data/v")))?;
        assert_eq!(failed, None);
        assert_eq!(std::fs::read_to_string(&log)?, "deps a\n--vault /data/v doctor\n");
        Ok(())
    }
}
