use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    path::{Path, PathBuf},
    str::FromStr,
    sync::{Mutex, MutexGuard},
    time::Duration,
};

use chrono::{DateTime, NaiveDate, Utc};
use nemo_core::{
    AcademicRepository, ContextRepository, CoreError, CoreResult, CurrentContext,
    MaterialRegistration, MaterialRepository, ProcessingJobRepository, QuestionRepository,
    QuizRepository, SearchHit, SearchRepository, SelectedReference, TopicRepository,
};
use nemo_domain::{
    AcademicYear, Course, CourseId, CourseStatus, JobId, JobState, Material, MaterialId,
    ProcessingFailure, ProcessingJob, ProcessingRun, ProcessingRunState, ProcessingStage,
    ProcessingTarget, QuestionId, QuestionPayload, QuestionState, QuestionVersion,
    QuestionVersionId, QuestionVersionReviewAction, QuestionVersionReviewActionKind,
    QuestionVersionState, QuizPlanId, QuizQuestion, QuizSessionId, ReviewIteration,
    ReviewIterationId, ReviewIterationState, Session, SessionId, Topic, TopicId, TopicRelation,
    TopicSuggestion, TopicSuggestionEvidence, TopicSuggestionId, TopicSuggestionReviewAction,
    TopicSuggestionReviewActionKind, TopicSuggestionState, YearId,
};
use nemo_quiz::{
    GradedAnswer, QuestionPerformance, QuizAnswer, QuizHistorySnapshot, QuizPlan, QuizPlanRecord,
    QuizSession, QuizSessionDetails, QuizSessionState, TopicPerformance, grade_answer, grade_quiz,
};
use rusqlite::{
    Connection, Error as SqlError, OptionalExtension, Row, TransactionBehavior, ffi::ErrorCode,
    params, types::Type,
};

use crate::StoreError;
use self::topics::validate_topic_course_active;

const MIGRATION_1: &str = include_str!("../migrations/0001_foundation.sql");
const MIGRATION_2: &str = include_str!("../migrations/0002_search_index.sql");
const MIGRATION_3: &str = include_str!("../migrations/0003_search_document_titles.sql");
const MIGRATION_4: &str = include_str!("../migrations/0004_processing_job_attempts.sql");
const MIGRATION_5: &str = include_str!("../migrations/0005_topic_suggestion_review.sql");
const MIGRATION_6: &str = include_str!("../migrations/0006_review_iterations.sql");
const MIGRATION_7: &str = include_str!("../migrations/0007_question_version_integrity.sql");
const MIGRATION_8: &str = include_str!("../migrations/0008_quiz_attempt_persistence.sql");
const MIGRATION_9: &str = include_str!("../migrations/0009_lab_report_source.sql");
const MIGRATION_10: &str = include_str!("../migrations/0010_material_archival.sql");

/// Ligne de version active relue lors de la validation d'un plan de quiz.
struct StoredQuizQuestionVersion {
    course_id: String,
    question_state: String,
    version_no: i64,
    version_state: String,
    payload_json: String,
    approved_at: Option<String>,
    created_at: String,
}

/// Connexion SQLite protégée, suffisante pour le MVP mono-utilisateur.
pub struct SqliteStore {
    connection: Mutex<Connection>,
    path: PathBuf,
}

impl SqliteStore {
    /// Ouvre la base, active les garde-fous et applique les migrations.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|source| StoreError::Io { path: parent.to_path_buf(), source })?;
        }
        let connection = Connection::open(&path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        Self::migrate(&connection)?;
        Ok(Self { connection: Mutex::new(connection), path })
    }

    /// Chemin actif de la base.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Crée une copie cohérente de la base avec l'API Backup SQLite.
    ///
    /// La destination doit ne pas exister : une sauvegarde ne remplace jamais
    /// silencieusement un fichier antérieur. La connexion source reste protégée
    /// pendant la copie afin de sérialiser les opérations d'écriture de ce store.
    pub fn backup_to(&self, destination: impl AsRef<Path>) -> Result<(), StoreError> {
        let destination = destination.as_ref();
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)
                .map_err(|source| StoreError::Io { path: parent.to_path_buf(), source })?;
        }

        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)
            .map_err(|source| StoreError::Io { path: destination.to_path_buf(), source })?;

        let result = (|| {
            let source = self.lock_store().map_err(StoreError::Migration)?;
            let mut target = Connection::open(destination)?;
            {
                let backup = rusqlite::backup::Backup::new(&source, &mut target)?;
                backup.run_to_completion(64, Duration::from_millis(25), None)?;
            }

            let integrity: String =
                target.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
            if integrity != "ok" {
                return Err(StoreError::Migration(format!(
                    "intégrité de la sauvegarde SQLite invalide : {integrity}"
                )));
            }

            let mut statement = target.prepare("PRAGMA foreign_key_check")?;
            let mut rows = statement.query([])?;
            if rows.next()?.is_some() {
                return Err(StoreError::Migration(
                    "la sauvegarde SQLite contient des violations de clés étrangères".to_owned(),
                ));
            }
            drop(rows);
            drop(statement);
            target.pragma_update(None, "journal_mode", "DELETE")?;
            Ok(())
        })();

        if result.is_err() {
            let _ = fs::remove_file(destination);
            for suffix in ["-journal", "-wal", "-shm"] {
                let mut sidecar = destination.as_os_str().to_os_string();
                sidecar.push(suffix);
                let _ = fs::remove_file(PathBuf::from(sidecar));
            }
        }
        result
    }

    /// Version de migration courante.
    pub fn migration_version(&self) -> Result<i64, StoreError> {
        let connection = self.lock_store().map_err(StoreError::Migration)?;
        Ok(connection.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )?)
    }

    /// Vérifie `PRAGMA integrity_check`.
    pub fn integrity_check(&self) -> Result<String, StoreError> {
        let connection = self.lock_store().map_err(StoreError::Migration)?;
        Ok(connection.query_row("PRAGMA integrity_check", [], |row| row.get(0))?)
    }

    /// Compte les violations de clés étrangères.
    pub fn foreign_key_violations(&self) -> Result<usize, StoreError> {
        let connection = self.lock_store().map_err(StoreError::Migration)?;
        let mut statement = connection.prepare("PRAGMA foreign_key_check")?;
        let rows = statement.query_map([], |_| Ok(()))?;
        let mut count = 0_usize;
        for row in rows {
            row?;
            count += 1;
        }
        Ok(count)
    }

    /// Vérifie que le moteur SQLite lié expose FTS5.
    pub fn fts5_available(&self) -> Result<bool, StoreError> {
        let connection = self.lock_store().map_err(StoreError::Migration)?;
        match connection.execute_batch(
            "CREATE VIRTUAL TABLE temp.nemo_fts_probe USING fts5(content); DROP TABLE temp.nemo_fts_probe;",
        ) {
            Ok(()) => Ok(true),
            Err(SqlError::SqliteFailure(_, _)) => Ok(false),
            Err(error) => Err(StoreError::Sqlite(error)),
        }
    }

    fn migrate(connection: &Connection) -> Result<(), StoreError> {
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY NOT NULL, applied_at TEXT NOT NULL
            );",
        )?;
        let applied = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 1)",
            [],
            |row| row.get::<_, bool>(0),
        )?;
        if !applied {
            let transaction = connection.unchecked_transaction()?;
            transaction.execute_batch(MIGRATION_1)?;
            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (1, ?1)",
                params![Utc::now().to_rfc3339()],
            )?;
            transaction.commit()?;
        }

        let search_migration_applied = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 2)",
            [],
            |row| row.get::<_, bool>(0),
        )?;
        if !search_migration_applied {
            let transaction = connection.unchecked_transaction()?;
            transaction.execute_batch(MIGRATION_2)?;
            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (2, ?1)",
                params![Utc::now().to_rfc3339()],
            )?;
            transaction.commit()?;
        }

        let search_titles_migration_applied = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 3)",
            [],
            |row| row.get::<_, bool>(0),
        )?;
        if !search_titles_migration_applied {
            let transaction = connection.unchecked_transaction()?;
            transaction.execute_batch(MIGRATION_3)?;
            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (3, ?1)",
                params![Utc::now().to_rfc3339()],
            )?;
            transaction.commit()?;
        }

        let processing_jobs_migration_applied = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 4)",
            [],
            |row| row.get::<_, bool>(0),
        )?;
        if !processing_jobs_migration_applied {
            let transaction = connection.unchecked_transaction()?;
            transaction.execute_batch(MIGRATION_4)?;
            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (4, ?1)",
                params![Utc::now().to_rfc3339()],
            )?;
            transaction.commit()?;
        }

        let topic_suggestions_migration_applied = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 5)",
            [],
            |row| row.get::<_, bool>(0),
        )?;
        if !topic_suggestions_migration_applied {
            let transaction = connection.unchecked_transaction()?;
            transaction.execute_batch(MIGRATION_5)?;
            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (5, ?1)",
                params![Utc::now().to_rfc3339()],
            )?;
            transaction.commit()?;
        }

        let review_iterations_migration_applied = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 6)",
            [],
            |row| row.get::<_, bool>(0),
        )?;
        if !review_iterations_migration_applied {
            let transaction = connection.unchecked_transaction()?;
            transaction.execute_batch(MIGRATION_6)?;
            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (6, ?1)",
                params![Utc::now().to_rfc3339()],
            )?;
            transaction.commit()?;
        }

        let question_integrity_migration_applied = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 7)",
            [],
            |row| row.get::<_, bool>(0),
        )?;
        if !question_integrity_migration_applied {
            let transaction = connection.unchecked_transaction()?;
            transaction.execute_batch(MIGRATION_7)?;
            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (7, ?1)",
                params![Utc::now().to_rfc3339()],
            )?;
            transaction.commit()?;
        }

        let quiz_attempt_migration_applied = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 8)",
            [],
            |row| row.get::<_, bool>(0),
        )?;
        if !quiz_attempt_migration_applied {
            let transaction = connection.unchecked_transaction()?;
            transaction.execute_batch(MIGRATION_8)?;
            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (8, ?1)",
                params![Utc::now().to_rfc3339()],
            )?;
            transaction.commit()?;
        }

        let lab_report_migration_applied = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 9)",
            [],
            |row| row.get::<_, bool>(0),
        )?;
        if !lab_report_migration_applied {
            connection.pragma_update(None, "foreign_keys", "OFF")?;
            let migration_result = (|| {
                let transaction = connection.unchecked_transaction()?;
                transaction.execute_batch(MIGRATION_9)?;
                transaction.execute(
                    "INSERT INTO schema_migrations(version, applied_at) VALUES (9, ?1)",
                    params![Utc::now().to_rfc3339()],
                )?;
                transaction.commit()?;
                Ok::<(), StoreError>(())
            })();
            let foreign_keys_result = connection.pragma_update(None, "foreign_keys", "ON");
            migration_result?;
            foreign_keys_result?;
            let mut statement = connection.prepare("PRAGMA foreign_key_check")?;
            let mut rows = statement.query([])?;
            if rows.next()?.is_some() {
                return Err(StoreError::Migration(
                    "la migration des provenances de ressources a créé des références invalides"
                        .to_owned(),
                ));
            }
        }

        let material_archival_migration_applied = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 10)",
            [],
            |row| row.get::<_, bool>(0),
        )?;
        if !material_archival_migration_applied {
            let transaction = connection.unchecked_transaction()?;
            transaction.execute_batch(MIGRATION_10)?;
            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (10, ?1)",
                params![Utc::now().to_rfc3339()],
            )?;
            transaction.commit()?;
        }
        Ok(())
    }

    fn lock_store(&self) -> Result<MutexGuard<'_, Connection>, String> {
        self.connection.lock().map_err(|_| "verrou SQLite empoisonné".to_owned())
    }
}

mod academic;
mod context;
mod materials;
mod topics;
mod questions;
mod quiz;
mod review_iterations;
mod processing_jobs;
mod search;

#[cfg(test)]
mod tests;

fn load_quiz_plan(connection: &Connection, id: QuizPlanId) -> CoreResult<Option<QuizPlanRecord>> {
    let stored: Option<(String, String, String)> = connection
        .query_row(
            "SELECT plan_json,created_at,state FROM quiz_plans WHERE id=?1",
            params![id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(map_sql_error)?;
    let Some((plan_json, created_at, state)) = stored else { return Ok(None) };
    if state != "ready" {
        return Err(CoreError::Persistence(format!(
            "plan de quiz {id} non scellé (état `{state}`)"
        )));
    }
    let plan: QuizPlan = serde_json::from_str(&plan_json).map_err(|error| {
        CoreError::Persistence(format!("lecture du plan de quiz {id} : {error}"))
    })?;
    plan.validate()
        .map_err(|error| CoreError::Persistence(format!("plan de quiz {id} invalide : {error}")))?;
    let created_at = DateTime::parse_from_rfc3339(&created_at)
        .map_err(|error| {
            CoreError::Persistence(format!("date de création du plan invalide : {error}"))
        })?
        .with_timezone(&Utc);
    let record = QuizPlanRecord { id, plan, created_at };
    if record.created_at < record.plan.selected_at || record.plan.ordered_questions.is_empty() {
        return Err(CoreError::Persistence("métadonnées de plan de quiz incohérentes".to_owned()));
    }
    Ok(Some(record))
}

fn load_quiz_session_details(
    connection: &Connection,
    id: QuizSessionId,
) -> CoreResult<Option<QuizSessionDetails>> {
    let session = connection
        .query_row(
            "SELECT id,quiz_plan_id,course_id,state,started_at,finished_at,grade_json
         FROM quiz_sessions WHERE id=?1 AND quiz_plan_id IS NOT NULL",
            params![id.to_string()],
            row_to_quiz_session,
        )
        .optional()
        .map_err(map_sql_error)?;
    let Some(session) = session else { return Ok(None) };
    let plan = load_quiz_plan(connection, session.plan_id)?.ok_or_else(|| {
        CoreError::Persistence(format!("plan {} référencé par une session absent", session.plan_id))
    })?;
    let mut statement = connection
        .prepare(
            "SELECT question_id,question_version_id,selected_options_json,elapsed_ms,answered_at
         FROM quiz_answers WHERE quiz_session_id=?1 ORDER BY rowid",
        )
        .map_err(map_sql_error)?;
    let rows = statement
        .query_map(params![id.to_string()], |row| {
            let question_id: String = row.get(0)?;
            let version_id: Option<String> = row.get(1)?;
            let selected_options: String = row.get(2)?;
            let elapsed_ms: Option<i64> = row.get(3)?;
            let answered_at: String = row.get(4)?;
            let version_id = version_id.ok_or_else(|| {
                conversion_error(
                    1,
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "identifiant de version absent pour une session persistée",
                    ),
                )
            })?;
            let selected_option_ids = serde_json::from_str(&selected_options)
                .map_err(|error| conversion_error(2, error))?;
            let elapsed_ms = elapsed_ms
                .map(|value| u64::try_from(value).map_err(|error| conversion_error(3, error)))
                .transpose()?;
            Ok(QuizAnswer {
                question_id: parse_sql_id(0, &question_id)?,
                version_id: parse_sql_id(1, &version_id)?,
                selected_option_ids,
                elapsed_ms,
                answered_at: parse_sql_datetime(4, &answered_at)?,
            })
        })
        .map_err(map_sql_error)?;
    let answers = collect_rows(rows)?;
    let details = QuizSessionDetails { session, plan: plan.plan, answers };
    details.validate().map_err(|error| {
        CoreError::Persistence(format!("session de quiz {id} invalide : {error}"))
    })?;
    Ok(Some(details))
}

fn row_to_quiz_session(row: &Row<'_>) -> rusqlite::Result<QuizSession> {
    let id: String = row.get(0)?;
    let plan_id: String = row.get(1)?;
    let course_id: String = row.get(2)?;
    let state: String = row.get(3)?;
    let started_at: String = row.get(4)?;
    let finished_at: Option<String> = row.get(5)?;
    let grade_json: Option<String> = row.get(6)?;
    let grade = grade_json
        .map(|value| serde_json::from_str(&value).map_err(|error| conversion_error(6, error)))
        .transpose()?;
    let state = match state.as_str() {
        "in_progress" => QuizSessionState::InProgress,
        "completed" => QuizSessionState::Completed,
        "abandoned" => QuizSessionState::Abandoned,
        _ => {
            return Err(conversion_error(
                3,
                std::io::Error::new(std::io::ErrorKind::InvalidData, "état de session inconnu"),
            ));
        }
    };
    let session = QuizSession {
        id: parse_sql_id(0, &id)?,
        plan_id: parse_sql_id(1, &plan_id)?,
        course_id: parse_sql_id(2, &course_id)?,
        state,
        started_at: parse_sql_datetime(4, &started_at)?,
        finished_at: finished_at.map(|value| parse_sql_datetime(5, &value)).transpose()?,
        grade,
    };
    session.validate().map_err(|error| conversion_error(3, error))?;
    Ok(session)
}

fn row_to_review_iteration(row: &Row<'_>) -> rusqlite::Result<ReviewIteration> {
    let id: String = row.get(0)?;
    let state: String = row.get(5)?;
    let cursor: i64 = row.get(6)?;
    let revision_mode: bool = row.get(7)?;
    let items_json: String = row.get(8)?;
    let revision: i64 = row.get(9)?;
    let created_at: String = row.get(10)?;
    let updated_at: String = row.get(11)?;
    let completed_at: Option<String> = row.get(12)?;
    let items = serde_json::from_str(&items_json).map_err(|error| conversion_error(8, error))?;
    Ok(ReviewIteration {
        id: parse_sql_id(0, &id)?,
        kind: row.get(1)?,
        scope_type: row.get(2)?,
        scope_ref: row.get(3)?,
        title: row.get(4)?,
        state: parse_sql_enum(5, &state)?,
        cursor: usize::try_from(cursor).map_err(|error| conversion_error(6, error))?,
        revision_mode,
        items,
        revision: u64::try_from(revision).map_err(|error| conversion_error(9, error))?,
        created_at: parse_sql_datetime(10, &created_at)?,
        updated_at: parse_sql_datetime(11, &updated_at)?,
        completed_at: completed_at.map(|value| parse_sql_datetime(12, &value)).transpose()?,
    })
}

fn row_to_processing_job(row: &Row<'_>) -> rusqlite::Result<ProcessingJob> {
    let id: String = row.get(0)?;
    let target_type: String = row.get(1)?;
    let target_id: String = row.get(2)?;
    let job_type: String = row.get(3)?;
    let state: String = row.get(4)?;
    let stage: Option<String> = row.get(6)?;
    let attempt_count: i64 = row.get(7)?;
    let max_attempts: i64 = row.get(8)?;
    let started_at: Option<String> = row.get(9)?;
    let finished_at: Option<String> = row.get(10)?;
    let error_code: Option<String> = row.get(11)?;
    let error_message: Option<String> = row.get(12)?;
    let created_at: String = row.get(13)?;
    let updated_at: String = row.get(14)?;
    let failure = parse_processing_failure(11, error_code, error_message)?;
    let attempt_count = u32::try_from(attempt_count).map_err(|error| conversion_error(7, error))?;
    let max_attempts = u32::try_from(max_attempts).map_err(|error| conversion_error(8, error))?;
    let target = ProcessingTarget::from_parts(&target_type, &target_id)
        .map_err(|error| conversion_error(1, error))?;

    Ok(ProcessingJob {
        id: parse_sql_id(0, &id)?,
        target,
        job_type: parse_sql_enum(3, &job_type)?,
        state: parse_sql_enum(4, &state)?,
        progress: row.get(5)?,
        stage: stage.map(|value| parse_sql_enum(6, &value)).transpose()?,
        attempt_count,
        max_attempts,
        started_at: started_at.map(|value| parse_sql_datetime(9, &value)).transpose()?,
        finished_at: finished_at.map(|value| parse_sql_datetime(10, &value)).transpose()?,
        failure,
        created_at: parse_sql_datetime(13, &created_at)?,
        updated_at: parse_sql_datetime(14, &updated_at)?,
    })
}

fn row_to_processing_run(row: &Row<'_>) -> rusqlite::Result<ProcessingRun> {
    let id: String = row.get(0)?;
    let job_id: String = row.get(1)?;
    let attempt_number: i64 = row.get(2)?;
    let options_json: String = row.get(6)?;
    let schema_version: Option<String> = row.get(10)?;
    let validation_state: String = row.get(11)?;
    let state: String = row.get(12)?;
    let error_code: Option<String> = row.get(13)?;
    let error_message: Option<String> = row.get(14)?;
    let created_at: String = row.get(15)?;
    let finished_at: Option<String> = row.get(16)?;
    let options =
        serde_json::from_str(&options_json).map_err(|error| conversion_error(6, error))?;
    let attempt_number =
        u32::try_from(attempt_number).map_err(|error| conversion_error(2, error))?;

    Ok(ProcessingRun {
        id: parse_sql_id(0, &id)?,
        job_id: parse_sql_id(1, &job_id)?,
        attempt_number,
        engine: row.get(3)?,
        engine_version: row.get(4)?,
        model_id: row.get(5)?,
        options,
        prompt_version: row.get(7)?,
        input_manifest_path: row.get(8)?,
        output_path: row.get(9)?,
        schema_version,
        validation_state: parse_sql_enum(11, &validation_state)?,
        state: parse_sql_enum(12, &state)?,
        failure: parse_processing_failure(13, error_code, error_message)?,
        created_at: parse_sql_datetime(15, &created_at)?,
        finished_at: finished_at.map(|value| parse_sql_datetime(16, &value)).transpose()?,
    })
}

fn parse_processing_failure(
    index: usize,
    code: Option<String>,
    message: Option<String>,
) -> rusqlite::Result<Option<ProcessingFailure>> {
    match (code, message) {
        (None, None) => Ok(None),
        (Some(code), Some(message)) => ProcessingFailure::new(code, message)
            .map(Some)
            .map_err(|error| conversion_error(index, error)),
        _ => Err(conversion_error(
            index,
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "code et message d'erreur doivent être tous deux renseignés",
            ),
        )),
    }
}

fn collect_rows<T>(rows: impl Iterator<Item = rusqlite::Result<T>>) -> CoreResult<Vec<T>> {
    let mut values = Vec::new();
    for row in rows {
        values.push(row.map_err(map_sql_error)?);
    }
    Ok(values)
}

fn validate_question_payload_scope(
    connection: &Connection,
    course_id: CourseId,
    payload: &QuestionPayload,
) -> CoreResult<()> {
    payload.validate()?;
    validate_topic_course_active(connection, course_id)?;
    let course_id_text = course_id.to_string();
    for topic_id in &payload.topic_ids {
        let topic_course: Option<String> = connection
            .query_row(
                "SELECT course_id FROM topics WHERE id=?1",
                params![topic_id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(map_sql_error)?;
        match topic_course.as_deref() {
            Some(value) if value == course_id_text.as_str() => {}
            Some(_) => {
                return Err(CoreError::Conflict(
                    "une notion de la question appartient à un autre cours".to_owned(),
                ));
            }
            None => {
                return Err(CoreError::NotFound {
                    entity: "topic de question",
                    reference: topic_id.to_string(),
                });
            }
        }
    }
    for proof in &payload.evidence {
        let material_course: Option<String> = connection
            .query_row(
                "SELECT course_id FROM materials WHERE id=?1 AND archived_at IS NULL",
                params![proof.material_id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(map_sql_error)?;
        match material_course.as_deref() {
            Some(value) if value == course_id_text.as_str() => {}
            Some(_) => {
                return Err(CoreError::Conflict(
                    "une preuve de question appartient à un autre cours".to_owned(),
                ));
            }
            None => {
                return Err(CoreError::NotFound {
                    entity: "ressource de preuve",
                    reference: proof.material_id.to_string(),
                });
            }
        }
    }
    Ok(())
}

fn insert_question_version(connection: &Connection, version: &QuestionVersion) -> CoreResult<()> {
    let payload_json = serde_json::to_string(&version.payload).map_err(|error| {
        CoreError::Persistence(format!("sérialisation de la question : {error}"))
    })?;
    connection.execute(
        "INSERT INTO question_versions(id,question_id,version_no,payload_json,state,created_at,approved_at)
         VALUES (?1,?2,?3,?4,?5,?6,NULL)",
        params![
            version.id.to_string(),
            version.question_id.to_string(),
            i64::from(version.version_no),
            payload_json,
            version.state.as_str(),
            version.created_at.to_rfc3339(),
        ],
    ).map_err(map_sql_error)?;
    for option in &version.payload.options {
        connection.execute(
            "INSERT INTO quiz_options(id,question_version_id,option_key,text,is_correct) VALUES (?1,?2,?3,?4,?5)",
            params![
                format!("{}:{}", version.id, option.key),
                version.id.to_string(),
                option.key,
                option.text,
                option.is_correct,
            ],
        ).map_err(map_sql_error)?;
    }
    Ok(())
}

fn insert_question_associations(
    connection: &Connection,
    question_id: QuestionId,
    payload: &QuestionPayload,
) -> CoreResult<()> {
    for topic_id in &payload.topic_ids {
        connection
            .execute(
                "INSERT OR IGNORE INTO question_topics(question_id,topic_id) VALUES (?1,?2)",
                params![question_id.to_string(), topic_id.to_string()],
            )
            .map_err(map_sql_error)?;
    }
    for proof in &payload.evidence {
        let start_ms = proof.start_ms.map(i64::try_from).transpose().map_err(|error| {
            CoreError::Conflict(format!("début de preuve hors limites : {error}"))
        })?;
        let end_ms = proof.end_ms.map(i64::try_from).transpose().map_err(|error| {
            CoreError::Conflict(format!("fin de preuve hors limites : {error}"))
        })?;
        connection.execute(
            "INSERT OR IGNORE INTO question_evidence(question_id,material_id,page_number,start_ms,end_ms)
             VALUES (?1,?2,?3,?4,?5)",
            params![
                question_id.to_string(),
                proof.material_id.to_string(),
                proof.page_number.map(i64::from),
                start_ms,
                end_ms,
            ],
        ).map_err(map_sql_error)?;
    }
    Ok(())
}

fn row_to_year(row: &Row<'_>) -> rusqlite::Result<AcademicYear> {
    let id: String = row.get(0)?;
    let start: Option<String> = row.get(2)?;
    let end: Option<String> = row.get(3)?;
    let created: String = row.get(6)?;
    Ok(AcademicYear {
        id: parse_sql_id(0, &id)?,
        label: row.get(1)?,
        start_date: start.map(|v| parse_sql_date(2, &v)).transpose()?,
        end_date: end.map(|v| parse_sql_date(3, &v)).transpose()?,
        timezone: row.get(4)?,
        is_active: row.get(5)?,
        created_at: parse_sql_datetime(6, &created)?,
    })
}

fn row_to_course(row: &Row<'_>) -> rusqlite::Result<Course> {
    let id: String = row.get(0)?;
    let year: String = row.get(1)?;
    let status: String = row.get(4)?;
    let created: String = row.get(5)?;
    let updated: String = row.get(6)?;
    Ok(Course {
        id: parse_sql_id(0, &id)?,
        academic_year_id: parse_sql_id(1, &year)?,
        name: row.get(2)?,
        slug: row.get(3)?,
        status: parse_sql_enum(4, &status)?,
        created_at: parse_sql_datetime(5, &created)?,
        updated_at: parse_sql_datetime(6, &updated)?,
    })
}

fn row_to_session(row: &Row<'_>) -> rusqlite::Result<Session> {
    let id: String = row.get(0)?;
    let course: String = row.get(1)?;
    let date: String = row.get(2)?;
    let status: String = row.get(4)?;
    let created: String = row.get(6)?;
    let updated: String = row.get(7)?;
    Ok(Session {
        id: parse_sql_id(0, &id)?,
        course_id: parse_sql_id(1, &course)?,
        session_date: parse_sql_date(2, &date)?,
        title: row.get(3)?,
        status: parse_sql_enum(4, &status)?,
        summary: row.get(5)?,
        created_at: parse_sql_datetime(6, &created)?,
        updated_at: parse_sql_datetime(7, &updated)?,
    })
}

fn row_to_material(row: &Row<'_>) -> rusqlite::Result<Material> {
    let id: String = row.get(0)?;
    let course_id: String = row.get(1)?;
    let source_kind: String = row.get(2)?;
    let media_kind: String = row.get(3)?;
    let size_bytes: i64 = row.get(7)?;
    let metadata_json: String = row.get(8)?;
    let created_at: String = row.get(9)?;
    let archived_at: Option<String> = row.get(10)?;
    let size_bytes = u64::try_from(size_bytes).map_err(|error| conversion_error(7, error))?;
    let metadata =
        serde_json::from_str(&metadata_json).map_err(|error| conversion_error(8, error))?;
    Ok(Material {
        id: parse_sql_id(0, &id)?,
        course_id: parse_sql_id(1, &course_id)?,
        source_kind: parse_sql_enum(2, &source_kind)?,
        media_kind: parse_sql_enum(3, &media_kind)?,
        original_name: row.get(4)?,
        stored_path: row.get(5)?,
        sha256: row.get(6)?,
        size_bytes,
        metadata,
        created_at: parse_sql_datetime(9, &created_at)?,
        archived_at: archived_at.map(|value| parse_sql_datetime(10, &value)).transpose()?,
    })
}

fn row_to_question(row: &Row<'_>) -> rusqlite::Result<QuizQuestion> {
    let id: String = row.get(0)?;
    let course_id: String = row.get(1)?;
    let question_type: String = row.get(2)?;
    let active_version_id: Option<String> = row.get(3)?;
    let state: String = row.get(4)?;
    let created_at: String = row.get(5)?;
    Ok(QuizQuestion {
        id: parse_sql_id(0, &id)?,
        course_id: parse_sql_id(1, &course_id)?,
        question_type: parse_sql_enum(2, &question_type)?,
        active_version_id: active_version_id.map(|value| parse_sql_id(3, &value)).transpose()?,
        state: parse_sql_enum(4, &state)?,
        created_at: parse_sql_datetime(5, &created_at)?,
    })
}

fn row_to_question_version(row: &Row<'_>) -> rusqlite::Result<QuestionVersion> {
    let id: String = row.get(0)?;
    let question_id: String = row.get(1)?;
    let version_no: i64 = row.get(2)?;
    let payload_json: String = row.get(3)?;
    let state: String = row.get(4)?;
    let created_at: String = row.get(5)?;
    let approved_at: Option<String> = row.get(6)?;
    let payload =
        serde_json::from_str(&payload_json).map_err(|error| conversion_error(3, error))?;
    let version_no = u32::try_from(version_no).map_err(|error| conversion_error(2, error))?;
    Ok(QuestionVersion {
        id: parse_sql_id(0, &id)?,
        question_id: parse_sql_id(1, &question_id)?,
        version_no,
        payload,
        state: parse_sql_enum(4, &state)?,
        created_at: parse_sql_datetime(5, &created_at)?,
        approved_at: approved_at.map(|value| parse_sql_datetime(6, &value)).transpose()?,
    })
}

fn row_to_topic(row: &Row<'_>) -> rusqlite::Result<Topic> {
    let id: String = row.get(0)?;
    let course_id: String = row.get(1)?;
    let parent_id: Option<String> = row.get(4)?;
    let aliases_json: String = row.get(5)?;
    let review_state: String = row.get(7)?;
    let aliases =
        serde_json::from_str(&aliases_json).map_err(|error| conversion_error(5, error))?;
    Ok(Topic {
        id: parse_sql_id(0, &id)?,
        course_id: parse_sql_id(1, &course_id)?,
        name: row.get(2)?,
        slug: row.get(3)?,
        parent_id: parent_id.map(|value| parse_sql_id(4, &value)).transpose()?,
        aliases,
        description: row.get(6)?,
        review_state: parse_sql_enum(7, &review_state)?,
    })
}

fn row_to_topic_suggestion(row: &Row<'_>) -> rusqlite::Result<TopicSuggestion> {
    let id: String = row.get(0)?;
    let target_session_id: String = row.get(1)?;
    let suggested_topic_id: Option<String> = row.get(3)?;
    let state: String = row.get(6)?;
    let created_at: String = row.get(7)?;
    let evidence_json: String = row.get(9)?;
    let evidence: Vec<TopicSuggestionEvidence> =
        serde_json::from_str(&evidence_json).map_err(|error| conversion_error(9, error))?;
    let confidence: f64 = row.get(5)?;
    Ok(TopicSuggestion {
        id: parse_sql_id(0, &id)?,
        target_session_id: parse_sql_id(1, &target_session_id)?,
        suggested_label: row.get(2)?,
        suggested_topic_id: suggested_topic_id.map(|value| parse_sql_id(3, &value)).transpose()?,
        model_run_id: row.get(4)?,
        confidence,
        state: parse_sql_enum(6, &state)?,
        created_at: parse_sql_datetime(7, &created_at)?,
        reason: row.get(8)?,
        evidence,
    })
}

fn row_to_topic_relation(row: &Row<'_>) -> rusqlite::Result<TopicRelation> {
    let id: String = row.get(0)?;
    let source_topic_id: String = row.get(1)?;
    let target_topic_id: String = row.get(2)?;
    let relation_kind: String = row.get(3)?;
    let origin: String = row.get(4)?;
    let approved_at: Option<String> = row.get(6)?;
    Ok(TopicRelation {
        id: parse_sql_id(0, &id)?,
        source_topic_id: parse_sql_id(1, &source_topic_id)?,
        target_topic_id: parse_sql_id(2, &target_topic_id)?,
        relation_kind: parse_sql_enum(3, &relation_kind)?,
        origin: parse_sql_enum(4, &origin)?,
        confidence: row.get(5)?,
        approved_at: approved_at.map(|value| parse_sql_datetime(6, &value)).transpose()?,
    })
}

fn parse_id<T: FromStr<Err = nemo_domain::DomainError>>(value: &str) -> CoreResult<T> {
    value.parse().map_err(CoreError::from)
}
fn parse_sql_id<T: FromStr<Err = nemo_domain::DomainError>>(
    index: usize,
    value: &str,
) -> rusqlite::Result<T> {
    value.parse().map_err(|error| conversion_error(index, error))
}
fn parse_sql_date(index: usize, value: &str) -> rusqlite::Result<NaiveDate> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|error| conversion_error(index, error))
}
fn parse_sql_datetime(index: usize, value: &str) -> rusqlite::Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .map(|date| date.with_timezone(&Utc))
        .map_err(|error| conversion_error(index, error))
}
fn parse_sql_enum<T: FromStr<Err = nemo_domain::DomainError>>(
    index: usize,
    value: &str,
) -> rusqlite::Result<T> {
    value.parse().map_err(|error| conversion_error(index, error))
}
fn conversion_error(
    index: usize,
    error: impl std::error::Error + Send + Sync + 'static,
) -> SqlError {
    SqlError::FromSqlConversionFailure(index, Type::Text, Box::new(error))
}

fn build_fts_query(query: &str) -> CoreResult<String> {
    let mut terms = Vec::new();
    for term in query.split(|character: char| !character.is_alphanumeric()) {
        if term.is_empty() {
            continue;
        }
        if terms.len() == 16 {
            return Err(CoreError::Conflict(
                "une recherche accepte au maximum 16 termes".to_owned(),
            ));
        }
        if term.chars().count() > 64 {
            return Err(CoreError::Conflict(
                "un terme de recherche ne peut pas dépasser 64 caractères".to_owned(),
            ));
        }
        terms.push(term.to_owned());
    }
    if terms.is_empty() {
        return Err(CoreError::Conflict(
            "la recherche doit contenir au moins un terme alphanumérique".to_owned(),
        ));
    }
    Ok(terms.iter().map(|term| format!("\"{term}\"*")).collect::<Vec<_>>().join(" AND "))
}

fn map_sql_error(error: SqlError) -> CoreError {
    match error {
        SqlError::SqliteFailure(code, message) if code.code == ErrorCode::ConstraintViolation => {
            CoreError::Conflict(message.unwrap_or_else(|| "contrainte SQLite violée".to_owned()))
        }
        other => CoreError::Persistence(other.to_string()),
    }
}
