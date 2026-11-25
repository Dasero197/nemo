//! Entrées stables des cas d'usage exposés aux différents adaptateurs.

use nemo_domain::{QuestionPayload, QuestionState, TopicRelationKind, TopicSuggestionState};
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

// ─── Quiz ────────────────────────────────────────────────────────────────────

/// Entrée de démarrage d'une session de quiz.
///
/// `topic_references` est une liste vide pour un quiz couvrant l'ensemble du cours.
/// `minimum_repeat_interval_days` protège la mémoire en évitant de répéter des
/// questions trop récemment posées.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartQuizInput {
    pub course_reference: Option<String>,
    pub topic_references: Vec<String>,
    pub count: usize,
    pub minimum_repeat_interval_days: u32,
}

/// Entrée de résolution d'une session de quiz par référence (UUID ou préfixe court).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowQuizSessionInput {
    pub session_reference: String,
}

/// Réponse d'un utilisateur à une question d'une session de quiz active.
///
/// `question_id` et `version_id` identifient la question dans le plan de la session.
/// `selected_option_ids` contient les clés des options choisies (une seule pour `SingleChoice`,
/// plusieurs pour `MultiSelect`, vide pour passer la question).
/// `elapsed_ms` est optionnel ; s'il est fourni, il est utilisé pour les statistiques de vitesse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerQuizInput {
    pub session_reference: String,
    pub question_id: String,
    pub version_id: String,
    pub selected_option_ids: Vec<String>,
    pub elapsed_ms: Option<u64>,
}

/// Entrée de terminaison d'une session de quiz après toutes les réponses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FinishQuizInput {
    pub session_reference: String,
}

/// Entrée d'abandon explicite d'une session de quiz.
///
/// Les réponses enregistrées ne contribuent pas aux statistiques de performance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AbandonQuizInput {
    pub session_reference: String,
}

// ─── Itérations de revue ─────────────────────────────────────────────────────

/// Entrée de démarrage d'une itération de revue pour les suggestions de topics.
///
/// Sans `session_reference`, l'itération couvre toutes les suggestions en attente du cours.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartTopicSuggestionReviewInput {
    pub session_reference: Option<String>,
    pub course_reference: Option<String>,
}

/// Entrée de démarrage d'une itération de revue pour les éléments d'un Digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartDigestReviewIterationInput {
    pub run_reference: String,
}

/// Entrée de choix provisoire sur un élément d'une itération de revue.
///
/// `option_key` doit correspondre à l'une des options déclarées dans l'itération.
/// `payload` est un objet JSON libre permettant de transmettre des corrections ou commentaires.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChooseReviewItemInput {
    pub item_reference: String,
    pub option_key: String,
    pub payload: Option<serde_json::Value>,
}

/// Entrée de réponse libre sur un élément d'une itération de revue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RespondReviewItemInput {
    pub item_reference: String,
    pub response: String,
}

/// Entrée de correction structurée d'un élément de revue.
///
/// Au moins un des champs `content`, `latex` ou `explanation` doit être renseigné.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrectReviewItemInput {
    pub item_reference: String,
    pub content: Option<String>,
    pub latex: Option<String>,
    pub explanation: Option<String>,
}

/// Entrée d'application du même choix à tous les éléments d'une itération.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChooseAllReviewItemsInput {
    pub option_key: String,
}

/// Entrée de réouverture d'une itération en récapitulatif.
///
/// `item_reference` repositionne le curseur sur un élément précis si renseigné.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReopenReviewIterationInput {
    pub item_reference: Option<String>,
}

// ─── Topics — mutations ───────────────────────────────────────────────────────

/// Entrée de création d'une notion canonique dans la taxonomie d'un cours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateTopicInput {
    pub name: String,
    pub course_reference: Option<String>,
    pub parent_reference: Option<String>,
    pub aliases: Vec<String>,
    pub description: Option<String>,
}

/// Entrée de renommage d'une notion (l'ancien nom est conservé comme alias).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameTopicInput {
    pub topic_reference: String,
    pub name: String,
    pub course_reference: Option<String>,
}

/// Entrée de fusion de deux notions (le topic source est absorbé par le target).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeTopicsInput {
    pub source_reference: String,
    pub target_reference: String,
    pub course_reference: Option<String>,
}

/// Entrée de création d'une relation entre deux notions du même cours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelateTopicsInput {
    pub source_reference: String,
    pub target_reference: String,
    pub relation_kind: TopicRelationKind,
    pub course_reference: Option<String>,
}

/// Entrée d'association manuelle d'une notion à une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachTopicToSessionInput {
    pub topic_reference: String,
    pub session_reference: String,
}

/// Entrée de retrait de l'association d'une notion à une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetachTopicFromSessionInput {
    pub topic_reference: String,
    pub session_reference: String,
}

/// Entrée d'association manuelle d'une notion à une ressource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachTopicToMaterialInput {
    pub topic_reference: String,
    pub material_reference: String,
}

/// Entrée de retrait de l'association d'une notion à une ressource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetachTopicFromMaterialInput {
    pub topic_reference: String,
    pub material_reference: String,
}

// ─── Ressources — mutations ───────────────────────────────────────────────────

/// Entrée de liaison d'une ressource existante à une ou plusieurs séances.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkMaterialInput {
    pub material_reference: String,
    pub session_references: Vec<String>,
}

/// Entrée de retrait d'une association ressource ↔ séance (sans suppression de la ressource).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnlinkMaterialInput {
    pub material_reference: String,
    pub session_reference: String,
}

/// Entrée de suppression définitive d'une ressource du catalogue et de ses dérivées.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveMaterialInput {
    pub material_reference: String,
}

#[cfg(test)]
mod tests {
    use super::{
        AbandonQuizInput, AnswerQuizInput, ArchiveQuestionInput, AttachTopicToMaterialInput,
        AttachTopicToSessionInput, ChooseAllReviewItemsInput, ChooseReviewItemInput,
        CorrectReviewItemInput, CreateQuestionDraftInput, CreateTopicInput,
        DecideTopicSuggestionInput, DetachTopicFromMaterialInput, DetachTopicFromSessionInput,
        DigestReviewAction, DiffDigestRunsInput, EditDigestItemInput, FinishQuizInput,
        LinkMaterialInput, ListCoursesInput, ListQuestionsInput, ListQuizSessionsInput,
        ListSessionsInput, ListTopicSuggestionsInput, ListTopicsInput, ListYearsInput,
        LoadDigestReviewInput, MergeTopicsInput, RelateTopicsInput, RemoveMaterialInput,
        RenameTopicInput, ReopenReviewIterationInput, RespondReviewItemInput, ReviewDigestItemInput,
        ReviseQuestionInput, ShowQuizSessionInput, StartDigestReviewIterationInput, StartQuizInput,
        StartTopicSuggestionReviewInput, TopicSuggestionDecision, UnlinkMaterialInput,
    };
    use nemo_domain::{
        MaterialId, QuestionEvidence, QuestionOption, QuestionPayload, QuestionState, QuestionType,
        TopicId, TopicRelationKind, TopicSuggestionState,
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

        // Quiz inputs test
        let start_quiz = StartQuizInput {
            course_reference: Some("course-1".to_owned()),
            topic_references: vec!["topic-1".to_owned()],
            count: 5,
            minimum_repeat_interval_days: 7,
        };
        let show_quiz = ShowQuizSessionInput {
            session_reference: "quiz-session-1".to_owned(),
        };
        let answer_quiz = AnswerQuizInput {
            session_reference: "quiz-session-1".to_owned(),
            question_id: "q-1".to_owned(),
            version_id: "v-1".to_owned(),
            selected_option_ids: vec!["opt-1".to_owned()],
            elapsed_ms: Some(1500),
        };
        let finish_quiz = FinishQuizInput {
            session_reference: "quiz-session-1".to_owned(),
        };
        let abandon_quiz = AbandonQuizInput {
            session_reference: "quiz-session-1".to_owned(),
        };
        strict_round_trip!(start_quiz, StartQuizInput);
        strict_round_trip!(show_quiz, ShowQuizSessionInput);
        strict_round_trip!(answer_quiz, AnswerQuizInput);
        strict_round_trip!(finish_quiz, FinishQuizInput);
        strict_round_trip!(abandon_quiz, AbandonQuizInput);

        assert!(serde_json::from_str::<StartQuizInput>(
            r#"{"course_reference":null,"topic_references":[],"count":5,"minimum_repeat_interval_days":7,"unexpected":true}"#
        ).is_err());
        assert!(serde_json::from_str::<AnswerQuizInput>(
            r#"{"session_reference":"s","question_id":"q","version_id":"v","selected_option_ids":[],"elapsed_ms":null,"extra":1}"#
        ).is_err());

        // Review iteration inputs test
        let start_topic_rev = StartTopicSuggestionReviewInput {
            session_reference: Some("session-1".to_owned()),
            course_reference: None,
        };
        let start_digest_rev = StartDigestReviewIterationInput {
            run_reference: "run-1".to_owned(),
        };
        let choose_item = ChooseReviewItemInput {
            item_reference: "item-1".to_owned(),
            option_key: "approve".to_owned(),
            payload: Some(serde_json::json!({"note": "ok"})),
        };
        let respond_item = RespondReviewItemInput {
            item_reference: "item-1".to_owned(),
            response: "comment".to_owned(),
        };
        let correct_item = CorrectReviewItemInput {
            item_reference: "item-1".to_owned(),
            content: Some("new text".to_owned()),
            latex: None,
            explanation: None,
        };
        let choose_all = ChooseAllReviewItemsInput {
            option_key: "approve".to_owned(),
        };
        let reopen_rev = ReopenReviewIterationInput {
            item_reference: Some("item-1".to_owned()),
        };
        strict_round_trip!(start_topic_rev, StartTopicSuggestionReviewInput);
        strict_round_trip!(start_digest_rev, StartDigestReviewIterationInput);
        strict_round_trip!(choose_item, ChooseReviewItemInput);
        strict_round_trip!(respond_item, RespondReviewItemInput);
        strict_round_trip!(correct_item, CorrectReviewItemInput);
        strict_round_trip!(choose_all, ChooseAllReviewItemsInput);
        strict_round_trip!(reopen_rev, ReopenReviewIterationInput);

        assert!(serde_json::from_str::<StartDigestReviewIterationInput>(
            r#"{"run_reference":"r","extra":true}"#
        ).is_err());

        // Topics and Materials mutation inputs test
        let create_topic = CreateTopicInput {
            name: "Topic A".to_owned(),
            course_reference: Some("course-1".to_owned()),
            parent_reference: None,
            aliases: vec!["A".to_owned()],
            description: Some("desc".to_owned()),
        };
        let rename_topic = RenameTopicInput {
            topic_reference: "topic-1".to_owned(),
            name: "New Name".to_owned(),
            course_reference: None,
        };
        let merge_topics = MergeTopicsInput {
            source_reference: "topic-src".to_owned(),
            target_reference: "topic-dst".to_owned(),
            course_reference: None,
        };
        let relate_topics = RelateTopicsInput {
            source_reference: "topic-src".to_owned(),
            target_reference: "topic-dst".to_owned(),
            relation_kind: TopicRelationKind::PrerequisiteOf,
            course_reference: None,
        };
        let attach_topic_session = AttachTopicToSessionInput {
            topic_reference: "topic-1".to_owned(),
            session_reference: "session-1".to_owned(),
        };
        let detach_topic_session = DetachTopicFromSessionInput {
            topic_reference: "topic-1".to_owned(),
            session_reference: "session-1".to_owned(),
        };
        let attach_topic_material = AttachTopicToMaterialInput {
            topic_reference: "topic-1".to_owned(),
            material_reference: "mat-1".to_owned(),
        };
        let detach_topic_material = DetachTopicFromMaterialInput {
            topic_reference: "topic-1".to_owned(),
            material_reference: "mat-1".to_owned(),
        };
        let link_material = LinkMaterialInput {
            material_reference: "mat-1".to_owned(),
            session_references: vec!["s-1".to_owned()],
        };
        let unlink_material = UnlinkMaterialInput {
            material_reference: "mat-1".to_owned(),
            session_reference: "s-1".to_owned(),
        };
        let remove_material = RemoveMaterialInput {
            material_reference: "mat-1".to_owned(),
        };
        strict_round_trip!(create_topic, CreateTopicInput);
        strict_round_trip!(rename_topic, RenameTopicInput);
        strict_round_trip!(merge_topics, MergeTopicsInput);
        strict_round_trip!(relate_topics, RelateTopicsInput);
        strict_round_trip!(attach_topic_session, AttachTopicToSessionInput);
        strict_round_trip!(detach_topic_session, DetachTopicFromSessionInput);
        strict_round_trip!(attach_topic_material, AttachTopicToMaterialInput);
        strict_round_trip!(detach_topic_material, DetachTopicFromMaterialInput);
        strict_round_trip!(link_material, LinkMaterialInput);
        strict_round_trip!(unlink_material, UnlinkMaterialInput);
        strict_round_trip!(remove_material, RemoveMaterialInput);

        assert!(serde_json::from_str::<CreateTopicInput>(
            r#"{"name":"T","course_reference":null,"parent_reference":null,"aliases":[],"description":null,"unexpected":1}"#
        ).is_err());
        assert!(serde_json::from_str::<RelateTopicsInput>(
            r#"{"source_reference":"s","target_reference":"t","relation_kind":"prerequisite","course_reference":null,"extra":1}"#
        ).is_err());
        assert!(serde_json::from_str::<LinkMaterialInput>(
            r#"{"material_reference":"m","session_references":[],"extra":1}"#
        ).is_err());

        Ok(())
    }
}
