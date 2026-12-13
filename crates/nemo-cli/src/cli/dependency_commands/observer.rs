//! Observateur d'installation : progression sur la sortie d'erreur et confirmation des replis.

use super::*;

use super::view::outcome_label;

/// Affiche la progression sur la sortie d'erreur (la sortie standard reste
/// réservée au résultat, JSON compris) et confirme les replis.
pub(super) struct CliObserver {
    pub(super) yes: bool,
    pub(super) interactive: bool,
    pub(super) last_download: Option<(ResourceId, u64)>,
}

/// Pas d'affichage de la progression d'un téléchargement.
const DOWNLOAD_REPORT_STEP: u64 = 25 * 1024 * 1024;

impl InstallObserver for CliObserver {
    fn on_event(&mut self, event: &InstallEvent) {
        match event {
            InstallEvent::Attempt { id, description, .. } => {
                crate::nemo_eprintln!("→ {} : {description}", id.display_name());
            }
            InstallEvent::Command { command, .. } => crate::nemo_eprintln!("  $ {command}"),
            InstallEvent::Download { id, received, total } => {
                let previous = match self.last_download {
                    Some((last_id, bytes)) if last_id == *id && bytes <= *received => Some(bytes),
                    _ => None,
                };
                let complete = total.is_some_and(|total| total == *received);
                let due = previous
                    .is_none_or(|bytes| received.saturating_sub(bytes) >= DOWNLOAD_REPORT_STEP);
                if due || complete {
                    self.last_download = Some((*id, *received));
                    let total = total
                        .map(|total| format!(" / {}", nemo_app::human_bytes(total)))
                        .unwrap_or_default();
                    crate::nemo_eprintln!(
                        "  téléchargé {}{total}",
                        nemo_app::human_bytes(*received)
                    );
                }
            }
            InstallEvent::Retrying { attempt, delay_ms, reason, .. } => {
                crate::nemo_eprintln!(
                    "  nouvel essai ({attempt}) dans {} s : {reason}",
                    delay_ms.div_ceil(1000)
                );
            }
            InstallEvent::AttemptFailed { message, .. } => {
                crate::nemo_eprintln!("  échec : {message}")
            }
            InstallEvent::Finished { id, outcome } => {
                crate::nemo_eprintln!("{} : {}", id.display_name(), outcome_label(outcome));
            }
        }
    }

    fn confirm_fallback(&mut self, request: &FallbackRequest<'_>) -> bool {
        if self.yes {
            return true;
        }
        let mut conditions = Vec::new();
        if request.new_privileges {
            conditions.push("droits administrateur".to_owned());
        }
        if !request.new_prerequisites.is_empty() {
            let names =
                request.new_prerequisites.iter().map(|id| id.display_name()).collect::<Vec<_>>();
            conditions.push(format!("installation préalable de {}", names.join(", ")));
        }
        let question = format!(
            "{} : la méthode précédente a échoué ({}). Essayer {} ({}) ?",
            request.id.display_name(),
            request.failure,
            request.candidate.description,
            conditions.join(", ")
        );
        if !self.interactive {
            crate::nemo_eprintln!(
                "{question} Repli non tenté sans confirmation : relance avec --yes pour l'accepter."
            );
            return false;
        }
        super::interactions::prompt_yes_no(&question).unwrap_or(false)
    }
}
