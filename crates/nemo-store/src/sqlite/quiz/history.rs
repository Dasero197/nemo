//! Historique agrégé des quiz d'un cours.

use super::*;

impl SqliteStore {
    pub(super) fn quiz_history_impl(&self, course_id: CourseId) -> CoreResult<QuizHistorySnapshot> {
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
        let redirects = load_topic_redirects(&connection)?;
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
            let mut payload: QuestionPayload =
                serde_json::from_str(&payload_json).map_err(|error| {
                    CoreError::Persistence(format!(
                        "payload de question invalide dans l'historique : {error}"
                    ))
                })?;
            redirect_payload_topics(&redirects, &mut payload);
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
