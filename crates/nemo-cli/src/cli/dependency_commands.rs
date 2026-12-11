use super::*;
use anyhow::{Context, bail};
use nemo_asr::artifact_for;
use nemo_core::{AsrEngineId, AsrPreferences};
use nemo_deps::{
    Architecture, BuildSource, CatalogError, DEPENDENCY_CATALOG, DependencyContext, DependencyId,
    DependencySpec, GithubReleaseSource, Importance, InstallSource, PackageManager, PackageSource,
    Platform, ResolutionCapability, ResolutionContext, VerificationProbe, candidates_for,
    effective_importance, find_dependency, find_executable, resolve_plan,
};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    io::IsTerminal,
    path::{Path, PathBuf},
    process::{Command as ProcessCommand, Stdio},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Selection {
    Needed,
    All,
}

#[derive(Debug, Clone, Copy)]
struct PlannedPackage {
    spec: &'static DependencySpec,
    package: PackageSource,
}

#[derive(Debug, Clone, Copy)]
struct PlannedGithubRelease {
    spec: &'static DependencySpec,
    source: GithubReleaseSource,
}

/// Résout le moteur ASR sans faire dépendre `nemo-deps` du stockage utilisateur.
/// Les valeurs persistées priment sur le default livré par Nemo ; l'absence
/// d'une surcharge conserve la valeur embarquée, sans dupliquer un défaut ici.
fn configured_dependency_context() -> Result<DependencyContext> {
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
    Ok(DependencyContext { default_asr_engine: configured.unwrap_or(builtin) })
}

pub(super) fn run(
    command: DepsCommand,
    json: bool,
    no_interactive: bool,
    yes: bool,
) -> Result<ExitCode> {
    match command {
        DepsCommand::List => {
            list_dependencies(json)?;
            Ok(ExitCode::SUCCESS)
        }
        DepsCommand::Install { all, .. } => {
            install_dependencies(
                if all { Selection::All } else { Selection::Needed },
                json,
                no_interactive,
                yes,
            )?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

/// Produit les contrôles de dépendances à partir du catalogue déclaratif.
///
/// Les dépendances `Required` et `Optional` sont les racines du diagnostic.
/// Les dépendances `Conditional` ne sont examinées que lorsqu'une racine
/// manquante nécessite réellement leur installation.
pub(crate) fn doctor_checks() -> Result<Vec<nemo_app::DoctorCheck>> {
    let Some(platform) = Platform::current() else {
        return Ok(vec![
            unsupported_dependency_target_check("plateforme inconnue"),
            asr_model_doctor_check()?,
        ]);
    };
    let architecture = Architecture::current();
    let context = ResolutionContext {
        platform,
        architecture,
        package_manager: detect_package_manager(platform),
    };
    let asr_context = configured_dependency_context()?;
    let root_specs = doctor_root_specs(asr_context).collect::<Vec<_>>();
    let root_ids = root_specs.iter().map(|spec| spec.id).collect::<HashSet<_>>();
    let mut checks = Vec::with_capacity(root_specs.len() + 1);
    let mut missing_roots = Vec::new();
    if !context.is_supported_release_target() {
        checks.push(unsupported_dependency_target_check(&format!("{platform:?}/{architecture:?}")));
    }

    for spec in root_specs {
        let importance = effective_importance(spec.id, asr_context).unwrap_or(spec.importance);
        let (check, available, should_resolve) =
            dependency_doctor_check(spec, platform, context, importance, None);
        if !available && should_resolve {
            match candidates_for(spec.id, context) {
                Ok(_) => missing_roots.push(spec),
                Err(error) => {
                    checks.push(no_compatible_source_check(
                        spec,
                        platform,
                        architecture,
                        importance,
                        error,
                    ));
                    continue;
                }
            }
        }
        checks.push(check);
    }

    // Les outils de compilation, téléchargeurs et gestionnaires de paquets
    // sont dérivés des prérequis des dépendances manquantes. Ils ne polluent
    // donc pas le diagnostic lorsqu'ils ne sont pas nécessaires.
    let mut prerequisites = HashMap::new();
    for root in missing_roots {
        let mut visiting = HashSet::new();
        if let Err(error) = collect_missing_prerequisites(
            root.id,
            context,
            effective_importance(root.id, asr_context).unwrap_or(root.importance)
                == Importance::Required,
            root.id.display_name(),
            &mut visiting,
            &mut prerequisites,
        ) {
            checks.push(nemo_app::DoctorCheck {
                name: format!("{}_resolution", root.id.as_str()),
                status: nemo_app::CheckStatus::Warning,
                detail: format!(
                    "impossible de résoudre les prérequis de {} : {error}",
                    root.id.display_name()
                ),
            });
        }
    }

    // Itération dans l'ordre du catalogue pour garder une sortie stable,
    // même si plusieurs fonctionnalités partagent le même prérequis.
    for spec in DEPENDENCY_CATALOG {
        if root_ids.contains(&spec.id) {
            continue;
        }
        let Some(requirement) = prerequisites.get(&spec.id) else {
            continue;
        };
        let required_by = requirement.required_by.join(", ");
        let parent_importance =
            if requirement.required { Importance::Required } else { Importance::Optional };
        let (check, _, _) =
            dependency_doctor_check(spec, platform, context, parent_importance, Some(&required_by));
        checks.push(check);
    }

    // Les modèles sont diagnostiqués séparément des dépendances système.
    checks.push(asr_model_doctor_check()?);
    Ok(checks)
}

fn doctor_root_specs(
    asr_context: DependencyContext,
) -> impl Iterator<Item = &'static DependencySpec> {
    DEPENDENCY_CATALOG.iter().filter(move |spec| {
        effective_importance(spec.id, asr_context)
            .is_some_and(|importance| importance != Importance::Conditional)
    })
}

#[derive(Default)]
struct PrerequisiteRequirement {
    required: bool,
    required_by: Vec<&'static str>,
}

fn no_compatible_source_check(
    spec: &'static DependencySpec,
    platform: Platform,
    architecture: Architecture,
    recommendation_importance: Importance,
    error: CatalogError,
) -> nemo_app::DoctorCheck {
    nemo_app::DoctorCheck {
        name: spec.id.as_str().to_owned(),
        status: if recommendation_importance == Importance::Optional {
            nemo_app::CheckStatus::OptionalMissing
        } else {
            nemo_app::CheckStatus::Warning
        },
        detail: match error {
            CatalogError::UnsupportedArchitecture => format!(
                "{} absent ; aucune installation automatisée n'est déclarée pour {platform:?}/{architecture:?}",
                spec.id.display_name()
            ),
            CatalogError::UnsupportedPlatform => format!(
                "{} absent ; le catalogue ne déclare aucune source pour {platform:?}",
                spec.id.display_name()
            ),
            CatalogError::DependencyNotFound => format!(
                "{} absent ; cette dépendance n'est plus enregistrée dans le catalogue",
                spec.id.display_name()
            ),
        },
    }
}

fn unsupported_dependency_target_check(target: &str) -> nemo_app::DoctorCheck {
    nemo_app::DoctorCheck {
        name: "dependency_target".to_owned(),
        status: nemo_app::CheckStatus::Warning,
        detail: format!(
            "la cible {target} n'est pas couverte par les installations automatisées de Nemo ; les outils déjà présents restent détectés, mais les dépendances absentes nécessitent une installation manuelle"
        ),
    }
}

fn collect_missing_prerequisites(
    dependency_id: DependencyId,
    context: ResolutionContext,
    required: bool,
    root_name: &'static str,
    visiting: &mut HashSet<DependencyId>,
    collected: &mut HashMap<DependencyId, PrerequisiteRequirement>,
) -> Result<()> {
    if !visiting.insert(dependency_id) {
        return Ok(());
    }

    let plan = resolve_plan(dependency_id, context)
        .with_context(|| format!("résolution de {}", dependency_id.display_name()))?;
    let Some(root_step) = plan.last() else {
        visiting.remove(&dependency_id);
        return Ok(());
    };
    // Seuls les prérequis du candidat effectivement retenu par le resolver
    // sont requis. Les autres gestionnaires de paquets restent des alternatives
    // visibles dans `nemo deps list`, pas des blocages de `nemo doctor`.
    for prerequisite_id in root_step.candidate.prerequisites {
        if dependency_available(*prerequisite_id) {
            continue;
        }
        let Some(prerequisite) = find_dependency(*prerequisite_id) else {
            continue;
        };
        let requirement = collected.entry(prerequisite.id).or_default();
        requirement.required |= required;
        if !requirement.required_by.contains(&root_name) {
            requirement.required_by.push(root_name);
        }
        collect_missing_prerequisites(
            prerequisite.id,
            context,
            required,
            root_name,
            visiting,
            collected,
        )?;
    }

    visiting.remove(&dependency_id);
    Ok(())
}

fn dependency_doctor_check(
    spec: &'static DependencySpec,
    platform: Platform,
    context: ResolutionContext,
    recommendation_importance: Importance,
    required_by: Option<&str>,
) -> (nemo_app::DoctorCheck, bool, bool) {
    let inspection = inspect_dependency_for_doctor(spec, platform);
    let (available, observation, inspection_error) = match inspection {
        Ok((available, observation)) => (available, observation, None),
        Err(error) => (false, String::new(), Some(error)),
    };
    let should_resolve = !available && inspection_error.is_none();

    let (status, detail) = if available {
        (
            nemo_app::CheckStatus::Ok,
            format!("{} disponible : {observation}", spec.id.display_name()),
        )
    } else if let Some(error) = inspection_error {
        (
            nemo_app::CheckStatus::Warning,
            format!("inspection de {} impossible : {error}", spec.id.display_name()),
        )
    } else {
        let status = if recommendation_importance == Importance::Optional {
            nemo_app::CheckStatus::OptionalMissing
        } else {
            nemo_app::CheckStatus::Warning
        };
        let required_label = match recommendation_importance {
            Importance::Required => format!("requise pour {}", spec.feature.display_name()),
            Importance::Optional => format!("optionnelle pour {}", spec.feature.display_name()),
            Importance::Conditional => "prérequis conditionnel".to_owned(),
        };
        let command = if recommendation_importance == Importance::Optional {
            "nemo deps install --all"
        } else {
            "nemo deps install --needed"
        };
        let relation = required_by
            .map(|name| format!(" ; nécessaire pour installer {name}"))
            .unwrap_or_default();
        let source_hint = selected_install_hint(spec.id, context)
            .map(|hint| format!(" ; résolution déclarée : {hint}"))
            .unwrap_or_default();
        let missing_label = format!("{} absent", spec.id.display_name());
        (
            status,
            format!(
                "{missing_label} ({required_label}){relation} ; lance `{command}`{source_hint}"
            ),
        )
    };

    (
        nemo_app::DoctorCheck { name: spec.id.as_str().to_owned(), status, detail },
        available,
        should_resolve,
    )
}

fn asr_model_doctor_check() -> Result<nemo_app::DoctorCheck> {
    let defaults = load_defaults(&defaults_config_path()?)?;
    let preferences =
        AsrPreferences::from_layers(&nemo_config::defaults().user_defaults, &defaults.values)
            .context("résolution des préférences ASR pour le diagnostic")?;
    let descriptor = artifact_for(preferences.default_engine, preferences.default_model)
        .context("artefact du modèle ASR par défaut absent du catalogue")?;
    let cache_root = nemo_config::user_cache_directory()?.join("models").join("asr");
    let path = match descriptor.resolve_path(&cache_root) {
        nemo_core::ResolvedModelArtifact::File { path, .. }
        | nemo_core::ResolvedModelArtifact::Directory { path, .. } => path,
    };
    let legacy_note = defaults
        .values
        .get("asr.legacy_model_reference")
        .map(|_| "; une ancienne référence de chemin est conservée mais inactive")
        .unwrap_or_default();
    let detail = match descriptor.validate_local_structure(&cache_root) {
        Ok(()) => format!(
            "{} / {} présent structurellement dans {} ; provenance et intégrité cryptographique non vérifiées tant que le manifeste n'est pas qualifié{legacy_note}",
            preferences.default_engine,
            preferences.default_model,
            path.display(),
        ),
        Err(error) => format!(
            "modèle par défaut {} / {} absent ou invalide : {error} ; le téléchargement reste désactivé tant que le manifeste complet n'est pas qualifié. Consulte `nemo config asr model show {}`{legacy_note}",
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

fn inspect_dependency_for_doctor(
    spec: &'static DependencySpec,
    _platform: Platform,
) -> std::result::Result<(bool, String), String> {
    let available = dependency_available(spec.id);
    Ok((available, spec.id.display_name().to_owned()))
}

fn selected_install_hint(id: DependencyId, context: ResolutionContext) -> Option<String> {
    let plan = resolve_plan(id, context).ok()?;
    let candidate = plan.last()?.candidate;
    Some(match candidate.source {
        InstallSource::Package(source) => {
            format!("paquet `{}` via {:?}", source.package_id, source.manager)
        }
        InstallSource::GithubRelease(source) => {
            format!("publication GitHub {}@{}", source.repository, source.pinned_tag)
        }
        InstallSource::Build(source) => {
            format!("compilation de {}@{}", source.repository, source.pinned_tag)
        }
        InstallSource::ModelDownload(source) => {
            format!("téléchargement {}@{} avec SHA-256", source.filename, source.revision)
        }
        InstallSource::UserProvided { reason } => reason.to_owned(),
    })
}

fn dependency_is_relevant(
    target: DependencyId,
    context: ResolutionContext,
    asr_context: DependencyContext,
) -> bool {
    if effective_importance(target, asr_context)
        .is_some_and(|importance| importance != Importance::Conditional)
    {
        return true;
    }
    DEPENDENCY_CATALOG
        .iter()
        .filter(|spec| {
            effective_importance(spec.id, asr_context)
                .is_some_and(|importance| importance != Importance::Conditional)
        })
        .any(|root| {
            resolve_plan(root.id, context)
                .is_ok_and(|plan| plan.iter().any(|step| step.dependency.id == target))
        })
}

fn candidate_supported_in_context(
    candidate: &nemo_deps::ResolutionCandidate,
    context: ResolutionContext,
) -> bool {
    match candidate.source {
        InstallSource::Package(source) => {
            source.platform == context.platform && Some(source.manager) == context.package_manager
        }
        source => source.supported_on(context.platform),
    }
}

fn list_dependencies(json: bool) -> Result<()> {
    let asr_context = configured_dependency_context()?;
    let platform = Platform::current();
    let context = platform.map(|platform| ResolutionContext {
        platform,
        architecture: Architecture::current(),
        package_manager: detect_package_manager(platform),
    });
    let target_supported = context.is_some_and(|context| context.is_supported_release_target());
    let rows = DEPENDENCY_CATALOG
        .iter()
        .map(|spec| {
            let relevant = context.is_none_or(|context| dependency_is_relevant(spec.id, context, asr_context));
            let detected = relevant && dependency_available(spec.id);
            let executable = platform
                .and_then(|platform| spec.verification.primary_executable_on(platform))
                .or_else(|| spec.verification.primary_executable())
                .unwrap_or("fichier modèle");
            let effective_role = effective_importance(spec.id, asr_context).unwrap_or(spec.importance);
            let importance = match effective_role {
                Importance::Required => "requise par fonctionnalité",
                Importance::Optional => "optionnelle",
                Importance::Conditional => "prérequis conditionnel",
            };
            let sources = spec
                .candidates
                .iter()
                .filter(|candidate| {
                    relevant
                        && context.is_none_or(|context| {
                            candidate_supported_in_context(candidate, context)
                        })
                })
                .map(|candidate| match candidate.source {
                    InstallSource::Package(source) => {
                        format!("{:?}: {}", source.manager, source.package_id)
                    }
                    InstallSource::Build(source) => {
                        format!("compilation {}@{}", source.repository, source.pinned_tag)
                    }
                    InstallSource::GithubRelease(source) => format!(
                        "GitHub {}@{} ({})",
                        source.repository, source.pinned_tag, source.asset_name
                    ),
                    InstallSource::ModelDownload(source) => format!(
                        "téléchargement {}@{} / {} (SHA-256 vérifié)",
                        source.repository, source.revision, source.filename
                    ),
                    InstallSource::UserProvided { reason } => format!("manuel: {reason}"),
                })
                .collect::<Vec<_>>()
                .join(" · ");
            serde_json::json!({
                "id": spec.id.as_str(),
                "name": spec.id.display_name(),
                "feature": spec.feature,
                "importance": importance,
                "status": if detected { "installée" } else if !target_supported { "cible non supportée" } else if !relevant { "non applicable" } else { "absente" },
                "executable": executable,
                "sources": sources,
                "supported_on_current_platform": target_supported && relevant,
            })
        })
        .collect::<Vec<_>>();
    if json {
        emit(true, &serde_json::json!({ "dependencies": rows }))?;
        return Ok(());
    }

    let mut model = PresentationModel::with_title("Dépendances externes de Nemo");
    let mut table = PresentationTable::new(["Dépendance", "Fonction", "Statut", "Résolution"]);
    for row in &rows {
        table.add_row([
            row["name"].as_str().unwrap_or_default().to_owned(),
            row["feature"].as_str().unwrap_or_default().to_owned(),
            row["status"].as_str().unwrap_or_default().to_owned(),
            row["sources"].as_str().unwrap_or_default().to_owned(),
        ]);
    }
    model.add_table(table);
    model.add_paragraph("Installe les dépendances requises avec `nemo deps install --needed`, ou ajoute les optionnelles avec `nemo deps install --all`.");
    emit_presentation(false, &model)
}

fn install_dependencies(
    selection: Selection,
    json: bool,
    no_interactive: bool,
    yes: bool,
) -> Result<()> {
    let asr_context = configured_dependency_context()?;
    let platform = Platform::current().context("plateforme non prise en charge par Nemo deps")?;
    let architecture = Architecture::current();
    let manager = detect_package_manager(platform);
    let context = ResolutionContext { platform, architecture, package_manager: manager };
    if !context.is_supported_release_target() {
        bail!("cible non prise en charge par les archives Nemo : {platform:?}/{architecture:?}");
    }
    let include_optional = selection == Selection::All;
    let selected_specs = DEPENDENCY_CATALOG
        .iter()
        .filter(|spec| {
            match effective_importance(spec.id, asr_context).unwrap_or(spec.importance) {
                Importance::Required => true,
                Importance::Optional => include_optional,
                Importance::Conditional => false,
            }
        })
        .collect::<Vec<_>>();

    let whisper_selected = selected_specs.iter().any(|spec| spec.id == DependencyId::WhisperCli);
    let whisper_build = whisper_selected.then(|| whisper_build_source(platform)).transpose()?;
    let whisper_prerequisites = if whisper_selected {
        resolve_plan(DependencyId::WhisperCli, context)
            .context("résolution des prérequis de whisper-cli")?
            .into_iter()
            .filter(|step| step.dependency.id != DependencyId::WhisperCli)
            .map(|step| step.dependency.id)
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let whisper_available = whisper_selected && dependency_available(DependencyId::WhisperCli);
    let mut package_plan = Vec::new();
    let mut github_release_plan = Vec::new();
    let mut manual = Vec::new();
    let mut install_whisper_cli = false;
    for spec in &selected_specs {
        let plan = resolve_plan(spec.id, context)
            .with_context(|| format!("résolution de {}", spec.id.display_name()))?;
        for step in plan {
            let dependency = step.dependency;
            if (whisper_available && whisper_prerequisites.contains(&dependency.id))
                || dependency_available(dependency.id)
            {
                continue;
            }
            match step.candidate.source {
                InstallSource::Package(package)
                    if step.candidate.capability == ResolutionCapability::NemoInstallable =>
                {
                    if !package_plan
                        .iter()
                        .any(|planned: &PlannedPackage| planned.package == package)
                    {
                        package_plan.push(PlannedPackage { spec: dependency, package });
                    }
                }
                InstallSource::Build(_) if dependency.id == DependencyId::WhisperCli => {
                    install_whisper_cli = true;
                }
                InstallSource::Package(package) => manual.push(format!(
                    "{} : installer le paquet {} avec {:?}",
                    dependency.id.display_name(),
                    package.package_id,
                    package.manager
                )),
                InstallSource::Build(source) => manual.push(format!(
                    "{} : compiler {}@{} manuellement",
                    dependency.id.display_name(),
                    source.repository,
                    source.pinned_tag
                )),
                InstallSource::GithubRelease(source)
                    if step.candidate.capability == ResolutionCapability::NemoInstallable =>
                {
                    if !github_release_plan
                        .iter()
                        .any(|planned: &PlannedGithubRelease| planned.spec.id == dependency.id)
                    {
                        github_release_plan.push(PlannedGithubRelease { spec: dependency, source });
                    }
                }
                InstallSource::GithubRelease(source) => manual.push(format!(
                    "{} : installer {}@{} manuellement",
                    dependency.id.display_name(),
                    source.repository,
                    source.pinned_tag
                )),
                InstallSource::ModelDownload(source) => manual.push(format!(
                    "{} : télécharger {} manuellement",
                    dependency.id.display_name(),
                    source.filename
                )),
                InstallSource::UserProvided { reason } => {
                    manual.push(format!("{} : {reason}", dependency.id.display_name()))
                }
            }
        }
    }
    if manager.is_none() {
        let mut missing_manager_ids = Vec::new();
        for spec in selected_specs.iter().filter(|spec| !dependency_available(spec.id)) {
            for candidate in spec.candidates {
                let InstallSource::Package(source) = candidate.source else {
                    continue;
                };
                if source.platform != platform {
                    continue;
                }
                let Some(manager_id) = source.manager.dependency_id() else {
                    continue;
                };
                if !dependency_available(manager_id) && !missing_manager_ids.contains(&manager_id) {
                    missing_manager_ids.push(manager_id);
                }
            }
        }
        for manager_id in missing_manager_ids {
            if let Some(reason) = find_dependency(manager_id).and_then(|spec| {
                spec.candidates.iter().find_map(|candidate| match candidate.source {
                    InstallSource::UserProvided { reason } => Some(reason),
                    _ => None,
                })
            }) {
                manual.push(format!("{} : {reason}", manager_id.display_name()));
            }
        }
    }
    let can_build_whisper = whisper_prerequisites.iter().all(|id| {
        dependency_available(*id) || package_plan.iter().any(|planned| planned.spec.id == *id)
    });
    if install_whisper_cli && !can_build_whisper {
        install_whisper_cli = false;
        let missing_prerequisites = whisper_prerequisites
            .iter()
            .filter(|id| {
                !dependency_available(**id)
                    && !package_plan.iter().any(|planned| planned.spec.id == **id)
            })
            .filter_map(|id| find_dependency(*id))
            .map(|spec| spec.id.display_name())
            .collect::<Vec<_>>();
        let missing_label = if missing_prerequisites.is_empty() {
            "les prérequis de compilation déclarés".to_owned()
        } else {
            missing_prerequisites.join(", ")
        };
        manual.push(format!(
            "{} : prérequis manquants ({missing_label}) ; installe-les puis relance `nemo deps install --needed`",
            DependencyId::WhisperCli.display_name()
        ));
    }
    let mut seen_manual = HashSet::new();
    manual.retain(|item| seen_manual.insert(item.clone()));

    let mut actions = package_plan
        .iter()
        .map(|planned| {
            format!(
                "installer {} via {:?} ({})",
                planned.spec.id.display_name(),
                planned.package.manager,
                planned.package.package_id
            )
        })
        .collect::<Vec<_>>();
    actions.extend(github_release_plan.iter().map(|planned| {
        format!(
            "installer {} depuis {}@{} ({})",
            planned.spec.id.display_name(),
            planned.source.repository,
            planned.source.pinned_tag,
            planned.source.asset_name
        )
    }));
    if install_whisper_cli {
        let source =
            whisper_build.as_ref().context("source de compilation whisper.cpp non résolue")?;
        actions.push(format!("compiler {}@{}", source.repository, source.pinned_tag));
    }

    let plan_data = serde_json::json!({
        "selection": if include_optional { "all" } else { "needed" },
        "platform": platform,
        "architecture": architecture,
        "package_manager": manager,
        "actions": &actions,
        "manual_or_unavailable": &manual,
    });
    let mut plan_view = presentation_from_data("Plan d'installation des dépendances", &plan_data)?;
    if actions.is_empty() {
        plan_view
            .add_paragraph("Aucune installation automatique n'est nécessaire sur cette machine.");
    } else {
        let mut table = PresentationTable::new(["Étape"]);
        for action in &actions {
            table.add_row([action.clone()]);
        }
        plan_view.add_table(table);
    }
    if !manual.is_empty() {
        plan_view.add_paragraph(format!(
            "À installer ou vérifier manuellement : {}.",
            manual.join(", ")
        ));
    }
    if install_whisper_cli && !dependency_available(DependencyId::CPlusPlus) {
        plan_view.add_paragraph("La compilation de whisper.cpp exige un compilateur C++ : installe Xcode Command Line Tools sur macOS ou les outils C++ de Visual Studio sur Windows.");
    }
    emit_presentation(json, &plan_view)?;

    if actions.is_empty() {
        if !manual.is_empty() {
            bail!(
                "aucune dépendance restante n'est installable automatiquement ; consulte `nemo deps list`"
            );
        }
        return Ok(());
    }
    if !yes {
        if no_interactive || json || !std::io::stdin().is_terminal() {
            bail!("confirmation requise : relance avec --yes après avoir vérifié le plan");
        }
        super::output::write_stdout(format_args!("Continuer l'installation ? [o/N] "), false)
            .context("écriture de la demande de confirmation")?;
        let mut answer = String::new();
        let waiting = nemo_notify::awaiting_input("Continuer l'installation ?");
        std::io::stdin().read_line(&mut answer).context("lecture de la confirmation")?;
        drop(waiting);
        if !matches!(answer.trim(), "o" | "O" | "oui" | "Oui" | "OUI") {
            crate::nemo_println!("Installation annulée.");
            return Ok(());
        }
    }

    if !package_plan.is_empty() {
        run_package_install(
            manager.context("aucun gestionnaire de paquets détecté")?,
            &package_plan,
        )?;
        if platform == Platform::Windows {
            let selection_flag = if include_optional { "--all" } else { "--needed" };
            bail!(
                "les paquets Winget ont été installés. Ouvre un nouveau terminal pour actualiser PATH, puis relance `nemo deps install {selection_flag}`."
            );
        }
    }
    for planned in &github_release_plan {
        install_github_release_binary(planned.source)?;
    }
    if install_whisper_cli {
        for id in &whisper_prerequisites {
            if !dependency_available(*id) {
                bail!(
                    "impossible de compiler whisper.cpp : {} absent. Installe ce prérequis puis relance `nemo deps install --needed`.",
                    id.display_name()
                );
            }
        }
        let source =
            whisper_build.as_ref().context("source de compilation whisper.cpp non résolue")?;
        install_whisper(platform, source)?;
    }

    let mut remaining = Vec::new();
    for spec in selected_specs.iter().filter(|spec| {
        effective_importance(spec.id, asr_context).unwrap_or(spec.importance)
            == Importance::Required
    }) {
        if !dependency_available(spec.id) {
            remaining.push(spec.id.display_name());
        }
    }
    if !remaining.is_empty() {
        bail!(
            "installation partielle ; dépendances encore absentes : {}. Consulte `nemo deps list`.",
            remaining.join(", ")
        );
    }
    Ok(())
}

fn detect_package_manager(platform: Platform) -> Option<PackageManager> {
    match platform {
        Platform::Linux => {
            let os_release = std::fs::read_to_string("/etc/os-release").ok()?;
            let manager = PackageManager::from_linux_os_release(&os_release)?;
            program_available(manager.program_name()).then_some(manager)
        }
        Platform::Macos => {
            dependency_available(DependencyId::Homebrew).then_some(PackageManager::Homebrew)
        }
        Platform::Windows => {
            dependency_available(DependencyId::Winget).then_some(PackageManager::Winget)
        }
    }
}

fn whisper_build_source(platform: Platform) -> Result<BuildSource> {
    find_dependency(DependencyId::WhisperCli)
        .context("whisper-cli absent du catalogue")?
        .candidates
        .iter()
        .find_map(|candidate| match candidate.source {
            InstallSource::Build(source) if source.platform == platform => Some(source),
            _ => None,
        })
        .with_context(|| {
            format!("source de compilation whisper-cli absente du catalogue pour {platform:?}")
        })
}

fn dependency_available(id: DependencyId) -> bool {
    let Some(spec) = find_dependency(id) else {
        return false;
    };
    match spec.verification {
        VerificationProbe::Executable { name } => {
            program_available_os(OsStr::new(name), spec.verification_args)
        }
        VerificationProbe::AnyExecutable { names } => {
            names.iter().any(|name| program_available_os(OsStr::new(name), spec.verification_args))
        }
        VerificationProbe::AllExecutables { names } => {
            names.iter().all(|name| program_available_os(OsStr::new(name), spec.verification_args))
        }
        VerificationProbe::CppCompiler { linux_names, macos_name } => match Platform::current() {
            Some(Platform::Macos) => macos_toolchain_program(macos_name).is_some_and(|program| {
                program_available_os(program.as_os_str(), spec.verification_args)
            }),
            Some(Platform::Windows) => visual_studio_cpp_available(),
            Some(Platform::Linux) => linux_names
                .iter()
                .any(|program| program_available_os(OsStr::new(program), spec.verification_args)),
            None => false,
        },
        VerificationProbe::NativeBuildTool { unix_name } => {
            make_available(unix_name, spec.verification_args)
        }
        VerificationProbe::HttpDownloader { unix_names, windows_program, windows_arguments } => {
            if Platform::current() == Some(Platform::Windows) {
                program_available_os(OsStr::new(windows_program), windows_arguments)
            } else {
                unix_names.iter().any(|program| {
                    program_available_os(OsStr::new(program), spec.verification_args)
                })
            }
        }
        VerificationProbe::WhisperCli { .. } => whisper_cli_program()
            .is_some_and(|program| program_available_os(&program, spec.verification_args)),
        VerificationProbe::FasterWhisperWorker { .. } => faster_whisper_worker_program()
            .is_some_and(|program| faster_whisper_worker_is_healthy(&program)),
    }
}

fn whisper_cli_program() -> Option<OsString> {
    let spec = find_dependency(DependencyId::WhisperCli)?;
    let VerificationProbe::WhisperCli { name, override_env, search_sibling, .. } =
        spec.verification
    else {
        return None;
    };
    if let Some(override_path) = std::env::var_os(override_env).filter(|path| !path.is_empty()) {
        return Some(override_path);
    }
    if search_sibling {
        if let Some(path) = whisper_sibling_path()
            .filter(|path| program_available_os(path.as_os_str(), spec.verification_args))
        {
            return Some(path.into_os_string());
        }
    }
    program_available_os(OsStr::new(name), spec.verification_args).then(|| OsString::from(name))
}

fn faster_whisper_worker_program() -> Option<OsString> {
    let spec = find_dependency(DependencyId::NemoFasterWhisperWorker)?;
    let VerificationProbe::FasterWhisperWorker { name, .. } = spec.verification else {
        return None;
    };

    nemo_asr::discover_faster_whisper_worker().or_else(|| {
        program_available_os(OsStr::new(name), spec.verification_args).then(|| OsString::from(name))
    })
}

fn worker_command_json(program: &OsStr, arguments: &[&str]) -> Option<serde_json::Value> {
    let output = ProcessCommand::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

fn normalize_worker_architecture(architecture: &str) -> &str {
    match architecture {
        "aarch64" | "arm64" => "arm64",
        "amd64" | "x86_64" => "x86_64",
        other => other,
    }
}

fn worker_runtime_is_compatible(
    capabilities: &serde_json::Value,
    diagnostics: &serde_json::Value,
) -> bool {
    let target_matches = capabilities.get("target").is_some_and(|target| {
        let operating_system_matches =
            target.get("os").and_then(serde_json::Value::as_str) == Some(std::env::consts::OS);
        let architecture_matches = target
            .get("architecture")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|architecture| {
                normalize_worker_architecture(architecture)
                    == normalize_worker_architecture(std::env::consts::ARCH)
            });
        let libc_matches = !cfg!(target_os = "linux")
            || target.get("libc").and_then(serde_json::Value::as_str) == Some("glibc");
        operating_system_matches && architecture_matches && libc_matches
    });
    let version_is_present = capabilities
        .get("worker_version")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|version| !version.trim().is_empty());
    let capabilities_are_valid = capabilities.get("component").and_then(serde_json::Value::as_str)
        == Some("nemo-faster-whisper-worker")
        && capabilities.get("manifest_schema_version").and_then(serde_json::Value::as_u64)
            == Some(1)
        && capabilities
            .get("supported_protocol_versions")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|versions| versions.iter().any(|version| version.as_u64() == Some(1)))
        && version_is_present
        && target_matches;
    if !capabilities_are_valid
        || diagnostics.get("ok").and_then(serde_json::Value::as_bool) != Some(true)
    {
        return false;
    }
    if diagnostics.get("capabilities") != Some(capabilities) {
        return false;
    }
    let Some(imports) = diagnostics.get("imports").and_then(serde_json::Value::as_object) else {
        return false;
    };
    ["faster_whisper", "ctranslate2", "av", "orjson", "pydantic"].iter().all(|name| {
        imports.get(*name).is_some_and(|status| {
            status.get("ok").and_then(serde_json::Value::as_bool) == Some(true)
        })
    })
}

fn faster_whisper_worker_is_healthy(program: &OsStr) -> bool {
    let version = ProcessCommand::new(program).arg("--version").stdin(Stdio::null()).output();
    let Ok(version) = version else {
        return false;
    };
    if !version.status.success() {
        return false;
    }
    let version_text = String::from_utf8_lossy(&version.stdout);
    let Some(version_line) =
        version_text.lines().next().map(str::trim).filter(|line| !line.is_empty())
    else {
        return false;
    };
    let Some(capabilities) = worker_command_json(program, &["--capabilities", "--json"]) else {
        return false;
    };
    if capabilities.get("worker_version").and_then(serde_json::Value::as_str) != Some(version_line)
    {
        return false;
    }
    let Some(diagnostics) = worker_command_json(program, &["--diagnostics", "--json"]) else {
        return false;
    };
    worker_runtime_is_compatible(&capabilities, &diagnostics)
}
fn whisper_sibling_path() -> Option<PathBuf> {
    let spec = find_dependency(DependencyId::WhisperCli)?;
    let VerificationProbe::WhisperCli { name, user_bin_directories, .. } = spec.verification else {
        return None;
    };
    let executable = std::env::current_exe().ok()?;
    let filename = if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() };
    let sibling = executable.parent()?.join(&filename);
    if regular_nonempty_file(&sibling).unwrap_or(false) {
        return Some(sibling);
    }
    if !cfg!(windows) {
        let mut user_bin = PathBuf::from(std::env::var_os("HOME")?);
        for directory in user_bin_directories {
            user_bin.push(directory);
        }
        user_bin.push(filename);
        if regular_nonempty_file(&user_bin).unwrap_or(false) {
            return Some(user_bin);
        }
    }
    None
}

fn regular_nonempty_file(path: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            Ok(metadata.is_file() && !metadata.file_type().is_symlink() && metadata.len() > 0)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("inspection de {}", path.display())),
    }
}

fn program_available(program: &str) -> bool {
    let arguments =
        find_executable(program).map(|spec| spec.verification_args).unwrap_or(&["--version"]);
    program_available_os(OsStr::new(program), arguments)
}

fn program_available_os(program: &OsStr, arguments: &[&str]) -> bool {
    ProcessCommand::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn make_available(program: &str, arguments: &[&str]) -> bool {
    match Platform::current() {
        Some(Platform::Windows) => visual_studio_cpp_available(),
        Some(Platform::Macos) => macos_toolchain_program(program).is_some_and(|program| {
            // macOS ships BSD make with the Xcode Command Line Tools; GNU's
            // --version is not supported by BSD make, so try both interfaces.
            program_available_os(program.as_os_str(), arguments)
                || program_available_os(program.as_os_str(), &["-V", ".MAKE.VERSION"])
        }),
        Some(Platform::Linux) => program_available_os(OsStr::new(program), arguments),
        None => false,
    }
}

fn macos_toolchain_program(program: &str) -> Option<PathBuf> {
    let developer_directory = std::env::var_os("DEVELOPER_DIR")
        .map(PathBuf::from)
        .filter(|directory| directory.is_dir())
        .or_else(|| {
            let output = ProcessCommand::new("xcode-select")
                .arg("-p")
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()?;
            if !output.status.success() {
                return None;
            }
            let selected = String::from_utf8(output.stdout).ok()?;
            let selected = PathBuf::from(selected.trim());
            selected.is_dir().then_some(selected)
        })?;
    let candidate = developer_directory.join("usr").join("bin").join(program);
    std::fs::metadata(&candidate).ok().filter(|metadata| metadata.is_file()).map(|_| candidate)
}

fn visual_studio_cpp_available() -> bool {
    let Some(program_files) = std::env::var_os("ProgramFiles(x86)") else {
        return false;
    };
    let vswhere = PathBuf::from(program_files)
        .join("Microsoft Visual Studio")
        .join("Installer")
        .join("vswhere.exe");
    ProcessCommand::new(&vswhere)
        .args([
            "-latest",
            "-products",
            "*",
            "-requires",
            "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
            "-property",
            "installationPath",
        ])
        .output()
        .is_ok_and(|output| output.status.success() && !output.stdout.is_empty())
}

fn install_github_release_binary(source: GithubReleaseSource) -> Result<()> {
    let platform = Platform::current().context("plateforme inconnue pour l'installation GitHub")?;
    if platform != source.platform || platform != Platform::Linux {
        bail!(
            "l'installation automatisée de cette archive GitHub n'est pas implémentée pour {platform:?}"
        );
    }
    let script =
        support_script("install-github-release-binary.sh", "install-github-release-binary.sh")?;
    let status = ProcessCommand::new("sh")
        .arg(&script)
        .args([
            source.repository,
            source.pinned_tag,
            source.asset_name,
            source.archive_binary_path,
            source.binary_name,
        ])
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .context("exécution de l'installation depuis une release GitHub")?;
    if !status.success() {
        bail!("installation de {} depuis GitHub échouée ({status})", source.binary_name);
    }

    let user_binary = user_local_bin_directory()?.join(source.binary_name);
    if !program_available_os(OsStr::new(source.binary_name), &["--version"])
        && !program_available_os(user_binary.as_os_str(), &["--version"])
    {
        bail!(
            "{} a été installé dans {} mais n'a pas passé sa vérification --version",
            source.binary_name,
            user_binary.display()
        );
    }
    Ok(())
}

fn user_local_bin_directory() -> Result<PathBuf> {
    Ok(PathBuf::from(std::env::var_os("HOME").context("HOME n'est pas défini")?)
        .join(".local")
        .join("bin"))
}

fn run_package_install(manager: PackageManager, packages: &[PlannedPackage]) -> Result<()> {
    let ids = packages.iter().map(|planned| planned.package.package_id).collect::<Vec<_>>();
    let status = match manager {
        PackageManager::Apt => {
            let update = run_privileged(manager.program_name(), &["update"])?;
            if !update.success() {
                bail!("apt-get update a échoué ({update})");
            }
            let mut args = vec!["install", "-y"];
            args.extend(ids.iter().copied());
            run_privileged(manager.program_name(), &args)?
        }
        PackageManager::Dnf => {
            let mut args = vec!["install", "-y"];
            args.extend(ids.iter().copied());
            run_privileged(manager.program_name(), &args)?
        }
        PackageManager::Pacman => {
            let mut args = vec!["-S", "--needed", "--noconfirm"];
            args.extend(ids.iter().copied());
            run_privileged(manager.program_name(), &args)?
        }
        PackageManager::Homebrew => {
            let mut args = vec!["install"];
            args.extend(ids.iter().copied());
            run_process(manager.program_name(), &args)?
        }
        PackageManager::Winget => {
            for id in ids {
                let status = run_process(manager.program_name(), &winget_install_arguments(id))?;
                if !status.success() {
                    bail!("Winget a échoué pour le paquet {id} ({status})");
                }
            }
            return Ok(());
        }
    };
    if !status.success() {
        bail!("le gestionnaire de paquets {manager:?} a échoué ({status})");
    }
    Ok(())
}

fn winget_install_arguments(package_id: &str) -> [&str; 9] {
    [
        "install",
        "--id",
        package_id,
        "--exact",
        "--source",
        "winget",
        "--accept-source-agreements",
        "--accept-package-agreements",
        "--no-upgrade",
    ]
}

fn run_privileged(program: &str, args: &[&str]) -> Result<std::process::ExitStatus> {
    if is_unix_root() {
        return run_process(program, args);
    }
    if !program_available("sudo") {
        bail!(
            "{program} nécessite les droits administrateur ; relance Nemo avec un compte autorisé ou installe les paquets manuellement"
        );
    }
    let mut sudo_args = Vec::with_capacity(args.len() + 1);
    sudo_args.push(program);
    sudo_args.extend_from_slice(args);
    run_process("sudo", &sudo_args)
}

fn is_unix_root() -> bool {
    if cfg!(windows) {
        return false;
    }
    ProcessCommand::new("id")
        .arg("-u")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|output| {
            output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "0"
        })
}

fn run_process(program: &str, args: &[&str]) -> Result<std::process::ExitStatus> {
    ProcessCommand::new(program)
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .with_context(|| format!("exécution de {program}"))
}

fn install_whisper(platform: Platform, source: &BuildSource) -> Result<()> {
    let script = support_script("install-whisper.cpp.sh", "install-whisper.ps1")?;
    let binary_path = preferred_whisper_cli_path(platform)?;
    let status = match platform {
        Platform::Windows => ProcessCommand::new("powershell.exe")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                script.to_str().context("chemin du script PowerShell non UTF-8")?,
                "-BinaryPath",
                binary_path.to_str().context("chemin de whisper-cli non UTF-8")?,
                "-Version",
                source.pinned_tag,
                "-Repository",
                source.repository,
                "-BuildTarget",
                source.build_target,
            ])
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
            .context("exécution du script d'installation Whisper PowerShell")?,
        Platform::Linux | Platform::Macos => ProcessCommand::new("sh")
            .arg(&script)
            .env("NEMO_WHISPER_CPP_VERSION", source.pinned_tag)
            .env("NEMO_WHISPER_CPP_REPOSITORY", source.repository)
            .env("NEMO_WHISPER_BUILD_TARGET", source.build_target)
            .env("NEMO_WHISPER_CLI_BIN", &binary_path)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
            .context("exécution du script d'installation Whisper")?,
    };
    if !status.success() || !dependency_available(DependencyId::WhisperCli) {
        bail!(
            "installation de whisper.cpp échouée ; consulte les messages du compilateur et relance `nemo doctor`"
        );
    }
    Ok(())
}

fn preferred_whisper_cli_path(platform: Platform) -> Result<PathBuf> {
    let spec =
        find_dependency(DependencyId::WhisperCli).context("whisper-cli absent du catalogue")?;
    let VerificationProbe::WhisperCli { name, override_env, user_bin_directories, .. } =
        spec.verification
    else {
        bail!("contrat de vérification whisper-cli invalide dans le catalogue");
    };
    if let Some(configured) = std::env::var_os(override_env).filter(|path| !path.is_empty()) {
        let path = PathBuf::from(configured);
        if path.as_os_str().is_empty()
            || path.file_name().is_none()
            || path.parent().is_none_or(|parent| parent.as_os_str().is_empty())
        {
            bail!("{override_env} doit désigner un chemin de fichier avec son répertoire");
        }
        return Ok(path);
    }
    let filename =
        if platform == Platform::Windows { format!("{name}.exe") } else { name.to_owned() };
    match platform {
        Platform::Windows => std::env::current_exe()
            .context("résolution du binaire Nemo en cours d'exécution")?
            .parent()
            .map(|directory| directory.join(&filename))
            .context("répertoire du binaire Nemo absent"),
        Platform::Linux | Platform::Macos => {
            let mut path =
                PathBuf::from(std::env::var_os("HOME").context("HOME n'est pas défini")?);
            for directory in user_bin_directories {
                path.push(directory);
            }
            Ok(path.join(filename))
        }
    }
}

fn support_script(unix_name: &str, windows_name: &str) -> Result<PathBuf> {
    let filename = if cfg!(windows) { windows_name } else { unix_name };
    if let Some(directories) = directories::ProjectDirs::from("org", "Nemo", "Nemo") {
        let installed = directories.data_dir().join("dependency-scripts").join(filename);
        if installed.is_file() && !is_symlink(&installed)? {
            return Ok(installed);
        }
    }
    let source_tree = PathBuf::from("scripts").join(filename);
    if source_tree.is_file() && !is_symlink(&source_tree)? {
        return Ok(source_tree);
    }
    bail!("script de dépendance absent ({filename}); réinstalle Nemo depuis une archive officielle")
}

fn is_symlink(path: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(metadata.file_type().is_symlink()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("inspection de {}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winget_install_does_not_attempt_to_upgrade_existing_packages() {
        let arguments = winget_install_arguments("Kitware.CMake");
        assert_eq!(arguments[0], "install");
        assert_eq!(arguments[2], "Kitware.CMake");
        assert!(arguments.contains(&"--no-upgrade"));
    }

    #[test]
    fn executable_lookup_uses_catalogue_verification_metadata() {
        assert_eq!(find_executable("git").map(|spec| spec.id), Some(DependencyId::Git));
        assert_eq!(find_executable("pdfimages").map(|spec| spec.id), Some(DependencyId::Poppler));
        assert_eq!(find_executable("pdftoppm").map(|spec| spec.id), Some(DependencyId::Poppler));
        assert_eq!(
            find_executable("whisper-cli").map(|spec| spec.id),
            Some(DependencyId::WhisperCli)
        );
        assert_eq!(find_executable("missing-tool").map(|spec| spec.id), None);
    }

    #[test]
    fn conditional_dependencies_follow_the_selected_resolution_plan() {
        let context = |platform, architecture, package_manager| ResolutionContext {
            platform,
            architecture,
            package_manager,
        };
        let apt = context(Platform::Linux, Architecture::X86_64, Some(PackageManager::Apt));
        let dnf = context(Platform::Linux, Architecture::X86_64, Some(PackageManager::Dnf));
        let arch = context(Platform::Linux, Architecture::X86_64, Some(PackageManager::Pacman));
        let macos = context(Platform::Macos, Architecture::Aarch64, Some(PackageManager::Homebrew));
        let windows =
            context(Platform::Windows, Architecture::X86_64, Some(PackageManager::Winget));
        let asr_context = DependencyContext { default_asr_engine: AsrEngineId::WhisperCpp };

        assert!(dependency_is_relevant(DependencyId::Homebrew, macos, asr_context));
        assert!(!dependency_is_relevant(DependencyId::Homebrew, windows, asr_context));
        assert!(dependency_is_relevant(DependencyId::Winget, windows, asr_context));
        assert!(!dependency_is_relevant(DependencyId::Winget, macos, asr_context));
        assert!(dependency_is_relevant(DependencyId::Git, apt, asr_context));
        assert!(dependency_is_relevant(DependencyId::Git, macos, asr_context));
        assert!(dependency_is_relevant(DependencyId::Git, windows, asr_context));
        assert!(dependency_is_relevant(DependencyId::Make, apt, asr_context));
        assert!(dependency_is_relevant(DependencyId::Make, macos, asr_context));
        assert!(!dependency_is_relevant(DependencyId::Make, windows, asr_context));

        // Typst est installé depuis l'archive officielle sur APT/DNF : tar et
        // xz sont donc conditionnels sur ces distributions, mais pas sur Arch,
        // où le candidat Pacman installe directement Typst.
        assert!(dependency_is_relevant(DependencyId::Tar, apt, asr_context));
        assert!(dependency_is_relevant(DependencyId::Xz, apt, asr_context));
        assert!(dependency_is_relevant(DependencyId::Tar, dnf, asr_context));
        assert!(dependency_is_relevant(DependencyId::Xz, dnf, asr_context));
        assert!(!dependency_is_relevant(DependencyId::Tar, arch, asr_context));
        assert!(!dependency_is_relevant(DependencyId::Xz, arch, asr_context));
    }

    #[test]
    fn doctor_roots_are_driven_by_catalogue_importance_and_selected_engine() {
        let faster_whisper = DependencyContext { default_asr_engine: AsrEngineId::FasterWhisper };
        let roots = doctor_root_specs(faster_whisper).collect::<Vec<_>>();
        assert!(!roots.is_empty());
        assert!(roots.iter().all(|spec| {
            effective_importance(spec.id, faster_whisper)
                .is_some_and(|importance| importance != Importance::Conditional)
        }));
        assert!(roots.iter().any(|spec| spec.id == DependencyId::Ffmpeg));
        assert!(roots.iter().any(|spec| spec.id == DependencyId::Tesseract));
        assert!(!roots.iter().any(|spec| spec.id == DependencyId::Git));
        assert!(roots.iter().any(|spec| spec.id == DependencyId::NemoFasterWhisperWorker));
        assert!(roots.iter().any(|spec| spec.id == DependencyId::WhisperCli));
        assert_eq!(
            effective_importance(DependencyId::NemoFasterWhisperWorker, faster_whisper),
            Some(Importance::Required)
        );
        assert_eq!(
            effective_importance(DependencyId::WhisperCli, faster_whisper),
            Some(Importance::Optional)
        );

        let whisper_cpp = DependencyContext { default_asr_engine: AsrEngineId::WhisperCpp };
        let roots = doctor_root_specs(whisper_cpp).collect::<Vec<_>>();
        assert!(roots.iter().any(|spec| spec.id == DependencyId::WhisperCli));
        assert!(roots.iter().any(|spec| spec.id == DependencyId::NemoFasterWhisperWorker));
        assert_eq!(
            effective_importance(DependencyId::WhisperCli, whisper_cpp),
            Some(Importance::Required)
        );
        assert_eq!(
            effective_importance(DependencyId::NemoFasterWhisperWorker, whisper_cpp),
            Some(Importance::Optional)
        );
    }

    #[test]
    fn worker_architecture_names_match_across_rust_and_python_platforms() {
        assert_eq!(normalize_worker_architecture("aarch64"), "arm64");
        assert_eq!(normalize_worker_architecture("arm64"), "arm64");
        assert_eq!(normalize_worker_architecture("amd64"), "x86_64");
        assert_eq!(normalize_worker_architecture("x86_64"), "x86_64");
    }

    #[test]
    fn worker_health_requires_protocol_v1_and_successful_native_imports() {
        let worker_architecture = match std::env::consts::ARCH {
            "aarch64" => "arm64",
            "x86_64" => "x86_64",
            other => other,
        };
        let capabilities = serde_json::json!({
            "manifest_schema_version": 1,
            "component": "nemo-faster-whisper-worker",
            "worker_version": "1.0.0",
            "supported_protocol_versions": [1],
            "target": {"os": std::env::consts::OS, "architecture": worker_architecture, "libc": "glibc"}
        });
        let diagnostics = serde_json::json!({
            "ok": true,
            "capabilities": capabilities,
            "imports": {
                "faster_whisper": {"ok": true},
                "ctranslate2": {"ok": true},
                "av": {"ok": true},
                "orjson": {"ok": true},
                "pydantic": {"ok": true}
            }
        });
        assert!(worker_runtime_is_compatible(&diagnostics["capabilities"], &diagnostics));

        let unsupported = serde_json::json!({
            "manifest_schema_version": 1,
            "component": "nemo-faster-whisper-worker",
            "worker_version": "1.0.0",
            "supported_protocol_versions": [2],
            "target": {"os": std::env::consts::OS, "architecture": worker_architecture, "libc": "glibc"}
        });
        assert!(!worker_runtime_is_compatible(&unsupported, &diagnostics));
        let failed_import = serde_json::json!({
            "ok": true,
            "capabilities": diagnostics["capabilities"],
            "imports": {"ctranslate2": {"ok": false}}
        });
        assert!(!worker_runtime_is_compatible(&diagnostics["capabilities"], &failed_import));
    }
}
