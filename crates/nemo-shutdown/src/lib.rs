//! Arrêt propre de Nemo.
//!
//! N'importe quel code, n'importe où, peut se protéger contre un arrêt brutal :
//!
//! ```
//! // Section protégée : un Ctrl+C ou une fermeture du terminal attend sa fin.
//! let _guard = nemo_shutdown::protect("écriture du manifeste");
//! # drop(_guard);
//!
//! // Même chose sous forme de bloc.
//! let total = nemo_shutdown::protected("commit de l'import", || 40 + 2);
//! # assert_eq!(total, 42);
//!
//! // Travail long : il n'est pas protégé, mais s'arrête proprement à un point sûr.
//! let _activity = nemo_shutdown::activity("Génération du digest");
//! let token = nemo_shutdown::token();
//! if token.is_requested() { /* checkpoint puis arrêt */ }
//! ```
//!
//! - Une **protection** ([`protect`], [`protected`], [`protected_async`]) est courte :
//!   quelques écritures disque. L'arrêt attend sa fin, au plus
//!   [`ShutdownPolicy::protection_timeout`].
//! - Une **activité** ([`activity`]) est longue et annulable (appel IA, transcription).
//!   Elle déclenche la confirmation de Ctrl+C. À la demande d'arrêt, le
//!   [`ShutdownToken`] passe à `true`, ses abonnés sont appelés et l'activité dispose de
//!   [`ShutdownPolicy::activity_grace`] pour atteindre un point sûr.
//!
//! - Un **processus enfant** non interactif (Whisper, FFmpeg, Typst) est isolé des
//!   signaux du terminal avec [`process::isolate`] et supervisé avec
//!   [`process::supervise`] : Nemo décide seul de l'arrêter, groupe compris.
//! - Un **processus enfant au premier plan** (installateur, éditeur, sous-commande
//!   `nemo`) se lance avec [`process::foreground_child`] : il garde le terminal et
//!   son Ctrl+C, que Nemo lui laisse ; SIGTERM lui est transmis.
//!
//! Le binaire appelle [`install`] une fois. Sans installation, les gardes fonctionnent
//! mais aucun signal n'est intercepté (bibliothèques, tests).
//!
//! Comportement d'un signal :
//!
//! 1. Rien en cours : sortie immédiate (130 pour Ctrl+C, 143 pour SIGTERM, 129 pour
//!    SIGHUP).
//! 2. Ctrl+C avec un travail en cours et la confirmation active : l'interface demande
//!    s'il faut quitter. Un refus laisse tout continuer.
//! 3. Arrêt confirmé, ou SIGTERM / SIGHUP : demande d'arrêt, attente des protections
//!    et des activités, puis sortie.
//! 4. Un second Ctrl+C pendant la confirmation ou l'attente force l'arrêt.
//!
//! La crate n'écrit rien elle-même : l'affichage et la question passent par
//! [`ShutdownUi`], fournie par l'application. SIGKILL et une coupure de courant ne
//! peuvent pas être interceptés : la reprise de chaque domaine reste le dernier recours.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod controller;
pub mod process;
mod signals;
pub mod task;

use std::future::Future;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

#[cfg(feature = "test-support")]
pub use controller::simulated;
pub use controller::{
    Activity, Controller, Decision, Immediate, Protection, Requested, ShutdownToken, Subscription,
};

/// Signal d'arrêt reçu par le processus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// Ctrl+C (SIGINT, ou Ctrl+C / Ctrl+Break sous Windows).
    Interrupt,
    /// Demande de fin du système (SIGTERM).
    Terminate,
    /// Fermeture du terminal (SIGHUP, ou fermeture de la console sous Windows).
    Hangup,
}

impl Signal {
    /// Code de sortie conventionnel : 128 + numéro du signal.
    #[must_use]
    pub const fn exit_code(self) -> i32 {
        match self {
            Self::Interrupt => 130,
            Self::Terminate => 143,
            Self::Hangup => 129,
        }
    }
}

/// Politique d'arrêt choisie par l'application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShutdownPolicy {
    /// Demander confirmation au premier Ctrl+C quand un travail est en cours.
    /// À désactiver sans terminal interactif.
    pub confirm_interrupt: bool,
    /// Attente maximale de la fin des sections protégées.
    pub protection_timeout: Duration,
    /// Attente maximale pour qu'une activité atteigne un point sûr.
    pub activity_grace: Duration,
}

impl Default for ShutdownPolicy {
    fn default() -> Self {
        Self {
            confirm_interrupt: true,
            protection_timeout: Duration::from_secs(30),
            activity_grace: Duration::from_secs(10),
        }
    }
}

/// Travail en cours au moment d'une demande d'arrêt.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExitRequest {
    /// Libellés des sections protégées.
    pub protections: Vec<String>,
    /// Libellés des activités annulables.
    pub activities: Vec<String>,
}

impl ExitRequest {
    /// `true` si rien n'est en cours.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.protections.is_empty() && self.activities.is_empty()
    }
}

/// Étape de l'arrêt à afficher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShutdownNotice {
    /// L'utilisateur a choisi de continuer.
    Declined,
    /// Arrêt demandé : attente de ce qui est en cours.
    Stopping {
        /// Travail en cours.
        in_progress: ExitRequest,
    },
    /// Délai dépassé : ce travail est abandonné (il reste reprenable).
    TimedOut {
        /// Travail encore en cours.
        in_progress: ExitRequest,
    },
    /// Arrêt forcé par un second Ctrl+C.
    Forced {
        /// Travail interrompu.
        in_progress: ExitRequest,
    },
    /// Le processus va se terminer.
    Exiting {
        /// Code de sortie.
        code: i32,
    },
}

/// Affichage et question, fournis par l'application.
pub trait ShutdownUi: Send + Sync {
    /// Demande s'il faut quitter malgré le travail en cours. `false` = continuer.
    fn confirm_exit(&self, in_progress: &ExitRequest) -> bool;
    /// Signale une étape de l'arrêt.
    fn report(&self, notice: &ShutdownNotice);
}

/// Action interrompue par l'utilisateur (Ctrl+C), ou par une demande d'arrêt.
/// Le binaire la traduit en code de sortie [`Interrupted::EXIT_CODE`], sans
/// message d'erreur : ce n'est pas un échec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("interrompu")]
pub struct Interrupted;

impl Interrupted {
    /// Code de sortie conventionnel d'une interruption par Ctrl+C.
    pub const EXIT_CODE: i32 = Signal::Interrupt.exit_code();

    /// `true` si `error` est, ou a pour cause, une interruption.
    #[must_use]
    pub fn is_cause_of(error: &(dyn std::error::Error + 'static)) -> bool {
        std::iter::successors(Some(error), |error| error.source()).any(|error| error.is::<Self>())
    }
}

/// Erreur d'installation.
#[derive(Debug, thiserror::Error)]
pub enum ShutdownError {
    /// [`install`] a déjà été appelé.
    #[error("la gestion de l'arrêt est déjà installée")]
    AlreadyInstalled,
    /// Le système a refusé l'interception des signaux.
    #[error("interception des signaux impossible : {0}")]
    Signals(String),
}

static GLOBAL: OnceLock<Arc<Controller>> = OnceLock::new();
static INSTALLED: OnceLock<()> = OnceLock::new();

/// Contrôleur global du processus.
#[must_use]
pub fn global() -> Arc<Controller> {
    Arc::clone(GLOBAL.get_or_init(Controller::new))
}

/// Ouvre une section protégée sur le contrôleur global.
pub fn protect(label: impl Into<String>) -> Protection {
    global().protect(label)
}

/// Exécute `work` dans une section protégée.
pub fn protected<T>(label: impl Into<String>, work: impl FnOnce() -> T) -> T {
    let _guard = protect(label);
    work()
}

/// Exécute une future dans une section protégée, maintenue à travers les `await`.
pub async fn protected_async<F: Future>(label: impl Into<String>, work: F) -> F::Output {
    let _guard = protect(label);
    work.await
}

/// Déclare une activité longue et annulable sur le contrôleur global.
pub fn activity(label: impl Into<String>) -> Activity {
    global().activity(label)
}

/// Déclare sur le contrôleur global une activité dont l'arrêt enregistre le
/// travail : Ctrl+C l'arrête sans confirmation. Exemple : une capture audio, que
/// l'appelant finalise dès que [`ShutdownToken::is_requested`] devient vrai.
pub fn graceful_activity(label: impl Into<String>) -> Activity {
    global().graceful_activity(label)
}

type ExitHook = Box<dyn Fn() + Send + Sync>;

static EXIT_HOOKS: std::sync::Mutex<Vec<ExitHook>> = std::sync::Mutex::new(Vec::new());

/// Enregistre une action à exécuter juste avant que le superviseur termine le
/// processus (sortie après un signal, arrêt forcé). Sert à rendre un état global
/// que les gardes ne pourraient pas rendre, `process::exit` ne détruisant rien :
/// par exemple le mode du terminal.
pub fn on_exit(hook: impl Fn() + Send + Sync + 'static) {
    EXIT_HOOKS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(Box::new(hook));
}

pub(crate) fn run_exit_hooks() {
    let hooks = EXIT_HOOKS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for hook in hooks.iter() {
        hook();
    }
}

static RESUME_ADVICE_GIVEN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Note qu'un travail interrompu vient d'annoncer lui-même comment reprendre (par
/// exemple une transcription distante qui garde ses morceaux reçus). L'avis générique
/// de la commande ne doit alors pas dire autre chose.
pub fn note_resume_advice_given() {
    RESUME_ADVICE_GIVEN.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Indique, puis oublie, qu'un conseil de reprise propre au travail a été donné
/// depuis le dernier appel.
#[must_use]
pub fn take_resume_advice_given() -> bool {
    RESUME_ADVICE_GIVEN.swap(false, std::sync::atomic::Ordering::SeqCst)
}

/// Jeton de la demande d'arrêt du contrôleur global.
#[must_use]
pub fn token() -> ShutdownToken {
    global().token()
}

/// Installe l'interception des signaux pour tout le processus.
///
/// # Errors
///
/// [`ShutdownError::AlreadyInstalled`] si elle l'est déjà, [`ShutdownError::Signals`]
/// si le système refuse l'interception.
pub fn install(policy: ShutdownPolicy, ui: Arc<dyn ShutdownUi>) -> Result<(), ShutdownError> {
    if INSTALLED.set(()).is_err() {
        return Err(ShutdownError::AlreadyInstalled);
    }
    signals::start(global(), policy, ui)
}

#[cfg(test)]
mod tests;
