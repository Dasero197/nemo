use super::*;

fn candidate(
    name: &str,
    fields: Vec<Field>,
    proximity: Proximity,
    recency: i64,
) -> Candidate<String> {
    Candidate { payload: name.to_owned(), fields, proximity, recency }
}

fn names(ranked: &[Ranked<String>]) -> Vec<&str> {
    ranked.iter().map(|item| item.payload.as_str()).collect()
}

#[test]
fn normalization_ignores_case_accents_and_ligatures() {
    assert_eq!(normalize("Séance d'ŒUVRE à Noël"), "seance d'oeuvre a noel");
    assert_eq!(tokens("Audit — 2026-2027.pdf"), vec!["audit", "2026", "2027", "pdf"]);
}

#[test]
fn normalization_handles_decomposed_accents_and_names() {
    let decomposed = "e\u{301}le\u{301}phant.txt";
    assert_eq!(normalize(decomposed), "elephant.txt");
    assert_eq!(tokens(decomposed), vec!["elephant", "txt"]);
    assert_eq!(normalize("éléphant.txt"), normalize(decomposed));
    assert!(same_term("Économie", "économie"));
    assert!(same_term("ALGÈBRE", "algebre"));
    assert!(same_term(" Équation ", "e\u{301}quation"));
    assert!(!same_term("Algèbre", "Analyse"));
    // Les kana avec voisement restent des lettres entières.
    assert_eq!(tokens("が"), vec!["が"]);
}

#[test]
fn fold_supplement_lists_only_words_a_plain_accent_fold_misses() {
    assert_eq!(
        fold_supplement("Le cœur de l'œuvre, naïve façade. Straße København Łódź"),
        "coeur l'oeuvre, strasse kobenhavn lodz"
    );
    assert_eq!(fold_supplement("simple texte éléphant"), "");
}

#[test]
fn query_drops_stopwords_unless_nothing_else_remains() -> Result<(), SearchError> {
    assert_eq!(SearchQuery::parse("cours de la Finance")?.terms(), ["cours", "finance"]);
    assert_eq!(SearchQuery::parse("de la")?.terms(), ["de", "la"]);
    assert_eq!(SearchQuery::parse("  -- "), Err(SearchError::EmptyQuery));
    let long = (0..20).map(|index| format!("mot{index}")).collect::<Vec<_>>().join(" ");
    assert_eq!(SearchQuery::parse(&long), Err(SearchError::TooManyTerms { max: 16 }));
    Ok(())
}

#[test]
fn repeated_terms_count_once_and_long_terms_are_refused() -> Result<(), SearchError> {
    let repeated = "ab cd ".repeat(18);
    assert_eq!(SearchQuery::parse(&repeated)?.terms(), ["ab", "cd"]);
    let long = "a".repeat(65);
    assert_eq!(SearchQuery::parse(&long), Err(SearchError::TermTooLong { max: 64 }));
    assert!(SearchQuery::parse(&"a".repeat(64)).is_ok());
    Ok(())
}

#[test]
fn every_term_must_match_but_terms_may_use_different_fields() -> Result<(), SearchError> {
    let query = SearchQuery::parse("audit 2026")?;
    let ranked = rank(
        &query,
        vec![
            candidate(
                "séance audit 2026",
                vec![
                    Field::primary("Introduction"),
                    Field::context("Audit"),
                    Field::context("2026-2027"),
                ],
                Proximity::Other,
                0,
            ),
            candidate(
                "audit 2025",
                vec![Field::primary("Audit"), Field::context("2025-2026")],
                Proximity::Other,
                0,
            ),
            candidate(
                "finance 2026",
                vec![Field::primary("Finance"), Field::context("2026-2027")],
                Proximity::Other,
                0,
            ),
        ],
    );
    // « 2025-2026 » contient aussi 2026 ; le nom exact du cours pèse plus qu'un parent.
    assert_eq!(names(&ranked), ["audit 2025", "séance audit 2026"]);
    Ok(())
}

#[test]
fn prefix_typo_and_short_year_terms_match() -> Result<(), SearchError> {
    let fields = || vec![Field::primary("Audit financier"), Field::context("2026-2027")];
    for raw in ["aud", "audti", "AUDIT", "financeir", "27", "fin 26"] {
        let ranked =
            rank(&SearchQuery::parse(raw)?, vec![candidate(raw, fields(), Proximity::Other, 0)]);
        assert_eq!(ranked.len(), 1, "« {raw} » devrait correspondre");
    }
    for raw in ["x", "comptabilite", "28", "auditx2"] {
        let ranked =
            rank(&SearchQuery::parse(raw)?, vec![candidate(raw, fields(), Proximity::Other, 0)]);
        assert!(ranked.is_empty(), "« {raw} » ne devrait pas correspondre");
    }
    Ok(())
}

#[test]
fn ranking_orders_by_proximity_then_score_then_recency() -> Result<(), SearchError> {
    let query = SearchQuery::parse("audit")?;
    let ranked = rank(
        &query,
        vec![
            candidate("autre exact", vec![Field::primary("Audit")], Proximity::Other, 9),
            candidate("récent parent", vec![Field::context("Audit")], Proximity::Recent, 1),
            candidate(
                "contexte parent ancien",
                vec![Field::context("Audit")],
                Proximity::Context,
                1,
            ),
            candidate(
                "contexte parent récent",
                vec![Field::context("Audit")],
                Proximity::Context,
                5,
            ),
            candidate("contexte exact", vec![Field::primary("Audit")], Proximity::Context, 0),
        ],
    );
    assert_eq!(
        names(&ranked),
        [
            "contexte exact",
            "contexte parent récent",
            "contexte parent ancien",
            "récent parent",
            "autre exact"
        ]
    );
    Ok(())
}

#[test]
fn typo_distance_counts_transpositions_once() {
    assert_eq!(matching::distance_for_tests("audti", "audit", 2), 1);
    assert_eq!(matching::distance_for_tests("audit", "audit", 2), 0);
    assert!(matching::distance_for_tests("audit", "finance", 2) > 2);
}

#[test]
fn interleave_takes_one_item_from_each_group_in_turn() {
    let merged = interleave(vec![vec!["c1", "c2", "c3"], vec![], vec!["s1"], vec!["d1", "d2"]]);
    assert_eq!(merged, ["c1", "s1", "d1", "c2", "d2", "c3"]);
}

#[test]
fn pagination_reports_position_and_rejects_pages_out_of_range() -> Result<(), SearchError> {
    let page = paginate((1..=7).collect::<Vec<_>>(), 2, 3)?;
    assert_eq!(page.items, [4, 5, 6]);
    assert_eq!((page.total, page.total_pages, page.first_rank), (7, 3, 4));
    assert_eq!(paginate((1..=7).collect::<Vec<_>>(), 3, 3)?.items, [7]);
    assert!(paginate((1..=7).collect::<Vec<_>>(), 4, 3).is_err());
    assert!(paginate(vec![1], 0, 3).is_err());
    assert!(paginate(vec![1], 1, 0).is_err());
    let empty = paginate(Vec::<u8>::new(), 1, 3)?;
    assert_eq!((empty.total, empty.total_pages), (0, 0));
    Ok(())
}

#[test]
fn combining_marks_of_every_script_stay_inside_their_word() {
    assert_eq!(tokens("हिन्दी भाषा"), ["हिन्दी", "भाषा"]);
    assert_eq!(tokens("ไทย, ภาษาไทย"), ["ไทย", "ภาษาไทย"]);
    assert_eq!(tokens("தமிழ் மொழி"), ["தமிழ்", "மொழி"]);
    assert_eq!(tokens("snake_case, a\u{b7}b"), ["snake", "case", "a", "b"]);
    assert_eq!(tokens("Éléphant"), ["elephant"]);
}
