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
        shown.push_str(&format!(" et {} autres", references.len() - SHOWN));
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
    if cli.json || cli.no_interactive || !io::stdin().is_terminal() {
        bail!("{requires_yes}");
    }
    if !prompt_yes_no(question)? {
        bail!("{cancelled}");
    }
    Ok(())
}

/// Exécute `run` pour chaque référence. `action` nomme l'opération dans le
/// bilan (« Retrait de ressource »).
pub(super) fn for_each(
    cli: &DispatchOptions,
    action: &str,
    references: &[String],
    mut run: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    let references = distinct(references);
    if let [only] = references.as_slice() {
        return run(only);
    }
    let total = references.len();
    let mut items = Vec::with_capacity(total);
    let mut failures = Vec::new();
    for (index, reference) in references.iter().enumerate() {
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
                let message = format!("{error:#}");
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
    let succeeded = total - failures.len();
    if cli.json {
        emit(
            true,
            &serde_json::json!({
                "action": action,
                "total": total,
                "succeeded": succeeded,
                "failed": failures.len(),
                "items": items,
            }),
        )?;
    } else {
        let tone = if failures.is_empty() {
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
    if failures.is_empty() {
        Ok(())
    } else {
        bail!("{action} : {} sur {total} en échec ({})", failures.len(), listed(&failures))
    }
}
