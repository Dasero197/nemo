//! Contrats serde des entrées de lecture (académique, ressources et questions).

use super::*;

#[test]
fn academic_resource_and_question_read_inputs_are_strict_and_round_trip()
-> Result<(), serde_json::Error> {
    let session = ShowSessionInput { session_reference: "session-1".to_owned() };
    let materials = ListMaterialsInput {
        course_reference: Some("course-1".to_owned()),
        session_reference: None,
    };
    let archived_materials = ListArchivedMaterialsInput {
        course_reference: None,
        session_reference: Some("session-1".to_owned()),
    };
    let material = ShowMaterialInput { material_reference: "material-1".to_owned() };
    let relations =
        ListTopicRelationsInput { topic_reference: "topic-1".to_owned(), course_reference: None };
    let question = ShowQuestionInput {
        question_reference: "question-1".to_owned(),
        course_reference: Some("course-1".to_owned()),
    };
    let versions = ListQuestionVersionsInput {
        question_reference: "question-1".to_owned(),
        course_reference: None,
    };

    macro_rules! round_trip {
        ($value:expr, $ty:ty) => {{
            let encoded = serde_json::to_vec(&$value)?;
            let decoded: $ty = serde_json::from_slice(&encoded)?;
            assert_eq!(decoded, $value);
        }};
    }

    round_trip!(session, ShowSessionInput);
    round_trip!(materials, ListMaterialsInput);
    round_trip!(archived_materials, ListArchivedMaterialsInput);
    round_trip!(material, ShowMaterialInput);
    round_trip!(relations, ListTopicRelationsInput);
    round_trip!(question, ShowQuestionInput);
    round_trip!(versions, ListQuestionVersionsInput);

    assert!(
        serde_json::from_str::<ListMaterialsInput>(
            r#"{"course_reference":null,"session_reference":null,"unexpected":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<ListArchivedMaterialsInput>(
            r#"{"course_reference":null,"session_reference":null,"unexpected":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<ShowMaterialInput>(
            r#"{"material_reference":"m-1","unexpected":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<ListTopicRelationsInput>(
            r#"{"topic_reference":"t-1","course_reference":null,"unexpected":true}"#
        )
        .is_err()
    );
    Ok(())
}
