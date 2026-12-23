#![allow(clippy::expect_used)]

use crate::*;
use crate::{MAX_DOCUMENT_ITEMS, MAX_FILTER_CATEGORIES};
use nemo_domain::digest::{
    DigestEvidence, DigestImportance, DigestItem, DigestItemKind, DigestItemOrigin,
    DigestOriginType, DigestPurpose,
};

fn item(id: &str, kind: DigestItemKind, content: &str) -> DigestItem {
    DigestItem {
        id: id.to_owned(),
        kind,
        subtype: None,
        content: content.to_owned(),
        review_state: nemo_domain::digest::DigestReviewState::NeedsReview,
        topic_ids: vec!["topic-1".to_owned()],
        evidence: vec![DigestEvidence {
            resource_id: "resource-1".to_owned(),
            session_id: Some("session-1".to_owned()),
            page_number: Some(3),
            start_ms: None,
            end_ms: None,
            quote_or_excerpt: Some("extrait source".to_owned()),
        }],
        latex: None,
        explanation: None,
        purposes: vec![DigestPurpose::Understand],
        importance: Some(DigestImportance::Important),
        presentation: None,
        origin: Some(DigestItemOrigin {
            origin_type: DigestOriginType::SourceExtracted,
            derived_from_item_ids: Vec::new(),
            instruction_ref: None,
        }),
    }
}

fn reviewed(id: &str, kind: DigestItemKind, state: ReviewState) -> ReviewedDigestItem {
    ReviewedDigestItem { item: item(id, kind, &format!("contenu {id}")), review_state: state }
}

fn metadata() -> DocumentMetadata {
    DocumentMetadata {
        title: "Support de cours".to_owned(),
        course_title: Some("Mathématiques".to_owned()),
        session_title: Some("Séance 1".to_owned()),
        session_date: Some("2026-11-17".to_owned()),
        digest_run_ref: "run-123".to_owned(),
        digest_schema_version: 2,
        review_revision: 4,
        digest_created_at: None,
    }
}

#[test]
fn catalogue_is_dynamic_and_counts_only_approved_items() {
    let items = vec![
        reviewed("a", DigestItemKind::Definition, ReviewState::Approved),
        reviewed("b", DigestItemKind::Definition, ReviewState::Approved),
        reviewed("c", DigestItemKind::Formula, ReviewState::Pending),
        reviewed("d", DigestItemKind::Example, ReviewState::Rejected),
        reviewed("e", DigestItemKind::Application, ReviewState::Unsupported),
    ];
    let catalog = ElementCatalog::from_reviewed_items(&items);
    assert_eq!(catalog.approved_item_count, 2);
    assert_eq!(catalog.pending_item_count, 1);
    assert_eq!(catalog.rejected_item_count, 1);
    assert_eq!(catalog.unsupported_item_count, 1);
    assert_eq!(catalog.entries.len(), 1);
    assert_eq!(catalog.count(ElementCategory::Definition), 2);
    assert_eq!(catalog.count(ElementCategory::Formula), 0);
}

#[test]
fn all_five_profiles_are_named_and_default_is_understanding() {
    assert_eq!(PdfProfile::Essential.as_str(), "essential");
    assert_eq!(PdfProfile::Understanding.as_str(), "understanding");
    assert_eq!(PdfProfile::Practice.as_str(), "practice");
    assert_eq!(PdfProfile::Exam.as_str(), "exam");
    assert_eq!(PdfProfile::Complete.as_str(), "complete");
    assert_eq!(PdfProfile::default_profile(), PdfProfile::Understanding);
}

#[test]
fn every_digest_kind_has_a_stable_public_category_identifier() {
    let cases = [
        (DigestItemKind::CourseOutline, "course_outline"),
        (DigestItemKind::Section, "section"),
        (DigestItemKind::Summary, "summary"),
        (DigestItemKind::Definition, "definition"),
        (DigestItemKind::Formula, "formula"),
        (DigestItemKind::Example, "example"),
        (DigestItemKind::Exercise, "exercise"),
        (DigestItemKind::ProfessorEmphasis, "professor_emphasis"),
        (DigestItemKind::Uncertainty, "uncertainty"),
        (DigestItemKind::GlossaryEntry, "glossary_entry"),
        (DigestItemKind::FlashcardDraft, "flashcard_draft"),
        (DigestItemKind::QuestionDraft, "question_draft"),
        (DigestItemKind::EssentialPoint, "essential_point"),
        (DigestItemKind::ComprehensionQuestion, "comprehension_question"),
        (DigestItemKind::Application, "application"),
        (DigestItemKind::KeyCommand, "key_command"),
        (DigestItemKind::Comparison, "comparison"),
        (DigestItemKind::ExamGuidance, "exam_guidance"),
        (DigestItemKind::RevisionChecklist, "revision_checklist"),
        (DigestItemKind::Principle, "principle"),
        (DigestItemKind::Prerequisite, "prerequisite"),
        (DigestItemKind::TheoremOrLaw, "theorem_or_law"),
        (DigestItemKind::Assumption, "assumption"),
        (DigestItemKind::ProofOutline, "proof_outline"),
        (DigestItemKind::Algorithm, "algorithm"),
        (DigestItemKind::Procedure, "procedure"),
        (DigestItemKind::WorkflowStep, "workflow_step"),
        (DigestItemKind::CaseStudy, "case_study"),
        (DigestItemKind::Counterexample, "counterexample"),
        (DigestItemKind::Analogy, "analogy"),
        (DigestItemKind::Limitation, "limitation"),
        (DigestItemKind::TradeOff, "trade_off"),
        (DigestItemKind::CommonPitfall, "common_pitfall"),
    ];
    for (kind, expected) in cases {
        assert_eq!(ElementCategory::from_kind(kind).as_str(), expected);
        assert_eq!(ElementCategory::parse(expected), Some(ElementCategory::from_kind(kind)));
    }
}

#[test]
fn profiles_intersect_the_dynamic_catalogue_without_requiring_missing_types() {
    let items = vec![
        reviewed("a", DigestItemKind::Definition, ReviewState::Approved),
        reviewed("b", DigestItemKind::Application, ReviewState::Approved),
        reviewed("c", DigestItemKind::QuestionDraft, ReviewState::Approved),
    ];
    let catalog = ElementCatalog::from_reviewed_items(&items);
    let essential = SelectionOptions {
        profile: PdfProfile::Essential,
        include: None,
        exclude: None,
        detail_level: DetailLevel::Standard,
    };
    assert_eq!(essential.resolve(&catalog).expect("resolved"), vec![ElementCategory::Definition]);
    let complete = SelectionOptions {
        profile: PdfProfile::Complete,
        include: None,
        exclude: None,
        detail_level: DetailLevel::Standard,
    };
    assert_eq!(
        complete.resolve(&catalog).expect("resolved"),
        vec![
            ElementCategory::Definition,
            ElementCategory::QuestionDraft,
            ElementCategory::Application
        ]
    );
}

#[test]
fn resolve_revalidates_publicly_constructed_options() {
    let catalog = ElementCatalog::from_reviewed_items(&[reviewed(
        "a",
        DigestItemKind::Definition,
        ReviewState::Approved,
    )]);
    let both = SelectionOptions {
        profile: PdfProfile::Complete,
        include: Some(vec![ElementCategory::Definition]),
        exclude: Some(vec![ElementCategory::Formula]),
        detail_level: DetailLevel::Standard,
    };
    assert_eq!(both.resolve(&catalog), Err(ExportError::MutuallyExclusiveFilters));
    let empty = SelectionOptions {
        profile: PdfProfile::Complete,
        include: Some(Vec::new()),
        exclude: None,
        detail_level: DetailLevel::Standard,
    };
    assert_eq!(empty.resolve(&catalog), Err(ExportError::EmptyCategoryList));
}

#[test]
fn include_replaces_profile_and_is_resolved_in_stable_order() {
    let items = vec![
        reviewed("a", DigestItemKind::Formula, ReviewState::Approved),
        reviewed("b", DigestItemKind::Definition, ReviewState::Approved),
    ];
    let catalog = ElementCatalog::from_reviewed_items(&items);
    let options = SelectionOptions::parse(
        PdfProfile::Exam,
        Some("formula,definition"),
        None,
        DetailLevel::Standard,
    )
    .expect("valid selection");
    assert_eq!(
        options.resolve(&catalog).expect("resolved"),
        vec![ElementCategory::Definition, ElementCategory::Formula]
    );
}

#[test]
fn exclude_removes_categories_from_profile() {
    let items = vec![
        reviewed("a", DigestItemKind::Definition, ReviewState::Approved),
        reviewed("b", DigestItemKind::Formula, ReviewState::Approved),
        reviewed("c", DigestItemKind::Example, ReviewState::Approved),
    ];
    let catalog = ElementCatalog::from_reviewed_items(&items);
    let options = SelectionOptions::parse(
        PdfProfile::Understanding,
        None,
        Some("formula"),
        DetailLevel::Standard,
    )
    .expect("valid selection");
    assert_eq!(
        options.resolve(&catalog).expect("resolved"),
        vec![ElementCategory::Definition, ElementCategory::Example]
    );
}

#[test]
fn excluding_a_category_absent_from_the_catalog_is_not_an_error() {
    let items = vec![
        reviewed("a", DigestItemKind::Definition, ReviewState::Approved),
        reviewed("b", DigestItemKind::Formula, ReviewState::Approved),
    ];
    let catalog = ElementCatalog::from_reviewed_items(&items);
    let options = SelectionOptions::parse(
        PdfProfile::Complete,
        None,
        Some("exercise"),
        DetailLevel::Standard,
    )
    .expect("valid selection");
    assert_eq!(
        options.resolve(&catalog).expect("resolved"),
        vec![ElementCategory::Definition, ElementCategory::Formula]
    );
}

#[test]
fn include_and_exclude_are_mutually_exclusive() {
    assert_eq!(
        SelectionOptions::parse(
            PdfProfile::Complete,
            Some("definition"),
            Some("formula"),
            DetailLevel::Standard,
        ),
        Err(ExportError::MutuallyExclusiveFilters)
    );
}

#[test]
fn rejects_unknown_duplicate_empty_and_unavailable_categories() {
    assert!(matches!(
        SelectionOptions::parse(
            PdfProfile::Complete,
            Some("not_real"),
            None,
            DetailLevel::Standard
        ),
        Err(ExportError::UnknownCategory(_))
    ));
    assert_eq!(
        SelectionOptions::parse(
            PdfProfile::Complete,
            Some("definition,definition"),
            None,
            DetailLevel::Standard
        ),
        Err(ExportError::DuplicateCategory("definition".to_owned()))
    );
    assert_eq!(
        SelectionOptions::parse(
            PdfProfile::Complete,
            Some("definition,,formula"),
            None,
            DetailLevel::Standard
        ),
        Err(ExportError::MalformedCategoryList)
    );
    let catalog = ElementCatalog::from_reviewed_items(&[reviewed(
        "a",
        DigestItemKind::Definition,
        ReviewState::Approved,
    )]);
    let options =
        SelectionOptions::parse(PdfProfile::Complete, Some("formula"), None, DetailLevel::Standard)
            .expect("syntactically valid");
    assert_eq!(
        options.resolve(&catalog),
        Err(ExportError::CategoryUnavailable("formula".to_owned()))
    );
}

#[test]
fn rejects_filter_lists_over_limit_and_whitespace_only_entries() {
    let too_many =
        std::iter::repeat_n("definition", MAX_FILTER_CATEGORIES + 1).collect::<Vec<_>>().join(",");
    assert_eq!(
        SelectionOptions::parse(PdfProfile::Complete, Some(&too_many), None, DetailLevel::Standard),
        Err(ExportError::TooManyCategories)
    );
    assert_eq!(
        SelectionOptions::parse(
            PdfProfile::Complete,
            Some("definition,  "),
            None,
            DetailLevel::Standard
        ),
        Err(ExportError::MalformedCategoryList)
    );
}

#[test]
fn refuses_export_when_profile_or_exclusions_leave_no_approved_items() {
    let items = vec![reviewed("a", DigestItemKind::Exercise, ReviewState::Approved)];
    let catalog = ElementCatalog::from_reviewed_items(&items);
    let options = SelectionOptions::default();
    assert_eq!(options.resolve(&catalog), Err(ExportError::EmptySelection));
    let items = vec![reviewed("a", DigestItemKind::Definition, ReviewState::Approved)];
    let catalog = ElementCatalog::from_reviewed_items(&items);
    let options = SelectionOptions::parse(
        PdfProfile::Understanding,
        None,
        Some("definition"),
        DetailLevel::Standard,
    )
    .expect("valid");
    assert_eq!(options.resolve(&catalog), Err(ExportError::EmptySelection));
}

#[test]
fn compact_and_detailed_variants_fall_back_to_canonical_content() {
    let mut digest_item = item("a", DigestItemKind::Definition, "contenu canonique");
    digest_item.presentation = Some(nemo_domain::digest::DigestItemPresentation {
        compact: Some("version courte".to_owned()),
        detailed: Some("version développée".to_owned()),
    });
    let source =
        vec![ReviewedDigestItem { item: digest_item, review_state: ReviewState::Approved }];
    for (level, expected) in [
        (DetailLevel::Compact, "version courte"),
        (DetailLevel::Standard, "contenu canonique"),
        (DetailLevel::Detailed, "version développée"),
    ] {
        let options = SelectionOptions {
            profile: PdfProfile::Understanding,
            include: Some(vec![ElementCategory::Definition]),
            exclude: None,
            detail_level: level,
        };
        let document = ApprovedDigestDocument::build(metadata(), &source, &options)
            .expect("document construit");
        let rendered_item = &document.sections[0].items[0];
        assert_eq!(rendered_item.content, expected);
        assert_eq!(rendered_item.canonical_content, "contenu canonique");
    }
}

#[test]
fn detail_variants_never_rewrite_key_commands() {
    let mut command = item("a", DigestItemKind::KeyCommand, "nemo digest run");
    command.presentation = Some(nemo_domain::digest::DigestItemPresentation {
        compact: Some("digest run".to_owned()),
        detailed: Some("lance la génération du digest".to_owned()),
    });
    let source = vec![ReviewedDigestItem { item: command, review_state: ReviewState::Approved }];
    let options = SelectionOptions {
        profile: PdfProfile::Practice,
        include: Some(vec![ElementCategory::KeyCommand]),
        exclude: None,
        detail_level: DetailLevel::Compact,
    };
    let document =
        ApprovedDigestDocument::build(metadata(), &source, &options).expect("document construit");
    assert_eq!(document.sections[0].items[0].content, "nemo digest run");
    assert_eq!(document.sections[0].items[0].canonical_content, "nemo digest run");
}

#[test]
fn absent_variant_falls_back_to_canonical_content() {
    let source = vec![reviewed("a", DigestItemKind::Definition, ReviewState::Approved)];
    let options = SelectionOptions {
        profile: PdfProfile::Understanding,
        include: Some(vec![ElementCategory::Definition]),
        exclude: None,
        detail_level: DetailLevel::Detailed,
    };
    let document =
        ApprovedDigestDocument::build(metadata(), &source, &options).expect("document construit");
    assert_eq!(document.sections[0].items[0].content, "contenu a");
}

#[test]
fn normalized_document_contains_only_approved_selected_items_and_keeps_evidence() {
    let source = vec![
        reviewed("approved", DigestItemKind::Definition, ReviewState::Approved),
        reviewed("pending", DigestItemKind::Definition, ReviewState::Pending),
        reviewed("rejected", DigestItemKind::Definition, ReviewState::Rejected),
        reviewed("formula", DigestItemKind::Formula, ReviewState::Approved),
    ];
    let options = SelectionOptions {
        profile: PdfProfile::Complete,
        include: Some(vec![ElementCategory::Definition]),
        exclude: None,
        detail_level: DetailLevel::Standard,
    };
    let document =
        ApprovedDigestDocument::build(metadata(), &source, &options).expect("document construit");
    assert_eq!(document.sections.len(), 1);
    assert_eq!(document.sections[0].items.len(), 1);
    let output = &document.sections[0].items[0];
    assert_eq!(output.id, "approved");
    assert_eq!(output.evidence[0].resource_id, "resource-1");
    assert_eq!(output.evidence[0].page_number, Some(3));
    assert_eq!(output.topic_ids, vec!["topic-1"]);
}

#[test]
fn document_model_round_trips_as_json() {
    let source = vec![reviewed("a", DigestItemKind::Definition, ReviewState::Approved)];
    let options = SelectionOptions {
        profile: PdfProfile::Understanding,
        include: Some(vec![ElementCategory::Definition]),
        exclude: None,
        detail_level: DetailLevel::Standard,
    };
    let document =
        ApprovedDigestDocument::build(metadata(), &source, &options).expect("document construit");
    let serialized = serde_json::to_vec(&document).expect("serialization");
    let decoded: ApprovedDigestDocument =
        serde_json::from_slice(&serialized).expect("désérialisation");
    assert_eq!(decoded, document);
}

#[test]
fn invalid_metadata_and_duplicate_item_ids_are_rejected() {
    let source = vec![
        reviewed("duplicate", DigestItemKind::Definition, ReviewState::Approved),
        reviewed("duplicate", DigestItemKind::Formula, ReviewState::Approved),
    ];
    let options = SelectionOptions {
        profile: PdfProfile::Complete,
        include: Some(vec![ElementCategory::Definition]),
        exclude: None,
        detail_level: DetailLevel::Standard,
    };
    assert_eq!(
        ApprovedDigestDocument::build(metadata(), &source, &options),
        Err(ExportError::DuplicateItemId("duplicate".to_owned()))
    );
    let mut invalid = metadata();
    invalid.digest_schema_version = 99;
    let source = vec![reviewed("a", DigestItemKind::Definition, ReviewState::Approved)];
    assert_eq!(
        ApprovedDigestDocument::build(invalid, &source, &options),
        Err(ExportError::InvalidMetadata(
            "la version du schéma du digest n'est pas prise en charge par cette version de Nemo"
        ))
    );
}

#[test]
fn document_item_limit_is_enforced() {
    let items = (0..=MAX_DOCUMENT_ITEMS)
        .map(|index| {
            reviewed(&index.to_string(), DigestItemKind::Definition, ReviewState::Approved)
        })
        .collect::<Vec<_>>();
    let options = SelectionOptions {
        profile: PdfProfile::Complete,
        include: Some(vec![ElementCategory::Definition]),
        exclude: None,
        detail_level: DetailLevel::Standard,
    };
    assert_eq!(
        ApprovedDigestDocument::build(metadata(), &items, &options),
        Err(ExportError::TooManyItems)
    );
}

#[test]
fn bundled_coverage_knows_latin_math_and_rejects_cjk_devanagari_and_emoji_people() {
    let coverage = FontCoverage::bundled();
    for character in ['é', 'É', 'œ', '∈', '∀', 'ℝ', 'ж', 'ا', '😀'] {
        assert!(coverage.contains(character), "{character} devrait être couvert");
    }
    for character in ['中', '한', 'ह', '👨', '🏽'] {
        assert!(!coverage.contains(character), "{character} ne devrait pas être couvert");
    }
}

#[test]
fn font_coverage_rejects_files_that_are_not_fonts() {
    assert!(FontCoverage::from_font_bytes(b"pas une police").is_none());
    assert!(FontCoverage::from_font_bytes(&[]).is_none());
    assert!(FontCoverage::from_font_bytes(&[0, 1, 0, 0, 0, 200, 0, 0, 0, 0, 0, 0]).is_none());
}

fn document_with(title: &str, content: &str) -> ApprovedDigestDocument {
    let mut meta = metadata();
    meta.session_title = Some(title.to_owned());
    let mut reviewed_item = reviewed("a", DigestItemKind::Definition, ReviewState::Approved);
    reviewed_item.item.content = content.to_owned();
    let options = SelectionOptions {
        profile: PdfProfile::Complete,
        include: Some(vec![ElementCategory::Definition]),
        exclude: None,
        detail_level: DetailLevel::Standard,
    };
    ApprovedDigestDocument::build(meta, &[reviewed_item], &options).expect("document construit")
}

#[test]
fn uncovered_text_names_the_element_and_the_characters() {
    let coverage = FontCoverage::bundled();
    let covered = document_with("Séance ∀ε", "Un ensemble ℝ, 😀 et ❤\u{fe0f}.");
    assert_eq!(uncovered_text(&covered, coverage), Vec::new());

    let document = document_with("Séance 中文", "Famille 👨\u{200d}👩\u{200d}👧 et हिन्दी 中");
    let found = uncovered_text(&document, coverage);
    assert_eq!(
        found[0],
        UncoveredText {
            location: TextLocation::Document("titre de la séance"),
            characters: vec!['中', '文'],
        }
    );
    let item = found
        .iter()
        .find(|text| text.location == TextLocation::Item { id: "a".to_owned(), field: "contenu" });
    let item = item.expect("le contenu de l'élément est signalé");
    // Les liaisons ZWJ ne demandent aucun glyphe ; chaque caractère n'est cité qu'une fois.
    assert_eq!(item.characters, vec!['👨', '👩', '👧', 'ह', 'ि', 'न', '्', 'द', 'ी', '中']);
}

/// Enveloppe une police TrueType dans une collection `ttcf` d'une seule police : les
/// décalages des tables sont comptés depuis le début du fichier, ils sont donc décalés.
fn single_font_collection(font: &[u8]) -> Vec<u8> {
    const HEADER: usize = 16;
    let mut collection = Vec::with_capacity(HEADER + font.len());
    collection.extend_from_slice(b"ttcf");
    collection.extend_from_slice(&0x0001_0000_u32.to_be_bytes());
    collection.extend_from_slice(&1_u32.to_be_bytes());
    collection.extend_from_slice(&u32::try_from(HEADER).expect("en-tête").to_be_bytes());
    collection.extend_from_slice(font);
    let tables = usize::from(u16::from_be_bytes([font[4], font[5]]));
    for index in 0..tables {
        let at = HEADER + 12 + index * 16 + 8;
        let offset = u32::from_be_bytes(collection[at..at + 4].try_into().expect("décalage"));
        let shifted = offset + u32::try_from(HEADER).expect("en-tête");
        collection[at..at + 4].copy_from_slice(&shifted.to_be_bytes());
    }
    collection
}

#[test]
fn a_font_collection_is_read_like_the_fonts_it_holds() {
    let font = crate::BUNDLED_FONTS
        .iter()
        .find(|font| font.path.ends_with(".ttf"))
        .expect("police fournie")
        .bytes;
    let single = FontCoverage::from_font_bytes(font).expect("police lisible");
    let collection =
        FontCoverage::from_font_bytes(&single_font_collection(font)).expect("collection lisible");
    assert_eq!(collection, single);
    // Une collection tronquée ou dont aucune police n'est lisible reste refusée.
    assert!(FontCoverage::from_font_bytes(&single_font_collection(font)[..40]).is_none());
    assert!(FontCoverage::from_font_bytes(b"ttcf\0\x01\0\0\0\0\0\x01\0\0\0\x10xxxx").is_none());
}

#[test]
fn the_original_text_shown_by_the_glossary_helper_is_checked_too() {
    let mut document = document_with("Séance", "Définition courte");
    document.sections[0].items[0].canonical_content = "Définition 中 d'origine".to_owned();
    let found = uncovered_text(&document, FontCoverage::bundled());
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        found[0].location,
        TextLocation::Item { id: "a".to_owned(), field: "contenu canonique" }
    );
    assert_eq!(found[0].characters, vec!['中']);
}
