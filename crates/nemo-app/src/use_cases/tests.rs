//! Contrats serde stricts des entrées de cas d'usage (champs inconnus, aller-retour).

use super::{
    AbandonQuizInput, AdoptDigestNotesInput, AnswerQuizInput, ArchiveQuestionInput,
    AttachTopicToMaterialInput, AttachTopicToSessionInput, BuildDigestExportDocumentInput,
    CancelProcessingJobInput, ChooseAllReviewItemsInput, ChooseReviewItemInput,
    CompareQuestionFormulationsInput, CompareTopicFormulationsInput, CorrectReviewItemInput,
    CreateBackupInput, CreateCourseInput, CreateQuestionDraftInput, CreateSessionInput,
    CreateTopicInput, CreateYearInput, CurrentReviewIterationInput, DecideTopicSuggestionInput,
    DetachTopicFromMaterialInput, DetachTopicFromSessionInput, DiffDigestRunsInput,
    DigestReviewAction, DigestRunDiagnosticsInput, DiscardAudioCaptureInput, DoctorInput,
    EditDigestItemInput, ExportAnkiCardsInput, ExtractPdfInput, FinishQuizInput,
    GenerateQuestionDraftsInput, IngestAddInput, InspectAudioInput, InspectDigestPlanInput,
    LinkMaterialInput, ListAiRunsInput, ListAudioCaptureRecoveriesInput,
    ListAudioInputDevicesInput, ListAudioResourcesInput, ListBackupsInput, ListCoursesInput,
    ListProcessingJobsInput, ListQuestionsInput, ListQuizSessionsInput,
    ListResumableDigestRunsInput, ListReviewIterationHistoryInput, ListSessionsInput,
    ListTopicSuggestionsInput, ListTopicsInput, ListYearsInput, LoadDigestExportCatalogInput,
    LoadDigestReviewInput, LoadTranscriptionEditDraftInput, MergeTopicsInput, NormalizeAudioInput,
    PrepareDigestContextInput, QuizStatisticsInput, RebuildSearchIndexInput,
    RecoverAudioCaptureInput, RecoverTranscriptionInput, RelateTopicsInput, RemoveMaterialInput,
    RenameTopicInput, ReopenReviewIterationInput, ResolveCourseForContextInput,
    ResolveSessionForContextInput, ResolveTranscriptionForMaterialInput, RespondReviewItemInput,
    RestoreBackupInput, ResumeDigestRunInput, RetryProcessingJobInput, ReviewDigestItemInput,
    ReviseQuestionInput, RunDigestInput, SaveTranscriptionRevisionInput, SearchInput,
    ShowAiRunInput, ShowCourseInput, ShowProcessingJobInput, ShowQuizSessionInput,
    StartDigestReviewIterationInput, StartQuestionReviewIterationInput, StartQuizInput,
    StartTopicSuggestionReviewInput, SuggestTopicsForSessionInput, TodayInput,
    TopicSuggestionDecision, TranscribeAudioInput, UnlinkMaterialInput, UseReferenceInput,
    UseYearInput, VerifyBackupInput, VerifyBackupPathInput,
};
use std::path::PathBuf;

use nemo_domain::{
    MaterialId, QuestionEvidence, QuestionOption, QuestionPayload, QuestionState, QuestionType,
    TopicId, TopicRelationKind, TopicSuggestionState,
};

#[test]
fn operational_inputs_reject_unknown_fields() -> Result<(), serde_json::Error> {
    assert!(
        serde_json::from_str::<SearchInput>(r#"{"query":"algo","page":1,"limit":5,"extra":true}"#)
            .is_err()
    );
    assert!(serde_json::from_str::<RebuildSearchIndexInput>(r#"{"extra":true}"#).is_err());
    assert!(
        serde_json::from_str::<ExtractPdfInput>(
            r#"{"material_reference":"m1","ocr":false,"ocr_languages":"fra","extra":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<ListProcessingJobsInput>(
            r#"{"state":null,"limit":10,"extra":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<ShowProcessingJobInput>(r#"{"reference":"job-1","extra":true}"#)
            .is_err()
    );
    assert!(
        serde_json::from_str::<RetryProcessingJobInput>(r#"{"reference":"job-1","extra":true}"#)
            .is_err()
    );
    assert!(
        serde_json::from_str::<CancelProcessingJobInput>(r#"{"reference":"job-1","extra":true}"#)
            .is_err()
    );
    assert!(serde_json::from_str::<ListAiRunsInput>(r#"{"limit":1,"extra":true}"#).is_err());
    assert!(
        serde_json::from_str::<ShowAiRunInput>(r#"{"operation_id":"op-1","extra":true}"#).is_err()
    );
    assert!(serde_json::from_str::<DoctorInput>(r#"{"full":false,"extra":true}"#).is_err());
    assert!(serde_json::from_str::<ListBackupsInput>(r#"{"extra":true}"#).is_err());
    assert!(
        serde_json::from_str::<CreateBackupInput>(
            r#"{"exclude_media":false,"exclude_sensitive":false,"extra":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<VerifyBackupInput>(r#"{"reference":"backup-1","extra":true}"#)
            .is_err()
    );
    assert!(
        serde_json::from_str::<VerifyBackupPathInput>(r#"{"path":"/tmp/backup","extra":true}"#)
            .is_err()
    );
    assert!(serde_json::from_str::<RestoreBackupInput>(r#"{"backup_path":"/tmp/backup","destination":"/tmp/restore","dry_run":true,"extra":true}"#).is_err());

    let restore = RestoreBackupInput {
        backup_path: PathBuf::from("/tmp/backup"),
        destination: PathBuf::from("/tmp/restore"),
        dry_run: true,
    };
    let encoded = serde_json::to_vec(&restore)?;
    let decoded: RestoreBackupInput = serde_json::from_slice(&encoded)?;
    assert_eq!(decoded, restore);
    assert!(serde_json::from_str::<PrepareDigestContextInput>(r#"{"session_reference":"s1","ocr":false,"ocr_languages":"fra","excluded_material_references":[],"extra":true}"#).is_err());
    assert!(serde_json::from_str::<ListAudioResourcesInput>(r#"{"session_reference":null,"course_reference":null,"year_reference":null,"extra":true}"#).is_err());
    assert!(serde_json::from_str::<ListAudioInputDevicesInput>(r#"{"extra":true}"#).is_err());
    assert!(
        serde_json::from_str::<ListAudioCaptureRecoveriesInput>(
            r#"{"session_reference":null,"extra":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<InspectAudioInput>(
            r#"{"material_reference":"audio-1","extra":true}"#
        )
        .is_err()
    );
    assert!(serde_json::from_str::<NormalizeAudioInput>(r#"{"material_reference":"audio-1","options":{"sample_rate_hz":16000,"channels":1,"enhancement":"passthrough"},"extra":true}"#).is_err());
    // A valid `AsrPreflight` cannot be built outside the service, so the proof goes through the
    // error kind: without `extra` the only fault is the missing preflight, with `extra` serde
    // must stop on the unknown field first.
    let transcribe_options =
        r#""options":{"language":"auto","threads":2,"initial_prompt":null,"lexicon_terms":[]}"#;
    let without_extra = serde_json::from_str::<TranscribeAudioInput>(&format!(
        r#"{{"material_reference":"audio-1",{transcribe_options}}}"#
    ))
    .err()
    .map(|error| error.to_string())
    .unwrap_or_default();
    assert!(without_extra.contains("missing field `preflight`"), "{without_extra}");
    let with_extra = serde_json::from_str::<TranscribeAudioInput>(&format!(
        r#"{{"material_reference":"audio-1",{transcribe_options},"extra":true}}"#
    ))
    .err()
    .map(|error| error.to_string())
    .unwrap_or_default();
    assert!(with_extra.contains("unknown field `extra`"), "{with_extra}");
    assert!(
        serde_json::from_str::<DiscardAudioCaptureInput>(
            r#"{"capture_id":"capture-1","extra":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<RecoverAudioCaptureInput>(
            r#"{"capture_id":"capture-1","extra":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<RecoverTranscriptionInput>(
            r#"{"job_reference":"job-1","extra":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<ListResumableDigestRunsInput>(r#"{"limit":10,"extra":true}"#)
            .is_err()
    );
    assert!(
        serde_json::from_str::<InspectDigestPlanInput>(
            r#"{"session_reference":"s1","packet_reference":null,"extra":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<DigestRunDiagnosticsInput>(r#"{"run_reference":"r1","extra":true}"#)
            .is_err()
    );
    assert!(
        serde_json::from_str::<AdoptDigestNotesInput>(r#"{"run_reference":"r1","extra":true}"#)
            .is_err()
    );
    assert!(
        serde_json::from_str::<CompareTopicFormulationsInput>(
            r#"{"course_reference":null,"extra":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<CompareQuestionFormulationsInput>(
            r#"{"course_reference":null,"limit":20,"extra":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<QuizStatisticsInput>(
            r#"{"course_reference":null,"topic_references":[],"extra":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<ExportAnkiCardsInput>(
            r#"{"course_reference":null,"topic_references":[],"extra":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<ResolveTranscriptionForMaterialInput>(
            r#"{"material_reference":"m1","extra":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<LoadTranscriptionEditDraftInput>(
            r#"{"job_reference":"j1","run_reference":"r1","extra":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<LoadDigestExportCatalogInput>(
            r#"{"session_reference":"s1","extra":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<LoadDigestExportCatalogInput>(r#"{"session_reference":"s1"}"#)
            .is_ok()
    );
    assert!(serde_json::from_str::<LoadDigestExportCatalogInput>(r#"{"session_reference":"s1","run_reference":"run-1","resource_references":["material-1"]}"#).is_ok());
    assert!(serde_json::from_str::<BuildDigestExportDocumentInput>(r#"{"session_reference":"s1","run_reference":"run-1","options":{"profile":"essential","include":null,"exclude":null,"detail_level":"standard"}}"#).is_ok());
    assert!(serde_json::from_str::<BuildDigestExportDocumentInput>(r#"{"session_reference":"s1","options":{"profile":"essential","include":null,"exclude":null,"detail_level":"standard"}}"#).is_ok());
    assert!(serde_json::from_str::<StartQuizInput>(r#"{"course_reference":null,"topic_references":[],"count":5,"minimum_repeat_interval_days":7}"#).is_ok());
    assert!(serde_json::from_str::<BuildDigestExportDocumentInput>(r#"{"session_reference":"s1","resource_references":[],"options":{"profile":"essential","include":null,"exclude":null,"detail_level":"standard"},"extra":true}"#).is_err());
    assert!(serde_json::from_str::<SaveTranscriptionRevisionInput>(r#"{"draft":{"job_reference":"j1","run_reference":"r1","run_id":"run-id","material_id":"material-id","transcript_path":".nemo/transcripts/source.json","transcript_sha256":"abc","parent_revision_id":null,"detected_language":null,"segments":[]},"edits":[],"extra":true}"#).is_err());
    assert!(
        serde_json::from_str::<ResolveSessionForContextInput>(
            r#"{"session_reference":null,"extra":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<ResolveCourseForContextInput>(r#"{"course_reference":null}"#)
            .is_ok()
    );
    assert!(
        serde_json::from_str::<ResolveCourseForContextInput>(
            r#"{"course_reference":null,"extra":true}"#
        )
        .is_err()
    );
    assert!(serde_json::from_str::<RunDigestInput>(r#"{"session_reference":"s1","packet_reference":null,"detail_level":"detailed","extra":true}"#).is_err());
    assert!(
        serde_json::from_str::<ResumeDigestRunInput>(
            r#"{"run_reference":"r1","force":false,"detail_level":"detailed","extra":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<SuggestTopicsForSessionInput>(
            r#"{"session_reference":"s1","extra":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<GenerateQuestionDraftsInput>(
            r#"{"run_reference":"r1","topic_references":[],"max_questions":4,"extra":true}"#
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn operational_inputs_round_trip() -> Result<(), serde_json::Error> {
    let ingest = IngestAddInput {
        source_path: std::path::PathBuf::from("cours.pdf"),
        source_kind: "professor_material".to_owned(),
        course_reference: Some("course-1".to_owned()),
        session_reference: None,
        noise_sample_duration_ms: None,
        pages: Some(nemo_domain::PageSelection::All),
    };
    let encoded = serde_json::to_vec(&ingest)?;
    let decoded: IngestAddInput = serde_json::from_slice(&encoded)?;
    assert_eq!(decoded, ingest);

    let runs = ListAiRunsInput { operation_type: Some("digest".to_owned()), limit: 5 };
    let encoded = serde_json::to_vec(&runs)?;
    let decoded: ListAiRunsInput = serde_json::from_slice(&encoded)?;
    assert_eq!(decoded, runs);
    Ok(())
}

#[test]
fn academic_lifecycle_inputs_reject_unknown_fields() {
    assert!(
        serde_json::from_str::<CreateYearInput>(r#"{"label":"2026-2027","unexpected":true}"#)
            .is_err()
    );
    assert!(
        serde_json::from_str::<UseYearInput>(r#"{"year_reference":"2026-2027","unexpected":true}"#)
            .is_err()
    );
    assert!(
        serde_json::from_str::<CreateCourseInput>(
            r#"{"name":"IA","year_reference":null,"unexpected":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<CreateSessionInput>(
            r#"{"course_reference":null,"date":null,"title":null,"unexpected":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<ShowCourseInput>(
            r#"{"course_reference":"course-1","unexpected":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<UseReferenceInput>(r#"{"reference":"last","unexpected":true}"#)
            .is_err()
    );
    assert!(serde_json::from_str::<TodayInput>(r#"{"unexpected":true}"#).is_err());
}

#[test]
fn academic_listing_inputs_reject_unknown_fields() {
    assert!(serde_json::from_str::<ListYearsInput>(r#"{"unexpected":true}"#).is_err());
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

    let sessions = ListSessionsInput { course_reference: Some("course-123".to_owned()) };
    let encoded = serde_json::to_vec(&sessions)?;
    let decoded: ListSessionsInput = serde_json::from_slice(&encoded)?;
    assert_eq!(decoded, sessions);
    Ok(())
}

#[test]
fn domain_listing_and_digest_inputs_round_trip_and_reject_unknown_fields()
-> Result<(), Box<dyn std::error::Error>> {
    let topics = ListTopicsInput { course_reference: Some("course-1".to_owned()) };
    let suggestions = ListTopicSuggestionsInput {
        course_reference: Some("course-1".to_owned()),
        state: Some(TopicSuggestionState::Pending),
    };
    let questions = ListQuestionsInput {
        course_reference: Some("course-1".to_owned()),
        state: Some(QuestionState::Draft),
        limit: 50,
    };
    let quiz_sessions =
        ListQuizSessionsInput { course_reference: Some("course-1".to_owned()), limit: 25 };
    let review = LoadDigestReviewInput { run_reference: "run-1".to_owned() };
    let diff = DiffDigestRunsInput {
        run_reference: "run-1".to_owned(),
        against_run_reference: Some("run-0".to_owned()),
    };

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
    let legacy_diff: DiffDigestRunsInput = serde_json::from_str(r#"{"run_reference":"run-1"}"#)?;
    assert_eq!(legacy_diff.against_run_reference, None);

    assert!(
        serde_json::from_str::<ListTopicsInput>(r#"{"course_reference":null,"unexpected":true}"#)
            .is_err()
    );
    assert!(
        serde_json::from_str::<ListQuestionsInput>(
            r#"{"course_reference":null,"state":"draft","limit":10,"unexpected":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<LoadDigestReviewInput>(
            r#"{"run_reference":"run-1","unexpected":true}"#
        )
        .is_err()
    );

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

    assert!(
        serde_json::from_str::<DecideTopicSuggestionInput>(
            r#"{"suggestion_reference":"s-1","decision":"accept","extra":true}"#
        )
        .is_err()
    );
    assert!(serde_json::from_str::<ReviewDigestItemInput>(
        r#"{"run_reference":"r-1","item_id":"i-1","decision":"approve","reason":null,"extra":true}"#
    )
    .is_err());
    assert!(serde_json::from_str::<EditDigestItemInput>(
        r#"{"run_reference":"r-1","item_id":"i-1","content":null,"latex":null,"explanation":null,"extra":true}"#
    )
    .is_err());
    assert!(
        serde_json::from_str::<ArchiveQuestionInput>(
            r#"{"question_reference":"q-1","course_reference":null,"extra":true}"#
        )
        .is_err()
    );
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
        resource_references: vec!["material-1".to_owned()],
        count: 5,
        minimum_repeat_interval_days: 7,
    };
    let show_quiz = ShowQuizSessionInput { session_reference: "quiz-session-1".to_owned() };
    let answer_quiz = AnswerQuizInput {
        session_reference: "quiz-session-1".to_owned(),
        question_id: "q-1".to_owned(),
        version_id: "v-1".to_owned(),
        selected_option_ids: vec!["opt-1".to_owned()],
        elapsed_ms: Some(1500),
    };
    let finish_quiz = FinishQuizInput { session_reference: "quiz-session-1".to_owned() };
    let abandon_quiz = AbandonQuizInput { session_reference: "quiz-session-1".to_owned() };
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
    let start_digest_rev = StartDigestReviewIterationInput { run_reference: "run-1".to_owned() };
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
    let choose_all = ChooseAllReviewItemsInput { option_key: "approve".to_owned() };
    let reopen_rev = ReopenReviewIterationInput { item_reference: Some("item-1".to_owned()) };
    strict_round_trip!(start_topic_rev, StartTopicSuggestionReviewInput);
    strict_round_trip!(start_digest_rev, StartDigestReviewIterationInput);
    strict_round_trip!(choose_item, ChooseReviewItemInput);
    strict_round_trip!(respond_item, RespondReviewItemInput);
    strict_round_trip!(correct_item, CorrectReviewItemInput);
    strict_round_trip!(choose_all, ChooseAllReviewItemsInput);
    strict_round_trip!(reopen_rev, ReopenReviewIterationInput);

    assert!(
        serde_json::from_str::<StartDigestReviewIterationInput>(
            r#"{"run_reference":"r","extra":true}"#
        )
        .is_err()
    );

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
        pages: None,
    };
    let unlink_material = UnlinkMaterialInput {
        material_reference: "mat-1".to_owned(),
        session_reference: "s-1".to_owned(),
    };
    let remove_material = RemoveMaterialInput { material_reference: "mat-1".to_owned() };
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
        r#"{"source_reference":"s","target_reference":"t","relation_kind":"prerequisite_of","course_reference":null}"#
    ).is_ok());
    let relate_error = serde_json::from_str::<RelateTopicsInput>(
        r#"{"source_reference":"s","target_reference":"t","relation_kind":"prerequisite_of","course_reference":null,"extra":1}"#
    )
    .err()
    .map(|error| error.to_string())
    .unwrap_or_default();
    assert!(relate_error.contains("unknown field `extra`"), "{relate_error}");
    assert!(
        serde_json::from_str::<LinkMaterialInput>(
            r#"{"material_reference":"m","session_references":[],"extra":1}"#
        )
        .is_err()
    );

    Ok(())
}

#[test]
fn review_iteration_inputs_are_strict_and_round_trip() -> Result<(), serde_json::Error> {
    let start_questions =
        StartQuestionReviewIterationInput { course_reference: Some("course-1".to_owned()) };
    let current = CurrentReviewIterationInput {};
    let history = ListReviewIterationHistoryInput { limit: 25 };

    let encoded = serde_json::to_vec(&start_questions)?;
    let decoded: StartQuestionReviewIterationInput = serde_json::from_slice(&encoded)?;
    assert_eq!(decoded, start_questions);

    let encoded = serde_json::to_vec(&current)?;
    let decoded: CurrentReviewIterationInput = serde_json::from_slice(&encoded)?;
    assert_eq!(decoded, current);

    let encoded = serde_json::to_vec(&history)?;
    let decoded: ListReviewIterationHistoryInput = serde_json::from_slice(&encoded)?;
    assert_eq!(decoded, history);

    assert!(
        serde_json::from_str::<StartQuestionReviewIterationInput>(
            r#"{"course_reference":null,"extra":true}"#
        )
        .is_err()
    );
    assert!(serde_json::from_str::<CurrentReviewIterationInput>(r#"{"extra":true}"#).is_err());
    assert!(
        serde_json::from_str::<ListReviewIterationHistoryInput>(r#"{"limit":25,"extra":true}"#)
            .is_err()
    );
    Ok(())
}
