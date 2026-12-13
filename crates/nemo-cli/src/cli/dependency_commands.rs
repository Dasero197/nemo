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

mod doctor;
mod install;
mod list;
mod observer;
mod remove;
mod upgrade;
mod verify;
mod view;

pub(crate) use doctor::doctor_checks;
use install::install_dependencies;
use list::list_dependencies;
use remove::remove_dependencies;
use upgrade::upgrade_dependencies;
use verify::verify_dependencies;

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
    if !super::interactions::can_ask(json, no_interactive) {
        bail!("confirmation requise : relance avec --yes pour {refusal}");
    }
    super::interactions::prompt_yes_no(question)
}
