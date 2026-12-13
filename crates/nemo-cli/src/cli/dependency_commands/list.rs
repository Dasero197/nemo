//! Commande `nemo deps list`.

use super::*;

use super::view::plan_table;

pub(super) fn list_dependencies(json: bool) -> Result<()> {
    let engine = configured_asr_engine()?;
    let context = ResourceContext::detect().context("détection de la plateforme")?;
    let inspector = context.inspector();
    let plan = dependency_plan(&inspector, engine, DependencySelection::All)
        .context("résolution des dépendances")?;
    if json {
        return emit(
            true,
            &serde_json::json!({ "target": plan.target.to_string(), "resources": &plan.nodes }),
        );
    }
    let nodes = plan.nodes.iter().collect::<Vec<_>>();
    let mut model = plan_table(&plan, &nodes);
    model.add_paragraph("Installe les dépendances requises avec `nemo deps install --needed`, ou ajoute les optionnelles avec `nemo deps install --all`.");
    emit_presentation(false, &model)
}
