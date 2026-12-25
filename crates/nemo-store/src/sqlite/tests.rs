use super::SqliteStore;
use chrono::NaiveDate;
use chrono::Utc;
use nemo_core::SearchRepository;
use nemo_core::{
    AcademicRepository, ContextRepository, CurrentContext, MaterialRepository,
    ProcessingJobRepository, QuestionRepository, QuizRepository, ReviewIterationRepository,
    SelectedReference, TopicRepository,
};
use nemo_domain::{
    AcademicYear, Course, CourseTranscriptionProfile, JobState, Material, MediaKind,
    ProcessingFailure, ProcessingJob, ProcessingJobType, ProcessingStage, ProcessingTarget,
    QuestionEvidence, QuestionId, QuestionOption, QuestionPayload, QuestionState, QuestionType,
    QuestionVersionId, QuestionVersionReviewAction, QuestionVersionReviewActionKind,
    QuestionVersionState, QuizSessionId, ReviewIteration, ReviewIterationItem,
    ReviewIterationState, ReviewOption, RunMetadata, RunValidationState, Session, SessionId,
    SessionStatus, SourceKind, Topic, TopicId, TopicRelation, TopicRelationKind,
    TopicRelationOrigin, TopicSuggestion, TopicSuggestionEvidence, TopicSuggestionState,
};
use nemo_quiz::{
    QuizAnswer, QuizCandidate, QuizPlanRecord, QuizSelectionRequest, QuizSession, QuizSessionState,
    build_deterministic_plan,
};
use std::fs;

fn run_metadata() -> Result<RunMetadata, nemo_domain::DomainError> {
    RunMetadata::new(
        "test-engine",
        Some("1.0".to_owned()),
        Some("model-small".to_owned()),
        serde_json::json!({"threads": 2}),
        None,
        "manifests/input.json",
        Some("1".to_owned()),
    )
}

#[test]
fn processing_job_lifecycle_persists_attempts_and_progress_atomically()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let course = Course::new(year.id, "Traitements", "traitements")?;
    store.create_course(&course)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 7)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session = Session::new(course.id, date, None)?;
    store.create_session(&session)?;
    let mut job = ProcessingJob::with_max_attempts(
        ProcessingTarget::Session(session.id),
        ProcessingJobType::Transcription,
        2,
    )?;
    store.create_processing_job(&job)?;
    assert_eq!(store.get_processing_job(job.id)?.as_ref(), Some(&job));
    assert_eq!(store.list_processing_jobs(Some(JobState::Queued), 10)?.len(), 1);

    let mut first_run = job.start_attempt(run_metadata()?)?;
    let input_hash = "a".repeat(64);
    first_run.input_manifest_sha256 = Some(input_hash.clone());
    first_run.input_manifest_size_bytes = Some(42);
    store.start_processing_attempt(&job, &first_run)?;
    assert!(store.start_processing_attempt(&job, &first_run).is_err());

    let mut progressed = store
        .get_processing_job(job.id)?
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "job absent"))?;
    progressed.update_progress(ProcessingStage::Transcribe, 0.55)?;
    store.persist_processing_job(&progressed, JobState::Running, None)?;

    let failure = ProcessingFailure::new("engine_failed", "moteur de test indisponible")?;
    let mut failed_job = store
        .get_processing_job(job.id)?
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "job absent"))?;
    failed_job.mark_failed(failure.clone())?;
    let mut failed_run = store
        .list_processing_runs(job.id)?
        .into_iter()
        .last()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "run absent"))?;
    failed_run.mark_failed(failure)?;
    store.persist_processing_job(&failed_job, JobState::Running, Some(&failed_run))?;

    let mut retried_job = store
        .get_processing_job(job.id)?
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "job absent"))?;
    retried_job.retry()?;
    store.persist_processing_job(&retried_job, JobState::Failed, None)?;
    job = store
        .get_processing_job(job.id)?
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "job absent"))?;
    let second_run = job.start_attempt(run_metadata()?)?;
    store.start_processing_attempt(&job, &second_run)?;

    let mut completed_job = store
        .get_processing_job(job.id)?
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "job absent"))?;
    completed_job.mark_succeeded()?;
    let mut completed_run =
        store.list_processing_runs(job.id)?.into_iter().last().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "second run absent")
        })?;
    completed_run
        .mark_succeeded(Some("outputs/transcript.json".to_owned()), RunValidationState::Valid)?;
    let output_hash = "b".repeat(64);
    completed_run.output_sha256 = Some(output_hash.clone());
    completed_run.output_size_bytes = Some(84);
    store.persist_processing_job(&completed_job, JobState::Running, Some(&completed_run))?;

    let final_job = store
        .get_processing_job(job.id)?
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "job absent"))?;
    assert_eq!(final_job.state, JobState::Succeeded);
    assert_eq!(final_job.attempt_count, 2);
    assert_eq!(final_job.progress, 1.0);
    let runs = store.list_processing_runs(job.id)?;
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].attempt_number, 1);
    assert_eq!(runs[0].state, nemo_domain::ProcessingRunState::Failed);
    assert_eq!(runs[0].input_manifest_sha256.as_deref(), Some(input_hash.as_str()));
    assert_eq!(runs[0].input_manifest_size_bytes, Some(42));
    assert_eq!(runs[1].attempt_number, 2);
    assert_eq!(runs[1].state, nemo_domain::ProcessingRunState::Succeeded);
    assert_eq!(runs[1].output_path.as_deref(), Some("outputs/transcript.json"));
    assert_eq!(runs[1].output_sha256.as_deref(), Some(output_hash.as_str()));
    assert_eq!(runs[1].output_size_bytes, Some(84));
    assert_eq!(store.integrity_check()?, "ok");
    assert_eq!(store.foreign_key_violations()?, 0);
    Ok(())
}

#[test]
fn audio_cleanup_only_marks_validated_and_referenced_normalizations_removable()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let database = dir.path().join("state.sqlite3");
    let store = SqliteStore::open_or_create(&database)?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let course = Course::new(year.id, "Cours", "cours")?;
    store.create_course(&course)?;
    let material = Material::new(
        course.id,
        SourceKind::Other,
        MediaKind::Audio,
        "cours.wav",
        "academic-years/2026-2027/courses/cours/materials/audio/original.wav",
        "a".repeat(64),
        1024,
        serde_json::json!({}),
    )?;
    store.register_material(&material, None, None)?;

    let mut normalize = ProcessingJob::with_max_attempts(
        ProcessingTarget::Material(material.id),
        ProcessingJobType::Transcription,
        1,
    )?;
    store.create_processing_job(&normalize)?;
    let mut normalization_run = normalize.start_attempt(RunMetadata::new(
        "ffmpeg",
        Some("7.0".to_owned()),
        None,
        serde_json::json!({"ffprobe_version":"7.0"}),
        None,
        "academic-years/2026-2027/courses/cours/materials/audio/metadata.json",
        Some("audio-normalization-v2".to_owned()),
    )?)?;
    store.start_processing_attempt(&normalize, &normalization_run)?;
    let normalized_path =
        format!("audio/derived/audio/run-{}/normalized.wav", normalization_run.id.short_ref());
    normalize.mark_succeeded()?;
    normalization_run.mark_succeeded(Some(normalized_path), RunValidationState::Valid)?;
    normalization_run.output_sha256 = Some("b".repeat(64));
    normalization_run.output_size_bytes = Some(2048);
    store.persist_processing_job(&normalize, JobState::Running, Some(&normalization_run))?;

    let inventory = SqliteStore::audio_normalization_cleanup_inventory(&database)?;
    assert_eq!(inventory.len(), 1);
    assert!(inventory[0].replay_candidate);
    assert!(!inventory[0].removable);

    let mut transcription = ProcessingJob::with_max_attempts(
        ProcessingTarget::Material(material.id),
        ProcessingJobType::Transcription,
        1,
    )?;
    store.create_processing_job(&transcription)?;
    let mut transcription_run = transcription.start_attempt(RunMetadata::new(
        "faster-whisper",
        Some("1.2".to_owned()),
        Some("model".to_owned()),
        serde_json::json!({
            "normalization_run_id": normalization_run.id,
            "normalized_audio_sha256": "b".repeat(64),
        }),
        None,
        "audio/derived/audio/normalization.json",
        Some("faster-whisper-worker-json-v1".to_owned()),
    )?)?;
    store.start_processing_attempt(&transcription, &transcription_run)?;
    transcription.mark_succeeded()?;
    transcription_run.mark_succeeded(
        Some("audio/derived/transcripts/run-1/transcript.json".to_owned()),
        RunValidationState::Valid,
    )?;
    transcription_run.output_sha256 = Some("c".repeat(64));
    transcription_run.output_size_bytes = Some(64);
    store.persist_processing_job(&transcription, JobState::Running, Some(&transcription_run))?;

    let inventory = SqliteStore::audio_normalization_cleanup_inventory(&database)?;
    assert_eq!(inventory.len(), 1);
    assert!(!inventory[0].replay_candidate);
    assert!(inventory[0].removable);
    assert_eq!(inventory[0].output_size_bytes, 2048);

    let queued_retry = ProcessingJob::with_max_attempts(
        ProcessingTarget::Material(material.id),
        ProcessingJobType::Transcription,
        1,
    )?;
    store.create_processing_job(&queued_retry)?;
    let inventory = SqliteStore::audio_normalization_cleanup_inventory(&database)?;
    assert!(!inventory[0].removable);
    Ok(())
}

#[test]
fn processing_job_migration_backfills_legacy_run_attempts() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("state.sqlite3");
    {
        let connection = rusqlite::Connection::open(&path)?;
        connection.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY NOT NULL, applied_at TEXT NOT NULL);",
        )?;
        connection.execute_batch(super::MIGRATION_1)?;
        connection.execute(
            "INSERT INTO schema_migrations(version,applied_at) VALUES (1,'2026-11-07T00:00:00Z')",
            [],
        )?;
        connection.execute_batch(super::MIGRATION_2)?;
        connection.execute(
            "INSERT INTO schema_migrations(version,applied_at) VALUES (2,'2026-11-07T00:00:00Z')",
            [],
        )?;
        connection.execute_batch(super::MIGRATION_3)?;
        connection.execute(
            "INSERT INTO schema_migrations(version,applied_at) VALUES (3,'2026-11-07T00:00:00Z')",
            [],
        )?;
        connection.execute(
            "INSERT INTO processing_jobs(id,target_type,target_id,job_type,state,progress,created_at)
             VALUES ('legacy-job','session','legacy-session','transcription','failed',0.5,'2026-11-07T00:00:00Z')",
            [],
        )?;
        connection.execute(
            "INSERT INTO processing_jobs(id,target_type,target_id,job_type,state,progress,created_at)
             VALUES ('legacy-running','session','legacy-session','transcription','running',0.4,'2026-11-07T00:00:00Z')",
            [],
        )?;
        connection.execute(
            "INSERT INTO processing_jobs(id,target_type,target_id,job_type,state,progress,created_at)
             VALUES ('legacy-many','session','legacy-session','transcription','failed',0.4,'2026-11-07T00:00:00Z')",
            [],
        )?;
        for run_id in ["legacy-run-a", "legacy-run-b"] {
            connection.execute(
                "INSERT INTO processing_runs(id,job_id,engine,input_manifest_path,created_at)
                 VALUES (?1,'legacy-job','legacy-engine','manifest.json','2026-11-07T00:00:00Z')",
                [run_id],
            )?;
        }
        for run_id in ["legacy-many-a", "legacy-many-b", "legacy-many-c", "legacy-many-d"] {
            connection.execute(
                "INSERT INTO processing_runs(id,job_id,engine,input_manifest_path,created_at)
                 VALUES (?1,'legacy-many','legacy-engine','manifest.json','2026-11-07T00:00:00Z')",
                [run_id],
            )?;
        }
    }

    let store = SqliteStore::open_or_create(&path)?;
    assert_eq!(store.migration_version()?, 19);
    let connection = rusqlite::Connection::open(&path)?;
    let attempt_count: i64 = connection.query_row(
        "SELECT attempt_count FROM processing_jobs WHERE id='legacy-job'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(attempt_count, 2);
    let attempts: Vec<(i64, String)> = {
        let mut statement = connection.prepare(
            "SELECT attempt_number,state FROM processing_runs WHERE job_id='legacy-job' ORDER BY attempt_number",
        )?;
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?
    };
    assert_eq!(attempts, vec![(1, "unknown".to_owned()), (2, "unknown".to_owned())]);
    let legacy_running: (String, Option<String>, i64) = connection.query_row(
        "SELECT state,error_code,attempt_count FROM processing_jobs WHERE id='legacy-running'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    assert_eq!(
        legacy_running,
        ("interrupted".to_owned(), Some("legacy_run_state_unknown".to_owned()), 0)
    );
    let legacy_limits: (i64, i64) = connection.query_row(
        "SELECT attempt_count,max_attempts FROM processing_jobs WHERE id='legacy-many'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    assert_eq!(legacy_limits, (4, 4));
    Ok(())
}

#[test]
fn migration_and_fts5_are_available() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    assert_eq!(store.migration_version()?, 19);
    assert_eq!(store.integrity_check()?, "ok");
    assert_eq!(store.foreign_key_violations()?, 0);
    assert!(store.fts5_available()?);
    Ok(())
}

#[test]
fn material_privacy_persists_and_sensitive_mark_propagates_by_sha()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let first_course = Course::new(year.id, "Cours A", "cours-a")?;
    let second_course = Course::new(year.id, "Cours B", "cours-b")?;
    store.create_course(&first_course)?;
    store.create_course(&second_course)?;
    let first = Material::new(
        first_course.id,
        SourceKind::Other,
        MediaKind::Pdf,
        "a.pdf",
        "a/original.pdf",
        "b".repeat(64),
        7,
        serde_json::json!({}),
    )?;
    let second = Material::new(
        second_course.id,
        SourceKind::Other,
        MediaKind::Pdf,
        "b.pdf",
        "b/original.pdf",
        "b".repeat(64),
        7,
        serde_json::json!({}),
    )?;
    store.register_material(&first, None, None)?;
    store.register_material(&second, None, None)?;

    assert!(store.set_material_sensitive(first.id, true)?);
    assert!(store.get_material(first.id)?.ok_or("document A absent")?.sensitive);
    assert!(store.get_material(second.id)?.ok_or("document B absent")?.sensitive);
    assert!(store.set_material_original_removed(first.id, true)?);
    assert!(store.get_material(first.id)?.ok_or("document A absent")?.original_removed);
    assert!(!store.get_material(second.id)?.ok_or("document B absent")?.original_removed);
    Ok(())
}

#[test]
fn migration_v12_preserves_question_rows_and_restores_guards()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("state.sqlite3");
    let store = SqliteStore::open_or_create(&path)?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let course = Course::new(year.id, "Questions historiques", "questions-historiques")?;
    store.create_course(&course)?;
    let topic = Topic::new(course.id, "Calcul", "calcul", None, Vec::new(), None)?;
    store.create_topic(&topic)?;
    let material = Material::new(
        course.id,
        SourceKind::ProfessorMaterial,
        MediaKind::Pdf,
        "support.pdf",
        "courses/questions-historiques/materials/support.pdf",
        "e".repeat(64),
        128,
        serde_json::json!({}),
    )?;
    store.register_material(&material, None, None)?;
    let payload = QuestionPayload::new(
        QuestionType::SingleChoice,
        "Que faut-il calculer ?",
        vec![
            QuestionOption::new("a", "Une moyenne", true)?,
            QuestionOption::new("b", "Un écart", false)?,
        ],
        "La source précise le calcul attendu.",
        vec![topic.id],
        vec![QuestionEvidence::new(
            material.id,
            Some(3),
            None,
            None,
            Some("calcul attendu".to_owned()),
        )?],
    )?;
    let (question, version) = store.create_question_draft(course.id, &payload)?;
    drop(store);

    {
        let connection = rusqlite::Connection::open(&path)?;
        connection.pragma_update(None, "foreign_keys", "OFF")?;
        connection.execute_batch(
            "DROP TRIGGER trg_quiz_question_active_version_guard;
             DROP TRIGGER trg_quiz_question_type_immutable;
             CREATE TABLE quiz_questions_v11 (
               id TEXT PRIMARY KEY NOT NULL,
               course_id TEXT NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
               question_type TEXT NOT NULL CHECK (question_type IN ('single_choice', 'multi_select', 'true_false')),
               active_version_id TEXT,
               active_state TEXT NOT NULL DEFAULT 'draft',
               created_at TEXT NOT NULL
             );
             INSERT INTO quiz_questions_v11
               SELECT id,course_id,question_type,active_version_id,active_state,created_at
               FROM quiz_questions;
             DROP TABLE quiz_questions;
             ALTER TABLE quiz_questions_v11 RENAME TO quiz_questions;
             CREATE TABLE quiz_options_v11 (
               id TEXT PRIMARY KEY NOT NULL,
               question_version_id TEXT NOT NULL REFERENCES question_versions(id) ON DELETE CASCADE,
               option_key TEXT NOT NULL,
               text TEXT NOT NULL,
               is_correct INTEGER NOT NULL CHECK (is_correct IN (0, 1)),
               UNIQUE(question_version_id, option_key)
             );
             INSERT INTO quiz_options_v11
               SELECT id,question_version_id,option_key,text,is_correct
               FROM quiz_options;
             DROP TABLE quiz_options;
             ALTER TABLE quiz_options_v11 RENAME TO quiz_options;
             DROP INDEX idx_question_evidence_unique;
             ALTER TABLE question_evidence DROP COLUMN source_revision_id;
             ALTER TABLE question_evidence DROP COLUMN quote_or_excerpt;
             DROP TABLE import_entity_origins;
             DROP TABLE imported_packages;
             ALTER TABLE session_materials DROP COLUMN page_ranges;
             ALTER TABLE materials DROP COLUMN original_removed;
             ALTER TABLE materials DROP COLUMN sensitive;
             ALTER TABLE processing_runs DROP COLUMN output_size_bytes;
             ALTER TABLE processing_runs DROP COLUMN output_sha256;
             ALTER TABLE processing_runs DROP COLUMN input_manifest_size_bytes;
             ALTER TABLE processing_runs DROP COLUMN input_manifest_sha256;
             DROP TABLE topic_redirects;
             DELETE FROM schema_migrations WHERE version IN (12, 13, 14, 15, 16, 17, 18, 19);",
        )?;
        // Avant la migration 14, une preuve sans plage temporelle pouvait être
        // enregistrée deux fois : les NULL de la clé primaire sont distincts.
        connection.execute(
            "INSERT INTO question_evidence(question_id,material_id,page_number)
             SELECT question_id,material_id,page_number FROM question_evidence
             WHERE question_id=?1",
            rusqlite::params![question.id.to_string()],
        )?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
    }

    let migrated = SqliteStore::open_or_create(&path)?;
    assert_eq!(migrated.migration_version()?, 19);
    assert_eq!(migrated.foreign_key_violations()?, 0);
    assert_eq!(migrated.get_question(question.id)?.as_ref(), Some(&question));
    assert_eq!(migrated.get_question_version(version.id)?.as_ref(), Some(&version));
    let connection = rusqlite::Connection::open(&path)?;
    let option_count: i64 = connection.query_row(
        "SELECT COUNT(*) FROM quiz_options WHERE question_version_id=?1",
        rusqlite::params![version.id.to_string()],
        |row| row.get(0),
    )?;
    assert_eq!(option_count, 2);
    let evidence_count: i64 = connection.query_row(
        "SELECT COUNT(*) FROM question_evidence WHERE question_id=?1",
        rusqlite::params![question.id.to_string()],
        |row| row.get(0),
    )?;
    assert_eq!(evidence_count, 1, "la migration 14 supprime les preuves en double");
    let guard_count: i64 = connection.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='trigger' AND name IN (
           'trg_quiz_question_active_version_guard',
           'trg_quiz_question_type_immutable',
           'trg_quiz_option_insert_draft_only',
           'trg_quiz_option_update_immutable'
         )",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(guard_count, 4);
    Ok(())
}

#[test]
fn migration_runner_rejects_a_gapped_history_without_mutating_the_schema()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("gapped.sqlite3");
    {
        let connection = rusqlite::Connection::open(&path)?;
        connection.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY NOT NULL, applied_at TEXT NOT NULL);",
        )?;
        connection.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES (1, 'legacy')",
            [],
        )?;
        connection.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES (3, 'legacy')",
            [],
        )?;
    }

    let error = match SqliteStore::open_or_create(&path) {
        Ok(_) => return Err("un historique de migrations incomplet a été accepté".into()),
        Err(error) => error,
    };
    assert!(error.to_string().contains("version 2 attendue"));

    let connection = rusqlite::Connection::open(&path)?;
    let academic_schema_exists: i64 = connection.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'academic_years'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(academic_schema_exists, 0);
    let versions: Vec<i64> = {
        let mut statement =
            connection.prepare("SELECT version FROM schema_migrations ORDER BY version")?;
        statement.query_map([], |row| row.get(0))?.collect::<Result<Vec<_>, _>>()?
    };
    assert_eq!(versions, vec![1, 3]);
    Ok(())
}

#[test]
fn migration_runner_rejects_a_future_version_without_mutating_the_schema()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("future.sqlite3");
    {
        let connection = rusqlite::Connection::open(&path)?;
        connection.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY NOT NULL, applied_at TEXT NOT NULL);",
        )?;
        connection.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES (20, 'future')",
            [],
        )?;
    }

    let error = match SqliteStore::open_or_create(&path) {
        Ok(_) => return Err("une version de migration future a été acceptée".into()),
        Err(error) => error,
    };
    assert!(error.to_string().contains("ne prend en charge que jusqu'à 19"));

    let connection = rusqlite::Connection::open(&path)?;
    let academic_schema_exists: i64 = connection.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'academic_years'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(academic_schema_exists, 0);
    let versions: Vec<i64> = {
        let mut statement =
            connection.prepare("SELECT version FROM schema_migrations ORDER BY version")?;
        statement.query_map([], |row| row.get(0))?.collect::<Result<Vec<_>, _>>()?
    };
    assert_eq!(versions, vec![20]);
    Ok(())
}

#[test]
fn migration_v2_backfills_existing_material_titles() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("state.sqlite3");
    {
        let connection = rusqlite::Connection::open(&path)?;
        connection.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY NOT NULL, applied_at TEXT NOT NULL);",
        )?;
        connection.execute_batch(super::MIGRATION_1)?;
        connection.execute(
            "INSERT INTO schema_migrations(version,applied_at) VALUES (1,'2026-11-07T00:00:00Z')",
            [],
        )?;
        connection.execute_batch(super::MIGRATION_2)?;
        connection.execute(
            "INSERT INTO schema_migrations(version,applied_at) VALUES (2,'2026-11-07T00:00:00Z')",
            [],
        )?;
        connection.execute(
            "INSERT INTO academic_years(id,label,timezone,created_at)
             VALUES ('legacy-year','2026-2027','Africa/Porto-Novo','2026-11-07T00:00:00Z')",
            [],
        )?;
        connection.execute(
            "INSERT INTO courses(id,academic_year_id,name,slug,status,created_at,updated_at)
             VALUES ('legacy-course','legacy-year','Cours historique','cours-historique','active','2026-11-07T00:00:00Z','2026-11-07T00:00:00Z')",
            [],
        )?;
        connection.execute(
            "INSERT INTO materials(id,course_id,source_kind,media_kind,original_name,stored_path,sha256,size_bytes,metadata_json,created_at)
             VALUES ('legacy-material','legacy-course','personal_note','text','legacy-support.pdf','legacy/path.pdf',?1,0,'{}','2026-11-07T00:00:00Z')",
            ["a".repeat(64)],
        )?;
        connection.execute(
            "INSERT INTO search_documents(id,target_type,target_id,content,updated_at)
             VALUES ('material:legacy-material','material','legacy-material','Texte de régularisation','2026-11-07T00:00:00Z')",
            [],
        )?;
    }

    let store = SqliteStore::open_or_create(&path)?;
    assert_eq!(store.migration_version()?, 19);
    let hits = store.search_documents("regularisation", 10)?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].title, "legacy-support.pdf");
    Ok(())
}

#[test]
fn lab_report_migration_preserves_existing_materials_and_session_links()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("legacy.sqlite3");
    {
        let connection = rusqlite::Connection::open(&path)?;
        connection.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY NOT NULL, applied_at TEXT NOT NULL);",
        )?;
        connection.execute_batch(super::MIGRATION_1)?;
        connection.execute(
            "INSERT INTO schema_migrations(version,applied_at) VALUES (1,'2026-11-07T00:00:00Z')",
            [],
        )?;
        connection.execute_batch(super::MIGRATION_2)?;
        connection.execute(
            "INSERT INTO schema_migrations(version,applied_at) VALUES (2,'2026-11-07T00:00:00Z')",
            [],
        )?;
        connection.execute(
            "INSERT INTO academic_years(id,label,timezone,created_at)
             VALUES ('legacy-year','2026-2027','UTC','2026-11-07T00:00:00Z')",
            [],
        )?;
        connection.execute(
            "INSERT INTO courses(id,academic_year_id,name,slug,created_at,updated_at)
             VALUES ('legacy-course','legacy-year','TP','tp','2026-11-07T00:00:00Z','2026-11-07T00:00:00Z')",
            [],
        )?;
        connection.execute(
            "INSERT INTO sessions(id,course_id,session_date,title,created_at,updated_at)
             VALUES ('legacy-session','legacy-course','2026-11-07','Séance historique','2026-11-07T00:00:00Z','2026-11-07T00:00:00Z')",
            [],
        )?;
        connection.execute(
            "INSERT INTO materials(id,course_id,source_kind,media_kind,original_name,stored_path,sha256,size_bytes,metadata_json,created_at)
             VALUES ('legacy-material','legacy-course','exercise','text','énoncé.txt','legacy/enonce.txt',?1,12,'{}','2026-11-07T00:00:00Z')",
            ["b".repeat(64)],
        )?;
        connection.execute(
            "INSERT INTO session_materials(session_id,material_id,linked_at)
             VALUES ('legacy-session','legacy-material','2026-11-07T00:00:00Z')",
            [],
        )?;
    }

    let store = SqliteStore::open_or_create(&path)?;
    assert_eq!(store.migration_version()?, 19);
    assert_eq!(store.foreign_key_violations()?, 0);
    let connection = store.lock_store().map_err(std::io::Error::other)?;
    let (source_kind, original_name): (String, String) = connection.query_row(
        "SELECT source_kind, original_name FROM materials WHERE id='legacy-material'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let linked_material: String = connection.query_row(
        "SELECT material_id FROM session_materials WHERE session_id='legacy-session'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(source_kind, "exercise");
    assert_eq!(original_name, "énoncé.txt");
    assert_eq!(linked_material, "legacy-material");
    Ok(())
}

#[test]
fn migration_v9_rolls_back_when_existing_materials_have_broken_foreign_keys()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("orphaned-material.sqlite3");
    let connection = rusqlite::Connection::open(&path)?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    connection.execute_batch(
        "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY NOT NULL, applied_at TEXT NOT NULL);",
    )?;

    let legacy_migrations = [
        include_str!("../../migrations/0001_foundation.sql"),
        include_str!("../../migrations/0002_search_index.sql"),
        include_str!("../../migrations/0003_search_document_titles.sql"),
        include_str!("../../migrations/0004_processing_job_attempts.sql"),
        include_str!("../../migrations/0005_topic_suggestion_review.sql"),
        include_str!("../../migrations/0006_review_iterations.sql"),
        include_str!("../../migrations/0007_question_version_integrity.sql"),
        include_str!("../../migrations/0008_quiz_attempt_persistence.sql"),
    ];
    for (index, migration) in legacy_migrations.iter().enumerate() {
        let version = i64::try_from(index + 1)?;
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(migration)?;
        transaction.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES (?1, 'legacy')",
            [version],
        )?;
        transaction.commit()?;
    }

    // Simulate a legacy database whose material row predates reliable FK
    // enforcement. Migration 9 must detect it and leave the old schema intact.
    connection.pragma_update(None, "foreign_keys", "OFF")?;
    connection.execute(
        "INSERT INTO materials(id, course_id, source_kind, media_kind, original_name, stored_path, sha256, size_bytes, metadata_json, created_at)
         VALUES ('orphan-material', 'missing-course', 'personal_note', 'pdf', 'orphan.pdf', 'orphan.pdf', ?1, 1, '{}', 'legacy')",
        ["a".repeat(64)],
    )?;
    connection.pragma_update(None, "foreign_keys", "ON")?;

    let migration_result = super::migrations::migrate(&connection);
    assert!(migration_result.is_err());

    let foreign_keys_enabled: i64 =
        connection.query_row("PRAGMA foreign_keys", [], |row| row.get(0))?;
    assert_eq!(foreign_keys_enabled, 1);
    let latest_version: i64 =
        connection.query_row("SELECT MAX(version) FROM schema_migrations", [], |row| row.get(0))?;
    assert_eq!(latest_version, 8);
    let replacement_table_exists: i64 = connection.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'materials_replacement'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(replacement_table_exists, 0);
    let original_material_count: i64 =
        connection.query_row("SELECT COUNT(*) FROM materials", [], |row| row.get(0))?;
    assert_eq!(original_material_count, 1);
    let original_material_schema: String = connection.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'materials'",
        [],
        |row| row.get(0),
    )?;
    assert!(!original_material_schema.contains("lab_report"));
    Ok(())
}

#[test]
fn search_is_accent_insensitive_safe_and_updates_documents()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let id = "01a1b4db-686b-7070-bbb2-b163fd385b85";
    store.index_document(
        "material",
        id,
        "Notes de régularisation",
        "Régularisation L2 pénalise les coefficients du modèle.",
    )?;

    let hits = store.search_documents("REGULARISATION L2", 10)?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, id);
    assert_eq!(hits[0].title, "Notes de régularisation");
    assert!(hits[0].snippet.contains("[Régularisation]"));

    store.index_document(
        "material",
        id,
        "Notes mises à jour",
        "Validation croisée et surapprentissage.",
    )?;
    assert!(store.search_documents("regularisation", 10)?.is_empty());
    let updated_hits = store.search_documents("validation", 10)?;
    assert_eq!(updated_hits.len(), 1);
    assert_eq!(updated_hits[0].title, "Notes mises à jour");
    assert_eq!(store.rebuild_search_index()?, 1);
    assert_eq!(store.search_documents("surapprentissage", 10)?.len(), 1);
    assert!(store.search_documents("!!! ???", 10).is_err());
    Ok(())
}

#[test]
fn full_text_search_folds_ligatures_and_barred_letters() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    store.index_document(
        "material",
        "ligatures",
        "Notes",
        "Le cœur de l'œuvre. Straße. Łódź. København. naïve façade",
    )?;
    for query in [
        "cœur",
        "coeur",
        "œuvre",
        "oeuvre",
        "Straße",
        "strasse",
        "København",
        "kobenhavn",
        "lodz",
        "łódź",
        "naive",
        "naïve",
        "facade",
    ] {
        assert_eq!(store.search_documents(query, 10)?.len(), 1, "requête : {query}");
    }
    let hits = store.search_documents("coeur", 10)?;
    assert!(!hits[0].snippet.contains('\u{1e}'));
    // L'extrait vient du texte d'origine, pas des mots repliés ajoutés par l'index.
    assert!(hits[0].snippet.contains("[cœur]"), "extrait : {}", hits[0].snippet);
    assert!(!hits[0].snippet.contains("strasse"), "extrait : {}", hits[0].snippet);
    // Un index ancien, sans mots repliés, est complété par la reconstruction.
    {
        let connection = store.lock_store().map_err(|error| error.to_string())?;
        connection.execute("UPDATE search_documents SET content='Le cœur de l''œuvre'", [])?;
    }
    assert!(store.search_documents("coeur", 10)?.is_empty());
    assert_eq!(store.rebuild_search_index()?, 1);
    assert_eq!(store.search_documents("coeur", 10)?.len(), 1);
    Ok(())
}

#[test]
fn control_separator_in_indexed_text_survives_a_rebuild() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    store.index_document("material", "ctl", "Notes", "avant\n\u{1e}\napres cœur")?;
    assert_eq!(store.rebuild_search_index()?, 1);
    assert_eq!(store.search_documents("apres", 10)?.len(), 1);
    Ok(())
}

#[test]
fn migration_v1_rebuilds_existing_search_documents() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("state.sqlite3");
    {
        let connection = rusqlite::Connection::open(&path)?;
        connection.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY NOT NULL, applied_at TEXT NOT NULL);",
        )?;
        connection.execute_batch(super::MIGRATION_1)?;
        connection.execute(
            "INSERT INTO schema_migrations(version,applied_at) VALUES (1,'2026-11-07T00:00:00Z')",
            [],
        )?;
        connection.execute(
            "INSERT INTO search_documents(id,target_type,target_id,content,updated_at)
             VALUES ('material:legacy','material','legacy-id','Réseaux distribués et régularisation','2026-11-07T00:00:00Z')",
            [],
        )?;
    }
    let store = SqliteStore::open_or_create(&path)?;
    assert_eq!(store.migration_version()?, 19);
    assert_eq!(store.search_documents("reseaux regularisation", 10)?.len(), 1);
    Ok(())
}

#[test]
fn academic_entities_and_current_context_round_trip() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    store.set_active_year(year.id)?;
    assert_eq!(store.current_context()?.academic_year_id, Some(year.id));
    let mut course =
        Course::new(year.id, "Apprentissage automatique", "apprentissage-automatique")?;
    course.set_transcription_profile(CourseTranscriptionProfile {
        language: Some("fr".to_owned()),
        initial_prompt: Some("Cours de machine learning".to_owned()),
        lexicon_terms: vec!["backpropagation".to_owned(), "gradient descent".to_owned()],
    })?;
    store.create_course(&course)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 6)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session = Session::new(course.id, date, None)?;
    store.create_session(&session)?;
    store.set_current_session(session.id)?;
    store.record_selection(SelectedReference::Session(session.id))?;
    assert_eq!(store.active_year()?.map(|item| item.id), Some(year.id));
    let stored_course = store.get_course(course.id)?.ok_or("cours absent après relecture")?;
    assert_eq!(stored_course.name, course.name);
    assert_eq!(stored_course.transcription_profile, course.transcription_profile);
    assert_eq!(store.get_session(session.id)?.map(|item| item.title), Some(session.title));
    assert_eq!(store.current_context()?.session_id, Some(session.id));
    assert_eq!(store.recent_selections(1)?, vec![SelectedReference::Session(session.id)]);
    Ok(())
}

#[test]
fn selecting_course_or_session_also_activates_its_academic_year()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let first_year = AcademicYear::new("2025-2026", None, None, "Africa/Porto-Novo")?;
    let second_year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&first_year)?;
    store.create_year(&second_year)?;
    store.set_active_year(first_year.id)?;

    let course = Course::new(second_year.id, "Réseaux", "reseaux")?;
    store.create_course(&course)?;
    store.set_current_course(course.id)?;
    assert_eq!(store.active_year()?.map(|year| year.id), Some(second_year.id));
    assert_eq!(store.current_context()?.academic_year_id, Some(second_year.id));

    let date = NaiveDate::from_ymd_opt(2026, 11, 11)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session = Session::new(course.id, date, None)?;
    store.create_session(&session)?;
    store.set_active_year(first_year.id)?;
    store.set_current_session(session.id)?;
    assert_eq!(store.active_year()?.map(|year| year.id), Some(second_year.id));
    assert_eq!(store.current_context()?.session_id, Some(session.id));
    Ok(())
}

#[test]
fn clearing_current_context_keeps_recent_selection_history()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    store.set_active_year(year.id)?;
    let course = Course::new(year.id, "Réseaux", "reseaux")?;
    store.create_course(&course)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 11)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session = Session::new(course.id, date, None)?;
    store.create_session(&session)?;
    store.set_current_session(session.id)?;
    store.record_selection(SelectedReference::Session(session.id))?;

    store.clear_current_context()?;

    assert_eq!(store.current_context()?, CurrentContext::default());
    assert_eq!(store.recent_selections(1)?, vec![SelectedReference::Session(session.id)]);
    Ok(())
}

#[test]
fn material_registration_deduplicates_and_links_many_to_many()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let course = Course::new(year.id, "Réseaux", "reseaux")?;
    store.create_course(&course)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 7)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let first_session = Session::new(course.id, date, None)?;
    let second_session = Session::new(course.id, date, Some("Deuxième séance".to_owned()))?;
    store.create_session(&first_session)?;
    store.create_session(&second_session)?;

    let material = Material::new(
        course.id,
        SourceKind::ProfessorMaterial,
        MediaKind::Pdf,
        "support.pdf",
        "academic-years/2026-2027/courses/reseaux/materials/id/original.pdf",
        "a".repeat(64),
        12,
        serde_json::json!({"detected_mime_type":"application/pdf"}),
    )?;
    let first = store.register_material(&material, Some(first_session.id), None)?;
    assert!(first.created);
    assert!(first.session_linked);
    assert_eq!(store.list_session_materials(first_session.id)?.len(), 1);

    let duplicate = Material::new(
        course.id,
        SourceKind::Other,
        MediaKind::Other,
        "renamed.bin",
        "academic-years/2026-2027/courses/reseaux/materials/another/original.bin",
        "a".repeat(64),
        12,
        serde_json::json!({}),
    )?;
    let second = store.register_material(&duplicate, Some(second_session.id), None)?;
    assert!(!second.created);
    assert!(second.session_linked);
    assert_eq!(second.material.id, material.id);
    assert_eq!(store.list_materials(Some(course.id))?.len(), 1);
    assert_eq!(store.list_session_materials(second_session.id)?.len(), 1);
    assert_eq!(
        store.link_material_to_sessions(material.id, &[second_session.id], None)?,
        nemo_core::MaterialLinkChanges::default()
    );

    // Portion de pages : posée, inchangée sans --pages, remplacée, puis levée par `all`.
    assert!(store.list_session_material_page_ranges(second_session.id)?.is_empty());
    let pages = "12-20,3".parse::<nemo_domain::PageSelection>()?;
    let changes =
        store.link_material_to_sessions(material.id, &[second_session.id], Some(&pages))?;
    assert_eq!(changes.pages_updated, 1);
    let ranges = store.list_session_material_page_ranges(second_session.id)?;
    assert_eq!(ranges.len(), 1);
    assert_eq!((ranges[0].0, ranges[0].1.to_string()), (material.id, "3,12-20".to_owned()));
    let again = store.link_material_to_sessions(material.id, &[second_session.id], Some(&pages))?;
    assert_eq!(again, nemo_core::MaterialLinkChanges::default());
    store.link_material_to_sessions(material.id, &[second_session.id], None)?;
    assert_eq!(store.list_session_material_page_ranges(second_session.id)?.len(), 1);
    let whole = nemo_domain::PageSelection::All;
    store.link_material_to_sessions(material.id, &[second_session.id], Some(&whole))?;
    assert!(store.list_session_material_page_ranges(second_session.id)?.is_empty());
    // La portion de la séance 1 n'est jamais touchée par les liens de la séance 2.
    assert!(store.list_session_material_page_ranges(first_session.id)?.is_empty());

    store.unlink_material_from_session(material.id, first_session.id)?;
    assert!(store.list_session_materials(first_session.id)?.is_empty());
    assert_eq!(store.integrity_check()?, "ok");
    assert_eq!(store.foreign_key_violations()?, 0);
    Ok(())
}

#[test]
fn archived_material_is_hidden_but_can_be_reactivated_with_the_same_identity()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let course = Course::new(year.id, "Réseaux", "reseaux")?;
    store.create_course(&course)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 26)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session = Session::new(course.id, date, None)?;
    store.create_session(&session)?;

    let original = Material::new(
        course.id,
        SourceKind::ProfessorMaterial,
        MediaKind::Pdf,
        "support.pdf",
        "academic-years/2026-2027/courses/reseaux/materials/stable-id/original.pdf",
        "c".repeat(64),
        42,
        serde_json::json!({"source":"fixture"}),
    )?;
    let registered = store.register_material(&original, Some(session.id), None)?;
    assert!(registered.created);
    assert_eq!(store.list_materials(Some(course.id))?.len(), 1);
    assert_eq!(store.list_session_materials(session.id)?.len(), 1);

    let archived_at = chrono::Utc::now();
    assert!(store.archive_material(original.id, &archived_at)?);
    assert!(store.list_materials(Some(course.id))?.is_empty());
    assert!(store.list_session_materials(session.id)?.is_empty());
    let archived_by_course = store.list_archived_materials(Some(course.id), None)?;
    assert_eq!(archived_by_course.len(), 1);
    assert_eq!(archived_by_course[0].id, original.id);
    assert_eq!(archived_by_course[0].archived_at, Some(archived_at));
    let archived_by_session = store.list_archived_materials(None, Some(session.id))?;
    assert_eq!(archived_by_session.len(), 1);
    assert!(store.list_archived_materials(None, Some(SessionId::new()))?.is_empty());
    assert!(store.get_material(original.id)?.is_none());
    let session_link_count: i64 = {
        let connection = store.lock_store().map_err(std::io::Error::other)?;
        connection.query_row(
            "SELECT COUNT(*) FROM session_materials WHERE session_id=?1 AND material_id=?2",
            rusqlite::params![session.id.to_string(), original.id.to_string()],
            |row| row.get(0),
        )?
    };
    assert_eq!(session_link_count, 1, "le lien de séance constitue une provenance historique");
    assert_eq!(store.get_session(session.id)?.ok_or("séance absente")?.status, SessionStatus::New);

    let archived = store
        .find_material_by_hash(course.id, &original.sha256)?
        .ok_or("la ressource archivée doit rester résoluble par empreinte")?;
    assert_eq!(archived.id, original.id);
    assert_eq!(archived.archived_at, Some(archived_at));

    let mut reimported = Material::new_with_id(
        original.id,
        course.id,
        SourceKind::ProfessorMaterial,
        MediaKind::Pdf,
        "support-restaure.pdf",
        "academic-years/2026-2027/courses/reseaux/materials/stable-id/restored.pdf",
        original.sha256.clone(),
        42,
        serde_json::json!({"source":"reimport"}),
    )?;
    reimported.created_at = original.created_at;
    let restored = store.register_material(&reimported, Some(session.id), None)?;
    assert!(restored.created, "une ressource archivée réactivée redevient une entrée active");
    assert_eq!(restored.material.id, original.id);
    assert!(restored.material.archived_at.is_none());
    assert_eq!(restored.material.created_at, original.created_at);
    assert_eq!(restored.material.stored_path, reimported.stored_path);
    assert_eq!(store.list_materials(Some(course.id))?.len(), 1);
    assert_eq!(store.list_session_materials(session.id)?.len(), 1);
    assert_eq!(
        store.get_session(session.id)?.ok_or("séance absente")?.status,
        SessionStatus::SourcesAdded,
        "la réactivation restaure le statut de la séance liée",
    );
    assert_eq!(store.integrity_check()?, "ok");
    assert_eq!(store.foreign_key_violations()?, 0);
    Ok(())
}

#[test]
fn archive_material_rejects_resources_with_queued_or_running_jobs()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let course = Course::new(year.id, "Réseaux", "reseaux")?;
    store.create_course(&course)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 26)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session = Session::new(course.id, date, None)?;
    store.create_session(&session)?;
    let material = Material::new(
        course.id,
        SourceKind::ProfessorMaterial,
        MediaKind::Pdf,
        "support.pdf",
        "academic-years/2026-2027/courses/reseaux/materials/active-job/original.pdf",
        "e".repeat(64),
        42,
        serde_json::json!({}),
    )?;
    store.register_material(&material, Some(session.id), None)?;

    let job = ProcessingJob::with_max_attempts(
        ProcessingTarget::Material(material.id),
        ProcessingJobType::Extraction,
        3,
    )?;
    store.create_processing_job(&job)?;

    let error = store.archive_material(material.id, &Utc::now());
    assert!(error.is_err(), "une ressource avec un job en attente ne doit pas être archivée");
    assert!(store.get_material(material.id)?.is_some());
    assert_eq!(store.list_materials(Some(course.id))?.len(), 1);
    assert_eq!(store.get_processing_job(job.id)?.as_ref(), Some(&job));
    let mut cancelled_job = job.clone();
    cancelled_job.mark_cancelled()?;
    store.persist_processing_job(&cancelled_job, JobState::Queued, None)?;

    let mut session_job = ProcessingJob::with_max_attempts(
        ProcessingTarget::Session(session.id),
        ProcessingJobType::Digest,
        3,
    )?;
    store.create_processing_job(&session_job)?;
    let mut session_run = session_job.start_attempt(run_metadata()?)?;
    store.start_processing_attempt(&session_job, &session_run)?;
    assert!(
        store.archive_material(material.id, &Utc::now()).is_err(),
        "une ressource ne doit pas être retirée pendant un traitement de sa séance"
    );
    let failure = ProcessingFailure::new("test_cancelled", "fin du scénario de test")?;
    session_job.mark_failed(failure.clone())?;
    session_run.mark_failed(failure)?;
    store.persist_processing_job(&session_job, JobState::Running, Some(&session_run))?;

    store.archive_material(material.id, &Utc::now())?;
    assert_eq!(store.get_session(session.id)?.ok_or("séance absente")?.status, SessionStatus::New);
    let another_job = ProcessingJob::with_max_attempts(
        ProcessingTarget::Material(material.id),
        ProcessingJobType::Extraction,
        3,
    )?;
    assert!(
        store.create_processing_job(&another_job).is_err(),
        "un job ne doit pas pouvoir être créé après le retrait de sa ressource"
    );
    Ok(())
}

#[test]
fn batch_link_is_atomic_when_a_later_session_is_invalid() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let course_a = Course::new(year.id, "Analyse", "analyse")?;
    let course_b = Course::new(year.id, "Statistiques", "statistiques")?;
    store.create_course(&course_a)?;
    store.create_course(&course_b)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 7)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let valid_session = Session::new(course_a.id, date, None)?;
    let invalid_session = Session::new(course_b.id, date, None)?;
    store.create_session(&valid_session)?;
    store.create_session(&invalid_session)?;
    let material = Material::new(
        course_a.id,
        SourceKind::PersonalNote,
        MediaKind::Text,
        "notes.txt",
        "academic-years/2026-2027/courses/analyse/materials/id/original.txt",
        "c".repeat(64),
        5,
        serde_json::json!({}),
    )?;
    store.register_material(&material, None, None)?;

    let result =
        store.link_material_to_sessions(material.id, &[valid_session.id, invalid_session.id], None);
    assert!(matches!(result, Err(nemo_core::CoreError::Conflict(_))));
    assert!(store.list_session_materials(valid_session.id)?.is_empty());
    assert!(store.list_session_materials(invalid_session.id)?.is_empty());
    Ok(())
}

#[test]
fn archived_course_cannot_receive_new_material_links() -> Result<(), Box<dyn std::error::Error>> {
    use nemo_domain::CourseStatus;

    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let mut course = Course::new(year.id, "Analyse", "analyse")?;
    store.create_course(&course)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 7)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session = Session::new(course.id, date, None)?;
    store.create_session(&session)?;
    let material = Material::new(
        course.id,
        SourceKind::PersonalNote,
        MediaKind::Text,
        "notes.txt",
        "academic-years/2026-2027/courses/analyse/materials/id/original.txt",
        "d".repeat(64),
        5,
        serde_json::json!({}),
    )?;
    store.register_material(&material, None, None)?;
    course.status = CourseStatus::Archived;
    store.update_course(&course)?;

    let result = store.link_material_to_sessions(material.id, &[session.id], None);
    assert!(matches!(result, Err(nemo_core::CoreError::Conflict(_))));
    assert!(store.list_session_materials(session.id)?.is_empty());
    Ok(())
}

#[test]
fn material_cannot_be_linked_to_a_session_from_another_course()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let course_a = Course::new(year.id, "Analyse", "analyse")?;
    let course_b = Course::new(year.id, "Statistiques", "statistiques")?;
    store.create_course(&course_a)?;
    store.create_course(&course_b)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 7)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session_b = Session::new(course_b.id, date, None)?;
    store.create_session(&session_b)?;
    let material = Material::new(
        course_a.id,
        SourceKind::PersonalNote,
        MediaKind::Text,
        "notes.txt",
        "academic-years/2026-2027/courses/analyse/materials/id/original.txt",
        "b".repeat(64),
        5,
        serde_json::json!({}),
    )?;
    let result = store.register_material(&material, Some(session_b.id), None);
    assert!(matches!(result, Err(nemo_core::CoreError::Conflict(_))));
    assert!(store.list_materials(Some(course_a.id))?.is_empty());
    Ok(())
}

#[test]
fn a_valid_topic_suggestion_run_may_carry_no_suggestion() -> Result<(), Box<dyn std::error::Error>>
{
    // Le modèle peut conclure qu'aucun rattachement n'est assez pertinent : le run est
    // enregistré « valid » sans suggestion. Un run invalide, lui, n'en porte jamais.
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let run_id = uuid::Uuid::now_v7().to_string();
    let created_at = chrono::Utc::now().to_rfc3339();
    let persisted = store.create_topic_suggestion_run(
        &run_id,
        "openai_compatible",
        "test-model",
        ".nemo/assistance/topic-suggestions/input.json",
        Some(".nemo/assistance/topic-suggestions/suggestions.json"),
        "valid",
        &created_at,
        &[],
    )?;
    assert!(persisted.is_empty());
    let connection =
        store.lock_store().map_err(|_| std::io::Error::other("SQLite lock poisoned"))?;
    let count: i64 = connection.query_row(
        "SELECT COUNT(*) FROM assistance_runs WHERE id=?1 AND validation_state='valid'",
        rusqlite::params![run_id],
        |row| row.get(0),
    )?;
    assert_eq!(count, 1);
    Ok(())
}

#[test]
fn topic_suggestion_acceptance_is_atomic_and_preserves_manual_association()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let course = Course::new(year.id, "Apprentissage automatique", "apprentissage-automatique")?;
    store.create_course(&course)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 13)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session = Session::new(course.id, date, None)?;
    let other_session = Session::new(course.id, date, Some("Autre séance".to_owned()))?;
    store.create_session(&session)?;
    store.create_session(&other_session)?;
    let material = Material::new(
        course.id,
        SourceKind::ProfessorMaterial,
        MediaKind::Text,
        "support.txt",
        "academic-years/2026-2027/courses/ml/materials/support/original.txt",
        "f".repeat(64),
        48,
        serde_json::json!({}),
    )?;
    store.register_material(&material, Some(session.id), None)?;
    let topic = Topic::new(course.id, "Régularisation", "regularisation", None, Vec::new(), None)?;
    store.create_topic(&topic)?;

    let run_id = uuid::Uuid::now_v7().to_string();
    let created_at = chrono::Utc::now().to_rfc3339();
    let suggestion = TopicSuggestion::new(
        session.id,
        Some(topic.id),
        None,
        0.94,
        vec![TopicSuggestionEvidence {
            resource_id: material.id.to_string(),
            session_id: Some(session.id.to_string()),
            page_number: None,
            start_ms: None,
            end_ms: None,
            quote_or_excerpt: Some("régularisation L2".to_owned()),
        }],
        "La source décrit explicitement cette notion.",
        run_id.clone(),
    )?;
    store.create_topic_suggestion_run(
        &run_id,
        "openai_compatible",
        "test-model",
        ".nemo/assistance/topic-suggestions/input.json",
        Some(".nemo/assistance/topic-suggestions/suggestions.json"),
        "valid",
        &created_at,
        std::slice::from_ref(&suggestion),
    )?;
    assert_eq!(
        store.list_topic_suggestions(Some(course.id), Some(TopicSuggestionState::Pending))?.len(),
        1
    );

    // L'association manuelle est créée avant la décision assistant. L'acceptation ne doit
    // ni changer sa provenance ni injecter le score de confiance IA.
    store.attach_topic_to_session(topic.id, session.id)?;
    let accepted = store.accept_topic_suggestion(suggestion.id, None)?;
    assert_eq!(accepted.state, TopicSuggestionState::Accepted);
    assert_eq!(accepted.suggested_topic_id, Some(topic.id));
    assert!(store.accept_topic_suggestion(suggestion.id, None).is_err());
    let connection =
        store.lock_store().map_err(|_| std::io::Error::other("SQLite lock poisoned"))?;
    let (origin, confidence): (String, Option<f64>) = connection.query_row(
        "SELECT origin,confidence FROM session_topics WHERE session_id=?1 AND topic_id=?2",
        rusqlite::params![session.id.to_string(), topic.id.to_string()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    assert_eq!(origin, "manual");
    assert_eq!(confidence, None);
    drop(connection);

    let invalid_run_id = uuid::Uuid::now_v7().to_string();
    let mut invalid = TopicSuggestion::new(
        session.id,
        Some(topic.id),
        None,
        0.7,
        vec![TopicSuggestionEvidence {
            resource_id: material.id.to_string(),
            session_id: None,
            page_number: None,
            start_ms: None,
            end_ms: None,
            quote_or_excerpt: Some("citation".to_owned()),
        }],
        "Preuve volontairement incohérente.",
        invalid_run_id.clone(),
    )?;
    // Simule un appel direct au port qui contourne le constructeur métier.
    invalid.evidence[0].session_id = Some(other_session.id.to_string());
    assert!(
        store
            .create_topic_suggestion_run(
                &invalid_run_id,
                "openai_compatible",
                "test-model",
                ".nemo/assistance/topic-suggestions/invalid/input.json",
                None,
                "valid",
                &created_at,
                &[invalid],
            )
            .is_err()
    );
    let connection =
        store.lock_store().map_err(|_| std::io::Error::other("SQLite lock poisoned"))?;
    let failed_run_count: i64 = connection.query_row(
        "SELECT COUNT(*) FROM assistance_runs WHERE id=?1",
        rusqlite::params![invalid_run_id],
        |row| row.get(0),
    )?;
    assert_eq!(failed_run_count, 0);
    drop(connection);
    assert_eq!(store.integrity_check()?, "ok");
    assert_eq!(store.foreign_key_violations()?, 0);
    Ok(())
}

#[test]
fn topics_round_trip_associations_relations_and_merge_atomically()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let course = Course::new(year.id, "Apprentissage automatique", "apprentissage-automatique")?;
    store.create_course(&course)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 13)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session = Session::new(course.id, date, None)?;
    store.create_session(&session)?;
    let second_session = Session::new(course.id, date, None)?;
    store.create_session(&second_session)?;
    let material = Material::new(
        course.id,
        SourceKind::PersonalNote,
        MediaKind::Text,
        "notes.txt",
        "academic-years/2026-2027/courses/ml/materials/notes/original.txt",
        "e".repeat(64),
        12,
        serde_json::json!({}),
    )?;
    store.register_material(&material, None, None)?;

    let root = Topic::new(
        course.id,
        "Régularisation",
        "regularisation",
        None,
        vec!["penalty".to_owned()],
        None,
    )?;
    let child = Topic::new(
        course.id,
        "Régularisation L2",
        "regularisation-l2",
        Some(root.id),
        Vec::new(),
        None,
    )?;
    let sibling = Topic::new(course.id, "Validation", "validation", None, Vec::new(), None)?;
    store.create_topic(&root)?;
    store.create_topic(&child)?;
    store.create_topic(&sibling)?;
    assert_eq!(store.list_topics(course.id)?.len(), 3);
    assert_eq!(store.get_topic(root.id)?, Some(root.clone()));
    let alias_collision =
        Topic::new(course.id, "Pénalité", "penalite", None, vec!["PENALTY".to_owned()], None)?;
    assert!(store.create_topic(&alias_collision).is_err());

    {
        let connection =
            store.lock_store().map_err(|_| std::io::Error::other("SQLite lock poisoned"))?;
        connection.execute(
            "INSERT INTO session_topics(session_id,topic_id,origin,confidence) VALUES (?1,?2,'assistant',0.72)",
            rusqlite::params![session.id.to_string(), root.id.to_string()],
        )?;
        connection.execute(
            "INSERT INTO material_topics(material_id,topic_id,origin,confidence) VALUES (?1,?2,'assistant',0.68)",
            rusqlite::params![material.id.to_string(), root.id.to_string()],
        )?;
        // L'autre sens de fusion doit également préserver une association manuelle
        // déjà présente sur la cible, sans lui attribuer la confiance IA de la source.
        connection.execute(
            "INSERT INTO session_topics(session_id,topic_id,origin,confidence) VALUES (?1,?2,'manual',NULL)",
            rusqlite::params![second_session.id.to_string(), root.id.to_string()],
        )?;
        connection.execute(
            "INSERT INTO session_topics(session_id,topic_id,origin,confidence) VALUES (?1,?2,'assistant',0.91)",
            rusqlite::params![second_session.id.to_string(), child.id.to_string()],
        )?;
    }
    store.attach_topic_to_session(child.id, session.id)?;
    store.attach_topic_to_material(child.id, material.id)?;
    let relation = TopicRelation::new(
        child.id,
        sibling.id,
        TopicRelationKind::RelatedTo,
        TopicRelationOrigin::Manual,
        None,
    )?;
    store.create_topic_relation(&relation)?;
    assert!(store.create_topic_relation(&relation).is_err());
    // Retirer une relation : une seule fois, et seulement dans le bon sens.
    assert!(
        store.delete_topic_relation(sibling.id, child.id, TopicRelationKind::RelatedTo).is_err()
    );
    store.delete_topic_relation(child.id, sibling.id, TopicRelationKind::RelatedTo)?;
    assert!(store.list_topic_relations(child.id)?.is_empty());
    assert!(
        store.delete_topic_relation(child.id, sibling.id, TopicRelationKind::RelatedTo).is_err()
    );
    store.create_topic_relation(&relation)?;
    {
        let connection =
            store.lock_store().map_err(|_| std::io::Error::other("SQLite lock poisoned"))?;
        let assistant_relation_id = nemo_domain::TopicRelationId::new().to_string();
        connection.execute(
            "INSERT INTO topic_relations(id,source_topic_id,target_topic_id,relation_kind,origin,confidence,approved_at)
             VALUES (?1,?2,?3,'related_to','assistant',0.81,NULL)",
            rusqlite::params![assistant_relation_id, root.id.to_string(), sibling.id.to_string()],
        )?;
        connection.execute(
            "INSERT INTO quiz_questions(id,course_id,question_type,created_at) VALUES ('question-1',?1,'single_choice','now')",
            rusqlite::params![course.id.to_string()],
        )?;
        connection.execute(
            "INSERT INTO question_topics(question_id,topic_id) VALUES ('question-1',?1)",
            rusqlite::params![child.id.to_string()],
        )?;
        connection.execute(
            "INSERT INTO tag_suggestions(id,target_type,target_id,suggested_label,canonical_topic_id,confidence,created_at)
             VALUES ('suggestion-1','material',?1,'Ridge',?2,0.76,'now')",
            rusqlite::params![material.id.to_string(), child.id.to_string()],
        )?;
    }
    assert_eq!(store.list_topic_relations(child.id)?.len(), 1);

    let merged = store.merge_topics(child.id, root.id)?;
    assert_eq!(merged.id, root.id);
    assert!(merged.aliases.iter().any(|alias| alias == "Régularisation L2"));
    assert!(store.get_topic(child.id)?.is_none());
    assert_eq!(store.list_topics(course.id)?.len(), 2);
    let redirected_relations = store.list_topic_relations(root.id)?;
    assert_eq!(redirected_relations.len(), 1);
    assert_eq!(redirected_relations[0].source_topic_id, root.id);
    assert_eq!(redirected_relations[0].origin, TopicRelationOrigin::Manual);

    let connection =
        store.lock_store().map_err(|_| std::io::Error::other("SQLite lock poisoned"))?;
    let session_links: i64 = connection.query_row(
        "SELECT COUNT(*) FROM session_topics WHERE session_id=?1 AND topic_id=?2",
        rusqlite::params![session.id.to_string(), root.id.to_string()],
        |row| row.get(0),
    )?;
    let material_links: i64 = connection.query_row(
        "SELECT COUNT(*) FROM material_topics WHERE material_id=?1 AND topic_id=?2",
        rusqlite::params![material.id.to_string(), root.id.to_string()],
        |row| row.get(0),
    )?;
    assert_eq!(session_links, 1);
    assert_eq!(material_links, 1);
    let session_origin: String = connection.query_row(
        "SELECT origin FROM session_topics WHERE session_id=?1 AND topic_id=?2",
        rusqlite::params![session.id.to_string(), root.id.to_string()],
        |row| row.get(0),
    )?;
    let material_origin: String = connection.query_row(
        "SELECT origin FROM material_topics WHERE material_id=?1 AND topic_id=?2",
        rusqlite::params![material.id.to_string(), root.id.to_string()],
        |row| row.get(0),
    )?;
    let question_topic: String = connection.query_row(
        "SELECT topic_id FROM question_topics WHERE question_id='question-1'",
        [],
        |row| row.get(0),
    )?;
    let suggestion_topic: String = connection.query_row(
        "SELECT canonical_topic_id FROM tag_suggestions WHERE id='suggestion-1'",
        [],
        |row| row.get(0),
    )?;
    let (second_session_origin, second_session_confidence): (String, Option<f64>) = connection
        .query_row(
            "SELECT origin,confidence FROM session_topics WHERE session_id=?1 AND topic_id=?2",
            rusqlite::params![second_session.id.to_string(), root.id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
    assert_eq!(session_origin, "manual");
    assert_eq!(material_origin, "manual");
    assert_eq!(second_session_origin, "manual");
    assert_eq!(second_session_confidence, None);
    assert_eq!(question_topic, root.id.to_string());
    assert_eq!(suggestion_topic, root.id.to_string());
    Ok(())
}

#[test]
fn topic_hierarchy_rejects_cycles_and_direct_child_merge_preserves_description()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let course = Course::new(year.id, "Apprentissage automatique", "apprentissage-automatique")?;
    store.create_course(&course)?;
    let root = Topic::new(
        course.id,
        "Modèles",
        "modeles",
        None,
        Vec::new(),
        Some("Famille de modèles".to_owned()),
    )?;
    let middle =
        Topic::new(course.id, "Régression", "regression", Some(root.id), Vec::new(), None)?;
    let leaf = Topic::new(course.id, "Ridge", "ridge", Some(middle.id), Vec::new(), None)?;
    store.create_topic(&root)?;
    store.create_topic(&middle)?;
    store.create_topic(&leaf)?;

    let mut cyclic = root.clone();
    cyclic.parent_id = Some(leaf.id);
    assert!(store.update_topic(&cyclic).is_err());
    assert!(store.merge_topics(root.id, leaf.id).is_err());
    assert_eq!(store.list_topics(course.id)?.len(), 3);

    let merged = store.merge_topics(root.id, middle.id)?;
    assert_eq!(merged.id, middle.id);
    assert_eq!(merged.description.as_deref(), Some("Famille de modèles"));
    assert_eq!(store.list_topics(course.id)?.len(), 2);
    let remaining_leaf = store
        .get_topic(leaf.id)?
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "topic enfant absent"))?;
    assert_eq!(remaining_leaf.parent_id, Some(middle.id));
    Ok(())
}

#[test]
fn archived_course_topic_taxonomy_is_read_only() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let mut course = Course::new(year.id, "Analyse", "analyse")?;
    store.create_course(&course)?;
    let topic = Topic::new(course.id, "Régression", "regression", None, Vec::new(), None)?;
    store.create_topic(&topic)?;
    course.status = nemo_domain::CourseStatus::Archived;
    store.update_course(&course)?;
    let second = Topic::new(course.id, "Classification", "classification", None, Vec::new(), None)?;
    assert!(store.create_topic(&second).is_err());
    let mut renamed = topic;
    renamed.rename("Régression linéaire", "regression-lineaire")?;
    assert!(store.update_topic(&renamed).is_err());
    Ok(())
}

#[test]
fn topic_links_and_relations_cannot_cross_course_boundaries()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let course_a = Course::new(year.id, "Analyse", "analyse")?;
    let course_b = Course::new(year.id, "Statistiques", "statistiques")?;
    store.create_course(&course_a)?;
    store.create_course(&course_b)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 13)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session_b = Session::new(course_b.id, date, None)?;
    store.create_session(&session_b)?;
    let material_b = Material::new(
        course_b.id,
        SourceKind::PersonalNote,
        MediaKind::Text,
        "b.txt",
        "courses/b/materials/b.txt",
        "f".repeat(64),
        1,
        serde_json::json!({}),
    )?;
    store.register_material(&material_b, None, None)?;
    let topic_a = Topic::new(course_a.id, "Régression", "regression", None, Vec::new(), None)?;
    let topic_b = Topic::new(course_b.id, "Probabilité", "probabilite", None, Vec::new(), None)?;
    store.create_topic(&topic_a)?;
    store.create_topic(&topic_b)?;
    let invalid_child =
        Topic::new(course_b.id, "Sous-notion", "sous-notion", Some(topic_a.id), Vec::new(), None)?;
    assert!(store.create_topic(&invalid_child).is_err());
    assert!(store.attach_topic_to_session(topic_a.id, session_b.id).is_err());
    assert!(store.attach_topic_to_material(topic_a.id, material_b.id).is_err());
    let cross_relation = TopicRelation::new(
        topic_a.id,
        topic_b.id,
        TopicRelationKind::RelatedTo,
        TopicRelationOrigin::Manual,
        None,
    )?;
    assert!(store.create_topic_relation(&cross_relation).is_err());
    assert!(store.merge_topics(topic_a.id, topic_b.id).is_err());
    assert_eq!(store.list_topics(course_a.id)?.len(), 1);
    assert_eq!(store.list_topics(course_b.id)?.len(), 1);
    Ok(())
}

#[test]
fn question_drafts_and_versions_are_persisted_immutably() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let course = Course::new(year.id, "Apprentissage automatique", "apprentissage-automatique")?;
    store.create_course(&course)?;
    let topic = Topic::new(course.id, "Régularisation", "regularisation", None, Vec::new(), None)?;
    store.create_topic(&topic)?;
    let material = Material::new(
        course.id,
        SourceKind::ProfessorMaterial,
        MediaKind::Pdf,
        "support.pdf",
        "courses/apprentissage-automatique/materials/support.pdf",
        "c".repeat(64),
        128,
        serde_json::json!({}),
    )?;
    store.register_material(&material, None, None)?;
    let payload = QuestionPayload::new(
        QuestionType::SingleChoice,
        "Quel est l'effet de la régularisation L2 ?",
        vec![
            QuestionOption::new("a", "Réduire l'amplitude des coefficients", true)?,
            QuestionOption::new("b", "Augmenter le nombre de paramètres", false)?,
            QuestionOption::new("c", "Supprimer la validation", false)?,
        ],
        "La pénalité L2 décourage les coefficients de grande amplitude.",
        vec![topic.id],
        vec![QuestionEvidence::new(
            material.id,
            Some(4),
            None,
            None,
            Some("pénalité quadratique".to_owned()),
        )?],
    )?;
    let (question, first_version) = store.create_question_draft(course.id, &payload)?;
    assert_eq!(question.state, QuestionState::Draft);
    assert_eq!(question.active_version_id, None);
    assert_eq!(first_version.version_no, 1);
    assert_eq!(first_version.state, QuestionVersionState::Draft);
    assert_eq!(store.get_question(question.id)?.as_ref(), Some(&question));
    assert_eq!(store.get_question_version(first_version.id)?.as_ref(), Some(&first_version));
    assert_eq!(store.list_questions(Some(course.id), Some(QuestionState::Draft), 20)?.len(), 1);
    store.create_question_draft(course.id, &payload)?;
    let first_page = store.list_questions_page(Some(course.id), None, 0, 1)?;
    let second_page = store.list_questions_page(Some(course.id), None, 1, 1)?;
    assert_eq!(first_page.len(), 1);
    assert_eq!(second_page.len(), 1);
    assert_ne!(first_page[0].id, second_page[0].id);
    assert_eq!(store.list_question_versions(question.id)?.len(), 1);

    let connection = rusqlite::Connection::open(store.path())?;
    let normalized_options: i64 = connection.query_row(
        "SELECT COUNT(*) FROM quiz_options WHERE question_version_id=?1",
        rusqlite::params![first_version.id.to_string()],
        |row| row.get(0),
    )?;
    let normalized_topics: i64 = connection.query_row(
        "SELECT COUNT(*) FROM question_topics WHERE question_id=?1",
        rusqlite::params![question.id.to_string()],
        |row| row.get(0),
    )?;
    let normalized_evidence: i64 = connection.query_row(
        "SELECT COUNT(*) FROM question_evidence WHERE question_id=?1",
        rusqlite::params![question.id.to_string()],
        |row| row.get(0),
    )?;
    assert_eq!(normalized_options, 3);
    assert_eq!(normalized_topics, 1);
    assert_eq!(normalized_evidence, 1);
    assert!(
        connection
            .execute(
                "INSERT INTO question_evidence(question_id,material_id,page_number)
                 VALUES (?1,?2,4)",
                rusqlite::params![question.id.to_string(), material.id.to_string()],
            )
            .is_err(),
        "une preuve identique ne peut pas être enregistrée deux fois"
    );
    assert!(
        connection
            .execute(
                "UPDATE question_versions SET payload_json='{}' WHERE id=?1",
                rusqlite::params![first_version.id.to_string()],
            )
            .is_err(),
        "le contenu d'une version doit être immuable"
    );
    drop(connection);

    let mut submitted =
        store.transition_question_version(first_version.id, QuestionVersionState::PendingReview)?;
    assert_eq!(submitted.state, QuestionVersionState::PendingReview);
    let approved =
        store.transition_question_version(first_version.id, QuestionVersionState::Approved)?;
    assert_eq!(approved.state, QuestionVersionState::Approved);
    assert!(approved.approved_at.is_some());
    let active = store.get_question(question.id)?.ok_or("question absente après approbation")?;
    assert_eq!(active.state, QuestionState::Active);
    assert_eq!(active.active_version_id, Some(first_version.id));

    let revised_payload = QuestionPayload::new(
        QuestionType::SingleChoice,
        "Quel est l'effet principal de la pénalité L2 ?",
        vec![
            QuestionOption::new("a", "Réduire les coefficients", true)?,
            QuestionOption::new("b", "Supprimer les données", false)?,
        ],
        "La pénalité réduit les amplitudes des coefficients.",
        vec![topic.id],
        vec![QuestionEvidence::new(material.id, Some(5), None, None, None)?],
    )?;
    let second_version = store.create_question_revision(question.id, &revised_payload)?;
    assert_eq!(second_version.version_no, 2);
    assert_eq!(second_version.state, QuestionVersionState::Draft);
    assert_eq!(store.get_question_version(first_version.id)?.as_ref(), Some(&approved));
    submitted = store
        .transition_question_version(second_version.id, QuestionVersionState::PendingReview)?;
    assert_eq!(submitted.state, QuestionVersionState::PendingReview);
    let second_approved =
        store.transition_question_version(second_version.id, QuestionVersionState::Approved)?;
    assert_eq!(second_approved.version_no, 2);
    let active_after_revision =
        store.get_question(question.id)?.ok_or("question absente après révision")?;
    assert_eq!(active_after_revision.active_version_id, Some(second_version.id));
    assert_eq!(store.list_question_versions(question.id)?.len(), 2);
    let archived_question = store.archive_question(question.id)?;
    assert_eq!(archived_question.state, QuestionState::Archived);
    assert_eq!(archived_question.active_version_id, None);
    let archived_versions = store.list_question_versions(question.id)?;
    assert!(
        archived_versions.iter().all(|version| version.state == QuestionVersionState::Archived)
    );
    assert!(archived_versions.iter().all(|version| {
        if version.version_no == 1 || version.version_no == 2 {
            version.approved_at.is_some()
        } else {
            true
        }
    }));
    assert_eq!(store.archive_question(question.id)?, archived_question);
    assert_eq!(store.integrity_check()?, "ok");
    assert_eq!(store.foreign_key_violations()?, 0);
    Ok(())
}

#[test]
fn quiz_plans_sessions_answers_and_history_are_persisted_with_exact_versions()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let course = Course::new(year.id, "Apprentissage automatique", "apprentissage-automatique")?;
    store.create_course(&course)?;
    let topic = Topic::new(course.id, "Régularisation", "regularisation", None, Vec::new(), None)?;
    store.create_topic(&topic)?;
    let material = Material::new(
        course.id,
        SourceKind::ProfessorMaterial,
        MediaKind::Pdf,
        "support.pdf",
        "courses/apprentissage-automatique/materials/support.pdf",
        "f".repeat(64),
        128,
        serde_json::json!({}),
    )?;
    store.register_material(&material, None, None)?;
    let payload = QuestionPayload::new(
        QuestionType::SingleChoice,
        "Quel est l'effet de la régularisation L2 ?",
        vec![
            QuestionOption::new("a", "Réduire l'amplitude des coefficients", true)?,
            QuestionOption::new("b", "Supprimer les données", false)?,
        ],
        "La pénalité L2 décourage les coefficients de grande amplitude.",
        vec![topic.id],
        vec![QuestionEvidence::new(material.id, Some(4), None, None, None)?],
    )?;
    let (draft_question, draft_version) = store.create_question_draft(course.id, &payload)?;
    store.transition_question_version(draft_version.id, QuestionVersionState::PendingReview)?;
    let approved =
        store.transition_question_version(draft_version.id, QuestionVersionState::Approved)?;
    let question = store.get_question(draft_question.id)?.ok_or("question absente")?;
    let selected_at = Utc::now();
    let request = QuizSelectionRequest::new(course.id, vec![topic.id], 1, 0, None)?;
    let candidate = QuizCandidate::new(question, approved.clone());
    let plan = build_deterministic_plan(&request, &[candidate], &Default::default(), selected_at)?;
    let plan_record = QuizPlanRecord::new(plan, Utc::now())?;
    store.create_quiz_plan(&plan_record)?;
    // La répétition du même identifiant et du même snapshot ne crée pas un doublon.
    store.create_quiz_plan(&plan_record)?;
    assert_eq!(store.get_quiz_plan(plan_record.id)?.as_ref(), Some(&plan_record));

    let session = QuizSession::new(plan_record.id, &plan_record.plan, Utc::now())?;
    let mut details = store.create_quiz_session(&session)?;
    assert_eq!(details.session, session);
    assert!(details.answers.is_empty());
    assert_eq!(store.create_quiz_session(&session)?, details);

    // Une révision ultérieure ne change pas la version figée dans la session.
    let revision = store.create_question_revision(draft_question.id, &payload)?;
    store.transition_question_version(revision.id, QuestionVersionState::PendingReview)?;
    store.transition_question_version(revision.id, QuestionVersionState::Approved)?;
    let answer = QuizAnswer {
        question_id: draft_question.id,
        version_id: approved.id,
        selected_option_ids: vec!["a".to_owned()],
        elapsed_ms: Some(1_250),
        answered_at: Utc::now(),
    };
    let graded = store.record_quiz_answer(session.id, &answer)?;
    assert!(graded.is_correct);
    assert_eq!(graded.version_id, approved.id);
    assert_eq!(
        store.record_quiz_answer(session.id, &answer)?,
        graded,
        "répéter la même réponse est idempotent"
    );
    let conflicting_answer =
        QuizAnswer { selected_option_ids: vec!["b".to_owned()], ..answer.clone() };
    assert!(
        store.record_quiz_answer(session.id, &conflicting_answer).is_err(),
        "une réponse différente ne peut pas écraser la première"
    );
    details = store.get_quiz_session(session.id)?.ok_or("session absente")?;
    assert_eq!(details.answers.as_slice(), std::slice::from_ref(&answer));
    assert_eq!(details.session.state, QuizSessionState::InProgress);
    assert!(
        store.quiz_history(course.id)?.questions.is_empty(),
        "une session incomplète n'alimente pas l'historique"
    );

    let completed = store.complete_quiz_session(session.id)?;
    assert_eq!(completed.session.state, QuizSessionState::Completed);
    let grade = completed.session.grade.as_ref().ok_or("correction absente")?;
    assert_eq!(grade.correct_count, 1);
    assert_eq!(grade.total_count, 1);
    assert_eq!(grade.score_basis_points, 10_000);
    assert_eq!(
        store.complete_quiz_session(session.id)?,
        completed,
        "la finalisation répétée est idempotente"
    );
    assert_eq!(
        store.record_quiz_answer(session.id, &answer)?,
        graded,
        "répéter la même réponse après finalisation retourne la correction persistée"
    );
    assert_eq!(
        store.create_quiz_session(&session)?,
        completed,
        "rejouer la création retrouve la même session même après sa fin"
    );

    let history = store.quiz_history(course.id)?;
    assert_eq!(history.questions.len(), 1);
    assert_eq!(history.questions[0].question_id, draft_question.id);
    assert_eq!(history.questions[0].version_id, approved.id);
    assert_eq!(history.questions[0].attempts, 1);
    assert_eq!(history.questions[0].correct_answers, 1);
    assert_eq!(history.topics.len(), 1);
    assert_eq!(history.topics[0].topic_id, topic.id);
    assert_eq!(history.topics[0].attempts, 1);
    assert_eq!(history.topics[0].correct_answers, 1);

    let second_session = QuizSession::new(plan_record.id, &plan_record.plan, Utc::now())?;
    {
        let connection = rusqlite::Connection::open(store.path())?;
        connection.execute(
            "INSERT INTO question_reports(id,question_id,reason,details,state,created_at)
             VALUES (?1,?2,'uncertain_answer',NULL,'pending',?3)",
            rusqlite::params![
                "00000000-0000-7000-8000-000000000099",
                draft_question.id.to_string(),
                Utc::now().to_rfc3339(),
            ],
        )?;
    }
    assert!(
        store.create_quiz_session(&second_session).is_err(),
        "une question signalée doit être retirée avant le démarrage d'un nouveau quiz"
    );
    {
        let connection = rusqlite::Connection::open(store.path())?;
        connection.execute(
            "UPDATE question_reports SET state='reviewed' WHERE id=?1",
            rusqlite::params!["00000000-0000-7000-8000-000000000099"],
        )?;
    }
    store.create_quiz_session(&second_session)?;
    let wrong_answer = QuizAnswer {
        question_id: draft_question.id,
        version_id: approved.id,
        selected_option_ids: vec!["b".to_owned()],
        elapsed_ms: Some(2_000),
        answered_at: Utc::now(),
    };
    assert!(!store.record_quiz_answer(second_session.id, &wrong_answer)?.is_correct);
    assert_eq!(store.quiz_history(course.id)?.questions[0].attempts, 1);
    let abandoned = store.abandon_quiz_session(second_session.id)?;
    assert_eq!(abandoned.state, QuizSessionState::Abandoned);
    assert_eq!(store.quiz_history(course.id)?.questions[0].attempts, 1);
    assert_eq!(store.list_quiz_sessions(Some(course.id), 10)?.len(), 2);

    let connection = rusqlite::Connection::open(store.path())?;
    assert!(
        connection
            .execute(
                "UPDATE quiz_plans SET plan_json='{}' WHERE id=?1",
                rusqlite::params![plan_record.id.to_string()],
            )
            .is_err(),
        "un plan enregistré doit être immuable"
    );
    assert!(connection.execute(
        "INSERT INTO quiz_plan_questions(quiz_plan_id,question_id,question_version_id,position,selection_reason)
         VALUES (?1,?2,?3,2,'{}')",
        rusqlite::params![plan_record.id.to_string(), draft_question.id.to_string(), approved.id.to_string()],
    ).is_err(), "aucune question ne peut être ajoutée après le scellement du plan");
    assert!(
        connection
            .execute(
                "UPDATE quiz_answers SET is_correct=0 WHERE quiz_session_id=?1",
                rusqlite::params![session.id.to_string()],
            )
            .is_err(),
        "une réponse persistée doit être immuable"
    );
    drop(connection);
    assert_eq!(store.integrity_check()?, "ok");
    assert_eq!(store.foreign_key_violations()?, 0);
    Ok(())
}

#[test]
fn quiz_session_started_in_the_future_still_accepts_answers_and_finishes()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let course = Course::new(year.id, "Physique", "physique")?;
    store.create_course(&course)?;
    let topic = Topic::new(course.id, "Énergie", "energie", None, Vec::new(), None)?;
    store.create_topic(&topic)?;
    let material = Material::new(
        course.id,
        SourceKind::ProfessorMaterial,
        MediaKind::Pdf,
        "support.pdf",
        "courses/physique/materials/support.pdf",
        "f".repeat(64),
        128,
        serde_json::json!({}),
    )?;
    store.register_material(&material, None, None)?;
    let payload = QuestionPayload::new(
        QuestionType::SingleChoice,
        "Quelle grandeur se conserve ?",
        vec![
            QuestionOption::new("a", "L'énergie", true)?,
            QuestionOption::new("b", "La vitesse", false)?,
        ],
        "L'énergie totale se conserve.",
        vec![topic.id],
        vec![QuestionEvidence::new(material.id, Some(1), None, None, None)?],
    )?;
    let (question, version) = store.create_question_draft(course.id, &payload)?;
    store.transition_question_version(version.id, QuestionVersionState::PendingReview)?;
    let approved = store.transition_question_version(version.id, QuestionVersionState::Approved)?;
    let question = store.get_question(question.id)?.ok_or("question absente")?;
    let request = QuizSelectionRequest::new(course.id, vec![topic.id], 1, 0, None)?;
    let plan = build_deterministic_plan(
        &request,
        &[QuizCandidate::new(question.clone(), approved.clone())],
        &Default::default(),
        Utc::now(),
    )?;
    let plan_record = QuizPlanRecord::new(plan, Utc::now())?;
    store.create_quiz_plan(&plan_record)?;
    // L'horloge a reculé depuis le début de la session : `started_at` est dans le futur.
    let started_at = Utc::now() + chrono::Duration::hours(2);
    let session = QuizSession::new(plan_record.id, &plan_record.plan, started_at)?;
    store.create_quiz_session(&session)?;
    let answer = QuizAnswer {
        question_id: question.id,
        version_id: approved.id,
        selected_option_ids: vec!["a".to_owned()],
        elapsed_ms: Some(10),
        answered_at: started_at,
    };
    assert!(store.record_quiz_answer(session.id, &answer)?.is_correct);
    // Une date réellement postérieure à toute horloge plausible reste refusée.
    let later = QuizAnswer { answered_at: started_at + chrono::Duration::hours(1), ..answer };
    assert!(store.record_quiz_answer(session.id, &later).is_err());
    let completed = store.complete_quiz_session(session.id)?;
    let finished_at = completed.session.finished_at.ok_or("fin absente")?;
    assert!(finished_at >= completed.session.started_at);
    Ok(())
}

#[test]
fn quiz_persistence_migration_keeps_legacy_sessions_unresumable()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("legacy.sqlite3");
    // Ces identifiants sont également vérifiés après la réouverture et la migration.
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    let course = Course::new(year.id, "Cours historique", "cours-historique")?;
    let question_id = QuestionId::new();
    let version_id = QuestionVersionId::new();
    let incomplete_session_id = QuizSessionId::new();
    let topic_id = TopicId::new();
    {
        let connection = rusqlite::Connection::open(&path)?;
        connection.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY NOT NULL, applied_at TEXT NOT NULL);",
        )?;
        for (version, sql) in [
            (1, super::MIGRATION_1),
            (2, super::MIGRATION_2),
            (3, super::MIGRATION_3),
            (4, super::MIGRATION_4),
            (5, super::MIGRATION_5),
            (6, super::MIGRATION_6),
            (7, super::MIGRATION_7),
        ] {
            connection.execute_batch(sql)?;
            connection.execute(
                "INSERT INTO schema_migrations(version,applied_at) VALUES (?1,'2026-11-07T00:00:00Z')",
                rusqlite::params![version],
            )?;
        }
        let material = Material::new(
            course.id,
            SourceKind::ProfessorMaterial,
            MediaKind::Pdf,
            "support.pdf",
            "courses/cours-historique/materials/support.pdf",
            "d".repeat(64),
            12,
            serde_json::json!({}),
        )?;
        let payload = QuestionPayload::new(
            QuestionType::SingleChoice,
            "Quelle option est correcte ?",
            vec![
                QuestionOption::new("a", "Option correcte", true)?,
                QuestionOption::new("b", "Option incorrecte", false)?,
            ],
            "La première option correspond à la clé historique.",
            vec![topic_id],
            vec![QuestionEvidence::new(material.id, Some(1), None, None, None)?],
        )?;
        let completed_session_id = QuizSessionId::new();
        let created_at = Utc::now();
        let legacy_started_at = created_at + chrono::Duration::seconds(1);
        let legacy_answered_at = legacy_started_at + chrono::Duration::seconds(30);
        let legacy_finished_at = legacy_started_at + chrono::Duration::seconds(60);
        connection.execute(
            "INSERT INTO academic_years(id,label,start_date,end_date,timezone,is_active,created_at)
             VALUES (?1,?2,NULL,NULL,?3,0,?4)",
            rusqlite::params![
                year.id.to_string(),
                year.label,
                year.timezone,
                year.created_at.to_rfc3339()
            ],
        )?;
        connection.execute(
            "INSERT INTO courses(id,academic_year_id,name,slug,status,created_at,updated_at)
             VALUES (?1,?2,?3,?4,'active',?5,?5)",
            rusqlite::params![
                course.id.to_string(),
                year.id.to_string(),
                course.name,
                course.slug,
                course.created_at.to_rfc3339()
            ],
        )?;
        connection.execute(
            "INSERT INTO topics(id,course_id,name,slug) VALUES (?1,?2,'Notions générales','notions-generales')",
            rusqlite::params![topic_id.to_string(), course.id.to_string()],
        )?;
        connection.execute(
            "INSERT INTO materials(id,course_id,source_kind,media_kind,original_name,stored_path,sha256,size_bytes,metadata_json,created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            rusqlite::params![material.id.to_string(), material.course_id.to_string(), material.source_kind.as_str(),
                material.media_kind.as_str(), material.original_name, material.stored_path, material.sha256,
                i64::try_from(material.size_bytes)?, serde_json::to_string(&material.metadata)?, material.created_at.to_rfc3339()],
        )?;
        connection.execute(
            "INSERT INTO quiz_questions(id,course_id,question_type,active_version_id,active_state,created_at)
             VALUES (?1,?2,'single_choice',NULL,'draft',?3)",
            rusqlite::params![question_id.to_string(), course.id.to_string(), created_at.to_rfc3339()],
        )?;
        connection.execute(
            "INSERT INTO question_topics(question_id,topic_id) VALUES (?1,?2)",
            rusqlite::params![question_id.to_string(), topic_id.to_string()],
        )?;
        connection.execute(
            "INSERT INTO question_versions(id,question_id,version_no,payload_json,state,created_at,approved_at)
             VALUES (?1,?2,1,?3,'approved',?4,?4)",
            rusqlite::params![version_id.to_string(), question_id.to_string(), serde_json::to_string(&payload)?, created_at.to_rfc3339()],
        )?;
        connection.execute(
            "UPDATE quiz_questions SET active_version_id=?1,active_state='active' WHERE id=?2",
            rusqlite::params![version_id.to_string(), question_id.to_string()],
        )?;
        connection.execute(
            "INSERT INTO quiz_sessions(id,course_id,selected_topics_json,question_count,started_at,finished_at)
             VALUES (?1,?2,'[]',1,?3,?4)",
            rusqlite::params![completed_session_id.to_string(), course.id.to_string(),
                legacy_started_at.to_rfc3339(), legacy_finished_at.to_rfc3339()],
        )?;
        connection.execute(
            "INSERT INTO quiz_answers(id,quiz_session_id,question_id,question_version,selected_options_json,is_correct,elapsed_ms,answered_at)
             VALUES ('legacy-completed-answer',?1,?2,1,'[\"a\"]',1,1000,?3)",
            rusqlite::params![completed_session_id.to_string(), question_id.to_string(), legacy_answered_at.to_rfc3339()],
        )?;
        connection.execute(
            "INSERT INTO quiz_sessions(id,course_id,selected_topics_json,question_count,started_at,finished_at)
             VALUES (?1,?2,'[]',1,?3,NULL)",
            rusqlite::params![incomplete_session_id.to_string(), course.id.to_string(), legacy_started_at.to_rfc3339()],
        )?;
        connection.execute(
            "INSERT INTO quiz_answers(id,quiz_session_id,question_id,question_version,selected_options_json,is_correct,elapsed_ms,answered_at)
             VALUES ('legacy-incomplete-answer',?1,?2,1,'[\"b\"]',0,1000,?3)",
            rusqlite::params![incomplete_session_id.to_string(), question_id.to_string(), legacy_answered_at.to_rfc3339()],
        )?;
    }
    let store = SqliteStore::open_or_create(&path)?;
    assert_eq!(store.migration_version()?, 19);
    let connection = rusqlite::Connection::open(&path)?;
    let state: String = connection.query_row(
        "SELECT state FROM quiz_sessions WHERE id=?1",
        rusqlite::params![incomplete_session_id.to_string()],
        |row| row.get(0),
    )?;
    assert_eq!(state, "abandoned");
    let exact_version: String = connection.query_row(
        "SELECT question_version_id FROM quiz_answers WHERE id='legacy-completed-answer'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(exact_version, version_id.to_string());
    let plan_column_exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('quiz_sessions') WHERE name='quiz_plan_id')",
        [],
        |row| row.get(0),
    )?;
    assert!(plan_column_exists);
    let history = store.quiz_history(course.id)?;
    assert_eq!(history.questions.len(), 1);
    assert_eq!(history.questions[0].question_id, question_id);
    assert_eq!(history.questions[0].version_id, version_id);
    assert_eq!(history.questions[0].attempts, 1, "la réponse terminée historique est conservée");
    assert_eq!(history.questions[0].correct_answers, 1);
    assert_eq!(history.topics.len(), 1);
    assert_eq!(history.topics[0].topic_id, topic_id);
    assert_eq!(history.topics[0].attempts, 1);
    assert_eq!(history.topics[0].correct_answers, 1);
    assert_eq!(store.integrity_check()?, "ok");
    assert_eq!(store.foreign_key_violations()?, 0);
    Ok(())
}

#[test]
fn question_review_actions_are_atomic_and_reject_stale_versions()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let course = Course::new(year.id, "Apprentissage automatique", "apprentissage-automatique")?;
    store.create_course(&course)?;
    let topic = Topic::new(course.id, "Régularisation", "regularisation", None, Vec::new(), None)?;
    store.create_topic(&topic)?;
    let material = Material::new(
        course.id,
        SourceKind::ProfessorMaterial,
        MediaKind::Pdf,
        "support.pdf",
        "courses/apprentissage-automatique/materials/support.pdf",
        "e".repeat(64),
        128,
        serde_json::json!({}),
    )?;
    store.register_material(&material, None, None)?;
    let payload = QuestionPayload::new(
        QuestionType::SingleChoice,
        "Quel est l'effet de la régularisation L2 ?",
        vec![
            QuestionOption::new("a", "Réduire l'amplitude des coefficients", true)?,
            QuestionOption::new("b", "Supprimer les données", false)?,
        ],
        "La pénalité L2 décourage les coefficients de grande amplitude.",
        vec![topic.id],
        vec![QuestionEvidence::new(material.id, Some(2), None, None, None)?],
    )?;

    let (approved_question, approved_draft) = store.create_question_draft(course.id, &payload)?;
    let (rejected_question, rejected_draft) = store.create_question_draft(course.id, &payload)?;
    let (stale_question, stale_draft) = store.create_question_draft(course.id, &payload)?;
    let newer_draft = store.create_question_revision(stale_question.id, &payload)?;

    let failed_batch = [
        QuestionVersionReviewAction {
            version_id: approved_draft.id,
            action: QuestionVersionReviewActionKind::Approve,
        },
        QuestionVersionReviewAction {
            version_id: stale_draft.id,
            action: QuestionVersionReviewActionKind::Approve,
        },
    ];
    assert!(store.apply_question_version_review_actions(&failed_batch).is_err());
    assert_eq!(
        store.get_question_version(approved_draft.id)?.map(|version| version.state),
        Some(QuestionVersionState::Draft),
        "une décision précédente du lot doit être annulée si une version plus récente est détectée",
    );
    assert_eq!(
        store.get_question(approved_question.id)?.and_then(|question| question.active_version_id),
        None,
    );

    let decisions = [
        QuestionVersionReviewAction {
            version_id: approved_draft.id,
            action: QuestionVersionReviewActionKind::Approve,
        },
        QuestionVersionReviewAction {
            version_id: rejected_draft.id,
            action: QuestionVersionReviewActionKind::Reject,
        },
    ];
    let reviewed = store.apply_question_version_review_actions(&decisions)?;
    assert_eq!(reviewed.len(), 2);
    assert_eq!(reviewed[0].state, QuestionVersionState::Approved);
    assert!(reviewed[0].approved_at.is_some());
    assert_eq!(reviewed[1].state, QuestionVersionState::Rejected);
    assert_eq!(reviewed[1].approved_at, None);

    let active = store.get_question(approved_question.id)?.ok_or("question approuvée absente")?;
    assert_eq!(active.state, QuestionState::Active);
    assert_eq!(active.active_version_id, Some(approved_draft.id));
    let rejected = store.get_question(rejected_question.id)?.ok_or("question rejetée absente")?;
    assert_eq!(rejected.state, QuestionState::Draft);
    assert_eq!(rejected.active_version_id, None);

    // Rejeter une nouvelle version ne doit pas désactiver une ancienne version approuvée.
    let rejected_revision = store.create_question_revision(approved_question.id, &payload)?;
    let revision_decisions = [QuestionVersionReviewAction {
        version_id: rejected_revision.id,
        action: QuestionVersionReviewActionKind::Reject,
    }];
    let revision_result = store.apply_question_version_review_actions(&revision_decisions)?;
    assert_eq!(revision_result[0].state, QuestionVersionState::Rejected);
    let still_active =
        store.get_question(approved_question.id)?.ok_or("question active absente")?;
    assert_eq!(still_active.state, QuestionState::Active);
    assert_eq!(still_active.active_version_id, Some(approved_draft.id));

    let newest_revision = store.create_question_revision(approved_question.id, &payload)?;
    let newest_decision = [QuestionVersionReviewAction {
        version_id: newest_revision.id,
        action: QuestionVersionReviewActionKind::Approve,
    }];
    store.apply_question_version_review_actions(&newest_decision)?;
    assert_eq!(
        store.get_question(approved_question.id)?.and_then(|question| question.active_version_id),
        Some(newest_revision.id),
    );
    // La reprise de l'ancienne approbation ne doit pas réactiver une version obsolète.
    let retry_old_approval = [QuestionVersionReviewAction {
        version_id: approved_draft.id,
        action: QuestionVersionReviewActionKind::Approve,
    }];
    store.apply_question_version_review_actions(&retry_old_approval)?;
    assert_eq!(
        store.get_question(approved_question.id)?.and_then(|question| question.active_version_id),
        Some(newest_revision.id),
    );

    assert_eq!(
        store.get_question_version(newer_draft.id)?.map(|version| version.version_no),
        Some(2),
    );
    assert_eq!(store.integrity_check()?, "ok");
    assert_eq!(store.foreign_key_violations()?, 0);
    Ok(())
}

#[test]
fn question_evidence_and_topics_must_belong_to_question_course()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let course_a = Course::new(year.id, "Analyse", "analyse")?;
    let course_b = Course::new(year.id, "Statistiques", "statistiques")?;
    store.create_course(&course_a)?;
    store.create_course(&course_b)?;
    let topic_b = Topic::new(course_b.id, "Probabilité", "probabilite", None, Vec::new(), None)?;
    store.create_topic(&topic_b)?;
    let material_b = Material::new(
        course_b.id,
        SourceKind::ProfessorMaterial,
        MediaKind::Pdf,
        "b.pdf",
        "courses/statistiques/materials/b.pdf",
        "d".repeat(64),
        128,
        serde_json::json!({}),
    )?;
    store.register_material(&material_b, None, None)?;
    let invalid_topic_payload = QuestionPayload::new(
        QuestionType::SingleChoice,
        "Question ?",
        vec![QuestionOption::new("a", "A", true)?, QuestionOption::new("b", "B", false)?],
        "Explication.",
        vec![topic_b.id],
        vec![QuestionEvidence::new(material_b.id, Some(1), None, None, None)?],
    )?;
    assert!(store.create_question_draft(course_a.id, &invalid_topic_payload).is_err());

    let valid_topic = Topic::new(course_a.id, "Modèles", "modeles", None, Vec::new(), None)?;
    store.create_topic(&valid_topic)?;
    let invalid_evidence_payload = QuestionPayload::new(
        QuestionType::SingleChoice,
        "Question ?",
        vec![QuestionOption::new("a", "A", true)?, QuestionOption::new("b", "B", false)?],
        "Explication.",
        vec![valid_topic.id],
        vec![QuestionEvidence::new(material_b.id, Some(1), None, None, None)?],
    )?;
    assert!(store.create_question_draft(course_a.id, &invalid_evidence_payload).is_err());
    Ok(())
}

#[test]
fn review_iteration_persists_choices_cursor_and_enforces_single_open_iteration()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let make_item = |reference: &str| {
        ReviewIterationItem::new(
            reference,
            "generated_topic",
            format!("Proposition {reference}"),
            "Élément proposé par le modèle.",
            serde_json::json!({"evidence": ["source-1"]}),
            vec![
                ReviewOption::new("accept", "Accepter", None, true)?,
                ReviewOption::new("reject", "Rejeter", None, false)?,
            ],
        )
    };
    let mut iteration = ReviewIteration::new(
        "topic_suggestions",
        "course",
        "course-1",
        "Revue des notions",
        vec![make_item("item-1")?, make_item("item-2")?],
    )?;
    store.create_review_iteration(&iteration)?;
    assert_eq!(
        store.current_review_iteration()?.as_ref().map(|value| value.id),
        Some(iteration.id)
    );
    let competing = ReviewIteration::new(
        "digest_items",
        "run",
        "run-2",
        "Autre revue",
        vec![make_item("item-3")?],
    )?;
    let refusal = store
        .create_review_iteration(&competing)
        .err()
        .ok_or("une seconde itération ouverte a été acceptée")?;
    let message = refusal.to_string();
    assert!(
        message.contains("déjà ouverte") && message.contains("`nemo iter cancel`"),
        "{message}"
    );
    assert!(!message.contains("UNIQUE") && !message.contains("idx_"), "{message}");

    iteration.choose("item-1", "accept", None)?;
    let saved = store.save_review_iteration(&iteration)?;
    assert_eq!(saved.revision, 1);
    assert_eq!(saved.cursor, 1);
    let loaded = store.get_review_iteration(iteration.id)?.ok_or("itération absente")?;
    assert_eq!(loaded.items[0].selected_option.as_deref(), Some("accept"));
    assert_eq!(loaded.state, ReviewIterationState::InProgress);

    let mut stale = loaded.clone();
    iteration = loaded;
    iteration.suspend()?;
    let suspended = store.save_review_iteration(&iteration)?;
    assert_eq!(suspended.state, ReviewIterationState::Suspended);
    assert_eq!(
        store.current_review_iteration()?.as_ref().map(|value| value.state),
        Some(ReviewIterationState::Suspended)
    );
    let competing_after_suspend = ReviewIteration::new(
        "digest_items",
        "run",
        "run-3",
        "Revue concurrente",
        vec![make_item("item-4")?],
    )?;
    assert!(
        store.create_review_iteration(&competing_after_suspend).is_err(),
        "une itération suspendue doit rester l'unique itération courante"
    );
    stale.choose("item-2", "reject", None)?;
    let conflict = store
        .save_review_iteration(&stale)
        .err()
        .ok_or("une révision périmée ne doit pas écraser le curseur courant")?
        .to_string();
    assert!(
        conflict.contains("`nemo iter show`") && conflict.contains("relance ton choix"),
        "{conflict}"
    );
    assert!(!conflict.contains("rechargez"), "{conflict}");

    let mut resumed = store.current_review_iteration()?.ok_or("itération courante absente")?;
    resumed.resume()?;
    let resumed = store.save_review_iteration(&resumed)?;
    assert_eq!(resumed.cursor, 1);
    assert_eq!(resumed.items[0].selected_option.as_deref(), Some("accept"));
    assert_eq!(
        store.list_review_iterations(10)?.len(),
        1,
        "les itérations suspendues ou actives restent consultables dans l'historique"
    );
    assert_eq!(store.integrity_check()?, "ok");
    assert_eq!(store.foreign_key_violations()?, 0);
    Ok(())
}

#[test]
fn sqlite_backup_is_consistent_and_never_overwrites_existing_files()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let source_path = directory.path().join("source.sqlite3");
    let backup_path = directory.path().join("backups").join("snapshot.sqlite3");
    let store = SqliteStore::open_or_create(&source_path)?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;

    store.backup_to(&backup_path)?;
    assert!(backup_path.is_file());

    let restored = SqliteStore::open_or_create(&backup_path)?;
    let years = restored.list_years()?;
    assert_eq!(years.len(), 1);
    assert_eq!(years[0].id, year.id);
    assert_eq!(restored.integrity_check()?, "ok");
    assert_eq!(restored.foreign_key_violations()?, 0);

    let original_bytes = fs::read(&backup_path)?;
    assert!(store.backup_to(&backup_path).is_err());
    assert_eq!(fs::read(&backup_path)?, original_bytes);
    Ok(())
}

#[test]
fn concurrent_processes_migrate_the_same_database_without_failing()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let database = directory.path().join("nemo.sqlite");
    let workers = (0..4)
        .map(|_| {
            let database = database.clone();
            std::thread::spawn(move || -> Result<(), String> {
                let connection =
                    rusqlite::Connection::open(&database).map_err(|error| error.to_string())?;
                connection
                    .busy_timeout(std::time::Duration::from_secs(10))
                    .map_err(|error| error.to_string())?;
                super::migrations::migrate(&connection).map_err(|error| error.to_string())
            })
        })
        .collect::<Vec<_>>();
    for worker in workers {
        worker.join().map_err(|_| "migration concurrente interrompue")??;
    }
    let connection = rusqlite::Connection::open(&database)?;
    let versions: i64 =
        connection.query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| row.get(0))?;
    assert_eq!(versions, 19);
    Ok(())
}

#[test]
fn migrations_v15_v16_keep_courses_and_links_and_accept_the_ended_state()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("state.sqlite3");
    let store = SqliteStore::open_or_create(&path)?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let active = Course::new(year.id, "Optique", "optique")?;
    store.create_course(&active)?;
    let mut archived = Course::new(year.id, "Mécanique", "mecanique")?;
    store.create_course(&archived)?;
    let session =
        Session::new(active.id, NaiveDate::from_ymd_opt(2026, 10, 1).ok_or("date")?, None)?;
    store.create_session(&session)?;
    let material = Material::new(
        active.id,
        SourceKind::ProfessorMaterial,
        MediaKind::Pdf,
        "support.pdf",
        "courses/optique/materials/support.pdf",
        "f".repeat(64),
        128,
        serde_json::json!({}),
    )?;
    store.register_material(&material, Some(session.id), None)?;
    archived.archive()?;
    store.update_course(&archived)?;
    drop(store);

    // Schéma de la version 14 : CHECK des cours sans `ended`, liens sans portion.
    {
        let connection = rusqlite::Connection::open(&path)?;
        connection.pragma_update(None, "foreign_keys", "OFF")?;
        connection.execute_batch(
            "CREATE TABLE courses_v14 (
               id TEXT PRIMARY KEY NOT NULL,
               academic_year_id TEXT NOT NULL REFERENCES academic_years(id) ON DELETE RESTRICT,
               name TEXT NOT NULL,
               slug TEXT NOT NULL,
               status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'archived')),
               created_at TEXT NOT NULL,
               updated_at TEXT NOT NULL,
               transcription_profile_json TEXT NOT NULL DEFAULT '{}',
               UNIQUE (academic_year_id, slug)
             );
             INSERT INTO courses_v14 SELECT id,academic_year_id,name,slug,status,created_at,
               updated_at,transcription_profile_json FROM courses;
             DROP TABLE courses;
             ALTER TABLE courses_v14 RENAME TO courses;
             CREATE INDEX idx_courses_year_status ON courses(academic_year_id, status);
             ALTER TABLE session_materials DROP COLUMN page_ranges;
             ALTER TABLE materials DROP COLUMN original_removed;
             ALTER TABLE materials DROP COLUMN sensitive;
             ALTER TABLE processing_runs DROP COLUMN output_size_bytes;
             ALTER TABLE processing_runs DROP COLUMN output_sha256;
             ALTER TABLE processing_runs DROP COLUMN input_manifest_size_bytes;
             ALTER TABLE processing_runs DROP COLUMN input_manifest_sha256;
             DROP TABLE topic_redirects;
             DELETE FROM schema_migrations WHERE version IN (15, 16, 17, 18, 19);",
        )?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
    }

    let migrated = SqliteStore::open_or_create(&path)?;
    assert_eq!(migrated.migration_version()?, 19);
    assert_eq!(migrated.foreign_key_violations()?, 0);
    assert_eq!(migrated.get_course(active.id)?.as_ref(), Some(&active));
    assert_eq!(
        migrated.get_course(archived.id)?.map(|course| course.status),
        Some(nemo_domain::CourseStatus::Archived)
    );
    assert_eq!(
        migrated.list_session_materials(session.id)?.len(),
        1,
        "le lien séance-document est conservé"
    );
    assert!(migrated.list_session_material_page_ranges(session.id)?.is_empty(), "document entier");
    let mut ended = active.clone();
    ended.end()?;
    migrated.update_course(&ended)?;
    assert_eq!(
        migrated.get_course(active.id)?.map(|course| course.status),
        Some(nemo_domain::CourseStatus::Ended)
    );

    let connection = rusqlite::Connection::open(&path)?;
    let bogus = connection.execute(
        "UPDATE courses SET status='paused' WHERE id=?1",
        rusqlite::params![active.id.to_string()],
    );
    assert!(bogus.is_err(), "un état inconnu reste refusé");
    let malformed = connection.execute(
        "UPDATE session_materials SET page_ranges='1;2' WHERE session_id=?1",
        rusqlite::params![session.id.to_string()],
    );
    assert!(malformed.is_err(), "une portion hors alphabet reste refusée");
    let index: i64 = connection.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='idx_courses_year_status'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(index, 1);
    Ok(())
}

#[test]
fn imported_page_ranges_are_canonicalised_or_refused() -> Result<(), Box<dyn std::error::Error>> {
    use nemo_core::{ExchangeBatch, ExchangeRepository, ExchangeTable, ImportedPackage};
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let course = Course::new(year.id, "Optique", "optique")?;
    store.create_course(&course)?;
    let session =
        Session::new(course.id, NaiveDate::from_ymd_opt(2026, 10, 1).ok_or("date")?, None)?;
    store.create_session(&session)?;
    let material = Material::new(
        course.id,
        SourceKind::ProfessorMaterial,
        MediaKind::Pdf,
        "support.pdf",
        "courses/optique/materials/support.pdf",
        "a".repeat(64),
        128,
        serde_json::json!({}),
    )?;
    store.register_material(&material, None, None)?;
    let batch = |pages: &str, import_id: &str| {
        let mut link = nemo_core::ExchangeRow::new();
        link.insert("session_id".to_owned(), serde_json::json!(session.id.to_string()));
        link.insert("material_id".to_owned(), serde_json::json!(material.id.to_string()));
        link.insert("role".to_owned(), serde_json::json!("source"));
        link.insert("linked_at".to_owned(), serde_json::json!(Utc::now().to_rfc3339()));
        link.insert("page_ranges".to_owned(), serde_json::json!(pages));
        ExchangeBatch {
            rows: vec![(ExchangeTable::SessionMaterials, link)],
            package: ImportedPackage {
                import_id: import_id.to_owned(),
                package_id: "paquet".to_owned(),
                archive_sha256: "b".repeat(64),
                source_vault_id: "source".to_owned(),
                scope_kind: "session".to_owned(),
                root_origin_id: "origine".to_owned(),
                target_key: format!("course:{}", course.id),
                format_version: "1".to_owned(),
                imported_at: Utc::now().to_rfc3339(),
                report_json: "{}".to_owned(),
            },
            origins: Vec::new(),
            reactivate_materials: Vec::new(),
            restore_material_originals: Vec::new(),
        }
    };
    // `5-3` passe la contrainte SQL (alphabet) mais casserait toutes les lectures.
    let refused = store.exchange_apply(&batch("5-3", "import-1"));
    assert!(refused.is_err_and(|error| error.to_string().contains("portion de pages")));
    assert!(store.list_session_materials(session.id)?.is_empty(), "rien n'a été écrit");
    store.exchange_apply(&batch("3,1-2", "import-2"))?;
    let stored = store.list_session_material_page_ranges(session.id)?;
    assert_eq!(stored.first().map(|(_, pages)| pages.to_string()).as_deref(), Some("1-3"));
    Ok(())
}

#[test]
fn open_existing_refuses_a_missing_or_empty_database_without_creating_it()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join(".nemo/state.sqlite3");
    let error = SqliteStore::open_existing(&path).err().ok_or("base absente acceptée")?;
    assert!(matches!(error, crate::StoreError::MissingDatabase { empty: false, .. }));
    assert!(error.to_string().contains("nemo restore"), "{error}");
    assert!(!path.exists(), "la base absente ne doit pas être créée");

    std::fs::create_dir_all(path.parent().ok_or("parent")?)?;
    std::fs::write(&path, b"")?;
    let error = SqliteStore::open_existing(&path).err().ok_or("base vide acceptée")?;
    assert!(matches!(error, crate::StoreError::MissingDatabase { empty: true, .. }));
    assert_eq!(std::fs::metadata(&path)?.len(), 0);

    // Une base existante, elle, s'ouvre.
    std::fs::remove_file(&path)?;
    drop(SqliteStore::open_or_create(&path)?);
    SqliteStore::open_existing(&path)?;
    Ok(())
}

#[test]
fn a_damaged_database_is_explained_once_in_french_with_its_path()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("state.sqlite3");
    std::fs::write(&path, "pas une base SQLite du tout, juste du texte".repeat(10))?;
    let error = SqliteStore::open_existing(&path).err().ok_or("base illisible acceptée")?;
    let message = error.to_string();
    assert!(message.contains("illisible ou endommagée"), "{message}");
    assert!(message.contains(&path.display().to_string()), "{message}");
    assert!(message.contains("nemo restore"), "{message}");
    assert_eq!(message.matches(&path.display().to_string()).count(), 1, "{message}");
    assert!(!message.contains("not a database"), "{message}");
    Ok(())
}

#[test]
fn duplicate_years_and_courses_name_the_conflicting_item_in_french()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let first = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&first)?;
    let duplicate = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    let message = store.create_year(&duplicate).err().ok_or("doublon accepté")?.to_string();
    assert!(message.contains("`2026-2027` existe déjà"), "{message}");
    assert!(message.contains("nemo year list"), "{message}");
    assert!(!message.contains("UNIQUE"), "{message}");

    let second = AcademicYear::new("2027-2028", None, None, "Africa/Porto-Novo")?;
    store.create_year(&second)?;
    let mut renamed = second.clone();
    renamed.label = "2026-2027".to_owned();
    let message = store.update_year(&renamed).err().ok_or("renommage en doublon")?.to_string();
    assert!(message.contains("`2026-2027` existe déjà"), "{message}");
    // Garder son propre libellé n'est pas un conflit.
    store.update_year(&second)?;

    let course = Course::new(first.id, "Chimie", "chimie")?;
    store.create_course(&course)?;
    let twin = Course::new(first.id, "Chimie!", "chimie")?;
    let message = store.create_course(&twin).err().ok_or("cours en double accepté")?.to_string();
    assert!(message.contains("`Chimie`") && message.contains("`chimie`"), "{message}");
    assert!(message.contains("nemo course list"), "{message}");
    assert!(!message.contains("UNIQUE"), "{message}");
    Ok(())
}

#[test]
fn an_unreadable_stored_value_names_its_table_and_row() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("state.sqlite3");
    let store = SqliteStore::open_or_create(&path)?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let course = Course::new(year.id, "Traitements", "traitements")?;
    store.create_course(&course)?;
    let date = NaiveDate::from_ymd_opt(2026, 11, 7)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide"))?;
    let session = Session::new(course.id, date, None)?;
    store.create_session(&session)?;
    rusqlite::Connection::open(&path)?.execute("UPDATE sessions SET session_date = 'abc'", [])?;

    let error = store.list_sessions(Some(course.id)).err().ok_or("lecture attendue en échec")?;
    let message = error.to_string();
    assert!(message.contains("table `sessions`"), "{message}");
    assert!(message.contains(&format!("ligne `{}`", session.id)), "{message}");
    assert!(!message.contains("lance `nemo doctor`"), "{message}");
    Ok(())
}

#[test]
fn merged_topics_are_redirected_in_question_versions() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    store.create_year(&year)?;
    let course = Course::new(year.id, "Mathématiques", "mathematiques")?;
    store.create_course(&course)?;
    let absorbed = Topic::new(course.id, "Dérivées", "derivees", None, Vec::new(), None)?;
    let kept = Topic::new(course.id, "Calcul", "calcul", None, Vec::new(), None)?;
    let last = Topic::new(course.id, "Analyse", "analyse", None, Vec::new(), None)?;
    store.create_topic(&absorbed)?;
    store.create_topic(&kept)?;
    store.create_topic(&last)?;
    let material = Material::new(
        course.id,
        SourceKind::ProfessorMaterial,
        MediaKind::Pdf,
        "support.pdf",
        "courses/mathematiques/materials/support.pdf",
        "c".repeat(64),
        128,
        serde_json::json!({}),
    )?;
    store.register_material(&material, None, None)?;
    let payload = |topics: Vec<TopicId>| -> Result<QuestionPayload, Box<dyn std::error::Error>> {
        Ok(QuestionPayload::new(
            QuestionType::SingleChoice,
            "Quelle est la dérivée de x² ?",
            vec![QuestionOption::new("a", "2x", true)?, QuestionOption::new("b", "x", false)?],
            "La règle de puissance donne 2x.",
            topics,
            vec![QuestionEvidence::new(
                material.id,
                Some(1),
                None,
                None,
                Some("règle".to_owned()),
            )?],
        )?)
    };
    let (question, version) =
        store.create_question_draft(course.id, &payload(vec![absorbed.id, kept.id])?)?;

    store.merge_topics(absorbed.id, kept.id)?;

    // Un package ne cite jamais la notion fusionnée, et la ligne d'origine reste intacte.
    let exported = nemo_core::ExchangeRepository::exchange_rows(
        &store,
        nemo_core::ExchangeTable::QuestionVersions,
        "id",
        &[version.id.to_string()],
    )?;
    let exported_payload = exported[0]
        .get("payload_json")
        .and_then(serde_json::Value::as_str)
        .ok_or("payload absent")?;
    assert!(!exported_payload.contains(&absorbed.id.to_string()));
    assert!(exported_payload.contains(&kept.id.to_string()));
    let stored: String = store.lock_store().map_err(nemo_core::CoreError::Persistence)?.query_row(
        "SELECT payload_json FROM question_versions",
        [],
        |row| row.get(0),
    )?;
    assert!(stored.contains(&absorbed.id.to_string()), "l'original immuable est conservé");

    let read = store.get_question_version(version.id)?.ok_or("version absente")?;
    assert_eq!(read.payload.topic_ids, vec![kept.id], "sans doublon, vers la notion conservée");
    assert_eq!(store.list_question_versions(question.id)?[0].payload.topic_ids, vec![kept.id]);

    // Fusion en chaîne : la redirection d'origine suit la notion conservée.
    store.merge_topics(kept.id, last.id)?;
    let read = store.get_question_version(version.id)?.ok_or("version absente")?;
    assert_eq!(read.payload.topic_ids, vec![last.id]);

    // Une révision qui cite encore une notion absorbée est acceptée et normalisée.
    let revision = store.create_question_revision(question.id, &payload(vec![absorbed.id])?)?;
    assert_eq!(revision.payload.topic_ids, vec![last.id]);
    Ok(())
}

#[test]
fn merged_topics_are_redirected_when_a_package_travels_between_vaults()
-> Result<(), Box<dyn std::error::Error>> {
    use nemo_core::{
        ExchangeBatch, ExchangeRepository, ExchangeRow, ExchangeTable, ImportedPackage,
    };
    let batch = |rows: Vec<(ExchangeTable, ExchangeRow)>, import_id: &str| ExchangeBatch {
        rows,
        package: ImportedPackage {
            import_id: import_id.to_owned(),
            package_id: "paquet".to_owned(),
            archive_sha256: "b".repeat(64),
            source_vault_id: "source".to_owned(),
            scope_kind: "course".to_owned(),
            root_origin_id: "origine".to_owned(),
            target_key: "course:test".to_owned(),
            format_version: "1".to_owned(),
            imported_at: Utc::now().to_rfc3339(),
            report_json: "{}".to_owned(),
        },
        origins: Vec::new(),
        reactivate_materials: Vec::new(),
        restore_material_originals: Vec::new(),
    };
    let rows_of = |store: &SqliteStore,
                   table: ExchangeTable,
                   ids: &[String]|
     -> Result<Vec<(ExchangeTable, ExchangeRow)>, Box<dyn std::error::Error>> {
        Ok(store.exchange_rows(table, "id", ids)?.into_iter().map(|row| (table, row)).collect())
    };

    let dir = tempfile::tempdir()?;
    let source = SqliteStore::open_or_create(dir.path().join("source.sqlite3"))?;
    let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
    source.create_year(&year)?;
    let course = Course::new(year.id, "Mathématiques", "mathematiques")?;
    source.create_course(&course)?;
    let absorbed = Topic::new(course.id, "Dérivées", "derivees", None, Vec::new(), None)?;
    let kept = Topic::new(course.id, "Calcul", "calcul", None, Vec::new(), None)?;
    source.create_topic(&absorbed)?;
    source.create_topic(&kept)?;
    let material = Material::new(
        course.id,
        SourceKind::ProfessorMaterial,
        MediaKind::Pdf,
        "support.pdf",
        "courses/mathematiques/materials/support.pdf",
        "c".repeat(64),
        128,
        serde_json::json!({}),
    )?;
    source.register_material(&material, None, None)?;
    let payload = QuestionPayload::new(
        QuestionType::SingleChoice,
        "Quelle est la dérivée de x² ?",
        vec![QuestionOption::new("a", "2x", true)?, QuestionOption::new("b", "x", false)?],
        "La règle de puissance donne 2x.",
        vec![absorbed.id, kept.id],
        vec![QuestionEvidence::new(material.id, Some(1), None, None, Some("règle".to_owned()))?],
    )?;
    let (question, version) = source.create_question_draft(course.id, &payload)?;
    let ids = |value: String| vec![value];
    let base = |topics: &[&Topic]| -> Result<_, Box<dyn std::error::Error>> {
        let mut rows = rows_of(&source, ExchangeTable::AcademicYears, &ids(year.id.to_string()))?;
        rows.extend(rows_of(&source, ExchangeTable::Courses, &ids(course.id.to_string()))?);
        rows.extend(rows_of(&source, ExchangeTable::Materials, &ids(material.id.to_string()))?);
        let topic_ids = topics.iter().map(|topic| topic.id.to_string()).collect::<Vec<_>>();
        rows.extend(rows_of(&source, ExchangeTable::Topics, &topic_ids)?);
        rows.extend(rows_of(&source, ExchangeTable::QuizQuestions, &ids(question.id.to_string()))?);
        Ok(rows)
    };
    let version_rows =
        rows_of(&source, ExchangeTable::QuestionVersions, &ids(version.id.to_string()))?;

    let absorbed_row = rows_of(&source, ExchangeTable::Topics, &ids(absorbed.id.to_string()))?;

    // Vault qui a lui-même fusionné les deux notions avant l'import : la version importée,
    // qui cite encore la notion absorbée, est redirigée à l'écriture.
    let target = SqliteStore::open_or_create(dir.path().join("target.sqlite3"))?;
    target.exchange_apply(&batch(base(&[&absorbed, &kept])?, "import-base"))?;
    target.merge_topics(absorbed.id, kept.id)?;
    target.exchange_apply(&batch(version_rows, "import-version"))?;
    let imported = target.get_question_version(version.id)?.ok_or("version absente")?;
    assert_eq!(imported.payload.topic_ids, vec![kept.id]);
    let stored: String = target
        .lock_store()
        .map_err(nemo_core::CoreError::Persistence)?
        .query_row("SELECT payload_json FROM question_versions", [], |row| row.get(0))?;
    assert!(!stored.contains(&absorbed.id.to_string()), "{stored}");

    // Aller-retour : la source fusionne, exporte, un vault neuf importe.
    source.merge_topics(absorbed.id, kept.id)?;
    let exported = rows_of(&source, ExchangeTable::QuestionVersions, &ids(version.id.to_string()))?;
    let fresh = SqliteStore::open_or_create(dir.path().join("fresh.sqlite3"))?;
    let mut rows = base(&[&kept])?;
    rows.extend(exported);
    fresh.exchange_apply(&batch(rows, "import-all"))?;
    let imported = fresh.get_question_version(version.id)?.ok_or("version absente")?;
    assert_eq!(imported.payload.topic_ids, vec![kept.id]);

    // Package d'avant la fusion importé dans un vault qui a fusionné depuis : la notion
    // absorbée n'est pas recréée (elle resterait redirigée), ses liens visent la conservée.
    let merged = SqliteStore::open_or_create(dir.path().join("merged.sqlite3"))?;
    let mut first = base(&[&kept])?;
    first.extend(absorbed_row.clone());
    merged.exchange_apply(&batch(first, "import-first"))?;
    merged.merge_topics(absorbed.id, kept.id)?;
    let mut old_package = absorbed_row;
    old_package.extend(rows_of(
        &source,
        ExchangeTable::QuestionVersions,
        &ids(version.id.to_string()),
    )?);
    let mut link = ExchangeRow::new();
    link.insert("question_id".to_owned(), question.id.to_string().into());
    link.insert("topic_id".to_owned(), absorbed.id.to_string().into());
    old_package.push((ExchangeTable::QuestionTopics, link));
    merged.exchange_apply(&batch(old_package, "import-old"))?;
    let connection = merged.lock_store().map_err(nemo_core::CoreError::Persistence)?;
    let recreated: i64 = connection.query_row(
        "SELECT COUNT(*) FROM topics WHERE id=?1",
        [absorbed.id.to_string()],
        |row| row.get(0),
    )?;
    assert_eq!(recreated, 0);
    let both: i64 = connection.query_row(
        "SELECT COUNT(*) FROM topic_redirects r JOIN topics t ON t.id=r.absorbed_topic_id",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(both, 0);
    let linked: i64 = connection.query_row(
        "SELECT COUNT(*) FROM question_topics WHERE topic_id=?1",
        [absorbed.id.to_string()],
        |row| row.get(0),
    )?;
    assert_eq!(linked, 0);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_new_database_and_its_wal_files_are_private() -> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("nouveau/.nemo/state.sqlite3");
    let store = SqliteStore::open_or_create(&path)?;
    for entry in [path.parent().ok_or("parent")?, path.as_path()] {
        let expected = if entry.is_dir() { 0o700 } else { 0o600 };
        assert_eq!(fs::metadata(entry)?.permissions().mode() & 0o777, expected);
    }
    for suffix in ["-wal", "-shm"] {
        let sidecar = std::path::PathBuf::from(format!("{}{suffix}", path.display()));
        if sidecar.exists() {
            assert_eq!(fs::metadata(&sidecar)?.permissions().mode() & 0o777, 0o600);
        }
    }
    drop(store);
    Ok(())
}

#[test]
fn full_text_search_finds_compatibility_forms_and_words_cut_by_invisible_characters()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open_or_create(dir.path().join("state.sqlite3"))?;
    store.index_document(
        "material",
        "pdf",
        "Notes",
        "Deﬁnition du ﬂux. dé\u{ad}finition. théo\u{200b}rème. a\u{200e}b",
    )?;
    for query in ["definition", "flux", "ﬂux", "théorème", "theoreme", "ab"] {
        assert_eq!(store.search_documents(query, 10)?.len(), 1, "requête : {query}");
    }
    Ok(())
}

#[test]
fn an_index_built_with_an_older_fold_rule_is_recomputed_when_the_vault_opens()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("state.sqlite3");
    {
        let store = SqliteStore::open_or_create(&path)?;
        store.index_document("material", "old", "Notes", "Le ﬂux de la ﬁnale")?;
        let connection = store.lock_store().map_err(|error| error.to_string())?;
        // Index d'une version qui ne repliait pas les ligatures, sans suivi de version.
        connection.execute("UPDATE search_documents SET content='Le ﬂux de la ﬁnale'", [])?;
        connection.execute("DELETE FROM search_fts", [])?;
        connection.execute(
            "INSERT INTO search_fts(rowid,target_type,target_id,content)
             SELECT rowid,target_type,target_id,content FROM search_documents",
            [],
        )?;
        connection.pragma_update(None, "user_version", 0_u32)?;
        drop(connection);
        assert!(store.search_documents("flux", 10)?.is_empty());
    }
    let reopened = SqliteStore::open_existing(&path)?;
    assert_eq!(reopened.search_documents("flux", 10)?.len(), 1);
    assert_eq!(reopened.search_documents("finale", 10)?.len(), 1);
    let version: u32 = reopened.lock_store().map_err(|error| error.to_string())?.query_row(
        "PRAGMA user_version",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(version, nemo_search::FOLD_VERSION);
    Ok(())
}
