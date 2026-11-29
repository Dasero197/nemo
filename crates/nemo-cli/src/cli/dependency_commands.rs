use super::*;
use anyhow::{Context, bail};
use nemo_deps::{
    Architecture, BuildSource, CatalogError, DEPENDENCY_CATALOG, DependencyId, DependencySpec,
    GithubReleaseSource, Importance, InstallSource, ModelDownloadSource, PackageManager,
    PackageSource, Platform, ResolutionCapability, ResolutionContext, VerificationProbe,
    candidates_for, find_dependency, find_executable, resolve_plan,
};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    io::{IsTerminal, Read},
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
pub(super) fn doctor_checks() -> Result<Vec<nemo_app::DoctorCheck>> {
    let Some(platform) = Platform::current() else {
        return Ok(vec![unsupported_dependency_target_check("plateforme inconnue")]);
    };
    let architecture = Architecture::current();
    let context = ResolutionContext {
        platform,
        architecture,
        package_manager: detect_package_manager(platform),
    };
    let root_specs = doctor_root_specs().collect::<Vec<_>>();
    let root_ids = root_specs.iter().map(|spec| spec.id).collect::<HashSet<_>>();
    let mut checks = Vec::with_capacity(root_specs.len() + 1);
    let mut missing_roots = Vec::new();
    if !context.is_supported_release_target() {
        checks.push(unsupported_dependency_target_check(&format!("{platform:?}/{architecture:?}")));
    }

    for spec in root_specs {
        let (check, available, should_resolve) =
            dependency_doctor_check(spec, platform, context, spec.importance, None);
        if !available && should_resolve {
            match candidates_for(spec.id, context) {
                Ok(_) => missing_roots.push(spec),
                Err(error) => {
                    checks.push(no_compatible_source_check(spec, platform, architecture, error));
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
            root.importance == Importance::Required,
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

    Ok(checks)
}

fn doctor_root_specs() -> impl Iterator<Item = &'static DependencySpec> {
    DEPENDENCY_CATALOG.iter().filter(|spec| spec.importance != Importance::Conditional)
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
    error: CatalogError,
) -> nemo_app::DoctorCheck {
    nemo_app::DoctorCheck {
        name: spec.id.as_str().to_owned(),
        status: if spec.importance == Importance::Optional {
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
        let required_label = match spec.importance {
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
        let missing_label = if matches!(spec.verification, VerificationProbe::ModelFile { .. })
            && !observation.is_empty()
        {
            format!("{} : {observation}", spec.id.display_name())
        } else {
            format!("{} absent", spec.id.display_name())
        };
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

fn inspect_dependency_for_doctor(
    spec: &'static DependencySpec,
    platform: Platform,
) -> std::result::Result<(bool, String), String> {
    if matches!(spec.verification, VerificationProbe::ModelFile { .. }) {
        let path = preferred_model_path(platform).map_err(|error| error.to_string())?;
        let source = whisper_model_source().map_err(|error| error.to_string())?;
        return match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                Err(format!("le chemin du modèle est symbolique : {}", path.display()))
            }
            Ok(metadata) if !metadata.is_file() || metadata.len() == 0 => Ok((
                false,
                format!("le chemin n'est pas un fichier régulier non vide : {}", path.display()),
            )),
            Ok(_) => {
                let actual_sha256 =
                    sha256_file(&path).map_err(|error| format!("{} : {error}", path.display()))?;
                if actual_sha256.eq_ignore_ascii_case(source.sha256_hex) {
                    Ok((true, format!("{} (SHA-256 vérifié)", path.display())))
                } else {
                    Ok((
                        false,
                        format!(
                            "SHA-256 incorrect pour {} (attendu {}, obtenu {})",
                            path.display(),
                            source.sha256_hex,
                            actual_sha256
                        ),
                    ))
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok((false, format!("fichier modèle absent : {}", path.display())))
            }
            Err(error) => Err(format!("{} : {error}", path.display())),
        };
    }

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

fn dependency_is_relevant(target: DependencyId, context: ResolutionContext) -> bool {
    if find_dependency(target).is_some_and(|spec| spec.importance != Importance::Conditional) {
        return true;
    }
    DEPENDENCY_CATALOG.iter().filter(|spec| spec.importance != Importance::Conditional).any(
        |root| {
            resolve_plan(root.id, context)
                .is_ok_and(|plan| plan.iter().any(|step| step.dependency.id == target))
        },
    )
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
            let relevant = context.is_none_or(|context| dependency_is_relevant(spec.id, context));
            let detected = relevant && dependency_available(spec.id);
            let executable = platform
                .and_then(|platform| spec.verification.primary_executable_on(platform))
                .or_else(|| spec.verification.primary_executable())
                .unwrap_or("fichier modèle");
            let importance = match spec.importance {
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
        .filter(|spec| match spec.importance {
            Importance::Required => true,
            Importance::Optional => include_optional,
            Importance::Conditional => false,
        })
        .collect::<Vec<_>>();

    let whisper_build = whisper_build_source(platform)?;
    let model_source = whisper_model_source()?;
    let whisper_plan = resolve_plan(DependencyId::WhisperCli, context)
        .context("résolution des prérequis de whisper-cli")?;
    let whisper_prerequisites = whisper_plan
        .iter()
        .filter(|step| step.dependency.id != DependencyId::WhisperCli)
        .map(|step| step.dependency.id)
        .collect::<Vec<_>>();
    let whisper_available = dependency_available(DependencyId::WhisperCli);
    let model_path = configured_model_path(platform)?;
    let model_path_exists = path_entry_exists(&model_path)?;
    let model_available = model_file_matches_source(&model_path, &model_source)?;
    let mut package_plan = Vec::new();
    let mut github_release_plan = Vec::new();
    let mut manual = Vec::new();
    let mut install_whisper_cli = false;
    let mut install_model = false;
    for spec in &selected_specs {
        let plan = resolve_plan(spec.id, context)
            .with_context(|| format!("résolution de {}", spec.id.display_name()))?;
        for step in plan {
            let dependency = step.dependency;
            if (whisper_available && whisper_prerequisites.contains(&dependency.id))
                || (model_available && dependency.id == DependencyId::Curl)
            {
                continue;
            }
            if (dependency.id == DependencyId::WhisperModelSmall && model_available)
                || (dependency.id != DependencyId::WhisperModelSmall
                    && dependency_available(dependency.id))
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
                InstallSource::ModelDownload(_)
                    if dependency.id == DependencyId::WhisperModelSmall =>
                {
                    install_model = true;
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
    if install_model && model_path_exists && !model_available {
        install_model = false;
        manual.push(format!(
            "{} : le chemin existe déjà mais le fichier ne correspond pas au modèle catalogué (SHA-256 attendu {}). Nemo ne l'écrase pas ; déplace ou supprime manuellement ce fichier, puis relance `nemo deps install --needed`",
            DependencyId::WhisperModelSmall.display_name(),
            model_source.sha256_hex
        ));
    }
    let whisper_will_be_available = whisper_available || install_whisper_cli;
    if install_model && !whisper_will_be_available {
        install_model = false;
        manual.push(
            "modèle Whisper : installation reportée jusqu'à ce que whisper-cli soit disponible"
                .to_owned(),
        );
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
        actions.push(format!("compiler {}@{}", whisper_build.repository, whisper_build.pinned_tag));
    }
    if install_model && !model_available {
        actions.push(format!("télécharger le modèle Whisper small vers {}", model_path.display()));
    }

    let plan_data = serde_json::json!({
        "selection": if include_optional { "all" } else { "needed" },
        "platform": platform,
        "architecture": architecture,
        "package_manager": manager,
        "actions": &actions,
        "manual_or_unavailable": &manual,
        "model_path": model_path.display().to_string(),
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
        std::io::stdin().read_line(&mut answer).context("lecture de la confirmation")?;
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
        install_whisper(platform, &whisper_build)?;
    }
    if install_model && !model_available {
        install_whisper_model(platform, &model_path, &model_source)?;
    }

    let mut remaining = Vec::new();
    for spec in selected_specs.iter().filter(|spec| spec.importance == Importance::Required) {
        let available = match spec.id {
            DependencyId::WhisperModelSmall => {
                model_file_matches_source(&model_path, &model_source)?
            }
            id => dependency_available(id),
        };
        if !available {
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

fn whisper_model_source() -> Result<ModelDownloadSource> {
    find_dependency(DependencyId::WhisperModelSmall)
        .context("modèle Whisper absent du catalogue")?
        .candidates
        .iter()
        .find_map(|candidate| match candidate.source {
            InstallSource::ModelDownload(source) => Some(source),
            _ => None,
        })
        .context("source de téléchargement du modèle absente du catalogue")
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
        VerificationProbe::ModelFile { .. } => Platform::current()
            .and_then(|platform| preferred_model_path(platform).ok())
            .and_then(|path| whisper_model_source().ok().map(|source| (path, source)))
            .is_some_and(|(path, source)| {
                model_file_matches_source(&path, &source).unwrap_or(false)
            }),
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

fn path_entry_exists(path: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("inspection de {}", path.display())),
    }
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)
        .with_context(|| format!("ouverture de {} pour vérification SHA-256", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 1024 * 1024];
    loop {
        let bytes_read = file
            .read(&mut buffer)
            .with_context(|| format!("lecture de {} pour vérification SHA-256", path.display()))?;
        if bytes_read == 0 {
            break;
        }
        hasher.update(&buffer[..bytes_read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn model_file_matches_source(path: &Path, source: &ModelDownloadSource) -> Result<bool> {
    if !regular_nonempty_file(path)? {
        return Ok(false);
    }
    Ok(sha256_file(path)?.eq_ignore_ascii_case(source.sha256_hex))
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

fn install_whisper_model(
    platform: Platform,
    model_path: &Path,
    source: &ModelDownloadSource,
) -> Result<()> {
    let script = support_script("download-whisper-model.sh", "download-whisper-model.ps1")?;
    let model = source
        .filename
        .strip_prefix("ggml-")
        .and_then(|filename| filename.strip_suffix(".bin"))
        .context("nom de fichier du modèle absent de la source déclarée")?;
    let status = match platform {
        Platform::Windows => run_process(
            "powershell.exe",
            &[
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                script.to_str().context("chemin du script PowerShell non UTF-8")?,
                "-Model",
                model,
                "-Filename",
                source.filename,
                "-Repository",
                source.repository,
                "-Revision",
                source.revision,
                "-Sha256",
                source.sha256_hex,
                "-DestinationPath",
                model_path.to_str().context("chemin du modèle non UTF-8")?,
            ],
        )?,
        Platform::Linux | Platform::Macos => ProcessCommand::new("sh")
            .arg(&script)
            .arg(model)
            .env("NEMO_WHISPER_MODEL_FILENAME", source.filename)
            .env("NEMO_WHISPER_MODEL_REPOSITORY", source.repository)
            .env("NEMO_WHISPER_MODEL_REVISION", source.revision)
            .env("NEMO_WHISPER_MODEL_SHA256", source.sha256_hex)
            .env("NEMO_WHISPER_MODEL_PATH", model_path)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
            .context("exécution du script de téléchargement Whisper")?,
    };
    if !status.success() || !model_file_matches_source(model_path, source)? {
        bail!(
            "téléchargement du modèle Whisper incomplet ou SHA-256 invalide ; vérifie le réseau, l'espace disque et le fichier cible"
        );
    }
    Ok(())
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

fn default_model_path(platform: Platform) -> Result<PathBuf> {
    let filename = whisper_model_source()?.filename;
    let root = match platform {
        Platform::Windows => std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .context("LOCALAPPDATA n'est pas défini")?
            .join("Nemo")
            .join("Nemo")
            .join("cache"),
        Platform::Linux | Platform::Macos => std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
            .context("HOME ou XDG_CACHE_HOME n'est pas défini")?
            .join("nemo"),
    };
    Ok(root.join("models").join("whisper").join(filename))
}

fn configured_model_path(platform: Platform) -> Result<PathBuf> {
    preferred_model_path(platform)
}

fn preferred_model_path(platform: Platform) -> Result<PathBuf> {
    let spec = find_dependency(DependencyId::WhisperModelSmall)
        .context("modèle Whisper absent du catalogue")?;
    let VerificationProbe::ModelFile { config_key, override_env } = spec.verification else {
        bail!("contrat de vérification du modèle Whisper invalide dans le catalogue");
    };
    let path = defaults_config_path()?;
    let defaults = load_defaults(&path)?;
    let configured = defaults
        .values
        .get(config_key)
        .map(PathBuf::from)
        .or_else(|| std::env::var_os(override_env).map(PathBuf::from));
    let model_path = match configured {
        Some(path) => path,
        None => default_model_path(platform)?,
    };
    if model_path.as_os_str().is_empty() || model_path.file_name().is_none() {
        bail!("le chemin du modèle Whisper doit désigner un fichier");
    }
    if is_symlink(&model_path)? {
        bail!(
            "le chemin du modèle Whisper est symbolique et ne sera pas utilisé : {}",
            model_path.display()
        );
    }
    Ok(model_path)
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

        assert!(dependency_is_relevant(DependencyId::Homebrew, macos));
        assert!(!dependency_is_relevant(DependencyId::Homebrew, windows));
        assert!(dependency_is_relevant(DependencyId::Winget, windows));
        assert!(!dependency_is_relevant(DependencyId::Winget, macos));
        assert!(dependency_is_relevant(DependencyId::Git, apt));
        assert!(dependency_is_relevant(DependencyId::Git, macos));
        assert!(dependency_is_relevant(DependencyId::Git, windows));
        assert!(dependency_is_relevant(DependencyId::Make, apt));
        assert!(dependency_is_relevant(DependencyId::Make, macos));
        assert!(!dependency_is_relevant(DependencyId::Make, windows));

        // Typst est installé depuis l'archive officielle sur APT/DNF : tar et
        // xz sont donc conditionnels sur ces distributions, mais pas sur Arch,
        // où le candidat Pacman installe directement Typst.
        assert!(dependency_is_relevant(DependencyId::Tar, apt));
        assert!(dependency_is_relevant(DependencyId::Xz, apt));
        assert!(dependency_is_relevant(DependencyId::Tar, dnf));
        assert!(dependency_is_relevant(DependencyId::Xz, dnf));
        assert!(!dependency_is_relevant(DependencyId::Tar, arch));
        assert!(!dependency_is_relevant(DependencyId::Xz, arch));
    }

    #[test]
    fn doctor_roots_are_driven_by_catalogue_importance() {
        let roots = doctor_root_specs().collect::<Vec<_>>();
        assert!(!roots.is_empty());
        assert!(roots.iter().all(|spec| spec.importance != Importance::Conditional));
        assert!(roots.iter().any(|spec| spec.id == DependencyId::Ffmpeg));
        assert!(roots.iter().any(|spec| spec.id == DependencyId::Tesseract));
        assert!(!roots.iter().any(|spec| spec.id == DependencyId::Git));
    }

    #[test]
    fn model_file_verification_checks_the_catalogued_sha256() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("model.bin");
        std::fs::write(&path, b"valid test model")?;
        let source = ModelDownloadSource {
            repository: "example/model",
            revision: "0123456789012345678901234567890123456789",
            filename: "model.bin",
            sha256_hex: "b840f64998c8b9d880efc7a36e329ccd759baf1b17b65a07ff091dfb2da0b4ab",
        };

        assert!(model_file_matches_source(&path, &source)?);
        let invalid_source = ModelDownloadSource {
            sha256_hex: "0000000000000000000000000000000000000000000000000000000000000000",
            ..source
        };
        assert!(!model_file_matches_source(&path, &invalid_source)?);
        Ok(())
    }
}
