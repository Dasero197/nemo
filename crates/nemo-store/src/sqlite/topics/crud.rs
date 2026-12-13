//! CRUD de base des topics : création, lecture, liste et mise à jour.

use super::*;

impl SqliteStore {
    pub(super) fn create_topic_impl(&self, topic: &Topic) -> CoreResult<()> {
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

    pub(super) fn get_topic_impl(&self, id: TopicId) -> CoreResult<Option<Topic>> {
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

    pub(super) fn list_topics_impl(&self, course_id: CourseId) -> CoreResult<Vec<Topic>> {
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

    pub(super) fn update_topic_impl(&self, topic: &Topic) -> CoreResult<()> {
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
}
