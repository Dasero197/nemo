//! Commandes par lots : une commande qui accepte une référence accepte aussi
//! une liste, et répète l'opération sur chaque élément.
//!
//! - Une seule référence : comportement et sortie identiques à la forme simple.
//! - Plusieurs références : traitées dans l'ordre (doublons ignorés), un échec
//!   n'arrête pas les suivantes ; un bilan termine la commande, qui échoue si
//!   un élément a échoué. En `--json`, un seul document réunit les résultats.
//! - Une opération destructive demande une seule confirmation pour la liste.

use super::*;

/// Références dans l'ordre donné, sans doublons.
pub(super) fn distinct(references: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    references.iter().filter(|reference| seen.insert(reference.as_str())).cloned().collect()
}

/// Liste lisible pour une question ou un message : `a`, `b`, `c` (… et N autres).
pub(super) fn listed(references: &[String]) -> String {
    const SHOWN: usize = 6;
    let mut shown = references
        .iter()
        .take(SHOWN)
        .map(|reference| format!("`{reference}`"))
        .collect::<Vec<_>>()
        .join(", ");
    if references.len() > SHOWN {
        shown.push_str(&format!(
            " et {}",
            crate::cli::handlers::count_noun((references.len() - SHOWN) as u64, "autre", "autres")
        ));
    }
    shown
}

/// Confirmation d'une opération destructive, une fois pour toute la liste.
/// `--yes` la passe ; en `--json` ou sans terminal, elle est exigée.
pub(super) fn confirm(
    cli: &DispatchOptions,
    question: &str,
    requires_yes: &str,
    cancelled: &str,
) -> Result<()> {
    if cli.yes {
        return Ok(());
    }
    if !can_ask(cli.json, cli.no_interactive) {
        bail!("{requires_yes}");
    }
    if !prompt_yes_no(question)? {
        bail!("{cancelled}");
    }
    Ok(())
}

/// Confirmation d'une opération destructive qui ne porte que sur les références valides.
/// `check` vérifie une référence sans rien modifier (elle existe, son cours accepte le
/// changement) et `question` décrit la liste des références valides. Sans référence valide,
/// aucune question n'est posée : l'exécution qui suit rend l'erreur de chaque référence. Les
/// références invalides ne sont pas écartées de l'exécution, leur erreur figure au bilan.
pub(super) fn confirm_valid(
    cli: &DispatchOptions,
    references: &[String],
    check: impl Fn(&str) -> Result<()>,
    question: impl Fn(&[String]) -> String,
    requires_yes: &str,
    cancelled: &str,
) -> Result<()> {
    if cli.yes {
        return Ok(());
    }
    if !can_ask(cli.json, cli.no_interactive) {
        bail!("{requires_yes}");
    }
    let valid = valid_references(references, check);
    if valid.is_empty() {
        return Ok(());
    }
    confirm(cli, &question(&valid), requires_yes, cancelled)
}

/// Références qui passent la vérification, dans l'ordre donné.
fn valid_references(references: &[String], check: impl Fn(&str) -> Result<()>) -> Vec<String> {
    references.iter().filter(|reference| check(reference).is_ok()).cloned().collect()
}

/// Comme [`for_each`], pour un travail long qu'un arrêt confirmé (Ctrl+C) interrompt sans le
/// reprendre : après l'arrêt, la commande dit laquelle relancer (`restart`) et le processus
/// attend que ce message soit écrit avant de quitter avec le code d'une interruption.
pub(super) fn for_each_restartable(
    cli: &DispatchOptions,
    action: &str,
    references: &[String],
    restart: impl Fn(&str) -> String,
    mut run: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    let hold = crate::cli::shutdown::ExitHold::arm("Annonce de la commande à relancer");
    let outcome = run_batch(
        cli,
        action,
        references,
        &|| nemo_shutdown::token().is_requested(),
        &mut |not_started| {
            let commands = not_started
                .iter()
                .map(|reference| format!("`{}`", restart(reference)))
                .collect::<Vec<_>>()
                .join(", ");
            let message = format!(
                "{action} : arrêt confirmé, {} référence(s) n'ont pas été commencées ({}) ; relance {commands} pour les traiter.",
                not_started.len(),
                listed(not_started),
            );
            let _shown = output::emit_notice_to_stderr(
                cli.json,
                output::PresentationEventClass::Warning,
                &message,
                "Interrompu",
                nemo_core::BadgeTone::Warning,
            );
        },
        |reference| {
            let result = run(reference);
            if let Err(error) = &result
                && nemo_shutdown::token().is_requested()
            {
                // Un travail qui garde des morceaux reçus (transcription distante) a déjà dit
                // comment reprendre : un second avis dirait « aucun résultat partiel ».
                if let Some(message) = generic_interruption_notice(action, reference, &restart) {
                    let _shown = output::emit_notice_to_stderr(
                        cli.json,
                        output::PresentationEventClass::Warning,
                        &message,
                        "Interrompu",
                        nemo_core::BadgeTone::Warning,
                    );
                }
                return Err(interruption_after_cancellation(error));
            }
            result
        },
    );
    hold.release();
    outcome
}

/// L'avis générique, sauf si le travail a déjà annoncé lui-même comment reprendre.
fn generic_interruption_notice(
    action: &str,
    reference: &str,
    restart: &dyn Fn(&str) -> String,
) -> Option<String> {
    if nemo_shutdown::take_resume_advice_given() {
        return None;
    }
    Some(interrupted_work_notice(action, reference, &restart(reference)))
}

/// Message après un arrêt confirmé : ce qui n'est pas repris tout seul, et la commande qui
/// refait le travail.
fn interrupted_work_notice(action: &str, reference: &str, restart: &str) -> String {
    format!(
        "{action} interrompue pour `{reference}` : aucun résultat partiel n'est enregistré ; relance `{restart}` pour la refaire."
    )
}

/// Exécute `run` pour chaque référence. `action` nomme l'opération dans le
/// bilan (« Retrait de ressource »).
pub(super) fn for_each(
    cli: &DispatchOptions,
    action: &str,
    references: &[String],
    run: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    run_batch(
        cli,
        action,
        references,
        &|| nemo_shutdown::token().is_requested(),
        &mut |not_started| {
            let message = format!(
                "{action} : arrêt confirmé, {} référence(s) n'ont pas été commencées ({}).",
                not_started.len(),
                listed(not_started),
            );
            let _shown = output::emit_notice_to_stderr(
                cli.json,
                output::PresentationEventClass::Warning,
                &message,
                "Interrompu",
                nemo_core::BadgeTone::Warning,
            );
        },
        run,
    )
}

/// Boucle commune : après un arrêt confirmé, les références restantes ne sont pas commencées ;
/// `on_stop` reçoit leur liste, une seule fois.
fn run_batch(
    cli: &DispatchOptions,
    action: &str,
    references: &[String],
    stop_requested: &dyn Fn() -> bool,
    on_stop: &mut dyn FnMut(&[String]),
    mut run: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    let references = distinct(references);
    if let [only] = references.as_slice() {
        return run(only).map_err(|error| stopped_error(stop_requested, error));
    }
    let total = references.len();
    let mut items = Vec::with_capacity(total);
    let mut failures = Vec::new();
    let mut skipped = 0;
    for (index, reference) in references.iter().enumerate() {
        if stop_requested() {
            let not_started = &references[index..];
            skipped = not_started.len();
            for reference in not_started {
                items.push(serde_json::json!({ "reference": reference, "status": "not_started" }));
            }
            on_stop(not_started);
            break;
        }
        if !cli.json {
            let _shown = output::emit_notice_to_stderr(
                false,
                output::PresentationEventClass::TaskStarted,
                &format!("{reference} ({}/{total})", index + 1),
                action,
                nemo_core::BadgeTone::Info,
            );
        }
        let (outcome, documents) = if cli.json {
            output::with_json_capture(|| run(reference))
        } else {
            (run(reference), Vec::new())
        };
        match outcome {
            Ok(()) => items.push(serde_json::json!({
                "reference": reference,
                "status": "succeeded",
                // Données métier de chaque document émis par l'élément.
                "results": documents
                    .into_iter()
                    .map(|document| match document {
                        serde_json::Value::Object(mut fields) if fields.contains_key("data") => {
                            fields.remove("data").unwrap_or_default()
                        }
                        other => other,
                    })
                    .collect::<Vec<_>>(),
            })),
            Err(error) => {
                let message = crate::cli::support::error_text(&error);
                if !cli.json {
                    crate::nemo_eprintln!("Échec pour `{reference}` : {message}");
                }
                items.push(serde_json::json!({
                    "reference": reference,
                    "status": "failed",
                    "error": message,
                }));
                failures.push(reference.clone());
            }
        }
    }
    let succeeded = total - failures.len() - skipped;
    if cli.json {
        emit(
            true,
            &serde_json::json!({
                "action": action,
                "total": total,
                "succeeded": succeeded,
                "failed": failures.len(),
                "not_started": skipped,
                "items": items,
            }),
        )?;
    } else {
        let tone = if failures.is_empty() && skipped == 0 {
            nemo_core::BadgeTone::Success
        } else {
            nemo_core::BadgeTone::Warning
        };
        let _shown = output::emit_notice_to_stderr(
            false,
            output::PresentationEventClass::TaskCompleted,
            &format!("{succeeded} sur {total} réussi(s)"),
            action,
            tone,
        );
    }
    if failures.is_empty() && skipped == 0 {
        return Ok(());
    }
    let error = if failures.is_empty() {
        anyhow::anyhow!("{action} : arrêt confirmé, {skipped} sur {total} non commencé(s)")
    } else {
        anyhow::anyhow!(
            "{action} : {} sur {total} en échec ({})",
            failures.len(),
            listed(&failures)
        )
    };
    // Un arrêt confirmé sort toujours avec le code d'une interruption, qu'il tombe entre deux
    // références ou pendant l'une d'elles.
    Err(stopped_error(stop_requested, error))
}

/// L'erreur d'un lot : une interruption (code 130) si un arrêt confirmé a été demandé, sinon
/// l'erreur telle quelle. Une erreur déjà marquée comme interruption n'est pas enveloppée deux fois.
fn stopped_error(stop_requested: &dyn Fn() -> bool, error: anyhow::Error) -> anyhow::Error {
    if stop_requested() && !error.chain().any(|cause| cause.is::<nemo_shutdown::Interrupted>()) {
        interruption_after_cancellation(&error)
    } else {
        error
    }
}

#[cfg(test)]
mod tests {
    use super::{DispatchOptions, interrupted_work_notice, run_batch, valid_references};
    use std::cell::{Cell, RefCell};

    #[test]
    fn a_confirmed_stop_ends_the_batch_and_lists_what_was_not_started() {
        let cli = DispatchOptions { json: true, no_interactive: true, yes: true };
        let stopped = Cell::new(false);
        let started = RefCell::new(Vec::new());
        let announced = RefCell::new(Vec::new());
        let references = ["a", "b", "c"].map(str::to_owned);
        let outcome = run_batch(
            &cli,
            "Normalisation audio",
            &references,
            &|| stopped.get(),
            &mut |not_started| announced.borrow_mut().push(not_started.to_vec()),
            |reference| {
                started.borrow_mut().push(reference.to_owned());
                stopped.set(true);
                anyhow::bail!("interrompu")
            },
        );
        let Err(error) = outcome else { panic!("un lot arrêté échoue") };
        assert!(error.is::<nemo_shutdown::Interrupted>(), "{error:#}");
        assert_eq!(*started.borrow(), ["a"]);
        assert_eq!(*announced.borrow(), [vec!["b".to_owned(), "c".to_owned()]]);
    }

    #[test]
    fn a_stop_between_two_references_exits_as_an_interruption() {
        let cli = DispatchOptions { json: true, no_interactive: true, yes: true };
        let stopped = Cell::new(false);
        let references = ["a", "b"].map(str::to_owned);
        let outcome =
            run_batch(&cli, "Archivage", &references, &|| stopped.get(), &mut |_| {}, |_| {
                stopped.set(true);
                Ok(())
            });
        let Err(error) = outcome else { panic!("des références non commencées font échouer") };
        assert!(error.is::<nemo_shutdown::Interrupted>(), "{error:#}");
        assert!(format!("{error:#}").contains("1 sur 2 non commencé(s)"), "{error:#}");
    }

    #[test]
    fn a_plain_failure_without_stop_is_not_an_interruption() {
        let cli = DispatchOptions { json: true, no_interactive: true, yes: true };
        let references = ["a", "b"].map(str::to_owned);
        let outcome = run_batch(&cli, "Archivage", &references, &|| false, &mut |_| {}, |_| {
            anyhow::bail!("non")
        });
        let Err(error) = outcome else { panic!("échec attendu") };
        assert!(!error.is::<nemo_shutdown::Interrupted>());
    }

    #[test]
    fn a_work_that_gave_its_own_resume_advice_gets_no_contradicting_notice() {
        let restart = |reference: &str| format!("nemo transcribe {reference}");
        let _ = nemo_shutdown::take_resume_advice_given();
        assert!(super::generic_interruption_notice("Transcription", "a", &restart).is_some());
        nemo_shutdown::note_resume_advice_given();
        assert!(super::generic_interruption_notice("Transcription", "a", &restart).is_none());
        // L'oubli est immédiat : la référence suivante reçoit son avis.
        assert!(super::generic_interruption_notice("Transcription", "b", &restart).is_some());
    }

    #[test]
    fn the_interruption_notice_names_the_command_to_run_again() {
        let notice =
            interrupted_work_notice("Extraction PDF", "01a22bdc", "nemo extract 01a22bdc --ocr");
        assert!(notice.contains("`nemo extract 01a22bdc --ocr`"), "{notice}");
        assert!(notice.contains("aucun résultat partiel n'est enregistré"), "{notice}");
    }

    #[test]
    fn the_confirmation_only_concerns_references_that_pass_the_check() {
        let references = ["bonne", "absente", "autre"].map(str::to_owned);
        let valid = valid_references(&references, |reference| {
            if reference == "absente" { anyhow::bail!("ressource introuvable") } else { Ok(()) }
        });
        assert_eq!(valid, ["bonne", "autre"]);
        assert!(valid_references(&references, |_| anyhow::bail!("non")).is_empty());
    }
}
