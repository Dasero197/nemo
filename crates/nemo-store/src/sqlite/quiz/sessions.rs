//! Sessions de quiz : démarrage, réponses, clôture, abandon et liste.

use super::*;

impl SqliteStore {
    pub(super) fn create_quiz_session_impl(
        &self,
        session: &QuizSession,
    ) -> CoreResult<QuizSessionDetails> {
        session.validate().map_err(|error| CoreError::InvalidArgument(error.to_string()))?;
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

    pub(super) fn get_quiz_session_impl(
        &self,
        id: QuizSessionId,
    ) -> CoreResult<Option<QuizSessionDetails>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        load_quiz_session_details(&connection, id)
    }

    pub(super) fn record_quiz_answer_impl(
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
                    .map_err(|error| CoreError::InvalidArgument(error.to_string()))?;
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
        // Si l'horloge a reculé depuis le début de la session, `started_at` est dans le futur :
        // la réponse datée de ce début (la plus petite date valide) reste acceptée.
        let latest_allowed = Utc::now().max(details.session.started_at);
        if answer.answered_at < details.session.started_at || answer.answered_at > latest_allowed {
            return Err(CoreError::Conflict(
                "la réponse est horodatée hors de la fenêtre temporelle de la session".to_owned(),
            ));
        }
        let graded = grade_answer(&details.plan, answer)
            .map_err(|error| CoreError::InvalidArgument(error.to_string()))?;
        let planned = details
            .plan
            .ordered_questions
            .iter()
            .find(|item| item.question_id == answer.question_id)
            .ok_or_else(|| {
                CoreError::InvalidArgument("la réponse vise une question hors plan".to_owned())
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
                CoreError::InvalidArgument(
                    "la version exacte de la réponse est introuvable".to_owned(),
                )
            })?;
        if u32::try_from(version_number).ok() != Some(planned.version_no) {
            return Err(CoreError::InvalidArgument(
                "le numéro de version de la réponse ne correspond pas au plan".to_owned(),
            ));
        }
        let elapsed_ms = answer.elapsed_ms.map(i64::try_from).transpose().map_err(|error| {
            CoreError::InvalidArgument(format!("durée de réponse hors limites : {error}"))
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

    pub(super) fn complete_quiz_session_impl(
        &self,
        id: QuizSessionId,
    ) -> CoreResult<QuizSessionDetails> {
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
            .map_err(|error| CoreError::InvalidArgument(error.to_string()))?;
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
        let finished_at = Utc::now().max(details.session.started_at);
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

    pub(super) fn abandon_quiz_session_impl(&self, id: QuizSessionId) -> CoreResult<QuizSession> {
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
            params![Utc::now().max(details.session.started_at).to_rfc3339(), id.to_string()],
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

    pub(super) fn list_quiz_sessions_impl(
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

    pub(super) fn list_quiz_session_ids_impl(&self) -> CoreResult<Vec<QuizSessionId>> {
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
