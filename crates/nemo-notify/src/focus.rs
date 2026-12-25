//! Focus de la fenêtre du terminal.
//!
//! Le *focus reporting* (`CSI ? 1004 h`) fait envoyer par le terminal `CSI I`
//! quand sa fenêtre gagne le focus et `CSI O` quand elle le perd. Ces octets
//! arrivent sur l'entrée du terminal : le moniteur ne tourne donc que pendant
//! les opérations longues, quand Nemo ne lit pas le clavier, et il est suspendu
//! par chaque question ([`pause`]).
//!
//! Pendant qu'il tourne (Unix), le terminal est en mode non canonique sans écho
//! (Ctrl+C reste un signal). Le mode d'origine est restauré à l'arrêt du
//! moniteur, à chaque [`pause`] et par [`restore_terminal`], que le binaire
//! appelle avant de quitter.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, PoisonError};

/// État du focus de la fenêtre du terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// Pas d'information (terminal sans focus reporting, ou moniteur jamais actif).
    Unknown,
    /// La fenêtre du terminal a le focus.
    Focused,
    /// L'utilisateur est dans une autre fenêtre.
    Unfocused,
}

const UNKNOWN: u8 = 0;
const FOCUSED: u8 = 1;
const UNFOCUSED: u8 = 2;

static CURRENT: AtomicU8 = AtomicU8::new(UNKNOWN);

/// Focus connu en dernier.
#[must_use]
pub fn current() -> Focus {
    match CURRENT.load(Ordering::SeqCst) {
        FOCUSED => Focus::Focused,
        UNFOCUSED => Focus::Unfocused,
        _ => Focus::Unknown,
    }
}

/// Fixe le focus (moniteur, tests).
pub fn set_current(focus: Focus) {
    let value = match focus {
        Focus::Unknown => UNKNOWN,
        Focus::Focused => FOCUSED,
        Focus::Unfocused => UNFOCUSED,
    };
    CURRENT.store(value, Ordering::SeqCst);
}

/// Active le focus reporting.
pub const REPORTING_ON: &str = "\u{1b}[?1004h";
/// Désactive le focus reporting.
pub const REPORTING_OFF: &str = "\u{1b}[?1004l";

/// Lit les rapports `CSI I` / `CSI O` dans un flux d'octets, y compris quand
/// une séquence est coupée entre deux lectures. Les autres octets (touches
/// tapées pendant l'opération) sont ignorés.
#[derive(Debug, Default)]
pub struct FocusParser {
    /// 0 : rien ; 1 : ESC lu ; 2 : ESC [ lu.
    state: u8,
}

impl FocusParser {
    /// Analyse `bytes` et renvoie le dernier changement de focus rencontré.
    pub fn feed(&mut self, bytes: &[u8]) -> Option<Focus> {
        let mut last = None;
        for &byte in bytes {
            self.state = match (self.state, byte) {
                (_, 0x1b) => 1,
                (1, b'[') => 2,
                (2, b'I') => {
                    last = Some(Focus::Focused);
                    0
                }
                (2, b'O') => {
                    last = Some(Focus::Unfocused);
                    0
                }
                _ => 0,
            };
        }
        last
    }
}

/// Écrit sur le terminal de l'utilisateur, indépendamment des redirections.
///
/// # Errors
///
/// Pas de terminal (`/dev/tty` ou `CONOUT$` indisponible).
pub fn write_tty(text: &str) -> std::io::Result<()> {
    use std::io::Write;
    #[cfg(windows)]
    let path = "CONOUT$";
    #[cfg(not(windows))]
    let path = "/dev/tty";
    let mut terminal = std::fs::OpenOptions::new().write(true).open(path)?;
    terminal.write_all(text.as_bytes())?;
    terminal.flush()
}

struct MonitorState {
    /// Le binaire autorise le moniteur (session interactive, option active).
    allowed: bool,
    watchers: usize,
    pauses: usize,
    /// Un rapport de focus a déjà été reçu : le terminal le prend en charge.
    #[cfg(unix)]
    supported: bool,
    #[cfg(unix)]
    running: Option<unix::Running>,
}

static MONITOR: Mutex<MonitorState> = Mutex::new(MonitorState {
    allowed: false,
    watchers: 0,
    pauses: 0,
    #[cfg(unix)]
    supported: false,
    #[cfg(unix)]
    running: None,
});

fn with_state<T>(work: impl FnOnce(&mut MonitorState) -> T) -> T {
    let mut state = MONITOR.lock().unwrap_or_else(PoisonError::into_inner);
    work(&mut state)
}

/// Autorise (ou non) le moniteur pour ce processus. Le binaire l'autorise dans
/// une session interactive ; ailleurs, [`monitor`] ne fait rien.
pub fn set_allowed(allowed: bool) {
    with_state(|state| {
        state.allowed = allowed;
        reconcile(state);
    });
}

fn reconcile(state: &mut MonitorState) {
    let wanted = state.allowed && state.watchers > 0 && state.pauses == 0;
    #[cfg(unix)]
    {
        match (wanted, state.running.is_some()) {
            (true, false) => {
                if state.supported {
                    // Le terminal sait rapporter le focus : l'utilisateur vient
                    // d'interagir (commande lancée, question répondue).
                    set_current(Focus::Focused);
                }
                state.running = unix::Running::start();
            }
            (false, true) => {
                if let Some(running) = state.running.take()
                    && running.stop()
                {
                    state.supported = true;
                }
            }
            _ => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = wanted;
    }
}

/// Demande de surveillance du focus, active tant que la garde existe.
#[must_use = "la surveillance prend fin dès que la garde est détruite : écris `let _watch = …`"]
pub struct Watch {
    _private: (),
}

impl Drop for Watch {
    fn drop(&mut self) {
        with_state(|state| {
            state.watchers = state.watchers.saturating_sub(1);
            reconcile(state);
        });
    }
}

/// Surveille le focus pendant une opération qui ne lit pas le clavier.
pub fn monitor() -> Watch {
    with_state(|state| {
        state.watchers = state.watchers.saturating_add(1);
        reconcile(state);
    });
    Watch { _private: () }
}

/// Suspension du moniteur, le temps d'une question.
#[must_use = "la suspension prend fin dès que la garde est détruite : écris `let _pause = …`"]
pub struct Pause {
    _private: (),
}

impl Drop for Pause {
    fn drop(&mut self) {
        with_state(|state| {
            state.pauses = state.pauses.saturating_sub(1);
            reconcile(state);
        });
    }
}

/// Suspend le moniteur et rend au terminal son mode normal (questions, éditeur).
pub fn pause() -> Pause {
    with_state(|state| {
        state.pauses = state.pauses.saturating_add(1);
        reconcile(state);
    });
    Pause { _private: () }
}

/// Arrête le moniteur et restaure le terminal. À appeler avant de quitter le
/// processus par un chemin qui ne détruit pas les gardes (`process::exit`).
pub fn restore_terminal() {
    with_state(|state| {
        state.allowed = false;
        reconcile(state);
    });
}

#[cfg(unix)]
mod unix {
    use std::fs::File;
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread::JoinHandle;

    use super::{FocusParser, REPORTING_OFF, REPORTING_ON, set_current, write_tty};

    pub(super) struct Running {
        stop: Arc<AtomicBool>,
        saw_report: Arc<AtomicBool>,
        reader: Option<JoinHandle<()>>,
        saved_mode: String,
    }

    fn stty(arguments: &[&str]) -> Option<String> {
        let terminal = File::open("/dev/tty").ok()?;
        let output = Command::new("stty")
            .args(arguments)
            .stdin(Stdio::from(terminal))
            .stderr(Stdio::null())
            .output()
            .ok()?;
        output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    impl Running {
        pub(super) fn start() -> Option<Self> {
            let saved_mode = stty(&["-g"]).filter(|mode| !mode.is_empty())?;
            // Non canonique : chaque octet est lu aussitôt ; `time 1` : la
            // lecture rend la main après 0,1 s, pour voir la demande d'arrêt.
            stty(&["-icanon", "-echo", "min", "0", "time", "1"])?;
            let input = match File::open("/dev/tty") {
                Ok(input) => input,
                Err(_) => {
                    let _restored = stty(&[saved_mode.as_str()]);
                    return None;
                }
            };
            if write_tty(REPORTING_ON).is_err() {
                let _restored = stty(&[saved_mode.as_str()]);
                return None;
            }
            let stop = Arc::new(AtomicBool::new(false));
            let saw_report = Arc::new(AtomicBool::new(false));
            let reader = {
                let stop = Arc::clone(&stop);
                let saw_report = Arc::clone(&saw_report);
                std::thread::Builder::new()
                    .name("nemo-notify-focus".to_owned())
                    .spawn(move || read_reports(input, &stop, &saw_report))
                    .ok()
            };
            Some(Self { stop, saw_report, reader, saved_mode })
        }

        /// Arrête la lecture et restaure le terminal. `true` si un rapport de
        /// focus a été reçu pendant la surveillance.
        pub(super) fn stop(mut self) -> bool {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(reader) = self.reader.take() {
                let _joined = reader.join();
            }
            let _reporting = write_tty(REPORTING_OFF);
            let _restored = stty(&[self.saved_mode.as_str()]);
            self.saw_report.load(Ordering::SeqCst)
        }
    }

    fn read_reports(mut input: File, stop: &AtomicBool, saw_report: &AtomicBool) {
        let mut parser = FocusParser::default();
        let mut buffer = [0_u8; 64];
        while !stop.load(Ordering::SeqCst) {
            match input.read(&mut buffer) {
                Ok(0) => {}
                Ok(count) => {
                    if let Some(focus) = parser.feed(&buffer[..count]) {
                        saw_report.store(true, Ordering::SeqCst);
                        set_current(focus);
                    }
                }
                Err(_) => break,
            }
        }
    }
}
