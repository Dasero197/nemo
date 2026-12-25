//! Interface de l'arrêt propre : question au premier Ctrl+C et messages d'arrêt.

use std::io::{self, IsTerminal};
use std::sync::Arc;
use std::time::Duration;

use nemo_core::BadgeTone;
use nemo_shutdown::{ExitRequest, ShutdownNotice, ShutdownPolicy, ShutdownUi};

use super::output::{PresentationEventClass, emit_notice_to_stderr, finish_transient_stderr};

/// Code de sortie d'une commande interrompue par l'utilisateur (Ctrl+C à une
/// question, téléchargements interrompus…) ; `None` pour un vrai échec.
///
/// Un appel IA annulé après un arrêt confirmé compte aussi comme une
/// interruption, quel que soit le chemin d'erreur qui l'a remonté : le drapeau
/// d'arrêt est posé avant que l'annulation atteigne l'appel, donc l'ordre des
/// événements ne change plus le code (130, jamais 2).
pub(crate) fn interruption_exit_code(error: &anyhow::Error) -> Option<std::process::ExitCode> {
    interruption_exit_code_given(error, nemo_shutdown::token().is_requested())
}

fn interruption_exit_code_given(
    error: &anyhow::Error,
    stop_requested: bool,
) -> Option<std::process::ExitCode> {
    let interrupted = error.chain().any(|cause| cause.is::<nemo_shutdown::Interrupted>())
        || (stop_requested && super::support::is_ai_cancelled(error));
    interrupted.then(|| {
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

/// Libellé à la minuscule initiale (« Génération IA » devient « génération IA »), sauf
/// pour un sigle (« IA locale »), pour qu'il se lise au milieu d'une phrase.
fn lower_first(label: &str) -> String {
    let mut chars = label.chars();
    match (chars.next(), chars.next()) {
        (Some(first), Some(second)) if first.is_uppercase() && !second.is_uppercase() => {
            first.to_lowercase().chain(label.chars().skip(1)).collect()
        }
        _ => label.to_owned(),
    }
}

/// Ce qui est en cours : activités puis sections protégées, en groupes nominaux à la
/// minuscule séparés par des points-virgules (aucune élision à gérer).
fn describe(in_progress: &ExitRequest) -> String {
    in_progress
        .activities
        .iter()
        .chain(in_progress.protections.iter())
        .map(|label| lower_first(label))
        .collect::<Vec<_>>()
        .join(" ; ")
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
        follow_the_interrupt_when_unanswered(super::interactions::prompt_yes_no_on_terminal(
            "Quitter Nemo ? Le travail en cours s'arrêtera à son prochain point sûr ; tu pourras le relancer ensuite.",
        ))
    }

    fn report(&self, notice: &ShutdownNotice) {
        if let Some((event, message, label, tone)) = stop_notice(notice) {
            self.notice(event, &message, label, tone);
        }
    }
}

/// Réponse à « Quitter Nemo ? » : sans réponse lisible (pas de terminal, entrée
/// fermée), on suit l'intention du Ctrl+C et on quitte proprement.
fn follow_the_interrupt_when_unanswered(answer: anyhow::Result<bool>) -> bool {
    answer.unwrap_or(true)
}

/// Avis affiché pour chaque étape de l'arrêt : classe, texte, étiquette et ton.
fn stop_notice(
    notice: &ShutdownNotice,
) -> Option<(PresentationEventClass, String, &'static str, BadgeTone)> {
    match notice {
        ShutdownNotice::Declined => Some((
            PresentationEventClass::Notification,
            "Reprise : le travail continue.".to_owned(),
            "Continué",
            BadgeTone::Info,
        )),
        ShutdownNotice::Stopping { in_progress } if !in_progress.is_empty() => Some((
            PresentationEventClass::Warning,
            format!(
                "Arrêt en cours : attente de la fin de : {}. Ctrl+C à nouveau pour forcer.",
                describe(in_progress)
            ),
            "Arrêt",
            BadgeTone::Warning,
        )),
        ShutdownNotice::TimedOut { in_progress } => Some((
            PresentationEventClass::Warning,
            format!(
                "Délai dépassé, arrêt sans attendre : {}. Relance la commande pour reprendre.",
                describe(in_progress)
            ),
            "Arrêt",
            BadgeTone::Warning,
        )),
        ShutdownNotice::Forced { in_progress } if !in_progress.is_empty() => Some((
            PresentationEventClass::Error,
            format!(
                "Arrêt forcé pendant : {}. Relance la commande pour reprendre ; `nemo doctor` vérifie le vault.",
                describe(in_progress)
            ),
            "Forcé",
            BadgeTone::Error,
        )),
        _ => None,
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
mod describe_tests {
    use super::{ExitRequest, describe, stop_notice};
    use nemo_shutdown::ShutdownNotice;

    fn request(activities: &[&str], protections: &[&str]) -> ExitRequest {
        ExitRequest {
            activities: activities.iter().map(|label| (*label).to_owned()).collect(),
            protections: protections.iter().map(|label| (*label).to_owned()).collect(),
        }
    }

    #[test]
    fn labels_are_lower_case_noun_groups_separated_by_semicolons() {
        let running = request(
            &["Génération IA du digest", "extraction PDF"],
            &["Annonce de la commande à relancer"],
        );
        assert_eq!(
            describe(&running),
            "génération IA du digest ; extraction PDF ; annonce de la commande à relancer"
        );
    }

    #[test]
    fn the_stop_notice_has_no_elision_and_no_internal_suffix() -> Result<(), &'static str> {
        let running = request(&["installation de deep-filter"], &["Annonce de l'envoi interrompu"]);
        let (_, message, _, _) =
            stop_notice(&ShutdownNotice::Stopping { in_progress: running }).ok_or("un avis")?;
        assert!(
            message.contains("attente de la fin de : installation de deep-filter ;"),
            "{message}"
        );
        assert!(!message.contains("(à terminer)"), "{message}");
        assert!(!message.contains("attente de installation"), "{message}");
        Ok(())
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

#[cfg(test)]
mod stop_notice_tests {
    use super::{PresentationEventClass, follow_the_interrupt_when_unanswered, stop_notice};
    use nemo_shutdown::{ExitRequest, ShutdownNotice};

    fn digest_in_progress() -> ExitRequest {
        ExitRequest {
            protections: Vec::new(), activities: vec!["Génération du digest".to_owned()]
        }
    }

    #[test]
    fn the_second_ctrl_c_names_the_work_and_how_to_resume_it() -> Result<(), &'static str> {
        let notice = ShutdownNotice::Forced { in_progress: digest_in_progress() };
        let (event, message, label, _) = stop_notice(&notice).ok_or("un avis d'arrêt forcé")?;
        assert!(matches!(event, PresentationEventClass::Error));
        assert_eq!(label, "Forcé");
        assert!(message.contains("génération du digest"), "{message}");
        assert!(message.contains("Relance la commande pour reprendre"), "{message}");
        assert!(message.contains("`nemo doctor`"), "{message}");
        Ok(())
    }

    #[test]
    fn a_forced_stop_with_nothing_running_stays_silent() {
        let nothing = ShutdownNotice::Forced { in_progress: ExitRequest::default() };
        assert!(stop_notice(&nothing).is_none());
        let waiting = ShutdownNotice::Stopping { in_progress: ExitRequest::default() };
        assert!(stop_notice(&waiting).is_none());
    }

    #[test]
    fn the_first_stop_tells_that_a_second_ctrl_c_forces_it() -> Result<(), &'static str> {
        let notice = ShutdownNotice::Stopping { in_progress: digest_in_progress() };
        let (_, message, _, _) = stop_notice(&notice).ok_or("un avis d'arrêt en cours")?;
        assert!(message.contains("Ctrl+C à nouveau pour forcer"), "{message}");
        Ok(())
    }

    #[test]
    fn an_unreadable_answer_follows_the_ctrl_c_intent() {
        let unreadable = Err(anyhow::anyhow!("entrée fermée"));
        assert!(follow_the_interrupt_when_unanswered(unreadable));
        assert!(follow_the_interrupt_when_unanswered(Ok(true)));
        assert!(!follow_the_interrupt_when_unanswered(Ok(false)), "un « non » fait continuer");
    }
}

#[cfg(test)]
mod exit_code_order_tests {
    use super::interruption_exit_code_given;
    use nemo_ai::AiError;
    use std::process::ExitCode;

    #[test]
    fn a_cancelled_ai_call_after_a_confirmed_stop_exits_130_whatever_the_order() {
        let cancelled = anyhow::Error::new(AiError::Cancelled).context("digest run");
        assert_eq!(interruption_exit_code_given(&cancelled, true), Some(ExitCode::from(130)));
    }

    #[test]
    fn a_cancelled_ai_call_without_a_stop_request_stays_an_ordinary_failure() {
        let cancelled = anyhow::Error::new(AiError::Cancelled);
        assert_eq!(interruption_exit_code_given(&cancelled, false), None);
        let real = anyhow::anyhow!("échec réel");
        assert_eq!(interruption_exit_code_given(&real, true), None);
    }
}
