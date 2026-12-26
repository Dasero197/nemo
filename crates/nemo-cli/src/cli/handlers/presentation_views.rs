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
    dropped_paragraph(
        reasons,
        ("question écartée", "invalide"),
        ("questions écartées", "invalides"),
    )
}

/// Même paragraphe pour les suggestions de notions que l'IA a proposées mais que Nemo a écartées.
pub(super) fn dropped_suggestions_paragraph(reasons: &[String]) -> Option<String> {
    dropped_paragraph(
        reasons,
        ("suggestion écartée", "invalide"),
        ("suggestions écartées", "invalides"),
    )
}

/// Paragraphe des éléments et preuves du digest que Nemo a écartés parce que la source ne les
/// confirme pas : l'utilisateur sait ainsi que du contenu produit par l'IA manque, et pourquoi.
pub(super) fn dropped_digest_items_paragraph(reasons: &[String]) -> Option<String> {
    if reasons.is_empty() {
        return None;
    }
    let count = reasons.len();
    let noun =
        if count > 1 { "éléments ou preuves écartés" } else { "élément ou preuve écarté" };
    Some(format!(
        "{count} {noun} du digest car la source ne les confirme pas : {}. La liste complète est dans le manifeste du run (`digest_items_dropped`).",
        shown_causes(reasons)
    ))
}

fn shown_causes(reasons: &[String]) -> String {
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
    shown
}

fn dropped_paragraph(
    reasons: &[String],
    singular: (&str, &str),
    plural: (&str, &str),
) -> Option<String> {
    if reasons.is_empty() {
        return None;
    }
    let count = reasons.len();
    let shown = shown_causes(reasons);
    let (noun, adjective) = if count > 1 { plural } else { singular };
    Some(format!(
        "{count} {noun} car {adjective} dans la réponse de l'IA : {shown}. Relance la commande (`--recompute` pour forcer un nouveau calcul) si le résultat est trop court."
    ))
}

#[cfg(test)]
mod dropped_questions_tests {
    use super::{
        dropped_digest_items_paragraph, dropped_questions_paragraph, dropped_suggestions_paragraph,
    };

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
    fn dropped_digest_items_are_named_with_their_cause_and_capped() {
        assert_eq!(dropped_digest_items_paragraph(&[]), None);
        let one = dropped_digest_items_paragraph(&["élément « A » écarté : citation".to_owned()])
            .unwrap_or_default();
        assert!(one.starts_with("1 élément ou preuve écarté du digest car la source"), "{one}");
        assert!(one.contains("élément « A » écarté : citation"), "{one}");
        let many: Vec<String> = (1..=5).map(|index| format!("motif {index}")).collect();
        let text = dropped_digest_items_paragraph(&many).unwrap_or_default();
        assert!(text.starts_with("5 éléments ou preuves écartés"), "{text}");
        assert!(text.contains("motif 3 ; et 2 autres"), "{text}");
        assert!(!text.contains("motif 4"), "{text}");
    }

    #[test]
    fn dropped_topic_suggestions_are_named_as_suggestions() {
        let one =
            dropped_suggestions_paragraph(&["topic hors du cours".to_owned()]).unwrap_or_default();
        assert!(one.starts_with("1 suggestion écartée car invalide"), "{one}");
        let two =
            dropped_suggestions_paragraph(&["a".to_owned(), "b".to_owned()]).unwrap_or_default();
        assert!(two.starts_with("2 suggestions écartées car invalides"), "{two}");
    }

    #[test]
    fn extra_causes_are_counted_not_listed() {
        let reasons = (1..=5).map(|n| format!("cause {n}")).collect::<Vec<_>>();
        let text = dropped_questions_paragraph(&reasons).unwrap_or_default();
        assert!(text.contains("cause 3 ; et 2 autres"), "{text}");
        assert!(!text.contains("cause 4"), "{text}");
    }
}
