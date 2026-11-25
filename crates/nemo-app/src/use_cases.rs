//! Entrées stables des cas d'usage exposés aux différents adaptateurs.

use nemo_domain::{QuestionPayload, QuestionState, TopicSuggestionState};
use serde::{Deserialize, Serialize};

/// Entrée du cas d'usage de liste des cours.
///
/// Le champ est une référence lisible (libellé ou référence courte/UUID), conformément
/// au contrat historique de `NemoApp::list_courses`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListCoursesInput {
    pub year_reference: Option<String>,
}

/// Entrée du cas d'usage de liste des années académiques.
///
/// La liste est déterminée par le vault ; aucun filtre implicite n'est appliqué.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListYearsInput {}

/// Entrée du cas d'usage de liste des séances.
///
/// Sans référence de cours, le cas d'usage conserve la règle historique : utiliser
/// le cours du contexte actif, ou l'ensemble des séances si aucun cours n'est actif.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListSessionsInput {
    pub course_reference: Option<String>,
}

/// Entrée de consultation des notions canoniques d'un cours.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListTopicsInput {
    pub course_reference: Option<String>,
}

/// Entrée de consultation des suggestions de rattachement d'un cours.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListTopicSuggestionsInput {
    pub course_reference: Option<String>,
    pub state: Option<TopicSuggestionState>,
}

/// Entrée de consultation de la banque de questions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListQuestionsInput {
    pub course_reference: Option<String>,
    pub state: Option<QuestionState>,
    pub limit: usize,
}

/// Entrée de consultation de l'historique des sessions de quiz.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListQuizSessionsInput {
    pub course_reference: Option<String>,
    pub limit: usize,
}

/// Entrée de lecture d'une revue Digest identifiée par son run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoadDigestReviewInput {
    pub run_reference: String,
}

/// Entrée de comparaison d'un run Digest à son précédent run de la séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiffDigestRunsInput {
    pub run_reference: String,
}

/// Décision explicite à appliquer à une suggestion de rattachement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicSuggestionDecision {
    Accept,
    Reject,
}

/// Entrée de décision humaine sur une suggestion de topic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecideTopicSuggestionInput {
    pub suggestion_reference: String,
    pub decision: TopicSuggestionDecision,
}

/// Entrée de création d'une question brouillon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateQuestionDraftInput {
    pub payload: QuestionPayload,
    pub course_reference: Option<String>,
}

/// Entrée de création d'une nouvelle version brouillon d'une question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviseQuestionInput {
    pub question_reference: String,
    pub payload: QuestionPayload,
    pub course_reference: Option<String>,
}

/// Entrée d'archivage d'une question sans suppression de son historique.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveQuestionInput {
    pub question_reference: String,
    pub course_reference: Option<String>,
}

/// Décision humaine sur un élément d'un digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestReviewAction {
    Approve,
    Reject,
}

/// Entrée de décision humaine sur un élément d'un digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewDigestItemInput {
    pub run_reference: String,
    pub item_id: String,
    pub decision: DigestReviewAction,
    pub reason: Option<String>,
}

/// Entrée de correction versionnée d'un élément d'un digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditDigestItemInput {
    pub run_reference: String,
    pub item_id: String,
    pub content: Option<String>,
    pub latex: Option<String>,
    pub explanation: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::{
        ArchiveQuestionInput, CreateQuestionDraftInput, DecideTopicSuggestionInput,
        DigestReviewAction, DiffDigestRunsInput, EditDigestItemInput, ListCoursesInput,
        ListQuestionsInput, ListQuizSessionsInput, ListSessionsInput,
        ListTopicSuggestionsInput, ListTopicsInput, ListYearsInput, LoadDigestReviewInput,
        ReviewDigestItemInput, ReviseQuestionInput, TopicSuggestionDecision,
    };
    use nemo_domain::{
        MaterialId, QuestionEvidence, QuestionOption, QuestionPayload, QuestionState, QuestionType,
        TopicId, TopicSuggestionState,
    };

    #[test]
    fn academic_listing_inputs_reject_unknown_fields() {
        assert!(
            serde_json::from_str::<ListYearsInput>(r#"{"unexpected":true}"#).is_err()
        );
        assert!(
            serde_json::from_str::<ListCoursesInput>(r#"{"year_reference":null,"unexpected":true}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<ListSessionsInput>(r#"{"course_reference":null,"unexpected":true}"#)
                .is_err()
        );
    }

    #[test]
    fn academic_listing_inputs_round_trip() -> Result<(), serde_json::Error> {
        let years = ListYearsInput {};
        let encoded_years = serde_json::to_vec(&years)?;
        let decoded_years: ListYearsInput = serde_json::from_slice(&encoded_years)?;
        assert_eq!(decoded_years, years);

        let sessions = ListSessionsInput {
            course_reference: Some("course-123".to_owned()),
        };
        let encoded = serde_json::to_vec(&sessions)?;
        let decoded: ListSessionsInput = serde_json::from_slice(&encoded)?;
        assert_eq!(decoded, sessions);
        Ok(())
    }

    #[test]
    fn domain_listing_and_digest_inputs_round_trip_and_reject_unknown_fields()
    -> Result<(), Box<dyn std::error::Error>> {
        let topics = ListTopicsInput {
            course_reference: Some("course-1".to_owned()),
        };
        let suggestions = ListTopicSuggestionsInput {
            course_reference: Some("course-1".to_owned()),
            state: Some(TopicSuggestionState::Pending),
        };
        let questions = ListQuestionsInput {
            course_reference: Some("course-1".to_owned()),
            state: Some(QuestionState::Draft),
            limit: 50,
        };
        let quiz_sessions = ListQuizSessionsInput {
            course_reference: Some("course-1".to_owned()),
            limit: 25,
        };
        let review = LoadDigestReviewInput { run_reference: "run-1".to_owned() };
        let diff = DiffDigestRunsInput { run_reference: "run-1".to_owned() };

        macro_rules! round_trip {
            ($value:expr, $ty:ty) => {{
                let encoded = serde_json::to_vec(&$value)?;
                let decoded: $ty = serde_json::from_slice(&encoded)?;
                assert_eq!(decoded, $value);
            }};
        }
        round_trip!(topics, ListTopicsInput);
        round_trip!(suggestions, ListTopicSuggestionsInput);
        round_trip!(questions, ListQuestionsInput);
        round_trip!(quiz_sessions, ListQuizSessionsInput);
        round_trip!(review, LoadDigestReviewInput);
        round_trip!(diff, DiffDigestRunsInput);

        assert!(serde_json::from_str::<ListTopicsInput>(
            r#"{"course_reference":null,"unexpected":true}"#
        )
        .is_err());
        assert!(serde_json::from_str::<ListQuestionsInput>(
            r#"{"course_reference":null,"state":"draft","limit":10,"unexpected":true}"#
        )
        .is_err());
        assert!(serde_json::from_str::<LoadDigestReviewInput>(
            r#"{"run_reference":"run-1","unexpected":true}"#
        )
        .is_err());

        let accept = DecideTopicSuggestionInput {
            suggestion_reference: "suggestion-1".to_owned(),
            decision: TopicSuggestionDecision::Accept,
        };
        let review = ReviewDigestItemInput {
            run_reference: "run-1".to_owned(),
            item_id: "item-1".to_owned(),
            decision: DigestReviewAction::Reject,
            reason: Some("preuve insuffisante".to_owned()),
        };
        let edit = EditDigestItemInput {
            run_reference: "run-1".to_owned(),
            item_id: "item-1".to_owned(),
            content: Some("contenu corrigé".to_owned()),
            latex: None,
            explanation: None,
        };
        let archive = ArchiveQuestionInput {
            question_reference: "question-1".to_owned(),
            course_reference: Some("course-1".to_owned()),
        };

        macro_rules! strict_round_trip {
            ($value:expr, $ty:ty) => {{
                let encoded = serde_json::to_vec(&$value)?;
                let decoded: $ty = serde_json::from_slice(&encoded)?;
                assert_eq!(decoded, $value);
            }};
        }
        strict_round_trip!(accept, DecideTopicSuggestionInput);
        strict_round_trip!(review, ReviewDigestItemInput);
        strict_round_trip!(edit, EditDigestItemInput);
        strict_round_trip!(archive, ArchiveQuestionInput);

        assert!(serde_json::from_str::<DecideTopicSuggestionInput>(
            r#"{"suggestion_reference":"s-1","decision":"accept","extra":true}"#
        )
        .is_err());
        assert!(serde_json::from_str::<ReviewDigestItemInput>(
            r#"{"run_reference":"r-1","item_id":"i-1","decision":"approve","reason":null,"extra":true}"#
        )
        .is_err());
        assert!(serde_json::from_str::<EditDigestItemInput>(
            r#"{"run_reference":"r-1","item_id":"i-1","content":null,"latex":null,"explanation":null,"extra":true}"#
        )
        .is_err());
        assert!(serde_json::from_str::<ArchiveQuestionInput>(
            r#"{"question_reference":"q-1","course_reference":null,"extra":true}"#
        )
        .is_err());
        let payload = QuestionPayload::new(
            QuestionType::TrueFalse,
            "La terre tourne autour du soleil ?",
            vec![
                QuestionOption::new("true", "Vrai", true)?,
                QuestionOption::new("false", "Faux", false)?,
            ],
            "La Terre orbite autour du Soleil.",
            vec![TopicId::new()],
            vec![QuestionEvidence::new(MaterialId::new(), Some(1), None, None, None)?],
        )?;
        let create = CreateQuestionDraftInput {
            payload: payload.clone(),
            course_reference: Some("course-1".to_owned()),
        };
        let revise = ReviseQuestionInput {
            question_reference: "question-1".to_owned(),
            payload,
            course_reference: Some("course-1".to_owned()),
        };
        strict_round_trip!(create, CreateQuestionDraftInput);
        strict_round_trip!(revise, ReviseQuestionInput);

        let mut create_with_unknown = serde_json::to_value(&create)?;
        create_with_unknown["unexpected"] = serde_json::Value::Bool(true);
        assert!(serde_json::from_value::<CreateQuestionDraftInput>(create_with_unknown).is_err());
        let mut revise_with_unknown = serde_json::to_value(&revise)?;
        revise_with_unknown["unexpected"] = serde_json::Value::Bool(true);
        assert!(serde_json::from_value::<ReviseQuestionInput>(revise_with_unknown).is_err());
        Ok(())
    }
}
