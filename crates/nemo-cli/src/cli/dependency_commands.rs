//! Commandes `nemo deps` : affichage du plan et des événements de `nemo-deps`.
//!
//! Toute la résolution et l'installation vivent dans `nemo-deps` (mécanismes)
//! et `nemo-app` (politique : quelles ressources selon la configuration). Ce
//! module ne fait que présenter, confirmer et rendre compte.

use super::*;
use anyhow::{Context, bail};
use nemo_app::external_resources::{
    DependencySelection, ResourceContext, dependency_doctor_checks, dependency_plan, origin_label,
};
use nemo_asr::artifact_for;
use nemo_core::{AsrEngineId, AsrPreferences};
use nemo_deps::install::{
    FallbackRequest, InstallEvent, InstallObserver, InstallReport, Installer, StepOutcome,
};
use nemo_deps::transfer::HttpClient;
use nemo_deps::{
    Decision, Importance, InstallPlan, PlanNode, ResourceId, ResourceState, resource_key,
};
use std::io::IsTerminal;

/// Moteur ASR configuré : la valeur persistée prime sur le default livré.
fn configured_asr_engine() -> Result<AsrEngineId> {
    let defaults = load_defaults(&defaults_config_path()?)?;
    let configured = defaults
        .values
        .get("asr.default_engine")
        .map(|value| value.parse::<AsrEngineId>())
        .transpose()
        .context("asr.default_engine invalide dans les préférences utilisateur")?;
    let builtin = nemo_config::defaults()
        .user_defaults
        .get("asr.default_engine")
        .map(|value| value.parse::<AsrEngineId>())
        .transpose()
        .context("asr.default_engine invalide dans les defaults Nemo")?
        .context("asr.default_engine absent des defaults Nemo intégrés")?;
    Ok(configured.unwrap_or(builtin))
}

pub(super) fn run(
    command: DepsCommand,
    json: bool,
    no_interactive: bool,
    yes: bool,
) -> Result<ExitCode> {
    match command {
        DepsCommand::List => list_dependencies(json)?,
        DepsCommand::Install { all, .. } => {
            let selection =
                if all { DependencySelection::All } else { DependencySelection::Needed };
            install_dependencies(selection, json, no_interactive, yes)?;
        }
        DepsCommand::Remove { resource, all } => {
            let ids = match resource {
                Some(resource) if !all => vec![parse_resource(&resource)?],
                _ => Vec::new(),
            };
            remove_dependencies(&ids, json, no_interactive, yes)?;
        }
        DepsCommand::Upgrade { resources } => {
            let ids = resources
                .iter()
                .map(|resource| parse_resource(resource))
                .collect::<Result<Vec<_>>>()?;
            upgrade_dependencies(&ids, json, no_interactive, yes)?;
        }
        DepsCommand::Verify => verify_dependencies(json)?,
    }
    Ok(ExitCode::SUCCESS)
}

/// Contrôles `doctor` des dépendances, en lecture seule.
pub(crate) fn doctor_checks() -> Result<Vec<nemo_app::DoctorCheck>> {
    let engine = configured_asr_engine()?;
    let mut checks = match ResourceContext::detect() {
        Ok(context) => dependency_doctor_checks(&context, engine),
        Err(error) => vec![nemo_app::DoctorCheck {
            name: "dependency_target".to_owned(),
            status: nemo_app::CheckStatus::Warning,
            detail: format!(
                "{error} ; les dépendances absentes demandent une installation manuelle"
            ),
        }],
    };
    // Les modèles sont diagnostiqués séparément des dépendances système.
    checks.push(asr_model_doctor_check()?);
    Ok(checks)
}

fn asr_model_doctor_check() -> Result<nemo_app::DoctorCheck> {
    let defaults = load_defaults(&defaults_config_path()?)?;
    let preferences =
        AsrPreferences::from_layers(&nemo_config::defaults().user_defaults, &defaults.values)
            .context("résolution des préférences ASR pour le diagnostic")?;
    let descriptor = artifact_for(preferences.default_engine, preferences.default_model)
        .context("artefact du modèle ASR par défaut absent du catalogue")?;
    let cache_root = nemo_asr::models_root()?;
    let path = match descriptor.resolve_path(&cache_root) {
        nemo_core::ResolvedModelArtifact::File { path, .. }
        | nemo_core::ResolvedModelArtifact::Directory { path, .. } => path,
    };
    let mut legacy_note = defaults
        .values
        .get("asr.legacy_model_reference")
        .map(|_| "; une ancienne référence de chemin est conservée mais inactive".to_owned())
        .unwrap_or_default();
    // Diagnostic en lecture seule : l'ancien cache est signalé, jamais déplacé ici.
    if let Some(legacy) = nemo_asr::legacy_models_directory() {
        legacy_note.push_str(&format!(
            "; d'anciens modèles restent dans {} : ils sont déplacés vers {} à la prochaine utilisation de l'ASR si ce dossier n'existe pas encore, sinon déplace ou supprime l'ancien dossier toi-même",
            legacy.display(),
            cache_root.display()
        ));
    }
    let detail = match descriptor.validate_local_structure(&cache_root) {
        Ok(()) => format!(
            "{} / {} présent dans {} ; vérifie son intégrité avec `nemo config asr model verify`{legacy_note}",
            preferences.default_engine,
            preferences.default_model,
            path.display(),
        ),
        Err(error) => format!(
            "modèle par défaut {} / {} absent ou invalide : {error} ; télécharge-le avec `nemo config asr model download {}`{legacy_note}",
            preferences.default_engine, preferences.default_model, preferences.default_model,
        ),
    };
    Ok(nemo_app::DoctorCheck {
        name: "asr_default_model".to_owned(),
        // Le diagnostic de modèle ne doit pas empêcher d'utiliser les autres fonctions
        // de Nemo ni déclencher implicitement un téléchargement.
        status: nemo_app::CheckStatus::Warning,
        detail,
    })
}

fn importance_label(importance: Importance) -> &'static str {
    match importance {
        Importance::Required => "requise",
        Importance::Optional => "optionnelle",
        Importance::Conditional => "prérequis",
    }
}

fn state_label(state: &ResourceState) -> String {
    match state {
        ResourceState::Present { origin, .. } => format!("installée ({})", origin_label(origin)),
        ResourceState::Unhealthy { reason, .. } => format!("inutilisable : {reason}"),
        ResourceState::Missing => "absente".to_owned(),
    }
}

fn method_label(node: &PlanNode) -> String {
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

fn plan_table(plan: &InstallPlan, nodes: &[&PlanNode]) -> PresentationModel {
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

fn list_dependencies(json: bool) -> Result<()> {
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

fn install_dependencies(
    selection: DependencySelection,
    json: bool,
    no_interactive: bool,
    yes: bool,
) -> Result<()> {
    let engine = configured_asr_engine()?;
    let runner = nemo_deps::SystemRunner {
        tool_output: Some(super::support::tool_output),
        ..nemo_deps::SystemRunner::default()
    };
    let context = ResourceContext::detect_with(runner).context("détection de la plateforme")?;
    let inspector = context.inspector();
    let plan =
        dependency_plan(&inspector, engine, selection).context("résolution des dépendances")?;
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
            crate::nemo_println!("Installation annulée.");
            return Ok(());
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

fn outcome_label(outcome: &StepOutcome) -> String {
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

/// Affiche la progression sur la sortie d'erreur (la sortie standard reste
/// réservée au résultat, JSON compris) et confirme les replis.
struct CliObserver {
    yes: bool,
    interactive: bool,
    last_download: Option<(ResourceId, u64)>,
}

/// Pas d'affichage de la progression d'un téléchargement.
const DOWNLOAD_REPORT_STEP: u64 = 25 * 1024 * 1024;

impl InstallObserver for CliObserver {
    fn on_event(&mut self, event: &InstallEvent) {
        match event {
            InstallEvent::Attempt { id, description, .. } => {
                crate::nemo_eprintln!("→ {} : {description}", id.display_name());
            }
            InstallEvent::Command { command, .. } => crate::nemo_eprintln!("  $ {command}"),
            InstallEvent::Download { id, received, total } => {
                let previous = match self.last_download {
                    Some((last_id, bytes)) if last_id == *id && bytes <= *received => Some(bytes),
                    _ => None,
                };
                let complete = total.is_some_and(|total| total == *received);
                let due = previous
                    .is_none_or(|bytes| received.saturating_sub(bytes) >= DOWNLOAD_REPORT_STEP);
                if due || complete {
                    self.last_download = Some((*id, *received));
                    let total = total
                        .map(|total| format!(" / {}", nemo_app::human_bytes(total)))
                        .unwrap_or_default();
                    crate::nemo_eprintln!(
                        "  téléchargé {}{total}",
                        nemo_app::human_bytes(*received)
                    );
                }
            }
            InstallEvent::Retrying { attempt, delay_ms, reason, .. } => {
                crate::nemo_eprintln!(
                    "  nouvel essai ({attempt}) dans {} s : {reason}",
                    delay_ms.div_ceil(1000)
                );
            }
            InstallEvent::AttemptFailed { message, .. } => {
                crate::nemo_eprintln!("  échec : {message}")
            }
            InstallEvent::Finished { id, outcome } => {
                crate::nemo_eprintln!("{} : {}", id.display_name(), outcome_label(outcome));
            }
        }
    }

    fn confirm_fallback(&mut self, request: &FallbackRequest<'_>) -> bool {
        if self.yes {
            return true;
        }
        let mut conditions = Vec::new();
        if request.new_privileges {
            conditions.push("droits administrateur".to_owned());
        }
        if !request.new_prerequisites.is_empty() {
            let names =
                request.new_prerequisites.iter().map(|id| id.display_name()).collect::<Vec<_>>();
            conditions.push(format!("installation préalable de {}", names.join(", ")));
        }
        let question = format!(
            "{} : la méthode précédente a échoué ({}). Essayer {} ({}) ?",
            request.id.display_name(),
            request.failure,
            request.candidate.description,
            conditions.join(", ")
        );
        if !self.interactive {
            crate::nemo_eprintln!(
                "{question} Repli non tenté sans confirmation : relance avec --yes pour l'accepter."
            );
            return false;
        }
        super::interactions::prompt_yes_no(&question).unwrap_or(false)
    }
}

fn parse_resource(value: &str) -> Result<ResourceId> {
    ResourceId::parse(value).with_context(|| {
        let known = nemo_deps::RESOURCE_CATALOG
            .iter()
            .map(|spec| spec.id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        format!("ressource inconnue : {value} (attendu : {known})")
    })
}

/// Ressources du catalogue installées dans le magasin de Nemo.
fn managed_resources(context: &ResourceContext) -> Vec<ResourceId> {
    nemo_deps::RESOURCE_CATALOG
        .iter()
        .map(|spec| spec.id)
        .filter(|id| {
            std::fs::symlink_metadata(context.store().root().join(resource_key(*id).as_str()))
                .is_ok()
        })
        .collect()
}

/// Demande l'accord de l'utilisateur, ou exige `--yes` hors session interactive.
fn confirm(question: &str, refusal: &str, json: bool, no_interactive: bool) -> Result<bool> {
    let interactive = !no_interactive && !json && std::io::stdin().is_terminal();
    if !interactive {
        bail!("confirmation requise : relance avec --yes pour {refusal}");
    }
    super::interactions::prompt_yes_no(question)
}

/// Supprime les ressources données, ou toutes celles installées par Nemo si la
/// liste est vide (`--all`). Les paquets du système ne sont jamais touchés.
fn remove_dependencies(
    ids: &[ResourceId],
    json: bool,
    no_interactive: bool,
    yes: bool,
) -> Result<()> {
    let context = ResourceContext::detect().context("détection de la plateforme")?;
    let store = context.store();
    let all = ids.is_empty();
    let targets = if all { managed_resources(&context) } else { ids.to_vec() };
    if let [id] = targets.as_slice() {
        if std::fs::symlink_metadata(store.root().join(resource_key(*id).as_str())).is_err() {
            bail!(
                "{} n'est pas installé par Nemo ; Nemo ne désinstalle jamais les paquets du système",
                id.display_name()
            );
        }
    }
    if targets.is_empty() {
        if json {
            return emit(true, &serde_json::json!({ "removed": [] }));
        }
        let mut model = PresentationModel::with_title("Suppression des dépendances");
        model.add_paragraph("Aucune dépendance n'est installée par Nemo.");
        return emit_presentation(false, &model);
    }
    let describe = |id: &ResourceId| {
        let version = store
            .current(&resource_key(*id))
            .ok()
            .flatten()
            .map(|installed| format!(" {}", installed.version))
            .unwrap_or_default();
        format!("{}{version}", id.display_name())
    };
    if !yes {
        let names = targets.iter().map(describe).collect::<Vec<_>>().join(", ");
        if !json && !no_interactive && std::io::stdin().is_terminal() {
            let mut model = PresentationModel::with_title("Suppression des dépendances");
            model.add_paragraph(format!(
                "Seront retirés de {} : {names}. Les paquets du système et les modèles ASR ne sont jamais touchés.",
                store.root().display()
            ));
            emit_presentation(false, &model)?;
        }
        if !confirm("Supprimer ?", &format!("supprimer {names}"), json, no_interactive)? {
            crate::nemo_println!("Suppression annulée.");
            return Ok(());
        }
    }
    let mut removed = Vec::new();
    for id in &targets {
        if let Some(removal) = store.remove(&resource_key(*id)).context("suppression")? {
            removed.push(serde_json::json!({
                "resource": id.as_str(),
                "version": removal.version,
                "directory": removal.directory.display().to_string(),
            }));
        }
    }
    if json {
        return emit(true, &serde_json::json!({ "removed": removed }));
    }
    let mut model = PresentationModel::with_title("Dépendances supprimées");
    model.add_paragraph(format!(
        "{} ressource(s) retirée(s) de {}.",
        removed.len(),
        store.root().display()
    ));
    if all {
        model.add_paragraph("Réinstalle-les avec `nemo deps install --needed` ou `--all`.");
    }
    emit_presentation(false, &model)
}

/// Met à jour les ressources installées par Nemo (toutes si la liste est vide)
/// vers la version que le catalogue installerait aujourd'hui.
fn upgrade_dependencies(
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
            crate::nemo_println!("Mise à jour annulée.");
            return Ok(());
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

fn verify_dependencies(json: bool) -> Result<()> {
    let context = ResourceContext::detect().context("détection de la plateforme")?;
    let store = context.store();
    let mut reports = Vec::new();
    for installed in store.list().context("lecture du magasin de ressources")? {
        if let Some(report) = store.verify(&installed.key).context("vérification")? {
            reports.push(report);
        }
    }
    let damaged = reports.iter().filter(|report| !report.problems.is_empty()).count();
    if json {
        emit(true, &serde_json::json!({ "resources": &reports }))?;
    } else {
        let mut model =
            PresentationModel::with_title("Vérification des dépendances gérées par Nemo");
        if reports.is_empty() {
            model.add_paragraph("Aucune ressource n'est installée dans le magasin de Nemo.");
        } else {
            let mut table =
                PresentationTable::new(["Ressource", "Version", "Fichiers", "Résultat"]);
            for report in &reports {
                table.add_row([
                    report.key.to_string(),
                    report.version.clone(),
                    report.checked_files.to_string(),
                    if report.problems.is_empty() {
                        "intègre".to_owned()
                    } else {
                        report.problems.join(" ; ")
                    },
                ]);
            }
            model.add_table(table);
        }
        emit_presentation(false, &model)?;
    }
    if damaged > 0 {
        let repairs = reports
            .iter()
            .filter(|report| !report.problems.is_empty())
            .map(|report| repair_hint(report.key.as_str()))
            .collect::<Vec<_>>();
        bail!("{damaged} ressource(s) altérée(s). Pour réparer : {}", repairs.join(" ; "));
    }
    Ok(())
}

/// Commande qui remplace une ressource altérée : la sonde d'un exécutable
/// abîmé peut encore répondre, donc il faut d'abord retirer la version en place.
fn repair_hint(key: &str) -> String {
    if let Some(spec) =
        nemo_deps::RESOURCE_CATALOG.iter().find(|spec| resource_key(spec.id).as_str() == key)
    {
        let id = spec.id.as_str();
        return format!("`nemo deps remove {id} --yes` puis `nemo deps install --all`");
    }
    let mut parts = key.split('/');
    if let (Some("asr-models"), Some(engine), Some(model)) =
        (parts.next(), parts.next(), parts.next())
    {
        return format!(
            "`nemo config asr model remove {model} --engine {engine}` puis `nemo config asr model download {model} --engine {engine}`"
        );
    }
    format!("supprime {key} du magasin de ressources puis réinstalle-le")
}

#[cfg(test)]
mod tests {
    use super::repair_hint;

    #[test]
    fn repair_hints_name_the_command_that_replaces_the_resource() {
        assert_eq!(
            repair_hint("typst"),
            "`nemo deps remove typst --yes` puis `nemo deps install --all`"
        );
        let model = repair_hint("asr-models/faster-whisper/small");
        assert!(model.contains("nemo config asr model remove small --engine faster-whisper"));
        assert!(model.contains("nemo config asr model download small --engine faster-whisper"));
        assert!(repair_hint("inconnu").contains("magasin de ressources"));
    }
}
