use super::*;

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
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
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
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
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
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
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
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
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
