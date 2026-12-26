use super::{AcademicYear, Course, CourseStatus, JobState, Session};
use crate::DomainError;
use crate::YearId;
use chrono::NaiveDate;

#[test]
fn academic_year_rejects_reversed_dates() {
    let start = NaiveDate::from_ymd_opt(2027, 9, 1);
    let end = NaiveDate::from_ymd_opt(2027, 6, 30);
    assert!(matches!(
        AcademicYear::new("2026-2027", start, end, "Africa/Porto-Novo"),
        Err(crate::DomainError::InvalidDateRange)
    ));
}

#[test]
fn uuidv7_ids_have_stable_short_refs() -> Result<(), Box<dyn std::error::Error>> {
    let id = YearId::new();
    let reference = id.short_ref();
    assert_eq!(reference.len(), 16);
    assert_eq!(id.to_string().parse::<YearId>().ok(), Some(id));
    assert_eq!(id.short_ref(), reference);
    assert_eq!(crate::short_ref_from_str(&id.to_string()), Some(reference));
    assert_eq!(crate::short_ref_from_str("not-a-uuid"), None);
    Ok(())
}

#[test]
fn short_refs_distinguish_ids_with_the_same_timestamp_prefix() {
    let first = YearId::from_uuid(uuid::Uuid::from_u128(0x01a1_b4db_686b_7070_bbb2_b163_fd38_5b85));
    let second =
        YearId::from_uuid(uuid::Uuid::from_u128(0x01a1_b4db_686b_7070_bbb2_b163_fd38_5b86));

    let first_ref = first.short_ref();
    let second_ref = second.short_ref();
    assert_eq!(&first_ref[..4], &second_ref[..4]);
    assert_eq!(first_ref, "01a1b163fd385b85");
    assert_eq!(second_ref, "01a1b163fd385b86");
    assert_ne!(first_ref, second_ref);
}

#[test]
fn session_default_title_is_readable() -> Result<(), crate::DomainError> {
    let date = NaiveDate::from_ymd_opt(2026, 11, 6)
        .ok_or_else(|| crate::DomainError::invalid_field("date", "invalide"))?;
    let course = Course::new(YearId::new(), "IA", "ia")?;
    let session = Session::new(course.id, date, None)?;
    assert_eq!(session.title, "Séance du 2026-11-06");
    Ok(())
}

#[test]
fn terminal_job_states_cannot_be_reopened() {
    assert!(!JobState::Succeeded.can_transition_to(JobState::Running));
    assert!(JobState::Failed.can_transition_to(JobState::Queued));
}

#[test]
fn material_rejects_unsafe_paths_and_non_object_metadata() {
    let course_id = crate::CourseId::new();
    let unsafe_path = super::Material::new(
        course_id,
        super::SourceKind::Other,
        super::MediaKind::Other,
        "file.bin",
        "materials/../outside.bin",
        "a".repeat(64),
        1,
        serde_json::json!({}),
    );
    assert!(unsafe_path.is_err());

    let non_object_metadata = super::Material::new(
        course_id,
        super::SourceKind::Other,
        super::MediaKind::Other,
        "file.bin",
        "materials/file.bin",
        "a".repeat(64),
        1,
        serde_json::json!("not-an-object"),
    );
    assert!(non_object_metadata.is_err());
}

#[test]
fn topic_rename_preserves_previous_name_as_an_alias() -> Result<(), crate::DomainError> {
    let mut topic = super::Topic::new(
        crate::CourseId::new(),
        "Régularisation",
        "regularisation",
        None,
        vec!["pénalisation".to_owned()],
        Some("Contrôle de la complexité du modèle".to_owned()),
    )?;
    topic.rename("Régularisation L2", "regularisation-l2")?;
    assert_eq!(topic.name, "Régularisation L2");
    // Le slug précédent ne diffère du nom précédent que par l'accent : un seul alias.
    assert_eq!(topic.aliases, vec!["pénalisation", "Régularisation"]);
    Ok(())
}

#[test]
fn topic_aliases_are_bounded_and_case_insensitively_unique() -> Result<(), crate::DomainError> {
    let topic = super::Topic::new(
        crate::CourseId::new(),
        "Validation croisée",
        "validation-croisee",
        None,
        vec!["CV".to_owned(), "cv".to_owned(), "Validation croisée".to_owned()],
        None,
    )?;
    assert_eq!(topic.aliases, vec!["CV"]);
    let too_many = (0..33).map(|index| format!("alias-{index}")).collect();
    assert!(
        super::Topic::new(topic.course_id, "Autre notion", "autre-notion", None, too_many, None,)
            .is_err()
    );
    Ok(())
}

#[test]
fn renaming_past_the_alias_cap_drops_the_oldest_aliases() -> Result<(), crate::DomainError> {
    let mut topic =
        super::Topic::new(crate::CourseId::new(), "Nom 0", "nom-0", None, Vec::new(), None)?;
    for index in 1..=40 {
        topic.rename(format!("Nom {index}"), format!("nom-{index}"))?;
    }
    assert_eq!(topic.name, "Nom 40");
    assert_eq!(topic.aliases.len(), 32);
    // Le plus récent est gardé, le plus ancien a cédé la place.
    assert!(topic.aliases.iter().any(|alias| alias == "Nom 39"));
    assert!(!topic.aliases.iter().any(|alias| alias == "Nom 0"));
    Ok(())
}

#[test]
fn merging_two_topics_full_of_aliases_keeps_the_source_name_and_stays_bounded()
-> Result<(), crate::DomainError> {
    let course = crate::CourseId::new();
    let many = |prefix: &str| (0..20).map(|index| format!("{prefix}{index}")).collect::<Vec<_>>();
    let mut target = super::Topic::new(course, "Cible", "cible", None, many("t"), None)?;
    let source = super::Topic::new(course, "Source", "source", None, many("s"), None)?;
    target.absorb_aliases_from(&source)?;
    assert_eq!(target.aliases.len(), 32);
    assert!(target.aliases.iter().any(|alias| alias == "Source"));
    assert!(target.aliases.iter().any(|alias| alias == "s19"));
    Ok(())
}

#[test]
fn adding_an_alias_past_the_cap_is_refused_with_the_removal_command()
-> Result<(), Box<dyn std::error::Error>> {
    let aliases = (0..32).map(|index| format!("alias-{index}")).collect();
    let mut topic =
        super::Topic::new(crate::CourseId::new(), "Notion", "notion", None, aliases, None)?;
    let message = topic.add_alias("trente-troisième").err().ok_or("plafond attendu")?.to_string();
    assert!(message.contains("nemo topics alias remove"), "{message}");
    assert!(topic.remove_alias("ALIAS-3"));
    assert!(!topic.remove_alias("alias-3"));
    assert!(topic.add_alias("trente-troisième").is_ok());
    Ok(())
}

#[test]
fn merging_a_topic_whose_stored_terms_hold_invisible_marks_cleans_them()
-> Result<(), crate::DomainError> {
    let course = crate::CourseId::new();
    let mut target = super::Topic::new(course, "Cible", "cible", None, Vec::new(), None)?;
    let mut source = super::Topic::new(course, "Source", "source", None, Vec::new(), None)?;
    // Créée avant le durcissement de la saisie : alias avec marque d'orientation et saut de ligne.
    source.aliases =
        vec!["ri\u{200e}dge".to_owned(), "deux\nlignes".to_owned(), "\u{202e}".to_owned()];
    target.absorb_aliases_from(&source)?;
    assert!(target.aliases.iter().any(|alias| alias == "ridge"), "{:?}", target.aliases);
    assert!(target.aliases.iter().any(|alias| alias == "deux lignes"), "{:?}", target.aliases);
    assert!(target.aliases.iter().all(|alias| !alias.is_empty()));
    Ok(())
}

#[test]
fn topic_names_and_aliases_compare_without_case_or_accents() -> Result<(), crate::DomainError> {
    let course = crate::CourseId::new();
    let mut topic = super::Topic::new(course, "Équation", "equation", None, Vec::new(), None)?;
    // Un renommage qui ne change que la casse ou les accents ne garde pas l'ancien nom.
    topic.rename("équation", "equation")?;
    assert!(topic.aliases.is_empty());
    topic.add_alias("equations")?;
    topic.add_alias("équations")?;
    topic.add_alias("e\u{301}quation")?;
    assert_eq!(topic.aliases, vec!["equations"]);
    let other = super::Topic::new(
        course,
        "Autre",
        "autre",
        None,
        vec!["e\u{301}quations".to_owned()],
        None,
    )?;
    assert!(topic.term_collision(&other).is_some());
    Ok(())
}

#[test]
fn topic_merge_preserves_both_descriptions_and_source_slug() -> Result<(), crate::DomainError> {
    let mut target = super::Topic::new(
        crate::CourseId::new(),
        "Régularisation",
        "regularisation",
        None,
        Vec::new(),
        Some("Description cible".to_owned()),
    )?;
    let source = super::Topic::new(
        target.course_id,
        "Pénalité L2",
        "penalite-l2",
        None,
        vec!["ridge".to_owned()],
        Some("Description source".to_owned()),
    )?;
    target.absorb_aliases_from(&source)?;
    assert_eq!(target.description.as_deref(), Some("Description cible\n\nDescription source"),);
    assert!(target.aliases.iter().any(|alias| alias == "Pénalité L2"));
    assert!(target.aliases.iter().any(|alias| alias == "penalite-l2"));
    assert!(target.aliases.iter().any(|alias| alias == "ridge"));
    Ok(())
}

#[test]
fn topic_relation_rejects_self_links_and_invalid_confidence() {
    let topic = crate::TopicId::new();
    assert!(
        super::TopicRelation::new(
            topic,
            topic,
            super::TopicRelationKind::RelatedTo,
            super::TopicRelationOrigin::Manual,
            None,
        )
        .is_err()
    );
    assert!(
        super::TopicRelation::new(
            topic,
            crate::TopicId::new(),
            super::TopicRelationKind::RelatedTo,
            super::TopicRelationOrigin::Assistant,
            Some(1.1),
        )
        .is_err()
    );
}

#[test]
fn material_rejects_invalid_sha256() {
    let course_id = crate::CourseId::new();
    let result = super::Material::new(
        course_id,
        super::SourceKind::Other,
        super::MediaKind::Other,
        "file.bin",
        "materials/file.bin",
        "not-a-sha256",
        1,
        serde_json::json!({}),
    );
    assert!(result.is_err());
}

#[test]
fn topic_suggestions_require_grounded_evidence_and_one_target() {
    let session = crate::SessionId::new();
    let topic = crate::TopicId::new();
    let proof = super::TopicSuggestionEvidence {
        resource_id: "material-1".to_owned(),
        session_id: Some(session.to_string()),
        page_number: Some(1),
        start_ms: None,
        end_ms: None,
        quote_or_excerpt: Some("régularisation".to_owned()),
    };
    assert!(
        super::TopicSuggestion::new(
            session,
            Some(topic),
            None,
            0.8,
            vec![proof.clone()],
            "notion liée",
            "run-1",
        )
        .is_ok()
    );
    assert!(
        super::TopicSuggestion::new(
            session,
            None,
            Some("Nouveau thème".to_owned()),
            0.8,
            vec![proof.clone()],
            "nouveau thème",
            "run-1",
        )
        .is_ok()
    );
    assert!(
        super::TopicSuggestion::new(
            session,
            Some(topic),
            Some("les deux".to_owned()),
            0.8,
            vec![proof.clone()],
            "invalid",
            "run-1",
        )
        .is_err()
    );
    assert!(
        super::TopicSuggestion::new(
            session,
            None,
            Some("thème".to_owned()),
            1.2,
            vec![proof.clone()],
            "invalid confidence",
            "run-1",
        )
        .is_err()
    );
    let mismatched_session = super::TopicSuggestionEvidence {
        session_id: Some(crate::SessionId::new().to_string()),
        ..proof
    };
    assert!(
        super::TopicSuggestion::new(
            session,
            None,
            Some("preuve hors séance".to_owned()),
            0.8,
            vec![mismatched_session],
            "session incohérente",
            "run-1",
        )
        .is_err()
    );
}

#[test]
fn question_payload_enforces_answer_rules_and_evidence() -> Result<(), crate::DomainError> {
    let material_id = crate::MaterialId::new();
    let evidence = super::QuestionEvidence::new(
        material_id,
        Some(2),
        None,
        None,
        Some("Formule clé".to_owned()),
    )?;
    let valid = super::QuestionPayload::new(
        super::QuestionType::SingleChoice,
        "Quelle règle s'applique ?",
        vec![
            super::QuestionOption::new("a", "Première règle", true)?,
            super::QuestionOption::new("b", "Deuxième règle", false)?,
        ],
        "La première règle est établie dans le support.",
        vec![crate::TopicId::new()],
        vec![evidence.clone()],
    )?;
    assert_eq!(valid.correct_option_ids, vec!["a"]);
    let mut tampered = valid.clone();
    tampered.correct_option_ids.clear();
    assert!(tampered.validate().is_err());
    assert!(
        super::QuestionPayload::new(
            super::QuestionType::SingleChoice,
            "Question invalide",
            vec![
                super::QuestionOption::new("a", "A", true)?,
                super::QuestionOption::new("b", "B", true)?,
            ],
            "Explication",
            vec![crate::TopicId::new()],
            vec![evidence.clone()],
        )
        .is_err()
    );
    assert!(
        super::QuestionPayload::new(
            super::QuestionType::MultiSelect,
            "Question sans bonne réponse",
            vec![
                super::QuestionOption::new("a", "A", false)?,
                super::QuestionOption::new("b", "B", false)?,
            ],
            "Explication",
            vec![crate::TopicId::new()],
            vec![evidence],
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn true_false_question_requires_true_false_keys() -> Result<(), crate::DomainError> {
    let evidence =
        super::QuestionEvidence::new(crate::MaterialId::new(), None, Some(100), Some(250), None)?;
    let payload = super::QuestionPayload::new(
        super::QuestionType::TrueFalse,
        "La propriété est-elle vraie ?",
        vec![
            super::QuestionOption::new("true", "Vrai", true)?,
            super::QuestionOption::new("false", "Faux", false)?,
        ],
        "Le passage confirme la propriété.",
        vec![crate::TopicId::new()],
        vec![evidence.clone()],
    )?;
    assert_eq!(payload.correct_option_ids, vec!["true"]);
    assert!(
        super::QuestionPayload::new(
            super::QuestionType::TrueFalse,
            "Question invalide",
            vec![
                super::QuestionOption::new("yes", "Oui", true)?,
                super::QuestionOption::new("no", "Non", false)?,
            ],
            "Explication",
            vec![crate::TopicId::new()],
            vec![evidence],
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn question_version_state_transitions_are_controlled() -> Result<(), crate::DomainError> {
    let evidence =
        super::QuestionEvidence::new(crate::MaterialId::new(), Some(1), None, None, None)?;
    let payload = super::QuestionPayload::new(
        super::QuestionType::SingleChoice,
        "Question ?",
        vec![
            super::QuestionOption::new("a", "A", true)?,
            super::QuestionOption::new("b", "B", false)?,
        ],
        "Explication.",
        vec![crate::TopicId::new()],
        vec![evidence],
    )?;
    let mut version = super::QuestionVersion::draft(crate::QuestionId::new(), 1, payload)?;
    version.transition_to(super::QuestionVersionState::PendingReview)?;
    version.transition_to(super::QuestionVersionState::Approved)?;
    assert!(version.approved_at.is_some());
    assert!(version.transition_to(super::QuestionVersionState::Draft).is_err());
    Ok(())
}

#[test]
fn course_lifecycle_freezes_sources_when_ended_and_everything_when_archived()
-> Result<(), DomainError> {
    let mut course = Course::new(YearId::new(), "Réseaux", "reseaux")?;
    assert!(course.status.accepts_source_changes() && course.status.accepts_operations());
    assert!(course.reopen().is_err());

    course.end()?;
    assert_eq!(course.status, CourseStatus::Ended);
    assert!(!course.status.accepts_source_changes());
    assert!(course.status.accepts_operations());
    assert!(course.end().is_err());

    course.reopen()?;
    assert_eq!(course.status, CourseStatus::Active);
    course.end()?;
    course.archive()?;
    assert_eq!(course.status, CourseStatus::Archived);
    assert!(!course.status.accepts_source_changes() && !course.status.accepts_operations());
    assert!(course.archive().is_err());
    // L'archivage est réversible, vers « en cours » comme vers « terminé ».
    course.end()?;
    assert_eq!(course.status, CourseStatus::Ended);
    course.archive()?;
    course.reopen()?;
    assert_eq!(course.status, CourseStatus::Active);
    assert_eq!("ended".parse::<CourseStatus>()?, CourseStatus::Ended);
    Ok(())
}

#[test]
fn titles_refuse_control_and_invisible_characters_but_prompts_keep_line_breaks()
-> Result<(), crate::DomainError> {
    let date = NaiveDate::from_ymd_opt(2026, 11, 6)
        .ok_or_else(|| crate::DomainError::invalid_field("date", "invalide"))?;
    let course = Course::new(YearId::new(), "IA", "ia")?;
    for bad in ["a\nb", "a\u{0}b", "a\u{1b}[31mb", "a\u{202e}b", "a\u{200b}b"] {
        assert!(Session::new(course.id, date, Some(bad.to_owned())).is_err(), "{bad:?}");
        assert!(Course::new(YearId::new(), bad, "ia").is_err(), "{bad:?}");
    }
    let mut session = Session::new(course.id, date, Some("Réseaux".to_owned()))?;
    assert!(session.rename("deux\nlignes").is_err());
    assert!(crate::QuestionOption::new("a", "a\u{0}b", true).is_err());
    assert!(crate::QuestionOption::new("a", "a\u{202e}b", true).is_err());
    assert!(crate::QuestionOption::new("a", "a\nb", true).is_ok());
    Ok(())
}

#[test]
fn stored_question_text_with_invisible_marks_stays_readable_but_new_input_is_refused()
-> Result<(), crate::DomainError> {
    let material = crate::MaterialId::new();
    let make = |prompt: &str, option: &str, quote: &str| -> Result<_, crate::DomainError> {
        let mut payload = crate::QuestionPayload::new(
            crate::QuestionType::SingleChoice,
            "Question valide",
            vec![
                crate::QuestionOption::new("a", "Oui", true)?,
                crate::QuestionOption::new("b", "Non", false)?,
            ],
            "Explication",
            vec![crate::TopicId::new()],
            vec![crate::QuestionEvidence::new(material, Some(1), None, None, None)?],
        )?;
        payload.prompt = prompt.to_owned();
        payload.options[0].text = option.to_owned();
        payload.explanation = Some(format!("exp{quote}"));
        payload.evidence[0].quote_or_excerpt = Some(format!("cite{quote}"));
        Ok(payload)
    };
    let stored = make("Énoncé\u{200e}", "Oui\u{0}", "\u{202e}")?;
    assert!(stored.validate().is_ok(), "an old stored question must still load");
    assert!(stored.validate_new().is_err());
    assert!(
        crate::QuestionEvidence::new(material, None, None, None, Some("a\u{0}b".into())).is_err()
    );
    let clean = make("Énoncé", "Oui", "")?;
    assert!(clean.validate_new().is_ok());
    Ok(())
}

#[test]
fn rename_and_merge_report_the_aliases_the_cap_dropped() -> Result<(), crate::DomainError> {
    let course = crate::CourseId::new();
    let aliases = (0..32).map(|index| format!("alias-{index:02}")).collect::<Vec<_>>();
    let mut topic = super::Topic::new(course, "Nom 0", "nom-0", None, aliases, None)?;
    // Le renommage ajoute l'ancien nom et l'ancien slug : deux alias de trop, les plus anciens.
    let dropped = topic.rename("Nom 1", "nom-1")?;
    assert_eq!(dropped, vec!["alias-00".to_owned(), "alias-01".to_owned()]);
    assert_eq!(topic.aliases.len(), 32);
    // Sous le plafond, rien n'est retiré.
    let mut small = super::Topic::new(course, "Petit", "petit", None, Vec::new(), None)?;
    assert!(small.rename("Petit 2", "petit-2")?.is_empty());

    let source = super::Topic::new(course, "Source", "source", None, Vec::new(), None)?;
    let dropped = topic.absorb_aliases_from(&source)?;
    // Le nom de la source (son slug lui est équivalent) entre : un alias de trop.
    assert_eq!(dropped, vec!["alias-02".to_owned()]);
    Ok(())
}

#[test]
fn an_unknown_relation_kind_or_suggestion_state_lists_the_valid_values() {
    let message = "PartOf".parse::<crate::TopicRelationKind>().err().map(|e| e.to_string());
    let message = message.unwrap_or_default();
    for value in ["related_to", "prerequisite_of", "part_of", "contrasts_with", "PartOf"] {
        assert!(message.contains(value), "{value} absent de : {message}");
    }
    let message = "done".parse::<crate::TopicSuggestionState>().err().map(|e| e.to_string());
    let message = message.unwrap_or_default();
    for value in ["pending", "accepted", "rejected"] {
        assert!(message.contains(value), "{value} absent de : {message}");
    }
}

#[test]
fn new_evidence_refuses_an_incoherent_position_even_with_an_excerpt() {
    let material = crate::MaterialId::new();
    let quote = || Some("extrait".to_owned());
    for (page, start, end) in [
        (Some(0), None, None),
        (None, Some(5), Some(3)),
        (None, Some(9), Some(9)),
        (Some(1), Some(0), Some(5)),
        (None, Some(1), None),
    ] {
        assert!(
            crate::QuestionEvidence::new(material, page, start, end, quote()).is_err(),
            "{page:?} {start:?} {end:?}"
        );
    }
    assert!(crate::QuestionEvidence::new(material, Some(2), None, None, quote()).is_ok());
    assert!(crate::QuestionEvidence::new(material, None, Some(0), Some(5), quote()).is_ok());
    assert!(crate::QuestionEvidence::new(material, None, None, None, quote()).is_ok());
}

#[test]
fn authored_question_needs_a_position_but_stored_excerpt_only_evidence_still_loads()
-> Result<(), crate::DomainError> {
    let material = crate::MaterialId::new();
    let build = |evidence| {
        crate::QuestionPayload::new(
            crate::QuestionType::SingleChoice,
            "Question valide",
            vec![
                crate::QuestionOption::new("a", "Oui", true)?,
                crate::QuestionOption::new("b", "Non", false)?,
            ],
            "Explication",
            vec![crate::TopicId::new()],
            vec![evidence],
        )
    };
    let excerpt_only =
        crate::QuestionEvidence::new(material, None, None, None, Some("extrait".to_owned()))?;
    assert!(build(excerpt_only.clone()).is_err());
    let mut stored = build(crate::QuestionEvidence::new(material, Some(1), None, None, None)?)?;
    stored.evidence = vec![excerpt_only];
    assert!(stored.validate().is_ok(), "an old stored question must still load");
    assert!(stored.validate_new().is_err());
    Ok(())
}

#[test]
fn authored_question_rule_violations_each_get_their_own_message() -> Result<(), crate::DomainError>
{
    let material = crate::MaterialId::new();
    let evidence = || {
        crate::QuestionEvidence::new(material, Some(1), None, None, None).map(|proof| vec![proof])
    };
    let message = |kind, options: Vec<(&str, bool)>, topics: Vec<crate::TopicId>| {
        let options = options
            .into_iter()
            .map(|(key, correct)| crate::QuestionOption::new(key, "Texte", correct))
            .collect::<Result<Vec<_>, _>>()?;
        match crate::QuestionPayload::new(kind, "Q ?", options, "Expl", topics, evidence()?) {
            Ok(_) => Ok(String::new()),
            Err(error) => Ok::<_, crate::DomainError>(error.to_string()),
        }
    };
    let topic = || vec![crate::TopicId::new()];
    let two_correct =
        message(crate::QuestionType::SingleChoice, vec![("a", true), ("b", true)], topic())?;
    assert!(two_correct.contains("exactement une option correcte, 2 trouvée"), "{two_correct}");
    let none_correct =
        message(crate::QuestionType::SingleChoice, vec![("a", false), ("b", false)], topic())?;
    assert!(none_correct.contains("exactement une option correcte, 0 trouvée"), "{none_correct}");
    let multi =
        message(crate::QuestionType::MultiSelect, vec![("a", false), ("b", false)], topic())?;
    assert!(multi.contains("multi_select : au moins une option correcte"), "{multi}");
    let keys =
        message(crate::QuestionType::TrueFalse, vec![("yes", true), ("no", false)], topic())?;
    assert!(keys.contains("`true` et `false`"), "{keys}");
    let no_topic =
        message(crate::QuestionType::SingleChoice, vec![("a", true), ("b", false)], vec![])?;
    assert!(no_topic.contains("au moins une notion"), "{no_topic}");
    for text in [&two_correct, &none_correct, &multi, &keys, &no_topic] {
        assert!(!text.contains("QCM corrigibles"), "{text}");
    }
    Ok(())
}

#[test]
fn every_source_kind_is_listed_once_and_round_trips() {
    // Le `match` sans branche générique impose de mettre `ALL` à jour avec l'énumération.
    for kind in super::SourceKind::ALL {
        match kind {
            super::SourceKind::ProfessorLecture
            | super::SourceKind::ProfessorMaterial
            | super::SourceKind::Exercise
            | super::SourceKind::LabReport
            | super::SourceKind::PersonalNote
            | super::SourceKind::ExternalReference
            | super::SourceKind::Other => {}
        }
        assert_eq!(kind.as_str().parse::<super::SourceKind>().ok(), Some(kind));
    }
    let names: std::collections::BTreeSet<_> =
        super::SourceKind::ALL.iter().map(|kind| kind.as_str()).collect();
    assert_eq!(names.len(), super::SourceKind::ALL.len());
}
