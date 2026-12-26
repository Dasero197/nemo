//! Commandes `nemo deps list` (tous les domaines) et `nemo deps tools list`.

use super::*;

use super::view::plan_table;

/// `nemo deps tools list` : plan des outils du catalogue.
pub(super) fn list_dependencies(json: bool) -> Result<()> {
    let plan = tools_plan()?;
    if json {
        return emit(
            true,
            &serde_json::json!({ "target": plan.target.to_string(), "resources": &plan.nodes }),
        );
    }
    let nodes = plan.nodes.iter().collect::<Vec<_>>();
    let mut model = plan_table(&plan, &nodes);
    model.add_paragraph("Installe les outils requis avec `nemo deps tools install --needed`, ou ajoute les optionnels avec `nemo deps tools install --all`.");
    emit_presentation(false, &model)
}

/// `nemo deps list` : outils, modèles ASR et débruiteurs vocaux.
pub(super) fn list_overview(json: bool) -> Result<()> {
    let plan = tools_plan()?;
    let asr_models = super::configuration::asr_models_overview()?;
    let asr_auxiliaries = super::configuration::asr_auxiliaries_overview()?;
    let voice_enhancement = nemo_app::voice_enhancement::voice_enhancement_status()
        .context("état des débruiteurs vocaux")?;
    if json {
        return emit(
            true,
            &serde_json::json!({
                "target": plan.target.to_string(),
                "resources": &plan.nodes,
                "asr_models": asr_models,
                "asr_auxiliary_artifacts": asr_auxiliaries,
                "voice_enhancement": voice_enhancement,
            }),
        );
    }
    let nodes = plan.nodes.iter().collect::<Vec<_>>();
    let mut model = plan_table(&plan, &nodes);
    model.title = Some("Ressources de Nemo".to_owned());
    model.add_paragraph("Outils : `nemo deps tools install --needed` (ou `--all`).");

    model.add_heading("Modèles ASR");
    let mut table = PresentationTable::new(["Modèle", "Moteur", "Statut"]);
    // Un dossier des modèles refusé (lien symbolique) n'est pas « sans modèle ».
    let models_refusal =
        nemo_asr::models_root().ok().and_then(|root| nemo_asr::models_root_refusal(&root));
    for entry in &asr_models {
        let text = |key: &str| {
            entry.get(key).and_then(serde_json::Value::as_str).unwrap_or_default().to_owned()
        };
        let flag = |key: &str| entry.get(key).and_then(serde_json::Value::as_bool) == Some(true);
        let status = match (flag("installed"), flag("incomplete"), flag("default")) {
            _ if models_refusal.is_some() => "dossier refusé",
            (true, _, true) => "installé (par défaut)",
            (true, _, false) => "installé",
            (false, true, true) => "incomplet (par défaut)",
            (false, true, false) => "incomplet",
            (false, false, _) => "absent (par défaut)",
        };
        table.add_row([text("model"), text("engine"), status.to_owned()]);
    }
    for entry in &asr_auxiliaries {
        let text = |key: &str| {
            entry.get(key).and_then(serde_json::Value::as_str).unwrap_or_default().to_owned()
        };
        let status = match text("state").as_str() {
            "verified" => "installé (partagé)",
            "altered" => "altéré (partagé)",
            _ => "absent (partagé)",
        };
        table.add_row([text("id"), text("engine"), status.to_owned()]);
    }
    model.add_table(table);
    if let Some(refusal) = &models_refusal {
        model.add_paragraph(crate::cli::capitalized_sentence(refusal));
    }
    model.add_paragraph(
        "Modèles : `nemo deps asr-models list`, puis `nemo deps asr-models download <modèle>`.",
    );

    model.add_heading("Débruiteurs vocaux");
    let mut table = PresentationTable::new(["Débruiteur", "Statut", "Source"]);
    for status in &voice_enhancement {
        table.add_row([
            voice_enhancement_name(Some(status.method)).to_owned(),
            super::voice_enhancement::state_label(status.state).to_owned(),
            status.source.clone(),
        ]);
    }
    model.add_table(table);
    model.add_paragraph(
        "Débruiteurs : `nemo deps voice-enhancement install <rnnoise|deep-filter>` ; choix par défaut dans `nemo config audio`.",
    );
    emit_presentation(false, &model)
}

fn tools_plan() -> Result<InstallPlan> {
    let engine = configured_asr_engine()?;
    let context = ResourceContext::detect().context("détection de la plateforme")?;
    let inspector = context.inspector();
    dependency_plan(&inspector, engine, DependencySelection::All)
        .context("résolution des dépendances")
}
