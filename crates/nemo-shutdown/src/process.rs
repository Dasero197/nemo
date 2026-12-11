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

use std::process::{Child, Command, Stdio};
use std::sync::Arc;

use crate::{Activity, Controller};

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

/// Termine le groupe de processus mené par `pid` (créé par [`isolate`]).
pub(crate) fn terminate_group(pid: u32) {
    #[cfg(unix)]
    {
        let group = format!("-{pid}");
        for program in ["/bin/kill", "/usr/bin/kill", "kill"] {
            let status = Command::new(program)
                .args(["-s", "KILL", "--", group.as_str()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if status.is_ok() {
                break;
            }
        }
    }
    #[cfg(windows)]
    {
        let _status = Command::new("taskkill")
            .args(["/PID", pid.to_string().as_str(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
    }
}
