use super::*;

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
