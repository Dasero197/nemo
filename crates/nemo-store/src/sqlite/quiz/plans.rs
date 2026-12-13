//! Plans de quiz : validation, création et lecture.

use super::*;

impl SqliteStore {
    pub(super) fn create_quiz_plan_impl(&self, record: &QuizPlanRecord) -> CoreResult<()> {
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

    pub(super) fn get_quiz_plan_impl(&self, id: QuizPlanId) -> CoreResult<Option<QuizPlanRecord>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        load_quiz_plan(&connection, id)
    }
}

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
