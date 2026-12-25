//! Processus enfants : isolation des signaux du terminal et arrêt à la demande.
//!
//! Sans précaution, Ctrl+C atteint tous les processus du groupe de premier plan :
//! Whisper ou FFmpeg mourraient pendant que Nemo demande encore s'il faut quitter,
//! et un « non » arriverait trop tard. [`isolate`] place l'enfant dans son propre
//! groupe ; c'est alors Nemo qui décide de l'arrêter.
//!
//! ```no_run
//! use std::process::{Command, Stdio};
//!
//! let mut command = Command::new("ffmpeg");
//! command.stdin(Stdio::null()); // un enfant isolé ne doit pas lire le terminal
//! nemo_shutdown::process::isolate(&mut command);
//! let mut child = command.spawn()?;
//! let guard = nemo_shutdown::process::supervise("normalisation FFmpeg", &child);
//! loop {
//!     if child.try_wait()?.is_some() {
//!         break;
//!     }
//!     if nemo_shutdown::token().is_requested() {
//!         guard.terminate(); // tout le groupe, petits-enfants compris
//!         let _status = child.wait()?;
//!         break;
//!     }
//!     std::thread::sleep(std::time::Duration::from_millis(100));
//! }
//! # Ok::<(), std::io::Error>(())
//! ```
//!
//! Un enfant supervisé compte comme une [`Activity`]. S'il tourne
//! encore quand le processus se termine (délai dépassé, arrêt forcé), le
//! superviseur termine son groupe avant de quitter : aucun orphelin.
//!
//! Ses flux se lisent avec [`spawn_capture`], qui garde le début et la fin
//! ([`HeadTailCapture`]) : la ligne d'erreur finale n'est jamais perdue.

use std::process::{Child, Command, Stdio};
use std::sync::Arc;

use crate::{Activity, Controller};

mod capture;
mod secrets;

pub use capture::{
    CapturePolicy, DIAGNOSTIC_HEAD_BYTES, DIAGNOSTIC_TAIL_BYTES, HeadTailCapture, exit_phrase,
    failure_message, spawn_capture,
};
pub use secrets::{is_secret_env_name, register_secret_env, restrict_environment, scrub_secrets};

/// Place l'enfant dans son propre groupe de processus : Ctrl+C dans le terminal
/// ne l'atteint plus. Réservé aux processus non interactifs ; l'appelant ne doit
/// pas lui laisser l'entrée standard du terminal (sinon il serait suspendu en
/// tentant de la lire depuis l'arrière-plan).
pub fn isolate(command: &mut Command) -> &mut Command {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }
    command
}

/// Délais de l'attente des lecteurs de flux d'un enfant terminé.
#[derive(Debug, Clone, Copy)]
pub struct ReaderLimits {
    /// Temps laissé aux flux pour se fermer après la fin de l'enfant, avant de
    /// terminer les processus qu'il aurait laissés derrière lui.
    pub grace: std::time::Duration,
    /// Temps laissé aux flux, une fois le groupe terminé, avant d'y renoncer.
    pub abandon: std::time::Duration,
    /// Échéance globale de l'opération, si elle en a une.
    pub deadline: Option<std::time::Instant>,
}

impl ReaderLimits {
    /// Deux secondes de grâce, deux secondes avant d'abandonner, sans échéance.
    #[must_use]
    pub const fn standard() -> Self {
        Self {
            grace: std::time::Duration::from_secs(2),
            abandon: std::time::Duration::from_secs(2),
            deadline: None,
        }
    }
}

/// Issue de [`wait_for_readers`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReaderWait {
    /// Tous les lecteurs ont fini : les joindre est immédiat.
    Finished,
    /// Un arrêt a été demandé ; le groupe de l'enfant a été terminé.
    Interrupted,
    /// L'échéance est passée ; le groupe de l'enfant a été terminé.
    TimedOut,
    /// Un processus laissé derrière l'enfant garde ses flux ouverts malgré la
    /// fin de son groupe : les lecteurs sont abandonnés, pas attendus.
    Abandoned,
}

/// Attend, sans jamais bloquer indéfiniment, que les lecteurs de flux d'un
/// enfant déjà terminé aient fini (`finished` répond vrai). Un descendant qui
/// garde les tubes ouverts ne doit pas suspendre Ctrl+C : après
/// [`ReaderLimits::grace`] le groupe est terminé, puis après
/// [`ReaderLimits::abandon`] les lecteurs sont abandonnés. Un arrêt demandé ou
/// l'échéance terminent le groupe aussitôt.
pub fn wait_for_readers(
    guard: &ChildGuard,
    finished: impl Fn() -> bool,
    limits: ReaderLimits,
) -> ReaderWait {
    let shutdown = crate::token();
    wait_for_readers_until(guard, finished, limits, || shutdown.is_requested())
}

/// Comme [`wait_for_readers`], mais l'arrêt demandé est lu par `interrupted` :
/// l'appelant peut ainsi le substituer (tests, jeton propre à une opération).
pub fn wait_for_readers_until(
    guard: &ChildGuard,
    finished: impl Fn() -> bool,
    limits: ReaderLimits,
    interrupted: impl Fn() -> bool,
) -> ReaderWait {
    let exited = std::time::Instant::now();
    let poll = std::time::Duration::from_millis(10);
    let drain = |patience: std::time::Duration| {
        let started = std::time::Instant::now();
        while !finished() && started.elapsed() < patience {
            std::thread::sleep(poll);
        }
    };
    let mut group_terminated = false;
    loop {
        if finished() {
            return ReaderWait::Finished;
        }
        if interrupted() {
            guard.terminate();
            drain(limits.abandon);
            return ReaderWait::Interrupted;
        }
        if limits.deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            guard.terminate();
            drain(limits.abandon);
            return ReaderWait::TimedOut;
        }
        if !group_terminated && exited.elapsed() >= limits.grace {
            guard.terminate();
            group_terminated = true;
        } else if group_terminated && exited.elapsed() >= limits.grace + limits.abandon {
            return ReaderWait::Abandoned;
        }
        std::thread::sleep(poll);
    }
}

/// Joint un fil au plus `patience` : `None` si le fil tourne encore (il est
/// alors laissé de côté, jamais attendu).
pub fn join_within<T>(
    handle: std::thread::JoinHandle<T>,
    patience: std::time::Duration,
) -> Option<std::thread::Result<T>> {
    let started = std::time::Instant::now();
    while !handle.is_finished() && started.elapsed() < patience {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    handle.is_finished().then(|| handle.join())
}

/// Supervise un enfant lancé sur le contrôleur global ; voir [`Controller::supervise`].
pub fn supervise(label: impl Into<String>, child: &Child) -> ChildGuard {
    crate::global().supervise(label, child)
}

/// Enfant supervisé. Il est retiré de la liste quand la garde est détruite.
#[must_use = "l'enfant n'est plus supervisé dès que la garde est détruite : écris `let guard = …`"]
pub struct ChildGuard {
    controller: Arc<Controller>,
    id: u64,
    pid: u32,
    _activity: Activity,
}

impl ChildGuard {
    /// Termine l'enfant et tout son groupe (petits-enfants compris). L'appelant
    /// récupère ensuite le statut avec `child.wait()`.
    pub fn terminate(&self) {
        terminate_group(self.pid);
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.controller.release_child(self.id);
    }
}

impl Controller {
    /// Supervise un enfant : il compte comme une activité et son groupe est
    /// terminé si le processus quitte avant lui.
    pub fn supervise(self: &Arc<Self>, label: impl Into<String>, child: &Child) -> ChildGuard {
        let pid = child.id();
        let activity = self.activity(label);
        let id = self.register_child(pid);
        ChildGuard { controller: Arc::clone(self), id, pid, _activity: activity }
    }
}

/// Issue d'un enfant lancé au premier plan avec [`foreground_child`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildOutcome {
    /// Terminé avec succès.
    Success,
    /// Échoué avec ce code (128 + numéro du signal s'il a été tué par un signal).
    Failed(i32),
    /// Interrompu par Ctrl+C, ou arrêt de Nemo demandé (SIGTERM, fermeture du
    /// terminal) : l'appelant s'arrête là, sans lancer la suite.
    Interrupted,
}

/// Lance un enfant **au premier plan** et attend sa fin : un programme
/// interactif ou qui affiche sa propre progression (installateur, éditeur,
/// sous-commande `nemo`), qui garde le terminal de Nemo.
///
/// Tant qu'il tourne, Ctrl+C lui appartient : il le reçoit du terminal et en
/// décide, Nemo ne pose aucune question et ne quitte pas. SIGTERM et la
/// fermeture du terminal lui sont transmis ; Nemo attend sa fin
/// ([`crate::ShutdownPolicy::activity_grace`] au plus), puis quitte. Si Nemo
/// quitte avant lui, il est terminé : aucun orphelin.
///
/// Ne lance rien si l'arrêt est déjà demandé.
///
/// # Errors
///
/// Lancement ou attente impossibles.
pub fn foreground_child(
    label: impl Into<String>,
    command: &mut Command,
) -> std::io::Result<ChildOutcome> {
    crate::global().foreground_child(label, command)
}

impl Controller {
    /// [`foreground_child`] sur ce contrôleur.
    ///
    /// # Errors
    ///
    /// Lancement ou attente impossibles.
    pub fn foreground_child(
        self: &Arc<Self>,
        label: impl Into<String>,
        command: &mut Command,
    ) -> std::io::Result<ChildOutcome> {
        if self.is_requested() {
            return Ok(ChildOutcome::Interrupted);
        }
        let interrupts_before = self.foreground_interrupts();
        let mut child = spawn_retrying_busy(command)?;
        let pid = child.id();
        let id = self.register_foreground(pid);
        // Une activité gracieuse : elle n'appelle aucune confirmation, et l'arrêt
        // attend la fin de l'enfant après lui avoir transmis la demande.
        let _activity = self.graceful_activity(label);
        let _forward =
            self.token().on_request(move || signal_process(pid, ProcessSignal::Terminate));
        let status = child.wait();
        self.release_foreground(id);
        let status = status?;
        let interrupted = self.is_requested() || self.foreground_interrupts() != interrupts_before;
        Ok(outcome(status, interrupted))
    }
}

/// Nombre de relances d'un lancement refusé parce que le programme est encore ouvert
/// en écriture.
const BUSY_SPAWN_RETRIES: u32 = 40;

/// Lance `command`, en réessayant brièvement quand le système répond « fichier texte
/// occupé » (ETXTBSY). Un programme qui vient d'être écrit reste refusé tant qu'un
/// processus en train d'en lancer un autre garde encore sa copie du descripteur
/// d'écriture, ce qui ne dure que quelques microsecondes.
fn spawn_retrying_busy(command: &mut Command) -> std::io::Result<Child> {
    let mut attempt = 0;
    loop {
        match command.spawn() {
            Err(error) if is_text_file_busy(&error) && attempt < BUSY_SPAWN_RETRIES => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            result => return result,
        }
    }
}

fn is_text_file_busy(error: &std::io::Error) -> bool {
    cfg!(unix) && error.raw_os_error() == Some(26)
}

/// Classe un statut de sortie. `interrupted` : un Ctrl+C ou une demande d'arrêt
/// est arrivé pendant que l'enfant tournait.
fn outcome(status: std::process::ExitStatus, interrupted: bool) -> ChildOutcome {
    if status.success() {
        return ChildOutcome::Success;
    }
    /// `STATUS_CONTROL_C_EXIT` : fin d'un programme Windows par Ctrl+C.
    const WINDOWS_CONTROL_C_EXIT: i32 = 0xC000_013A_u32 as i32;
    let code = exit_code(status);
    if interrupted || code == crate::Signal::Interrupt.exit_code() || code == WINDOWS_CONTROL_C_EXIT
    {
        ChildOutcome::Interrupted
    } else {
        ChildOutcome::Failed(code)
    }
}

/// Code de sortie, ou 128 + numéro du signal qui a tué le processus.
fn exit_code(status: std::process::ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    -1
}

/// Signal envoyé à un processus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProcessSignal {
    /// Demande de fin (SIGTERM). Sous Windows, fin immédiate.
    Terminate,
    /// Fin immédiate (SIGKILL).
    Kill,
}

/// Envoie `signal` au seul processus `pid`.
pub(crate) fn signal_process(pid: u32, signal: ProcessSignal) {
    #[cfg(unix)]
    {
        let name = match signal {
            ProcessSignal::Terminate => "TERM",
            ProcessSignal::Kill => "KILL",
        };
        run_kill(name, &pid.to_string());
    }
    #[cfg(windows)]
    {
        let _ = signal;
        run_taskkill(pid);
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (pid, signal);
    }
}

/// Termine le groupe de processus mené par `pid` (créé par [`isolate`]).
pub(crate) fn terminate_group(pid: u32) {
    #[cfg(unix)]
    {
        run_kill("KILL", &format!("-{pid}"));
    }
    #[cfg(windows)]
    {
        run_taskkill(pid);
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
    }
}

/// `kill -s SIGNAL -- TARGET`, sans `unsafe` : le premier `kill` trouvé.
#[cfg(unix)]
fn run_kill(signal: &str, target: &str) {
    for program in ["/bin/kill", "/usr/bin/kill", "kill"] {
        let status = Command::new(program)
            .args(["-s", signal, "--", target])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if status.is_ok() {
            break;
        }
    }
}

/// Termine `pid` et ses descendants.
#[cfg(windows)]
fn run_taskkill(pid: u32) {
    let _status = Command::new("taskkill")
        .args(["/PID", pid.to_string().as_str(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(all(test, unix))]
mod busy_spawn_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[cfg(target_os = "linux")]
    #[test]
    fn a_program_still_open_for_writing_is_launched_once_it_is_released()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let program = dir.path().join("fake");
        std::fs::write(&program, "#!/bin/sh\nexit 0\n")?;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))?;
        let writer = std::fs::OpenOptions::new().append(true).open(&program)?;
        assert!(
            matches!(Command::new(&program).spawn(), Err(error) if is_text_file_busy(&error)),
            "le programme ouvert en écriture doit être refusé"
        );
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(60));
            drop(writer);
        });
        let mut command = Command::new(&program);
        let mut child = spawn_retrying_busy(&mut command)?;
        assert!(child.wait()?.success());
        release.join().map_err(|_| "thread de libération")?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_launches_a_program_while_another_handle_can_write_it()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let program = dir.path().join("fake");
        std::fs::write(&program, "#!/bin/sh\nexit 0\n")?;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))?;
        let writer = std::fs::OpenOptions::new().append(true).open(&program)?;
        let mut child = Command::new(&program).spawn()?;
        assert!(child.wait()?.success());
        drop(writer);
        Ok(())
    }

    #[test]
    fn another_launch_error_is_returned_at_once() {
        let mut command = Command::new("/nonexistent/nemo-program");
        assert!(matches!(
            spawn_retrying_busy(&mut command),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        ));
    }
}
