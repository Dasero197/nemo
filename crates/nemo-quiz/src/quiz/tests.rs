use super::*;
use chrono::Duration;
use nemo_domain::{MaterialId, QuestionEvidence, QuestionOption, QuestionPayload};

fn course_id() -> CourseId {
    CourseId::new()
}

fn topic_id() -> TopicId {
    TopicId::new()
}

fn candidate(
    course_id: CourseId,
    topics: Vec<TopicId>,
    correct: &[&str],
    question_type: QuestionType,
) -> Result<QuizCandidate, Box<dyn std::error::Error>> {
    let question_id = QuestionId::new();
    let version_id = QuestionVersionId::new();
    let options = if question_type == QuestionType::TrueFalse {
        vec![
            QuestionOption::new("true", "Vrai", correct.contains(&"true"))?,
            QuestionOption::new("false", "Faux", correct.contains(&"false"))?,
        ]
    } else {
        vec![
            QuestionOption::new("a", "Option A", correct.contains(&"a"))?,
            QuestionOption::new("b", "Option B", correct.contains(&"b"))?,
            QuestionOption::new("c", "Option C", correct.contains(&"c"))?,
        ]
    };
    let payload = QuestionPayload::new(
        question_type,
        "Énoncé de test suffisamment long ?",
        options,
        "Explication de la réponse correcte.",
        topics,
        vec![QuestionEvidence::new(MaterialId::new(), Some(1), None, None, None)?],
    )?;
    let now = Utc::now();
    let question = QuizQuestion {
        id: question_id,
        course_id,
        question_type,
        active_version_id: Some(version_id),
        state: QuestionState::Active,
        created_at: now.to_owned(),
    };
    let version = QuestionVersion {
        id: version_id,
        question_id,
        version_no: 1,
        payload,
        state: QuestionVersionState::Approved,
        created_at: now.to_owned(),
        approved_at: Some(now),
    };
    Ok(QuizCandidate::new(question, version))
}

fn request(
    course_id: CourseId,
    count: usize,
    topics: Vec<TopicId>,
) -> Result<QuizSelectionRequest, QuizError> {
    QuizSelectionRequest::new(course_id, topics, count, 1, None)
}

#[test]
fn selection_is_stable_and_only_uses_approved_active_questions()
-> Result<(), Box<dyn std::error::Error>> {
    let course = course_id();
    let topic = topic_id();
    let first = candidate(course, vec![topic], &["a"], QuestionType::SingleChoice)?;
    let second = candidate(course, vec![topic], &["b"], QuestionType::SingleChoice)?;
    let mut inactive = candidate(course, vec![topic], &["a"], QuestionType::SingleChoice)?;
    inactive.question.state = QuestionState::Disabled;
    let mut non_approved = candidate(course, vec![topic], &["a"], QuestionType::SingleChoice)?;
    non_approved.version.state = QuestionVersionState::Draft;
    let now = Utc::now();
    let pool = vec![first.clone(), second.clone(), inactive, non_approved];
    let plan_a = build_deterministic_plan(
        &request(course, 2, vec![])?,
        &pool,
        &QuizHistorySnapshot::default(),
        now,
    )?;
    let reversed = vec![second, first, pool[2].clone(), pool[3].clone()];
    let plan_b = build_deterministic_plan(
        &request(course, 2, vec![])?,
        &reversed,
        &QuizHistorySnapshot::default(),
        now,
    )?;
    assert_eq!(plan_a.ordered_questions, plan_b.ordered_questions);
    assert_eq!(plan_a.question_count(), 2);
    assert_eq!(plan_a.candidate_question_ids.len(), 2);
    assert_eq!(plan_a.excluded_questions.len(), 2);
    Ok(())
}

#[test]
fn material_filter_is_inclusive_persisted_and_backward_compatible()
-> Result<(), Box<dyn std::error::Error>> {
    let course = course_id();
    let topic = topic_id();
    let first = candidate(course, vec![topic], &["a"], QuestionType::SingleChoice)?;
    let second = candidate(course, vec![topic], &["b"], QuestionType::SingleChoice)?;
    let selected_material = first.version.payload.evidence[0].material_id;
    let other_material = second.version.payload.evidence[0].material_id;
    assert_ne!(selected_material, other_material);

    let selection = request(course, 2, vec![])?.with_material_filter(vec![selected_material])?;
    let plan = build_deterministic_plan(
        &selection,
        &[second.clone(), first.clone()],
        &QuizHistorySnapshot::default(),
        Utc::now(),
    )?;

    assert_eq!(plan.question_count(), 1);
    assert_eq!(plan.ordered_questions[0].question_id, first.question.id);
    assert_eq!(plan.requested_material_ids, vec![selected_material]);
    let combined_selection = request(course, 2, vec![])?
        .with_material_filter(vec![selected_material, other_material])?;
    let combined_plan = build_deterministic_plan(
        &combined_selection,
        &[first.clone(), second.clone()],
        &QuizHistorySnapshot::default(),
        Utc::now(),
    )?;
    assert_eq!(combined_plan.question_count(), 2);
    assert!(plan.excluded_questions.iter().any(|excluded| {
        excluded.question_id == second.question.id
            && excluded.reason == ExclusionReason::MaterialFilterMismatch
    }));

    let mut legacy_json = serde_json::to_value(&plan)?;
    legacy_json.as_object_mut().ok_or("plan sérialisé non objet")?.remove("requested_material_ids");
    let legacy_plan: QuizPlan = serde_json::from_value(legacy_json)?;
    assert!(legacy_plan.requested_material_ids.is_empty());
    legacy_plan.validate()?;

    let mut legacy_request_json = serde_json::to_value(&selection)?;
    legacy_request_json
        .as_object_mut()
        .ok_or("requête sérialisée non objet")?
        .remove("material_ids");
    let legacy_request: QuizSelectionRequest = serde_json::from_value(legacy_request_json)?;
    assert!(legacy_request.material_ids.is_empty());

    let mut tampered_plan = plan.clone();
    tampered_plan.ordered_questions[0].payload.evidence[0].material_id = other_material;
    assert!(tampered_plan.validate().is_err());

    let duplicate_filter = request(course, 1, vec![])?
        .with_material_filter(vec![selected_material, selected_material]);
    assert!(duplicate_filter.is_err());
    let oversized_filter =
        request(course, 1, vec![])?
            .with_material_filter(vec![MaterialId::new(); MAX_MATERIAL_FILTER_SIZE + 1]);
    assert!(oversized_filter.is_err());
    Ok(())
}

#[test]
fn excludes_approved_versions_with_future_or_inconsistent_timestamps_without_blocking_the_quiz()
-> Result<(), Box<dyn std::error::Error>> {
    let course = course_id();
    let mut item = candidate(course, vec![topic_id()], &["a"], QuestionType::SingleChoice)?;
    item.version.approved_at = Some(Utc::now() + Duration::days(1));
    let skewed = item.question.id;
    let valid = candidate(course, vec![topic_id()], &["b"], QuestionType::SingleChoice)?;
    let plan = build_deterministic_plan(
        &request(course, 1, vec![])?,
        &[item, valid],
        &QuizHistorySnapshot::default(),
        Utc::now(),
    )?;
    assert!(plan.excluded_questions.iter().any(|excluded| {
        excluded.question_id == skewed && excluded.reason == ExclusionReason::InvalidCandidate
    }));
    Ok(())
}

#[test]
fn selection_filters_course_and_requires_at_least_one_requested_topic()
-> Result<(), Box<dyn std::error::Error>> {
    let course = course_id();
    let other_course = course_id();
    let topic_a = topic_id();
    let topic_b = topic_id();
    let a = candidate(course, vec![topic_a], &["a"], QuestionType::SingleChoice)?;
    let b = candidate(course, vec![topic_b], &["a"], QuestionType::SingleChoice)?;
    let foreign = candidate(other_course, vec![topic_a], &["a"], QuestionType::SingleChoice)?;
    let plan = build_deterministic_plan(
        &request(course, 5, vec![topic_a])?,
        &[a.clone(), b, foreign],
        &QuizHistorySnapshot::default(),
        Utc::now(),
    )?;
    assert_eq!(plan.question_count(), 1);
    assert_eq!(plan.ordered_questions[0].question_id, a.question.id);
    assert_eq!(plan.candidate_question_ids, vec![a.question.id]);
    assert!(
        plan.excluded_questions.iter().any(|item| item.reason == ExclusionReason::DifferentCourse)
    );
    assert!(
        plan.excluded_questions
            .iter()
            .any(|item| item.reason == ExclusionReason::TopicFilterMismatch)
    );
    Ok(())
}

#[test]
fn recent_questions_are_excluded_and_old_incorrect_questions_are_prioritized()
-> Result<(), Box<dyn std::error::Error>> {
    let course = course_id();
    let topic = topic_id();
    let recent = candidate(course, vec![topic], &["a"], QuestionType::SingleChoice)?;
    let old_wrong = candidate(course, vec![topic], &["a"], QuestionType::SingleChoice)?;
    let unseen = candidate(course, vec![topic], &["a"], QuestionType::SingleChoice)?;
    let now = Utc::now();
    let history = QuizHistorySnapshot {
        questions: vec![
            QuestionPerformance {
                question_id: recent.question.id,
                version_id: recent.version.id,
                attempts: 1,
                correct_answers: 0,
                last_attempted_at: Some(now - Duration::hours(2)),
            },
            QuestionPerformance {
                question_id: old_wrong.question.id,
                version_id: old_wrong.version.id,
                attempts: 2,
                correct_answers: 0,
                last_attempted_at: Some(now - Duration::days(10)),
            },
        ],
        topics: vec![],
    };
    let plan = build_deterministic_plan(
        &request(course, 2, vec![])?,
        &[unseen.clone(), recent.clone(), old_wrong.clone()],
        &history,
        now,
    )?;
    assert_eq!(plan.ordered_questions[0].question_id, old_wrong.question.id);
    assert!(plan.excluded_questions.iter().any(|item| {
        item.question_id == recent.question.id && item.reason == ExclusionReason::RecentlyAnswered
    }));
    Ok(())
}

#[test]
fn weak_topics_receive_priority_and_selection_balances_topic_coverage()
-> Result<(), Box<dyn std::error::Error>> {
    let course = course_id();
    let weak = topic_id();
    let strong = topic_id();
    let weak_candidate = candidate(course, vec![weak], &["a"], QuestionType::SingleChoice)?;
    let strong_candidate = candidate(course, vec![strong], &["a"], QuestionType::SingleChoice)?;
    let now = Utc::now();
    let history = QuizHistorySnapshot {
        questions: vec![],
        topics: vec![
            TopicPerformance {
                topic_id: weak,
                attempts: 10,
                correct_answers: 2,
                last_attempted_at: Some(now - Duration::days(5)),
            },
            TopicPerformance {
                topic_id: strong,
                attempts: 10,
                correct_answers: 10,
                last_attempted_at: Some(now - Duration::days(5)),
            },
        ],
    };
    let plan = build_deterministic_plan(
        &request(course, 2, vec![])?,
        &[strong_candidate.clone(), weak_candidate.clone()],
        &history,
        now,
    )?;
    assert_eq!(plan.ordered_questions[0].question_id, weak_candidate.question.id);
    assert_eq!(
        plan.ordered_questions[0].rationale,
        SelectionRationale::WeakTopic { topic_id: weak, accuracy_basis_points: 2_000 }
    );
    assert_eq!(plan.topic_coverage.len(), 2);
    Ok(())
}

#[test]
fn selection_spreads_questions_across_topics_before_repeating_a_topic()
-> Result<(), Box<dyn std::error::Error>> {
    let course = course_id();
    let repeated_topic = topic_id();
    let alternate_topic = topic_id();
    let first = candidate(course, vec![repeated_topic], &["a"], QuestionType::SingleChoice)?;
    let second = candidate(course, vec![repeated_topic], &["b"], QuestionType::SingleChoice)?;
    let alternate = candidate(course, vec![alternate_topic], &["c"], QuestionType::SingleChoice)?;
    let plan = build_deterministic_plan(
        &request(course, 2, vec![])?,
        &[first, second, alternate],
        &QuizHistorySnapshot::default(),
        Utc::now(),
    )?;
    let selected_topics: HashSet<TopicId> = plan
        .ordered_questions
        .iter()
        .flat_map(|question| question.payload.topic_ids.iter().copied())
        .collect();
    assert_eq!(plan.question_count(), 2);
    assert_eq!(selected_topics.len(), 2);
    Ok(())
}

#[test]
fn validates_candidate_pool_for_assisted_order_proposals() -> Result<(), Box<dyn std::error::Error>>
{
    let course = course_id();
    let one = candidate(course, vec![topic_id()], &["a"], QuestionType::SingleChoice)?;
    let two = candidate(course, vec![topic_id()], &["b"], QuestionType::SingleChoice)?;
    let plan = build_deterministic_plan(
        &request(course, 2, vec![])?,
        &[one.clone(), two.clone()],
        &QuizHistorySnapshot::default(),
        Utc::now(),
    )?;
    assert!(plan.validate_proposed_order(&[one.question.id, two.question.id]).is_ok());
    assert!(plan.validate_proposed_order(&[one.question.id, one.question.id]).is_err());
    assert!(plan.validate_proposed_order(&[QuestionId::new()]).is_err());
    assert!(
        plan.validate_proposed_order(&[one.question.id, two.question.id, QuestionId::new(),])
            .is_err()
    );
    let mut invalid_plan = plan.clone();
    invalid_plan.topic_coverage[0].selected_questions += 1;
    assert!(invalid_plan.validate().is_err());
    Ok(())
}

#[test]
fn grades_single_choice_and_true_false_exactly() -> Result<(), Box<dyn std::error::Error>> {
    let course = course_id();
    let single = candidate(course, vec![topic_id()], &["b"], QuestionType::SingleChoice)?;
    let truth = candidate(course, vec![topic_id()], &["true"], QuestionType::TrueFalse)?;
    let plan = build_deterministic_plan(
        &request(course, 2, vec![])?,
        &[single.clone(), truth.clone()],
        &QuizHistorySnapshot::default(),
        Utc::now(),
    )?;
    let answers = plan
        .ordered_questions
        .iter()
        .map(|question| {
            let selected = if question.question_id == single.question.id { "b" } else { "true" };
            QuizAnswer {
                question_id: question.question_id,
                version_id: question.version_id,
                selected_option_ids: vec![selected.to_owned()],
                elapsed_ms: Some(1_200),
                answered_at: Utc::now(),
            }
        })
        .collect::<Vec<_>>();
    let grade = grade_quiz(&plan, &answers)?;
    assert_eq!(grade.correct_count, 2);
    assert_eq!(grade.total_count, 2);
    assert_eq!(grade.score_basis_points, 10_000);
    assert_eq!(grade.elapsed_total_ms, 2_400);
    assert!(!grade.answers[0].prompt.is_empty());
    assert!(!grade.answers[0].evidence.is_empty());
    Ok(())
}

#[test]
fn score_is_rounded_to_the_nearest_basis_point() -> Result<(), Box<dyn std::error::Error>> {
    let course = course_id();
    let topic = topic_id();
    let pool = (0..3)
        .map(|_| candidate(course, vec![topic], &["b"], QuestionType::SingleChoice))
        .collect::<Result<Vec<_>, _>>()?;
    let plan = build_deterministic_plan(
        &request(course, 3, vec![])?,
        &pool,
        &QuizHistorySnapshot::default(),
        Utc::now(),
    )?;
    let answers = plan
        .ordered_questions
        .iter()
        .enumerate()
        .map(|(index, question)| QuizAnswer {
            question_id: question.question_id,
            version_id: question.version_id,
            selected_option_ids: vec![if index < 2 { "b" } else { "a" }.to_owned()],
            elapsed_ms: Some(1),
            answered_at: Utc::now(),
        })
        .collect::<Vec<_>>();
    let grade = grade_quiz(&plan, &answers)?;
    assert_eq!(grade.correct_count, 2);
    assert_eq!(grade.score_basis_points, 6_667);
    Ok(())
}

#[test]
fn multi_select_requires_an_exact_set_without_partial_credit()
-> Result<(), Box<dyn std::error::Error>> {
    let course = course_id();
    let multi = candidate(course, vec![topic_id()], &["a", "c"], QuestionType::MultiSelect)?;
    let plan = build_deterministic_plan(
        &request(course, 1, vec![])?,
        std::slice::from_ref(&multi),
        &QuizHistorySnapshot::default(),
        Utc::now(),
    )?;
    let wrong = grade_quiz(
        &plan,
        &[QuizAnswer {
            question_id: multi.question.id,
            version_id: multi.version.id,
            selected_option_ids: vec!["a".to_owned()],
            elapsed_ms: None,
            answered_at: Utc::now(),
        }],
    )?;
    assert_eq!(wrong.correct_count, 0);
    assert_eq!(wrong.score_basis_points, 0);
    let correct = grade_quiz(
        &plan,
        &[QuizAnswer {
            question_id: multi.question.id,
            version_id: multi.version.id,
            selected_option_ids: vec!["c".to_owned(), "a".to_owned()],
            elapsed_ms: None,
            answered_at: Utc::now(),
        }],
    )?;
    assert_eq!(correct.correct_count, 1);
    assert_eq!(correct.score_basis_points, 10_000);
    Ok(())
}

#[test]
fn rejects_unknown_duplicate_and_multiple_single_choice_answers()
-> Result<(), Box<dyn std::error::Error>> {
    let course = course_id();
    let item = candidate(course, vec![topic_id()], &["a"], QuestionType::SingleChoice)?;
    let plan = build_deterministic_plan(
        &request(course, 1, vec![])?,
        std::slice::from_ref(&item),
        &QuizHistorySnapshot::default(),
        Utc::now(),
    )?;
    for selected_option_ids in [
        vec!["unknown".to_owned()],
        vec!["a".to_owned(), "a".to_owned()],
        vec!["a".to_owned(), "b".to_owned()],
    ] {
        assert!(
            grade_quiz(
                &plan,
                &[QuizAnswer {
                    question_id: item.question.id,
                    version_id: item.version.id,
                    selected_option_ids,
                    elapsed_ms: None,
                    answered_at: Utc::now(),
                }]
            )
            .is_err()
        );
    }
    Ok(())
}

#[test]
fn skips_are_recorded_as_incorrect_and_missing_answers_are_rejected()
-> Result<(), Box<dyn std::error::Error>> {
    let course = course_id();
    let item = candidate(course, vec![topic_id()], &["a"], QuestionType::SingleChoice)?;
    let plan = build_deterministic_plan(
        &request(course, 1, vec![])?,
        std::slice::from_ref(&item),
        &QuizHistorySnapshot::default(),
        Utc::now(),
    )?;
    let skipped = grade_quiz(
        &plan,
        &[QuizAnswer {
            question_id: item.question.id,
            version_id: item.version.id,
            selected_option_ids: vec![],
            elapsed_ms: Some(500),
            answered_at: Utc::now(),
        }],
    )?;
    assert_eq!(skipped.correct_count, 0);
    assert!(!skipped.answers[0].is_correct);
    let missing = grade_quiz(&plan, &[]).err().map(|error| error.to_string()).unwrap_or_default();
    assert!(missing.contains("0 réponse reçue pour 1 question du plan"), "{missing}");
    let empty_plan = build_deterministic_plan(
        &request(course, 1, vec![])?,
        &[],
        &QuizHistorySnapshot::default(),
        Utc::now(),
    )?;
    assert!(grade_quiz(&empty_plan, &[]).is_err());
    Ok(())
}

#[test]
fn rejects_answers_from_a_different_question_version() -> Result<(), Box<dyn std::error::Error>> {
    let course = course_id();
    let item = candidate(course, vec![topic_id()], &["a"], QuestionType::SingleChoice)?;
    let plan = build_deterministic_plan(
        &request(course, 1, vec![])?,
        std::slice::from_ref(&item),
        &QuizHistorySnapshot::default(),
        Utc::now(),
    )?;
    let error = grade_quiz(
        &plan,
        &[QuizAnswer {
            question_id: item.question.id,
            version_id: QuestionVersionId::new(),
            selected_option_ids: vec!["a".to_owned()],
            elapsed_ms: None,
            answered_at: Utc::now(),
        }],
    );
    assert!(matches!(error, Err(QuizError::VersionMismatch { .. })));
    Ok(())
}

#[test]
fn a_new_question_version_does_not_inherit_previous_version_mistakes()
-> Result<(), Box<dyn std::error::Error>> {
    let course = course_id();
    let topic = topic_id();
    let mut current = candidate(course, vec![topic], &["a"], QuestionType::SingleChoice)?;
    let previous_version_id = QuestionVersionId::new();
    current.version.version_no = 2;
    current.question.active_version_id = Some(current.version.id);
    let history = QuizHistorySnapshot {
        questions: vec![QuestionPerformance {
            question_id: current.question.id,
            version_id: previous_version_id,
            attempts: 5,
            correct_answers: 0,
            last_attempted_at: Some(Utc::now() - Duration::days(20)),
        }],
        topics: vec![],
    };
    let plan =
        build_deterministic_plan(&request(course, 1, vec![])?, &[current], &history, Utc::now())?;
    assert_eq!(plan.ordered_questions[0].rationale, SelectionRationale::NeverAttempted);
    Ok(())
}

#[test]
fn rejects_invalid_history_and_invalid_request_bounds() -> Result<(), Box<dyn std::error::Error>> {
    let course = course_id();
    assert!(QuizSelectionRequest::new(course, vec![], 0, 0, None).is_err());
    assert!(QuizSelectionRequest::new(course, vec![], MAX_QUIZ_COUNT + 1, 0, None).is_err());
    assert!(
        QuizSelectionRequest::new(course, vec![], 1, MAX_REPEAT_INTERVAL_DAYS + 1, None).is_err()
    );
    let excessive_topics = vec![topic_id(); MAX_TOPIC_FILTER_SIZE + 1];
    assert!(QuizSelectionRequest::new(course, excessive_topics, 1, 0, None).is_err());
    let item = candidate(course, vec![topic_id()], &["a"], QuestionType::SingleChoice)?;
    let invalid_history = QuizHistorySnapshot {
        questions: vec![QuestionPerformance {
            question_id: item.question.id,
            version_id: item.version.id,
            attempts: 1,
            correct_answers: 2,
            last_attempted_at: Some(Utc::now()),
        }],
        topics: vec![],
    };
    assert!(
        build_deterministic_plan(
            &request(course, 1, vec![])?,
            &[item],
            &invalid_history,
            Utc::now(),
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn selection_rule_problem_names_the_rule_without_internal_identifiers()
-> Result<(), Box<dyn std::error::Error>> {
    let single = candidate(course_id(), vec![topic_id()], &["a"], QuestionType::SingleChoice)?;
    let multi = candidate(course_id(), vec![topic_id()], &["a", "b"], QuestionType::MultiSelect)?;
    let pick = |keys: &[&str]| keys.iter().map(|key| (*key).to_owned()).collect::<Vec<_>>();
    let payload = &single.version.payload;
    assert!(selection_rule_problem(payload, &pick(&["a"])).is_none());
    assert!(selection_rule_problem(payload, &[]).is_none());
    let too_many = selection_rule_problem(payload, &pick(&["a", "b"])).ok_or("règle attendue")?;
    assert!(too_many.contains("une seule option"), "{too_many}");
    let repeated = selection_rule_problem(&multi.version.payload, &pick(&["a", "a"]))
        .ok_or("règle attendue")?;
    assert!(repeated.contains("répétée"), "{repeated}");
    assert!(selection_rule_problem(&multi.version.payload, &pick(&["a", "b"])).is_none());
    Ok(())
}
