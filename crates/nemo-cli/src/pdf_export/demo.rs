//! Document synthétique exhaustif de prévisualisation des templates Typst.

use anyhow::Result;
use nemo_domain::digest::{
    DigestEvidence, DigestImportance, DigestItem, DigestItemKind, DigestItemPresentation,
    DigestPurpose, DigestReviewState,
};
use nemo_export::{
    ApprovedDigestDocument, DetailLevel, DocumentMetadata, PdfProfile, ReviewState,
    ReviewedDigestItem, SelectionOptions,
};

/// Document synthétique exhaustif destiné à prévisualiser un template Typst
/// sans vault, digest réel ni fournisseur IA.
pub fn demo_document() -> Result<ApprovedDigestDocument> {
    let samples = [
        (
            DigestItemKind::CourseOutline,
            "Plan du cours : bases, méthodes, applications et évaluation.",
            "Vue d'ensemble des objectifs et de la progression du cours.",
            None,
        ),
        (
            DigestItemKind::Section,
            "Partie I — Construire et interpréter un modèle statistique.",
            "Cette section présente les étapes de formalisation d'un problème.",
            None,
        ),
        (
            DigestItemKind::Summary,
            "Un modèle relie des variables observées à une question mesurable.",
            "Le résumé rassemble les idées nécessaires avant les exercices.",
            None,
        ),
        (
            DigestItemKind::Definition,
            "Une variable aléatoire associe une valeur numérique à chaque issue d'une expérience.",
            "La définition distingue l'expérience, l'ensemble des issues et la valeur mesurée.",
            None,
        ),
        (
            DigestItemKind::Formula,
            "Espérance d'une variable discrète : somme des valeurs pondérées par leurs probabilités.",
            "La formule montre une expression mathématique et son explication associée.",
            Some(r"\mathbb{E}[X] = \sum_{i=1}^{n} x_i \cdot p_i"),
        ),
        (
            DigestItemKind::Example,
            "Pour un dé équilibré, la probabilité d'obtenir un nombre pair est 3/6, soit 1/2.",
            "Exemple numérique avec données, calcul intermédiaire et résultat interprétable.",
            None,
        ),
        (
            DigestItemKind::Exercise,
            "Un échantillon contient 12, 14, 14, 16 et 19. Calculer la moyenne et la médiane.",
            "Énoncé autonome destiné à vérifier la compréhension des indicateurs.",
            None,
        ),
        (
            DigestItemKind::ProfessorEmphasis,
            "Toujours préciser les hypothèses avant d'utiliser une formule.",
            "Point explicitement souligné pendant le cours, à conserver dans le support.",
            None,
        ),
        (
            DigestItemKind::Uncertainty,
            "Le cours ne précise pas si la variance est calculée sur la population ou l'échantillon.",
            "Exemple de contenu incertain à distinguer visuellement sans le transformer en fait.",
            None,
        ),
        (
            DigestItemKind::GlossaryEntry,
            "Écart-type",
            "Racine carrée positive de la variance ; il s'exprime dans l'unité de la variable.",
            None,
        ),
        (
            DigestItemKind::FlashcardDraft,
            "Question : que mesure la médiane ? Réponse : la valeur centrale d'une série ordonnée.",
            "Carte proposée avec un recto interrogatif et une réponse concise.",
            None,
        ),
        (
            DigestItemKind::QuestionDraft,
            "Quelle propriété distingue une médiane d'une moyenne arithmétique ?",
            "Question de révision proposée ; elle n'est pas présentée comme une évaluation validée.",
            None,
        ),
        (
            DigestItemKind::EssentialPoint,
            "Une corrélation n'établit pas, à elle seule, un lien de causalité.",
            "Point essentiel à mémoriser et à mobiliser dans l'interprétation des résultats.",
            None,
        ),
        (
            DigestItemKind::ComprehensionQuestion,
            "Pourquoi une valeur extrême influence-t-elle davantage la moyenne que la médiane ?",
            "Question destinée à vérifier la compréhension du comportement des indicateurs.",
            None,
        ),
        (
            DigestItemKind::Application,
            "Choisir un indicateur robuste pour décrire le temps d'attente lorsque quelques retards sont très élevés.",
            "Situation d'application contextualisée qui demande de justifier un choix.",
            None,
        ),
        (
            DigestItemKind::KeyCommand,
            "nemo digest run --session analyse-01 --profile complete",
            "Exemple de commande à présenter comme code, sans interprétation typographique.",
            None,
        ),
        (
            DigestItemKind::Comparison,
            "Moyenne : sensible aux valeurs extrêmes. Médiane : robuste aux observations éloignées.",
            "Comparaison de deux notions, avec des formulations parallèles et leurs différences.",
            None,
        ),
        (
            DigestItemKind::ExamGuidance,
            "Pour une question de calcul, présenter la formule, les valeurs substituées, le résultat et l'unité.",
            "Conseil de méthode pour structurer une réponse à une évaluation.",
            None,
        ),
        (
            DigestItemKind::RevisionChecklist,
            "Savoir définir la population, l'échantillon, la moyenne, la médiane et l'écart-type.",
            "Élément de checklist destiné à être coché pendant une séance de révision.",
            None,
        ),
    ];

    let items = samples
        .into_iter()
        .enumerate()
        .map(|(index, (kind, content, explanation, latex))| {
            let (resource_id, page_number, start_ms, end_ms) = if index == 18 {
                ("demo-unresolved-source", None, None, None)
            } else if index % 2 == 0 {
                ("demo-course-handout", Some(u32::try_from(index + 1).unwrap_or(1)), None, None)
            } else {
                let start = u64::try_from(index).unwrap_or(0) * 12_000;
                ("demo-lecture-recording", None, Some(start), Some(start + 8_500))
            };
            let importance = match index % 3 {
                0 => DigestImportance::Essential,
                1 => DigestImportance::Important,
                _ => DigestImportance::Supplementary,
            };
            let purpose = match index % 5 {
                0 => DigestPurpose::Memorize,
                1 => DigestPurpose::Understand,
                2 => DigestPurpose::Apply,
                3 => DigestPurpose::Revise,
                _ => DigestPurpose::PrepareExam,
            };
            let id = format!("typst-demo-{:02}", index + 1);
            let mut evidence = vec![DigestEvidence {
                resource_id: resource_id.to_owned(),
                session_id: (index != 18).then(|| "demo-session-01".to_owned()),
                page_number,
                start_ms,
                end_ms,
                quote_or_excerpt: (index != 18)
                    .then(|| format!("Extrait de démonstration pour l'élément {}.", index + 1)),
            }];
            if index == 4 {
                evidence.push(DigestEvidence {
                    resource_id: "demo-lecture-recording".to_owned(),
                    session_id: Some("demo-session-01".to_owned()),
                    page_number: None,
                    start_ms: Some(92_000),
                    end_ms: Some(108_000),
                    quote_or_excerpt: Some(
                        "Deuxième preuve pour illustrer plusieurs sources.".to_owned(),
                    ),
                });
            }
            let item = DigestItem {
                id,
                kind,
                subtype: None,
                content: content.to_owned(),
                review_state: DigestReviewState::NeedsReview,
                topic_ids: if index == 18 {
                    Vec::new()
                } else {
                    vec![
                        "typst-demo-statistics".to_owned(),
                        format!("typst-demo-topic-{:02}", index + 1),
                    ]
                },
                evidence,
                latex: latex.map(str::to_owned),
                explanation: (index != 18).then(|| explanation.to_owned()),
                purposes: if index == 18 {
                    Vec::new()
                } else if index == 4 {
                    vec![purpose, DigestPurpose::Apply]
                } else {
                    vec![purpose]
                },
                importance: (index != 18).then_some(importance),
                presentation: (index != 18).then(|| DigestItemPresentation {
                    compact: Some(format!("Version courte : {}", content)),
                    detailed: Some(content.to_owned()),
                }),
                origin: None,
            };
            ReviewedDigestItem { item, review_state: ReviewState::Approved }
        })
        .collect::<Vec<_>>();

    let mut document = ApprovedDigestDocument::build(
        DocumentMetadata {
            title: "Démonstration complète des templates Typst Nemo".to_owned(),
            course_title: Some("Méthodes quantitatives — dataset de démonstration".to_owned()),
            session_title: Some("Séance fictive — toutes les catégories".to_owned()),
            session_date: Some("2026-11-28".to_owned()),
            digest_run_ref: "typst-demo-full-dataset".to_owned(),
            digest_schema_version: 2,
            review_revision: 42,
        },
        &items,
        &SelectionOptions {
            profile: PdfProfile::Complete,
            include: None,
            exclude: None,
            detail_level: DetailLevel::Detailed,
        },
    )?;

    for section in &mut document.sections {
        for item in &mut section.items {
            for evidence in &mut item.evidence {
                evidence.resource_title = match evidence.resource_id.as_str() {
                    "demo-course-handout" => {
                        Some("Support de cours — démonstration.pdf".to_owned())
                    }
                    "demo-lecture-recording" => {
                        Some("Enregistrement du cours — démonstration.wav".to_owned())
                    }
                    _ => None,
                };
            }
        }
    }
    Ok(document)
}

#[cfg(all(test, unix))]
pub(super) fn validation_fixture() -> Result<ApprovedDigestDocument> {
    use anyhow::Context;
    use nemo_export::ElementCategory;

    let item = DigestItem {
        id: "theme-validation".to_owned(),
        kind: DigestItemKind::Definition,
        subtype: None,
        content: "Contenu de validation du thème.".to_owned(),
        review_state: DigestReviewState::NeedsReview,
        topic_ids: Vec::new(),
        evidence: vec![DigestEvidence {
            resource_id: "fixture".to_owned(),
            session_id: None,
            page_number: Some(1),
            start_ms: None,
            end_ms: None,
            quote_or_excerpt: None,
        }],
        latex: None,
        explanation: Some("Vérification du contrat de rendu.".to_owned()),
        purposes: vec![DigestPurpose::Understand],
        importance: Some(DigestImportance::Essential),
        presentation: None,
        origin: None,
    };
    ApprovedDigestDocument::build(
        DocumentMetadata {
            title: "Validation du thème".to_owned(),
            course_title: Some("Cours de démonstration".to_owned()),
            session_title: Some("Séance de test".to_owned()),
            session_date: Some("2026-01-01".to_owned()),
            digest_run_ref: "fixture".to_owned(),
            digest_schema_version: 2,
            review_revision: 1,
        },
        &[ReviewedDigestItem { item, review_state: ReviewState::Approved }],
        &SelectionOptions {
            profile: PdfProfile::Understanding,
            include: Some(vec![ElementCategory::Definition]),
            exclude: None,
            detail_level: DetailLevel::Standard,
        },
    )
    .context("construction du document de validation")
}

#[cfg(test)]
mod demo_tests {
    #![allow(clippy::expect_used)]

    use super::*;

    #[test]
    fn typst_demo_dataset_covers_every_category_and_optional_data_field() {
        let document = demo_document().expect("dataset de démonstration complet");
        let items = document.sections.iter().flat_map(|section| &section.items).collect::<Vec<_>>();
        assert_eq!(document.selected_categories.len(), 19);
        assert_eq!(document.sections.len(), 19);
        assert_eq!(items.len(), 19);
        assert!(items.iter().all(|item| !item.id.is_empty()));
        assert!(items.iter().all(|item| !item.content.is_empty()));
        assert!(items.iter().all(|item| !item.canonical_content.is_empty()));
        assert!(items.iter().any(|item| item.explanation.is_some()));
        assert!(items.iter().any(|item| item.explanation.is_none()));
        assert!(items.iter().any(|item| !item.purposes.is_empty()));
        assert!(items.iter().any(|item| item.purposes.is_empty()));
        assert!(items.iter().any(|item| item.purposes.len() > 1));
        assert!(items.iter().any(|item| item.importance == Some(DigestImportance::Essential)));
        assert!(items.iter().any(|item| item.importance == Some(DigestImportance::Important)));
        assert!(items.iter().any(|item| item.importance == Some(DigestImportance::Supplementary)));
        assert!(items.iter().any(|item| item.importance.is_none()));
        for purpose in [
            DigestPurpose::Memorize,
            DigestPurpose::Understand,
            DigestPurpose::Apply,
            DigestPurpose::Revise,
            DigestPurpose::PrepareExam,
        ] {
            assert!(items.iter().any(|item| item.purposes.contains(&purpose)));
        }
        assert!(items.iter().any(|item| !item.topic_ids.is_empty()));
        assert!(items.iter().any(|item| item.topic_ids.is_empty()));
        assert!(items.iter().all(|item| !item.evidence.is_empty()));
        assert!(items.iter().any(|item| item.evidence.iter().any(|evidence| {
            evidence.resource_title.is_some()
                && evidence.session_id.is_some()
                && evidence.quote_or_excerpt.is_some()
        })));
        assert!(items.iter().any(|item| item.evidence.iter().any(|evidence| {
            evidence.resource_title.is_none()
                && evidence.session_id.is_none()
                && evidence.quote_or_excerpt.is_none()
        })));
        assert!(items.iter().any(|item| item.latex.is_some()));
        assert!(
            items
                .iter()
                .any(|item| item.evidence.iter().any(|evidence| evidence.page_number.is_some()))
        );
        assert!(items.iter().any(|item| {
            item.evidence
                .iter()
                .any(|evidence| evidence.start_ms.is_some() && evidence.end_ms.is_some())
        }));
        assert!(items.iter().any(|item| item.evidence.len() > 1));
        assert!(items.iter().any(|item| item.explanation.is_some()));
        assert!(items.iter().all(|item| !item.content.contains("Détail complémentaire")));
        assert!(items.iter().any(|item| item.content == item.canonical_content));
        assert!(items.iter().any(|item| item.evidence.iter().any(|evidence| {
            evidence.page_number.is_none()
                && evidence.start_ms.is_none()
                && evidence.end_ms.is_none()
                && evidence.session_id.is_none()
                && evidence.resource_title.is_none()
                && evidence.quote_or_excerpt.is_none()
        })));
        assert_eq!(document.profile, PdfProfile::Complete);
        assert_eq!(document.detail_level, DetailLevel::Detailed);
    }
}
