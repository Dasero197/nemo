//! Exécution d'un plan : nouvel essai sur erreur réseau temporaire, replis
//! ordonnés, installation vérifiée dans le magasin.
//!
//! Aucune commande ne passe par un shell. Le contenu téléchargé n'est jamais
//! exécuté avant que son empreinte ait été vérifiée ; seul l'exécutable final
//! de la ressource est lancé, pour contrôler qu'il répond avant publication.

use serde::Serialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::archive::{ExtractLimits, extract};
use crate::catalog::{find, find_by_executable};
use crate::detect::{Inspector, ResourceState, resource_key};
use crate::error::{Cancellation, DepsError, ErrorKind, Result, RetryPolicy};
use crate::github::GithubApi;
use crate::integrity::{Digest, verify_file};
use crate::managers::PackageManager;
use crate::model::{
    ArchiveFormat, BuildStep, DirectDownload, GithubRelease, Layout, ResourceId, Source,
    SourceBuild,
};
use crate::plan::{CandidateReport, Decision, InstallPlan, PlanNode, Root, plan};
use crate::process::CommandSpec;
use crate::store::{Installed, ReceiptSource, ResourceLock, ResourceStore};
use crate::target::Os;
use crate::transfer::{DownloadRequest, HttpClient, TransferProgress};

/// Taille maximale acceptée pour un téléchargement de taille inconnue.
const MAX_UNSIZED_DOWNLOAD: u64 = 4 * 1024 * 1024 * 1024;
/// Profondeur maximale des prérequis installés pour un repli.
const MAX_FALLBACK_DEPTH: usize = 3;
/// Intervalle minimal entre deux événements de progression.
const PROGRESS_STEP: u64 = 1024 * 1024;

/// Événement d'exécution, destiné à l'affichage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "event")]
pub enum InstallEvent {
    /// Début d'une tentative pour une ressource.
    Attempt { id: ResourceId, method: &'static str, description: String },
    /// Commande externe lancée.
    Command { id: ResourceId, command: String },
    /// Progression d'un téléchargement.
    Download { id: ResourceId, received: u64, total: Option<u64> },
    /// Nouvel essai après une erreur temporaire.
    Retrying { id: ResourceId, attempt: u32, delay_ms: u64, reason: String },
    /// Échec d'une tentative.
    AttemptFailed { id: ResourceId, kind: ErrorKind, message: String },
    /// Fin du traitement d'une ressource.
    Finished { id: ResourceId, outcome: StepOutcome },
}

/// Demande de confirmation avant un repli qui change les conditions
/// acceptées : nouveaux droits ou nouveaux prérequis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FallbackRequest<'a> {
    pub id: ResourceId,
    pub failure: &'a DepsError,
    pub candidate: &'a CandidateReport,
    pub new_privileges: bool,
    pub new_prerequisites: Vec<ResourceId>,
}

/// Interface entre l'exécuteur et son appelant (affichage, confirmation).
pub trait InstallObserver {
    fn on_event(&mut self, event: &InstallEvent);

    /// Appelé seulement si le repli demande de nouveaux droits ou de
    /// nouveaux prérequis. Renvoyer `false` arrête les replis.
    fn confirm_fallback(&mut self, request: &FallbackRequest<'_>) -> bool;
}

/// Observateur silencieux qui accepte tous les replis (`--yes`).
#[derive(Debug, Clone, Copy, Default)]
pub struct AcceptAll;

impl InstallObserver for AcceptAll {
    fn on_event(&mut self, _event: &InstallEvent) {}

    fn confirm_fallback(&mut self, _request: &FallbackRequest<'_>) -> bool {
        true
    }
}

/// Résultat pour une ressource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum StepOutcome {
    /// Installée et vérifiée.
    Installed { method: &'static str, detail: String },
    /// Devenue présente entre-temps (par exemple installée avec une autre
    /// ressource du même paquet).
    AlreadyPresent { detail: String },
    /// Le gestionnaire a réussi mais l'exécutable n'est visible que dans un
    /// nouveau terminal (PATH mis à jour par l'installateur Windows).
    RestartRequired { method: &'static str },
    /// Toutes les méthodes ont échoué.
    Failed { kind: ErrorKind, message: String },
    /// Non tentée : un prérequis a échoué ou l'exécution a été arrêtée.
    Skipped { reason: String },
}

/// Tentative effectuée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AttemptReport {
    pub candidate: usize,
    pub method: &'static str,
    pub description: String,
    pub error: Option<String>,
}

/// Bilan d'une ressource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StepReport {
    pub id: ResourceId,
    pub name: &'static str,
    pub outcome: StepOutcome,
    pub attempts: Vec<AttemptReport>,
}

/// Ressource laissée à une action humaine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManualReport {
    pub id: ResourceId,
    pub name: &'static str,
    pub guidance: String,
}

/// Bilan d'exécution.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct InstallReport {
    pub steps: Vec<StepReport>,
    pub manual: Vec<ManualReport>,
}

impl InstallReport {
    /// Étapes qui n'ont pas abouti.
    pub fn failures(&self) -> impl Iterator<Item = &StepReport> {
        self.steps.iter().filter(|step| {
            matches!(step.outcome, StepOutcome::Failed { .. } | StepOutcome::Skipped { .. })
        })
    }

    #[must_use]
    pub fn step(&self, id: ResourceId) -> Option<&StepReport> {
        self.steps.iter().find(|step| step.id == id)
    }
}

/// Exécuteur de plans.
pub struct Installer<'a> {
    inspector: &'a Inspector<'a>,
    store: &'a ResourceStore,
    http: &'a HttpClient,
    github: GithubApi,
    retry: RetryPolicy,
    limits: ExtractLimits,
}

/// État partagé d'une exécution.
struct Run<'r> {
    observer: &'r mut dyn InstallObserver,
    cancel: &'r dyn Cancellation,
    /// L'appelant a déjà accepté l'élévation pour ce plan.
    elevation_accepted: bool,
    refreshed: HashSet<PackageManager>,
    failed: HashSet<ResourceId>,
    report: InstallReport,
}

impl<'a> Installer<'a> {
    #[must_use]
    pub fn new(
        inspector: &'a Inspector<'a>,
        store: &'a ResourceStore,
        http: &'a HttpClient,
    ) -> Self {
        Self {
            inspector,
            store,
            http,
            github: GithubApi::default(),
            retry: RetryPolicy::default(),
            limits: ExtractLimits::default(),
        }
    }

    #[must_use]
    pub fn with_github(mut self, github: GithubApi) -> Self {
        self.github = github;
        self
    }

    #[must_use]
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// Exécute les étapes du plan dans l'ordre (prérequis d'abord).
    pub fn execute(
        &self,
        plan: &InstallPlan,
        observer: &mut dyn InstallObserver,
        cancel: &dyn Cancellation,
    ) -> InstallReport {
        let mut run = Run {
            observer,
            cancel,
            elevation_accepted: plan.needs_elevation(),
            refreshed: HashSet::new(),
            failed: HashSet::new(),
            report: InstallReport::default(),
        };
        for node in plan.manual() {
            if let Decision::Manual { guidance } = &node.decision {
                run.report.manual.push(ManualReport {
                    id: node.id,
                    name: node.name,
                    guidance: guidance.clone(),
                });
            }
        }
        self.execute_nodes(plan, &mut run, 0);
        run.report
    }

    /// Met à jour les ressources installées par Nemo dans son magasin : la
    /// version que le catalogue installerait aujourd'hui (dernière release,
    /// tag ou commit épinglé) remplace la version en place si elle diffère.
    /// Les paquets du système ne sont jamais touchés.
    pub fn upgrade(
        &self,
        ids: &[ResourceId],
        observer: &mut dyn InstallObserver,
        cancel: &dyn Cancellation,
    ) -> InstallReport {
        let mut run = Run {
            observer,
            cancel,
            elevation_accepted: false,
            refreshed: HashSet::new(),
            failed: HashSet::new(),
            report: InstallReport::default(),
        };
        for id in ids {
            let outcome = if run.cancel.is_cancelled() {
                StepOutcome::Skipped { reason: "exécution annulée".to_owned() }
            } else {
                self.upgrade_one(*id, &mut run).unwrap_or_else(|error| StepOutcome::Failed {
                    kind: error.kind,
                    message: error.message,
                })
            };
            run.observer.on_event(&InstallEvent::Finished { id: *id, outcome: outcome.clone() });
            run.report.steps.push(StepReport {
                id: *id,
                name: id.display_name(),
                outcome,
                attempts: Vec::new(),
            });
        }
        run.report
    }

    fn upgrade_one(&self, id: ResourceId, run: &mut Run<'_>) -> Result<StepOutcome> {
        let Some(installed) = self.store.current(&resource_key(id))? else {
            return Ok(StepOutcome::Skipped {
                reason: "pas installée par Nemo : son gestionnaire de paquets la met à jour"
                    .to_owned(),
            });
        };
        let target = self.inspector.environment().target;
        let source = find(id)
            .into_iter()
            .flat_map(|spec| spec.candidates.iter())
            .filter(|candidate| candidate.target.matches(target))
            .map(|candidate| candidate.source)
            .find(|source| {
                matches!(source, Source::GithubRelease(_) | Source::Download(_) | Source::Build(_))
            })
            .ok_or_else(|| {
                DepsError::new(
                    ErrorKind::NoCandidate,
                    format!("aucune source gérée par Nemo pour {} sur {target}", id.display_name()),
                )
            })?;
        let available = match source {
            Source::GithubRelease(release) => {
                let asset = self.retry.run(run.cancel, retry_event(id, run.observer), || {
                    self.github.resolve(self.http, &release)
                })?;
                asset.version().to_owned()
            }
            Source::Download(download) => download.version.to_owned(),
            Source::Build(build) => build.version.to_owned(),
            Source::Package { .. } | Source::Guided(_) => String::new(),
        };
        let available = available.trim_start_matches('v').to_owned();
        if available == installed.version {
            return Ok(StepOutcome::AlreadyPresent {
                detail: format!("déjà à jour ({available})"),
            });
        }
        if let Source::Build(build) = source {
            let missing = self.missing_prerequisites(&source_prerequisites(id, source), run);
            if !missing.is_empty() {
                let names =
                    missing.iter().map(|id| id.display_name()).collect::<Vec<_>>().join(", ");
                return Err(DepsError::new(
                    ErrorKind::MissingPrerequisite,
                    format!(
                        "la compilation de {} {} demande d'abord : {names} (`nemo deps install --all`)",
                        id.display_name(),
                        build.version
                    ),
                ));
            }
        }
        run.observer.on_event(&InstallEvent::Attempt {
            id,
            method: source.kind_label(),
            description: format!("{} → {available}", installed.version),
        });
        let outcome = self.install_candidate(id, source, run)?;
        Ok(match outcome {
            StepOutcome::Installed { method, detail } => StepOutcome::Installed {
                method,
                detail: format!("{detail} (remplace {})", installed.version),
            },
            other => other,
        })
    }

    fn execute_nodes(&self, plan: &InstallPlan, run: &mut Run<'_>, depth: usize) {
        for node in plan.steps() {
            if run.report.step(node.id).is_some() {
                continue;
            }
            let (outcome, attempts) = if run.cancel.is_cancelled() {
                (StepOutcome::Skipped { reason: "exécution annulée".to_owned() }, Vec::new())
            } else {
                self.install_node(node, run, depth)
            };
            if matches!(outcome, StepOutcome::Failed { .. } | StepOutcome::Skipped { .. }) {
                run.failed.insert(node.id);
            }
            run.observer
                .on_event(&InstallEvent::Finished { id: node.id, outcome: outcome.clone() });
            run.report.steps.push(StepReport { id: node.id, name: node.name, outcome, attempts });
        }
    }

    fn install_node(
        &self,
        node: &PlanNode,
        run: &mut Run<'_>,
        depth: usize,
    ) -> (StepOutcome, Vec<AttemptReport>) {
        let Decision::Install { candidate, fallbacks } = &node.decision else {
            return (
                StepOutcome::Skipped { reason: "aucune installation prévue".to_owned() },
                Vec::new(),
            );
        };
        let Some(spec) = find(node.id) else {
            return (
                StepOutcome::Failed {
                    kind: ErrorKind::InvalidCatalog,
                    message: format!("{} absent du catalogue", node.id.as_str()),
                },
                Vec::new(),
            );
        };
        if let ResourceState::Present { detail, .. } = self.inspector.refresh(node.id) {
            return (StepOutcome::AlreadyPresent { detail }, Vec::new());
        }
        let order =
            std::iter::once(*candidate).chain(fallbacks.iter().copied()).collect::<Vec<_>>();
        let mut attempts = Vec::new();
        let mut last_error: Option<DepsError> = None;
        // Procédure manuelle prévue en dernier recours : affichée quand un arrêt
        // de sécurité empêche les replis automatiques. Elle n'exécute rien.
        let guidance = order.iter().find_map(|index| match spec.candidates.get(*index)?.source {
            Source::Guided(guidance) => Some(guidance.message),
            _ => None,
        });
        for (position, index) in order.into_iter().enumerate() {
            let (Some(report), Some(declared)) = (
                node.candidates.iter().find(|report| report.index == index),
                spec.candidates.get(index),
            ) else {
                continue;
            };
            let missing = self.missing_prerequisites(&declared.prerequisites(), run);
            if position == 0 {
                if let Some(failed) = missing.iter().find(|id| run.failed.contains(id)) {
                    let error = DepsError::new(
                        ErrorKind::MissingPrerequisite,
                        format!("le prérequis {} n'a pas pu être installé", failed.display_name()),
                    );
                    attempts.push(attempt_report(report, Some(&error)));
                    last_error = Some(error);
                    continue;
                }
            } else {
                let failure = last_error.clone().unwrap_or_else(|| {
                    DepsError::new(
                        ErrorKind::NoCandidate,
                        "la méthode précédente n'est pas utilisable",
                    )
                });
                if !failure.kind.allows_fallback() {
                    break;
                }
                // Les droits demandés par les prérequis d'un repli comptent aussi.
                let prerequisites_elevate =
                    !missing.is_empty() && self.prerequisites_need_elevation(&missing);
                let new_privileges =
                    (report.elevation || prerequisites_elevate) && !run.elevation_accepted;
                if new_privileges || !missing.is_empty() {
                    let request = FallbackRequest {
                        id: node.id,
                        failure: &failure,
                        candidate: report,
                        new_privileges,
                        new_prerequisites: missing.clone(),
                    };
                    if !run.observer.confirm_fallback(&request) {
                        break;
                    }
                    if new_privileges {
                        run.elevation_accepted = true;
                    }
                }
                if !missing.is_empty() {
                    if let Err(error) = self.install_prerequisites(&missing, run, depth) {
                        attempts.push(attempt_report(report, Some(&error)));
                        last_error = Some(error);
                        continue;
                    }
                }
            }

            run.observer.on_event(&InstallEvent::Attempt {
                id: node.id,
                method: report.method,
                description: report.description.clone(),
            });
            match self.install_candidate(node.id, declared.source, run) {
                Ok(outcome) => {
                    attempts.push(attempt_report(report, None));
                    return (outcome, attempts);
                }
                Err(error) => {
                    run.observer.on_event(&InstallEvent::AttemptFailed {
                        id: node.id,
                        kind: error.kind,
                        message: error.message.clone(),
                    });
                    attempts.push(attempt_report(report, Some(&error)));
                    let stop = !error.kind.allows_fallback();
                    last_error = Some(error);
                    if stop {
                        break;
                    }
                }
            }
        }
        let error = last_error.unwrap_or_else(|| {
            DepsError::new(
                ErrorKind::NoCandidate,
                format!("aucune méthode utilisable pour {}", node.name),
            )
        });
        let message = match guidance {
            Some(guidance)
                if !error.kind.allows_fallback() && error.kind != ErrorKind::Cancelled =>
            {
                format!("{} ; installation manuelle possible : {guidance}", error.message)
            }
            _ => error.message,
        };
        (StepOutcome::Failed { kind: error.kind, message }, attempts)
    }

    fn missing_prerequisites(
        &self,
        prerequisites: &[ResourceId],
        run: &Run<'_>,
    ) -> Vec<ResourceId> {
        prerequisites
            .iter()
            .copied()
            .filter(|id| {
                let installed_now = run.report.step(*id).is_some_and(|step| {
                    matches!(
                        step.outcome,
                        StepOutcome::Installed { .. }
                            | StepOutcome::AlreadyPresent { .. }
                            | StepOutcome::RestartRequired { .. }
                    )
                });
                !installed_now && !self.inspector.inspect(*id).is_present()
            })
            .collect()
    }

    /// Les prérequis à installer passent-ils par des droits administrateur ?
    /// Un plan impossible à calculer est traité comme tel, pour demander.
    fn prerequisites_need_elevation(&self, missing: &[ResourceId]) -> bool {
        let roots = missing
            .iter()
            .map(|id| Root { id: *id, importance: crate::model::Importance::Required })
            .collect::<Vec<_>>();
        plan(&roots, self.inspector).map_or(true, |subplan| subplan.needs_elevation())
    }

    /// Installe les prérequis d'un repli via un sous-plan.
    fn install_prerequisites(
        &self,
        missing: &[ResourceId],
        run: &mut Run<'_>,
        depth: usize,
    ) -> Result<()> {
        if depth >= MAX_FALLBACK_DEPTH {
            return Err(DepsError::new(
                ErrorKind::MissingPrerequisite,
                "prérequis de repli trop profondément imbriqués",
            ));
        }
        let roots = missing
            .iter()
            .map(|id| Root { id: *id, importance: crate::model::Importance::Required })
            .collect::<Vec<_>>();
        let subplan = plan(&roots, self.inspector)?;
        if let Some(blocked) = subplan.manual().next() {
            return Err(DepsError::new(
                ErrorKind::MissingPrerequisite,
                format!("le prérequis {} demande une installation manuelle", blocked.name),
            ));
        }
        self.execute_nodes(&subplan, run, depth.saturating_add(1));
        match missing.iter().find(|id| run.failed.contains(id)) {
            Some(failed) => Err(DepsError::new(
                ErrorKind::MissingPrerequisite,
                format!("le prérequis {} n'a pas pu être installé", failed.display_name()),
            )),
            None => Ok(()),
        }
    }

    fn install_candidate(
        &self,
        id: ResourceId,
        source: Source,
        run: &mut Run<'_>,
    ) -> Result<StepOutcome> {
        let method = source.kind_label();
        match source {
            Source::Package { manager, packages } => {
                self.install_package(id, manager, packages, run)?;
                match self.inspector.refresh(id) {
                    ResourceState::Present { detail, .. } => {
                        Ok(StepOutcome::Installed { method, detail })
                    }
                    // Les paquets WinGet portables ajoutent un lien ou leur
                    // dossier au PATH, visible seulement dans un nouveau
                    // terminal ; ceux qui ne touchent pas au PATH sont trouvés
                    // par leur dossier d'installation déclaré au catalogue.
                    _ if manager.os() == Os::Windows => Ok(StepOutcome::RestartRequired { method }),
                    ResourceState::Unhealthy { reason, .. } => {
                        Err(DepsError::new(ErrorKind::VerificationFailed, reason))
                    }
                    ResourceState::Missing => Err(DepsError::new(
                        ErrorKind::VerificationFailed,
                        format!(
                            "{} reste introuvable après l'installation de {}",
                            id.display_name(),
                            source.describe()
                        ),
                    )),
                }
            }
            Source::GithubRelease(release) => {
                self.install_managed(id, method, run, |installer, lock, run| {
                    installer.github_release(id, &release, lock, run)
                })
            }
            Source::Download(download) => {
                self.install_managed(id, method, run, |installer, lock, run| {
                    installer.direct_download(id, &download, lock, run)
                })
            }
            Source::Build(build) => {
                self.install_managed(id, method, run, |installer, lock, run| {
                    installer.source_build(id, &build, lock, run)
                })
            }
            Source::Guided(guidance) => {
                Err(DepsError::new(ErrorKind::ManualActionRequired, guidance.message))
            }
        }
    }

    fn install_package(
        &self,
        id: ResourceId,
        manager: PackageManager,
        packages: &[&str],
        run: &mut Run<'_>,
    ) -> Result<()> {
        if run.refreshed.insert(manager) {
            if let Some(refresh) = manager.refresh_command() {
                self.run_command(id, &refresh, run)?;
            }
        }
        for command in manager.install_commands(packages) {
            self.run_command(id, &command, run).map_err(|mut error| {
                if error.kind == ErrorKind::ProcessFailed {
                    if let Some(hint) = manager.failure_hint() {
                        error.message = format!("{} ; {hint}", error.message);
                    }
                }
                error
            })?;
        }
        Ok(())
    }

    fn run_command(&self, id: ResourceId, command: &CommandSpec, run: &mut Run<'_>) -> Result<()> {
        run.observer.on_event(&InstallEvent::Command { id, command: command.display() });
        self.inspector.runner().run(command, run.cancel)
    }

    /// Verrouille la ressource, prépare puis publie dans le magasin.
    fn install_managed(
        &self,
        id: ResourceId,
        method: &'static str,
        run: &mut Run<'_>,
        prepare: impl FnOnce(&Self, &ResourceLock, &mut Run<'_>) -> Result<Installed>,
    ) -> Result<StepOutcome> {
        let lock = self.store.lock(&resource_key(id))?;
        let previous =
            self.store.current(&resource_key(id)).ok().flatten().map(|installed| installed.version);
        let installed = prepare(self, &lock, run)?;
        // Contrôle de la version publiée elle-même, à son emplacement final ;
        // la précédente n'est retirée qu'après ce contrôle, sinon elle revient.
        let checked = match installed.entry_point.as_deref() {
            Some(program) => self.check_entry_point(id, program),
            None => Ok(()),
        };
        if let Err(error) = checked {
            self.store.roll_back(&lock, &installed, previous.as_deref())?;
            return Err(error);
        }
        self.store.prune(&lock)?;
        drop(lock);
        let detail = match self.inspector.refresh(id) {
            ResourceState::Present { detail, .. } => detail,
            // Une variable d'override ou un autre emplacement prioritaire masque
            // la version installée : elle est publiée et vérifiée quand même.
            _ => String::new(),
        };
        Ok(StepOutcome::Installed {
            method,
            detail: format!("{} {detail}", installed.version).trim().to_owned(),
        })
    }

    fn github_release(
        &self,
        id: ResourceId,
        release: &GithubRelease,
        lock: &ResourceLock,
        run: &mut Run<'_>,
    ) -> Result<Installed> {
        let asset = self.retry.run(run.cancel, retry_event(id, run.observer), || {
            self.github.resolve(self.http, release)
        })?;
        let version = asset.version().trim_start_matches('v').to_owned();
        let archive = self.fetch(id, &asset.url, &asset.digest, Some(asset.size), lock, run)?;
        let source = ReceiptSource {
            kind: "github_release".to_owned(),
            location: asset.url.clone(),
            digest: Some(asset.digest.to_string()),
        };
        self.unpack_and_publish(
            id,
            &archive,
            release.format,
            release.layout,
            &Publication { lock, version: &version, source },
        )
    }

    fn direct_download(
        &self,
        id: ResourceId,
        download: &DirectDownload,
        lock: &ResourceLock,
        run: &mut Run<'_>,
    ) -> Result<Installed> {
        let digest = Digest::sha256(download.sha256)?;
        let archive = self.fetch(id, download.url, &digest, None, lock, run)?;
        let source = ReceiptSource {
            kind: "download".to_owned(),
            location: download.url.to_owned(),
            digest: Some(digest.to_string()),
        };
        self.unpack_and_publish(
            id,
            &archive,
            download.format,
            download.layout,
            &Publication { lock, version: download.version, source },
        )
    }

    fn source_build(
        &self,
        id: ResourceId,
        build: &SourceBuild,
        lock: &ResourceLock,
        run: &mut Run<'_>,
    ) -> Result<Installed> {
        let digest = Digest::sha256(build.sha256)?;
        let archive = self.fetch(id, build.url, &digest, None, lock, run)?;
        let work = self.store.work_directory(lock)?;
        let sources = work.path().join("src");
        let output_dir = work.path().join("build");
        create_dir(&sources)?;
        extract(&archive, build.format, &sources, self.limits)?;
        let root = sources.join(crate::archive::safe_relative_path(build.root)?);
        if !std::fs::symlink_metadata(&root).is_ok_and(|metadata| metadata.is_dir()) {
            return Err(DepsError::new(
                ErrorKind::InvalidArchive,
                format!("dossier source {} absent de l'archive", build.root),
            ));
        }
        let jobs = std::thread::available_parallelism()
            .map(std::num::NonZero::get)
            .unwrap_or(2)
            .to_string();
        for step in build.steps {
            let command =
                self.build_command(step, &root, &output_dir, &jobs).current_dir(work.path());
            self.run_command(id, &command, run)?;
        }
        let produced = output_dir.join(crate::archive::safe_relative_path(build.output)?);
        let staging = self.store.staging(lock)?;
        let entry_point = format!("bin/{}", build.file_name);
        install_executable(&produced, &staging.path().join(&entry_point))?;
        self.check_entry_point(id, &staging.path().join(&entry_point))?;
        let installed = self.store.publish(
            lock,
            staging,
            build.version.trim_start_matches('v'),
            &self.inspector.environment().target.to_string(),
            ReceiptSource {
                kind: "build".to_owned(),
                location: format!("{}#{}", build.url, build.commit),
                digest: Some(digest.to_string()),
            },
            Some(&entry_point),
        )?;
        remove_download(&archive);
        Ok(installed)
    }

    fn build_command(
        &self,
        step: &BuildStep,
        source: &Path,
        build: &Path,
        jobs: &str,
    ) -> CommandSpec {
        // Le programme est résolu comme une ressource du catalogue (version
        // gérée, binaire explicite ou PATH) quand il en est une.
        let program = find_by_executable(step.program)
            .and_then(|spec| self.inspector.locate(spec.id))
            .map_or_else(|| PathBuf::from(step.program), |located| located.program);
        let args = step.args.iter().map(|argument| {
            argument
                .replace("{source}", &source.to_string_lossy())
                .replace("{build}", &build.to_string_lossy())
                .replace("{jobs}", jobs)
        });
        CommandSpec::new(program.into_os_string()).args(args)
    }

    /// Télécharge dans `.downloads`, ou réutilise un fichier déjà vérifié.
    fn fetch(
        &self,
        id: ResourceId,
        url: &str,
        digest: &Digest,
        size: Option<u64>,
        lock: &ResourceLock,
        run: &mut Run<'_>,
    ) -> Result<PathBuf> {
        let destination = self.store.downloads(lock)?.join(&digest.hex);
        if std::fs::symlink_metadata(&destination).is_ok() {
            if verify_file(&destination, digest, size).is_ok() {
                return Ok(destination);
            }
            std::fs::remove_file(&destination).map_err(|error| {
                DepsError::io(format!("suppression de {}", destination.display()), &error)
            })?;
        }
        let request = DownloadRequest {
            url,
            destination: &destination,
            digest,
            size,
            max_size: size.unwrap_or(MAX_UNSIZED_DOWNLOAD),
            accept: Some("application/octet-stream"),
        };
        // Progression et nouvelles tentatives sont signalées au moment où elles
        // se produisent ; les deux rappels ne s'exécutent jamais en même temps.
        let observer = std::cell::RefCell::new(&mut *run.observer);
        let mut next_report = 0_u64;
        let result = self.retry.run(
            run.cancel,
            |attempt, error, delay| {
                observer.borrow_mut().on_event(&InstallEvent::Retrying {
                    id,
                    attempt,
                    delay_ms: millis(delay),
                    reason: error.message.clone(),
                });
            },
            || {
                self.http.download(
                    &request,
                    &mut |TransferProgress { received, total }| {
                        if received >= next_report || total == Some(received) {
                            next_report = received.saturating_add(PROGRESS_STEP);
                            observer.borrow_mut().on_event(&InstallEvent::Download {
                                id,
                                received,
                                total,
                            });
                        }
                    },
                    run.cancel,
                )
            },
        );
        result.map(|()| destination)
    }

    fn unpack_and_publish(
        &self,
        id: ResourceId,
        archive: &Path,
        format: ArchiveFormat,
        layout: Layout,
        publication: &Publication<'_>,
    ) -> Result<Installed> {
        let lock = publication.lock;
        let (staging, entry_point) = match (format, layout) {
            (ArchiveFormat::Raw, Layout::Executable { file_name, .. }) => {
                let staging = self.store.staging(lock)?;
                let entry_point = format!("bin/{file_name}");
                install_executable(archive, &staging.path().join(&entry_point))?;
                (staging, entry_point)
            }
            (ArchiveFormat::Raw, Layout::Bundle { .. }) => {
                return Err(DepsError::new(
                    ErrorKind::InvalidCatalog,
                    "un fichier brut ne forme pas un bundle",
                ));
            }
            (_, Layout::Executable { path, file_name }) => {
                let work = self.store.work_directory(lock)?;
                extract(archive, format, work.path(), self.limits)?;
                let staging = self.store.staging(lock)?;
                let entry_point = format!("bin/{file_name}");
                let source = work.path().join(crate::archive::safe_relative_path(path)?);
                install_executable(&source, &staging.path().join(&entry_point))?;
                (staging, entry_point)
            }
            (_, Layout::Bundle { root, entry_point }) => {
                let work = self.store.work_directory(lock)?;
                let unpacked = work.path().join("bundle");
                create_dir(&unpacked)?;
                extract(archive, format, &unpacked, self.limits)?;
                let bundle_root = if root.is_empty() {
                    unpacked
                } else {
                    unpacked.join(crate::archive::safe_relative_path(root)?)
                };
                if !std::fs::symlink_metadata(&bundle_root).is_ok_and(|metadata| metadata.is_dir())
                {
                    return Err(DepsError::new(
                        ErrorKind::InvalidArchive,
                        format!("dossier {root} absent de l'archive"),
                    ));
                }
                (self.store.adopt(lock, &bundle_root)?, entry_point.to_owned())
            }
        };
        self.check_entry_point(id, &staging.path().join(&entry_point))?;
        let installed = self.store.publish(
            lock,
            staging,
            publication.version,
            &self.inspector.environment().target.to_string(),
            publication.source.clone(),
            Some(&entry_point),
        )?;
        remove_download(archive);
        Ok(installed)
    }

    /// Contrôle l'exécutable préparé avant de le publier.
    fn check_entry_point(&self, id: ResourceId, program: &Path) -> Result<()> {
        self.inspector.verify_program(id, program).map(drop).map_err(|reason| {
            DepsError::new(
                ErrorKind::VerificationFailed,
                format!("{} : {reason}", id.display_name()),
            )
        })
    }
}

struct Publication<'a> {
    lock: &'a ResourceLock,
    version: &'a str,
    source: ReceiptSource,
}

/// Prérequis déclarés par le candidat du catalogue qui porte cette source.
fn source_prerequisites(id: ResourceId, source: Source) -> Vec<ResourceId> {
    find(id)
        .into_iter()
        .flat_map(|spec| spec.candidates.iter())
        .find(|candidate| candidate.source == source)
        .map(|candidate| candidate.prerequisites())
        .unwrap_or_default()
}

fn retry_event<'o>(
    id: ResourceId,
    observer: &'o mut dyn InstallObserver,
) -> impl FnMut(u32, &DepsError, Duration) + 'o {
    move |attempt, error, delay| {
        observer.on_event(&InstallEvent::Retrying {
            id,
            attempt,
            delay_ms: millis(delay),
            reason: error.message.clone(),
        });
    }
}

fn millis(delay: Duration) -> u64 {
    u64::try_from(delay.as_millis()).unwrap_or(u64::MAX)
}

fn attempt_report(report: &CandidateReport, error: Option<&DepsError>) -> AttemptReport {
    AttemptReport {
        candidate: report.index,
        method: report.method,
        description: report.description.clone(),
        error: error.map(|error| error.message.clone()),
    }
}

fn create_dir(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path)
        .map_err(|error| DepsError::io(format!("création de {}", path.display()), &error))
}

/// Copie un exécutable ordinaire (jamais un lien) et le rend exécutable.
fn install_executable(source: &Path, destination: &Path) -> Result<()> {
    let metadata = std::fs::symlink_metadata(source).map_err(|_| {
        DepsError::new(ErrorKind::VerificationFailed, format!("{} est absent", source.display()))
    })?;
    if !metadata.is_file() {
        return Err(DepsError::new(
            ErrorKind::UnsafeArchive,
            format!("{} n'est pas un fichier ordinaire", source.display()),
        ));
    }
    if let Some(parent) = destination.parent() {
        create_dir(parent)?;
    }
    std::fs::copy(source, destination)
        .map_err(|error| DepsError::io(format!("copie vers {}", destination.display()), &error))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(destination, std::fs::Permissions::from_mode(0o755)).map_err(
            |error| DepsError::io(format!("droits de {}", destination.display()), &error),
        )?;
    }
    Ok(())
}

fn remove_download(archive: &Path) {
    let _ = std::fs::remove_file(archive);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::fixtures::{Item, write_tar_gz, write_zip};
    use crate::detect::Environment;
    use crate::error::NeverCancelled;
    use crate::integrity::{DigestAlgorithm, Hasher};
    use crate::model::Importance;
    use crate::process::ScriptedRunner;
    use crate::target::{Abi, Arch, Target};
    use crate::transfer::test_server::{Canned, Server};

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    struct Recorder {
        accept: bool,
        events: Vec<InstallEvent>,
        requests: Vec<(ResourceId, bool, Vec<ResourceId>)>,
    }

    impl Recorder {
        fn new(accept: bool) -> Self {
            Self { accept, events: Vec::new(), requests: Vec::new() }
        }
    }

    impl InstallObserver for Recorder {
        fn on_event(&mut self, event: &InstallEvent) {
            self.events.push(event.clone());
        }

        fn confirm_fallback(&mut self, request: &FallbackRequest<'_>) -> bool {
            self.requests.push((
                request.id,
                request.new_privileges,
                request.new_prerequisites.clone(),
            ));
            self.accept
        }
    }

    fn required(id: ResourceId) -> Root {
        Root { id, importance: Importance::Required }
    }

    fn sha256_hex(bytes: &[u8]) -> Result<String> {
        let mut hasher = Hasher::new(DigestAlgorithm::Sha256, None)?;
        hasher.update(bytes);
        Ok(hasher.finish())
    }

    fn outcome(report: &InstallReport, id: ResourceId) -> Option<&StepOutcome> {
        report.step(id).map(|step| &step.outcome)
    }

    fn failure_kind(report: &InstallReport, id: ResourceId) -> Option<ErrorKind> {
        match outcome(report, id) {
            Some(StepOutcome::Failed { kind, .. }) => Some(*kind),
            _ => None,
        }
    }

    fn release_json(tag: &str, asset: &str, size: usize, digest: &str) -> String {
        format!(
            r#"{{"tag_name":"{tag}","draft":false,"assets":[
              {{"name":"{asset}","size":{size},"browser_download_url":"@BASE@/dl/asset","digest":"sha256:{digest}"}}
            ]}}"#
        )
    }

    #[test]
    fn packages_refresh_apt_once_and_shared_packages_install_once() -> TestResult {
        let mut env = Environment::bare(Target::new(Os::Linux, Arch::X86_64, Abi::Gnu));
        env.os_release = Some("ID=ubuntu\nID_LIKE=debian\n".to_owned());
        let runner = ScriptedRunner::new();
        runner.present("apt-get");
        runner.installs("install -y --no-upgrade ffmpeg", "ffmpeg");
        runner.installs("install -y --no-upgrade ffmpeg", "ffprobe");
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path());
        let inspector = Inspector::new(&env, &runner, Some(&store));
        let plan =
            plan(&[required(ResourceId::Ffmpeg), required(ResourceId::Ffprobe)], &inspector)?;
        let http = HttpClient::new()?;
        let mut recorder = Recorder::new(true);
        let report = Installer::new(&inspector, &store, &http).execute(
            &plan,
            &mut recorder,
            &NeverCancelled,
        );

        let log = runner.log.borrow().clone();
        assert_eq!(log.len(), 2, "{log:?}");
        assert!(log.first().is_some_and(|command| command.ends_with("apt-get update")));
        assert!(log.get(1).is_some_and(|command| command.ends_with(
            "env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-upgrade ffmpeg"
        )));
        assert!(matches!(
            outcome(&report, ResourceId::Ffmpeg),
            Some(StepOutcome::Installed { method: "paquet système", .. })
        ));
        assert!(matches!(
            outcome(&report, ResourceId::Ffprobe),
            Some(StepOutcome::AlreadyPresent { .. })
        ));
        assert_eq!(report.failures().count(), 0);
        Ok(())
    }

    #[test]
    fn a_failed_package_falls_back_to_the_verified_release_without_asking() -> TestResult {
        let directory = tempfile::tempdir()?;
        let archive = directory.path().join("typst.zip");
        write_zip(
            &archive,
            &[
                ("typst-x86_64-pc-windows-msvc/typst.exe", b"binary", 0o755),
                ("typst-x86_64-pc-windows-msvc/LICENSE", b"license", 0o644),
            ],
        )?;
        let bytes = std::fs::read(&archive)?;
        let json = release_json(
            "v0.15.1",
            "typst-x86_64-pc-windows-msvc.zip",
            bytes.len(),
            &sha256_hex(&bytes)?,
        );
        let server = Server::start(
            vec![
                ("/repos/typst/typst/releases/tags/v0.15.1".to_owned(), vec![Canned::ok(json)]),
                ("/dl/asset".to_owned(), vec![Canned::ok(bytes)]),
            ],
            2,
        )?;

        let env = Environment::bare(Target::new(Os::Windows, Arch::X86_64, Abi::Msvc));
        let runner = ScriptedRunner::new();
        runner.present("winget");
        runner.push_run_result(Err(DepsError::new(ErrorKind::ProcessFailed, "winget a échoué")));
        let store_root = directory.path().join("resources");
        runner.present_under_reporting(&store_root, "typst 0.15.1 (abcdef01)");
        let store = ResourceStore::new(&store_root);
        let inspector = Inspector::new(&env, &runner, Some(&store));
        let plan = plan(&[required(ResourceId::Typst)], &inspector)?;
        let http = HttpClient::allowing_loopback_http()?;
        let installer = Installer::new(&inspector, &store, &http)
            .with_github(GithubApi { base_url: server.base.clone() });
        let mut recorder = Recorder::new(false);
        let report = installer.execute(&plan, &mut recorder, &NeverCancelled);

        assert!(recorder.requests.is_empty());
        assert!(matches!(
            outcome(&report, ResourceId::Typst),
            Some(StepOutcome::Installed { method: "release GitHub", .. })
        ));
        assert_eq!(report.step(ResourceId::Typst).map(|step| step.attempts.len()), Some(2));
        let installed =
            store.current(&resource_key(ResourceId::Typst))?.ok_or("Typst non publié")?;
        assert_eq!(installed.version, "0.15.1");
        assert!(installed.directory.join("LICENSE").is_file());
        assert_eq!(installed.entry_point, Some(installed.directory.join("typst.exe")));
        assert!(
            !installed
                .directory
                .parent()
                .ok_or("parent")?
                .join(".downloads")
                .join(sha256_hex(&std::fs::read(&archive)?)?)
                .exists()
        );
        Ok(())
    }

    fn worker_archive(directory: &Path) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let archive = directory.join("worker.tar.gz");
        write_tar_gz(
            &archive,
            &[
                Item::Dir("nemo-faster-whisper-worker-linux-x86_64"),
                Item::File(
                    "nemo-faster-whisper-worker-linux-x86_64/bin/nemo-faster-whisper-worker",
                    b"#!worker",
                    0o755,
                ),
                Item::File(
                    "nemo-faster-whisper-worker-linux-x86_64/python/bin/python3.12",
                    b"python",
                    0o755,
                ),
                Item::Symlink(
                    "nemo-faster-whisper-worker-linux-x86_64/python/bin/python3",
                    "python3.12",
                ),
            ],
        )?;
        Ok(std::fs::read(&archive)?)
    }

    struct WorkerSetup {
        _directory: tempfile::TempDir,
        server: Server,
        store_root: PathBuf,
        env: Environment,
    }

    fn worker_setup(
        published_digest: Option<&str>,
    ) -> Result<WorkerSetup, Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let bytes = worker_archive(directory.path())?;
        let digest = match published_digest {
            Some(digest) => digest.to_owned(),
            None => sha256_hex(&bytes)?,
        };
        let json = release_json(
            "v0.1.0",
            "nemo-faster-whisper-worker-v0.1.0-linux-x86_64.tar.gz",
            bytes.len(),
            &digest,
        );
        let server = Server::start(
            vec![
                (
                    "/repos/Dasero197/nemo_faster_whisper_worker/releases/latest".to_owned(),
                    vec![Canned::ok(json)],
                ),
                ("/dl/asset".to_owned(), vec![Canned::ok(bytes)]),
            ],
            4,
        )?;
        let store_root = directory.path().join("resources");
        let env = Environment::bare(Target::new(Os::Linux, Arch::X86_64, Abi::Gnu));
        Ok(WorkerSetup { _directory: directory, server, store_root, env })
    }

    // Le bundle du worker contient des liens symboliques internes (Unix seulement).
    #[cfg(unix)]
    #[test]
    fn worker_bundle_is_published_with_its_internal_links() -> TestResult {
        let setup = worker_setup(None)?;
        let runner = ScriptedRunner::new();
        runner.present_under(&setup.store_root);
        let store = ResourceStore::new(&setup.store_root);
        let inspector = Inspector::new(&setup.env, &runner, Some(&store))
            .with_health(ResourceId::FasterWhisperWorker, |_| Ok("protocole 1".to_owned()));
        let plan = plan(&[required(ResourceId::FasterWhisperWorker)], &inspector)?;
        let http = HttpClient::allowing_loopback_http()?;
        let installer = Installer::new(&inspector, &store, &http)
            .with_github(GithubApi { base_url: setup.server.base.clone() });
        let report = installer.execute(&plan, &mut Recorder::new(true), &NeverCancelled);

        assert!(
            matches!(outcome(&report, ResourceId::FasterWhisperWorker), Some(StepOutcome::Installed { detail, .. }) if detail.contains("0.1.0")),
            "{report:?}"
        );
        let installed = store
            .current(&resource_key(ResourceId::FasterWhisperWorker))?
            .ok_or("worker non publié")?;
        assert_eq!(
            installed.entry_point,
            Some(installed.directory.join("bin/nemo-faster-whisper-worker"))
        );
        let link = installed.directory.join("python/bin/python3");
        assert_eq!(std::fs::read_link(&link)?, PathBuf::from("python3.12"));
        let verified =
            store.verify(&resource_key(ResourceId::FasterWhisperWorker))?.ok_or("aucun reçu")?;
        assert!(verified.problems.is_empty(), "{:?}", verified.problems);
        Ok(())
    }

    /// Publie une version factice du worker dans le magasin.
    fn publish_fake_worker(store: &ResourceStore, version: &str) -> TestResult {
        let lock = store.lock(&resource_key(ResourceId::FasterWhisperWorker))?;
        let staging = store.staging(&lock)?;
        std::fs::write(staging.path().join("marker"), version)?;
        let source =
            ReceiptSource { kind: "test".to_owned(), location: "test".to_owned(), digest: None };
        store.publish(&lock, staging, version, "linux-x86_64-gnu", source, None)?;
        Ok(())
    }

    #[test]
    fn upgrade_leaves_an_up_to_date_resource_and_system_packages_alone() -> TestResult {
        let setup = worker_setup(None)?;
        let runner = ScriptedRunner::new();
        let store = ResourceStore::new(&setup.store_root);
        publish_fake_worker(&store, "0.1.0")?;
        let inspector = Inspector::new(&setup.env, &runner, Some(&store));
        let http = HttpClient::allowing_loopback_http()?;
        let installer = Installer::new(&inspector, &store, &http)
            .with_github(GithubApi { base_url: setup.server.base.clone() });
        let report = installer.upgrade(
            &[ResourceId::FasterWhisperWorker, ResourceId::Ffmpeg],
            &mut Recorder::new(true),
            &NeverCancelled,
        );
        assert!(
            matches!(outcome(&report, ResourceId::FasterWhisperWorker), Some(StepOutcome::AlreadyPresent { detail }) if detail.contains("0.1.0")),
            "{report:?}"
        );
        assert!(
            matches!(outcome(&report, ResourceId::Ffmpeg), Some(StepOutcome::Skipped { .. })),
            "{report:?}"
        );
        assert!(runner.log.borrow().is_empty(), "aucune commande système");
        Ok(())
    }

    // Le bundle du worker contient des liens symboliques internes (Unix seulement).
    #[cfg(unix)]
    #[test]
    fn upgrade_replaces_an_older_managed_version() -> TestResult {
        let setup = worker_setup(None)?;
        let runner = ScriptedRunner::new();
        runner.present_under(&setup.store_root);
        let store = ResourceStore::new(&setup.store_root);
        publish_fake_worker(&store, "0.0.9")?;
        let inspector = Inspector::new(&setup.env, &runner, Some(&store))
            .with_health(ResourceId::FasterWhisperWorker, |_| Ok("protocole 1".to_owned()));
        let http = HttpClient::allowing_loopback_http()?;
        let installer = Installer::new(&inspector, &store, &http)
            .with_github(GithubApi { base_url: setup.server.base.clone() });
        let report = installer.upgrade(
            &[ResourceId::FasterWhisperWorker],
            &mut Recorder::new(true),
            &NeverCancelled,
        );
        assert!(
            matches!(outcome(&report, ResourceId::FasterWhisperWorker), Some(StepOutcome::Installed { detail, .. }) if detail.contains("remplace 0.0.9")),
            "{report:?}"
        );
        let current = store.current(&resource_key(ResourceId::FasterWhisperWorker))?;
        assert_eq!(current.map(|installed| installed.version), Some("0.1.0".to_owned()));
        assert!(!setup.store_root.join("faster-whisper-worker/0.0.9").exists());
        Ok(())
    }

    #[test]
    fn integrity_mismatch_stops_without_fallback_or_publication() -> TestResult {
        let wrong = "0".repeat(64);
        let setup = worker_setup(Some(&wrong))?;
        let runner = ScriptedRunner::new();
        runner.present_under(&setup.store_root);
        let store = ResourceStore::new(&setup.store_root);
        let inspector = Inspector::new(&setup.env, &runner, Some(&store));
        let plan = plan(&[required(ResourceId::FasterWhisperWorker)], &inspector)?;
        let http = HttpClient::allowing_loopback_http()?;
        let installer = Installer::new(&inspector, &store, &http)
            .with_github(GithubApi { base_url: setup.server.base.clone() });
        let report = installer.execute(&plan, &mut Recorder::new(true), &NeverCancelled);

        assert_eq!(
            failure_kind(&report, ResourceId::FasterWhisperWorker),
            Some(ErrorKind::IntegrityMismatch)
        );
        assert!(store.current(&resource_key(ResourceId::FasterWhisperWorker))?.is_none());
        Ok(())
    }

    // Le bundle du worker contient des liens symboliques internes (Unix seulement).
    #[cfg(unix)]
    #[test]
    fn an_unhealthy_bundle_is_never_published() -> TestResult {
        let setup = worker_setup(None)?;
        let runner = ScriptedRunner::new();
        runner.present_under(&setup.store_root);
        let store = ResourceStore::new(&setup.store_root);
        let inspector = Inspector::new(&setup.env, &runner, Some(&store))
            .with_health(ResourceId::FasterWhisperWorker, |_| Err("protocole 1 absent".to_owned()));
        let plan = plan(&[required(ResourceId::FasterWhisperWorker)], &inspector)?;
        let http = HttpClient::allowing_loopback_http()?;
        let installer = Installer::new(&inspector, &store, &http)
            .with_github(GithubApi { base_url: setup.server.base.clone() });
        let report = installer.execute(&plan, &mut Recorder::new(true), &NeverCancelled);

        assert_eq!(
            failure_kind(&report, ResourceId::FasterWhisperWorker),
            Some(ErrorKind::VerificationFailed)
        );
        assert!(store.current(&resource_key(ResourceId::FasterWhisperWorker))?.is_none());
        Ok(())
    }

    #[test]
    fn a_fallback_with_new_prerequisites_needs_confirmation() -> TestResult {
        let directory = tempfile::tempdir()?;
        // Outils Xcode présents : seul CMake manque à la compilation.
        let developer = directory.path().join("Developer");
        std::fs::create_dir_all(developer.join("usr/bin"))?;
        std::fs::write(developer.join("usr/bin/clang++"), b"")?;
        std::fs::write(developer.join("usr/bin/make"), b"")?;
        let mut env = Environment::bare(Target::new(Os::Macos, Arch::Aarch64, Abi::Darwin));
        env.vars.insert("DEVELOPER_DIR".to_owned(), developer.clone().into_os_string());
        let runner = ScriptedRunner::new();
        runner.present("brew");
        runner.present_under(&developer);
        runner.push_run_result(Err(DepsError::new(ErrorKind::ProcessFailed, "brew a échoué")));
        let store = ResourceStore::new(directory.path());
        let inspector = Inspector::new(&env, &runner, Some(&store));
        let plan = plan(&[required(ResourceId::WhisperCli)], &inspector)?;
        let http = HttpClient::new()?;
        let mut recorder = Recorder::new(false);
        let report = Installer::new(&inspector, &store, &http).execute(
            &plan,
            &mut recorder,
            &NeverCancelled,
        );

        assert_eq!(failure_kind(&report, ResourceId::WhisperCli), Some(ErrorKind::ProcessFailed));
        let [(id, privileges, prerequisites)] = recorder.requests.as_slice() else {
            return Err(format!("une seule confirmation attendue : {:?}", recorder.requests).into());
        };
        assert_eq!(*id, ResourceId::WhisperCli);
        assert!(!privileges);
        assert_eq!(prerequisites, &[ResourceId::Cmake]);
        assert_eq!(runner.log.borrow().len(), 1);
        Ok(())
    }

    #[test]
    fn a_failed_prerequisite_blocks_its_dependents() -> TestResult {
        let mut env = Environment::bare(Target::new(Os::Linux, Arch::X86_64, Abi::Gnu));
        env.os_release = Some("ID=fedora\n".to_owned());
        let runner = ScriptedRunner::new();
        runner.present("dnf");
        runner.present("make");
        runner.push_run_result(Err(DepsError::new(ErrorKind::ProcessFailed, "dnf a échoué")));
        runner.installs("gcc-c++", "g++");
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path());
        let inspector = Inspector::new(&env, &runner, Some(&store));
        let plan = plan(&[required(ResourceId::WhisperCli)], &inspector)?;
        let http = HttpClient::new()?;
        let report = Installer::new(&inspector, &store, &http).execute(
            &plan,
            &mut Recorder::new(true),
            &NeverCancelled,
        );

        assert_eq!(failure_kind(&report, ResourceId::Cmake), Some(ErrorKind::ProcessFailed));
        assert!(matches!(
            outcome(&report, ResourceId::CppCompiler),
            Some(StepOutcome::Installed { .. })
        ));
        assert_eq!(
            failure_kind(&report, ResourceId::WhisperCli),
            Some(ErrorKind::MissingPrerequisite)
        );
        assert!(runner.log.borrow().iter().all(|command| !command.contains("cmake -S")));
        Ok(())
    }

    #[test]
    fn cancellation_skips_remaining_steps() -> TestResult {
        let mut env = Environment::bare(Target::new(Os::Linux, Arch::X86_64, Abi::Gnu));
        env.os_release = Some("ID=arch\n".to_owned());
        let runner = ScriptedRunner::new();
        runner.present("pacman");
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path());
        let inspector = Inspector::new(&env, &runner, Some(&store));
        let plan =
            plan(&[required(ResourceId::Ffmpeg), required(ResourceId::Tesseract)], &inspector)?;
        let http = HttpClient::new()?;
        let cancelled = || true;
        let report = Installer::new(&inspector, &store, &http).execute(
            &plan,
            &mut Recorder::new(true),
            &cancelled,
        );

        assert_eq!(report.steps.len(), 2);
        assert!(
            report.steps.iter().all(|step| matches!(step.outcome, StepOutcome::Skipped { .. }))
        );
        assert!(runner.log.borrow().is_empty());
        Ok(())
    }
}
