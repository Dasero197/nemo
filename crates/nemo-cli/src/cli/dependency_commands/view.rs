//! Libellés et tableaux d'affichage des dépendances.

use super::*;

pub(super) fn importance_label(importance: Importance) -> &'static str {
    match importance {
        Importance::Required => "requise",
        Importance::Optional => "optionnelle",
        Importance::Conditional => "prérequis",
    }
}

pub(super) fn state_label(state: &ResourceState) -> String {
    match state {
        ResourceState::Present { origin, .. } => format!("installée ({})", origin_label(origin)),
        ResourceState::Unhealthy { reason, .. } => format!("inutilisable : {reason}"),
        ResourceState::Missing => "absente".to_owned(),
    }
}

pub(super) fn method_label(node: &PlanNode) -> String {
    match &node.decision {
        Decision::Satisfied => "—".to_owned(),
        Decision::Manual { guidance } => format!("manuel : {guidance}"),
        Decision::Install { .. } => {
            let selected = node.selected().map(|candidate| {
                let elevation = if candidate.elevation { " (droits administrateur)" } else { "" };
                format!("{}{elevation}", candidate.description)
            });
            let fallbacks = node
                .fallbacks()
                .iter()
                .map(|candidate| candidate.description.clone())
                .collect::<Vec<_>>();
            match (selected, fallbacks.is_empty()) {
                (Some(selected), true) => selected,
                (Some(selected), false) => format!("{selected} ; repli : {}", fallbacks.join(", ")),
                (None, _) => "—".to_owned(),
            }
        }
    }
}

pub(super) fn plan_table(plan: &InstallPlan, nodes: &[&PlanNode]) -> PresentationModel {
    let mut model = PresentationModel::with_title("Dépendances externes de Nemo");
    let mut table = PresentationTable::new(["Ressource", "Nécessité", "Statut", "Méthode"]);
    for node in nodes {
        table.add_row([
            node.name.to_owned(),
            format!("{} ({})", importance_label(node.importance), node.feature.display_name()),
            state_label(&node.state),
            method_label(node),
        ]);
    }
    model.add_table(table);
    model.add_paragraph(format!("Cible : {}.", plan.target));
    model
}

pub(super) fn outcome_label(outcome: &StepOutcome) -> String {
    match outcome {
        StepOutcome::Installed { method, detail } if detail.is_empty() => {
            format!("installée ({method})")
        }
        StepOutcome::Installed { method, detail } => format!("installée ({method}) : {detail}"),
        StepOutcome::AlreadyPresent { .. } => "déjà présente".to_owned(),
        StepOutcome::RestartRequired { method } => {
            format!("installée ({method}) ; visible dans un nouveau terminal")
        }
        StepOutcome::Failed { message, .. } => format!("échec : {message}"),
        StepOutcome::Skipped { reason } => format!("non tentée : {reason}"),
    }
}
