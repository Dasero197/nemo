//! Interface de l'arrêt propre : question au premier Ctrl+C et messages d'arrêt.

use std::io::{self, IsTerminal};
use std::sync::Arc;
use std::time::Duration;

use nemo_core::BadgeTone;
use nemo_shutdown::{ExitRequest, ShutdownNotice, ShutdownPolicy, ShutdownUi};

use super::output::{PresentationEventClass, emit_notice_to_stderr, finish_transient_stderr};

/// Code de sortie d'une commande interrompue par l'utilisateur (Ctrl+C à une
/// question, téléchargements interrompus…) ; `None` pour un vrai échec.
pub(crate) fn interruption_exit_code(error: &anyhow::Error) -> Option<std::process::ExitCode> {
    error.chain().any(|cause| cause.is::<nemo_shutdown::Interrupted>()).then(|| {
        std::process::ExitCode::from(
            u8::try_from(nemo_shutdown::Interrupted::EXIT_CODE).unwrap_or(130),
        )
    })
}

/// Code rendu quand la sortie standard est fermée par le programme qui lit le tube
/// (`nemo guide | head`) : celui d'un processus tué par SIGPIPE, sans message.
pub(crate) const BROKEN_PIPE_EXIT_CODE: u8 = 141;

/// L'écriture de la présentation a rencontré un tube fermé : ce n'est pas une erreur
/// de Nemo. Un `BrokenPipe` venu d'ailleurs (réseau, processus fils) reste une erreur.
pub(crate) fn is_broken_pipe(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.downcast_ref::<std::io::Error>().is_some_and(super::output::is_output_closed)
    })
}

/// Installe la gestion de l'arrêt pour la commande en cours. Un échec n'empêche pas
/// la commande de s'exécuter : il est seulement journalisé.
pub(super) fn install(json: bool, no_interactive: bool) {
    let interactive = !json && !no_interactive && io::stdin().is_terminal();
    let policy = ShutdownPolicy {
        confirm_interrupt: interactive,
        protection_timeout: Duration::from_secs(30),
        activity_grace: Duration::from_secs(10),
    };
    if let Err(error) = nemo_shutdown::install(policy, Arc::new(CliShutdownUi { json })) {
        tracing::warn!(%error, "gestion de l'arrêt propre indisponible");
    }
}

/// Retient la sortie du processus après un arrêt confirmé, jusqu'à ce que la
/// commande ait affiché ce qu'elle doit dire (comment reprendre un travail
/// interrompu). Sans elle, le superviseur quitte dès que l'activité IA se
/// termine, parfois avant que le fil principal écrive son conseil.
///
/// La protection n'existe que si l'arrêt est demandé : une exécution normale ne
/// change pas la manière dont Ctrl+C est traité.
pub(crate) struct ExitHold {
    slot: Arc<std::sync::Mutex<Option<nemo_shutdown::Protection>>>,
    _subscription: nemo_shutdown::Subscription,
}

impl ExitHold {
    /// Arme la retenue sur le contrôleur global.
    pub(crate) fn arm(label: &'static str) -> Self {
        Self::arm_on(&nemo_shutdown::global(), label)
    }

    fn arm_on(controller: &Arc<nemo_shutdown::Controller>, label: &'static str) -> Self {
        let slot = Arc::new(std::sync::Mutex::new(None));
        let held = Arc::clone(&slot);
        let owner = Arc::clone(controller);
        let subscription = controller.token().on_request(move || {
            let mut guard = held.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.is_none() {
                *guard = Some(owner.protect(label));
            }
        });
        Self { slot, _subscription: subscription }
    }

    /// Libère la retenue : le processus peut quitter.
    pub(crate) fn release(&self) {
        drop(self.slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take());
    }
}

impl Drop for ExitHold {
    fn drop(&mut self) {
        self.release();
    }
}

struct CliShutdownUi {
    json: bool,
}

fn describe(in_progress: &ExitRequest) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.extend(in_progress.activities.iter().cloned());
    parts.extend(in_progress.protections.iter().map(|label| format!("{label} (à terminer)")));
    parts.join(", ")
}

impl CliShutdownUi {
    fn notice(&self, event: PresentationEventClass, message: &str, label: &str, tone: BadgeTone) {
        let _cleared = finish_transient_stderr();
        // Le message d'arrêt est un confort : son échec d'affichage ne change pas l'arrêt.
        let _shown = emit_notice_to_stderr(self.json, event, message, label, tone);
    }
}

impl ShutdownUi for CliShutdownUi {
    fn confirm_exit(&self, in_progress: &ExitRequest) -> bool {
        // Suspend la surveillance du focus (le terminal retrouve son mode normal)
        // et rappelle la question si elle reste sans réponse.
        let _waiting = nemo_notify::awaiting_input("Quitter Nemo ? Une opération est en cours.");
        // La ligne de progression se tait tant que la question attend : sinon son
        // prochain rafraîchissement efface la question. L'avis d'arrêt forcé reste écrit.
        let _quiet = super::output::pause_transient_stderr();
        self.notice(
            PresentationEventClass::Warning,
            &format!("Interruption demandée pendant : {}.", describe(in_progress)),
            "Ctrl+C",
            BadgeTone::Warning,
        );
        // Sans réponse lisible, on suit l'intention du Ctrl+C : quitter proprement.
        super::interactions::prompt_yes_no_on_terminal(
            "Quitter Nemo ? Le travail en cours s'arrêtera à son prochain point sûr et restera reprenable.",
        )
        .unwrap_or(true)
    }

    fn report(&self, notice: &ShutdownNotice) {
        match notice {
            ShutdownNotice::Declined => self.notice(
                PresentationEventClass::Notification,
                "Reprise : le travail continue.",
                "Continué",
                BadgeTone::Info,
            ),
            ShutdownNotice::Stopping { in_progress } if !in_progress.is_empty() => self.notice(
                PresentationEventClass::Warning,
                &format!(
                    "Arrêt en cours : attente de {}. Ctrl+C à nouveau pour forcer.",
                    describe(in_progress)
                ),
                "Arrêt",
                BadgeTone::Warning,
            ),
            ShutdownNotice::TimedOut { in_progress } => self.notice(
                PresentationEventClass::Warning,
                &format!(
                    "Délai dépassé, arrêt sans attendre : {}. Relance la commande pour reprendre.",
                    describe(in_progress)
                ),
                "Arrêt",
                BadgeTone::Warning,
            ),
            ShutdownNotice::Forced { in_progress } if !in_progress.is_empty() => self.notice(
                PresentationEventClass::Error,
                &format!(
                    "Arrêt forcé pendant : {}. Relance la commande pour reprendre ; `nemo doctor` vérifie le vault.",
                    describe(in_progress)
                ),
                "Forcé",
                BadgeTone::Error,
            ),
            _ => {}
        }
    }
}

#[cfg(test)]
mod broken_pipe_tests {
    use super::is_broken_pipe;
    use std::io::{Error, ErrorKind};

    struct ClosedWriter(ErrorKind);

    impl std::io::Write for ClosedWriter {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(Error::from(self.0))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn output_failure(kind: ErrorKind) -> anyhow::Error {
        let result =
            crate::cli::output::render_paragraph_to(&mut ClosedWriter(kind), "x", true, false);
        let error = result.err().unwrap_or_else(|| Error::from(ErrorKind::Other));
        anyhow::Error::new(error).context("écriture")
    }

    #[test]
    fn a_closed_output_pipe_is_found_anywhere_in_the_chain() {
        assert!(is_broken_pipe(&output_failure(ErrorKind::BrokenPipe)));
        assert!(!is_broken_pipe(&output_failure(ErrorKind::NotFound)));
    }

    #[test]
    fn a_broken_pipe_from_the_network_or_a_child_is_still_an_error() {
        let network = anyhow::Error::new(Error::from(ErrorKind::BrokenPipe)).context("requête");
        assert!(!is_broken_pipe(&network));
    }
}

#[cfg(test)]
mod exit_hold_tests {
    use super::ExitHold;

    #[test]
    fn a_confirmed_stop_waits_for_the_advice_before_the_process_may_exit() {
        let controller = nemo_shutdown::Controller::new();
        let hold = ExitHold::arm_on(&controller, "Annonce de la reprise");
        // Pas d'arrêt demandé : rien n'est retenu.
        assert!(controller.in_progress().is_empty());
        controller.request();
        assert_eq!(controller.in_progress().protections, vec!["Annonce de la reprise".to_owned()]);
        // Le conseil est affiché : le processus peut quitter.
        hold.release();
        assert!(controller.in_progress().is_empty());
    }

    #[test]
    fn a_hold_armed_after_the_request_is_taken_at_once_and_dropped_with_the_guard() {
        let controller = nemo_shutdown::Controller::new();
        controller.request();
        let hold = ExitHold::arm_on(&controller, "Annonce de la reprise");
        assert_eq!(controller.in_progress().protections.len(), 1);
        drop(hold);
        assert!(controller.in_progress().is_empty());
    }
}
