use std::{
    path::{Path, PathBuf},
    str::FromStr,
    sync::{Mutex, MutexGuard},
    time::Duration,
};

use chrono::{DateTime, NaiveDate, Utc};
use nemo_core::{
    AcademicRepository, ContextRepository, CoreError, CoreResult, CurrentContext,
    MaterialRegistration, MaterialRepository, SearchHit, SearchRepository, SelectedReference,
};
use nemo_domain::{
    AcademicYear, Course, CourseId, Material, MaterialId, Session, SessionId, YearId,
};
use rusqlite::{
    Connection, Error as SqlError, OptionalExtension, Row, TransactionBehavior, ffi::ErrorCode,
    params, types::Type,
};

use crate::StoreError;

const MIGRATION_1: &str = include_str!("../migrations/0001_foundation.sql");
const MIGRATION_2: &str = include_str!("../migrations/0002_search_index.sql");
const MIGRATION_3: &str = include_str!("../migrations/0003_search_document_titles.sql");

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
                params![document_id, target_type, target_id, title, content, Utc::now().to_rfc3339()],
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
    use nemo_core::SearchRepository;
    use nemo_core::{AcademicRepository, ContextRepository, MaterialRepository, SelectedReference};
    use nemo_domain::{AcademicYear, Course, Material, MediaKind, Session, SourceKind};

    #[test]
    fn migration_and_fts5_are_available() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store = SqliteStore::open(dir.path().join("state.sqlite3"))?;
        assert_eq!(store.migration_version()?, 3);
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
        assert_eq!(store.migration_version()?, 3);
        let hits = store.search_documents("regularisation", 10)?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "legacy-support.pdf");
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
        assert_eq!(store.migration_version()?, 3);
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
}
