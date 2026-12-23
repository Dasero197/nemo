//! Vues de présentation spécialisées, réparties par domaine.

use super::*;

mod academic;
mod audio;
mod compaction;
mod digest;
mod documents;
mod jobs;
mod materials;
mod questions;
mod system;
mod topics;
mod workload;

pub(crate) use academic::*;
pub(crate) use audio::*;
pub(crate) use compaction::*;
pub(crate) use digest::*;
pub(crate) use documents::*;
pub(crate) use jobs::*;
pub(crate) use materials::*;
pub(crate) use questions::*;
pub(crate) use system::*;
pub(crate) use topics::*;
pub(crate) use workload::*;

/// Nombre de motifs détaillés dans le paragraphe des questions écartées.
const DROPPED_CAUSES_SHOWN: usize = 3;

/// Paragraphe annonçant les questions que l'IA a proposées mais que Nemo a écartées parce
/// qu'elles enfreignent le contrat de réponse : sans lui, un lot entièrement invalide
/// ressemblerait à une réponse vide et réussie.
pub(super) fn dropped_questions_paragraph(reasons: &[String]) -> Option<String> {
    if reasons.is_empty() {
        return None;
    }
    let count = reasons.len();
    let mut shown = reasons
        .iter()
        .take(DROPPED_CAUSES_SHOWN)
        .map(|reason| reason.trim_end_matches('.').to_owned())
        .collect::<Vec<_>>()
        .join(" ; ");
    if count > DROPPED_CAUSES_SHOWN {
        let rest = count - DROPPED_CAUSES_SHOWN;
        shown.push_str(&format!(" ; et {rest} autre{}", if rest > 1 { "s" } else { "" }));
    }
    let (noun, adjective) = if count > 1 {
        ("questions écartées", "invalides")
    } else {
        ("question écartée", "invalide")
    };
    Some(format!(
        "{count} {noun} car {adjective} dans la réponse de l'IA : {shown}. Relance la commande (`--recompute` pour forcer un nouveau calcul) si le résultat est trop court."
    ))
}

#[cfg(test)]
mod dropped_questions_tests {
    use super::dropped_questions_paragraph;

    #[test]
    fn nothing_is_said_when_no_question_was_dropped() {
        assert_eq!(dropped_questions_paragraph(&[]), None);
    }

    #[test]
    fn a_fully_invalid_batch_tells_the_user_why_it_is_empty() {
        let reasons = vec![
            "énoncé de la question 1 trop long (maximum 4000 caractères)".to_owned(),
            "topic inconnu dans la question 2".to_owned(),
        ];
        let text = dropped_questions_paragraph(&reasons).unwrap_or_default();
        assert!(text.starts_with("2 questions écartées car invalides"), "{text}");
        assert!(text.contains("trop long"), "{text}");
        assert!(text.contains("topic inconnu"), "{text}");
    }

    #[test]
    fn extra_causes_are_counted_not_listed() {
        let reasons = (1..=5).map(|n| format!("cause {n}")).collect::<Vec<_>>();
        let text = dropped_questions_paragraph(&reasons).unwrap_or_default();
        assert!(text.contains("cause 3 ; et 2 autres"), "{text}");
        assert!(!text.contains("cause 4"), "{text}");
    }
}
