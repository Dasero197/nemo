use std::{
    path::{Path, PathBuf},
    str::FromStr,
    sync::{Mutex, MutexGuard},
    time::Duration,
};

use chrono::{DateTime, NaiveDate, Utc};
use nemo_core::{
    AcademicRepository, ContextRepository, CoreError, CoreResult, CurrentContext, SelectedReference,
};
use nemo_domain::{AcademicYear, Course, CourseId, Session, SessionId, YearId};
use rusqlite::{
    Connection, Error as SqlError, OptionalExtension, Row, ffi::ErrorCode, params, types::Type,
};

use crate::StoreError;

const MIGRATION_1: &str = include_str!("../migrations/0001_foundation.sql");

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
        transaction.execute(
            "UPDATE app_context SET academic_year_id=?1,course_id=?2,session_id=?3 WHERE singleton_id=1",
            params![parent.1, parent.0, id.to_string()],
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

fn collect_rows<T>(rows: impl Iterator<Item = rusqlite::Result<T>>) -> CoreResult<Vec<T>> {
    let mut values = Vec::new();
    for row in rows {
        values.push(row.map_err(map_sql_error)?);
    }
    Ok(values)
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
    use nemo_core::{AcademicRepository, ContextRepository, SelectedReference};
    use nemo_domain::{AcademicYear, Course, Session};

    #[test]
    fn migration_and_fts5_are_available() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
        assert_eq!(store.migration_version()?, 1);
        assert_eq!(store.integrity_check()?, "ok");
        assert_eq!(store.foreign_key_violations()?, 0);
        assert!(store.fts5_available()?);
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
}
