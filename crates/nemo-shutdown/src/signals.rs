//! Interception des signaux et superviseur d'arrêt.
//!
//! Deux fils : le fil des signaux réagit immédiatement (arrêt forcé au second Ctrl+C)
//! et transmet le reste au superviseur, qui peut bloquer (confirmation, attente) sans
//! empêcher la réception des signaux suivants.

use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};

use crate::{Controller, Decision, Immediate, ShutdownError, ShutdownNotice, ShutdownPolicy};
use crate::{ShutdownUi, Signal};

pub(crate) fn start(
    controller: Arc<Controller>,
    policy: ShutdownPolicy,
    ui: Arc<dyn ShutdownUi>,
) -> Result<(), ShutdownError> {
    let (sender, receiver) = channel::<Signal>();
    listen(Arc::clone(&controller), Arc::clone(&ui), sender)?;
    std::thread::Builder::new()
        .name("nemo-shutdown".to_owned())
        .spawn(move || {
            for signal in receiver {
                if let Decision::Exit(code) = controller.handle(signal, &policy, ui.as_ref()) {
                    controller.terminate_children();
                    crate::run_exit_hooks();
                    std::process::exit(code);
                }
            }
        })
        .map_err(|error| ShutdownError::Signals(error.to_string()))?;
    Ok(())
}

fn react(controller: &Controller, ui: &dyn ShutdownUi, sender: &Sender<Signal>, signal: Signal) {
    match controller.on_signal(signal) {
        Immediate::Force(code) => {
            ui.report(&ShutdownNotice::Forced { in_progress: controller.in_progress() });
            controller.terminate_children();
            crate::run_exit_hooks();
            std::process::exit(code);
        }
        Immediate::Forward => {
            // Le superviseur ne s'arrête qu'avec le processus : un envoi raté est sans objet.
            let _sent = sender.send(signal);
        }
        Immediate::Ignore => {}
    }
}

#[cfg(unix)]
fn listen(
    controller: Arc<Controller>,
    ui: Arc<dyn ShutdownUi>,
    sender: Sender<Signal>,
) -> Result<(), ShutdownError> {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    use signal_hook::iterator::Signals;

    let mut signals = Signals::new([SIGINT, SIGTERM, SIGHUP])
        .map_err(|error| ShutdownError::Signals(error.to_string()))?;
    std::thread::Builder::new()
        .name("nemo-signals".to_owned())
        .spawn(move || {
            for raw in signals.forever() {
                let signal = match raw {
                    SIGTERM => Signal::Terminate,
                    SIGHUP => Signal::Hangup,
                    _ => Signal::Interrupt,
                };
                react(&controller, ui.as_ref(), &sender, signal);
            }
        })
        .map_err(|error| ShutdownError::Signals(error.to_string()))?;
    Ok(())
}

#[cfg(windows)]
fn listen(
    controller: Arc<Controller>,
    ui: Arc<dyn ShutdownUi>,
    sender: Sender<Signal>,
) -> Result<(), ShutdownError> {
    ctrlc::set_handler(move || react(&controller, ui.as_ref(), &sender, Signal::Interrupt))
        .map_err(|error| ShutdownError::Signals(error.to_string()))
}

#[cfg(not(any(unix, windows)))]
fn listen(
    _controller: Arc<Controller>,
    _ui: Arc<dyn ShutdownUi>,
    _sender: Sender<Signal>,
) -> Result<(), ShutdownError> {
    Ok(())
}
