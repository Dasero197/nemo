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

mod build;
mod executor;
mod managed;
mod package;
mod report;
mod upgrade;

pub use report::{
    AcceptAll, AttemptReport, FallbackRequest, InstallEvent, InstallObserver, InstallReport,
    ManualReport, StepOutcome, StepReport,
};

/// Taille maximale acceptée pour un téléchargement de taille inconnue.
const MAX_UNSIZED_DOWNLOAD: u64 = 4 * 1024 * 1024 * 1024;
/// Profondeur maximale des prérequis installés pour un repli.
const MAX_FALLBACK_DEPTH: usize = 3;
/// Intervalle minimal entre deux événements de progression.
const PROGRESS_STEP: u64 = 1024 * 1024;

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
