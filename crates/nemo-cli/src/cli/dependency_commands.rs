//! Commandes `nemo deps`, rangées par domaine : `tools` (catalogue
//! `nemo-deps`), `asr-models` et `voice-enhancement` ; `list` et `verify`
//! couvrent tous les domaines.
//!
//! Toute la résolution et l'installation vivent dans `nemo-deps` (mécanismes)
//! et `nemo-app` (politique : quelles ressources selon la configuration). Ce
//! module ne fait que présenter, confirmer et rendre compte.

use super::*;
use anyhow::{Context, bail};
use nemo_app::external_resources::{
    DependencySelection, ResourceContext, dependency_doctor_checks, dependency_plan,
    named_resources_plan, origin_label,
};
use nemo_asr::artifact_for;
use nemo_core::{AsrEngineId, AsrPreferences, voice_enhancement_name};
use nemo_deps::install::{
    FallbackRequest, InstallEvent, InstallObserver, InstallReport, Installer, StepOutcome,
};
use nemo_deps::transfer::HttpClient;
use nemo_deps::{
    Decision, Importance, InstallPlan, PlanNode, ResourceId, ResourceState, resource_key,
};
use std::io::IsTerminal;

mod doctor;
mod install;
mod list;
mod observer;
mod remove;
mod upgrade;
mod verify;
mod verify_domains;
mod view;
mod voice_enhancement;

pub(crate) use doctor::doctor_checks;
use install::{ToolsToInstall, install_dependencies};
use list::{list_dependencies, list_overview};
use remove::remove_dependencies;
use upgrade::upgrade_dependencies;
use verify::verify_dependencies;

/// Moteur ASR configuré : la valeur persistée prime sur le default livré.
fn configured_asr_engine() -> Result<AsrEngineId> {
    configured_asr_engine_in(&load_defaults(&defaults_config_path()?)?)
}

/// Moteur ASR configuré dans des préférences déjà lues.
fn configured_asr_engine_in(defaults: &DefaultsRegistry) -> Result<AsrEngineId> {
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
        DepsCommand::List => list_overview(json)?,
        DepsCommand::Verify => verify_dependencies(json)?,
        DepsCommand::Tools { command } => run_tools(command, json, no_interactive, yes)?,
        DepsCommand::AsrModels { command } => {
            super::configuration::run_asr_model_command(command, json, no_interactive, yes)?;
        }
        DepsCommand::VoiceEnhancement { command } => {
            voice_enhancement::run(command, json, no_interactive, yes)?;
        }
        // Routées par `moved::of` avant ce `match` ; gardées ici par exhaustivité.
        DepsCommand::Install(moved) => {
            return Err(super::moved::Moved::DepsInstall.error(&moved.args));
        }
        DepsCommand::Remove(moved) => {
            return Err(super::moved::Moved::DepsRemove.error(&moved.args));
        }
        DepsCommand::Upgrade(moved) => {
            return Err(super::moved::Moved::DepsUpgrade.error(&moved.args));
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// `nemo deps tools` : outils du catalogue, hors ressources des débruiteurs.
fn run_tools(command: DepsToolsCommand, json: bool, no_interactive: bool, yes: bool) -> Result<()> {
    match command {
        DepsToolsCommand::List => list_dependencies(json),
        DepsToolsCommand::Install { resources, needed, all } => {
            let tools = if !resources.is_empty() {
                let mut ids = Vec::with_capacity(resources.len());
                for resource in &resources {
                    let id = parse_tool(resource)?;
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
                ToolsToInstall::Named(ids)
            } else if all {
                ToolsToInstall::Selection(DependencySelection::All)
            } else {
                debug_assert!(needed, "clap exige --needed, --all ou des outils");
                ToolsToInstall::Selection(DependencySelection::Needed)
            };
            install_dependencies(tools, json, no_interactive, yes)
        }
        DepsToolsCommand::Upgrade { resources } => {
            let ids = resources
                .iter()
                .map(|resource| parse_tool(resource))
                .collect::<Result<Vec<_>>>()?;
            upgrade_dependencies(&ids, json, no_interactive, yes)
        }
        DepsToolsCommand::Remove { resource, all } => {
            let ids = match resource {
                Some(resource) if !all => vec![parse_tool(&resource)?],
                _ => Vec::new(),
            };
            remove_dependencies(&ids, json, no_interactive, yes)
        }
    }
}

/// Outil du catalogue ; une ressource de débruiteur renvoie à son domaine.
pub(crate) fn parse_tool(value: &str) -> Result<ResourceId> {
    let id = parse_resource(value)?;
    if let Some(method) = nemo_app::voice_enhancement::voice_enhancement_of_resource(id) {
        let name = voice_enhancement_name(Some(method));
        bail!(
            "{} appartient aux débruiteurs vocaux : utilise `{}` ou `{}`",
            id.display_name(),
            crate::cli::hints::voice_enhancement_install(name, false),
            crate::cli::hints::voice_enhancement_remove(name, false)
        );
    }
    Ok(id)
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

/// Outils du catalogue installés dans le magasin de Nemo, hors ressources des
/// débruiteurs vocaux.
fn managed_resources(context: &ResourceContext) -> Vec<ResourceId> {
    nemo_deps::RESOURCE_CATALOG
        .iter()
        .map(|spec| spec.id)
        .filter(|id| nemo_app::voice_enhancement::voice_enhancement_of_resource(*id).is_none())
        .filter(|id| {
            std::fs::symlink_metadata(context.store().root().join(resource_key(*id).as_str()))
                .is_ok()
        })
        .collect()
}

/// Résultat d'une suppression que l'utilisateur a refusée : une phrase pour
/// l'humain, `{"status": "cancelled"}` pour les scripts.
fn removal_cancelled(title: &str) -> Result<nemo_core::PresentationModel> {
    let mut model = presentation_from_data(title, &serde_json::json!({ "status": "cancelled" }))?;
    model.add_paragraph("Suppression annulée.");
    Ok(model)
}

/// Demande l'accord de l'utilisateur, ou exige `--yes` hors session interactive.
fn confirm(question: &str, refusal: &str, json: bool, no_interactive: bool) -> Result<bool> {
    if !super::interactions::can_ask(json, no_interactive) {
        bail!("confirmation requise : relance avec --yes pour {refusal}");
    }
    super::interactions::prompt_yes_no(question)
}

#[cfg(test)]
mod cancelled_removal_tests {
    use super::*;

    #[test]
    fn a_declined_removal_goes_through_the_presentation_model() -> Result<()> {
        let rendered = serde_json::to_value(removal_cancelled("Suppression des ressources")?)?;
        assert_eq!(rendered["data"]["status"], "cancelled");
        assert!(rendered.to_string().contains("Suppression annulée."), "{rendered}");
        Ok(())
    }
}
