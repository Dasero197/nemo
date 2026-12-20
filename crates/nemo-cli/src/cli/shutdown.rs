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
