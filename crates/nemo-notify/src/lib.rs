//! Notifications de Nemo quand le terminal n'a pas le focus.
//!
//! Une tâche longue se termine, échoue, ou une question attend une réponse
//! pendant que l'utilisateur travaille dans une autre fenêtre : Nemo le prévient.
//!
//! ```
//! use std::time::Duration;
//! use nemo_notify::{Notice, NoticeKind};
//!
//! // Fin d'une commande longue : envoyée seulement si la politique l'autorise
//! // (durée minimale, type d'événement, focus du terminal).
//! let delivery = nemo_notify::notify(
//!     &Notice::new(NoticeKind::TaskCompleted, "Nemo : digest run terminé", "Durée : 4 min 10 s"),
//!     Some(Duration::from_secs(250)),
//! );
//! # let _ = delivery;
//!
//! // Une question attend : un rappel part si elle reste sans réponse.
//! let _waiting = nemo_notify::awaiting_input("Valider le digest ?");
//! ```
//!
//! - **Focus.** Pendant une opération longue, le CLI active les rapports de focus
//!   du terminal (`CSI ? 1004 h`) avec [`focus::monitor`]. Le terminal envoie
//!   `CSI I` (focus gagné) et `CSI O` (focus perdu). Sans rapport, le focus est
//!   [`Focus::Unknown`] et [`NotifyPolicy::when_focus_unknown`] décide.
//! - **Envoi.** De préférence par le terminal lui-même (`OSC 9`, `OSC 777`,
//!   `OSC 99`) : un clic ramène au bon onglet. Sinon par la notification système
//!   (`notify-send`, `osascript`, toast PowerShell). Voir [`Backend`].
//! - **Confidentialité.** Titre et corps sont des libellés courts : les
//!   caractères de contrôle sont retirés et la longueur est bornée. L'appelant ne
//!   doit y mettre ni secret ni contenu de document.
//!
//! Sans [`install`], rien n'est envoyé (bibliothèques, tests, scripts).
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod focus;
mod system;
mod terminal;

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, RwLock};
use std::time::{Duration, Instant};

pub use focus::Focus;
pub use terminal::TerminalProtocol;

/// Longueur maximale d'un titre ou d'un corps, en caractères.
pub const MAX_TEXT_CHARS: usize = 160;

/// Nature d'une notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NoticeKind {
    /// Une tâche longue est terminée.
    TaskCompleted,
    /// Une tâche longue a échoué.
    TaskFailed,
    /// Une question attend une réponse.
    InputRequired,
}

impl NoticeKind {
    /// Toutes les natures, dans l'ordre de la configuration.
    pub const ALL: [Self; 3] = [Self::TaskCompleted, Self::TaskFailed, Self::InputRequired];

    /// Nom stable utilisé par la configuration.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TaskCompleted => "task_completed",
            Self::TaskFailed => "task_failed",
            Self::InputRequired => "input_required",
        }
    }

    /// Lit un nom de configuration.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value.trim())
    }
}

/// Notification à envoyer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// Nature de l'événement.
    pub kind: NoticeKind,
    /// Titre court.
    pub title: String,
    /// Corps court.
    pub body: String,
}

impl Notice {
    /// Crée une notification ; titre et corps sont assainis et bornés.
    pub fn new(kind: NoticeKind, title: impl AsRef<str>, body: impl AsRef<str>) -> Self {
        Self { kind, title: sanitize(title.as_ref()), body: sanitize(body.as_ref()) }
    }
}

/// Retire les caractères de contrôle (qui casseraient une séquence de terminal)
/// et borne la longueur.
#[must_use]
pub fn sanitize(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|character| if character.is_control() { ' ' } else { character })
        .collect();
    let trimmed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.chars().count() <= MAX_TEXT_CHARS {
        return trimmed;
    }
    let mut short: String = trimmed.chars().take(MAX_TEXT_CHARS - 1).collect();
    short.push('…');
    short
}

/// Que faire quand le focus du terminal est inconnu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhenFocusUnknown {
    /// Notifier quand même (défaut : mieux vaut une notification de trop).
    Notify,
    /// Ne notifier que si la perte de focus est confirmée.
    Skip,
}

/// Canal d'envoi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// Le terminal s'il sait afficher une notification, sinon le système.
    Auto,
    /// Seulement le terminal (`OSC 9`, `OSC 777`, `OSC 99`).
    Terminal,
    /// Seulement la notification système.
    System,
}

/// Politique d'envoi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotifyPolicy {
    /// Interrupteur général.
    pub enabled: bool,
    /// Natures autorisées.
    pub kinds: BTreeSet<NoticeKind>,
    /// Durée active minimale d'une tâche pour notifier sa fin ou son échec.
    pub min_task_duration: Duration,
    /// Délai d'attente d'une réponse avant le rappel.
    pub input_wait: Duration,
    /// Décision quand le focus est inconnu.
    pub when_focus_unknown: WhenFocusUnknown,
    /// Canal d'envoi.
    pub backend: Backend,
}

impl Default for NotifyPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            kinds: NoticeKind::ALL.into_iter().collect(),
            min_task_duration: Duration::from_secs(30),
            input_wait: Duration::from_secs(20),
            when_focus_unknown: WhenFocusUnknown::Notify,
            backend: Backend::Auto,
        }
    }
}

/// Raison pour laquelle une notification n'est pas envoyée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// Aucune politique installée.
    NotInstalled,
    /// Notifications désactivées.
    Disabled,
    /// Nature non retenue par la configuration.
    KindFiltered,
    /// Tâche plus courte que la durée minimale.
    TooShort,
    /// Le terminal a le focus.
    Focused,
    /// Focus inconnu et politique `Skip`.
    FocusUnknown,
    /// Aucun canal disponible (terminal muet, commande système absente).
    NoBackend,
}

/// Résultat d'un envoi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// Envoyée par le terminal.
    Terminal(TerminalProtocol),
    /// Envoyée par la notification système.
    System,
    /// Non envoyée.
    Skipped(SkipReason),
}

impl NotifyPolicy {
    /// Décide s'il faut notifier, sans rien envoyer.
    ///
    /// # Errors
    ///
    /// La raison du refus.
    pub fn decide(
        &self,
        kind: NoticeKind,
        focus: Focus,
        active: Option<Duration>,
    ) -> Result<(), SkipReason> {
        if !self.enabled {
            return Err(SkipReason::Disabled);
        }
        if !self.kinds.contains(&kind) {
            return Err(SkipReason::KindFiltered);
        }
        if matches!(kind, NoticeKind::TaskCompleted | NoticeKind::TaskFailed)
            && active.is_some_and(|duration| duration < self.min_task_duration)
        {
            return Err(SkipReason::TooShort);
        }
        match (focus, self.when_focus_unknown) {
            (Focus::Focused, _) => Err(SkipReason::Focused),
            (Focus::Unknown, WhenFocusUnknown::Skip) => Err(SkipReason::FocusUnknown),
            (Focus::Unfocused | Focus::Unknown, _) => Ok(()),
        }
    }
}

/// Canal de sortie, remplaçable dans les tests.
pub trait Sink: Send + Sync {
    /// Écrit une séquence sur le terminal de l'utilisateur.
    ///
    /// # Errors
    ///
    /// Terminal indisponible.
    fn write_terminal(&self, sequence: &str) -> std::io::Result<()>;
    /// Affiche une notification système.
    ///
    /// # Errors
    ///
    /// Commande système absente ou en échec.
    fn show_system(&self, notice: &Notice) -> std::io::Result<()>;
}

/// Canal réel : `/dev/tty` (ou `CONOUT$`) et commande système.
#[derive(Default)]
pub struct SystemSink {
    prepare: Option<fn(&mut std::process::Command)>,
}

impl SystemSink {
    /// Canal réel sans préparation de la commande système.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Prépare la commande système juste avant son lancement (l'appelant y
    /// retire par exemple les secrets de l'environnement).
    #[must_use]
    pub fn with_prepare(mut self, prepare: fn(&mut std::process::Command)) -> Self {
        self.prepare = Some(prepare);
        self
    }
}

impl Sink for SystemSink {
    fn write_terminal(&self, sequence: &str) -> std::io::Result<()> {
        focus::write_tty(sequence)
    }

    fn show_system(&self, notice: &Notice) -> std::io::Result<()> {
        system::show(notice, self.prepare)
    }
}

/// Notificateur : politique, protocole du terminal et canal.
pub struct Notifier {
    policy: NotifyPolicy,
    protocol: Option<TerminalProtocol>,
    sink: Arc<dyn Sink>,
}

impl Notifier {
    /// Crée un notificateur ; `protocol` vient de [`TerminalProtocol::detect`].
    #[must_use]
    pub fn new(
        policy: NotifyPolicy,
        protocol: Option<TerminalProtocol>,
        sink: Arc<dyn Sink>,
    ) -> Self {
        Self { policy, protocol, sink }
    }

    /// Politique en vigueur.
    #[must_use]
    pub fn policy(&self) -> &NotifyPolicy {
        &self.policy
    }

    /// Envoie si la politique l'autorise, pour l'état de focus donné.
    pub fn notify_with_focus(
        &self,
        notice: &Notice,
        focus: Focus,
        active: Option<Duration>,
    ) -> Delivery {
        if let Err(reason) = self.policy.decide(notice.kind, focus, active) {
            return Delivery::Skipped(reason);
        }
        let terminal = match self.policy.backend {
            Backend::Auto | Backend::Terminal => self.protocol,
            Backend::System => None,
        };
        if let Some(protocol) = terminal
            && self.sink.write_terminal(&protocol.sequence(notice)).is_ok()
        {
            return Delivery::Terminal(protocol);
        }
        if matches!(self.policy.backend, Backend::Auto | Backend::System)
            && self.sink.show_system(notice).is_ok()
        {
            return Delivery::System;
        }
        Delivery::Skipped(SkipReason::NoBackend)
    }
}

static NOTIFIER: RwLock<Option<Arc<Notifier>>> = RwLock::new(None);

fn installed() -> Option<Arc<Notifier>> {
    NOTIFIER.read().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Installe le notificateur du processus (remplace le précédent).
pub fn install(notifier: Notifier) {
    *NOTIFIER.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(notifier));
}

/// Politique installée, s'il y en a une.
#[must_use]
pub fn policy() -> Option<NotifyPolicy> {
    installed().map(|notifier| notifier.policy.clone())
}

/// Envoie `notice` si la politique l'autorise. `active` est la durée active de
/// la tâche (fin ou échec) ; `None` pour une réponse attendue.
pub fn notify(notice: &Notice, active: Option<Duration>) -> Delivery {
    match installed() {
        Some(notifier) => notifier.notify_with_focus(notice, focus::current(), active),
        None => Delivery::Skipped(SkipReason::NotInstalled),
    }
}

/// Temps total passé à attendre l'utilisateur (questions, interactions), en ms.
static USER_TIME_MS: AtomicU64 = AtomicU64::new(0);

/// Temps passé à attendre l'utilisateur depuis le début du processus. La durée
/// active d'une commande est sa durée totale moins ce temps : une commande
/// interactive n'est pas « longue » parce que l'utilisateur a pris son temps.
#[must_use]
pub fn user_time() -> Duration {
    Duration::from_millis(USER_TIME_MS.load(Ordering::Relaxed))
}

/// Garde d'interaction : compte le temps passé avec l'utilisateur et suspend le
/// moniteur de focus (qui lirait sinon les touches tapées).
#[must_use = "l'interaction prend fin dès que la garde est détruite : écris `let _guard = …`"]
pub struct Interaction {
    _pause: focus::Pause,
    reminder: Option<Arc<Reminder>>,
    /// Question en attente : elle a été comptée dans `OPEN_QUESTIONS`.
    waiting: bool,
    /// Le compteur de questions est par fil : la garde ne change pas de fil.
    _same_thread: std::marker::PhantomData<std::rc::Rc<()>>,
}

/// Gardes ouvertes, tous fils confondus, et début de l'intervalle en cours :
/// des interactions qui se chevauchent (un prompt et la question de Ctrl+C)
/// ne comptent leur temps commun qu'une fois.
static OPEN_INTERACTIONS: Mutex<(usize, Option<Instant>)> = Mutex::new((0, None));

thread_local! {
    /// Questions en attente ouvertes sur ce fil : seule la plus externe arme un rappel.
    static OPEN_QUESTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn open_interaction() {
    let mut open = OPEN_INTERACTIONS.lock().unwrap_or_else(PoisonError::into_inner);
    if open.0 == 0 {
        open.1 = Some(Instant::now());
    }
    open.0 = open.0.saturating_add(1);
}

fn close_interaction() {
    let mut open = OPEN_INTERACTIONS.lock().unwrap_or_else(PoisonError::into_inner);
    open.0 = open.0.saturating_sub(1);
    if open.0 == 0
        && let Some(started) = open.1.take()
    {
        let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        USER_TIME_MS.fetch_add(elapsed, Ordering::Relaxed);
    }
}

/// Ouvre une question sur ce fil ; `true` si aucune autre n'y était ouverte.
fn open_question() -> bool {
    OPEN_QUESTIONS.with(|count| {
        let previous = count.get();
        count.set(previous.saturating_add(1));
        previous == 0
    })
}

impl Drop for Interaction {
    fn drop(&mut self) {
        if let Some(reminder) = &self.reminder {
            reminder.cancel();
        }
        if self.waiting {
            OPEN_QUESTIONS.with(|count| count.set(count.get().saturating_sub(1)));
        }
        close_interaction();
    }
}

struct Reminder {
    cancelled: Mutex<bool>,
    changed: Condvar,
}

impl Reminder {
    fn cancel(&self) {
        *self.cancelled.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.changed.notify_all();
    }

    /// Attend `delay` ; `true` si la garde existe toujours à l'échéance.
    fn wait(&self, delay: Duration) -> bool {
        let deadline = Instant::now() + delay;
        let mut cancelled = self.cancelled.lock().unwrap_or_else(PoisonError::into_inner);
        while !*cancelled {
            let now = Instant::now();
            if now >= deadline {
                return true;
            }
            cancelled = self
                .changed
                .wait_timeout(cancelled, deadline - now)
                .map(|(guard, _)| guard)
                .unwrap_or_else(|poison| poison.into_inner().0);
        }
        false
    }
}

/// Une question attend une réponse : si elle reste sans réponse plus de
/// [`NotifyPolicy::input_wait`], un rappel « Nemo attend ta réponse » est envoyé
/// (selon le focus). La garde compte aussi comme une [`interaction`].
///
/// Les gardes s'imbriquent sans effet de bord : une question posée à
/// l'intérieur d'une autre (un prompt qui en appelle un autre) n'arme pas de
/// second rappel, et le temps n'est compté qu'une fois.
pub fn awaiting_input(question: impl AsRef<str>) -> Interaction {
    let pause = focus::pause();
    open_interaction();
    let first_question = open_question();
    let reminder = installed()
        .filter(|notifier| first_question && notifier.policy.enabled)
        .and_then(|notifier| {
            let reminder =
                Arc::new(Reminder { cancelled: Mutex::new(false), changed: Condvar::new() });
            let waiting = Arc::clone(&reminder);
            let notice = Notice::new(NoticeKind::InputRequired, "Nemo attend ta réponse", question);
            let delay = notifier.policy.input_wait;
            std::thread::Builder::new()
                .name("nemo-notify-input".to_owned())
                .spawn(move || {
                    if waiting.wait(delay) {
                        let _delivery = notifier.notify_with_focus(&notice, focus::current(), None);
                    }
                })
                .ok()
                .map(|_handle| reminder)
        });
    Interaction { _pause: pause, reminder, waiting: true, _same_thread: std::marker::PhantomData }
}

/// L'utilisateur interagit avec Nemo (capture audio pilotée au clavier, quiz) :
/// le temps est compté comme interactif, sans rappel.
pub fn interaction() -> Interaction {
    open_interaction();
    Interaction {
        _pause: focus::pause(),
        reminder: None,
        waiting: false,
        _same_thread: std::marker::PhantomData,
    }
}

static START: OnceLock<Instant> = OnceLock::new();

/// Marque le début de la commande (appelé tôt par le binaire).
pub fn mark_start() {
    let _start = START.get_or_init(Instant::now);
}

/// Durée active de la commande : depuis [`mark_start`], moins [`user_time`].
#[must_use]
pub fn active_time() -> Duration {
    START.get().map_or(Duration::ZERO, |start| start.elapsed().saturating_sub(user_time()))
}

/// « 45 s », « 4 min 10 s », « 1 h 05 min ».
#[must_use]
pub fn format_duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3_600 => format!("{} min {:02} s", seconds / 60, seconds % 60),
        _ => format!("{} h {:02} min", seconds / 3_600, (seconds % 3_600) / 60),
    }
}

#[cfg(test)]
mod tests;
