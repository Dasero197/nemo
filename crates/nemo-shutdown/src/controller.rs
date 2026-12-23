//! État partagé de l'arrêt : sections protégées, activités, demande d'arrêt et décision.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use crate::{ExitRequest, ShutdownNotice, ShutdownPolicy, ShutdownUi, Signal};

const PHASE_IDLE: u8 = 0;
const PHASE_CONFIRMING: u8 = 1;
const PHASE_DRAINING: u8 = 2;

type Callback = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct State {
    protections: Vec<(u64, String)>,
    /// Activités : identifiant, libellé, confirmation requise avant de les arrêter.
    activities: Vec<(u64, String, bool)>,
    callbacks: Vec<(u64, Callback)>,
    /// Enfants supervisés : identifiant de la garde, PID du chef de groupe.
    children: Vec<(u64, u32)>,
    /// Enfants au premier plan : identifiant de la garde, PID. Ils partagent le
    /// terminal de Nemo et reçoivent eux-mêmes son Ctrl+C.
    foreground: Vec<(u64, u32)>,
    wakers: Vec<Waker>,
}

/// Contrôleur d'arrêt. Un contrôleur global sert l'application ; les tests créent le leur.
#[derive(Default)]
pub struct Controller {
    state: Mutex<State>,
    changed: Condvar,
    requested: AtomicBool,
    interrupts: AtomicU32,
    phase: AtomicU8,
    next_id: AtomicU64,
    /// Ctrl+C reçus pendant qu'un enfant était au premier plan.
    foreground_interrupts: AtomicU64,
}

/// Décision prise par le superviseur après un signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Quitter le processus avec ce code.
    Exit(i32),
    /// L'utilisateur a refusé de quitter : le travail continue.
    Continue,
}

/// Décision immédiate du fil des signaux, sans attente.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Immediate {
    /// Transmettre le signal au superviseur.
    Forward,
    /// Second Ctrl+C pendant la confirmation ou l'attente : arrêt forcé.
    Force(i32),
    /// Ctrl+C pendant qu'un enfant est au premier plan : il le reçoit du
    /// terminal et en décide ; Nemo attend sa fin.
    Ignore,
}

#[derive(Clone, Copy)]
enum Kind {
    Protection,
    /// `true` : Ctrl+C demande confirmation avant d'arrêter l'activité.
    Activity(bool),
}

impl Controller {
    /// Nouveau contrôleur, sans arrêt demandé.
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn register(self: &Arc<Self>, kind: Kind, label: String) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut state = self.lock();
        match kind {
            Kind::Protection => state.protections.push((id, label)),
            Kind::Activity(confirm) => state.activities.push((id, label, confirm)),
        }
        id
    }

    fn release(&self, kind: Kind, id: u64) {
        let mut state = self.lock();
        match kind {
            Kind::Protection => state.protections.retain(|(entry, _)| *entry != id),
            Kind::Activity(_) => state.activities.retain(|(entry, _, _)| *entry != id),
        }
        drop(state);
        self.changed.notify_all();
    }

    /// Ouvre une section protégée : l'arrêt attend sa fin.
    pub fn protect(self: &Arc<Self>, label: impl Into<String>) -> Protection {
        let id = self.register(Kind::Protection, label.into());
        Protection { controller: Arc::clone(self), id }
    }

    /// Déclare une activité longue et annulable.
    pub fn activity(self: &Arc<Self>, label: impl Into<String>) -> Activity {
        let id = self.register(Kind::Activity(true), label.into());
        Activity { controller: Arc::clone(self), id }
    }

    /// Déclare une activité dont l'arrêt enregistre le travail (une capture audio
    /// qui se finalise) : Ctrl+C l'arrête sans demander de confirmation.
    pub fn graceful_activity(self: &Arc<Self>, label: impl Into<String>) -> Activity {
        let id = self.register(Kind::Activity(false), label.into());
        Activity { controller: Arc::clone(self), id }
    }

    /// `true` si une section protégée ou une activité exige une confirmation.
    fn needs_confirmation(&self) -> bool {
        let state = self.lock();
        !state.protections.is_empty() || state.activities.iter().any(|(_, _, confirm)| *confirm)
    }

    /// Jeton d'observation de la demande d'arrêt.
    #[must_use]
    pub fn token(self: &Arc<Self>) -> ShutdownToken {
        ShutdownToken { controller: Arc::clone(self) }
    }

    /// Libellés des sections protégées et des activités en cours.
    #[must_use]
    pub fn in_progress(&self) -> ExitRequest {
        let state = self.lock();
        ExitRequest {
            protections: state.protections.iter().map(|(_, label)| label.clone()).collect(),
            activities: state.activities.iter().map(|(_, label, _)| label.clone()).collect(),
        }
    }

    /// `true` après une demande d'arrêt.
    #[must_use]
    pub fn is_requested(&self) -> bool {
        self.requested.load(Ordering::SeqCst)
    }

    /// Demande l'arrêt : positionne le drapeau, appelle les abonnés et réveille les attentes.
    pub fn request(&self) {
        if self.requested.swap(true, Ordering::SeqCst) {
            return;
        }
        let (callbacks, wakers) = {
            let mut state = self.lock();
            let callbacks: Vec<Callback> =
                state.callbacks.iter().map(|(_, callback)| Arc::clone(callback)).collect();
            (callbacks, std::mem::take(&mut state.wakers))
        };
        for callback in callbacks {
            callback();
        }
        for waker in wakers {
            waker.wake();
        }
        self.changed.notify_all();
    }

    /// Réaction immédiate du fil des signaux : un second Ctrl+C pendant la
    /// confirmation ou l'attente force l'arrêt.
    pub fn on_signal(&self, signal: Signal) -> Immediate {
        if signal != Signal::Interrupt {
            return Immediate::Forward;
        }
        if !self.lock().foreground.is_empty() {
            self.foreground_interrupts.fetch_add(1, Ordering::SeqCst);
            return Immediate::Ignore;
        }
        let count = self.interrupts.fetch_add(1, Ordering::SeqCst).saturating_add(1);
        if count >= 2 && self.phase.load(Ordering::SeqCst) != PHASE_IDLE {
            Immediate::Force(signal.exit_code())
        } else {
            Immediate::Forward
        }
    }

    /// Traite un signal transmis au superviseur : confirmation éventuelle, demande
    /// d'arrêt, attente des sections protégées et des activités, puis code de sortie.
    pub fn handle(&self, signal: Signal, policy: &ShutdownPolicy, ui: &dyn ShutdownUi) -> Decision {
        let code = signal.exit_code();
        let in_progress = self.in_progress();
        if in_progress.is_empty() {
            ui.report(&ShutdownNotice::Exiting { code });
            return Decision::Exit(code);
        }
        if signal == Signal::Interrupt
            && policy.confirm_interrupt
            && !self.is_requested()
            && self.needs_confirmation()
        {
            self.phase.store(PHASE_CONFIRMING, Ordering::SeqCst);
            if !ui.confirm_exit(&in_progress) {
                self.phase.store(PHASE_IDLE, Ordering::SeqCst);
                self.interrupts.store(0, Ordering::SeqCst);
                ui.report(&ShutdownNotice::Declined);
                return Decision::Continue;
            }
        }
        self.phase.store(PHASE_DRAINING, Ordering::SeqCst);
        self.request();
        ui.report(&ShutdownNotice::Stopping { in_progress: self.in_progress() });
        let abandoned = self.drain(policy);
        if !abandoned.is_empty() {
            ui.report(&ShutdownNotice::TimedOut { in_progress: abandoned });
        }
        ui.report(&ShutdownNotice::Exiting { code });
        Decision::Exit(code)
    }

    /// Attend la fin des sections protégées (au plus `protection_timeout`) et des
    /// activités (au plus `activity_grace`). Renvoie ce qui restait en cours.
    fn drain(&self, policy: &ShutdownPolicy) -> ExitRequest {
        let start = Instant::now();
        let mut state = self.lock();
        loop {
            let elapsed = start.elapsed();
            let protections_pending = !state.protections.is_empty();
            let activities_pending = !state.activities.is_empty();
            let protections_due = elapsed >= policy.protection_timeout;
            let activities_due = elapsed >= policy.activity_grace;
            let done = (!protections_pending || protections_due)
                && (!activities_pending || activities_due);
            if done {
                return ExitRequest {
                    protections: state.protections.iter().map(|(_, label)| label.clone()).collect(),
                    activities: state
                        .activities
                        .iter()
                        .map(|(_, label, _)| label.clone())
                        .collect(),
                };
            }
            let mut deadline = Duration::ZERO;
            if protections_pending && !protections_due {
                deadline = deadline.max(policy.protection_timeout);
            }
            if activities_pending && !activities_due {
                deadline = deadline.max(policy.activity_grace);
            }
            let wait = deadline.saturating_sub(elapsed).min(Duration::from_millis(200));
            state = self
                .changed
                .wait_timeout(state, wait)
                .map(|(guard, _)| guard)
                .unwrap_or_else(|poison| poison.into_inner().0);
        }
    }

    pub(crate) fn register_child(&self, pid: u32) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.lock().children.push((id, pid));
        id
    }

    pub(crate) fn release_child(&self, id: u64) {
        self.lock().children.retain(|(entry, _)| *entry != id);
    }

    /// Termine les groupes des enfants encore supervisés et les enfants au premier
    /// plan. Appelé juste avant que le processus quitte, pour ne laisser aucun
    /// orphelin.
    pub fn terminate_children(&self) {
        let (groups, foreground): (Vec<u32>, Vec<u32>) = {
            let state = self.lock();
            (
                state.children.iter().map(|(_, pid)| *pid).collect(),
                state.foreground.iter().map(|(_, pid)| *pid).collect(),
            )
        };
        for pid in groups {
            crate::process::terminate_group(pid);
        }
        for pid in foreground {
            crate::process::signal_process(pid, crate::process::ProcessSignal::Kill);
        }
    }

    pub(crate) fn register_foreground(&self, pid: u32) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.lock().foreground.push((id, pid));
        id
    }

    pub(crate) fn release_foreground(&self, id: u64) {
        self.lock().foreground.retain(|(entry, _)| *entry != id);
    }

    /// Nombre de Ctrl+C reçus pendant qu'un enfant était au premier plan.
    pub(crate) fn foreground_interrupts(&self) -> u64 {
        self.foreground_interrupts.load(Ordering::SeqCst)
    }

    fn subscribe(self: &Arc<Self>, callback: Callback) -> Subscription {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        if self.is_requested() {
            callback();
        }
        self.lock().callbacks.push((id, callback));
        Subscription { controller: Arc::clone(self), id }
    }
}

/// Section protégée : tant qu'elle existe, l'arrêt attend (dans la limite du délai).
///
/// Elle doit rester courte : quelques écritures disque, un commit. Un travail long
/// utilise [`Activity`] et le [`ShutdownToken`].
#[must_use = "la protection prend fin dès que la garde est détruite : écris `let _guard = …`"]
pub struct Protection {
    controller: Arc<Controller>,
    id: u64,
}

impl Drop for Protection {
    fn drop(&mut self) {
        self.controller.release(Kind::Protection, self.id);
    }
}

/// Activité longue et annulable : elle déclenche la confirmation de Ctrl+C et doit
/// s'arrêter à son prochain point sûr quand l'arrêt est demandé.
#[must_use = "l'activité prend fin dès que la garde est détruite : écris `let _activity = …`"]
pub struct Activity {
    controller: Arc<Controller>,
    id: u64,
}

impl Drop for Activity {
    fn drop(&mut self) {
        self.controller.release(Kind::Activity(true), self.id);
    }
}

/// Abonnement à la demande d'arrêt ; il est retiré quand il est détruit.
#[must_use = "l'abonnement est retiré dès qu'il est détruit : écris `let _subscription = …`"]
pub struct Subscription {
    controller: Arc<Controller>,
    id: u64,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.controller.lock().callbacks.retain(|(entry, _)| *entry != self.id);
    }
}

/// Jeton d'observation de la demande d'arrêt, clonable et partageable entre fils.
#[derive(Clone)]
pub struct ShutdownToken {
    controller: Arc<Controller>,
}

impl ShutdownToken {
    /// `true` dès que l'arrêt est demandé.
    #[must_use]
    pub fn is_requested(&self) -> bool {
        #[cfg(feature = "test-support")]
        if simulated::get() {
            return true;
        }
        self.controller.is_requested()
    }

    /// Appelle `callback` à la demande d'arrêt (immédiatement si elle a déjà eu lieu).
    /// Sert à relier un mécanisme d'annulation existant.
    pub fn on_request(&self, callback: impl Fn() + Send + Sync + 'static) -> Subscription {
        self.controller.subscribe(Arc::new(callback))
    }

    /// Future qui se termine à la demande d'arrêt, utilisable dans un `select!`.
    #[must_use]
    pub fn requested(&self) -> Requested {
        Requested { controller: Arc::clone(&self.controller) }
    }
}

/// Future renvoyée par [`ShutdownToken::requested`].
pub struct Requested {
    controller: Arc<Controller>,
}

impl Future for Requested {
    type Output = ();

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
        if self.controller.is_requested() {
            return Poll::Ready(());
        }
        self.controller.lock().wakers.push(context.waker().clone());
        // Revérifie après l'enregistrement : la demande a pu arriver entre-temps.
        if self.controller.is_requested() { Poll::Ready(()) } else { Poll::Pending }
    }
}

/// Demande d'arrêt simulée pour le fil courant : le drapeau global ne se réinitialise
/// pas, et le positionner contaminerait les autres tests du même processus.
#[cfg(feature = "test-support")]
pub mod simulated {
    use std::cell::Cell;

    thread_local! {
        static REQUESTED: Cell<bool> = const { Cell::new(false) };
    }

    pub(super) fn get() -> bool {
        REQUESTED.with(Cell::get)
    }

    /// Fait répondre `true` (ou `false`) à [`super::ShutdownToken::is_requested`] sur ce fil.
    pub fn set_on_this_thread(requested: bool) {
        REQUESTED.with(|flag| flag.set(requested));
    }
}
