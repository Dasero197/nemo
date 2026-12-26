//! Politique des ressources externes de Nemo.
//!
//! `nemo-deps` sait trouver, planifier et installer une ressource ; il ne sait
//! pas lesquelles Nemo demande. Cette couche décide des racines (selon le
//! moteur ASR configuré), branche les contrôles de santé propres à `nemo-asr`
//! et dérive un diagnostic en lecture seule du plan.

use nemo_core::AsrEngineId;
use nemo_deps::{
    CommandRunner, CommandSpec, Decision, DepsError, Environment, ErrorKind, Importance, Inspector,
    InstallPlan, Origin, Os, PackageManager, PlanNode, RESOURCE_CATALOG, ResourceId, ResourceSpec,
    ResourceState, ResourceStore, Root, SystemRunner, plan,
};

use std::path::PathBuf;

use crate::{CheckStatus, DoctorCheck};

/// Ressources demandées à l'installation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DependencySelection {
    /// Ressources requises par les fonctionnalités configurées.
    Needed,
    /// Ressources requises et optionnelles.
    All,
}

/// Nécessité effective d'une ressource : le moteur ASR configuré rend son
/// exécutable requis, l'autre moteur reste optionnel.
#[must_use]
pub fn effective_importance(spec: &ResourceSpec, engine: AsrEngineId) -> Importance {
    match (spec.id, engine) {
        (ResourceId::FasterWhisperWorker, AsrEngineId::FasterWhisper)
        | (ResourceId::WhisperCli, AsrEngineId::WhisperCpp) => Importance::Required,
        (ResourceId::FasterWhisperWorker | ResourceId::WhisperCli, _) => Importance::Optional,
        _ => spec.importance,
    }
}

/// Racines du plan des outils : les prérequis (gestionnaires, outils de
/// compilation) ne sont jamais des racines, ils apparaissent seulement quand
/// une racine en a besoin. Les ressources des débruiteurs vocaux ont leur
/// propre domaine (`nemo deps voice-enhancement`) et n'en font pas partie.
#[must_use]
pub fn dependency_roots(engine: AsrEngineId, selection: DependencySelection) -> Vec<Root> {
    RESOURCE_CATALOG
        .iter()
        .filter(|spec| !crate::voice_enhancement::VOICE_ENHANCEMENT_RESOURCES.contains(&spec.id))
        .filter_map(|spec| {
            let importance = effective_importance(spec, engine);
            let selected = match importance {
                Importance::Required => true,
                Importance::Optional => selection == DependencySelection::All,
                Importance::Conditional => false,
            };
            selected.then_some(Root { id: spec.id, importance })
        })
        .collect()
}

/// Environnement, lanceur et magasin utilisés pour inspecter et installer.
pub struct ResourceContext {
    environment: Environment,
    runner: Box<dyn CommandRunner>,
    store: ResourceStore,
}

impl ResourceContext {
    /// Contexte de la machine courante, avec le magasin de l'utilisateur.
    pub fn detect() -> Result<Self, DepsError> {
        Self::detect_with(SystemRunner::default())
    }

    /// Comme [`Self::detect`], avec un lanceur configuré par l'interface (par
    /// exemple pour envoyer la sortie des outils sur la sortie d'erreur).
    pub fn detect_with(runner: SystemRunner) -> Result<Self, DepsError> {
        let environment = Environment::detect()
            .map_err(|error| DepsError::new(ErrorKind::UnsupportedTarget, error.to_string()))?;
        let root = nemo_config::user_resources_directory()
            .map_err(|error| DepsError::new(ErrorKind::Io, error.to_string()))?;
        Ok(Self::new(environment, Box::new(runner), ResourceStore::new(root)))
    }

    #[must_use]
    pub fn new(
        environment: Environment,
        runner: Box<dyn CommandRunner>,
        store: ResourceStore,
    ) -> Self {
        Self { environment, runner, store }
    }

    #[must_use]
    pub fn environment(&self) -> &Environment {
        &self.environment
    }

    #[must_use]
    pub fn store(&self) -> &ResourceStore {
        &self.store
    }

    /// Inspecteur muni des contrôles de santé des ressources ASR.
    #[must_use]
    pub fn inspector(&self) -> Inspector<'_> {
        nemo_asr::resources::health_checks().into_iter().fold(
            Inspector::new(&self.environment, self.runner.as_ref(), Some(&self.store)),
            |inspector, (id, check)| inspector.with_health(id, check),
        )
    }
}

/// Programme à exécuter pour une ressource : override, version gérée par
/// Nemo, binaire voisin, `~/.local/bin` puis `PATH`, sinon son nom nu.
#[must_use]
pub fn program_path(id: ResourceId) -> PathBuf {
    ResourceContext::detect().ok().and_then(|context| context.inspector().locate(id)).map_or_else(
        || {
            PathBuf::from(
                nemo_deps::find(id)
                    .and_then(|spec| spec.probe.primary_executable())
                    .unwrap_or(id.as_str()),
            )
        },
        |located| located.program,
    )
}

/// Plan des ressources demandées, sans rien exécuter.
pub fn dependency_plan(
    inspector: &Inspector<'_>,
    engine: AsrEngineId,
    selection: DependencySelection,
) -> Result<InstallPlan, DepsError> {
    plan(&dependency_roots(engine, selection), inspector)
}

/// Plan des outils nommés par l'utilisateur : chacun devient une racine requise,
/// puisqu'il l'a demandé, avec ses prérequis.
pub fn named_resources_plan(
    inspector: &Inspector<'_>,
    ids: &[ResourceId],
) -> Result<InstallPlan, DepsError> {
    let roots: Vec<Root> =
        ids.iter().map(|id| Root { id: *id, importance: Importance::Required }).collect();
    plan(&roots, inspector)
}

/// Contrôles `doctor` des ressources externes, en lecture seule.
#[must_use]
pub fn dependency_doctor_checks(
    context: &ResourceContext,
    engine: AsrEngineId,
) -> Vec<DoctorCheck> {
    let mut checks = Vec::new();
    let target = context.environment().target;
    if !target.is_release_target() {
        checks.push(DoctorCheck {
            name: "dependency_target".to_owned(),
            status: CheckStatus::Warning,
            detail: format!(
                "la cible {target} n'est pas couverte par les archives Nemo ; les outils déjà présents restent détectés, les autres demandent souvent une installation manuelle"
            ),
        });
    }
    let inspector = context.inspector();
    match dependency_plan(&inspector, engine, DependencySelection::All) {
        Ok(plan) => checks.extend(
            plan.nodes
                .iter()
                .filter(|node| node.root || node.decision != Decision::Satisfied)
                .map(node_check),
        ),
        Err(error) => checks.push(DoctorCheck {
            name: "dependency_plan".to_owned(),
            status: CheckStatus::Warning,
            detail: format!("résolution des dépendances impossible : {error}"),
        }),
    }
    checks
}

/// Contrôle `doctor` des langues OCR : Tesseract ne reconnaît une langue que
/// si ses données (`<langue>.traineddata`) sont installées, souvent dans un
/// paquet séparé du moteur. `languages` suit la syntaxe de Tesseract
/// (`fra+eng`). `None` quand Tesseract est absent : son propre contrôle le
/// signale déjà.
#[must_use]
pub fn tesseract_language_check(context: &ResourceContext, languages: &str) -> Option<DoctorCheck> {
    let ResourceState::Present { program: Some(program), .. } =
        context.inspector().inspect(ResourceId::Tesseract)
    else {
        return None;
    };
    let name = "tesseract_languages".to_owned();
    let listing = context
        .runner
        .probe(&CommandSpec::new(program.as_os_str()).arg("--list-langs"))
        .filter(|output| output.success);
    let Some(listing) = listing else {
        return Some(DoctorCheck {
            name,
            status: CheckStatus::Warning,
            detail: "impossible de lister les langues de Tesseract (`tesseract --list-langs`)"
                .to_owned(),
        });
    };
    let text = String::from_utf8_lossy(&listing.stdout);
    let installed = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("List of available languages"))
        .collect::<Vec<_>>();
    let missing = languages
        .split('+')
        .map(str::trim)
        .filter(|language| !language.is_empty() && !installed.contains(language))
        .collect::<Vec<_>>();
    if missing.is_empty() {
        return Some(DoctorCheck {
            name,
            status: CheckStatus::Ok,
            detail: format!("langues OCR installées : {languages}"),
        });
    }
    Some(DoctorCheck {
        name,
        status: CheckStatus::Warning,
        detail: format!(
            "langue(s) OCR configurée(s) absente(s) de Tesseract : {} ; {}",
            missing.join(", "),
            language_install_hint(context.environment(), &missing)
        ),
    })
}

/// Comment installer des données de langue Tesseract sur cette machine.
fn language_install_hint(environment: &Environment, missing: &[&str]) -> String {
    let packages = |prefix: &str| {
        missing.iter().map(|language| format!("{prefix}{language}")).collect::<Vec<_>>().join(" ")
    };
    match environment.target.os {
        Os::Linux => match environment.distribution_manager() {
            Some(PackageManager::Apt) => {
                format!("installe-les avec `sudo apt-get install {}`", packages("tesseract-ocr-"))
            }
            Some(PackageManager::Dnf) => {
                format!("installe-les avec `sudo dnf install {}`", packages("tesseract-langpack-"))
            }
            Some(PackageManager::Pacman) => {
                format!("installe-les avec `sudo pacman -S {}`", packages("tesseract-data-"))
            }
            _ => "installe les données de langue Tesseract depuis les dépôts de ta distribution"
                .to_owned(),
        },
        Os::Macos => "installe-les avec `brew install tesseract-lang`".to_owned(),
        Os::Windows => format!(
            "relance l'installeur de Tesseract et coche la langue, ou copie {} dans le dossier \
             tessdata de Tesseract (depuis https://github.com/tesseract-ocr/tessdata_fast)",
            missing
                .iter()
                .map(|language| format!("{language}.traineddata"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Libellé lisible de l'emplacement d'une ressource présente.
#[must_use]
pub fn origin_label(origin: &Origin) -> String {
    match origin {
        Origin::Override { variable } => format!("imposé par {variable}"),
        Origin::Managed { version } => format!("géré par Nemo, version {version}"),
        Origin::Sibling => "à côté de Nemo".to_owned(),
        Origin::UserBin => "~/.local/bin".to_owned(),
        Origin::Path => "PATH".to_owned(),
        Origin::InstallDirectory => "dossier d'installation du paquet".to_owned(),
        Origin::Toolchain => "chaîne de compilation".to_owned(),
    }
}

fn node_check(node: &PlanNode) -> DoctorCheck {
    let name = node.id.as_str().to_owned();
    if let ResourceState::Present { origin, detail, .. } = &node.state {
        let detail = if detail.is_empty() {
            format!("{} disponible ({})", node.name, origin_label(origin))
        } else {
            format!("{} disponible : {detail} ({})", node.name, origin_label(origin))
        };
        return DoctorCheck { name, status: CheckStatus::Ok, detail };
    }
    let status = match node.importance {
        Importance::Optional => CheckStatus::OptionalMissing,
        Importance::Required | Importance::Conditional => CheckStatus::Warning,
    };
    let need = match node.importance {
        Importance::Required => format!("requise pour {}", node.feature.display_name()),
        Importance::Optional => format!("optionnelle pour {}", node.feature.display_name()),
        Importance::Conditional => "prérequis d'installation".to_owned(),
    };
    let state = match &node.state {
        ResourceState::Unhealthy { reason, .. } => format!("{} inutilisable : {reason}", node.name),
        ResourceState::Present { .. } | ResourceState::Missing => format!("{} absent", node.name),
    };
    let relation = if node.required_by.is_empty() {
        String::new()
    } else {
        let parents = node.required_by.iter().map(|id| id.display_name()).collect::<Vec<_>>();
        format!(" ; nécessaire pour installer {}", parents.join(", "))
    };
    let action = match &node.decision {
        Decision::Install { .. } => {
            // Un outil optionnel manquant se nomme : `--all` installerait tous les
            // optionnels, pas seulement celui que le diagnostic signale.
            let command = if node.importance == Importance::Optional {
                let tool = node.id.as_str();
                format!("nemo deps tools install {tool}")
            } else {
                "nemo deps tools install --needed".to_owned()
            };
            let method = node
                .selected()
                .map(|candidate| format!(" ; méthode : {}", candidate.description))
                .unwrap_or_default();
            format!(" ; lance `{command}`{method}")
        }
        Decision::Manual { guidance } => format!(" ; installation manuelle : {guidance}"),
        Decision::Satisfied => String::new(),
    };
    DoctorCheck { name, status, detail: format!("{state} ({need}){relation}{action}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nemo_deps::process::ScriptedRunner;
    use nemo_deps::{Abi, Arch, Os, Target};

    fn importance_of(roots: &[Root], id: ResourceId) -> Option<Importance> {
        roots.iter().find(|root| root.id == id).map(|root| root.importance)
    }

    #[test]
    fn the_configured_asr_engine_decides_which_executable_is_required() {
        let roots = dependency_roots(AsrEngineId::FasterWhisper, DependencySelection::All);
        assert_eq!(
            importance_of(&roots, ResourceId::FasterWhisperWorker),
            Some(Importance::Required)
        );
        assert_eq!(importance_of(&roots, ResourceId::WhisperCli), Some(Importance::Optional));

        let roots = dependency_roots(AsrEngineId::WhisperCpp, DependencySelection::Needed);
        assert_eq!(importance_of(&roots, ResourceId::WhisperCli), Some(Importance::Required));
        assert_eq!(importance_of(&roots, ResourceId::FasterWhisperWorker), None);
        assert!(roots.iter().all(|root| root.importance == Importance::Required));

        // Le débruiteur vocal s'installe dans son propre domaine.
        let roots = dependency_roots(AsrEngineId::FasterWhisper, DependencySelection::All);
        assert_eq!(importance_of(&roots, ResourceId::DeepFilter), None);
    }

    #[test]
    fn missing_ocr_languages_are_reported_with_the_package_to_install()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let mut environment = Environment::bare(Target::new(Os::Linux, Arch::X86_64, Abi::Gnu));
        environment.os_release = Some("ID=fedora\n".to_owned());
        let runner = ScriptedRunner::new();
        runner.present("tesseract");
        runner.on_probe(
            "tesseract",
            &["--list-langs"],
            Some(nemo_deps::ProbeOutput {
                success: true,
                stdout: b"List of available languages in \"/usr/share/tesseract/tessdata/\" (2):\neng\nosd\n"
                    .to_vec(),
            }),
        );
        let context = ResourceContext::new(
            environment,
            Box::new(runner),
            ResourceStore::new(directory.path().join("resources")),
        );

        let check = tesseract_language_check(&context, "fra+eng").ok_or("contrôle absent")?;
        assert_eq!(check.status, CheckStatus::Warning);
        assert!(check.detail.contains("absente(s) de Tesseract : fra ;"), "{}", check.detail);
        assert!(
            check.detail.contains("sudo dnf install tesseract-langpack-fra"),
            "{}",
            check.detail
        );
        let check = tesseract_language_check(&context, "eng").ok_or("contrôle absent")?;
        assert_eq!(check.status, CheckStatus::Ok);
        Ok(())
    }

    #[test]
    fn the_language_check_is_skipped_without_tesseract() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let context = ResourceContext::new(
            Environment::bare(Target::new(Os::Linux, Arch::X86_64, Abi::Gnu)),
            Box::new(ScriptedRunner::new()),
            ResourceStore::new(directory.path().join("resources")),
        );
        assert!(tesseract_language_check(&context, "fra+eng").is_none());
        Ok(())
    }

    #[test]
    fn prerequisites_are_never_roots() {
        let roots = dependency_roots(AsrEngineId::WhisperCpp, DependencySelection::All);
        for id in [ResourceId::Apt, ResourceId::Cmake, ResourceId::CppCompiler, ResourceId::Winget]
        {
            assert_eq!(importance_of(&roots, id), None);
        }
    }

    #[test]
    fn doctor_reports_present_missing_and_needed_prerequisites()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let mut environment = Environment::bare(Target::new(Os::Linux, Arch::X86_64, Abi::Gnu));
        environment.os_release = Some("ID=ubuntu\nID_LIKE=debian\n".to_owned());
        let runner = ScriptedRunner::new();
        runner.present("apt-get");
        runner.present("ffmpeg");
        runner.present("ffprobe");
        let context = ResourceContext::new(
            environment,
            Box::new(runner),
            ResourceStore::new(directory.path().join("resources")),
        );
        let checks = dependency_doctor_checks(&context, AsrEngineId::WhisperCpp);
        let check = |name: &str| checks.iter().find(|check| check.name == name);

        assert_eq!(check("ffmpeg").map(|check| check.status), Some(CheckStatus::Ok));
        let poppler = check("poppler").ok_or("poppler absent du diagnostic")?;
        assert_eq!(poppler.status, CheckStatus::Warning);
        assert!(
            poppler.detail.contains("--needed") && poppler.detail.contains("APT"),
            "{}",
            poppler.detail
        );
        // La compilation de whisper-cli fait apparaître ses prérequis absents.
        let cmake = check("cmake").ok_or("CMake absent du diagnostic")?;
        assert!(cmake.detail.contains("nécessaire pour installer"), "{}", cmake.detail);
        // Un prérequis déjà présent n'est pas répété.
        assert!(check("apt").is_none());
        let tesseract = check("tesseract").ok_or("Tesseract absent du diagnostic")?;
        assert_eq!(tesseract.status, CheckStatus::OptionalMissing);
        assert!(
            tesseract.detail.contains("`nemo deps tools install tesseract`"),
            "{}",
            tesseract.detail
        );
        assert!(!tesseract.detail.contains("--all"), "{}", tesseract.detail);
        // Un prérequis inutile (DNF sur Ubuntu) n'est pas signalé.
        assert!(check("dnf").is_none());
        assert!(check("dependency_target").is_none());
        Ok(())
    }
}
