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

const MIGRATION_1: &str = include_str!("../migrations/0001_foundation.sql");
const MIGRATION_2: &str = include_str!("../migrations/0002_search_index.sql");
const MIGRATION_3: &str = include_str!("../migrations/0003_search_document_titles.sql");
const MIGRATION_4: &str = include_str!("../migrations/0004_processing_job_attempts.sql");
const MIGRATION_5: &str = include_str!("../migrations/0005_topic_suggestion_review.sql");
const MIGRATION_6: &str = include_str!("../migrations/0006_review_iterations.sql");
const MIGRATION_7: &str = include_str!("../migrations/0007_question_version_integrity.sql");
const MIGRATION_8: &str = include_str!("../migrations/0008_quiz_attempt_persistence.sql");
const MIGRATION_9: &str = include_str!("../migrations/0009_lab_report_source.sql");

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
        Ok(())
    }

    fn lock_store(&self) -> Result<MutexGuard<'_, Connection>, String> {
        self.connection.lock().map_err(|_| "verrou SQLite empoisonné".to_owned())
    }
}

impl AcademicRepository for SqliteStore {
    fn create_year(&self, year: &AcademicYear) -> CoreResult<()> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection.execute(
            "INSERT INTO academic_years(id,label,start_date,end_date,timezone,is_active,created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![year.id.to_string(), year.label, year.start_date.map(|v| v.to_string()),
                year.end_date.map(|v| v.to_string()), year.timezone, year.is_active, year.created_at.to_rfc3339()],
        ).map_err(map_sql_error)?;
        Ok(())
    }

    fn list_years(&self) -> CoreResult<Vec<AcademicYear>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection.prepare(
            "SELECT id,label,start_date,end_date,timezone,is_active,created_at FROM academic_years ORDER BY label DESC",
        ).map_err(map_sql_error)?;
        collect_rows(statement.query_map([], row_to_year).map_err(map_sql_error)?)
    }

    fn get_year(&self, id: YearId) -> CoreResult<Option<AcademicYear>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection.query_row(
            "SELECT id,label,start_date,end_date,timezone,is_active,created_at FROM academic_years WHERE id=?1",
            params![id.to_string()], row_to_year,
        ).optional().map_err(map_sql_error)
    }

    fn active_year(&self) -> CoreResult<Option<AcademicYear>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection.query_row(
            "SELECT id,label,start_date,end_date,timezone,is_active,created_at FROM academic_years WHERE is_active=1",
            [], row_to_year,
        ).optional().map_err(map_sql_error)
    }

    fn set_active_year(&self, id: YearId) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection.transaction().map_err(map_sql_error)?;
        let exists = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM academic_years WHERE id=?1)",
                params![id.to_string()],
                |row| row.get::<_, bool>(0),
            )
            .map_err(map_sql_error)?;
        if !exists {
            return Err(CoreError::NotFound {
                entity: "année académique",
                reference: id.to_string(),
            });
        }
        transaction.execute("UPDATE academic_years SET is_active=0", []).map_err(map_sql_error)?;
        transaction
            .execute("UPDATE academic_years SET is_active=1 WHERE id=?1", params![id.to_string()])
            .map_err(map_sql_error)?;
        transaction.execute(
            "UPDATE app_context SET academic_year_id=?1,course_id=NULL,session_id=NULL WHERE singleton_id=1",
            params![id.to_string()],
        ).map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn create_course(&self, course: &Course) -> CoreResult<()> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection
            .execute(
                "INSERT INTO courses(id,academic_year_id,name,slug,status,created_at,updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![
                    course.id.to_string(),
                    course.academic_year_id.to_string(),
                    course.name,
                    course.slug,
                    course.status.as_str(),
                    course.created_at.to_rfc3339(),
                    course.updated_at.to_rfc3339()
                ],
            )
            .map_err(map_sql_error)?;
        Ok(())
    }

    fn update_course(&self, course: &Course) -> CoreResult<()> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let changed = connection
            .execute(
                "UPDATE courses SET name=?1,slug=?2,status=?3,updated_at=?4 WHERE id=?5",
                params![
                    course.name,
                    course.slug,
                    course.status.as_str(),
                    course.updated_at.to_rfc3339(),
                    course.id.to_string()
                ],
            )
            .map_err(map_sql_error)?;
        if changed == 0 {
            return Err(CoreError::NotFound { entity: "cours", reference: course.id.to_string() });
        }
        Ok(())
    }

    fn list_courses(&self, year_id: Option<YearId>) -> CoreResult<Vec<Course>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT id,academic_year_id,name,slug,status,created_at,updated_at FROM courses
             WHERE (?1 IS NULL OR academic_year_id=?1) ORDER BY created_at DESC",
            )
            .map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(params![year_id.map(|value| value.to_string())], row_to_course)
                .map_err(map_sql_error)?,
        )
    }

    fn get_course(&self, id: CourseId) -> CoreResult<Option<Course>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection.query_row(
            "SELECT id,academic_year_id,name,slug,status,created_at,updated_at FROM courses WHERE id=?1",
            params![id.to_string()], row_to_course,
        ).optional().map_err(map_sql_error)
    }

    fn create_session(&self, session: &Session) -> CoreResult<()> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection.execute(
            "INSERT INTO sessions(id,course_id,session_date,title,status,summary,created_at,updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![session.id.to_string(), session.course_id.to_string(), session.session_date.to_string(),
                session.title, session.status.as_str(), session.summary, session.created_at.to_rfc3339(), session.updated_at.to_rfc3339()],
        ).map_err(map_sql_error)?;
        Ok(())
    }

    fn update_session(&self, session: &Session) -> CoreResult<()> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let changed = connection
            .execute(
                "UPDATE sessions SET title=?1,status=?2,summary=?3,updated_at=?4 WHERE id=?5",
                params![
                    session.title,
                    session.status.as_str(),
                    session.summary,
                    session.updated_at.to_rfc3339(),
                    session.id.to_string()
                ],
            )
            .map_err(map_sql_error)?;
        if changed == 0 {
            return Err(CoreError::NotFound {
                entity: "séance",
                reference: session.id.to_string(),
            });
        }
        Ok(())
    }

    fn list_sessions(&self, course_id: Option<CourseId>) -> CoreResult<Vec<Session>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection.prepare(
            "SELECT id,course_id,session_date,title,status,summary,created_at,updated_at FROM sessions
             WHERE (?1 IS NULL OR course_id=?1) ORDER BY session_date DESC,created_at DESC",
        ).map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(params![course_id.map(|value| value.to_string())], row_to_session)
                .map_err(map_sql_error)?,
        )
    }

    fn get_session(&self, id: SessionId) -> CoreResult<Option<Session>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection.query_row(
            "SELECT id,course_id,session_date,title,status,summary,created_at,updated_at FROM sessions WHERE id=?1",
            params![id.to_string()], row_to_session,
        ).optional().map_err(map_sql_error)
    }
}

impl ContextRepository for SqliteStore {
    fn current_context(&self) -> CoreResult<CurrentContext> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let (year, course, session): (Option<String>, Option<String>, Option<String>) = connection.query_row(
            "SELECT academic_year_id,course_id,session_id FROM app_context WHERE singleton_id=1", [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).map_err(map_sql_error)?;
        Ok(CurrentContext {
            academic_year_id: year.map(|value| parse_id::<YearId>(&value)).transpose()?,
            course_id: course.map(|value| parse_id::<CourseId>(&value)).transpose()?,
            session_id: session.map(|value| parse_id::<SessionId>(&value)).transpose()?,
        })
    }

    fn set_current_course(&self, id: CourseId) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection.transaction().map_err(map_sql_error)?;
        let year_id = transaction
            .query_row(
                "SELECT academic_year_id FROM courses WHERE id=?1",
                params![id.to_string()],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(map_sql_error)?
            .ok_or_else(|| CoreError::NotFound { entity: "cours", reference: id.to_string() })?;
        transaction.execute("UPDATE academic_years SET is_active=0", []).map_err(map_sql_error)?;
        transaction
            .execute("UPDATE academic_years SET is_active=1 WHERE id=?1", params![year_id])
            .map_err(map_sql_error)?;
        transaction.execute(
            "UPDATE app_context SET academic_year_id=?1,course_id=?2,session_id=NULL WHERE singleton_id=1",
            params![year_id, id.to_string()],
        ).map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn set_current_session(&self, id: SessionId) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection.transaction().map_err(map_sql_error)?;
        let parent = transaction.query_row(
            "SELECT c.id,c.academic_year_id FROM sessions s JOIN courses c ON c.id=s.course_id WHERE s.id=?1",
            params![id.to_string()], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        ).optional().map_err(map_sql_error)?.ok_or_else(|| CoreError::NotFound {
            entity: "séance", reference: id.to_string(),
        })?;
        transaction.execute("UPDATE academic_years SET is_active=0", []).map_err(map_sql_error)?;
        transaction
            .execute("UPDATE academic_years SET is_active=1 WHERE id=?1", params![parent.1])
            .map_err(map_sql_error)?;
        transaction.execute(
            "UPDATE app_context SET academic_year_id=?1,course_id=?2,session_id=?3 WHERE singleton_id=1",
            params![parent.1, parent.0, id.to_string()],
        ).map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn clear_current_context(&self) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection.transaction().map_err(map_sql_error)?;
        transaction.execute("UPDATE academic_years SET is_active=0", []).map_err(map_sql_error)?;
        transaction.execute(
            "UPDATE app_context SET academic_year_id=NULL,course_id=NULL,session_id=NULL WHERE singleton_id=1",
            [],
        ).map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn record_selection(&self, selected: SelectedReference) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection.transaction().map_err(map_sql_error)?;
        let (kind, id) = match selected {
            SelectedReference::Course(id) => ("course", id.to_string()),
            SelectedReference::Session(id) => ("session", id.to_string()),
        };
        transaction
            .execute(
                "DELETE FROM recent_selections WHERE entity_type=?1 AND entity_id=?2",
                params![kind, id],
            )
            .map_err(map_sql_error)?;
        transaction.execute(
            "INSERT INTO recent_selections(entity_type,entity_id,selected_at) VALUES (?1,?2,?3)",
            params![kind, id, Utc::now().to_rfc3339()],
        ).map_err(map_sql_error)?;
        transaction.execute(
            "DELETE FROM recent_selections WHERE id NOT IN (SELECT id FROM recent_selections ORDER BY selected_at DESC,id DESC LIMIT 20)", [],
        ).map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn recent_selections(&self, limit: usize) -> CoreResult<Vec<SelectedReference>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut statement = connection.prepare(
            "SELECT entity_type,entity_id FROM recent_selections ORDER BY selected_at DESC,id DESC LIMIT ?1",
        ).map_err(map_sql_error)?;
        let rows = statement
            .query_map(params![limit], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(map_sql_error)?;
        let mut result = Vec::new();
        for row in rows {
            let (kind, id) = row.map_err(map_sql_error)?;
            result.push(match kind.as_str() {
                "course" => SelectedReference::Course(parse_id::<CourseId>(&id)?),
                "session" => SelectedReference::Session(parse_id::<SessionId>(&id)?),
                _ => {
                    return Err(CoreError::Persistence(format!(
                        "type de sélection inconnu : {kind}"
                    )));
                }
            });
        }
        Ok(result)
    }
}

impl MaterialRepository for SqliteStore {
    fn find_material_by_hash(
        &self,
        course_id: CourseId,
        sha256: &str,
    ) -> CoreResult<Option<Material>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection
            .query_row(
                "SELECT id,course_id,source_kind,media_kind,original_name,stored_path,sha256,size_bytes,metadata_json,created_at
                 FROM materials WHERE course_id=?1 AND sha256=?2",
                params![course_id.to_string(), sha256.to_ascii_lowercase()],
                row_to_material,
            )
            .optional()
            .map_err(map_sql_error)
    }

    fn get_material(&self, id: MaterialId) -> CoreResult<Option<Material>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection
            .query_row(
                "SELECT id,course_id,source_kind,media_kind,original_name,stored_path,sha256,size_bytes,metadata_json,created_at
                 FROM materials WHERE id=?1",
                params![id.to_string()],
                row_to_material,
            )
            .optional()
            .map_err(map_sql_error)
    }

    fn list_materials(&self, course_id: Option<CourseId>) -> CoreResult<Vec<Material>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection.prepare(
            "SELECT id,course_id,source_kind,media_kind,original_name,stored_path,sha256,size_bytes,metadata_json,created_at
             FROM materials WHERE (?1 IS NULL OR course_id=?1) ORDER BY created_at DESC,id DESC",
        ).map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(params![course_id.map(|value| value.to_string())], row_to_material)
                .map_err(map_sql_error)?,
        )
    }

    fn list_session_materials(&self, session_id: SessionId) -> CoreResult<Vec<Material>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection.prepare(
            "SELECT m.id,m.course_id,m.source_kind,m.media_kind,m.original_name,m.stored_path,m.sha256,m.size_bytes,m.metadata_json,m.created_at
             FROM materials m JOIN session_materials sm ON sm.material_id=m.id
             WHERE sm.session_id=?1 ORDER BY sm.linked_at DESC,m.id",
        ).map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(params![session_id.to_string()], row_to_material)
                .map_err(map_sql_error)?,
        )
    }

    fn register_material(
        &self,
        material: &Material,
        session_id: Option<SessionId>,
    ) -> CoreResult<MaterialRegistration> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;

        let existing = transaction
            .query_row(
                "SELECT id,course_id,source_kind,media_kind,original_name,stored_path,sha256,size_bytes,metadata_json,created_at
                 FROM materials WHERE course_id=?1 AND sha256=?2",
                params![material.course_id.to_string(), material.sha256],
                row_to_material,
            )
            .optional()
            .map_err(map_sql_error)?;

        let (registered, created) = if let Some(existing) = existing {
            (existing, false)
        } else {
            transaction.execute(
                "INSERT INTO materials(id,course_id,source_kind,media_kind,original_name,stored_path,sha256,size_bytes,metadata_json,created_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![
                    material.id.to_string(),
                    material.course_id.to_string(),
                    material.source_kind.as_str(),
                    material.media_kind.as_str(),
                    material.original_name,
                    material.stored_path,
                    material.sha256,
                    i64::try_from(material.size_bytes).map_err(|_| CoreError::Conflict("taille de ressource hors limites SQLite".to_owned()))?,
                    serde_json::to_string(&material.metadata).map_err(|error| CoreError::Persistence(error.to_string()))?,
                    material.created_at.to_rfc3339(),
                ],
            ).map_err(map_sql_error)?;
            (material.clone(), true)
        };

        let session_linked = if let Some(session_id) = session_id {
            link_material_in_transaction(
                &transaction,
                registered.course_id,
                registered.id,
                session_id,
            )?
        } else {
            false
        };
        transaction.commit().map_err(map_sql_error)?;
        Ok(MaterialRegistration { material: registered, created, session_linked })
    }

    fn link_material_to_sessions(
        &self,
        material_id: MaterialId,
        session_ids: &[SessionId],
    ) -> CoreResult<usize> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let course_id = transaction
            .query_row(
                "SELECT course_id FROM materials WHERE id=?1",
                params![material_id.to_string()],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(map_sql_error)?
            .ok_or_else(|| CoreError::NotFound {
                entity: "ressource",
                reference: material_id.to_string(),
            })?;
        let course_id = parse_id::<CourseId>(&course_id)?;
        let mut linked = 0_usize;
        for session_id in session_ids {
            if link_material_in_transaction(&transaction, course_id, material_id, *session_id)? {
                linked += 1;
            }
        }
        transaction.commit().map_err(map_sql_error)?;
        Ok(linked)
    }

    fn unlink_material_from_session(
        &self,
        material_id: MaterialId,
        session_id: SessionId,
    ) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection.transaction().map_err(map_sql_error)?;
        let changed = transaction
            .execute(
                "DELETE FROM session_materials WHERE material_id=?1 AND session_id=?2",
                params![material_id.to_string(), session_id.to_string()],
            )
            .map_err(map_sql_error)?;
        if changed == 0 {
            return Err(CoreError::NotFound {
                entity: "association ressource-séance",
                reference: format!("{} -> {}", material_id, session_id),
            });
        }
        transaction
            .execute(
                "UPDATE sessions SET status='new',updated_at=?1
             WHERE id=?2 AND status='sources_added'
               AND NOT EXISTS(SELECT 1 FROM session_materials WHERE session_id=?2)",
                params![Utc::now().to_rfc3339(), session_id.to_string()],
            )
            .map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn delete_material(&self, material_id: MaterialId) -> CoreResult<bool> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection.transaction().map_err(map_sql_error)?;
        let id = material_id.to_string();
        let exists = transaction
            .query_row("SELECT EXISTS(SELECT 1 FROM materials WHERE id=?1)", params![&id], |row| {
                row.get::<_, bool>(0)
            })
            .map_err(map_sql_error)?;
        if !exists {
            return Ok(false);
        }

        transaction
            .execute("DELETE FROM evidence_refs WHERE material_id=?1", params![&id])
            .map_err(map_sql_error)?;
        transaction
            .execute("DELETE FROM question_evidence WHERE material_id=?1", params![&id])
            .map_err(map_sql_error)?;
        transaction
            .execute("DELETE FROM material_topics WHERE material_id=?1", params![&id])
            .map_err(map_sql_error)?;
        transaction
            .execute("DELETE FROM session_materials WHERE material_id=?1", params![&id])
            .map_err(map_sql_error)?;
        transaction
            .execute(
                "DELETE FROM search_documents WHERE target_type='material' AND target_id=?1",
                params![&id],
            )
            .map_err(map_sql_error)?;
        transaction
            .execute(
                "DELETE FROM tag_suggestions WHERE target_type='material' AND target_id=?1",
                params![&id],
            )
            .map_err(map_sql_error)?;

        let job_ids = transaction
            .prepare("SELECT id FROM processing_jobs WHERE target_type='material' AND target_id=?1")
            .map_err(map_sql_error)?
            .query_map(params![&id], |row| row.get::<_, String>(0))
            .map_err(map_sql_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sql_error)?;
        for job_id in job_ids {
            transaction
                .execute("DELETE FROM processing_runs WHERE job_id=?1", params![&job_id])
                .map_err(map_sql_error)?;
            transaction
                .execute("DELETE FROM processing_jobs WHERE id=?1", params![&job_id])
                .map_err(map_sql_error)?;
        }

        let changed = transaction
            .execute("DELETE FROM materials WHERE id=?1", params![&id])
            .map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(changed == 1)
    }
}

fn link_material_in_transaction(
    transaction: &rusqlite::Transaction<'_>,
    material_course_id: CourseId,
    material_id: MaterialId,
    session_id: SessionId,
) -> CoreResult<bool> {
    let course_status = transaction
        .query_row(
            "SELECT status FROM courses WHERE id=?1",
            params![material_course_id.to_string()],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(map_sql_error)?
        .ok_or_else(|| CoreError::NotFound {
            entity: "cours",
            reference: material_course_id.to_string(),
        })?;
    if course_status == "archived" {
        return Err(CoreError::Conflict(
            "impossible de lier une ressource appartenant à un cours archivé".to_owned(),
        ));
    }

    let (session_course_id, session_status) = transaction
        .query_row(
            "SELECT course_id,status FROM sessions WHERE id=?1",
            params![session_id.to_string()],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(map_sql_error)?
        .ok_or_else(|| CoreError::NotFound {
            entity: "séance",
            reference: session_id.to_string(),
        })?;
    if session_status == "archived" {
        return Err(CoreError::Conflict(
            "impossible de lier une ressource à une séance archivée".to_owned(),
        ));
    }
    let session_course_id = parse_id::<CourseId>(&session_course_id)?;
    if session_course_id != material_course_id {
        return Err(CoreError::Conflict(
            "une ressource ne peut être liée qu'à une séance de son cours propriétaire".to_owned(),
        ));
    }
    let inserted = transaction.execute(
        "INSERT OR IGNORE INTO session_materials(session_id,material_id,role,linked_at) VALUES (?1,?2,'source',?3)",
        params![session_id.to_string(), material_id.to_string(), Utc::now().to_rfc3339()],
    ).map_err(map_sql_error)?;
    if inserted > 0 {
        transaction.execute(
            "UPDATE sessions SET status='sources_added',updated_at=?1 WHERE id=?2 AND status='new'",
            params![Utc::now().to_rfc3339(), session_id.to_string()],
        ).map_err(map_sql_error)?;
    }
    Ok(inserted > 0)
}

impl TopicRepository for SqliteStore {
    fn create_topic(&self, topic: &Topic) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        validate_topic_course_active(&transaction, topic.course_id)?;
        validate_topic_parent(&transaction, topic.course_id, topic.parent_id, Some(topic.id))?;
        validate_topic_terms_unique(&transaction, topic, &[])?;
        let aliases_json = serde_json::to_string(&topic.aliases)
            .map_err(|error| CoreError::Persistence(error.to_string()))?;
        transaction.execute(
            "INSERT INTO topics(id,course_id,name,slug,parent_id,aliases_json,description,review_state)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                topic.id.to_string(),
                topic.course_id.to_string(),
                topic.name,
                topic.slug,
                topic.parent_id.map(|id| id.to_string()),
                aliases_json,
                topic.description,
                topic.review_state.as_str(),
            ],
        ).map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn get_topic(&self, id: TopicId) -> CoreResult<Option<Topic>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection
            .query_row(
                "SELECT id,course_id,name,slug,parent_id,aliases_json,description,review_state
             FROM topics WHERE id=?1",
                params![id.to_string()],
                row_to_topic,
            )
            .optional()
            .map_err(map_sql_error)
    }

    fn list_topics(&self, course_id: CourseId) -> CoreResult<Vec<Topic>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT id,course_id,name,slug,parent_id,aliases_json,description,review_state
             FROM topics WHERE course_id=?1 ORDER BY lower(name),id",
            )
            .map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(params![course_id.to_string()], row_to_topic)
                .map_err(map_sql_error)?,
        )
    }

    fn update_topic(&self, topic: &Topic) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        validate_topic_course_active(&transaction, topic.course_id)?;
        validate_topic_parent(&transaction, topic.course_id, topic.parent_id, Some(topic.id))?;
        validate_topic_terms_unique(&transaction, topic, &[topic.id])?;
        let aliases_json = serde_json::to_string(&topic.aliases)
            .map_err(|error| CoreError::Persistence(error.to_string()))?;
        let changed = transaction.execute(
            "UPDATE topics SET name=?1,slug=?2,parent_id=?3,aliases_json=?4,description=?5,review_state=?6
             WHERE id=?7 AND course_id=?8",
            params![
                topic.name,
                topic.slug,
                topic.parent_id.map(|id| id.to_string()),
                aliases_json,
                topic.description,
                topic.review_state.as_str(),
                topic.id.to_string(),
                topic.course_id.to_string(),
            ],
        ).map_err(map_sql_error)?;
        if changed == 0 {
            return Err(CoreError::NotFound { entity: "topic", reference: topic.id.to_string() });
        }
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn merge_topics(&self, source: TopicId, target: TopicId) -> CoreResult<Topic> {
        if source == target {
            return Err(CoreError::Conflict(
                "un topic ne peut pas être fusionné avec lui-même".to_owned(),
            ));
        }
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let source_topic = transaction
            .query_row(
                "SELECT id,course_id,name,slug,parent_id,aliases_json,description,review_state
             FROM topics WHERE id=?1",
                params![source.to_string()],
                row_to_topic,
            )
            .optional()
            .map_err(map_sql_error)?
            .ok_or_else(|| CoreError::NotFound {
                entity: "topic source",
                reference: source.to_string(),
            })?;
        let mut target_topic = transaction
            .query_row(
                "SELECT id,course_id,name,slug,parent_id,aliases_json,description,review_state
             FROM topics WHERE id=?1",
                params![target.to_string()],
                row_to_topic,
            )
            .optional()
            .map_err(map_sql_error)?
            .ok_or_else(|| CoreError::NotFound {
                entity: "topic cible",
                reference: target.to_string(),
            })?;
        if source_topic.course_id != target_topic.course_id {
            return Err(CoreError::Conflict(
                "les topics à fusionner doivent appartenir au même cours".to_owned(),
            ));
        }
        validate_topic_course_active(&transaction, source_topic.course_id)?;
        // La cible ne peut pas être un descendant de la source : la fusion
        // créerait un cycle dans la hiérarchie parent/enfant.
        if target_topic.parent_id != Some(source_topic.id) {
            validate_topic_parent(
                &transaction,
                target_topic.course_id,
                target_topic.parent_id,
                Some(source_topic.id),
            )?;
        }
        target_topic.absorb_aliases_from(&source_topic)?;
        validate_topic_terms_unique(
            &transaction,
            &target_topic,
            &[source_topic.id, target_topic.id],
        )?;
        if target_topic.parent_id == Some(source_topic.id) {
            target_topic.parent_id =
                source_topic.parent_id.filter(|parent| *parent != target_topic.id);
        }
        let aliases_json = serde_json::to_string(&target_topic.aliases)
            .map_err(|error| CoreError::Persistence(error.to_string()))?;
        transaction
            .execute(
                "UPDATE topics SET aliases_json=?1,parent_id=?2,description=?3 WHERE id=?4",
                params![
                    aliases_json,
                    target_topic.parent_id.map(|id| id.to_string()),
                    target_topic.description,
                    target.to_string(),
                ],
            )
            .map_err(map_sql_error)?;

        transaction.execute(
            "INSERT INTO session_topics(session_id,topic_id,origin,confidence)
             SELECT session_id,?1,origin,confidence FROM session_topics WHERE topic_id=?2
             ON CONFLICT(session_id,topic_id) DO UPDATE SET
               origin=CASE WHEN session_topics.origin='manual' OR excluded.origin='manual'
                           THEN 'manual' ELSE session_topics.origin END,
               confidence=CASE WHEN session_topics.origin='manual' OR excluded.origin='manual'
                               THEN NULL ELSE COALESCE(session_topics.confidence,excluded.confidence) END",
            params![target.to_string(), source.to_string()],
        ).map_err(map_sql_error)?;
        transaction
            .execute("DELETE FROM session_topics WHERE topic_id=?1", params![source.to_string()])
            .map_err(map_sql_error)?;
        transaction.execute(
            "INSERT INTO material_topics(material_id,topic_id,origin,confidence)
             SELECT material_id,?1,origin,confidence FROM material_topics WHERE topic_id=?2
             ON CONFLICT(material_id,topic_id) DO UPDATE SET
               origin=CASE WHEN material_topics.origin='manual' OR excluded.origin='manual'
                           THEN 'manual' ELSE material_topics.origin END,
               confidence=CASE WHEN material_topics.origin='manual' OR excluded.origin='manual'
                               THEN NULL ELSE COALESCE(material_topics.confidence,excluded.confidence) END",
            params![target.to_string(), source.to_string()],
        ).map_err(map_sql_error)?;
        transaction
            .execute("DELETE FROM material_topics WHERE topic_id=?1", params![source.to_string()])
            .map_err(map_sql_error)?;
        transaction
            .execute(
                "INSERT OR IGNORE INTO question_topics(question_id,topic_id)
             SELECT question_id,?1 FROM question_topics WHERE topic_id=?2",
                params![target.to_string(), source.to_string()],
            )
            .map_err(map_sql_error)?;
        transaction
            .execute("DELETE FROM question_topics WHERE topic_id=?1", params![source.to_string()])
            .map_err(map_sql_error)?;

        // Les liens directs source↔cible deviendraient des auto-relations : ils sont écartés.
        transaction
            .execute(
                "DELETE FROM topic_relations
             WHERE (source_topic_id=?1 AND target_topic_id=?2)
                OR (source_topic_id=?2 AND target_topic_id=?1)",
                params![source.to_string(), target.to_string()],
            )
            .map_err(map_sql_error)?;
        transaction
            .execute(
                "UPDATE topic_relations SET source_topic_id=?1 WHERE source_topic_id=?2",
                params![target.to_string(), source.to_string()],
            )
            .map_err(map_sql_error)?;
        transaction
            .execute(
                "UPDATE topic_relations SET target_topic_id=?1 WHERE target_topic_id=?2",
                params![target.to_string(), source.to_string()],
            )
            .map_err(map_sql_error)?;
        // Les enfants de la source sont re-rattachés à la cible avant suppression.
        transaction
            .execute(
                "UPDATE topics SET parent_id=?1 WHERE parent_id=?2 AND id<>?1",
                params![target.to_string(), source.to_string()],
            )
            .map_err(map_sql_error)?;
        // Une fusion peut réunir deux arêtes équivalentes ; on garde la provenance
        // manuelle approuvée lorsqu'elle existe, sinon l'enregistrement le plus stable.
        transaction
            .execute(
                "DELETE FROM topic_relations WHERE id IN (
                SELECT id FROM (
                    SELECT id, ROW_NUMBER() OVER (
                        PARTITION BY source_topic_id,target_topic_id,relation_kind
                        ORDER BY CASE WHEN origin='manual' THEN 0 ELSE 1 END,
                                 CASE WHEN approved_at IS NOT NULL THEN 0 ELSE 1 END, id
                    ) AS duplicate_rank
                    FROM topic_relations
                    WHERE source_topic_id=?1 OR target_topic_id=?1
                ) WHERE duplicate_rank>1
            )",
                params![target.to_string()],
            )
            .map_err(map_sql_error)?;
        transaction
            .execute(
                "UPDATE tag_suggestions SET canonical_topic_id=?1 WHERE canonical_topic_id=?2",
                params![target.to_string(), source.to_string()],
            )
            .map_err(map_sql_error)?;
        transaction
            .execute("DELETE FROM topics WHERE id=?1", params![source.to_string()])
            .map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        // `target_topic` reflète déjà les champs modifiés ; ne pas relire via
        // `self.get_topic` ici, car le mutex de connexion est encore détenu.
        Ok(target_topic)
    }

    fn create_topic_relation(&self, relation: &TopicRelation) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let endpoint_courses: Option<(String, String)> = transaction
            .query_row(
                "SELECT source.course_id,target.course_id
             FROM topics source JOIN topics target ON target.id=?2
             WHERE source.id=?1",
                params![relation.source_topic_id.to_string(), relation.target_topic_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(map_sql_error)?;
        let (source_course, target_course) =
            endpoint_courses.ok_or_else(|| CoreError::NotFound {
                entity: "topic de relation",
                reference: format!("{} → {}", relation.source_topic_id, relation.target_topic_id),
            })?;
        if source_course != target_course {
            return Err(CoreError::Conflict(
                "une relation ne peut relier que des topics du même cours".to_owned(),
            ));
        }
        validate_topic_course_active(&transaction, parse_id::<CourseId>(&source_course)?)?;
        let duplicate = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM topic_relations
             WHERE source_topic_id=?1 AND target_topic_id=?2 AND relation_kind=?3)",
                params![
                    relation.source_topic_id.to_string(),
                    relation.target_topic_id.to_string(),
                    relation.relation_kind.as_str()
                ],
                |row| row.get::<_, bool>(0),
            )
            .map_err(map_sql_error)?;
        if duplicate {
            return Err(CoreError::Conflict("cette relation existe déjà".to_owned()));
        }
        transaction.execute(
            "INSERT INTO topic_relations(id,source_topic_id,target_topic_id,relation_kind,origin,confidence,approved_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                relation.id.to_string(),
                relation.source_topic_id.to_string(),
                relation.target_topic_id.to_string(),
                relation.relation_kind.as_str(),
                relation.origin.as_str(),
                relation.confidence,
                relation.approved_at.map(|value| value.to_rfc3339()),
            ],
        ).map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn list_topic_relations(&self, topic_id: TopicId) -> CoreResult<Vec<TopicRelation>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection.prepare(
            "SELECT id,source_topic_id,target_topic_id,relation_kind,origin,confidence,approved_at
             FROM topic_relations WHERE source_topic_id=?1 OR target_topic_id=?1
             ORDER BY relation_kind,source_topic_id,target_topic_id,id",
        ).map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(params![topic_id.to_string()], row_to_topic_relation)
                .map_err(map_sql_error)?,
        )
    }

    fn attach_topic_to_session(&self, topic_id: TopicId, session_id: SessionId) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let same_course = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM topics t
             JOIN courses c ON c.id=t.course_id
             JOIN sessions s ON s.course_id=t.course_id
             WHERE t.id=?1 AND s.id=?2 AND c.status='active' AND s.status<>'archived')",
                params![topic_id.to_string(), session_id.to_string()],
                |row| row.get::<_, bool>(0),
            )
            .map_err(map_sql_error)?;
        if !same_course {
            return Err(CoreError::Conflict(
                "le topic et la séance doivent appartenir au même cours".to_owned(),
            ));
        }
        transaction.execute(
            "INSERT INTO session_topics(session_id,topic_id,origin,confidence) VALUES (?1,?2,'manual',NULL)
             ON CONFLICT(session_id,topic_id) DO UPDATE SET origin='manual',confidence=NULL",
            params![session_id.to_string(), topic_id.to_string()],
        ).map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn detach_topic_from_session(
        &self,
        topic_id: TopicId,
        session_id: SessionId,
    ) -> CoreResult<()> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let changed = connection
            .execute(
                "DELETE FROM session_topics WHERE topic_id=?1 AND session_id=?2",
                params![topic_id.to_string(), session_id.to_string()],
            )
            .map_err(map_sql_error)?;
        if changed == 0 {
            return Err(CoreError::NotFound {
                entity: "association topic-séance",
                reference: format!("{} / {}", topic_id, session_id),
            });
        }
        Ok(())
    }

    fn attach_topic_to_material(
        &self,
        topic_id: TopicId,
        material_id: MaterialId,
    ) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let same_course = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM topics t
             JOIN courses c ON c.id=t.course_id
             JOIN materials m ON m.course_id=t.course_id
             WHERE t.id=?1 AND m.id=?2 AND c.status='active')",
                params![topic_id.to_string(), material_id.to_string()],
                |row| row.get::<_, bool>(0),
            )
            .map_err(map_sql_error)?;
        if !same_course {
            return Err(CoreError::Conflict(
                "le topic et la ressource doivent appartenir au même cours".to_owned(),
            ));
        }
        transaction.execute(
            "INSERT INTO material_topics(material_id,topic_id,origin,confidence) VALUES (?1,?2,'manual',NULL)
             ON CONFLICT(material_id,topic_id) DO UPDATE SET origin='manual',confidence=NULL",
            params![material_id.to_string(), topic_id.to_string()],
        ).map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn detach_topic_from_material(
        &self,
        topic_id: TopicId,
        material_id: MaterialId,
    ) -> CoreResult<()> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let changed = connection
            .execute(
                "DELETE FROM material_topics WHERE topic_id=?1 AND material_id=?2",
                params![topic_id.to_string(), material_id.to_string()],
            )
            .map_err(map_sql_error)?;
        if changed == 0 {
            return Err(CoreError::NotFound {
                entity: "association topic-ressource",
                reference: format!("{} / {}", topic_id, material_id),
            });
        }
        Ok(())
    }

    fn create_topic_suggestion_run(
        &self,
        run_id: &str,
        provider: &str,
        model: &str,
        input_manifest_path: &str,
        output_path: Option<&str>,
        validation_state: &str,
        created_at: &str,
        suggestions: &[TopicSuggestion],
    ) -> CoreResult<()> {
        if run_id.trim().is_empty()
            || provider.trim().is_empty()
            || model.trim().is_empty()
            || input_manifest_path.trim().is_empty()
            || created_at.trim().is_empty()
            || !matches!(validation_state, "valid" | "invalid" | "failed")
            || (validation_state == "valid" && suggestions.is_empty())
            || (validation_state != "valid" && !suggestions.is_empty())
        {
            return Err(CoreError::Conflict(
                "métadonnées de run de suggestions invalides".to_owned(),
            ));
        }
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let mut unique_targets = HashSet::with_capacity(suggestions.len());
        transaction.execute(
            "INSERT INTO assistance_runs(id,purpose,provider,model,input_manifest_path,output_path,validation_state,created_at)
             VALUES (?1,'topic_suggestions',?2,?3,?4,?5,?6,?7)",
            params![run_id, provider, model, input_manifest_path, output_path, validation_state, created_at],
        ).map_err(map_sql_error)?;
        for suggestion in suggestions {
            let target_key = match (
                suggestion.suggested_topic_id,
                suggestion.suggested_label.as_deref(),
            ) {
                (Some(topic_id), None) => format!("id:{topic_id}"),
                (None, Some(label)) if !label.trim().is_empty() => {
                    format!("label:{}", label.trim().to_lowercase())
                }
                _ => return Err(CoreError::Conflict(
                    "une suggestion doit cibler exactement un topic existant ou un nouveau label"
                        .to_owned(),
                )),
            };
            if suggestion.model_run_id != run_id
                || suggestion.state != TopicSuggestionState::Pending
                || !suggestion.confidence.is_finite()
                || !(0.0..=1.0).contains(&suggestion.confidence)
                || suggestion.evidence.is_empty()
                || suggestion.evidence.len() > 16
                || suggestion.reason.trim().is_empty()
                || !unique_targets.insert(target_key)
            {
                return Err(CoreError::Conflict(
                    "suggestion associée à un run différent, déjà décidée, dupliquée ou invalide"
                        .to_owned(),
                ));
            }
            let session_course: Option<(String, String)> = transaction
                .query_row(
                    "SELECT s.course_id,c.status FROM sessions s JOIN courses c ON c.id=s.course_id
                 WHERE s.id=?1 AND s.status<>'archived'",
                    params![suggestion.target_session_id.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(map_sql_error)?;
            let Some((course_id, course_status)) = session_course else {
                return Err(CoreError::NotFound {
                    entity: "séance cible",
                    reference: suggestion.target_session_id.to_string(),
                });
            };
            if course_status != "active" {
                return Err(CoreError::Conflict(
                    "les suggestions sont interdites dans un cours archivé".to_owned(),
                ));
            }
            let target_session_id = suggestion.target_session_id.to_string();
            for evidence in &suggestion.evidence {
                if evidence
                    .session_id
                    .as_deref()
                    .is_some_and(|value| value != target_session_id.as_str())
                {
                    return Err(CoreError::Conflict(
                        "la séance indiquée par une preuve ne correspond pas à la séance cible"
                            .to_owned(),
                    ));
                }
                let linked_source = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM session_materials WHERE session_id=?1 AND material_id=?2)",
                    params![&target_session_id, &evidence.resource_id],
                    |row| row.get::<_, bool>(0),
                ).map_err(map_sql_error)?;
                if !linked_source {
                    return Err(CoreError::Conflict(
                        "une preuve de suggestion ne provient pas d'une ressource liée à la séance"
                            .to_owned(),
                    ));
                }
            }
            if let Some(topic_id) = suggestion.suggested_topic_id {
                let topic_course: Option<String> = transaction
                    .query_row(
                        "SELECT course_id FROM topics WHERE id=?1 AND review_state='approved'",
                        params![topic_id.to_string()],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(map_sql_error)?;
                if topic_course.as_deref() != Some(course_id.as_str()) {
                    return Err(CoreError::Conflict(
                        "la suggestion référence un topic absent, non approuvé ou hors du cours"
                            .to_owned(),
                    ));
                }
            }
            let evidence_json = serde_json::to_string(&suggestion.evidence).map_err(|error| {
                CoreError::Persistence(format!("sérialisation des preuves de topic : {error}"))
            })?;
            transaction.execute(
                "INSERT INTO tag_suggestions(id,target_type,target_id,suggested_label,canonical_topic_id,model_run_id,confidence,state,created_at,reason,evidence_json)
                 VALUES (?1,'session',?2,?3,?4,?5,?6,'pending',?7,?8,?9)",
                params![
                    suggestion.id.to_string(),
                    suggestion.target_session_id.to_string(),
                    suggestion.suggested_label,
                    suggestion.suggested_topic_id.map(|value| value.to_string()),
                    run_id,
                    suggestion.confidence,
                    suggestion.created_at.to_rfc3339(),
                    suggestion.reason,
                    evidence_json,
                ],
            ).map_err(map_sql_error)?;
        }
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn list_topic_suggestions(
        &self,
        course_id: Option<CourseId>,
        state: Option<TopicSuggestionState>,
    ) -> CoreResult<Vec<TopicSuggestion>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection.prepare(
            "SELECT ts.id,ts.target_id,ts.suggested_label,ts.canonical_topic_id,ts.model_run_id,ts.confidence,ts.state,ts.created_at,ts.reason,ts.evidence_json
             FROM tag_suggestions ts JOIN sessions s ON s.id=ts.target_id
             WHERE ts.target_type='session' AND ts.model_run_id IS NOT NULL AND ts.evidence_json<>'[]'
               AND (?1 IS NULL OR s.course_id=?1) AND (?2 IS NULL OR ts.state=?2)
             ORDER BY ts.created_at DESC,ts.id DESC"
        ).map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(
                    params![
                        course_id.map(|value| value.to_string()),
                        state.map(|value| value.as_str())
                    ],
                    row_to_topic_suggestion,
                )
                .map_err(map_sql_error)?,
        )
    }

    fn get_topic_suggestion(&self, id: TopicSuggestionId) -> CoreResult<Option<TopicSuggestion>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection.query_row(
            "SELECT id,target_id,suggested_label,canonical_topic_id,model_run_id,confidence,state,created_at,reason,evidence_json
             FROM tag_suggestions WHERE id=?1 AND target_type='session' AND model_run_id IS NOT NULL AND evidence_json<>'[]'",
            params![id.to_string()],
            row_to_topic_suggestion,
        ).optional().map_err(map_sql_error)
    }

    fn accept_topic_suggestion(
        &self,
        id: TopicSuggestionId,
        proposed_topic: Option<&Topic>,
    ) -> CoreResult<TopicSuggestion> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let mut suggestion = transaction.query_row(
            "SELECT id,target_id,suggested_label,canonical_topic_id,model_run_id,confidence,state,created_at,reason,evidence_json
             FROM tag_suggestions WHERE id=?1 AND target_type='session' AND model_run_id IS NOT NULL AND evidence_json<>'[]'",
            params![id.to_string()], row_to_topic_suggestion,
        ).optional().map_err(map_sql_error)?
            .ok_or_else(|| CoreError::NotFound { entity: "suggestion topic", reference: id.to_string() })?;
        if suggestion.state != TopicSuggestionState::Pending {
            return Err(CoreError::Conflict(
                "cette suggestion a déjà été acceptée ou rejetée".to_owned(),
            ));
        }
        let (course_id, session_status): (String, String) = transaction
            .query_row(
                "SELECT s.course_id,s.status FROM sessions s JOIN courses c ON c.id=s.course_id
             WHERE s.id=?1 AND c.status='active'",
                params![suggestion.target_session_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(map_sql_error)?
            .ok_or_else(|| {
                CoreError::Conflict("la séance ou son cours n'est plus actif".to_owned())
            })?;
        if session_status == "archived" {
            return Err(CoreError::Conflict(
                "impossible d'accepter une suggestion sur une séance archivée".to_owned(),
            ));
        }
        let topic_id = match suggestion.suggested_topic_id {
            Some(topic_id) => {
                if proposed_topic.is_some() {
                    return Err(CoreError::Conflict(
                        "une suggestion de topic existant ne doit pas recevoir un nouveau topic"
                            .to_owned(),
                    ));
                }
                let topic_course: Option<String> = transaction
                    .query_row(
                        "SELECT course_id FROM topics WHERE id=?1 AND review_state='approved'",
                        params![topic_id.to_string()],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(map_sql_error)?;
                if topic_course.as_deref() != Some(course_id.as_str()) {
                    return Err(CoreError::Conflict(
                        "le topic suggéré n'est plus approuvé dans le cours cible".to_owned(),
                    ));
                }
                topic_id
            }
            None => {
                let topic = proposed_topic.ok_or_else(|| {
                    CoreError::Conflict(
                        "la suggestion d'un nouveau label exige un topic construit".to_owned(),
                    )
                })?;
                if topic.course_id.to_string() != course_id
                    || suggestion.suggested_label.as_deref() != Some(topic.name.as_str())
                {
                    return Err(CoreError::Conflict(
                        "le nouveau topic ne correspond pas au cours ou au label suggéré"
                            .to_owned(),
                    ));
                }
                validate_topic_course_active(&transaction, topic.course_id)?;
                validate_topic_parent(
                    &transaction,
                    topic.course_id,
                    topic.parent_id,
                    Some(topic.id),
                )?;
                validate_topic_terms_unique(&transaction, topic, &[])?;
                let aliases_json = serde_json::to_string(&topic.aliases).map_err(|error| {
                    CoreError::Persistence(format!("sérialisation des alias du topic : {error}"))
                })?;
                transaction.execute(
                    "INSERT INTO topics(id,course_id,name,slug,parent_id,aliases_json,description,review_state)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,'approved')",
                    params![topic.id.to_string(),topic.course_id.to_string(),topic.name,topic.slug,
                        topic.parent_id.map(|value| value.to_string()),aliases_json,topic.description],
                ).map_err(map_sql_error)?;
                topic.id
            }
        };
        transaction.execute(
            "INSERT INTO session_topics(session_id,topic_id,origin,confidence) VALUES (?1,?2,'assistant',?3)
             ON CONFLICT(session_id,topic_id) DO UPDATE SET
               origin=CASE WHEN session_topics.origin='manual' THEN 'manual' ELSE 'assistant' END,
               confidence=CASE WHEN session_topics.origin='manual' THEN NULL ELSE COALESCE(session_topics.confidence,excluded.confidence) END",
            params![suggestion.target_session_id.to_string(),topic_id.to_string(),suggestion.confidence],
        ).map_err(map_sql_error)?;
        transaction.execute(
            "UPDATE tag_suggestions SET canonical_topic_id=?1,state='accepted' WHERE id=?2 AND state='pending'",
            params![topic_id.to_string(),id.to_string()],
        ).map_err(map_sql_error)?;
        suggestion.suggested_topic_id = Some(topic_id);
        suggestion.state = TopicSuggestionState::Accepted;
        transaction.commit().map_err(map_sql_error)?;
        Ok(suggestion)
    }

    fn reject_topic_suggestion(&self, id: TopicSuggestionId) -> CoreResult<TopicSuggestion> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let mut suggestion = transaction.query_row(
            "SELECT id,target_id,suggested_label,canonical_topic_id,model_run_id,confidence,state,created_at,reason,evidence_json
             FROM tag_suggestions WHERE id=?1 AND target_type='session' AND model_run_id IS NOT NULL AND evidence_json<>'[]'",
            params![id.to_string()], row_to_topic_suggestion,
        ).optional().map_err(map_sql_error)?
            .ok_or_else(|| CoreError::NotFound { entity: "suggestion topic", reference: id.to_string() })?;
        if suggestion.state != TopicSuggestionState::Pending {
            return Err(CoreError::Conflict(
                "cette suggestion a déjà été acceptée ou rejetée".to_owned(),
            ));
        }
        transaction
            .execute(
                "UPDATE tag_suggestions SET state='rejected' WHERE id=?1 AND state='pending'",
                params![id.to_string()],
            )
            .map_err(map_sql_error)?;
        suggestion.state = TopicSuggestionState::Rejected;
        transaction.commit().map_err(map_sql_error)?;
        Ok(suggestion)
    }

    fn apply_topic_suggestion_review_actions(
        &self,
        actions: &[TopicSuggestionReviewAction],
    ) -> CoreResult<Vec<TopicSuggestion>> {
        if actions.is_empty() || actions.len() > 500 {
            return Err(CoreError::Conflict(
                "la revue groupée doit contenir entre 1 et 500 décisions".to_owned(),
            ));
        }
        let mut unique_ids = HashSet::with_capacity(actions.len());
        if actions.iter().any(|action| !unique_ids.insert(action.suggestion_id)) {
            return Err(CoreError::Conflict(
                "une suggestion apparaît plusieurs fois dans la revue groupée".to_owned(),
            ));
        }
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let mut suggestions = Vec::with_capacity(actions.len());

        // Prévalidation complète avant toute mutation : un élément périmé annule tout le lot.
        for action in actions {
            let suggestion = transaction.query_row(
                "SELECT id,target_id,suggested_label,canonical_topic_id,model_run_id,confidence,state,created_at,reason,evidence_json
                 FROM tag_suggestions WHERE id=?1 AND target_type='session' AND model_run_id IS NOT NULL AND evidence_json<>'[]'",
                params![action.suggestion_id.to_string()], row_to_topic_suggestion,
            ).optional().map_err(map_sql_error)?
                .ok_or_else(|| CoreError::NotFound { entity: "suggestion topic", reference: action.suggestion_id.to_string() })?;
            let already_applied = matches!(
                (action.action, suggestion.state),
                (TopicSuggestionReviewActionKind::Accept, TopicSuggestionState::Accepted)
                    | (TopicSuggestionReviewActionKind::Reject, TopicSuggestionState::Rejected)
            );
            if suggestion.state != TopicSuggestionState::Pending && !already_applied {
                return Err(CoreError::Conflict(format!(
                    "la suggestion {} a déjà reçu une décision différente",
                    action.suggestion_id.short_ref()
                )));
            }
            if already_applied {
                suggestions.push(suggestion);
                continue;
            }
            match action.action {
                TopicSuggestionReviewActionKind::Reject if action.proposed_topic.is_some() => {
                    return Err(CoreError::Conflict(
                        "une décision de rejet ne peut pas contenir de nouveau topic".to_owned(),
                    ));
                }
                TopicSuggestionReviewActionKind::Accept
                    if suggestion.suggested_topic_id.is_some()
                        && action.proposed_topic.is_some() =>
                {
                    return Err(CoreError::Conflict(
                        "une suggestion de topic existant ne peut pas créer un nouveau topic"
                            .to_owned(),
                    ));
                }
                TopicSuggestionReviewActionKind::Accept
                    if suggestion.suggested_topic_id.is_none()
                        && action.proposed_topic.is_none() =>
                {
                    return Err(CoreError::Conflict(
                        "l'acceptation d'un nouveau label exige un topic validé".to_owned(),
                    ));
                }
                _ => {}
            }
            suggestions.push(suggestion);
        }

        let mut updated = Vec::with_capacity(actions.len());
        for (action, mut suggestion) in actions.iter().zip(suggestions) {
            if matches!(
                (action.action, suggestion.state),
                (TopicSuggestionReviewActionKind::Accept, TopicSuggestionState::Accepted)
                    | (TopicSuggestionReviewActionKind::Reject, TopicSuggestionState::Rejected)
            ) {
                updated.push(suggestion);
                continue;
            }
            match action.action {
                TopicSuggestionReviewActionKind::Reject => {
                    let changed = transaction.execute(
                        "UPDATE tag_suggestions SET state='rejected' WHERE id=?1 AND state='pending'",
                        params![action.suggestion_id.to_string()],
                    ).map_err(map_sql_error)?;
                    if changed != 1 {
                        return Err(CoreError::Conflict(
                            "la suggestion a changé pendant la validation groupée".to_owned(),
                        ));
                    }
                    suggestion.state = TopicSuggestionState::Rejected;
                }
                TopicSuggestionReviewActionKind::Accept => {
                    let (course_id, session_status): (String, String) = transaction.query_row(
                        "SELECT s.course_id,s.status FROM sessions s JOIN courses c ON c.id=s.course_id
                         WHERE s.id=?1 AND c.status='active'",
                        params![suggestion.target_session_id.to_string()],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    ).optional().map_err(map_sql_error)?
                        .ok_or_else(|| CoreError::Conflict("la séance ou son cours n'est plus actif".to_owned()))?;
                    if session_status == "archived" {
                        return Err(CoreError::Conflict(
                            "impossible d'accepter une suggestion sur une séance archivée"
                                .to_owned(),
                        ));
                    }
                    let topic_id = match suggestion.suggested_topic_id {
                        Some(topic_id) => {
                            let topic_course: Option<String> = transaction.query_row(
                                "SELECT course_id FROM topics WHERE id=?1 AND review_state='approved'",
                                params![topic_id.to_string()], |row| row.get(0),
                            ).optional().map_err(map_sql_error)?;
                            if topic_course.as_deref() != Some(course_id.as_str()) {
                                return Err(CoreError::Conflict(
                                    "le topic suggéré n'est plus approuvé dans le cours cible"
                                        .to_owned(),
                                ));
                            }
                            topic_id
                        }
                        None => {
                            let topic = action.proposed_topic.as_ref().ok_or_else(|| {
                                CoreError::Conflict("nouveau topic absent".to_owned())
                            })?;
                            if topic.course_id.to_string() != course_id
                                || suggestion.suggested_label.as_deref()
                                    != Some(topic.name.as_str())
                            {
                                return Err(CoreError::Conflict("le nouveau topic ne correspond pas au cours ou au label suggéré".to_owned()));
                            }
                            validate_topic_course_active(&transaction, topic.course_id)?;
                            validate_topic_parent(
                                &transaction,
                                topic.course_id,
                                topic.parent_id,
                                Some(topic.id),
                            )?;
                            validate_topic_terms_unique(&transaction, topic, &[])?;
                            let aliases_json =
                                serde_json::to_string(&topic.aliases).map_err(|error| {
                                    CoreError::Persistence(format!(
                                        "sérialisation des alias du topic : {error}"
                                    ))
                                })?;
                            transaction.execute(
                                "INSERT INTO topics(id,course_id,name,slug,parent_id,aliases_json,description,review_state)
                                 VALUES (?1,?2,?3,?4,?5,?6,?7,'approved')",
                                params![topic.id.to_string(),topic.course_id.to_string(),topic.name,topic.slug,
                                    topic.parent_id.map(|value| value.to_string()),aliases_json,topic.description],
                            ).map_err(map_sql_error)?;
                            topic.id
                        }
                    };
                    transaction.execute(
                        "INSERT INTO session_topics(session_id,topic_id,origin,confidence) VALUES (?1,?2,'assistant',?3)
                         ON CONFLICT(session_id,topic_id) DO UPDATE SET
                           origin=CASE WHEN session_topics.origin='manual' THEN 'manual' ELSE 'assistant' END,
                           confidence=CASE WHEN session_topics.origin='manual' THEN NULL ELSE COALESCE(session_topics.confidence,excluded.confidence) END",
                        params![suggestion.target_session_id.to_string(),topic_id.to_string(),suggestion.confidence],
                    ).map_err(map_sql_error)?;
                    let changed = transaction.execute(
                        "UPDATE tag_suggestions SET canonical_topic_id=?1,state='accepted' WHERE id=?2 AND state='pending'",
                        params![topic_id.to_string(),action.suggestion_id.to_string()],
                    ).map_err(map_sql_error)?;
                    if changed != 1 {
                        return Err(CoreError::Conflict(
                            "la suggestion a changé pendant la validation groupée".to_owned(),
                        ));
                    }
                    suggestion.suggested_topic_id = Some(topic_id);
                    suggestion.state = TopicSuggestionState::Accepted;
                }
            }
            updated.push(suggestion);
        }
        transaction.commit().map_err(map_sql_error)?;
        Ok(updated)
    }
}

fn validate_topic_terms_unique(
    connection: &Connection,
    candidate: &Topic,
    ignored_ids: &[TopicId],
) -> CoreResult<()> {
    let candidate_terms = std::iter::once(candidate.name.as_str())
        .chain(std::iter::once(candidate.slug.as_str()))
        .chain(candidate.aliases.iter().map(String::as_str))
        .map(str::to_lowercase)
        .collect::<HashSet<_>>();
    let mut statement = connection
        .prepare(
            "SELECT id,course_id,name,slug,parent_id,aliases_json,description,review_state
         FROM topics WHERE course_id=?1",
        )
        .map_err(map_sql_error)?;
    let existing_topics = collect_rows(
        statement
            .query_map(params![candidate.course_id.to_string()], row_to_topic)
            .map_err(map_sql_error)?,
    )?;
    for existing in existing_topics {
        if ignored_ids.contains(&existing.id) {
            continue;
        }
        let mut terms = std::iter::once(existing.name.as_str())
            .chain(std::iter::once(existing.slug.as_str()))
            .chain(existing.aliases.iter().map(String::as_str));
        if terms.any(|term| candidate_terms.contains(&term.to_lowercase())) {
            return Err(CoreError::Conflict(format!(
                "le nom, le slug ou un alias du topic entre en collision avec `{}`",
                existing.name,
            )));
        }
    }
    Ok(())
}

fn validate_topic_course_active(connection: &Connection, course_id: CourseId) -> CoreResult<()> {
    let status: Option<String> = connection
        .query_row(
            "SELECT status FROM courses WHERE id=?1",
            params![course_id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(map_sql_error)?;
    match status.as_deref() {
        Some("active") => Ok(()),
        Some("archived") => Err(CoreError::Conflict(
            "le cours est archivé ; sa taxonomie est en lecture seule".to_owned(),
        )),
        Some(_) => Err(CoreError::Conflict("état du cours non reconnu".to_owned())),
        None => {
            Err(CoreError::NotFound { entity: "cours du topic", reference: course_id.to_string() })
        }
    }
}

fn validate_topic_parent(
    connection: &Connection,
    course_id: CourseId,
    parent_id: Option<TopicId>,
    topic_id: Option<TopicId>,
) -> CoreResult<()> {
    let Some(parent_id) = parent_id else {
        return Ok(());
    };
    if topic_id == Some(parent_id) {
        return Err(CoreError::Conflict("un topic ne peut pas être son propre parent".to_owned()));
    }
    let parent_course: Option<String> = connection
        .query_row(
            "SELECT course_id FROM topics WHERE id=?1",
            params![parent_id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(map_sql_error)?;
    match parent_course {
        Some(parent_course) if parent_course == course_id.to_string() => {}
        Some(_) => {
            return Err(CoreError::Conflict(
                "un topic parent doit appartenir au même cours".to_owned(),
            ));
        }
        None => {
            return Err(CoreError::NotFound {
                entity: "topic parent",
                reference: parent_id.to_string(),
            });
        }
    }
    if let Some(topic_id) = topic_id {
        let creates_cycle = connection
            .query_row(
                "WITH RECURSIVE ancestors(id,parent_id) AS (
                SELECT id,parent_id FROM topics WHERE id=?1
                UNION
                SELECT parent.id,parent.parent_id
                FROM topics parent JOIN ancestors child ON parent.id=child.parent_id
             )
             SELECT EXISTS(SELECT 1 FROM ancestors WHERE id=?2)",
                params![parent_id.to_string(), topic_id.to_string()],
                |row| row.get::<_, bool>(0),
            )
            .map_err(map_sql_error)?;
        if creates_cycle {
            return Err(CoreError::Conflict(
                "la hiérarchie des topics ne peut pas contenir de cycle".to_owned(),
            ));
        }
    }
    Ok(())
}

impl QuestionRepository for SqliteStore {
    fn create_question_draft(
        &self,
        course_id: CourseId,
        payload: &QuestionPayload,
    ) -> CoreResult<(QuizQuestion, QuestionVersion)> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        validate_question_payload_scope(&transaction, course_id, payload)?;

        let question = QuizQuestion {
            id: QuestionId::new(),
            course_id,
            question_type: payload.question_type,
            active_version_id: None,
            state: QuestionState::Draft,
            created_at: Utc::now(),
        };
        let version = QuestionVersion::draft(question.id, 1, payload.clone())?;
        transaction.execute(
            "INSERT INTO quiz_questions(id,course_id,question_type,active_version_id,active_state,created_at)
             VALUES (?1,?2,?3,NULL,'draft',?4)",
            params![
                question.id.to_string(),
                question.course_id.to_string(),
                question.question_type.as_str(),
                question.created_at.to_rfc3339(),
            ],
        ).map_err(map_sql_error)?;
        insert_question_version(&transaction, &version)?;
        insert_question_associations(&transaction, question.id, payload)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok((question, version))
    }

    fn get_question(&self, id: QuestionId) -> CoreResult<Option<QuizQuestion>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection
            .query_row(
                "SELECT id,course_id,question_type,active_version_id,active_state,created_at
             FROM quiz_questions WHERE id=?1",
                params![id.to_string()],
                row_to_question,
            )
            .optional()
            .map_err(map_sql_error)
    }

    fn list_questions(
        &self,
        course_id: Option<CourseId>,
        state: Option<QuestionState>,
        limit: usize,
    ) -> CoreResult<Vec<QuizQuestion>> {
        if limit == 0 || limit > 500 {
            return Err(CoreError::Conflict(
                "la limite de questions doit être comprise entre 1 et 500".to_owned(),
            ));
        }
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT id,course_id,question_type,active_version_id,active_state,created_at
             FROM quiz_questions
             WHERE (?1 IS NULL OR course_id=?1) AND (?2 IS NULL OR active_state=?2)
             ORDER BY created_at DESC,id LIMIT ?3",
            )
            .map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(
                    params![
                        course_id.map(|id| id.to_string()),
                        state.map(|value| value.as_str()),
                        i64::try_from(limit).unwrap_or(500)
                    ],
                    row_to_question,
                )
                .map_err(map_sql_error)?,
        )
    }

    fn get_question_version(&self, id: QuestionVersionId) -> CoreResult<Option<QuestionVersion>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection
            .query_row(
                "SELECT id,question_id,version_no,payload_json,state,created_at,approved_at
             FROM question_versions WHERE id=?1",
                params![id.to_string()],
                row_to_question_version,
            )
            .optional()
            .map_err(map_sql_error)
    }

    fn list_question_versions(&self, question_id: QuestionId) -> CoreResult<Vec<QuestionVersion>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT id,question_id,version_no,payload_json,state,created_at,approved_at
             FROM question_versions WHERE question_id=?1 ORDER BY version_no DESC",
            )
            .map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(params![question_id.to_string()], row_to_question_version)
                .map_err(map_sql_error)?,
        )
    }

    fn create_question_revision(
        &self,
        question_id: QuestionId,
        payload: &QuestionPayload,
    ) -> CoreResult<QuestionVersion> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let question = transaction
            .query_row(
                "SELECT id,course_id,question_type,active_version_id,active_state,created_at
             FROM quiz_questions WHERE id=?1",
                params![question_id.to_string()],
                row_to_question,
            )
            .optional()
            .map_err(map_sql_error)?
            .ok_or_else(|| CoreError::NotFound {
                entity: "question",
                reference: question_id.to_string(),
            })?;
        if question.state == QuestionState::Archived {
            return Err(CoreError::Conflict(
                "une question archivée ne peut pas recevoir de nouvelle version".to_owned(),
            ));
        }
        if payload.question_type != question.question_type {
            return Err(CoreError::Conflict(
                "le type d'une question est immuable entre ses versions".to_owned(),
            ));
        }
        validate_question_payload_scope(&transaction, question.course_id, payload)?;
        let last_version: i64 = transaction
            .query_row(
                "SELECT COALESCE(MAX(version_no),0) FROM question_versions WHERE question_id=?1",
                params![question_id.to_string()],
                |row| row.get(0),
            )
            .map_err(map_sql_error)?;
        let version_no = u32::try_from(last_version + 1).map_err(|error| {
            CoreError::Persistence(format!("numéro de version hors limites : {error}"))
        })?;
        let version = QuestionVersion::draft(question_id, version_no, payload.clone())?;
        insert_question_version(&transaction, &version)?;
        insert_question_associations(&transaction, question_id, payload)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(version)
    }

    fn transition_question_version(
        &self,
        version_id: QuestionVersionId,
        next_state: QuestionVersionState,
    ) -> CoreResult<QuestionVersion> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let mut version = transaction
            .query_row(
                "SELECT id,question_id,version_no,payload_json,state,created_at,approved_at
             FROM question_versions WHERE id=?1",
                params![version_id.to_string()],
                row_to_question_version,
            )
            .optional()
            .map_err(map_sql_error)?
            .ok_or_else(|| CoreError::NotFound {
                entity: "question version",
                reference: version_id.to_string(),
            })?;
        version.transition_to(next_state)?;
        transaction
            .execute(
                "UPDATE question_versions SET state=?1,approved_at=?2 WHERE id=?3",
                params![
                    version.state.as_str(),
                    version.approved_at.map(|value| value.to_rfc3339()),
                    version.id.to_string()
                ],
            )
            .map_err(map_sql_error)?;
        if next_state == QuestionVersionState::Approved {
            transaction.execute(
                "UPDATE quiz_questions SET active_version_id=?1,active_state='active' WHERE id=?2",
                params![version.id.to_string(), version.question_id.to_string()],
            ).map_err(map_sql_error)?;
        } else if next_state == QuestionVersionState::Archived {
            transaction
                .execute(
                    "UPDATE quiz_questions SET active_version_id=NULL,active_state='disabled'
                 WHERE id=?1 AND active_version_id=?2",
                    params![version.question_id.to_string(), version.id.to_string()],
                )
                .map_err(map_sql_error)?;
        }
        transaction.commit().map_err(map_sql_error)?;
        Ok(version)
    }

    fn apply_question_version_review_actions(
        &self,
        actions: &[QuestionVersionReviewAction],
    ) -> CoreResult<Vec<QuestionVersion>> {
        if actions.len() > 500 {
            return Err(CoreError::Conflict(
                "une revue ne peut pas traiter plus de 500 versions à la fois".to_owned(),
            ));
        }
        if actions.is_empty() {
            return Ok(Vec::new());
        }
        let mut seen = HashSet::with_capacity(actions.len());
        if actions.iter().any(|action| !seen.insert(action.version_id)) {
            return Err(CoreError::Conflict(
                "une version ne peut recevoir qu'une seule décision par revue".to_owned(),
            ));
        }

        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let mut reviewed = Vec::with_capacity(actions.len());

        for action in actions {
            let mut version = transaction
                .query_row(
                    "SELECT id,question_id,version_no,payload_json,state,created_at,approved_at
                     FROM question_versions WHERE id=?1",
                    params![action.version_id.to_string()],
                    row_to_question_version,
                )
                .optional()
                .map_err(map_sql_error)?
                .ok_or_else(|| CoreError::NotFound {
                    entity: "question version",
                    reference: action.version_id.to_string(),
                })?;
            version.payload.validate()?;

            let question = transaction
                .query_row(
                    "SELECT id,course_id,question_type,active_version_id,active_state,created_at
                     FROM quiz_questions WHERE id=?1",
                    params![version.question_id.to_string()],
                    row_to_question,
                )
                .optional()
                .map_err(map_sql_error)?
                .ok_or_else(|| CoreError::NotFound {
                    entity: "question",
                    reference: version.question_id.to_string(),
                })?;
            if question.state == QuestionState::Archived {
                return Err(CoreError::Conflict(
                    "une question archivée ne peut plus être revue".to_owned(),
                ));
            }

            // Une confirmation peut être relancée après un arrêt survenu juste après le commit.
            // Une décision déjà appliquée est un no-op, même si une révision plus récente existe.
            let already_applied = matches!(
                (action.action, version.state),
                (QuestionVersionReviewActionKind::Approve, QuestionVersionState::Approved)
                    | (QuestionVersionReviewActionKind::Reject, QuestionVersionState::Rejected)
            );
            if already_applied {
                reviewed.push(version);
                continue;
            }

            let course_status: String = transaction
                .query_row(
                    "SELECT status FROM courses WHERE id=?1",
                    params![question.course_id.to_string()],
                    |row| row.get(0),
                )
                .map_err(map_sql_error)?;
            if course_status == CourseStatus::Archived.as_str() {
                return Err(CoreError::Conflict(
                    "un cours archivé ne peut plus recevoir de questions approuvées".to_owned(),
                ));
            }

            let latest_version_no: i64 = transaction
                .query_row(
                    "SELECT COALESCE(MAX(version_no),0) FROM question_versions WHERE question_id=?1",
                    params![version.question_id.to_string()],
                    |row| row.get(0),
                )
                .map_err(map_sql_error)?;
            if i64::from(version.version_no) != latest_version_no {
                return Err(CoreError::Conflict(format!(
                    "la version v{} est obsolète ; seule la dernière version v{} peut être revue",
                    version.version_no, latest_version_no
                )));
            }

            if action.action == QuestionVersionReviewActionKind::Approve
                && version.state == QuestionVersionState::Draft
            {
                version.transition_to(QuestionVersionState::PendingReview)?;
                transaction
                    .execute(
                        "UPDATE question_versions SET state='pending_review',approved_at=NULL WHERE id=?1",
                        params![version.id.to_string()],
                    )
                    .map_err(map_sql_error)?;
            }

            let next_state = match action.action {
                QuestionVersionReviewActionKind::Approve => QuestionVersionState::Approved,
                QuestionVersionReviewActionKind::Reject => QuestionVersionState::Rejected,
            };
            version.transition_to(next_state)?;
            transaction
                .execute(
                    "UPDATE question_versions SET state=?1,approved_at=?2 WHERE id=?3",
                    params![
                        version.state.as_str(),
                        version.approved_at.map(|value| value.to_rfc3339()),
                        version.id.to_string(),
                    ],
                )
                .map_err(map_sql_error)?;

            if action.action == QuestionVersionReviewActionKind::Approve {
                transaction
                    .execute(
                        "UPDATE quiz_questions SET active_version_id=?1,active_state='active' WHERE id=?2",
                        params![version.id.to_string(), version.question_id.to_string()],
                    )
                    .map_err(map_sql_error)?;
            }
            reviewed.push(version);
        }

        transaction.commit().map_err(map_sql_error)?;
        Ok(reviewed)
    }

    fn archive_question(&self, question_id: QuestionId) -> CoreResult<QuizQuestion> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let question = transaction
            .query_row(
                "SELECT id,course_id,question_type,active_version_id,active_state,created_at
                 FROM quiz_questions WHERE id=?1",
                params![question_id.to_string()],
                row_to_question,
            )
            .optional()
            .map_err(map_sql_error)?
            .ok_or_else(|| CoreError::NotFound {
                entity: "question",
                reference: question_id.to_string(),
            })?;
        if question.state == QuestionState::Archived {
            transaction.commit().map_err(map_sql_error)?;
            return Ok(question);
        }

        // The migration trigger checks each allowed state transition. Keeping
        // approved_at preserves the fact that an archived version was once approved.
        transaction
            .execute(
                "UPDATE question_versions SET state='archived'
                 WHERE question_id=?1 AND state <> 'archived'",
                params![question_id.to_string()],
            )
            .map_err(map_sql_error)?;
        transaction
            .execute(
                "UPDATE quiz_questions
                 SET active_version_id=NULL,active_state='archived' WHERE id=?1",
                params![question_id.to_string()],
            )
            .map_err(map_sql_error)?;
        let archived = transaction
            .query_row(
                "SELECT id,course_id,question_type,active_version_id,active_state,created_at
                 FROM quiz_questions WHERE id=?1",
                params![question_id.to_string()],
                row_to_question,
            )
            .map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(archived)
    }
}

impl QuizRepository for SqliteStore {
    fn create_quiz_plan(&self, record: &QuizPlanRecord) -> CoreResult<()> {
        record.plan.validate().map_err(|error| CoreError::Conflict(error.to_string()))?;
        if record.plan.ordered_questions.is_empty() {
            return Err(CoreError::Conflict(
                "un plan sans question ne peut pas être enregistré".to_owned(),
            ));
        }
        if record.created_at < record.plan.selected_at {
            return Err(CoreError::Conflict(
                "la date d'enregistrement d'un plan ne peut précéder sa sélection".to_owned(),
            ));
        }
        let plan_json = serde_json::to_string(&record.plan).map_err(|error| {
            CoreError::Persistence(format!("sérialisation du plan de quiz : {error}"))
        })?;
        let scope_json = serde_json::to_string(&serde_json::json!({
            "course_id": record.plan.course_id,
            "topic_ids": record.plan.requested_topic_ids,
            "requested_count": record.plan.requested_count,
        }))
        .map_err(|error| {
            CoreError::Persistence(format!("sérialisation du périmètre du quiz : {error}"))
        })?;
        let course_id_text = record.plan.course_id.to_string();
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;

        let existing: Option<String> = transaction
            .query_row(
                "SELECT plan_json FROM quiz_plans WHERE id=?1",
                params![record.id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(map_sql_error)?;
        if let Some(existing) = existing {
            if existing == plan_json {
                transaction.commit().map_err(map_sql_error)?;
                return Ok(());
            }
            return Err(CoreError::Conflict(
                "cet identifiant de plan est déjà associé à un contenu différent".to_owned(),
            ));
        }

        let course_status: Option<String> = transaction
            .query_row(
                "SELECT status FROM courses WHERE id=?1",
                params![record.plan.course_id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(map_sql_error)?;
        match course_status.as_deref() {
            Some(status) if status != CourseStatus::Archived.as_str() => {}
            Some(_) => {
                return Err(CoreError::Conflict(
                    "un cours archivé ne peut pas recevoir de nouveau plan de quiz".to_owned(),
                ));
            }
            None => {
                return Err(CoreError::NotFound {
                    entity: "cours du quiz",
                    reference: record.plan.course_id.to_string(),
                });
            }
        }

        for question_id in &record.plan.candidate_question_ids {
            let candidate_course: Option<String> = transaction
                .query_row(
                    "SELECT course_id FROM quiz_questions q
                 WHERE q.id=?1 AND q.active_state='active'
                   AND NOT EXISTS (
                     SELECT 1 FROM question_reports r
                     WHERE r.question_id=q.id AND r.state='pending'
                   )",
                    params![question_id.to_string()],
                    |row| row.get(0),
                )
                .optional()
                .map_err(map_sql_error)?;
            match candidate_course.as_deref() {
                Some(value) if value == course_id_text.as_str() => {}
                Some(_) => {
                    return Err(CoreError::Conflict(format!(
                        "la question candidate {question_id} n'appartient pas au cours du plan"
                    )));
                }
                None => {
                    return Err(CoreError::Conflict(format!(
                        "la question candidate {question_id} n'est plus active"
                    )));
                }
            }
        }

        for planned in &record.plan.ordered_questions {
            let stored: Option<StoredQuizQuestionVersion> = transaction.query_row(
                "SELECT q.course_id,q.active_state,v.version_no,v.state,v.payload_json,v.approved_at,v.created_at
                 FROM quiz_questions q
                 JOIN question_versions v ON v.id=q.active_version_id
                 WHERE q.id=?1 AND v.id=?2 AND v.question_id=q.id",
                params![planned.question_id.to_string(), planned.version_id.to_string()],
                |row| Ok(StoredQuizQuestionVersion {
                    course_id: row.get(0)?,
                    question_state: row.get(1)?,
                    version_no: row.get(2)?,
                    version_state: row.get(3)?,
                    payload_json: row.get(4)?,
                    approved_at: row.get(5)?,
                    created_at: row.get(6)?,
                }),
            ).optional().map_err(map_sql_error)?;
            let Some(StoredQuizQuestionVersion {
                course_id,
                question_state,
                version_no,
                version_state,
                payload_json,
                approved_at,
                created_at,
            }) = stored
            else {
                return Err(CoreError::Conflict(format!(
                    "la version sélectionnée {} n'est plus la version active de {}",
                    planned.version_id, planned.question_id
                )));
            };
            if course_id != course_id_text
                || question_state != QuestionState::Active.as_str()
                || version_state != QuestionVersionState::Approved.as_str()
                || u32::try_from(version_no).ok() != Some(planned.version_no)
            {
                return Err(CoreError::Conflict(format!(
                    "la question {} ou sa version approuvée a changé depuis la sélection",
                    planned.question_id
                )));
            }
            let stored_payload: QuestionPayload =
                serde_json::from_str(&payload_json).map_err(|error| {
                    CoreError::Persistence(format!(
                        "lecture du payload de {} : {error}",
                        planned.question_id
                    ))
                })?;
            stored_payload.validate()?;
            if stored_payload != planned.payload {
                return Err(CoreError::Conflict(format!(
                    "le contenu de la version {} diffère du plan",
                    planned.version_id
                )));
            }
            let created_at = parse_sql_datetime(0, &created_at)
                .map_err(|error| CoreError::Persistence(error.to_string()))?;
            let approved_at = approved_at
                .map(|value| parse_sql_datetime(0, &value))
                .transpose()
                .map_err(|error| CoreError::Persistence(error.to_string()))?;
            if created_at > record.plan.selected_at
                || approved_at
                    .is_none_or(|value| value > record.plan.selected_at || value < created_at)
            {
                return Err(CoreError::Conflict(format!(
                    "les dates de la version {} sont incompatibles avec l'instant de sélection",
                    planned.version_id
                )));
            }
        }

        transaction.execute(
            "INSERT INTO quiz_plans(id,scope_json,intent_text,strategy,model_run_id,plan_json,state,created_at)
             VALUES (?1,?2,?3,'deterministic',NULL,?4,'building',?5)",
            params![record.id.to_string(), scope_json, record.plan.intent, plan_json, record.created_at.to_rfc3339()],
        ).map_err(map_sql_error)?;
        for (index, planned) in record.plan.ordered_questions.iter().enumerate() {
            let position = i64::try_from(index + 1).map_err(|error| {
                CoreError::Persistence(format!("position de question hors limites : {error}"))
            })?;
            let rationale = serde_json::to_string(&planned.rationale).map_err(|error| {
                CoreError::Persistence(format!("sérialisation de la justification : {error}"))
            })?;
            transaction.execute(
                "INSERT INTO quiz_plan_questions(quiz_plan_id,question_id,question_version_id,position,selection_reason)
                 VALUES (?1,?2,?3,?4,?5)",
                params![record.id.to_string(), planned.question_id.to_string(), planned.version_id.to_string(), position, rationale],
            ).map_err(map_sql_error)?;
        }
        let sealed = transaction
            .execute(
                "UPDATE quiz_plans SET state='ready' WHERE id=?1 AND state='building'",
                params![record.id.to_string()],
            )
            .map_err(map_sql_error)?;
        if sealed != 1 {
            return Err(CoreError::Conflict(
                "le plan de quiz n'a pas pu être scellé après l'enregistrement de ses questions"
                    .to_owned(),
            ));
        }
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn get_quiz_plan(&self, id: QuizPlanId) -> CoreResult<Option<QuizPlanRecord>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        load_quiz_plan(&connection, id)
    }

    fn create_quiz_session(&self, session: &QuizSession) -> CoreResult<QuizSessionDetails> {
        session.validate().map_err(|error| CoreError::Conflict(error.to_string()))?;
        if session.state != QuizSessionState::InProgress
            || session.finished_at.is_some()
            || session.grade.is_some()
        {
            return Err(CoreError::Conflict(
                "une nouvelle session doit être en cours, sans date de fin ni correction"
                    .to_owned(),
            ));
        }
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let plan = load_quiz_plan(&transaction, session.plan_id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "plan de quiz", reference: session.plan_id.to_string() }
        })?;
        if plan.plan.course_id != session.course_id || plan.plan.ordered_questions.is_empty() {
            return Err(CoreError::Conflict(
                "le plan ne correspond pas à la session ou ne contient aucune question".to_owned(),
            ));
        }
        if session.started_at < plan.plan.selected_at {
            return Err(CoreError::Conflict(
                "une session ne peut pas commencer avant la sélection du plan".to_owned(),
            ));
        }
        let existing = load_quiz_session_details(&transaction, session.id)?;
        if let Some(existing) = existing {
            let same_identity = existing.session.id == session.id
                && existing.session.plan_id == session.plan_id
                && existing.session.course_id == session.course_id
                && existing.session.started_at == session.started_at;
            if same_identity {
                transaction.commit().map_err(map_sql_error)?;
                return Ok(existing);
            }
            return Err(CoreError::Conflict(
                "cet identifiant de session est déjà utilisé".to_owned(),
            ));
        }
        // Un plan peut être relu après une révision : sa version exacte reste valable
        // tant que cette version est encore approuvée et que la question n'est pas signalée.
        for planned in &plan.plan.ordered_questions {
            let eligible: bool = transaction
                .query_row(
                    "SELECT EXISTS(
                   SELECT 1 FROM quiz_plan_questions pq
                   JOIN quiz_questions q ON q.id=pq.question_id
                   JOIN question_versions v ON v.id=pq.question_version_id AND v.question_id=q.id
                   WHERE pq.quiz_plan_id=?1 AND pq.question_id=?2 AND pq.question_version_id=?3
                     AND q.course_id=?4 AND q.active_state='active' AND v.state='approved'
                     AND NOT EXISTS (
                       SELECT 1 FROM question_reports r
                       WHERE r.question_id=q.id AND r.state='pending'
                     )
                 )",
                    params![
                        session.plan_id.to_string(),
                        planned.question_id.to_string(),
                        planned.version_id.to_string(),
                        session.course_id.to_string()
                    ],
                    |row| row.get(0),
                )
                .map_err(map_sql_error)?;
            if !eligible {
                return Err(CoreError::Conflict(format!(
                    "la question {} n'est plus approuvée, active ou disponible après signalement",
                    planned.question_id
                )));
            }
        }
        let selected_topics_json =
            serde_json::to_string(&plan.plan.requested_topic_ids).map_err(|error| {
                CoreError::Persistence(format!("sérialisation des thèmes de session : {error}"))
            })?;
        let question_count = i64::try_from(plan.plan.question_count()).map_err(|error| {
            CoreError::Persistence(format!("nombre de questions hors limites : {error}"))
        })?;
        transaction.execute(
            "INSERT INTO quiz_sessions(id,course_id,selected_topics_json,question_count,started_at,finished_at,
                                       quiz_plan_id,state,grade_json,correct_count,score_basis_points,elapsed_total_ms)
             VALUES (?1,?2,?3,?4,?5,NULL,?6,'in_progress',NULL,NULL,NULL,NULL)",
            params![session.id.to_string(), session.course_id.to_string(), selected_topics_json,
                question_count, session.started_at.to_rfc3339(), session.plan_id.to_string()],
        ).map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        // `connection` détient déjà le mutex : réutiliser la garde après le commit
        // évite de tenter un second verrouillage de la même connexion.
        load_quiz_session_details(&connection, session.id)?.ok_or_else(|| {
            CoreError::Persistence("la session créée est introuvable après commit".to_owned())
        })
    }

    fn get_quiz_session(&self, id: QuizSessionId) -> CoreResult<Option<QuizSessionDetails>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        load_quiz_session_details(&connection, id)
    }

    fn record_quiz_answer(
        &self,
        session_id: QuizSessionId,
        answer: &QuizAnswer,
    ) -> CoreResult<GradedAnswer> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let details = load_quiz_session_details(&transaction, session_id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "session de quiz", reference: session_id.to_string() }
        })?;
        if let Some(existing) =
            details.answers.iter().find(|existing| existing.question_id == answer.question_id)
        {
            if existing == answer {
                let graded = grade_answer(&details.plan, existing)
                    .map_err(|error| CoreError::Conflict(error.to_string()))?;
                transaction.commit().map_err(map_sql_error)?;
                return Ok(graded);
            }
            return Err(CoreError::Conflict(format!(
                "une réponse différente est déjà enregistrée pour la question {}",
                answer.question_id
            )));
        }
        if details.session.state != QuizSessionState::InProgress {
            return Err(CoreError::Conflict(
                "la session de quiz n'est plus ouverte aux réponses".to_owned(),
            ));
        }
        if answer.answered_at < details.session.started_at || answer.answered_at > Utc::now() {
            return Err(CoreError::Conflict(
                "la réponse est horodatée hors de la fenêtre temporelle de la session".to_owned(),
            ));
        }
        let graded = grade_answer(&details.plan, answer)
            .map_err(|error| CoreError::Conflict(error.to_string()))?;
        let planned = details
            .plan
            .ordered_questions
            .iter()
            .find(|item| item.question_id == answer.question_id)
            .ok_or_else(|| {
                CoreError::Conflict("la réponse vise une question hors plan".to_owned())
            })?;
        let version_number: i64 = transaction
            .query_row(
                "SELECT version_no FROM question_versions WHERE id=?1 AND question_id=?2",
                params![answer.version_id.to_string(), answer.question_id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(map_sql_error)?
            .ok_or_else(|| {
                CoreError::Conflict("la version exacte de la réponse est introuvable".to_owned())
            })?;
        if u32::try_from(version_number).ok() != Some(planned.version_no) {
            return Err(CoreError::Conflict(
                "le numéro de version de la réponse ne correspond pas au plan".to_owned(),
            ));
        }
        let elapsed_ms = answer.elapsed_ms.map(i64::try_from).transpose().map_err(|error| {
            CoreError::Conflict(format!("durée de réponse hors limites : {error}"))
        })?;
        let selected_json =
            serde_json::to_string(&answer.selected_option_ids).map_err(|error| {
                CoreError::Persistence(format!("sérialisation des options sélectionnées : {error}"))
            })?;
        let grade_json = serde_json::to_string(&graded).map_err(|error| {
            CoreError::Persistence(format!("sérialisation de la correction : {error}"))
        })?;
        let answer_id = format!("{}:{}", session_id, answer.question_id);
        transaction.execute(
            "INSERT INTO quiz_answers(id,quiz_session_id,question_id,question_version,selected_options_json,
                                      is_correct,elapsed_ms,answered_at,question_version_id,grade_json)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![answer_id, session_id.to_string(), answer.question_id.to_string(), version_number,
                selected_json, graded.is_correct, elapsed_ms, answer.answered_at.to_rfc3339(),
                answer.version_id.to_string(), grade_json],
        ).map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(graded)
    }

    fn complete_quiz_session(&self, id: QuizSessionId) -> CoreResult<QuizSessionDetails> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let details = load_quiz_session_details(&transaction, id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "session de quiz", reference: id.to_string() }
        })?;
        if details.session.state == QuizSessionState::Completed {
            transaction.commit().map_err(map_sql_error)?;
            return Ok(details);
        }
        if details.session.state != QuizSessionState::InProgress {
            return Err(CoreError::Conflict(
                "une session abandonnée ne peut pas être terminée".to_owned(),
            ));
        }
        let grade = grade_quiz(&details.plan, &details.answers)
            .map_err(|error| CoreError::Conflict(error.to_string()))?;
        let grade_json = serde_json::to_string(&grade).map_err(|error| {
            CoreError::Persistence(format!("sérialisation du résultat du quiz : {error}"))
        })?;
        let correct_count = i64::try_from(grade.correct_count).map_err(|error| {
            CoreError::Persistence(format!("nombre de bonnes réponses hors limites : {error}"))
        })?;
        let score_basis_points = i64::from(grade.score_basis_points);
        let elapsed_total_ms = i64::try_from(grade.elapsed_total_ms).map_err(|error| {
            CoreError::Persistence(format!("durée totale hors limites : {error}"))
        })?;
        let finished_at = Utc::now();
        let changed = transaction
            .execute(
                "UPDATE quiz_sessions SET state='completed',finished_at=?1,grade_json=?2,
                 correct_count=?3,score_basis_points=?4,elapsed_total_ms=?5
             WHERE id=?6 AND state='in_progress'",
                params![
                    finished_at.to_rfc3339(),
                    grade_json,
                    correct_count,
                    score_basis_points,
                    elapsed_total_ms,
                    id.to_string()
                ],
            )
            .map_err(map_sql_error)?;
        if changed != 1 {
            return Err(CoreError::Conflict(
                "la session a changé pendant sa finalisation".to_owned(),
            ));
        }
        transaction.commit().map_err(map_sql_error)?;
        load_quiz_session_details(&connection, id)?.ok_or_else(|| {
            CoreError::Persistence("la session terminée est introuvable après commit".to_owned())
        })
    }

    fn abandon_quiz_session(&self, id: QuizSessionId) -> CoreResult<QuizSession> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let details = load_quiz_session_details(&transaction, id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "session de quiz", reference: id.to_string() }
        })?;
        if details.session.state == QuizSessionState::Abandoned {
            transaction.commit().map_err(map_sql_error)?;
            return Ok(details.session);
        }
        if details.session.state != QuizSessionState::InProgress {
            return Err(CoreError::Conflict(
                "une session terminée ne peut pas être abandonnée".to_owned(),
            ));
        }
        transaction.execute(
            "UPDATE quiz_sessions SET state='abandoned',finished_at=?1 WHERE id=?2 AND state='in_progress'",
            params![Utc::now().to_rfc3339(), id.to_string()],
        ).map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        load_quiz_session_details(&connection, id)?.map(|details| details.session).ok_or_else(
            || {
                CoreError::Persistence(
                    "la session abandonnée est introuvable après commit".to_owned(),
                )
            },
        )
    }

    fn list_quiz_sessions(
        &self,
        course_id: Option<CourseId>,
        limit: usize,
    ) -> CoreResult<Vec<QuizSession>> {
        if !(1..=500).contains(&limit) {
            return Err(CoreError::Conflict(
                "la limite de sessions de quiz doit être comprise entre 1 et 500".to_owned(),
            ));
        }
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT id,quiz_plan_id,course_id,state,started_at,finished_at,grade_json
             FROM quiz_sessions WHERE quiz_plan_id IS NOT NULL
               AND (?1 IS NULL OR course_id=?1)
             ORDER BY started_at DESC,id DESC LIMIT ?2",
            )
            .map_err(map_sql_error)?;
        let rows = statement
            .query_map(
                params![
                    course_id.map(|value| value.to_string()),
                    i64::try_from(limit).unwrap_or(500)
                ],
                row_to_quiz_session,
            )
            .map_err(map_sql_error)?;
        collect_rows(rows)
    }

    fn quiz_history(&self, course_id: CourseId) -> CoreResult<QuizHistorySnapshot> {
        use std::collections::BTreeMap;
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection.prepare(
            "SELECT a.question_id,a.question_version_id,a.is_correct,a.answered_at,v.payload_json
             FROM quiz_answers a
             JOIN quiz_sessions s ON s.id=a.quiz_session_id
             JOIN question_versions v ON v.id=a.question_version_id AND v.question_id=a.question_id
             WHERE s.course_id=?1 AND s.state='completed'
               AND a.question_version_id IS NOT NULL
             ORDER BY a.answered_at,a.id",
        ).map_err(map_sql_error)?;
        let rows = statement
            .query_map(params![course_id.to_string()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, bool>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })
            .map_err(map_sql_error)?;
        let mut questions: BTreeMap<(QuestionId, QuestionVersionId), (u32, u32, DateTime<Utc>)> =
            BTreeMap::new();
        let mut topics: BTreeMap<TopicId, (u32, u32, DateTime<Utc>)> = BTreeMap::new();
        for row in rows {
            let (question_text, version_text, is_correct, answered_at_text, payload_json) =
                row.map_err(map_sql_error)?;
            let question_id = question_text.parse::<QuestionId>().map_err(|error| {
                CoreError::Persistence(format!(
                    "identifiant de question invalide dans l'historique : {error}"
                ))
            })?;
            let version_id = version_text.parse::<QuestionVersionId>().map_err(|error| {
                CoreError::Persistence(format!(
                    "identifiant de version invalide dans l'historique : {error}"
                ))
            })?;
            let answered_at = DateTime::parse_from_rfc3339(&answered_at_text)
                .map_err(|error| {
                    CoreError::Persistence(format!("date de réponse invalide : {error}"))
                })?
                .with_timezone(&Utc);
            let payload: QuestionPayload =
                serde_json::from_str(&payload_json).map_err(|error| {
                    CoreError::Persistence(format!(
                        "payload de question invalide dans l'historique : {error}"
                    ))
                })?;
            payload.validate()?;
            let question_entry =
                questions.entry((question_id, version_id)).or_insert((0, 0, answered_at));
            question_entry.0 = question_entry.0.checked_add(1).ok_or_else(|| {
                CoreError::Persistence("compteur de tentatives de question hors limites".to_owned())
            })?;
            if is_correct {
                question_entry.1 = question_entry.1.checked_add(1).ok_or_else(|| {
                    CoreError::Persistence("compteur de bonnes réponses hors limites".to_owned())
                })?;
            }
            question_entry.2 = question_entry.2.max(answered_at);
            for topic_id in payload.topic_ids {
                let topic_entry = topics.entry(topic_id).or_insert((0, 0, answered_at));
                topic_entry.0 = topic_entry.0.checked_add(1).ok_or_else(|| {
                    CoreError::Persistence(
                        "compteur de tentatives de thème hors limites".to_owned(),
                    )
                })?;
                if is_correct {
                    topic_entry.1 = topic_entry.1.checked_add(1).ok_or_else(|| {
                        CoreError::Persistence(
                            "compteur de bonnes réponses de thème hors limites".to_owned(),
                        )
                    })?;
                }
                topic_entry.2 = topic_entry.2.max(answered_at);
            }
        }
        let snapshot = QuizHistorySnapshot {
            questions: questions
                .into_iter()
                .map(
                    |(
                        (question_id, version_id),
                        (attempts, correct_answers, last_attempted_at),
                    )| {
                        QuestionPerformance {
                            question_id,
                            version_id,
                            attempts,
                            correct_answers,
                            last_attempted_at: Some(last_attempted_at),
                        }
                    },
                )
                .collect(),
            topics: topics
                .into_iter()
                .map(|(topic_id, (attempts, correct_answers, last_attempted_at))| {
                    TopicPerformance {
                        topic_id,
                        attempts,
                        correct_answers,
                        last_attempted_at: Some(last_attempted_at),
                    }
                })
                .collect(),
        };
        snapshot.validate().map_err(|error| {
            CoreError::Persistence(format!("historique de quiz invalide : {error}"))
        })?;
        Ok(snapshot)
    }
}

impl nemo_core::ReviewIterationRepository for SqliteStore {
    fn create_review_iteration(&self, iteration: &ReviewIteration) -> CoreResult<()> {
        if iteration.revision != 0
            || iteration.state != ReviewIterationState::InProgress
            || iteration.completed_at.is_some()
        {
            return Err(CoreError::Conflict(
                "une nouvelle itération doit commencer à la révision zéro en état in_progress"
                    .to_owned(),
            ));
        }
        let items_json = serde_json::to_string(&iteration.items).map_err(|error| {
            CoreError::Persistence(format!("sérialisation des éléments de revue : {error}"))
        })?;
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection.execute(
            "INSERT INTO review_iterations(id,kind,scope_type,scope_ref,title,state,cursor,revision_mode,items_json,revision,created_at,updated_at,completed_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,0,?10,?11,NULL)",
            params![iteration.id.to_string(), iteration.kind, iteration.scope_type, iteration.scope_ref,
                iteration.title, iteration.state.as_str(), i64::try_from(iteration.cursor).unwrap_or(i64::MAX),
                iteration.revision_mode, items_json, iteration.created_at.to_rfc3339(), iteration.updated_at.to_rfc3339()],
        ).map_err(map_sql_error)?;
        Ok(())
    }

    fn get_review_iteration(&self, id: ReviewIterationId) -> CoreResult<Option<ReviewIteration>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection.query_row(
            "SELECT id,kind,scope_type,scope_ref,title,state,cursor,revision_mode,items_json,revision,created_at,updated_at,completed_at
             FROM review_iterations WHERE id=?1",
            params![id.to_string()], row_to_review_iteration,
        ).optional().map_err(map_sql_error)
    }

    fn current_review_iteration(&self) -> CoreResult<Option<ReviewIteration>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection.query_row(
            "SELECT id,kind,scope_type,scope_ref,title,state,cursor,revision_mode,items_json,revision,created_at,updated_at,completed_at
             FROM review_iterations WHERE state IN ('in_progress','suspended','awaiting_confirmation')
             ORDER BY created_at DESC,id DESC LIMIT 1",
            [], row_to_review_iteration,
        ).optional().map_err(map_sql_error)
    }

    fn list_review_iterations(&self, limit: usize) -> CoreResult<Vec<ReviewIteration>> {
        let limit = i64::try_from(limit.clamp(1, 100)).unwrap_or(100);
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection.prepare(
            "SELECT id,kind,scope_type,scope_ref,title,state,cursor,revision_mode,items_json,revision,created_at,updated_at,completed_at
             FROM review_iterations ORDER BY created_at DESC,id DESC LIMIT ?1"
        ).map_err(map_sql_error)?;
        let rows =
            statement.query_map(params![limit], row_to_review_iteration).map_err(map_sql_error)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(map_sql_error)
    }

    fn save_review_iteration(&self, iteration: &ReviewIteration) -> CoreResult<ReviewIteration> {
        let items_json = serde_json::to_string(&iteration.items).map_err(|error| {
            CoreError::Persistence(format!("sérialisation des éléments de revue : {error}"))
        })?;
        let next_revision = iteration.revision.checked_add(1).ok_or_else(|| {
            CoreError::Conflict("compteur de révision d'itération épuisé".to_owned())
        })?;
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let changed = transaction.execute(
            "UPDATE review_iterations SET state=?1,cursor=?2,revision_mode=?3,items_json=?4,revision=revision+1,updated_at=?5,completed_at=?6
             WHERE id=?7 AND revision=?8",
            params![iteration.state.as_str(), i64::try_from(iteration.cursor).unwrap_or(i64::MAX), iteration.revision_mode, items_json,
                iteration.updated_at.to_rfc3339(), iteration.completed_at.map(|value| value.to_rfc3339()),
                iteration.id.to_string(), i64::try_from(iteration.revision).unwrap_or(i64::MAX)],
        ).map_err(map_sql_error)?;
        if changed != 1 {
            return Err(CoreError::Conflict(
                "l'itération a été modifiée par une autre opération ; rechargez son état courant"
                    .to_owned(),
            ));
        }
        transaction.commit().map_err(map_sql_error)?;
        let mut saved = iteration.clone();
        saved.revision = next_revision;
        Ok(saved)
    }
}

impl ProcessingJobRepository for SqliteStore {
    fn create_processing_job(&self, job: &ProcessingJob) -> CoreResult<()> {
        if job.state != JobState::Queued || job.attempt_count != 0 || job.progress != 0.0 {
            return Err(CoreError::Conflict(
                "un nouveau job doit être en attente, à zéro tentative et sans progression"
                    .to_owned(),
            ));
        }
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let target_exists = match job.target {
            ProcessingTarget::Session(id) => connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?1)",
                params![id.to_string()],
                |row| row.get::<_, bool>(0),
            ),
            ProcessingTarget::Material(id) => connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM materials WHERE id=?1)",
                params![id.to_string()],
                |row| row.get::<_, bool>(0),
            ),
        }
        .map_err(map_sql_error)?;
        if !target_exists {
            let (entity, reference) = match job.target {
                ProcessingTarget::Session(id) => ("séance", id.to_string()),
                ProcessingTarget::Material(id) => ("ressource", id.to_string()),
            };
            return Err(CoreError::NotFound { entity, reference });
        }
        connection
            .execute(
                "INSERT INTO processing_jobs(
                    id,target_type,target_id,job_type,state,progress,stage,
                    started_at,finished_at,error_code,error_message,created_at,
                    attempt_count,max_attempts,updated_at
                 ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
                params![
                    job.id.to_string(),
                    job.target.target_type(),
                    job.target.target_id(),
                    job.job_type.as_str(),
                    job.state.as_str(),
                    job.progress,
                    job.stage.map(ProcessingStage::as_str),
                    job.started_at.map(|value| value.to_rfc3339()),
                    job.finished_at.map(|value| value.to_rfc3339()),
                    job.failure.as_ref().map(|failure| failure.code.as_str()),
                    job.failure.as_ref().map(|failure| failure.message.as_str()),
                    job.created_at.to_rfc3339(),
                    i64::from(job.attempt_count),
                    i64::from(job.max_attempts),
                    job.updated_at.to_rfc3339(),
                ],
            )
            .map_err(map_sql_error)?;
        Ok(())
    }

    fn get_processing_job(&self, id: JobId) -> CoreResult<Option<ProcessingJob>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection
            .query_row(
                "SELECT id,target_type,target_id,job_type,state,progress,stage,
                        attempt_count,max_attempts,started_at,finished_at,
                        error_code,error_message,created_at,updated_at
                 FROM processing_jobs WHERE id=?1",
                params![id.to_string()],
                row_to_processing_job,
            )
            .optional()
            .map_err(map_sql_error)
    }

    fn find_processing_jobs_by_prefix(&self, prefix: &str) -> CoreResult<Vec<ProcessingJob>> {
        let prefix = prefix.trim().to_ascii_lowercase();
        if prefix.len() < 4
            || prefix.len() > 36
            || !prefix.chars().all(|value| value.is_ascii_hexdigit())
        {
            return Err(CoreError::Conflict(
                "référence de job invalide : utilise au moins quatre caractères hexadécimaux"
                    .to_owned(),
            ));
        }
        let pattern = format!("{prefix}%");
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT id,target_type,target_id,job_type,state,progress,stage,
                        attempt_count,max_attempts,started_at,finished_at,
                        error_code,error_message,created_at,updated_at
                 FROM processing_jobs
                 WHERE lower(id) LIKE ?1
                    OR (lower(substr(replace(id,'-',''),1,4) || substr(replace(id,'-',''),21,12)) LIKE ?1)
                 ORDER BY created_at DESC,id DESC LIMIT 2",
            )
            .map_err(map_sql_error)?;
        collect_rows(
            statement.query_map(params![pattern], row_to_processing_job).map_err(map_sql_error)?,
        )
    }

    fn list_processing_jobs(
        &self,
        state: Option<JobState>,
        limit: usize,
    ) -> CoreResult<Vec<ProcessingJob>> {
        if !(1..=100).contains(&limit) {
            return Err(CoreError::Conflict(
                "la limite des jobs doit être comprise entre 1 et 100".to_owned(),
            ));
        }
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT id,target_type,target_id,job_type,state,progress,stage,
                        attempt_count,max_attempts,started_at,finished_at,
                        error_code,error_message,created_at,updated_at
                 FROM processing_jobs
                 WHERE (?1 IS NULL OR state=?1)
                 ORDER BY created_at DESC,id DESC LIMIT ?2",
            )
            .map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(
                    params![state.map(JobState::as_str), limit as i64],
                    row_to_processing_job,
                )
                .map_err(map_sql_error)?,
        )
    }

    fn list_processing_runs(&self, job_id: JobId) -> CoreResult<Vec<ProcessingRun>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT id,job_id,attempt_number,engine,engine_version,model_id,
                        options_json,prompt_version,input_manifest_path,output_path,
                        schema_version,validation_state,state,error_code,error_message,
                        created_at,finished_at
                 FROM processing_runs WHERE job_id=?1 ORDER BY attempt_number ASC",
            )
            .map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(params![job_id.to_string()], row_to_processing_run)
                .map_err(map_sql_error)?,
        )
    }

    fn start_processing_attempt(&self, job: &ProcessingJob, run: &ProcessingRun) -> CoreResult<()> {
        if job.state != JobState::Running
            || run.state != ProcessingRunState::Running
            || run.job_id != job.id
            || run.attempt_number != job.attempt_count
            || job.attempt_count == 0
            || job.attempt_count > job.max_attempts
        {
            return Err(CoreError::Conflict(
                "job et run incohérents pour le démarrage d'une tentative".to_owned(),
            ));
        }

        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection.transaction().map_err(map_sql_error)?;
        let changed = transaction
            .execute(
                "UPDATE processing_jobs
                 SET state='running',progress=?1,stage=?2,started_at=?3,finished_at=NULL,
                     error_code=NULL,error_message=NULL,attempt_count=?4,updated_at=?5
                 WHERE id=?6 AND state='queued' AND attempt_count=?7 AND max_attempts>=?4",
                params![
                    job.progress,
                    job.stage.map(ProcessingStage::as_str),
                    job.started_at.map(|value| value.to_rfc3339()),
                    i64::from(job.attempt_count),
                    job.updated_at.to_rfc3339(),
                    job.id.to_string(),
                    i64::from(job.attempt_count - 1),
                ],
            )
            .map_err(map_sql_error)?;
        if changed != 1 {
            return Err(CoreError::Conflict(
                "le job n'est plus en attente ou sa tentative a déjà été démarrée".to_owned(),
            ));
        }
        transaction
            .execute(
                "INSERT INTO processing_runs(
                    id,job_id,engine,engine_version,model_id,options_json,prompt_version,
                    input_manifest_path,output_path,schema_version,validation_state,created_at,
                    attempt_number,state,finished_at,error_code,error_message
                 ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,NULL,?9,?10,?11,?12,'running',NULL,NULL,NULL)",
                params![
                    run.id.to_string(),
                    run.job_id.to_string(),
                    run.engine,
                    run.engine_version,
                    run.model_id,
                    serde_json::to_string(&run.options)
                        .map_err(|error| CoreError::Persistence(error.to_string()))?,
                    run.prompt_version,
                    run.input_manifest_path,
                    run.schema_version,
                    run.validation_state.as_str(),
                    run.created_at.to_rfc3339(),
                    i64::from(run.attempt_number),
                ],
            )
            .map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn extend_processing_job_attempt_limit(
        &self,
        job_id: JobId,
        expected_state: JobState,
        expected_attempt_count: u32,
        expected_max_attempts: u32,
        new_max_attempts: u32,
    ) -> CoreResult<()> {
        if !matches!(expected_state, JobState::Failed | JobState::Interrupted)
            || expected_attempt_count != expected_max_attempts
            || new_max_attempts <= expected_max_attempts
        {
            return Err(CoreError::Conflict(
                "le plafond de tentatives ne peut être étendu que pour un job digest échoué/interrompu et arrivé à sa limite".to_owned(),
            ));
        }
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let changed = connection.execute(
            "UPDATE processing_jobs
             SET max_attempts=?1,updated_at=?2
             WHERE id=?3 AND job_type='digest' AND state=?4 AND attempt_count=?5 AND max_attempts=?6",
            params![
                i64::from(new_max_attempts),
                Utc::now().to_rfc3339(),
                job_id.to_string(),
                expected_state.as_str(),
                i64::from(expected_attempt_count),
                i64::from(expected_max_attempts),
            ],
        ).map_err(map_sql_error)?;
        if changed != 1 {
            return Err(CoreError::Conflict(
                "le job a changé pendant l'extension de son plafond de tentatives".to_owned(),
            ));
        }
        Ok(())
    }

    fn persist_processing_job(
        &self,
        job: &ProcessingJob,
        expected_state: JobState,
        finalized_run: Option<&ProcessingRun>,
    ) -> CoreResult<()> {
        if expected_state != job.state && !expected_state.can_transition_to(job.state) {
            return Err(CoreError::Conflict(format!(
                "transition de job non autorisée : {expected_state} -> {}",
                job.state
            )));
        }
        if job.state == JobState::Running && expected_state != JobState::Running {
            return Err(CoreError::Conflict(
                "un job ne peut passer à running qu'en créant atomiquement un nouveau run"
                    .to_owned(),
            ));
        }
        let requires_run_finalization =
            expected_state == JobState::Running && job.state != JobState::Running;
        if requires_run_finalization != finalized_run.is_some() {
            return Err(CoreError::Conflict(
                "la finalisation d'une tentative active doit inclure exactement son run".to_owned(),
            ));
        }
        if let Some(run) = finalized_run {
            let expected_run_state = match job.state {
                JobState::Succeeded => Some(ProcessingRunState::Succeeded),
                JobState::Failed => Some(ProcessingRunState::Failed),
                JobState::Cancelled => Some(ProcessingRunState::Cancelled),
                JobState::Interrupted => Some(ProcessingRunState::Interrupted),
                JobState::Queued | JobState::Running => None,
            };
            if run.job_id != job.id || Some(run.state) != expected_run_state {
                return Err(CoreError::Conflict(
                    "le run finalisé ne correspond pas à l'état terminal du job".to_owned(),
                ));
            }
        }

        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection.transaction().map_err(map_sql_error)?;
        let changed = transaction
            .execute(
                "UPDATE processing_jobs
                 SET state=?1,progress=?2,stage=?3,started_at=?4,finished_at=?5,
                     error_code=?6,error_message=?7,attempt_count=?8,max_attempts=?9,updated_at=?10
                 WHERE id=?11 AND state=?12 AND attempt_count=?8 AND max_attempts=?9
                   AND (state <> 'running' OR progress <= ?2)",
                params![
                    job.state.as_str(),
                    job.progress,
                    job.stage.map(ProcessingStage::as_str),
                    job.started_at.map(|value| value.to_rfc3339()),
                    job.finished_at.map(|value| value.to_rfc3339()),
                    job.failure.as_ref().map(|failure| failure.code.as_str()),
                    job.failure.as_ref().map(|failure| failure.message.as_str()),
                    i64::from(job.attempt_count),
                    i64::from(job.max_attempts),
                    job.updated_at.to_rfc3339(),
                    job.id.to_string(),
                    expected_state.as_str(),
                ],
            )
            .map_err(map_sql_error)?;
        if changed != 1 {
            return Err(CoreError::Conflict(
                "l'état du job a changé depuis sa dernière lecture".to_owned(),
            ));
        }

        if let Some(run) = finalized_run {
            let changed_run = transaction
                .execute(
                    "UPDATE processing_runs
                     SET output_path=?1,validation_state=?2,state=?3,finished_at=?4,
                         error_code=?5,error_message=?6
                     WHERE id=?7 AND job_id=?8 AND attempt_number=?9 AND state='running'",
                    params![
                        run.output_path,
                        run.validation_state.as_str(),
                        run.state.as_str(),
                        run.finished_at.map(|value| value.to_rfc3339()),
                        run.failure.as_ref().map(|failure| failure.code.as_str()),
                        run.failure.as_ref().map(|failure| failure.message.as_str()),
                        run.id.to_string(),
                        run.job_id.to_string(),
                        i64::from(run.attempt_number),
                    ],
                )
                .map_err(map_sql_error)?;
            if changed_run != 1 {
                return Err(CoreError::Conflict(
                    "le run est introuvable ou a déjà été finalisé".to_owned(),
                ));
            }
        }

        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }
}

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
                "SELECT course_id FROM materials WHERE id=?1",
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
impl SearchRepository for SqliteStore {
    fn index_document(
        &self,
        target_type: &str,
        target_id: &str,
        title: &str,
        content: &str,
    ) -> CoreResult<()> {
        let target_type = target_type.trim();
        let target_id = target_id.trim();
        let title = title.trim();
        if target_type.is_empty() || target_type.len() > 64 {
            return Err(CoreError::Conflict("type de cible d'indexation invalide".to_owned()));
        }
        if target_id.is_empty() || target_id.len() > 128 {
            return Err(CoreError::Conflict(
                "identifiant de cible d'indexation invalide".to_owned(),
            ));
        }
        if title.is_empty() || title.len() > 4096 {
            return Err(CoreError::Conflict("titre de cible d'indexation invalide".to_owned()));
        }
        if content.trim().is_empty() {
            return Err(CoreError::Conflict("le contenu indexé ne peut pas être vide".to_owned()));
        }
        const MAX_INDEX_DOCUMENT_BYTES: usize = 2 * 1024 * 1024 + 16 * 1024;
        if content.len() > MAX_INDEX_DOCUMENT_BYTES {
            return Err(CoreError::Conflict(
                "contenu trop volumineux pour l'index plein texte".to_owned(),
            ));
        }

        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let document_id = format!("{target_type}:{target_id}");
        connection
            .execute(
                "INSERT INTO search_documents(id,target_type,target_id,title,content,updated_at)
             VALUES (?1,?2,?3,?4,?5,?6)
             ON CONFLICT(target_type,target_id) DO UPDATE SET
               title=excluded.title, content=excluded.content, updated_at=excluded.updated_at",
                params![
                    document_id,
                    target_type,
                    target_id,
                    title,
                    content,
                    Utc::now().to_rfc3339()
                ],
            )
            .map_err(map_sql_error)?;
        Ok(())
    }

    fn search_documents(&self, query: &str, limit: usize) -> CoreResult<Vec<SearchHit>> {
        if limit == 0 || limit > 100 {
            return Err(CoreError::Conflict(
                "la limite de recherche doit être comprise entre 1 et 100".to_owned(),
            ));
        }
        let fts_query = build_fts_query(query)?;
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT d.target_id, d.target_type,
                    COALESCE(NULLIF(d.title, ''), d.target_id),
                    snippet(search_fts, 2, '[', ']', ' … ', 24)
             FROM search_fts
             JOIN search_documents d ON d.rowid=search_fts.rowid
             WHERE search_fts MATCH ?1
             ORDER BY bm25(search_fts), d.updated_at DESC
             LIMIT ?2",
            )
            .map_err(map_sql_error)?;
        let rows = statement
            .query_map(params![fts_query, i64::try_from(limit).unwrap_or(100)], |row| {
                Ok(SearchHit {
                    id: row.get(0)?,
                    target_type: row.get(1)?,
                    title: row.get(2)?,
                    snippet: row.get(3)?,
                })
            })
            .map_err(map_sql_error)?;
        collect_rows(rows)
    }

    fn rebuild_search_index(&self) -> CoreResult<usize> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection.transaction().map_err(map_sql_error)?;
        transaction.execute("DELETE FROM search_fts", []).map_err(map_sql_error)?;
        transaction
            .execute(
                "INSERT INTO search_fts(rowid,target_type,target_id,content)
             SELECT rowid,target_type,target_id,content FROM search_documents",
                [],
            )
            .map_err(map_sql_error)?;
        let count = transaction
            .query_row("SELECT COUNT(*) FROM search_documents", [], |row| row.get::<_, i64>(0))
            .map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        usize::try_from(count).map_err(|error| CoreError::Persistence(error.to_string()))
    }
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

#[cfg(test)]
mod tests {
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
        AcademicYear, Course, JobState, Material, MediaKind, ProcessingFailure, ProcessingJob,
        ProcessingJobType, ProcessingStage, ProcessingTarget, QuestionEvidence, QuestionId,
        QuestionOption, QuestionPayload, QuestionState, QuestionType, QuestionVersionId,
        QuestionVersionReviewAction, QuestionVersionReviewActionKind, QuestionVersionState,
        QuizSessionId, ReviewIteration, ReviewIterationItem, ReviewIterationState, ReviewOption,
        RunMetadata, RunValidationState, Session, SourceKind, Topic, TopicId, TopicRelation,
        TopicRelationKind, TopicRelationOrigin, TopicSuggestion, TopicSuggestionEvidence,
        TopicSuggestionState,
    };
    use nemo_quiz::{
        QuizAnswer, QuizCandidate, QuizPlanRecord, QuizSelectionRequest, QuizSession,
        QuizSessionState, build_deterministic_plan,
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
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
        let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
        store.create_year(&year)?;
        let course = Course::new(year.id, "Traitements", "traitements")?;
        store.create_course(&course)?;
        let date = NaiveDate::from_ymd_opt(2026, 11, 7).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide")
        })?;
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

        let first_run = job.start_attempt(run_metadata()?)?;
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
        completed_run.mark_succeeded(
            Some("outputs/transcript.json".to_owned()),
            RunValidationState::Valid,
        )?;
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
        assert_eq!(runs[1].attempt_number, 2);
        assert_eq!(runs[1].state, nemo_domain::ProcessingRunState::Succeeded);
        assert_eq!(runs[1].output_path.as_deref(), Some("outputs/transcript.json"));
        assert_eq!(store.integrity_check()?, "ok");
        assert_eq!(store.foreign_key_violations()?, 0);
        Ok(())
    }

    #[test]
    fn processing_job_migration_backfills_legacy_run_attempts()
    -> Result<(), Box<dyn std::error::Error>> {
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

        let store = SqliteStore::open(&path)?;
        assert_eq!(store.migration_version()?, 9);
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
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
        assert_eq!(store.migration_version()?, 9);
        assert_eq!(store.integrity_check()?, "ok");
        assert_eq!(store.foreign_key_violations()?, 0);
        assert!(store.fts5_available()?);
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

        let store = SqliteStore::open(&path)?;
        assert_eq!(store.migration_version()?, 9);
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

        let store = SqliteStore::open(&path)?;
        assert_eq!(store.migration_version()?, 9);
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
    fn search_is_accent_insensitive_safe_and_updates_documents()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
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
        let store = SqliteStore::open(&path)?;
        assert_eq!(store.migration_version()?, 9);
        assert_eq!(store.search_documents("reseaux regularisation", 10)?.len(), 1);
        Ok(())
    }

    #[test]
    fn academic_entities_and_current_context_round_trip() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = tempfile::tempdir()?;
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
        let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
        store.create_year(&year)?;
        store.set_active_year(year.id)?;
        assert_eq!(store.current_context()?.academic_year_id, Some(year.id));
        let course =
            Course::new(year.id, "Apprentissage automatique", "apprentissage-automatique")?;
        store.create_course(&course)?;
        let date = NaiveDate::from_ymd_opt(2026, 11, 6).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide")
        })?;
        let session = Session::new(course.id, date, None)?;
        store.create_session(&session)?;
        store.set_current_session(session.id)?;
        store.record_selection(SelectedReference::Session(session.id))?;
        assert_eq!(store.active_year()?.map(|item| item.id), Some(year.id));
        assert_eq!(store.get_course(course.id)?.map(|item| item.name), Some(course.name));
        assert_eq!(store.get_session(session.id)?.map(|item| item.title), Some(session.title));
        assert_eq!(store.current_context()?.session_id, Some(session.id));
        assert_eq!(store.recent_selections(1)?, vec![SelectedReference::Session(session.id)]);
        Ok(())
    }

    #[test]
    fn selecting_course_or_session_also_activates_its_academic_year()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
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

        let date = NaiveDate::from_ymd_opt(2026, 11, 11).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide")
        })?;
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
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
        let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
        store.create_year(&year)?;
        store.set_active_year(year.id)?;
        let course = Course::new(year.id, "Réseaux", "reseaux")?;
        store.create_course(&course)?;
        let date = NaiveDate::from_ymd_opt(2026, 11, 11).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide")
        })?;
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
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
        let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
        store.create_year(&year)?;
        let course = Course::new(year.id, "Réseaux", "reseaux")?;
        store.create_course(&course)?;
        let date = NaiveDate::from_ymd_opt(2026, 11, 7).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide")
        })?;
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
        let first = store.register_material(&material, Some(first_session.id))?;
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
        let second = store.register_material(&duplicate, Some(second_session.id))?;
        assert!(!second.created);
        assert!(second.session_linked);
        assert_eq!(second.material.id, material.id);
        assert_eq!(store.list_materials(Some(course.id))?.len(), 1);
        assert_eq!(store.list_session_materials(second_session.id)?.len(), 1);
        assert_eq!(store.link_material_to_sessions(material.id, &[second_session.id])?, 0);
        store.unlink_material_from_session(material.id, first_session.id)?;
        assert!(store.list_session_materials(first_session.id)?.is_empty());
        assert_eq!(store.integrity_check()?, "ok");
        assert_eq!(store.foreign_key_violations()?, 0);
        Ok(())
    }

    #[test]
    fn batch_link_is_atomic_when_a_later_session_is_invalid()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
        let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
        store.create_year(&year)?;
        let course_a = Course::new(year.id, "Analyse", "analyse")?;
        let course_b = Course::new(year.id, "Statistiques", "statistiques")?;
        store.create_course(&course_a)?;
        store.create_course(&course_b)?;
        let date = NaiveDate::from_ymd_opt(2026, 11, 7).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide")
        })?;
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
        store.register_material(&material, None)?;

        let result =
            store.link_material_to_sessions(material.id, &[valid_session.id, invalid_session.id]);
        assert!(matches!(result, Err(nemo_core::CoreError::Conflict(_))));
        assert!(store.list_session_materials(valid_session.id)?.is_empty());
        assert!(store.list_session_materials(invalid_session.id)?.is_empty());
        Ok(())
    }

    #[test]
    fn archived_course_cannot_receive_new_material_links() -> Result<(), Box<dyn std::error::Error>>
    {
        use nemo_domain::CourseStatus;

        let dir = tempfile::tempdir()?;
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
        let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
        store.create_year(&year)?;
        let mut course = Course::new(year.id, "Analyse", "analyse")?;
        store.create_course(&course)?;
        let date = NaiveDate::from_ymd_opt(2026, 11, 7).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide")
        })?;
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
        store.register_material(&material, None)?;
        course.status = CourseStatus::Archived;
        store.update_course(&course)?;

        let result = store.link_material_to_sessions(material.id, &[session.id]);
        assert!(matches!(result, Err(nemo_core::CoreError::Conflict(_))));
        assert!(store.list_session_materials(session.id)?.is_empty());
        Ok(())
    }

    #[test]
    fn material_cannot_be_linked_to_a_session_from_another_course()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
        let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
        store.create_year(&year)?;
        let course_a = Course::new(year.id, "Analyse", "analyse")?;
        let course_b = Course::new(year.id, "Statistiques", "statistiques")?;
        store.create_course(&course_a)?;
        store.create_course(&course_b)?;
        let date = NaiveDate::from_ymd_opt(2026, 11, 7).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide")
        })?;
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
        let result = store.register_material(&material, Some(session_b.id));
        assert!(matches!(result, Err(nemo_core::CoreError::Conflict(_))));
        assert!(store.list_materials(Some(course_a.id))?.is_empty());
        Ok(())
    }

    #[test]
    fn topic_suggestion_acceptance_is_atomic_and_preserves_manual_association()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
        let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
        store.create_year(&year)?;
        let course =
            Course::new(year.id, "Apprentissage automatique", "apprentissage-automatique")?;
        store.create_course(&course)?;
        let date = NaiveDate::from_ymd_opt(2026, 11, 13).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide")
        })?;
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
        store.register_material(&material, Some(session.id))?;
        let topic =
            Topic::new(course.id, "Régularisation", "regularisation", None, Vec::new(), None)?;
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
            store
                .list_topic_suggestions(Some(course.id), Some(TopicSuggestionState::Pending))?
                .len(),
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
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
        let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
        store.create_year(&year)?;
        let course =
            Course::new(year.id, "Apprentissage automatique", "apprentissage-automatique")?;
        store.create_course(&course)?;
        let date = NaiveDate::from_ymd_opt(2026, 11, 13).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide")
        })?;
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
        store.register_material(&material, None)?;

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
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
        let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
        store.create_year(&year)?;
        let course =
            Course::new(year.id, "Apprentissage automatique", "apprentissage-automatique")?;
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
        let remaining_leaf = store.get_topic(leaf.id)?.ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "topic enfant absent")
        })?;
        assert_eq!(remaining_leaf.parent_id, Some(middle.id));
        Ok(())
    }

    #[test]
    fn archived_course_topic_taxonomy_is_read_only() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
        let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
        store.create_year(&year)?;
        let mut course = Course::new(year.id, "Analyse", "analyse")?;
        store.create_course(&course)?;
        let topic = Topic::new(course.id, "Régression", "regression", None, Vec::new(), None)?;
        store.create_topic(&topic)?;
        course.status = nemo_domain::CourseStatus::Archived;
        store.update_course(&course)?;
        let second =
            Topic::new(course.id, "Classification", "classification", None, Vec::new(), None)?;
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
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
        let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
        store.create_year(&year)?;
        let course_a = Course::new(year.id, "Analyse", "analyse")?;
        let course_b = Course::new(year.id, "Statistiques", "statistiques")?;
        store.create_course(&course_a)?;
        store.create_course(&course_b)?;
        let date = NaiveDate::from_ymd_opt(2026, 11, 13).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "date invalide")
        })?;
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
        store.register_material(&material_b, None)?;
        let topic_a = Topic::new(course_a.id, "Régression", "regression", None, Vec::new(), None)?;
        let topic_b =
            Topic::new(course_b.id, "Probabilité", "probabilite", None, Vec::new(), None)?;
        store.create_topic(&topic_a)?;
        store.create_topic(&topic_b)?;
        let invalid_child = Topic::new(
            course_b.id,
            "Sous-notion",
            "sous-notion",
            Some(topic_a.id),
            Vec::new(),
            None,
        )?;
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
    fn question_drafts_and_versions_are_persisted_immutably()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
        let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
        store.create_year(&year)?;
        let course =
            Course::new(year.id, "Apprentissage automatique", "apprentissage-automatique")?;
        store.create_course(&course)?;
        let topic =
            Topic::new(course.id, "Régularisation", "regularisation", None, Vec::new(), None)?;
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
        store.register_material(&material, None)?;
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
                    "UPDATE question_versions SET payload_json='{}' WHERE id=?1",
                    rusqlite::params![first_version.id.to_string()],
                )
                .is_err(),
            "le contenu d'une version doit être immuable"
        );
        drop(connection);

        let mut submitted = store
            .transition_question_version(first_version.id, QuestionVersionState::PendingReview)?;
        assert_eq!(submitted.state, QuestionVersionState::PendingReview);
        let approved =
            store.transition_question_version(first_version.id, QuestionVersionState::Approved)?;
        assert_eq!(approved.state, QuestionVersionState::Approved);
        assert!(approved.approved_at.is_some());
        let active =
            store.get_question(question.id)?.ok_or("question absente après approbation")?;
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
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
        let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
        store.create_year(&year)?;
        let course =
            Course::new(year.id, "Apprentissage automatique", "apprentissage-automatique")?;
        store.create_course(&course)?;
        let topic =
            Topic::new(course.id, "Régularisation", "regularisation", None, Vec::new(), None)?;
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
        store.register_material(&material, None)?;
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
        let plan =
            build_deterministic_plan(&request, &[candidate], &Default::default(), selected_at)?;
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
                rusqlite::params![year.id.to_string(), year.label, year.timezone, year.created_at.to_rfc3339()],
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
        let store = SqliteStore::open(&path)?;
        assert_eq!(store.migration_version()?, 9);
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
            [], |row| row.get(0),
        )?;
        assert!(plan_column_exists);
        let history = store.quiz_history(course.id)?;
        assert_eq!(history.questions.len(), 1);
        assert_eq!(history.questions[0].question_id, question_id);
        assert_eq!(history.questions[0].version_id, version_id);
        assert_eq!(
            history.questions[0].attempts, 1,
            "la réponse terminée historique est conservée"
        );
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
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
        let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
        store.create_year(&year)?;
        let course =
            Course::new(year.id, "Apprentissage automatique", "apprentissage-automatique")?;
        store.create_course(&course)?;
        let topic =
            Topic::new(course.id, "Régularisation", "regularisation", None, Vec::new(), None)?;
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
        store.register_material(&material, None)?;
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

        let (approved_question, approved_draft) =
            store.create_question_draft(course.id, &payload)?;
        let (rejected_question, rejected_draft) =
            store.create_question_draft(course.id, &payload)?;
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
            store
                .get_question(approved_question.id)?
                .and_then(|question| question.active_version_id),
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

        let active =
            store.get_question(approved_question.id)?.ok_or("question approuvée absente")?;
        assert_eq!(active.state, QuestionState::Active);
        assert_eq!(active.active_version_id, Some(approved_draft.id));
        let rejected =
            store.get_question(rejected_question.id)?.ok_or("question rejetée absente")?;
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
            store
                .get_question(approved_question.id)?
                .and_then(|question| question.active_version_id),
            Some(newest_revision.id),
        );
        // La reprise de l'ancienne approbation ne doit pas réactiver une version obsolète.
        let retry_old_approval = [QuestionVersionReviewAction {
            version_id: approved_draft.id,
            action: QuestionVersionReviewActionKind::Approve,
        }];
        store.apply_question_version_review_actions(&retry_old_approval)?;
        assert_eq!(
            store
                .get_question(approved_question.id)?
                .and_then(|question| question.active_version_id),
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
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
        let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
        store.create_year(&year)?;
        let course_a = Course::new(year.id, "Analyse", "analyse")?;
        let course_b = Course::new(year.id, "Statistiques", "statistiques")?;
        store.create_course(&course_a)?;
        store.create_course(&course_b)?;
        let topic_b =
            Topic::new(course_b.id, "Probabilité", "probabilite", None, Vec::new(), None)?;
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
        store.register_material(&material_b, None)?;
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
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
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
        assert!(store.create_review_iteration(&competing).is_err());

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
        assert!(
            store.save_review_iteration(&stale).is_err(),
            "une révision périmée ne doit pas écraser le curseur courant"
        );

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
        let store = SqliteStore::open(&source_path)?;
        let year = AcademicYear::new("2026-2027", None, None, "Africa/Porto-Novo")?;
        store.create_year(&year)?;

        store.backup_to(&backup_path)?;
        assert!(backup_path.is_file());

        let restored = SqliteStore::open(&backup_path)?;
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
}
