use super::*;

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
        let mut redirected = payload.clone();
        redirect_payload_topics(&load_topic_redirects(&transaction)?, &mut redirected);
        let payload = &redirected;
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
        self.list_questions_page(course_id, state, 0, limit)
    }

    fn list_questions_page(
        &self,
        course_id: Option<CourseId>,
        state: Option<QuestionState>,
        offset: usize,
        limit: usize,
    ) -> CoreResult<Vec<QuizQuestion>> {
        if limit == 0 || limit > 500 {
            return Err(CoreError::Conflict(
                "la limite de questions doit être comprise entre 1 et 500".to_owned(),
            ));
        }
        let limit = i64::try_from(limit).map_err(|error| {
            CoreError::Conflict(format!("limite de questions invalide : {error}"))
        })?;
        let offset = i64::try_from(offset).map_err(|error| {
            CoreError::Conflict(format!("décalage de questions invalide : {error}"))
        })?;
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT id,course_id,question_type,active_version_id,active_state,created_at
             FROM quiz_questions
             WHERE (?1 IS NULL OR course_id=?1) AND (?2 IS NULL OR active_state=?2)
             ORDER BY created_at DESC,id LIMIT ?3 OFFSET ?4",
            )
            .map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(
                    params![
                        course_id.map(|id| id.to_string()),
                        state.map(|value| value.as_str()),
                        limit,
                        offset,
                    ],
                    row_to_question,
                )
                .map_err(map_sql_error)?,
        )
    }

    fn get_question_version(&self, id: QuestionVersionId) -> CoreResult<Option<QuestionVersion>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut version = connection
            .query_row(
                "SELECT id,question_id,version_no,payload_json,state,created_at,approved_at
             FROM question_versions WHERE id=?1",
                params![id.to_string()],
                row_to_question_version,
            )
            .optional()
            .map_err(map_sql_error)?;
        if let Some(version) = version.as_mut() {
            redirect_versions(&connection, std::slice::from_mut(version))?;
        }
        Ok(version)
    }

    fn list_question_versions(&self, question_id: QuestionId) -> CoreResult<Vec<QuestionVersion>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT id,question_id,version_no,payload_json,state,created_at,approved_at
             FROM question_versions WHERE question_id=?1 ORDER BY version_no DESC",
            )
            .map_err(map_sql_error)?;
        let mut versions = collect_rows(
            statement
                .query_map(params![question_id.to_string()], row_to_question_version)
                .map_err(map_sql_error)?,
        )?;
        redirect_versions(&connection, &mut versions)?;
        Ok(versions)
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
        let mut redirected = payload.clone();
        redirect_payload_topics(&load_topic_redirects(&transaction)?, &mut redirected);
        let payload = &redirected;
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
        redirect_versions(&transaction, std::slice::from_mut(&mut version))?;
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
        if next_state == QuestionVersionState::Approved && version.payload.is_gradable() {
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
            redirect_versions(&transaction, std::slice::from_mut(&mut version))?;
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
                    "un cours archivé ne peut plus recevoir de questions approuvées ; rouvre-le avec `nemo course reopen <cours>`".to_owned(),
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

            if action.action == QuestionVersionReviewActionKind::Approve
                && version.payload.is_gradable()
            {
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
                "SELECT course_id FROM materials WHERE id=?1 AND archived_at IS NULL",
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
            "INSERT OR IGNORE INTO question_evidence(
                question_id,material_id,page_number,start_ms,end_ms,quote_or_excerpt,source_revision_id
             ) VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                question_id.to_string(),
                proof.material_id.to_string(),
                proof.page_number.map(i64::from),
                start_ms,
                end_ms,
                proof.quote_or_excerpt,
                proof.source_revision_id,
            ],
        ).map_err(map_sql_error)?;
    }
    Ok(())
}
