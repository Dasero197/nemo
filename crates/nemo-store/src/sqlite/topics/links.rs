//! Relations entre topics et rattachement aux séances et aux supports.

use super::*;

impl SqliteStore {
    pub(super) fn create_topic_relation_impl(&self, relation: &TopicRelation) -> CoreResult<()> {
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

    pub(super) fn delete_topic_relation_impl(
        &self,
        source: TopicId,
        target: TopicId,
        kind: TopicRelationKind,
    ) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        // Comme le retrait d'une association, c'est un nettoyage : permis même dans un
        // cours archivé.
        let removed = transaction
            .execute(
                "DELETE FROM topic_relations
                 WHERE source_topic_id=?1 AND target_topic_id=?2 AND relation_kind=?3",
                params![source.to_string(), target.to_string(), kind.as_str()],
            )
            .map_err(map_sql_error)?;
        if removed == 0 {
            return Err(CoreError::NotFound {
                entity: "relation de notions",
                reference: format!("{source} → {target} ({kind})"),
            });
        }
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    pub(super) fn list_topic_relations_impl(
        &self,
        topic_id: TopicId,
    ) -> CoreResult<Vec<TopicRelation>> {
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

    pub(super) fn attach_topic_to_session_impl(
        &self,
        topic_id: TopicId,
        session_id: SessionId,
    ) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let same_course = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM topics t
             JOIN courses c ON c.id=t.course_id
             JOIN sessions s ON s.course_id=t.course_id
             WHERE t.id=?1 AND s.id=?2 AND c.status<>'archived' AND s.status<>'archived')",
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

    pub(super) fn detach_topic_from_session_impl(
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

    pub(super) fn attach_topic_to_material_impl(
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
             WHERE t.id=?1 AND m.id=?2 AND m.archived_at IS NULL AND c.status<>'archived')",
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

    pub(super) fn detach_topic_from_material_impl(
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
}
