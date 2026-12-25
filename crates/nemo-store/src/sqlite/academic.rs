use super::*;

impl AcademicRepository for SqliteStore {
    fn create_year(&self, year: &AcademicYear) -> CoreResult<()> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        ensure_year_label_free(&connection, &year.label, &year.id)?;
        connection.execute(
            "INSERT INTO academic_years(id,label,start_date,end_date,timezone,is_active,created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![year.id.to_string(), year.label, year.start_date.map(|v| v.to_string()),
                year.end_date.map(|v| v.to_string()), year.timezone, year.is_active, year.created_at.to_rfc3339()],
        ).map_err(map_sql_error)?;
        Ok(())
    }

    fn update_year(&self, year: &AcademicYear) -> CoreResult<()> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        // Un libellé hérité qui ne diffère que par la casse d'une autre année ne bloque
        // pas les mises à jour qui ne le changent pas (désactivation, dates...).
        let current: Option<String> = connection
            .query_row(
                "SELECT label FROM academic_years WHERE id=?1",
                params![year.id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(map_sql_error)?;
        if current.as_deref() != Some(year.label.as_str()) {
            ensure_year_label_free(&connection, &year.label, &year.id)?;
        }
        let changed = connection
            .execute(
                "UPDATE academic_years SET label=?1,start_date=?2,end_date=?3,timezone=?4,is_active=?5 WHERE id=?6",
                params![
                    year.label,
                    year.start_date.map(|value| value.to_string()),
                    year.end_date.map(|value| value.to_string()),
                    year.timezone,
                    year.is_active,
                    year.id.to_string()
                ],
            )
            .map_err(map_sql_error)?;
        if changed == 0 {
            return Err(CoreError::NotFound {
                entity: "année académique",
                reference: year.id.to_string(),
            });
        }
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
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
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
        ensure_course_slug_free(&connection, &course.academic_year_id, &course.slug, &course.id)?;
        connection
            .execute(
                "INSERT INTO courses(id,academic_year_id,name,slug,status,created_at,updated_at,transcription_profile_json)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    course.id.to_string(),
                    course.academic_year_id.to_string(),
                    course.name,
                    course.slug,
                    course.status.as_str(),
                    course.created_at.to_rfc3339(),
                    course.updated_at.to_rfc3339(),
                    serde_json::to_string(&course.transcription_profile).map_err(|error| {
                        CoreError::Persistence(format!("sérialisation du profil de transcription du cours : {error}"))
                    })?
                ],
            )
            .map_err(map_sql_error)?;
        Ok(())
    }

    fn update_course(&self, course: &Course) -> CoreResult<()> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let year_id: Option<String> = connection
            .query_row(
                "SELECT academic_year_id FROM courses WHERE id=?1",
                [course.id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(map_sql_error)?;
        if let Some(year_id) = year_id {
            let year_id: YearId = parse_id(&year_id)?;
            ensure_course_slug_free(&connection, &year_id, &course.slug, &course.id)?;
        }
        let changed = connection
            .execute(
                "UPDATE courses SET name=?1,slug=?2,status=?3,updated_at=?4,transcription_profile_json=?5 WHERE id=?6",
                params![
                    course.name,
                    course.slug,
                    course.status.as_str(),
                    course.updated_at.to_rfc3339(),
                    serde_json::to_string(&course.transcription_profile).map_err(|error| {
                        CoreError::Persistence(format!("sérialisation du profil de transcription du cours : {error}"))
                    })?,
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
                "SELECT id,academic_year_id,name,slug,status,created_at,updated_at,transcription_profile_json FROM courses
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
            "SELECT id,academic_year_id,name,slug,status,created_at,updated_at,transcription_profile_json FROM courses WHERE id=?1",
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

/// Refuse un libellé déjà porté par une autre année, en nommant l'année en conflit.
/// Ni la casse ni la ponctuation ne distinguent deux libellés (`2025/2026` et
/// `2025-2026`) : ils partageraient le même dossier.
fn ensure_year_label_free(connection: &Connection, label: &str, own_id: &YearId) -> CoreResult<()> {
    let mut statement = connection
        .prepare("SELECT label FROM academic_years WHERE id<>?1")
        .map_err(map_sql_error)?;
    let labels = collect_rows(
        statement
            .query_map(params![own_id.to_string()], |row| row.get::<_, String>(0))
            .map_err(map_sql_error)?,
    )?;
    let taken = labels.into_iter().find(|existing| AcademicYear::labels_collide(existing, label));
    match taken {
        Some(existing) => Err(CoreError::Conflict(format!(
            "l'année `{existing}` existe déjà ou donne le même dossier ; choisis un autre \
             libellé (`nemo year list` montre les années)"
        ))),
        None => Ok(()),
    }
}

/// Refuse un dossier de cours déjà occupé dans l'année, en nommant le cours en conflit.
fn ensure_course_slug_free(
    connection: &Connection,
    year_id: &YearId,
    slug: &str,
    own_id: &CourseId,
) -> CoreResult<()> {
    let taken: Option<String> = connection
        .query_row(
            "SELECT name FROM courses WHERE academic_year_id=?1 AND slug=?2 AND id<>?3",
            params![year_id.to_string(), slug, own_id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(map_sql_error)?;
    match taken {
        Some(name) => Err(CoreError::Conflict(format!(
            "le cours `{name}` occupe déjà le dossier `{slug}` dans cette année ; choisis un autre \
             nom (`nemo course list` montre les cours)"
        ))),
        None => Ok(()),
    }
}
