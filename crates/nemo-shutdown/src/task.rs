//! Annulation d'un travail précis, demandée depuis un autre processus.
//!
//! `nemo jobs cancel` tourne dans un autre processus que la commande qui calcule :
//! la seule trace de la demande est un état écrit en base. Le processus qui
//! calcule observe donc cet état de temps en temps ([`watch`]), et les moteurs
//! (FFmpeg, Whisper, transcription distante) consultent [`is_cancelled`] aux
//! mêmes points sûrs que la demande d'arrêt du processus.
//!
//! L'observation vaut pour le fil qui a ouvert la surveillance : les moteurs
//! attendent dans ce fil, entre deux événements de leur processus enfant.

use std::cell::RefCell;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

type Callback = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct TaskState {
    cancelled: AtomicBool,
    next_id: AtomicU64,
    callbacks: Mutex<Vec<(u64, Callback)>>,
}

impl TaskState {
    fn cancel(&self) {
        if self.cancelled.swap(true, Ordering::SeqCst) {
            return;
        }
        let callbacks: Vec<Callback> = self
            .callbacks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(_, callback)| Arc::clone(callback))
            .collect();
        for callback in callbacks {
            callback();
        }
    }
}

thread_local! {
    static ACTIVE: RefCell<Vec<Arc<TaskState>>> = const { RefCell::new(Vec::new()) };
}

/// Surveillance d'un travail, ouverte par [`watch`] ; elle se ferme quand elle
/// est détruite.
#[must_use = "la surveillance se ferme dès qu'elle est détruite : écris `let _watch = …`"]
pub struct TaskWatch {
    state: Arc<TaskState>,
    stop: Arc<(Mutex<bool>, Condvar)>,
    handle: Option<JoinHandle<()>>,
    // La surveillance est inscrite pour le fil qui l'ouvre : elle s'y retire.
    _same_thread: PhantomData<*const ()>,
}

impl TaskWatch {
    /// `true` dès que la sonde a signalé l'annulation.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.state.cancelled.load(Ordering::SeqCst)
    }
}

impl Drop for TaskWatch {
    fn drop(&mut self) {
        {
            let (flag, signal) = &*self.stop;
            *flag.lock().unwrap_or_else(PoisonError::into_inner) = true;
            signal.notify_all();
        }
        if let Some(handle) = self.handle.take() {
            // Une sonde en panne ne doit pas faire échouer le travail qui se termine.
            let _joined = handle.join();
        }
        ACTIVE.with(|active| {
            active.borrow_mut().retain(|state| !Arc::ptr_eq(state, &self.state));
        });
    }
}

/// Ouvre la surveillance d'un travail : `probe` est appelée toutes les `interval`
/// dans un fil dédié ; la première réponse `true` marque le travail annulé pour
/// le fil appelant ([`is_cancelled`]) et prévient les abonnés ([`on_cancel`]).
pub fn watch(interval: Duration, probe: impl Fn() -> bool + Send + 'static) -> TaskWatch {
    let state = Arc::new(TaskState::default());
    let stop = Arc::new((Mutex::new(false), Condvar::new()));
    let watcher_state = Arc::clone(&state);
    let watcher_stop = Arc::clone(&stop);
    let handle = std::thread::Builder::new().name("nemo-task-watch".to_owned()).spawn(move || {
        let (flag, signal) = &*watcher_stop;
        loop {
            let guard = flag.lock().unwrap_or_else(PoisonError::into_inner);
            let (stopped, _) = signal
                .wait_timeout_while(guard, interval, |stopped| !*stopped)
                .unwrap_or_else(PoisonError::into_inner);
            if *stopped {
                return;
            }
            drop(stopped);
            if probe() {
                watcher_state.cancel();
                return;
            }
        }
    });
    ACTIVE.with(|active| active.borrow_mut().push(Arc::clone(&state)));
    TaskWatch { state, stop, handle: handle.ok(), _same_thread: PhantomData }
}

/// `true` quand une surveillance ouverte dans ce fil a constaté l'annulation.
#[must_use]
pub fn is_cancelled() -> bool {
    ACTIVE.with(|active| active.borrow().iter().any(|state| state.cancelled.load(Ordering::SeqCst)))
}

/// Abonnement à l'annulation du travail ; il est retiré quand il est détruit.
#[must_use = "l'abonnement est retiré dès qu'il est détruit : écris `let _subscription = …`"]
pub struct TaskSubscription {
    registered: Vec<(Arc<TaskState>, u64)>,
}

impl Drop for TaskSubscription {
    fn drop(&mut self) {
        for (state, id) in &self.registered {
            state
                .callbacks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .retain(|(entry, _)| entry != id);
        }
    }
}

/// Appelle `callback` quand la surveillance ouverte dans ce fil constate
/// l'annulation (tout de suite si c'est déjà fait). Sert à relier un mécanisme
/// d'annulation existant, comme celui d'un appel réseau en cours.
pub fn on_cancel(callback: impl Fn() + Send + Sync + 'static) -> TaskSubscription {
    let callback: Callback = Arc::new(callback);
    let states: Vec<Arc<TaskState>> = ACTIVE.with(|active| active.borrow().clone());
    let mut registered = Vec::with_capacity(states.len());
    for state in states {
        let id = state.next_id.fetch_add(1, Ordering::SeqCst);
        state
            .callbacks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((id, Arc::clone(&callback)));
        if state.cancelled.load(Ordering::SeqCst) {
            callback();
        }
        registered.push((state, id));
    }
    TaskSubscription { registered }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use super::{is_cancelled, on_cancel, watch};

    fn wait_until(condition: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if condition() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        condition()
    }

    #[test]
    fn nothing_is_cancelled_without_a_watch() {
        assert!(!is_cancelled());
    }

    #[test]
    fn the_probe_answer_cancels_the_watching_thread_and_calls_subscribers() {
        let requested = Arc::new(AtomicBool::new(false));
        let probe_flag = Arc::clone(&requested);
        let watch = watch(Duration::from_millis(5), move || probe_flag.load(Ordering::SeqCst));
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        let _subscription = on_cancel(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        assert!(!is_cancelled());
        requested.store(true, Ordering::SeqCst);
        assert!(wait_until(is_cancelled));
        assert!(watch.is_cancelled());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // Un autre fil n'est pas concerné.
        assert!(!std::thread::spawn(is_cancelled).join().unwrap_or(true));
        drop(watch);
        assert!(!is_cancelled());
    }

    #[test]
    fn a_subscription_made_after_the_cancellation_is_called_at_once() {
        let _watch = watch(Duration::from_millis(1), || true);
        assert!(wait_until(is_cancelled));
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        let _subscription = on_cancel(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn closing_the_watch_stops_the_probe() {
        let probes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&probes);
        let watch = watch(Duration::from_millis(2), move || {
            counted.fetch_add(1, Ordering::SeqCst);
            false
        });
        assert!(wait_until(|| probes.load(Ordering::SeqCst) > 0));
        drop(watch);
        let after = probes.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(probes.load(Ordering::SeqCst), after);
    }
}
