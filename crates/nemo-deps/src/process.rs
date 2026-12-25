//! Exécution de programmes externes : appel direct avec arguments séparés,
//! jamais de shell, annulation coopérative et délai borné pour les sondes.
//!
//! Une sonde tourne dans son propre groupe de processus, supervisé : délai dépassé,
//! arrêt demandé ou descendant qui garde le tube ouvert, tout le groupe est terminé.
//! Une commande d'installation reste au premier plan du terminal (sudo y demande un
//! mot de passe, et un enfant isolé serait suspendu en lisant le terminal) : Ctrl+C
//! l'atteint avec tout son groupe, et une annulation programmée termine l'enfant direct.

#[cfg(any(test, feature = "test-support"))]
use std::cell::RefCell;
#[cfg(any(test, feature = "test-support"))]
use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use crate::error::{Cancellation, DepsError, ErrorKind, Result};

/// Commande structurée : programme, arguments, dossier et environnement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSpec {
    pub program: OsString,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(OsString, OsString)>,
    /// Lancer avec les droits administrateur (sudo sous Unix).
    pub elevate: bool,
}

impl CommandSpec {
    pub fn new(program: impl Into<OsString>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            env: Vec::new(),
            elevate: false,
        }
    }

    #[must_use]
    pub fn arg(mut self, argument: impl Into<OsString>) -> Self {
        self.args.push(argument.into());
        self
    }

    #[must_use]
    pub fn args<I, S>(mut self, arguments: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        self.args.extend(arguments.into_iter().map(Into::into));
        self
    }

    #[must_use]
    pub fn current_dir(mut self, directory: impl Into<PathBuf>) -> Self {
        self.cwd = Some(directory.into());
        self
    }

    #[must_use]
    pub fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    #[must_use]
    pub fn elevated(mut self) -> Self {
        self.elevate = true;
        self
    }

    /// Arguments sous forme de texte, pour les rapports et les tests.
    #[must_use]
    pub fn argument_strings(&self) -> Vec<String> {
        self.args.iter().map(|argument| argument.to_string_lossy().into_owned()).collect()
    }

    /// Ligne lisible de la commande (sans interprétation shell).
    #[must_use]
    pub fn rendered(&self) -> String {
        let mut parts = Vec::with_capacity(self.args.len().saturating_add(2));
        if self.elevate {
            parts.push("sudo".to_owned());
        }
        parts.push(self.program.to_string_lossy().into_owned());
        parts.extend(self.argument_strings());
        parts.join(" ")
    }
}

/// Sortie capturée d'une sonde.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeOutput {
    pub success: bool,
    pub stdout: Vec<u8>,
}

/// Lanceur de programmes, remplaçable dans les tests.
pub trait CommandRunner {
    /// Lance une sonde sans entrée standard et capture sa sortie. `None` si
    /// le programme est introuvable, ne démarre pas ou dépasse le délai.
    fn probe(&self, command: &CommandSpec) -> Option<ProbeOutput>;

    /// Lance une commande d'installation, sorties visibles par l'utilisateur.
    fn run(&self, command: &CommandSpec, cancel: &dyn Cancellation) -> Result<()>;
}

/// Lanceur réel.
#[derive(Debug, Clone, Copy)]
pub struct SystemRunner {
    pub probe_timeout: Duration,
    /// Destination de la sortie standard des outils lancés (apt, brew, cmake…).
    /// Fournie par l'application, qui garde la maîtrise de ses sorties ; à
    /// défaut, la sortie standard est héritée.
    pub tool_output: Option<fn() -> Stdio>,
}

impl Default for SystemRunner {
    fn default() -> Self {
        Self { probe_timeout: Duration::from_secs(20), tool_output: None }
    }
}

impl SystemRunner {
    fn command(command: &CommandSpec, elevate_with_sudo: bool) -> Command {
        let mut process = if elevate_with_sudo {
            let mut sudo = Command::new("sudo");
            sudo.arg("--").arg(&command.program);
            sudo
        } else {
            Command::new(&command.program)
        };
        process.args(&command.args);
        if let Some(directory) = &command.cwd {
            process.current_dir(directory);
        }
        // Les clés d'API de l'utilisateur ne regardent ni sudo ni les gestionnaires.
        nemo_shutdown::process::scrub_secrets(&mut process);
        for (key, value) in &command.env {
            process.env(key, value);
        }
        process
    }

    fn needs_sudo(&self, command: &CommandSpec) -> bool {
        command.elevate && cfg!(unix) && !self.is_root()
    }

    fn is_root(&self) -> bool {
        if !cfg!(unix) {
            return false;
        }
        self.probe(&CommandSpec::new("id").arg("-u")).is_some_and(|output| {
            output.success && String::from_utf8_lossy(&output.stdout).trim() == "0"
        })
    }
}

impl CommandRunner for SystemRunner {
    fn probe(&self, command: &CommandSpec) -> Option<ProbeOutput> {
        use nemo_shutdown::process::{
            CapturePolicy, ReaderLimits, ReaderWait, isolate, spawn_capture, supervise,
            wait_for_readers,
        };
        let mut process = Self::command(command, false);
        process.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        // Groupe propre : un script d'enveloppe qui laisse un descendant derrière lui
        // (shims asdf, mise, nix...) ne retient ni la sonde ni Ctrl+C.
        isolate(&mut process);
        let mut child = spawn(&mut process).ok()?;
        let guard = supervise("sonde d'un outil externe", &child);
        let Some(stdout) = child.stdout.take() else {
            guard.terminate();
            let _ = child.wait();
            return None;
        };
        // Une sonde n'a pas besoin de plus de 4 Mio de sortie.
        let reader = spawn_capture(stdout, CapturePolicy::Complete { max: 4 * 1024 * 1024 });
        let started = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None)
                    if started.elapsed() >= self.probe_timeout
                        || nemo_shutdown::token().is_requested() =>
                {
                    guard.terminate();
                    let _ = child.wait();
                    wait_for_readers(&guard, || reader.is_finished(), ReaderLimits::standard());
                    return None;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(_) => {
                    guard.terminate();
                    let _ = child.wait();
                    return None;
                }
            }
        };
        // Le programme a fini, mais un descendant peut garder le tube ouvert : après
        // un délai de grâce le groupe est terminé (le tube se ferme alors), et le
        // lecteur est abandonné plutôt qu'attendu si le tube reste tenu.
        let wait = wait_for_readers(&guard, || reader.is_finished(), ReaderLimits::standard());
        if wait != ReaderWait::Finished {
            return None;
        }
        let capture = reader.join().ok()?.ok()?;
        Some(ProbeOutput { success: status.success(), stdout: capture.bytes() })
    }

    fn run(&self, command: &CommandSpec, cancel: &dyn Cancellation) -> Result<()> {
        let sudo = self.needs_sudo(command);
        if sudo {
            if self.probe(&CommandSpec::new("sudo").arg("--version")).is_none() {
                return Err(DepsError::new(
                    ErrorKind::PermissionDenied,
                    format!(
                        "{} demande les droits administrateur, mais sudo est introuvable ; relance avec un compte autorisé ou installe le paquet manuellement",
                        command.program.to_string_lossy()
                    ),
                ));
            }
            // Les droits sont obtenus avant la commande : un refus arrête tout,
            // au lieu de passer pour l'échec d'une méthode et d'enchaîner un repli.
            let mut validate = Command::new("sudo");
            validate.arg("-v");
            let status = self.wait_for(validate, "sudo -v", cancel)?;
            if !status.success() {
                return Err(DepsError::new(
                    ErrorKind::PermissionDenied,
                    format!(
                        "droits administrateur refusés ; `{}` n'a pas été lancé",
                        command.rendered()
                    ),
                ));
            }
        }
        let status = self.wait_for(Self::command(command, sudo), &command.rendered(), cancel)?;
        if status.success() {
            Ok(())
        } else {
            Err(DepsError::new(
                ErrorKind::ProcessFailed,
                format!("`{}` a échoué ({status})", command.rendered()),
            ))
        }
    }
}

impl SystemRunner {
    /// Lance une commande visible par l'utilisateur et attend sa fin.
    fn wait_for(
        &self,
        mut process: Command,
        display: &str,
        cancel: &dyn Cancellation,
    ) -> Result<ExitStatus> {
        let program = process.get_program().to_owned();
        let stdout = self.tool_output.map_or_else(Stdio::inherit, |output| output());
        process.stdin(Stdio::inherit()).stdout(stdout).stderr(Stdio::inherit());
        let mut child = spawn(&mut process).map_err(|error| spawn_error(&program, &error))?;
        loop {
            if cancel.is_cancelled() {
                let _ = child.kill();
                let _ = child.wait();
                return Err(DepsError::cancelled());
            }
            match child.try_wait() {
                Ok(Some(status)) => return Ok(status),
                Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                Err(error) => {
                    return Err(DepsError::io(format!("attente de `{display}`"), &error));
                }
            }
        }
    }
}

/// Lance le processus. Un exécutable tout juste écrit peut être encore ouvert en
/// écriture par un processus qu'un autre fil vient de créer, le temps que ce
/// dernier s'exécute : le système refuse alors de le lancer (`ETXTBSY`). Seule
/// cette erreur est réessayée, brièvement.
fn spawn(process: &mut Command) -> std::io::Result<Child> {
    let mut retries_remaining = 10;
    loop {
        match process.spawn() {
            Err(error) if is_text_file_busy(&error) && retries_remaining > 0 => {
                retries_remaining -= 1;
                std::thread::sleep(Duration::from_millis(25));
            }
            result => return result,
        }
    }
}

fn is_text_file_busy(error: &std::io::Error) -> bool {
    #[cfg(unix)]
    {
        error.raw_os_error() == Some(26) // ETXTBSY sur les systèmes Unix ciblés.
    }
    #[cfg(not(unix))]
    {
        let _ = error;
        false
    }
}

fn spawn_error(program: &OsStr, error: &std::io::Error) -> DepsError {
    let name = program.to_string_lossy();
    match error.kind() {
        std::io::ErrorKind::NotFound => {
            DepsError::new(ErrorKind::ProgramNotFound, format!("programme introuvable : {name}"))
        }
        std::io::ErrorKind::PermissionDenied => DepsError::new(
            ErrorKind::PermissionDenied,
            format!("exécution de {name} refusée par le système"),
        ),
        _ => DepsError::io(format!("lancement de {name}"), error),
    }
}

/// Recherche un programme dans le `PATH` sans l'exécuter.
#[must_use]
pub fn find_in_path(program: &str) -> Option<PathBuf> {
    let candidate = Path::new(program);
    if candidate.components().count() > 1 {
        return candidate.is_file().then(|| candidate.to_path_buf());
    }
    let path = std::env::var_os("PATH")?;
    let extensions: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE;.CMD;.BAT".to_owned())
            .split(';')
            .filter(|extension| !extension.is_empty())
            .map(str::to_ascii_lowercase)
            .collect()
    } else {
        Vec::new()
    };
    std::env::split_paths(&path)
        .find_map(|directory| resolve_in_directory(&directory, program, &extensions))
}

/// Résout `program` dans un dossier. Sans extensions exécutables (hors Windows),
/// seul le nom exact compte. Avec elles (Windows, `PATHEXT`), un nom qui n'en
/// porte pas essaie d'abord chaque suffixe : le script sans extension posé à
/// côté de `code.cmd` (VS Code, shims npm) n'est pas exécutable par
/// `CreateProcess` et ne doit jamais l'emporter.
fn resolve_in_directory(directory: &Path, program: &str, extensions: &[String]) -> Option<PathBuf> {
    let direct = directory.join(program);
    if extensions.is_empty() {
        return direct.is_file().then_some(direct);
    }
    let lowered = program.to_ascii_lowercase();
    if extensions.iter().any(|extension| lowered.ends_with(extension.as_str())) && direct.is_file()
    {
        return Some(direct);
    }
    extensions.iter().find_map(|extension| {
        let with_extension = directory.join(format!("{program}{extension}"));
        with_extension.is_file().then_some(with_extension)
    })
}

/// Lanceur scripté pour les tests : réponses de sondes par programme et
/// journal des commandes d'installation.
#[cfg(any(test, feature = "test-support"))]
type ScriptedProbe = (String, Vec<String>, Option<ProbeOutput>);

#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Default)]
pub struct ScriptedRunner {
    probes: RefCell<Vec<ScriptedProbe>>,
    run_results: RefCell<VecDeque<Result<()>>>,
    effects: RefCell<Vec<(String, String)>>,
    roots: RefCell<Vec<(PathBuf, Vec<u8>)>>,
    pub log: RefCell<Vec<String>>,
}

#[cfg(any(test, feature = "test-support"))]
impl ScriptedRunner {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Déclare la réponse d'une sonde `program args…`.
    pub fn on_probe(&self, program: &str, args: &[&str], output: Option<ProbeOutput>) {
        self.probes.borrow_mut().push((
            program.to_owned(),
            args.iter().map(|argument| (*argument).to_owned()).collect(),
            output,
        ));
    }

    /// Déclare un programme qui répond avec succès à n'importe quels arguments.
    pub fn present(&self, program: &str) {
        self.probes.borrow_mut().push((
            program.to_owned(),
            vec!["*".to_owned()],
            Some(ProbeOutput { success: true, stdout: Vec::new() }),
        ));
    }

    /// Tout programme situé sous `root` répond avec succès.
    pub fn present_under(&self, root: &Path) {
        self.present_under_reporting(root, "ok");
    }
    /// Comme [`Self::present_under`], avec la sortie que la sonde doit afficher
    /// (utile quand le catalogue impose une version minimale).
    pub fn present_under_reporting(&self, root: &Path, output: &str) {
        self.roots.borrow_mut().push((root.to_path_buf(), format!("{output}\n").into_bytes()));
    }

    /// Après une commande réussie contenant `fragment`, `program` répond.
    pub fn installs(&self, fragment: &str, program: &str) {
        self.effects.borrow_mut().push((fragment.to_owned(), program.to_owned()));
    }

    /// Prochain résultat d'une commande d'installation (succès par défaut).
    pub fn push_run_result(&self, result: Result<()>) {
        self.run_results.borrow_mut().push_back(result);
    }
}

#[cfg(any(test, feature = "test-support"))]
impl CommandRunner for ScriptedRunner {
    fn probe(&self, command: &CommandSpec) -> Option<ProbeOutput> {
        if let Some((_, stdout)) = self
            .roots
            .borrow()
            .iter()
            .find(|(root, _)| Path::new(&command.program).starts_with(root))
        {
            return Some(ProbeOutput { success: true, stdout: stdout.clone() });
        }
        let program = command.program.to_string_lossy();
        let args = command.argument_strings();
        self.probes
            .borrow()
            .iter()
            .rev()
            .find(|(expected_program, expected_args, _)| {
                let same_program = *expected_program == program
                    || Path::new(program.as_ref())
                        .file_name()
                        .is_some_and(|name| name.to_string_lossy() == *expected_program);
                same_program
                    && (expected_args.first().is_some_and(|first| first == "*")
                        || *expected_args == args)
            })
            .and_then(|(_, _, output)| output.clone())
    }

    fn run(&self, command: &CommandSpec, cancel: &dyn Cancellation) -> Result<()> {
        if cancel.is_cancelled() {
            return Err(DepsError::cancelled());
        }
        let display = command.rendered();
        self.log.borrow_mut().push(display.clone());
        let result = self.run_results.borrow_mut().pop_front().unwrap_or(Ok(()));
        if result.is_ok() {
            let effects = self.effects.borrow().clone();
            for (fragment, program) in effects {
                if display.contains(&fragment) {
                    self.present(&program);
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::NeverCancelled;

    #[test]
    fn display_shows_elevation_without_shell_quoting() {
        let command = CommandSpec::new("dnf").args(["install", "-y", "ffmpeg-free"]).elevated();
        assert_eq!(command.rendered(), "sudo dnf install -y ffmpeg-free");
    }

    #[test]
    fn scripted_runner_answers_probes_and_logs_runs() {
        let runner = ScriptedRunner::new();
        runner.present("git");
        runner.on_probe("cmake", &["--version"], None);
        assert!(runner.probe(&CommandSpec::new("git").arg("--version")).is_some());
        assert!(runner.probe(&CommandSpec::new("cmake").arg("--version")).is_none());
        assert!(runner.probe(&CommandSpec::new("unknown")).is_none());
        runner.push_run_result(Err(DepsError::new(ErrorKind::ProcessFailed, "échec")));
        let command = CommandSpec::new("brew").arg("install").arg("ffmpeg");
        assert!(runner.run(&command, &NeverCancelled).is_err());
        assert!(runner.run(&command, &NeverCancelled).is_ok());
        assert_eq!(runner.log.borrow().len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn system_runner_probes_real_programs_and_reports_missing_ones() {
        let runner = SystemRunner::default();
        let output = runner.probe(&CommandSpec::new("printf").arg("ok"));
        assert_eq!(output.map(|output| output.stdout), Some(b"ok".to_vec()));
        assert!(runner.probe(&CommandSpec::new("nemo-programme-inexistant")).is_none());
        let error = runner
            .run(&CommandSpec::new("nemo-programme-inexistant"), &NeverCancelled)
            .err()
            .map(|error| error.kind);
        assert_eq!(error, Some(ErrorKind::ProgramNotFound));
        let failed = runner.run(&CommandSpec::new("false"), &NeverCancelled).err().map(|e| e.kind);
        assert_eq!(failed, Some(ErrorKind::ProcessFailed));
    }

    /// Un programme encore ouvert en écriture ne se lance pas (`ETXTBSY`) : la
    /// sonde attend qu'il soit refermé au lieu de le déclarer muet.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_probe_waits_for_a_program_still_open_for_writing()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        use std::io::Write as _;
        use std::os::unix::fs::PermissionsExt as _;
        let directory = tempfile::tempdir()?;
        let program = directory.path().join("outil");
        let mut file = std::fs::File::create(&program)?;
        file.write_all(b"#!/bin/sh\necho 'outil 1.0'\n")?;
        file.set_permissions(std::fs::Permissions::from_mode(0o755))?;
        assert!(
            Command::new(&program).spawn().err().is_some_and(|error| is_text_file_busy(&error)),
            "le système doit refuser un exécutable ouvert en écriture"
        );
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            drop(file);
        });
        let output = SystemRunner::default().probe(&CommandSpec::new(&program).arg("--version"));
        release.join().map_err(|_| "le fil de fermeture a paniqué")?;
        assert_eq!(output.map(|output| output.stdout), Some(b"outil 1.0\n".to_vec()));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn probes_are_killed_after_their_deadline() {
        let runner =
            SystemRunner { probe_timeout: Duration::from_millis(200), ..SystemRunner::default() };
        let started = Instant::now();
        assert!(runner.probe(&CommandSpec::new("sleep").arg("5")).is_none());
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    /// Écrit un programme factice exécutable dans `directory`.
    #[cfg(target_os = "linux")]
    fn fake_program(
        directory: &Path,
        name: &str,
        body: &str,
    ) -> std::result::Result<PathBuf, Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt as _;
        let path = directory.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n"))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        Ok(path)
    }

    /// Vrai si un processus dont la ligne de commande contient `marker` tourne encore.
    #[cfg(target_os = "linux")]
    fn marker_alive(marker: &str) -> bool {
        std::fs::read_dir("/proc").into_iter().flatten().flatten().any(|entry| {
            std::fs::read(entry.path().join("cmdline"))
                .is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains(marker))
        })
    }

    /// Un script d'enveloppe qui laisse un descendant tenir la sortie ne bloque pas la
    /// sonde : la sortie est rendue et le descendant est terminé.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_descendant_holding_the_pipe_does_not_hang_the_probe()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let marker = format!("301{}", std::process::id());
        let program = fake_program(
            directory.path(),
            "enveloppe",
            &format!("sleep {marker} &\necho version 1.0"),
        )?;
        let started = Instant::now();
        let output = SystemRunner::default().probe(&CommandSpec::new(&program));
        assert!(started.elapsed() < Duration::from_secs(10), "la sonde a bloqué");
        assert_eq!(output.map(|output| output.stdout), Some(b"version 1.0\n".to_vec()));
        std::thread::sleep(Duration::from_millis(200));
        assert!(!marker_alive(&format!("sleep\0{marker}")), "le descendant a survécu");
        Ok(())
    }

    /// Un programme qui dépasse le délai est terminé avec ses descendants.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_probe_past_its_deadline_ends_the_whole_group()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let marker = format!("302{}", std::process::id());
        let program = fake_program(
            directory.path(),
            "lent",
            &format!("sleep {marker} &\nsleep {marker}\necho jamais"),
        )?;
        let runner =
            SystemRunner { probe_timeout: Duration::from_millis(300), ..SystemRunner::default() };
        let started = Instant::now();
        assert!(runner.probe(&CommandSpec::new(&program)).is_none());
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(200));
        assert!(!marker_alive(&format!("sleep\0{marker}")), "un descendant a survécu");
        Ok(())
    }

    #[test]
    fn windows_resolution_prefers_the_extension_over_the_bare_script()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        std::fs::write(directory.path().join("ed"), b"#!/bin/sh\n")?;
        std::fs::write(directory.path().join("ed.cmd"), b"@echo off\n")?;
        std::fs::write(directory.path().join("seul"), b"x")?;
        std::fs::write(directory.path().join("prog.exe"), b"x")?;
        let extensions = vec![".exe".to_owned(), ".cmd".to_owned()];
        assert_eq!(
            resolve_in_directory(directory.path(), "ed", &extensions),
            Some(directory.path().join("ed.cmd"))
        );
        // Un nom nu sans suffixe exécutable correspondant n'est pas accepté.
        assert_eq!(resolve_in_directory(directory.path(), "seul", &extensions), None);
        // Un nom qui porte déjà une extension de PATHEXT reste pris tel quel.
        assert_eq!(
            resolve_in_directory(directory.path(), "prog.exe", &extensions),
            Some(directory.path().join("prog.exe"))
        );
        // Hors Windows (aucune extension) : le nom exact.
        assert_eq!(
            resolve_in_directory(directory.path(), "ed", &[]),
            Some(directory.path().join("ed"))
        );
        Ok(())
    }
}
