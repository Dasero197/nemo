use super::*;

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

fn load_quiz_plan(connection: &Connection, id: QuizPlanId) -> CoreResult<Option<QuizPlanRecord>> {
    let stored: Option<(String, String, String)> = connection
        .query_row(
            "SELECT plan_json,created_at,state FROM quiz_plans WHERE id=?1",
            params![id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(map_sql_error)?;
    let Some((plan_json, created_at, state)) = stored else { return Ok(None) };
    if state != "ready" {
        return Err(CoreError::Persistence(format!(
            "plan de quiz {id} non scellé (état `{state}`)"
        )));
    }
    let plan: QuizPlan = serde_json::from_str(&plan_json).map_err(|error| {
        CoreError::Persistence(format!("lecture du plan de quiz {id} : {error}"))
    })?;
    plan.validate()
        .map_err(|error| CoreError::Persistence(format!("plan de quiz {id} invalide : {error}")))?;
    let created_at = DateTime::parse_from_rfc3339(&created_at)
        .map_err(|error| {
            CoreError::Persistence(format!("date de création du plan invalide : {error}"))
        })?
        .with_timezone(&Utc);
    let record = QuizPlanRecord { id, plan, created_at };
    if record.created_at < record.plan.selected_at || record.plan.ordered_questions.is_empty() {
        return Err(CoreError::Persistence("métadonnées de plan de quiz incohérentes".to_owned()));
    }
    Ok(Some(record))
}

fn load_quiz_session_details(
    connection: &Connection,
    id: QuizSessionId,
) -> CoreResult<Option<QuizSessionDetails>> {
    let session = connection
        .query_row(
            "SELECT id,quiz_plan_id,course_id,state,started_at,finished_at,grade_json
         FROM quiz_sessions WHERE id=?1 AND quiz_plan_id IS NOT NULL",
            params![id.to_string()],
            row_to_quiz_session,
        )
        .optional()
        .map_err(map_sql_error)?;
    let Some(session) = session else { return Ok(None) };
    let plan = load_quiz_plan(connection, session.plan_id)?.ok_or_else(|| {
        CoreError::Persistence(format!("plan {} référencé par une session absent", session.plan_id))
    })?;
    let mut statement = connection
        .prepare(
            "SELECT question_id,question_version_id,selected_options_json,elapsed_ms,answered_at
         FROM quiz_answers WHERE quiz_session_id=?1 ORDER BY rowid",
        )
        .map_err(map_sql_error)?;
    let rows = statement
        .query_map(params![id.to_string()], |row| {
            let question_id: String = row.get(0)?;
            let version_id: Option<String> = row.get(1)?;
            let selected_options: String = row.get(2)?;
            let elapsed_ms: Option<i64> = row.get(3)?;
            let answered_at: String = row.get(4)?;
            let version_id = version_id.ok_or_else(|| {
                conversion_error(
                    1,
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "identifiant de version absent pour une session persistée",
                    ),
                )
            })?;
            let selected_option_ids = serde_json::from_str(&selected_options)
                .map_err(|error| conversion_error(2, error))?;
            let elapsed_ms = elapsed_ms
                .map(|value| u64::try_from(value).map_err(|error| conversion_error(3, error)))
                .transpose()?;
            Ok(QuizAnswer {
                question_id: parse_sql_id(0, &question_id)?,
                version_id: parse_sql_id(1, &version_id)?,
                selected_option_ids,
                elapsed_ms,
                answered_at: parse_sql_datetime(4, &answered_at)?,
            })
        })
        .map_err(map_sql_error)?;
    let answers = collect_rows(rows)?;
    let details = QuizSessionDetails { session, plan: plan.plan, answers };
    details.validate().map_err(|error| {
        CoreError::Persistence(format!("session de quiz {id} invalide : {error}"))
    })?;
    Ok(Some(details))
}

impl QuizRepository for SqliteStore {
    fn create_quiz_plan(&self, record: &QuizPlanRecord) -> CoreResult<()> {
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

    fn get_quiz_plan(&self, id: QuizPlanId) -> CoreResult<Option<QuizPlanRecord>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        load_quiz_plan(&connection, id)
    }

    fn create_quiz_session(&self, session: &QuizSession) -> CoreResult<QuizSessionDetails> {
        session.validate().map_err(|error| CoreError::Conflict(error.to_string()))?;
        if session.state != QuizSessionState::InProgress
            || session.finished_at.is_some()
            || session.grade.is_some()
        {
            return Err(CoreError::Conflict(
                "une nouvelle session doit être en cours, sans date de fin ni correction"
                    .to_owned(),
            ));
        }
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let plan = load_quiz_plan(&transaction, session.plan_id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "plan de quiz", reference: session.plan_id.to_string() }
        })?;
        if plan.plan.course_id != session.course_id || plan.plan.ordered_questions.is_empty() {
            return Err(CoreError::Conflict(
                "le plan ne correspond pas à la session ou ne contient aucune question".to_owned(),
            ));
        }
        if session.started_at < plan.plan.selected_at {
            return Err(CoreError::Conflict(
                "une session ne peut pas commencer avant la sélection du plan".to_owned(),
            ));
        }
        let existing = load_quiz_session_details(&transaction, session.id)?;
        if let Some(existing) = existing {
            let same_identity = existing.session.id == session.id
                && existing.session.plan_id == session.plan_id
                && existing.session.course_id == session.course_id
                && existing.session.started_at == session.started_at;
            if same_identity {
                transaction.commit().map_err(map_sql_error)?;
                return Ok(existing);
            }
            return Err(CoreError::Conflict(
                "cet identifiant de session est déjà utilisé".to_owned(),
            ));
        }
        // Un plan peut être relu après une révision : sa version exacte reste valable
        // tant que cette version est encore approuvée et que la question n'est pas signalée.
        for planned in &plan.plan.ordered_questions {
            let eligible: bool = transaction
                .query_row(
                    "SELECT EXISTS(
                   SELECT 1 FROM quiz_plan_questions pq
                   JOIN quiz_questions q ON q.id=pq.question_id
                   JOIN question_versions v ON v.id=pq.question_version_id AND v.question_id=q.id
                   WHERE pq.quiz_plan_id=?1 AND pq.question_id=?2 AND pq.question_version_id=?3
                     AND q.course_id=?4 AND q.active_state='active' AND v.state='approved'
                     AND NOT EXISTS (
                       SELECT 1 FROM question_reports r
                       WHERE r.question_id=q.id AND r.state='pending'
                     )
                 )",
                    params![
                        session.plan_id.to_string(),
                        planned.question_id.to_string(),
                        planned.version_id.to_string(),
                        session.course_id.to_string()
                    ],
                    |row| row.get(0),
                )
                .map_err(map_sql_error)?;
            if !eligible {
                return Err(CoreError::Conflict(format!(
                    "la question {} n'est plus approuvée, active ou disponible après signalement",
                    planned.question_id
                )));
            }
        }
        let selected_topics_json =
            serde_json::to_string(&plan.plan.requested_topic_ids).map_err(|error| {
                CoreError::Persistence(format!("sérialisation des thèmes de session : {error}"))
            })?;
        let question_count = i64::try_from(plan.plan.question_count()).map_err(|error| {
            CoreError::Persistence(format!("nombre de questions hors limites : {error}"))
        })?;
        transaction.execute(
            "INSERT INTO quiz_sessions(id,course_id,selected_topics_json,question_count,started_at,finished_at,
                                       quiz_plan_id,state,grade_json,correct_count,score_basis_points,elapsed_total_ms)
             VALUES (?1,?2,?3,?4,?5,NULL,?6,'in_progress',NULL,NULL,NULL,NULL)",
            params![session.id.to_string(), session.course_id.to_string(), selected_topics_json,
                question_count, session.started_at.to_rfc3339(), session.plan_id.to_string()],
        ).map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        // `connection` détient déjà le mutex : réutiliser la garde après le commit
        // évite de tenter un second verrouillage de la même connexion.
        load_quiz_session_details(&connection, session.id)?.ok_or_else(|| {
            CoreError::Persistence("la session créée est introuvable après commit".to_owned())
        })
    }

    fn get_quiz_session(&self, id: QuizSessionId) -> CoreResult<Option<QuizSessionDetails>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        load_quiz_session_details(&connection, id)
    }

    fn record_quiz_answer(
        &self,
        session_id: QuizSessionId,
        answer: &QuizAnswer,
    ) -> CoreResult<GradedAnswer> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let details = load_quiz_session_details(&transaction, session_id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "session de quiz", reference: session_id.to_string() }
        })?;
        if let Some(existing) =
            details.answers.iter().find(|existing| existing.question_id == answer.question_id)
        {
            if existing == answer {
                let graded = grade_answer(&details.plan, existing)
                    .map_err(|error| CoreError::Conflict(error.to_string()))?;
                transaction.commit().map_err(map_sql_error)?;
                return Ok(graded);
            }
            return Err(CoreError::Conflict(format!(
                "une réponse différente est déjà enregistrée pour la question {}",
                answer.question_id
            )));
        }
        if details.session.state != QuizSessionState::InProgress {
            return Err(CoreError::Conflict(
                "la session de quiz n'est plus ouverte aux réponses".to_owned(),
            ));
        }
        if answer.answered_at < details.session.started_at || answer.answered_at > Utc::now() {
            return Err(CoreError::Conflict(
                "la réponse est horodatée hors de la fenêtre temporelle de la session".to_owned(),
            ));
        }
        let graded = grade_answer(&details.plan, answer)
            .map_err(|error| CoreError::Conflict(error.to_string()))?;
        let planned = details
            .plan
            .ordered_questions
            .iter()
            .find(|item| item.question_id == answer.question_id)
            .ok_or_else(|| {
                CoreError::Conflict("la réponse vise une question hors plan".to_owned())
            })?;
        let version_number: i64 = transaction
            .query_row(
                "SELECT version_no FROM question_versions WHERE id=?1 AND question_id=?2",
                params![answer.version_id.to_string(), answer.question_id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(map_sql_error)?
            .ok_or_else(|| {
                CoreError::Conflict("la version exacte de la réponse est introuvable".to_owned())
            })?;
        if u32::try_from(version_number).ok() != Some(planned.version_no) {
            return Err(CoreError::Conflict(
                "le numéro de version de la réponse ne correspond pas au plan".to_owned(),
            ));
        }
        let elapsed_ms = answer.elapsed_ms.map(i64::try_from).transpose().map_err(|error| {
            CoreError::Conflict(format!("durée de réponse hors limites : {error}"))
        })?;
        let selected_json =
            serde_json::to_string(&answer.selected_option_ids).map_err(|error| {
                CoreError::Persistence(format!("sérialisation des options sélectionnées : {error}"))
            })?;
        let grade_json = serde_json::to_string(&graded).map_err(|error| {
            CoreError::Persistence(format!("sérialisation de la correction : {error}"))
        })?;
        let answer_id = format!("{}:{}", session_id, answer.question_id);
        transaction.execute(
            "INSERT INTO quiz_answers(id,quiz_session_id,question_id,question_version,selected_options_json,
                                      is_correct,elapsed_ms,answered_at,question_version_id,grade_json)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![answer_id, session_id.to_string(), answer.question_id.to_string(), version_number,
                selected_json, graded.is_correct, elapsed_ms, answer.answered_at.to_rfc3339(),
                answer.version_id.to_string(), grade_json],
        ).map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(graded)
    }

    fn complete_quiz_session(&self, id: QuizSessionId) -> CoreResult<QuizSessionDetails> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let details = load_quiz_session_details(&transaction, id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "session de quiz", reference: id.to_string() }
        })?;
        if details.session.state == QuizSessionState::Completed {
            transaction.commit().map_err(map_sql_error)?;
            return Ok(details);
        }
        if details.session.state != QuizSessionState::InProgress {
            return Err(CoreError::Conflict(
                "une session abandonnée ne peut pas être terminée".to_owned(),
            ));
        }
        let grade = grade_quiz(&details.plan, &details.answers)
            .map_err(|error| CoreError::Conflict(error.to_string()))?;
        let grade_json = serde_json::to_string(&grade).map_err(|error| {
            CoreError::Persistence(format!("sérialisation du résultat du quiz : {error}"))
        })?;
        let correct_count = i64::try_from(grade.correct_count).map_err(|error| {
            CoreError::Persistence(format!("nombre de bonnes réponses hors limites : {error}"))
        })?;
        let score_basis_points = i64::from(grade.score_basis_points);
        let elapsed_total_ms = i64::try_from(grade.elapsed_total_ms).map_err(|error| {
            CoreError::Persistence(format!("durée totale hors limites : {error}"))
        })?;
        let finished_at = Utc::now();
        let changed = transaction
            .execute(
                "UPDATE quiz_sessions SET state='completed',finished_at=?1,grade_json=?2,
                 correct_count=?3,score_basis_points=?4,elapsed_total_ms=?5
             WHERE id=?6 AND state='in_progress'",
                params![
                    finished_at.to_rfc3339(),
                    grade_json,
                    correct_count,
                    score_basis_points,
                    elapsed_total_ms,
                    id.to_string()
                ],
            )
            .map_err(map_sql_error)?;
        if changed != 1 {
            return Err(CoreError::Conflict(
                "la session a changé pendant sa finalisation".to_owned(),
            ));
        }
        transaction.commit().map_err(map_sql_error)?;
        load_quiz_session_details(&connection, id)?.ok_or_else(|| {
            CoreError::Persistence("la session terminée est introuvable après commit".to_owned())
        })
    }

    fn abandon_quiz_session(&self, id: QuizSessionId) -> CoreResult<QuizSession> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let details = load_quiz_session_details(&transaction, id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "session de quiz", reference: id.to_string() }
        })?;
        if details.session.state == QuizSessionState::Abandoned {
            transaction.commit().map_err(map_sql_error)?;
            return Ok(details.session);
        }
        if details.session.state != QuizSessionState::InProgress {
            return Err(CoreError::Conflict(
                "une session terminée ne peut pas être abandonnée".to_owned(),
            ));
        }
        transaction.execute(
            "UPDATE quiz_sessions SET state='abandoned',finished_at=?1 WHERE id=?2 AND state='in_progress'",
            params![Utc::now().to_rfc3339(), id.to_string()],
        ).map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        load_quiz_session_details(&connection, id)?.map(|details| details.session).ok_or_else(
            || {
                CoreError::Persistence(
                    "la session abandonnée est introuvable après commit".to_owned(),
                )
            },
        )
    }

    fn list_quiz_sessions(
        &self,
        course_id: Option<CourseId>,
        limit: usize,
    ) -> CoreResult<Vec<QuizSession>> {
        if !(1..=500).contains(&limit) {
            return Err(CoreError::Conflict(
                "la limite de sessions de quiz doit être comprise entre 1 et 500".to_owned(),
            ));
        }
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT id,quiz_plan_id,course_id,state,started_at,finished_at,grade_json
             FROM quiz_sessions WHERE quiz_plan_id IS NOT NULL
               AND (?1 IS NULL OR course_id=?1)
             ORDER BY started_at DESC,id DESC LIMIT ?2",
            )
            .map_err(map_sql_error)?;
        let rows = statement
            .query_map(
                params![
                    course_id.map(|value| value.to_string()),
                    i64::try_from(limit).unwrap_or(500)
                ],
                row_to_quiz_session,
            )
            .map_err(map_sql_error)?;
        collect_rows(rows)
    }

    fn list_quiz_session_ids(&self) -> CoreResult<Vec<QuizSessionId>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare("SELECT id FROM quiz_sessions WHERE quiz_plan_id IS NOT NULL")
            .map_err(map_sql_error)?;
        let rows = statement
            .query_map([], |row| {
                let id: String = row.get(0)?;
                id.parse::<QuizSessionId>().map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        0,
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })
            })
            .map_err(map_sql_error)?;
        collect_rows(rows)
    }

    fn quiz_history(&self, course_id: CourseId) -> CoreResult<QuizHistorySnapshot> {
        use std::collections::BTreeMap;
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection.prepare(
            "SELECT a.question_id,a.question_version_id,a.is_correct,a.answered_at,v.payload_json
             FROM quiz_answers a
             JOIN quiz_sessions s ON s.id=a.quiz_session_id
             JOIN question_versions v ON v.id=a.question_version_id AND v.question_id=a.question_id
             WHERE s.course_id=?1 AND s.state='completed'
               AND a.question_version_id IS NOT NULL
             ORDER BY a.answered_at,a.id",
        ).map_err(map_sql_error)?;
        let rows = statement
            .query_map(params![course_id.to_string()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, bool>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })
            .map_err(map_sql_error)?;
        let mut questions: BTreeMap<(QuestionId, QuestionVersionId), (u32, u32, DateTime<Utc>)> =
            BTreeMap::new();
        let mut topics: BTreeMap<TopicId, (u32, u32, DateTime<Utc>)> = BTreeMap::new();
        for row in rows {
            let (question_text, version_text, is_correct, answered_at_text, payload_json) =
                row.map_err(map_sql_error)?;
            let question_id = question_text.parse::<QuestionId>().map_err(|error| {
                CoreError::Persistence(format!(
                    "identifiant de question invalide dans l'historique : {error}"
                ))
            })?;
            let version_id = version_text.parse::<QuestionVersionId>().map_err(|error| {
                CoreError::Persistence(format!(
                    "identifiant de version invalide dans l'historique : {error}"
                ))
            })?;
            let answered_at = DateTime::parse_from_rfc3339(&answered_at_text)
                .map_err(|error| {
                    CoreError::Persistence(format!("date de réponse invalide : {error}"))
                })?
                .with_timezone(&Utc);
            let payload: QuestionPayload =
                serde_json::from_str(&payload_json).map_err(|error| {
                    CoreError::Persistence(format!(
                        "payload de question invalide dans l'historique : {error}"
                    ))
                })?;
            payload.validate()?;
            let question_entry =
                questions.entry((question_id, version_id)).or_insert((0, 0, answered_at));
            question_entry.0 = question_entry.0.checked_add(1).ok_or_else(|| {
                CoreError::Persistence("compteur de tentatives de question hors limites".to_owned())
            })?;
            if is_correct {
                question_entry.1 = question_entry.1.checked_add(1).ok_or_else(|| {
                    CoreError::Persistence("compteur de bonnes réponses hors limites".to_owned())
                })?;
            }
            question_entry.2 = question_entry.2.max(answered_at);
            for topic_id in payload.topic_ids {
                let topic_entry = topics.entry(topic_id).or_insert((0, 0, answered_at));
                topic_entry.0 = topic_entry.0.checked_add(1).ok_or_else(|| {
                    CoreError::Persistence(
                        "compteur de tentatives de thème hors limites".to_owned(),
                    )
                })?;
                if is_correct {
                    topic_entry.1 = topic_entry.1.checked_add(1).ok_or_else(|| {
                        CoreError::Persistence(
                            "compteur de bonnes réponses de thème hors limites".to_owned(),
                        )
                    })?;
                }
                topic_entry.2 = topic_entry.2.max(answered_at);
            }
        }
        let snapshot = QuizHistorySnapshot {
            questions: questions
                .into_iter()
                .map(
                    |(
                        (question_id, version_id),
                        (attempts, correct_answers, last_attempted_at),
                    )| {
                        QuestionPerformance {
                            question_id,
                            version_id,
                            attempts,
                            correct_answers,
                            last_attempted_at: Some(last_attempted_at),
                        }
                    },
                )
                .collect(),
            topics: topics
                .into_iter()
                .map(|(topic_id, (attempts, correct_answers, last_attempted_at))| {
                    TopicPerformance {
                        topic_id,
                        attempts,
                        correct_answers,
                        last_attempted_at: Some(last_attempted_at),
                    }
                })
                .collect(),
        };
        snapshot.validate().map_err(|error| {
            CoreError::Persistence(format!("historique de quiz invalide : {error}"))
        })?;
        Ok(snapshot)
    }
}
