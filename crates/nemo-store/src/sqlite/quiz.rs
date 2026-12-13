use super::*;

mod history;
mod plans;
mod sessions;

impl QuizRepository for SqliteStore {
    fn create_quiz_plan(&self, record: &QuizPlanRecord) -> CoreResult<()> {
        self.create_quiz_plan_impl(record)
    }

    fn get_quiz_plan(&self, id: QuizPlanId) -> CoreResult<Option<QuizPlanRecord>> {
        self.get_quiz_plan_impl(id)
    }

    fn create_quiz_session(&self, session: &QuizSession) -> CoreResult<QuizSessionDetails> {
        self.create_quiz_session_impl(session)
    }

    fn get_quiz_session(&self, id: QuizSessionId) -> CoreResult<Option<QuizSessionDetails>> {
        self.get_quiz_session_impl(id)
    }

    fn record_quiz_answer(
        &self,
        session_id: QuizSessionId,
        answer: &QuizAnswer,
    ) -> CoreResult<GradedAnswer> {
        self.record_quiz_answer_impl(session_id, answer)
    }

    fn complete_quiz_session(&self, id: QuizSessionId) -> CoreResult<QuizSessionDetails> {
        self.complete_quiz_session_impl(id)
    }

    fn abandon_quiz_session(&self, id: QuizSessionId) -> CoreResult<QuizSession> {
        self.abandon_quiz_session_impl(id)
    }

    fn list_quiz_sessions(
        &self,
        course_id: Option<CourseId>,
        limit: usize,
    ) -> CoreResult<Vec<QuizSession>> {
        self.list_quiz_sessions_impl(course_id, limit)
    }

    fn list_quiz_session_ids(&self) -> CoreResult<Vec<QuizSessionId>> {
        self.list_quiz_session_ids_impl()
    }

    fn quiz_history(&self, course_id: CourseId) -> CoreResult<QuizHistorySnapshot> {
        self.quiz_history_impl(course_id)
    }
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
