//! Commande `nemo deps tools upgrade`.

use super::*;
use super::{observer::CliObserver, view::outcome_label};

/// Met à jour les ressources installées par Nemo (toutes si la liste est vide)
/// vers la version que le catalogue installerait aujourd'hui.
pub(super) fn upgrade_dependencies(
    ids: &[ResourceId],
    json: bool,
    no_interactive: bool,
    yes: bool,
) -> Result<()> {
    let runner = nemo_deps::SystemRunner {
        tool_output: Some(super::support::tool_output),
        ..nemo_deps::SystemRunner::default()
    };
    let context = ResourceContext::detect_with(runner).context("détection de la plateforme")?;
    let targets = if ids.is_empty() { managed_resources(&context) } else { ids.to_vec() };
    if targets.is_empty() {
        if json {
            return emit(true, &serde_json::json!({ "steps": [], "manual": [] }));
        }
        let mut model = PresentationModel::with_title("Mise à jour des dépendances");
        model.add_paragraph("Aucune dépendance n'est installée par Nemo. Les paquets du système se mettent à jour avec leur gestionnaire (apt, dnf, pacman, brew, winget).");
        return emit_presentation(false, &model);
    }
    if !yes {
        let names = targets.iter().map(|id| id.display_name()).collect::<Vec<_>>().join(", ");
        if !confirm(
            &format!("Vérifier et installer les nouvelles versions de : {names} ?"),
            &format!("mettre à jour {names}"),
            json,
            no_interactive,
        )? {
            return emit_presentation(
                json,
                &declined("Mise à jour des dépendances", "Mise à jour annulée.")?,
            );
        }
    }
    let inspector = context.inspector();
    let http = HttpClient::new().context("initialisation du client HTTP")?;
    let installer = Installer::new(&inspector, context.store(), &http);
    let _activity = nemo_shutdown::activity("mise à jour des dépendances");
    let shutdown = nemo_shutdown::token();
    let cancel = || shutdown.is_requested();
    let interactive = !no_interactive && !json && std::io::stdin().is_terminal();
    let mut observer = CliObserver { yes, interactive, last_download: None };
    let report = installer.upgrade(&targets, &mut observer, &cancel);
    if json {
        emit(true, &report)?;
    } else {
        let mut model = PresentationModel::with_title("Mise à jour des dépendances");
        let mut table = PresentationTable::new(["Ressource", "Résultat"]);
        for step in &report.steps {
            table.add_row([step.name.to_owned(), outcome_label(&step.outcome)]);
        }
        model.add_table(table);
        emit_presentation(false, &model)?;
    }
    let failed = report
        .steps
        .iter()
        .filter(|step| matches!(step.outcome, StepOutcome::Failed { .. }))
        .map(|step| step.name)
        .collect::<Vec<_>>();
    if !failed.is_empty() {
        bail!("mise à jour incomplète : {}", failed.join(", "));
    }
    Ok(())
}
