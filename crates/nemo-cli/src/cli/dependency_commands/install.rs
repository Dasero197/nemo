//! Commande `nemo deps tools install`.

use super::*;

use super::{
    observer::CliObserver,
    view::{outcome_label, plan_table},
};

/// Outils à installer : une sélection du catalogue, ou des outils nommés.
pub(super) enum ToolsToInstall {
    Selection(DependencySelection),
    Named(Vec<ResourceId>),
}

pub(super) fn install_dependencies(
    tools: ToolsToInstall,
    json: bool,
    no_interactive: bool,
    yes: bool,
) -> Result<()> {
    let runner = nemo_deps::SystemRunner {
        tool_output: Some(super::support::tool_output),
        ..nemo_deps::SystemRunner::default()
    };
    let context = ResourceContext::detect_with(runner).context("détection de la plateforme")?;
    let inspector = context.inspector();
    let plan = match tools {
        ToolsToInstall::Selection(selection) => {
            dependency_plan(&inspector, configured_asr_engine()?, selection)
        }
        ToolsToInstall::Named(ids) => named_resources_plan(&inspector, &ids),
    }
    .context("résolution des dépendances")?;
    let steps = plan.steps().collect::<Vec<_>>();
    let manual = plan.manual().collect::<Vec<_>>();

    let mut view = if steps.is_empty() {
        let mut model = PresentationModel::with_title("Plan d'installation des dépendances");
        model.add_paragraph("Aucune installation automatique n'est nécessaire sur cette machine.");
        model
    } else {
        let mut model = plan_table(&plan, &steps);
        model.title = Some("Plan d'installation des dépendances".to_owned());
        if plan.needs_elevation() {
            model.add_paragraph("Certaines étapes utilisent le gestionnaire de paquets du système avec les droits administrateur (sudo).");
        }
        model
    };
    for node in &manual {
        if let Decision::Manual { guidance } = &node.decision {
            view.add_paragraph(format!("À installer manuellement — {} : {guidance}", node.name));
        }
    }
    // En JSON, un seul document est écrit : le plan, puis le rapport s'il a été exécuté.
    let mut document = serde_json::json!({
        "target": plan.target.to_string(),
        "steps": &steps,
        "manual": &manual,
        "report": null,
    });
    if !json {
        emit_presentation(false, &view)?;
    }

    if steps.is_empty() {
        if json {
            emit(true, &document)?;
        }
        if manual.iter().any(|node| node.importance == Importance::Required) {
            bail!(
                "des dépendances requises demandent une installation manuelle ; consulte `nemo deps list`"
            );
        }
        return Ok(());
    }
    let interactive = !no_interactive && !json && std::io::stdin().is_terminal();
    if !yes {
        if !interactive {
            if json {
                emit(true, &document)?;
            }
            bail!("confirmation requise : relance avec --yes après avoir vérifié le plan");
        }
        if !super::interactions::prompt_yes_no("Continuer l'installation ?")? {
            return emit_presentation(
                json,
                &declined("Installation des dépendances", "Installation annulée.")?,
            );
        }
    }

    let http = HttpClient::new().context("initialisation du client HTTP")?;
    let installer = Installer::new(&inspector, context.store(), &http);
    let _activity = nemo_shutdown::activity("installation des dépendances");
    let shutdown = nemo_shutdown::token();
    let cancel = || shutdown.is_requested();
    let mut observer = CliObserver { yes, interactive, last_download: None };
    let report = installer.execute(&plan, &mut observer, &cancel);
    if json {
        document["report"] = serde_json::to_value(&report).context("sérialisation du rapport")?;
        emit(true, &document)?;
    }
    report_installation(json, &plan, &report)
}

fn report_installation(json: bool, plan: &InstallPlan, report: &InstallReport) -> Result<()> {
    if !json {
        let mut model = PresentationModel::with_title("Résultat de l'installation");
        let mut table = PresentationTable::new(["Ressource", "Résultat"]);
        for step in &report.steps {
            table.add_row([step.name.to_owned(), outcome_label(&step.outcome)]);
        }
        model.add_table(table);
        emit_presentation(false, &model)?;
    }
    if report.steps.iter().any(|step| matches!(step.outcome, StepOutcome::RestartRequired { .. })) {
        crate::nemo_eprintln!(
            "Ouvre un nouveau terminal pour que le PATH mis à jour soit pris en compte, puis vérifie avec `nemo doctor`."
        );
    }
    let failed_required = report
        .failures()
        .filter(|step| {
            plan.node(step.id).is_some_and(|node| node.importance != Importance::Optional)
        })
        .map(|step| step.name)
        .collect::<Vec<_>>();
    if !failed_required.is_empty() {
        bail!(
            "installation partielle ; dépendances encore absentes : {}. Consulte `nemo deps list`.",
            failed_required.join(", ")
        );
    }
    Ok(())
}
