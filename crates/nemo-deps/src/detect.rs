//! Inspection en lecture seule : localiser une ressource et contrôler sa santé.

use serde::Serialize;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::catalog::{RESOURCE_CATALOG, find};
use crate::managers::PackageManager;
use crate::model::{Probe, ResourceId, ResourceSpec, check_minimum_version};
use crate::process::{CommandRunner, CommandSpec};
use crate::store::{ResourceKey, ResourceStore};
use crate::target::{Os, Target, UnsupportedTarget};

/// Clé de stockage d'une ressource du catalogue.
#[must_use]
pub fn resource_key(id: ResourceId) -> ResourceKey {
    // Les identifiants du catalogue respectent le format des clés (testé).
    ResourceKey::from_catalog(id.as_str())
}

mod environment;
mod toolchain;

pub use environment::Environment;

/// Provenance d'une ressource trouvée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Origin {
    /// Chemin imposé par une variable d'environnement.
    Override { variable: String },
    /// Installée et gérée par Nemo.
    Managed { version: String },
    /// À côté du binaire Nemo.
    Sibling,
    /// Dans `~/.local/bin`.
    UserBin,
    /// Trouvée dans le `PATH`.
    Path,
    /// Dossier d'installation connu, hors du `PATH` (`%ProgramFiles%`).
    InstallDirectory,
    /// Outil de la chaîne de compilation de la plateforme.
    Toolchain,
}

/// État observé d'une ressource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum ResourceState {
    Present { origin: Origin, program: Option<PathBuf>, detail: String },
    Unhealthy { origin: Origin, program: Option<PathBuf>, reason: String },
    Missing,
}

impl ResourceState {
    #[must_use]
    pub const fn is_present(&self) -> bool {
        matches!(self, Self::Present { .. })
    }

    #[must_use]
    pub fn program(&self) -> Option<&Path> {
        match self {
            Self::Present { program, .. } | Self::Unhealthy { program, .. } => program.as_deref(),
            Self::Missing => None,
        }
    }
}

/// Contrôle de santé propre à une ressource, fourni par la crate qui en
/// connaît le contrat (par exemple le protocole du worker ASR). Il renvoie
/// un détail lisible, ou la raison de l'échec.
pub type HealthCheck = fn(&Path) -> Result<String, String>;

/// Exécutable localisé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    pub program: PathBuf,
    pub origin: Origin,
}

/// Inspecteur en lecture seule : n'installe, ne télécharge et ne modifie rien.
pub struct Inspector<'a> {
    env: &'a Environment,
    runner: &'a dyn CommandRunner,
    store: Option<&'a ResourceStore>,
    health: HashMap<ResourceId, HealthCheck>,
    cache: RefCell<HashMap<ResourceId, ResourceState>>,
}

impl<'a> Inspector<'a> {
    #[must_use]
    pub fn new(
        env: &'a Environment,
        runner: &'a dyn CommandRunner,
        store: Option<&'a ResourceStore>,
    ) -> Self {
        Self { env, runner, store, health: HashMap::new(), cache: RefCell::new(HashMap::new()) }
    }

    /// Ajoute un contrôle de santé propre à une ressource.
    #[must_use]
    pub fn with_health(mut self, id: ResourceId, check: HealthCheck) -> Self {
        self.health.insert(id, check);
        self
    }

    #[must_use]
    pub fn environment(&self) -> &Environment {
        self.env
    }

    #[must_use]
    pub fn runner(&self) -> &dyn CommandRunner {
        self.runner
    }

    #[must_use]
    pub fn store(&self) -> Option<&ResourceStore> {
        self.store
    }

    /// État d'une ressource (mis en cache pour la durée de l'inspecteur).
    pub fn inspect(&self, id: ResourceId) -> ResourceState {
        if let Some(state) = self.cache.borrow().get(&id) {
            return state.clone();
        }
        let state = self.observe(id);
        self.cache.borrow_mut().insert(id, state.clone());
        state
    }

    /// Nouvelle observation, après une installation.
    pub fn refresh(&self, id: ResourceId) -> ResourceState {
        self.cache.borrow_mut().remove(&id);
        self.inspect(id)
    }

    fn observe(&self, id: ResourceId) -> ResourceState {
        let Some(spec) = find(id) else {
            return ResourceState::Missing;
        };
        match spec.probe {
            Probe::Executable { name, args } => self.observe_executable(spec, name, args),
            Probe::AllExecutables { names, args } => {
                let mut first = None;
                for name in names {
                    match self.observe_executable(spec, name, args) {
                        ResourceState::Present { origin, program, .. } => {
                            first.get_or_insert((origin, program));
                        }
                        other => return other,
                    }
                }
                match first {
                    Some((origin, program)) => {
                        ResourceState::Present { origin, program, detail: names.join(", ") }
                    }
                    None => ResourceState::Missing,
                }
            }
            Probe::PackageManager(manager) => self.observe_manager(manager),
            Probe::CppCompiler => self.observe_cpp(),
            Probe::NativeBuildTools => self.observe_build_tools(),
        }
    }

    /// Localise l'exécutable principal d'une ressource sans l'exécuter.
    #[must_use]
    pub fn locate(&self, id: ResourceId) -> Option<Located> {
        let spec = find(id)?;
        let name = spec.probe.primary_executable()?;
        self.locate_executable(spec, name)
    }

    fn locate_executable(&self, spec: &ResourceSpec, name: &str) -> Option<Located> {
        let target = self.env.target;
        let file_name = target.executable_file_name(name);
        let is_primary = spec.probe.primary_executable() == Some(name);
        if is_primary {
            if let Some(variable) = spec.locate.override_env {
                if let Some(value) = self.env.vars.get(variable) {
                    return Some(Located {
                        program: PathBuf::from(value),
                        origin: Origin::Override { variable: variable.to_owned() },
                    });
                }
            }
        }
        if let Some(store) = self.store {
            if let Ok(Some(installed)) = store.current(&resource_key(spec.id)) {
                let managed = if is_primary {
                    installed.entry_point.clone()
                } else {
                    Some(installed.directory.join("bin").join(&file_name))
                };
                if let Some(program) = managed.filter(|path| regular_file(path)) {
                    return Some(Located {
                        program,
                        origin: Origin::Managed { version: installed.version },
                    });
                }
            }
        }
        if spec.locate.sibling {
            if let Some(program) = self
                .env
                .current_exe_dir
                .as_ref()
                .map(|dir| dir.join(&file_name))
                .filter(|path| regular_file(path))
            {
                return Some(Located { program, origin: Origin::Sibling });
            }
        }
        if spec.locate.user_bin && target.os != Os::Windows {
            if let Some(program) = self
                .env
                .home
                .as_ref()
                .map(|home| home.join(".local").join("bin").join(&file_name))
                .filter(|path| regular_file(path))
            {
                return Some(Located { program, origin: Origin::UserBin });
            }
        }
        let in_path =
            self.env.path_dirs.iter().map(|dir| dir.join(&file_name)).find(|path| path.is_file());
        if in_path.is_none() && target.os == Os::Windows {
            if let Some(program) = spec
                .locate
                .program_files
                .zip(self.env.vars.get("ProgramFiles"))
                .map(|(directory, root)| PathBuf::from(root).join(directory).join(&file_name))
                .filter(|path| regular_file(path))
            {
                return Some(Located { program, origin: Origin::InstallDirectory });
            }
        }
        Some(Located {
            program: in_path.unwrap_or_else(|| PathBuf::from(file_name)),
            origin: Origin::Path,
        })
    }

    fn observe_executable(&self, spec: &ResourceSpec, name: &str, args: &[&str]) -> ResourceState {
        let Some(located) = self.locate_executable(spec, name) else {
            return ResourceState::Missing;
        };
        let reachable = self
            .runner
            .probe(&CommandSpec::new(located.program.as_os_str()).args(args.iter().copied()));
        let answered = reachable.as_ref().is_some_and(|output| output.success);
        let found_somewhere = located.origin != Origin::Path || located.program.is_absolute();
        if !answered {
            let unhealthy = (found_somewhere && reachable.is_some())
                || matches!(located.origin, Origin::Override { .. } | Origin::Managed { .. });
            return if unhealthy {
                ResourceState::Unhealthy {
                    origin: located.origin,
                    program: Some(located.program),
                    reason: format!("`{name} {}` ne répond pas correctement", args.join(" ")),
                }
            } else {
                ResourceState::Missing
            };
        }
        let first_line = reachable
            .map(|output| {
                String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .find(|line| !line.trim().is_empty())
                    .unwrap_or_default()
                    .trim()
                    .to_owned()
            })
            .unwrap_or_default();
        if spec.probe.primary_executable() == Some(name) {
            if let Some(minimum) = spec.minimum_version {
                if let Err(reason) = check_minimum_version(&first_line, minimum) {
                    return ResourceState::Unhealthy {
                        origin: located.origin,
                        program: Some(located.program),
                        reason,
                    };
                }
            }
            if let Some(check) = self.health.get(&spec.id) {
                return match check(&located.program) {
                    Ok(detail) => ResourceState::Present {
                        origin: located.origin,
                        program: Some(located.program),
                        detail,
                    },
                    Err(reason) => ResourceState::Unhealthy {
                        origin: located.origin,
                        program: Some(located.program),
                        reason,
                    },
                };
            }
        }
        ResourceState::Present {
            origin: located.origin,
            program: Some(located.program),
            detail: first_line,
        }
    }

    /// Contrôle un exécutable précis (par exemple préparé avant publication) :
    /// sonde déclarée, puis contrôle de santé propre à la ressource.
    pub fn verify_program(&self, id: ResourceId, program: &Path) -> Result<String, String> {
        let spec = find(id).ok_or_else(|| format!("{} absent du catalogue", id.as_str()))?;
        let args: &[&str] = match spec.probe {
            Probe::Executable { args, .. } | Probe::AllExecutables { args, .. } => args,
            Probe::PackageManager(_) | Probe::CppCompiler | Probe::NativeBuildTools => {
                &["--version"]
            }
        };
        let output = self
            .runner
            .probe(&CommandSpec::new(program.as_os_str()).args(args.iter().copied()))
            .filter(|output| output.success)
            .ok_or_else(|| format!("{} ne répond pas à `{}`", program.display(), args.join(" ")))?;
        if let Some(minimum) = spec.minimum_version {
            check_minimum_version(&String::from_utf8_lossy(&output.stdout), minimum)?;
        }
        match self.health.get(&id) {
            Some(check) => check(program),
            None => Ok(String::from_utf8_lossy(&output.stdout)
                .lines()
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned()),
        }
    }

    fn probe_ok(&self, program: impl Into<OsString>, args: &[&str]) -> bool {
        self.runner
            .probe(&CommandSpec::new(program).args(args.iter().copied()))
            .is_some_and(|output| output.success)
    }

    fn observe_manager(&self, manager: PackageManager) -> ResourceState {
        if manager.os() != self.env.target.os {
            return ResourceState::Missing;
        }
        if self.env.target.os == Os::Linux {
            if let Some(expected) = self.env.distribution_manager() {
                if expected != manager {
                    return ResourceState::Missing;
                }
            }
        }
        if self.probe_ok(manager.program_name(), &["--version"]) {
            ResourceState::Present {
                origin: Origin::Path,
                program: Some(PathBuf::from(manager.program_name())),
                detail: manager.display_name().to_owned(),
            }
        } else {
            ResourceState::Missing
        }
    }
}

fn regular_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::{ProbeOutput, ScriptedRunner};
    use crate::store::ReceiptSource;
    use crate::target::{Abi, Arch};

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    fn linux(os_release: &str) -> Environment {
        let mut env = Environment::bare(Target::new(Os::Linux, Arch::X86_64, Abi::Gnu));
        env.os_release = Some(os_release.to_owned());
        env
    }

    #[test]
    fn every_catalog_identifier_is_a_valid_store_key() {
        for id in ResourceId::ALL {
            assert!(ResourceKey::new(id.as_str()).is_ok(), "{id:?}");
            assert_eq!(resource_key(id).as_str(), id.as_str());
        }
    }

    #[test]
    fn package_managers_must_exist_and_match_the_distribution() {
        let env = linux("ID=fedora\n");
        let runner = ScriptedRunner::new();
        runner.present("dnf");
        runner.present("apt-get");
        let inspector = Inspector::new(&env, &runner, None);
        assert!(inspector.inspect(ResourceId::Dnf).is_present());
        // apt-get installé sur Fedora n'est pas le gestionnaire de la distribution.
        assert!(!inspector.inspect(ResourceId::Apt).is_present());
        assert!(!inspector.inspect(ResourceId::Pacman).is_present());
        assert!(!inspector.inspect(ResourceId::Homebrew).is_present());
    }

    #[test]
    fn executables_are_found_through_the_path_and_probed() {
        let env = linux("ID=ubuntu\n");
        let runner = ScriptedRunner::new();
        runner.present("ffmpeg");
        runner.present("pdftotext");
        runner.present("pdfimages");
        let inspector = Inspector::new(&env, &runner, None);
        assert!(inspector.inspect(ResourceId::Ffmpeg).is_present());
        assert!(!inspector.inspect(ResourceId::Typst).is_present());
        // Poppler exige ses quatre outils.
        assert!(!inspector.inspect(ResourceId::Poppler).is_present());
    }

    #[test]
    fn a_typst_older_than_the_minimum_is_unusable() {
        let env = linux("ID=arch\n");
        let probe = |version: &str| {
            Some(ProbeOutput {
                success: true,
                stdout: format!("typst {version} (abc)").into_bytes(),
            })
        };
        let old = ScriptedRunner::new();
        old.on_probe("typst", &["--version"], probe("0.13.1"));
        let state = Inspector::new(&env, &old, None).inspect(ResourceId::Typst);
        assert!(
            matches!(&state, ResourceState::Unhealthy { reason, .. } if reason.contains("0.14.0")),
            "{state:?}"
        );
        let recent = ScriptedRunner::new();
        recent.on_probe("typst", &["--version"], probe("0.15.1"));
        assert!(Inspector::new(&env, &recent, None).inspect(ResourceId::Typst).is_present());
    }

    #[test]
    fn a_windows_installer_outside_the_path_is_found_in_program_files() -> TestResult {
        let program_files = tempfile::tempdir()?;
        let installed = program_files.path().join("Tesseract-OCR");
        std::fs::create_dir_all(&installed)?;
        std::fs::write(installed.join("tesseract.exe"), b"binary")?;
        let mut env = Environment::bare(Target::new(Os::Windows, Arch::X86_64, Abi::Msvc));
        env.vars.insert("ProgramFiles".to_owned(), program_files.path().as_os_str().to_owned());
        let runner = ScriptedRunner::new();
        runner.present_under_reporting(program_files.path(), "tesseract 5.5.3");
        let inspector = Inspector::new(&env, &runner, None);

        let located = inspector.locate(ResourceId::Tesseract).ok_or("Tesseract non localisé")?;
        assert_eq!(located.origin, Origin::InstallDirectory);
        assert_eq!(located.program, installed.join("tesseract.exe"));
        assert!(inspector.inspect(ResourceId::Tesseract).is_present());
        // Une ressource sans dossier d'installation déclaré n'y est pas cherchée.
        std::fs::create_dir_all(program_files.path().join("FFmpeg"))?;
        assert_eq!(inspector.inspect(ResourceId::Ffmpeg), ResourceState::Missing);
        Ok(())
    }

    #[test]
    fn override_wins_and_a_broken_override_is_reported_unhealthy() {
        let mut env = linux("ID=fedora\n");
        env.vars
            .insert("NEMO_WHISPER_CLI_BIN".to_owned(), OsString::from("/opt/whisper/whisper-cli"));
        let runner = ScriptedRunner::new();
        runner.present("whisper-cli");
        let inspector = Inspector::new(&env, &runner, None);
        let state = inspector.inspect(ResourceId::WhisperCli);
        assert!(matches!(state, ResourceState::Present { origin: Origin::Override { .. }, .. }));

        let broken = ScriptedRunner::new();
        broken.on_probe(
            "/opt/whisper/whisper-cli",
            &["--version"],
            Some(ProbeOutput { success: false, stdout: Vec::new() }),
        );
        let inspector = Inspector::new(&env, &broken, None);
        assert!(matches!(
            inspector.inspect(ResourceId::WhisperCli),
            ResourceState::Unhealthy { .. }
        ));
    }

    #[test]
    fn managed_installation_is_located_before_the_path_and_health_is_delegated() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path());
        let key = resource_key(ResourceId::FasterWhisperWorker);
        let lock = store.lock(&key)?;
        let staging = store.staging(&lock)?;
        std::fs::create_dir(staging.path().join("bin"))?;
        std::fs::write(staging.path().join("bin/nemo-faster-whisper-worker"), b"launcher")?;
        let source = ReceiptSource {
            kind: "github_release".to_owned(),
            location: "x".to_owned(),
            digest: None,
        };
        store.publish(
            &lock,
            staging,
            "v0.1.0",
            "linux",
            source,
            Some("bin/nemo-faster-whisper-worker"),
        )?;
        drop(lock);

        let env = linux("ID=fedora\n");
        let runner = ScriptedRunner::new();
        runner.present("nemo-faster-whisper-worker");
        let healthy: HealthCheck = |_| Ok("protocole 1".to_owned());
        let inspector = Inspector::new(&env, &runner, Some(&store))
            .with_health(ResourceId::FasterWhisperWorker, healthy);
        let state = inspector.inspect(ResourceId::FasterWhisperWorker);
        assert!(
            matches!(&state, ResourceState::Present { origin: Origin::Managed { version }, detail, .. } if version == "v0.1.0" && detail == "protocole 1")
        );

        let unhealthy: HealthCheck = |_| Err("protocole 1 non pris en charge".to_owned());
        let inspector = Inspector::new(&env, &runner, Some(&store))
            .with_health(ResourceId::FasterWhisperWorker, unhealthy);
        assert!(matches!(
            inspector.inspect(ResourceId::FasterWhisperWorker),
            ResourceState::Unhealthy { .. }
        ));
        Ok(())
    }

    #[test]
    fn toolchains_are_platform_specific() {
        let env = linux("ID=fedora\n");
        let runner = ScriptedRunner::new();
        runner.present("g++");
        runner.present("make");
        let inspector = Inspector::new(&env, &runner, None);
        assert!(inspector.inspect(ResourceId::CppCompiler).is_present());
        assert!(inspector.inspect(ResourceId::NativeBuildTools).is_present());

        let windows = Environment::bare(Target::new(Os::Windows, Arch::X86_64, Abi::Msvc));
        let inspector = Inspector::new(&windows, &runner, None);
        assert!(!inspector.inspect(ResourceId::CppCompiler).is_present());
    }
}
