//! Fusion de deux topics et réaffectation de leurs liens.

use super::*;

impl SqliteStore {
    pub(super) fn merge_topics_impl(&self, source: TopicId, target: TopicId) -> CoreResult<Topic> {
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

        // Les versions de questions (immuables) citent encore la notion absorbée dans leur
        // contenu : la redirection permet de les lire vers la notion conservée.
        transaction
            .execute(
                "UPDATE topic_redirects SET kept_topic_id=?1 WHERE kept_topic_id=?2",
                params![target.to_string(), source.to_string()],
            )
            .map_err(map_sql_error)?;
        transaction
            .execute(
                "INSERT OR REPLACE INTO topic_redirects(absorbed_topic_id,kept_topic_id)
                 VALUES (?1,?2)",
                params![source.to_string(), target.to_string()],
            )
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
}
