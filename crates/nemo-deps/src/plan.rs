//! Résolution du graphe et plan d'installation explicable, sans exécution.

use serde::Serialize;
use std::collections::{HashMap, HashSet};

use crate::catalog::find;
use crate::detect::{Inspector, Origin, ResourceState};
use crate::error::{DepsError, ErrorKind, Result};
use crate::model::{Feature, Importance, ResourceId, Source};
use crate::target::Target;

/// Ressource demandée par un consommateur, avec sa nécessité.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Root {
    pub id: ResourceId,
    pub importance: Importance,
}

/// Statut d'un candidat dans le plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "status")]
pub enum CandidateStatus {
    /// Méthode retenue.
    Selected,
    /// Méthode de repli si la méthode retenue échoue.
    Fallback,
    /// Ne concerne pas cette cible.
    Incompatible,
    /// Gestionnaire de paquets d'une autre distribution.
    NotApplicable { reason: String },
    /// Prérequis non installables automatiquement.
    Blocked { missing: Vec<ResourceId> },
    /// Action humaine.
    Manual,
}

/// Candidat évalué.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CandidateReport {
    pub index: usize,
    pub method: &'static str,
    pub description: String,
    pub prerequisites: Vec<ResourceId>,
    pub elevation: bool,
    #[serde(flatten)]
    pub status: CandidateStatus,
}

/// Décision pour une ressource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "decision")]
pub enum Decision {
    /// Déjà présente et saine.
    Satisfied,
    /// À installer avec le candidat retenu, puis les replis dans l'ordre.
    Install { candidate: usize, fallbacks: Vec<usize> },
    /// Aucune méthode automatique utilisable.
    Manual { guidance: String },
}

/// Ressource du plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlanNode {
    pub id: ResourceId,
    pub name: &'static str,
    pub feature: Feature,
    /// Nécessité effective : celle de la racine, ou la plus forte des
    /// ressources qui en dépendent.
    pub importance: Importance,
    pub root: bool,
    pub required_by: Vec<ResourceId>,
    pub state: ResourceState,
    #[serde(flatten)]
    pub decision: Decision,
    pub candidates: Vec<CandidateReport>,
}

impl PlanNode {
    #[must_use]
    pub fn selected(&self) -> Option<&CandidateReport> {
        match self.decision {
            Decision::Install { candidate, .. } => {
                self.candidates.iter().find(|report| report.index == candidate)
            }
            Decision::Satisfied | Decision::Manual { .. } => None,
        }
    }

    #[must_use]
    pub fn fallbacks(&self) -> Vec<&CandidateReport> {
        match &self.decision {
            Decision::Install { fallbacks, .. } => fallbacks
                .iter()
                .filter_map(|index| self.candidates.iter().find(|report| report.index == *index))
                .collect(),
            Decision::Satisfied | Decision::Manual { .. } => Vec::new(),
        }
    }
}

/// Plan complet : nœuds en ordre topologique (prérequis d'abord).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstallPlan {
    pub target: Target,
    pub nodes: Vec<PlanNode>,
}

impl InstallPlan {
    #[must_use]
    pub fn node(&self, id: ResourceId) -> Option<&PlanNode> {
        self.nodes.iter().find(|node| node.id == id)
    }

    /// Ressources à installer, dans l'ordre d'exécution.
    pub fn steps(&self) -> impl Iterator<Item = &PlanNode> {
        self.nodes.iter().filter(|node| matches!(node.decision, Decision::Install { .. }))
    }

    /// Ressources qui demandent une action humaine.
    pub fn manual(&self) -> impl Iterator<Item = &PlanNode> {
        self.nodes.iter().filter(|node| matches!(node.decision, Decision::Manual { .. }))
    }

    /// Une étape retenue demande les droits administrateur.
    #[must_use]
    pub fn needs_elevation(&self) -> bool {
        self.steps().filter_map(PlanNode::selected).any(|candidate| candidate.elevation)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Satisfied,
    Installable,
    Unresolvable,
}

struct Resolved {
    state: ResourceState,
    decision: Decision,
    candidates: Vec<CandidateReport>,
    outcome: Outcome,
}

struct Resolver<'a, 'b> {
    inspector: &'a Inspector<'b>,
    target: Target,
    resolved: HashMap<ResourceId, Resolved>,
    stack: Vec<ResourceId>,
}

impl Resolver<'_, '_> {
    fn resolve(&mut self, id: ResourceId) -> Result<Outcome> {
        if let Some(resolved) = self.resolved.get(&id) {
            return Ok(resolved.outcome);
        }
        if self.stack.contains(&id) {
            let mut cycle = self
                .stack
                .iter()
                .skip_while(|item| **item != id)
                .map(|item| item.as_str())
                .collect::<Vec<_>>();
            cycle.push(id.as_str());
            return Err(DepsError::new(
                ErrorKind::Cycle,
                format!("cycle de prérequis : {}", cycle.join(" → ")),
            ));
        }
        let spec = find(id).ok_or_else(|| {
            DepsError::new(
                ErrorKind::InvalidCatalog,
                format!("{} absent du catalogue", id.as_str()),
            )
        })?;
        let state = self.inspector.inspect(id);
        if state.is_present() {
            self.resolved.insert(
                id,
                Resolved {
                    state,
                    decision: Decision::Satisfied,
                    candidates: Vec::new(),
                    outcome: Outcome::Satisfied,
                },
            );
            return Ok(Outcome::Satisfied);
        }
        if let ResourceState::Unhealthy { origin: Origin::Override { variable }, reason, .. } =
            &state
        {
            let guidance = format!(
                "{variable} désigne un binaire inutilisable ({reason}) ; corrige ou retire cette variable"
            );
            self.resolved.insert(
                id,
                Resolved {
                    state,
                    decision: Decision::Manual { guidance },
                    candidates: Vec::new(),
                    outcome: Outcome::Unresolvable,
                },
            );
            return Ok(Outcome::Unresolvable);
        }

        self.stack.push(id);
        let distribution = self.inspector.environment().distribution_manager();
        let mut reports = Vec::with_capacity(spec.candidates.len());
        let mut viable = Vec::new();
        let mut guidance = None;
        for (index, candidate) in spec.candidates.iter().enumerate() {
            let prerequisites = candidate.prerequisites();
            let mut report = CandidateReport {
                index,
                method: candidate.source.kind_label(),
                description: candidate.source.describe(),
                prerequisites: prerequisites.clone(),
                elevation: candidate.needs_elevation(),
                status: CandidateStatus::Incompatible,
            };
            if !candidate.target.matches(self.target) {
                reports.push(report);
                continue;
            }
            if let Source::Guided(_) = candidate.source {
                guidance.get_or_insert_with(|| candidate.source.describe());
                report.status = CandidateStatus::Manual;
                reports.push(report);
                continue;
            }
            if let (Source::Package { manager, .. }, Some(expected)) =
                (candidate.source, distribution)
            {
                if manager != expected && manager.os() == self.target.os {
                    report.status = CandidateStatus::NotApplicable {
                        reason: format!(
                            "{} n'est pas le gestionnaire de cette distribution",
                            manager.display_name()
                        ),
                    };
                    reports.push(report);
                    continue;
                }
            }
            let mut missing = Vec::new();
            for prerequisite in &prerequisites {
                if self.resolve(*prerequisite)? == Outcome::Unresolvable {
                    missing.push(*prerequisite);
                }
            }
            if missing.is_empty() {
                viable.push(index);
                report.status = CandidateStatus::Fallback;
            } else {
                report.status = CandidateStatus::Blocked { missing };
            }
            reports.push(report);
        }
        self.stack.pop();

        let (decision, outcome) = match viable.split_first() {
            Some((selected, fallbacks)) => {
                if let Some(report) = reports.iter_mut().find(|report| report.index == *selected) {
                    report.status = CandidateStatus::Selected;
                }
                (
                    Decision::Install { candidate: *selected, fallbacks: fallbacks.to_vec() },
                    Outcome::Installable,
                )
            }
            None => {
                let guidance = guidance.unwrap_or_else(|| {
                    format!(
                        "aucune méthode d'installation n'est déclarée pour {} sur {}",
                        spec.id.display_name(),
                        self.target
                    )
                });
                (Decision::Manual { guidance }, Outcome::Unresolvable)
            }
        };
        self.resolved.insert(id, Resolved { state, decision, candidates: reports, outcome });
        Ok(outcome)
    }
}

/// Construit le plan d'installation des racines demandées.
pub fn plan(roots: &[Root], inspector: &Inspector<'_>) -> Result<InstallPlan> {
    let target = inspector.environment().target;
    let mut resolver = Resolver { inspector, target, resolved: HashMap::new(), stack: Vec::new() };
    for root in roots {
        resolver.resolve(root.id)?;
    }

    // Ordre topologique stable à partir des racines, en ne suivant que les
    // prérequis des candidats retenus.
    let mut order = Vec::new();
    let mut visited = HashSet::new();
    let mut importance: HashMap<ResourceId, Importance> = HashMap::new();
    let mut required_by: HashMap<ResourceId, Vec<ResourceId>> = HashMap::new();
    for root in roots {
        let entry = importance.entry(root.id).or_insert(root.importance);
        *entry = (*entry).min(root.importance);
    }
    fn visit(
        id: ResourceId,
        resolver: &Resolver<'_, '_>,
        visited: &mut HashSet<ResourceId>,
        order: &mut Vec<ResourceId>,
        importance: &mut HashMap<ResourceId, Importance>,
        required_by: &mut HashMap<ResourceId, Vec<ResourceId>>,
    ) {
        if !visited.insert(id) {
            return;
        }
        let parent_importance = importance.get(&id).copied().unwrap_or(Importance::Conditional);
        if let Some(Resolved { decision: Decision::Install { candidate, .. }, .. }) =
            resolver.resolved.get(&id)
        {
            let prerequisites = find(id)
                .and_then(|spec| spec.candidates.get(*candidate))
                .map(crate::model::Candidate::prerequisites)
                .unwrap_or_default();
            for prerequisite in prerequisites {
                let entry = importance.entry(prerequisite).or_insert(Importance::Conditional);
                if parent_importance != Importance::Conditional {
                    *entry = (*entry).min(parent_importance);
                }
                let parents = required_by.entry(prerequisite).or_default();
                if !parents.contains(&id) {
                    parents.push(id);
                }
                visit(prerequisite, resolver, visited, order, importance, required_by);
            }
        }
        order.push(id);
    }
    for root in roots {
        visit(root.id, &resolver, &mut visited, &mut order, &mut importance, &mut required_by);
    }

    let root_ids = roots.iter().map(|root| root.id).collect::<HashSet<_>>();
    let mut nodes = Vec::with_capacity(order.len());
    for id in order {
        let Some(resolved) = resolver.resolved.remove(&id) else { continue };
        let Some(spec) = find(id) else { continue };
        nodes.push(PlanNode {
            id,
            name: id.display_name(),
            feature: spec.feature,
            importance: importance.get(&id).copied().unwrap_or(Importance::Conditional),
            root: root_ids.contains(&id),
            required_by: required_by.remove(&id).unwrap_or_default(),
            state: resolved.state,
            decision: resolved.decision,
            candidates: resolved.candidates,
        });
    }
    Ok(InstallPlan { target, nodes })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Environment;
    use crate::process::ScriptedRunner;
    use crate::target::{Abi, Arch, Os};

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    fn env(os: Os, arch: Arch, abi: Abi, os_release: Option<&str>) -> Environment {
        let mut env = Environment::bare(Target::new(os, arch, abi));
        env.os_release = os_release.map(str::to_owned);
        env
    }

    fn fedora() -> Environment {
        env(Os::Linux, Arch::X86_64, Abi::Gnu, Some("ID=fedora\n"))
    }

    fn required(id: ResourceId) -> Root {
        Root { id, importance: Importance::Required }
    }

    #[test]
    fn package_manager_is_planned_before_the_package_it_installs() -> TestResult {
        let env = env(Os::Linux, Arch::X86_64, Abi::Gnu, Some("ID=ubuntu\nID_LIKE=debian\n"));
        let runner = ScriptedRunner::new();
        runner.present("apt-get");
        let inspector = Inspector::new(&env, &runner, None);
        let plan = plan(&[required(ResourceId::Ffmpeg)], &inspector)?;
        let ids = plan.nodes.iter().map(|node| node.id).collect::<Vec<_>>();
        assert_eq!(ids, [ResourceId::Apt, ResourceId::Ffmpeg]);
        let ffmpeg = plan.node(ResourceId::Ffmpeg).ok_or("ffmpeg")?;
        assert_eq!(
            ffmpeg.selected().map(|candidate| candidate.description.clone()),
            Some("paquet `ffmpeg` via APT".to_owned())
        );
        assert_eq!(
            plan.node(ResourceId::Apt).map(|node| &node.decision),
            Some(&Decision::Satisfied)
        );
        assert!(plan.needs_elevation());
        Ok(())
    }

    #[test]
    fn present_resource_does_not_require_its_manager() -> TestResult {
        let env = fedora();
        let runner = ScriptedRunner::new();
        runner.present("ffmpeg");
        let inspector = Inspector::new(&env, &runner, None);
        let plan = plan(&[required(ResourceId::Ffmpeg)], &inspector)?;
        assert_eq!(plan.nodes.len(), 1);
        assert_eq!(plan.nodes.first().map(|node| &node.decision), Some(&Decision::Satisfied));
        Ok(())
    }

    #[test]
    fn missing_manager_blocks_only_its_candidate_and_never_runs_it() -> TestResult {
        // Fedora sans dnf : le paquet est bloqué, l'indication manuelle reste.
        let env = fedora();
        let runner = ScriptedRunner::new();
        let inspector = Inspector::new(&env, &runner, None);
        let plan = plan(&[required(ResourceId::Ffmpeg)], &inspector)?;
        let ffmpeg = plan.node(ResourceId::Ffmpeg).ok_or("ffmpeg")?;
        assert!(matches!(ffmpeg.decision, Decision::Manual { .. }));
        let dnf = ffmpeg
            .candidates
            .iter()
            .find(|candidate| candidate.description.contains("DNF"))
            .ok_or("dnf")?;
        assert_eq!(dnf.status, CandidateStatus::Blocked { missing: vec![ResourceId::Dnf] });
        let apt = ffmpeg
            .candidates
            .iter()
            .find(|candidate| candidate.description.contains("APT"))
            .ok_or("apt")?;
        assert!(matches!(apt.status, CandidateStatus::NotApplicable { .. }));
        assert_eq!(plan.steps().count(), 0);
        Ok(())
    }

    #[test]
    fn typst_falls_back_from_pacman_to_the_github_release_on_fedora() -> TestResult {
        let env = fedora();
        let runner = ScriptedRunner::new();
        runner.present("dnf");
        let inspector = Inspector::new(&env, &runner, None);
        let plan =
            plan(&[Root { id: ResourceId::Typst, importance: Importance::Optional }], &inspector)?;
        let typst = plan.node(ResourceId::Typst).ok_or("typst")?;
        assert_eq!(typst.selected().map(|candidate| candidate.method), Some("release GitHub"));
        assert_eq!(plan.nodes.len(), 1, "aucun outil d'extraction externe n'est requis");
        Ok(())
    }

    #[test]
    fn whisper_build_pulls_conditional_toolchain_and_keeps_alternatives() -> TestResult {
        let env = fedora();
        let runner = ScriptedRunner::new();
        runner.present("dnf");
        runner.present("make");
        let inspector = Inspector::new(&env, &runner, None);
        let plan = plan(&[required(ResourceId::WhisperCli)], &inspector)?;
        let ids = plan.nodes.iter().map(|node| node.id).collect::<Vec<_>>();
        assert_eq!(
            ids,
            [
                ResourceId::Dnf,
                ResourceId::Cmake,
                ResourceId::CppCompiler,
                ResourceId::NativeBuildTools,
                ResourceId::WhisperCli
            ]
        );
        let cmake = plan.node(ResourceId::Cmake).ok_or("cmake")?;
        assert_eq!(cmake.importance, Importance::Required);
        assert_eq!(cmake.required_by, [ResourceId::WhisperCli]);
        assert!(matches!(cmake.decision, Decision::Install { .. }));
        // Le compilateur est déjà présent ? Non : il sera installé via DNF.
        assert!(matches!(
            plan.node(ResourceId::CppCompiler).map(|node| &node.decision),
            Some(Decision::Install { .. })
        ));
        let whisper = plan.node(ResourceId::WhisperCli).ok_or("whisper")?;
        assert_eq!(whisper.selected().map(|candidate| candidate.method), Some("compilation"));
        Ok(())
    }

    #[test]
    fn worker_uses_its_release_on_glibc_and_needs_manual_install_on_musl() -> TestResult {
        let runner = ScriptedRunner::new();
        let glibc = fedora();
        let inspector = Inspector::new(&glibc, &runner, None);
        let plan_glibc = plan(&[required(ResourceId::FasterWhisperWorker)], &inspector)?;
        let worker = plan_glibc.node(ResourceId::FasterWhisperWorker).ok_or("worker")?;
        assert_eq!(worker.selected().map(|candidate| candidate.method), Some("release GitHub"));
        assert!(worker.fallbacks().is_empty());

        let musl = env(Os::Linux, Arch::X86_64, Abi::Musl, Some("ID=alpine\n"));
        let inspector = Inspector::new(&musl, &runner, None);
        let plan_musl = plan(&[required(ResourceId::FasterWhisperWorker)], &inspector)?;
        assert!(matches!(
            plan_musl.node(ResourceId::FasterWhisperWorker).map(|node| &node.decision),
            Some(Decision::Manual { .. })
        ));
        Ok(())
    }

    #[test]
    fn shared_prerequisites_appear_once_with_all_dependents() -> TestResult {
        let env = env(Os::Macos, Arch::Aarch64, Abi::Darwin, None);
        let runner = ScriptedRunner::new();
        runner.present("brew");
        let inspector = Inspector::new(&env, &runner, None);
        let plan =
            plan(&[required(ResourceId::Ffmpeg), required(ResourceId::Poppler)], &inspector)?;
        let homebrew = plan.nodes.iter().filter(|node| node.id == ResourceId::Homebrew).count();
        assert_eq!(homebrew, 1);
        let brew = plan.node(ResourceId::Homebrew).ok_or("brew")?;
        assert_eq!(brew.required_by, [ResourceId::Ffmpeg, ResourceId::Poppler]);
        Ok(())
    }

    #[test]
    fn windows_typst_keeps_the_release_as_fallback_after_winget() -> TestResult {
        let env = env(Os::Windows, Arch::X86_64, Abi::Msvc, None);
        let runner = ScriptedRunner::new();
        runner.present("winget");
        let inspector = Inspector::new(&env, &runner, None);
        let plan =
            plan(&[Root { id: ResourceId::Typst, importance: Importance::Optional }], &inspector)?;
        let typst = plan.node(ResourceId::Typst).ok_or("typst")?;
        assert_eq!(typst.selected().map(|candidate| candidate.method), Some("paquet système"));
        assert_eq!(
            typst.fallbacks().iter().map(|candidate| candidate.method).collect::<Vec<_>>(),
            ["release GitHub"]
        );
        Ok(())
    }
}
