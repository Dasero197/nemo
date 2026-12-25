use super::*;

fn read_quiz_session(row: &Row<'_>) -> rusqlite::Result<QuizSession> {
    let id: String = row.get(0)?;
    let plan_id: String = row.get(1)?;
    let course_id: String = row.get(2)?;
    let state: String = row.get(3)?;
    let started_at: String = row.get(4)?;
    let finished_at: Option<String> = row.get(5)?;
    let grade_json: Option<String> = row.get(6)?;
    let grade = grade_json
        .map(|value| serde_json::from_str(&value).map_err(|error| conversion_error(6, error)))
        .transpose()?;
    let state = match state.as_str() {
        "in_progress" => QuizSessionState::InProgress,
        "completed" => QuizSessionState::Completed,
        "abandoned" => QuizSessionState::Abandoned,
        _ => {
            return Err(conversion_error(
                3,
                std::io::Error::new(std::io::ErrorKind::InvalidData, "état de session inconnu"),
            ));
        }
    };
    let session = QuizSession {
        id: parse_sql_id(0, &id)?,
        plan_id: parse_sql_id(1, &plan_id)?,
        course_id: parse_sql_id(2, &course_id)?,
        state,
        started_at: parse_sql_datetime(4, &started_at)?,
        finished_at: finished_at.map(|value| parse_sql_datetime(5, &value)).transpose()?,
        grade,
    };
    session.validate().map_err(|error| conversion_error(3, error))?;
    Ok(session)
}

fn read_review_iteration(row: &Row<'_>) -> rusqlite::Result<ReviewIteration> {
    let id: String = row.get(0)?;
    let state: String = row.get(5)?;
    let cursor: i64 = row.get(6)?;
    let revision_mode: bool = row.get(7)?;
    let items_json: String = row.get(8)?;
    let revision: i64 = row.get(9)?;
    let created_at: String = row.get(10)?;
    let updated_at: String = row.get(11)?;
    let completed_at: Option<String> = row.get(12)?;
    let items = serde_json::from_str(&items_json).map_err(|error| conversion_error(8, error))?;
    Ok(ReviewIteration {
        id: parse_sql_id(0, &id)?,
        kind: row.get(1)?,
        scope_type: row.get(2)?,
        scope_ref: row.get(3)?,
        title: row.get(4)?,
        state: parse_sql_enum(5, &state)?,
        cursor: usize::try_from(cursor).map_err(|error| conversion_error(6, error))?,
        revision_mode,
        items,
        revision: u64::try_from(revision).map_err(|error| conversion_error(9, error))?,
        created_at: parse_sql_datetime(10, &created_at)?,
        updated_at: parse_sql_datetime(11, &updated_at)?,
        completed_at: completed_at.map(|value| parse_sql_datetime(12, &value)).transpose()?,
    })
}

fn read_processing_job(row: &Row<'_>) -> rusqlite::Result<ProcessingJob> {
    let id: String = row.get(0)?;
    let target_type: String = row.get(1)?;
    let target_id: String = row.get(2)?;
    let job_type: String = row.get(3)?;
    let state: String = row.get(4)?;
    let stage: Option<String> = row.get(6)?;
    let attempt_count: i64 = row.get(7)?;
    let max_attempts: i64 = row.get(8)?;
    let started_at: Option<String> = row.get(9)?;
    let finished_at: Option<String> = row.get(10)?;
    let error_code: Option<String> = row.get(11)?;
    let error_message: Option<String> = row.get(12)?;
    let created_at: String = row.get(13)?;
    let updated_at: String = row.get(14)?;
    let failure = parse_processing_failure(11, error_code, error_message)?;
    let attempt_count = u32::try_from(attempt_count).map_err(|error| conversion_error(7, error))?;
    let max_attempts = u32::try_from(max_attempts).map_err(|error| conversion_error(8, error))?;
    let target = ProcessingTarget::from_parts(&target_type, &target_id)
        .map_err(|error| conversion_error(1, error))?;

    Ok(ProcessingJob {
        id: parse_sql_id(0, &id)?,
        target,
        job_type: parse_sql_enum(3, &job_type)?,
        state: parse_sql_enum(4, &state)?,
        progress: row.get(5)?,
        stage: stage.map(|value| parse_sql_enum(6, &value)).transpose()?,
        attempt_count,
        max_attempts,
        started_at: started_at.map(|value| parse_sql_datetime(9, &value)).transpose()?,
        finished_at: finished_at.map(|value| parse_sql_datetime(10, &value)).transpose()?,
        failure,
        created_at: parse_sql_datetime(13, &created_at)?,
        updated_at: parse_sql_datetime(14, &updated_at)?,
    })
}

fn read_processing_run(row: &Row<'_>) -> rusqlite::Result<ProcessingRun> {
    let id: String = row.get(0)?;
    let job_id: String = row.get(1)?;
    let attempt_number: i64 = row.get(2)?;
    let options_json: String = row.get(6)?;
    let schema_version: Option<String> = row.get(10)?;
    let validation_state: String = row.get(11)?;
    let state: String = row.get(12)?;
    let error_code: Option<String> = row.get(13)?;
    let error_message: Option<String> = row.get(14)?;
    let created_at: String = row.get(15)?;
    let finished_at: Option<String> = row.get(16)?;
    let input_manifest_sha256: Option<String> = row.get(17)?;
    let input_manifest_size: Option<i64> = row.get(18)?;
    let output_sha256: Option<String> = row.get(19)?;
    let output_size: Option<i64> = row.get(20)?;
    let options =
        serde_json::from_str(&options_json).map_err(|error| conversion_error(6, error))?;
    let attempt_number =
        u32::try_from(attempt_number).map_err(|error| conversion_error(2, error))?;
    validate_processing_fingerprint(17, input_manifest_sha256.as_deref(), input_manifest_size)?;
    validate_processing_fingerprint(19, output_sha256.as_deref(), output_size)?;

    Ok(ProcessingRun {
        id: parse_sql_id(0, &id)?,
        job_id: parse_sql_id(1, &job_id)?,
        attempt_number,
        engine: row.get(3)?,
        engine_version: row.get(4)?,
        model_id: row.get(5)?,
        options,
        prompt_version: row.get(7)?,
        input_manifest_path: row.get(8)?,
        input_manifest_sha256,
        input_manifest_size_bytes: input_manifest_size
            .map(|value| u64::try_from(value).map_err(|error| conversion_error(18, error)))
            .transpose()?,
        output_path: row.get(9)?,
        output_sha256,
        output_size_bytes: output_size
            .map(|value| u64::try_from(value).map_err(|error| conversion_error(20, error)))
            .transpose()?,
        schema_version,
        validation_state: parse_sql_enum(11, &validation_state)?,
        state: parse_sql_enum(12, &state)?,
        failure: parse_processing_failure(13, error_code, error_message)?,
        created_at: parse_sql_datetime(15, &created_at)?,
        finished_at: finished_at.map(|value| parse_sql_datetime(16, &value)).transpose()?,
    })
}

fn validate_processing_fingerprint(
    hash_index: usize,
    hash: Option<&str>,
    size: Option<i64>,
) -> rusqlite::Result<()> {
    let invalid = || {
        conversion_error(
            hash_index,
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "empreinte et taille de traitement incohérentes",
            ),
        )
    };
    match (hash, size) {
        (None, None) => Ok(()),
        (Some(hash), Some(size))
            if size >= 0
                && hash.len() == 64
                && hash
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)) =>
        {
            Ok(())
        }
        _ => Err(invalid()),
    }
}

/// Lit une ligne ; si une valeur ne se convertit pas, l'erreur nomme la table et
/// l'identifiant de la ligne (première colonne) pour que le message les cite.
fn located<T>(
    table: &'static str,
    row: &Row<'_>,
    read: fn(&Row<'_>) -> rusqlite::Result<T>,
) -> rusqlite::Result<T> {
    read(row).map_err(|error| match error {
        SqlError::FromSqlConversionFailure(index, kind, source) => {
            let row_id = row.get::<_, String>(0).ok();
            SqlError::FromSqlConversionFailure(
                index,
                kind,
                Box::new(nemo_fs::sqlite::StoredValueError::new(table, row_id, source)),
            )
        }
        other => other,
    })
}
pub(super) fn row_to_quiz_session(row: &Row<'_>) -> rusqlite::Result<QuizSession> {
    located("quiz_sessions", row, read_quiz_session)
}

pub(super) fn row_to_review_iteration(row: &Row<'_>) -> rusqlite::Result<ReviewIteration> {
    located("review_iterations", row, read_review_iteration)
}

pub(super) fn row_to_processing_job(row: &Row<'_>) -> rusqlite::Result<ProcessingJob> {
    located("processing_jobs", row, read_processing_job)
}

pub(super) fn row_to_processing_run(row: &Row<'_>) -> rusqlite::Result<ProcessingRun> {
    located("processing_runs", row, read_processing_run)
}

pub(super) fn row_to_year(row: &Row<'_>) -> rusqlite::Result<AcademicYear> {
    located("academic_years", row, read_year)
}

pub(super) fn row_to_course(row: &Row<'_>) -> rusqlite::Result<Course> {
    located("courses", row, read_course)
}

pub(super) fn row_to_session(row: &Row<'_>) -> rusqlite::Result<Session> {
    located("sessions", row, read_session)
}

pub(super) fn row_to_material(row: &Row<'_>) -> rusqlite::Result<Material> {
    located("materials", row, read_material)
}

pub(super) fn row_to_question(row: &Row<'_>) -> rusqlite::Result<QuizQuestion> {
    located("quiz_questions", row, read_question)
}

pub(super) fn row_to_question_version(row: &Row<'_>) -> rusqlite::Result<QuestionVersion> {
    located("question_versions", row, read_question_version)
}

pub(super) fn row_to_topic(row: &Row<'_>) -> rusqlite::Result<Topic> {
    located("topics", row, read_topic)
}

pub(super) fn row_to_topic_suggestion(row: &Row<'_>) -> rusqlite::Result<TopicSuggestion> {
    located("tag_suggestions", row, read_topic_suggestion)
}

pub(super) fn row_to_topic_relation(row: &Row<'_>) -> rusqlite::Result<TopicRelation> {
    located("topic_relations", row, read_topic_relation)
}

pub(super) fn parse_processing_failure(
    index: usize,
    code: Option<String>,
    message: Option<String>,
) -> rusqlite::Result<Option<ProcessingFailure>> {
    match (code, message) {
        (None, None) => Ok(None),
        (Some(code), Some(message)) => ProcessingFailure::new(code, message)
            .map(Some)
            .map_err(|error| conversion_error(index, error)),
        _ => Err(conversion_error(
            index,
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "code et message d'erreur doivent être tous deux renseignés",
            ),
        )),
    }
}

pub(super) fn collect_rows<T>(
    rows: impl Iterator<Item = rusqlite::Result<T>>,
) -> CoreResult<Vec<T>> {
    let mut values = Vec::new();
    for row in rows {
        values.push(row.map_err(map_sql_error)?);
    }
    Ok(values)
}

fn read_year(row: &Row<'_>) -> rusqlite::Result<AcademicYear> {
    let id: String = row.get(0)?;
    let start: Option<String> = row.get(2)?;
    let end: Option<String> = row.get(3)?;
    let created: String = row.get(6)?;
    Ok(AcademicYear {
        id: parse_sql_id(0, &id)?,
        label: row.get(1)?,
        start_date: start.map(|v| parse_sql_date(2, &v)).transpose()?,
        end_date: end.map(|v| parse_sql_date(3, &v)).transpose()?,
        timezone: row.get(4)?,
        is_active: row.get(5)?,
        created_at: parse_sql_datetime(6, &created)?,
    })
}

fn read_course(row: &Row<'_>) -> rusqlite::Result<Course> {
    let id: String = row.get(0)?;
    let year: String = row.get(1)?;
    let status: String = row.get(4)?;
    let created: String = row.get(5)?;
    let updated: String = row.get(6)?;
    let transcription_profile_json: String = row.get(7)?;
    let transcription_profile = serde_json::from_str(&transcription_profile_json)
        .map_err(|error| conversion_error(7, error))?;
    Ok(Course {
        id: parse_sql_id(0, &id)?,
        academic_year_id: parse_sql_id(1, &year)?,
        name: row.get(2)?,
        slug: row.get(3)?,
        status: parse_sql_enum(4, &status)?,
        created_at: parse_sql_datetime(5, &created)?,
        updated_at: parse_sql_datetime(6, &updated)?,
        transcription_profile,
    })
}

fn read_session(row: &Row<'_>) -> rusqlite::Result<Session> {
    let id: String = row.get(0)?;
    let course: String = row.get(1)?;
    let date: String = row.get(2)?;
    let status: String = row.get(4)?;
    let created: String = row.get(6)?;
    let updated: String = row.get(7)?;
    Ok(Session {
        id: parse_sql_id(0, &id)?,
        course_id: parse_sql_id(1, &course)?,
        session_date: parse_sql_date(2, &date)?,
        title: row.get(3)?,
        status: parse_sql_enum(4, &status)?,
        summary: row.get(5)?,
        created_at: parse_sql_datetime(6, &created)?,
        updated_at: parse_sql_datetime(7, &updated)?,
    })
}

fn read_material(row: &Row<'_>) -> rusqlite::Result<Material> {
    let id: String = row.get(0)?;
    let course_id: String = row.get(1)?;
    let source_kind: String = row.get(2)?;
    let media_kind: String = row.get(3)?;
    let size_bytes: i64 = row.get(7)?;
    let metadata_json: String = row.get(8)?;
    let created_at: String = row.get(9)?;
    let archived_at: Option<String> = row.get(10)?;
    let sensitive: bool = row.get(11)?;
    let original_removed: bool = row.get(12)?;
    let size_bytes = u64::try_from(size_bytes).map_err(|error| conversion_error(7, error))?;
    let metadata =
        serde_json::from_str(&metadata_json).map_err(|error| conversion_error(8, error))?;
    Ok(Material {
        id: parse_sql_id(0, &id)?,
        course_id: parse_sql_id(1, &course_id)?,
        source_kind: parse_sql_enum(2, &source_kind)?,
        media_kind: parse_sql_enum(3, &media_kind)?,
        original_name: row.get(4)?,
        stored_path: row.get(5)?,
        sha256: row.get(6)?,
        size_bytes,
        metadata,
        sensitive,
        original_removed,
        created_at: parse_sql_datetime(9, &created_at)?,
        archived_at: archived_at.map(|value| parse_sql_datetime(10, &value)).transpose()?,
    })
}

fn read_question(row: &Row<'_>) -> rusqlite::Result<QuizQuestion> {
    let id: String = row.get(0)?;
    let course_id: String = row.get(1)?;
    let question_type: String = row.get(2)?;
    let active_version_id: Option<String> = row.get(3)?;
    let state: String = row.get(4)?;
    let created_at: String = row.get(5)?;
    Ok(QuizQuestion {
        id: parse_sql_id(0, &id)?,
        course_id: parse_sql_id(1, &course_id)?,
        question_type: parse_sql_enum(2, &question_type)?,
        active_version_id: active_version_id.map(|value| parse_sql_id(3, &value)).transpose()?,
        state: parse_sql_enum(4, &state)?,
        created_at: parse_sql_datetime(5, &created_at)?,
    })
}

fn read_question_version(row: &Row<'_>) -> rusqlite::Result<QuestionVersion> {
    let id: String = row.get(0)?;
    let question_id: String = row.get(1)?;
    let version_no: i64 = row.get(2)?;
    let payload_json: String = row.get(3)?;
    let state: String = row.get(4)?;
    let created_at: String = row.get(5)?;
    let approved_at: Option<String> = row.get(6)?;
    let payload =
        serde_json::from_str(&payload_json).map_err(|error| conversion_error(3, error))?;
    let version_no = u32::try_from(version_no).map_err(|error| conversion_error(2, error))?;
    Ok(QuestionVersion {
        id: parse_sql_id(0, &id)?,
        question_id: parse_sql_id(1, &question_id)?,
        version_no,
        payload,
        state: parse_sql_enum(4, &state)?,
        created_at: parse_sql_datetime(5, &created_at)?,
        approved_at: approved_at.map(|value| parse_sql_datetime(6, &value)).transpose()?,
    })
}

fn read_topic(row: &Row<'_>) -> rusqlite::Result<Topic> {
    let id: String = row.get(0)?;
    let course_id: String = row.get(1)?;
    let parent_id: Option<String> = row.get(4)?;
    let aliases_json: String = row.get(5)?;
    let review_state: String = row.get(7)?;
    let aliases =
        serde_json::from_str(&aliases_json).map_err(|error| conversion_error(5, error))?;
    Ok(Topic {
        id: parse_sql_id(0, &id)?,
        course_id: parse_sql_id(1, &course_id)?,
        name: row.get(2)?,
        slug: row.get(3)?,
        parent_id: parent_id.map(|value| parse_sql_id(4, &value)).transpose()?,
        aliases,
        description: row.get(6)?,
        review_state: parse_sql_enum(7, &review_state)?,
    })
}

fn read_topic_suggestion(row: &Row<'_>) -> rusqlite::Result<TopicSuggestion> {
    let id: String = row.get(0)?;
    let target_session_id: String = row.get(1)?;
    let suggested_topic_id: Option<String> = row.get(3)?;
    let state: String = row.get(6)?;
    let created_at: String = row.get(7)?;
    let evidence_json: String = row.get(9)?;
    let evidence: Vec<TopicSuggestionEvidence> =
        serde_json::from_str(&evidence_json).map_err(|error| conversion_error(9, error))?;
    let confidence: f64 = row.get(5)?;
    Ok(TopicSuggestion {
        id: parse_sql_id(0, &id)?,
        target_session_id: parse_sql_id(1, &target_session_id)?,
        suggested_label: row.get(2)?,
        suggested_topic_id: suggested_topic_id.map(|value| parse_sql_id(3, &value)).transpose()?,
        model_run_id: row.get(4)?,
        confidence,
        state: parse_sql_enum(6, &state)?,
        created_at: parse_sql_datetime(7, &created_at)?,
        reason: row.get(8)?,
        evidence,
    })
}

fn read_topic_relation(row: &Row<'_>) -> rusqlite::Result<TopicRelation> {
    let id: String = row.get(0)?;
    let source_topic_id: String = row.get(1)?;
    let target_topic_id: String = row.get(2)?;
    let relation_kind: String = row.get(3)?;
    let origin: String = row.get(4)?;
    let approved_at: Option<String> = row.get(6)?;
    Ok(TopicRelation {
        id: parse_sql_id(0, &id)?,
        source_topic_id: parse_sql_id(1, &source_topic_id)?,
        target_topic_id: parse_sql_id(2, &target_topic_id)?,
        relation_kind: parse_sql_enum(3, &relation_kind)?,
        origin: parse_sql_enum(4, &origin)?,
        confidence: row.get(5)?,
        approved_at: approved_at.map(|value| parse_sql_datetime(6, &value)).transpose()?,
    })
}

pub(super) fn parse_id<T: FromStr<Err = nemo_domain::DomainError>>(value: &str) -> CoreResult<T> {
    value.parse().map_err(CoreError::from)
}
pub(super) fn parse_sql_id<T: FromStr<Err = nemo_domain::DomainError>>(
    index: usize,
    value: &str,
) -> rusqlite::Result<T> {
    value.parse().map_err(|error| conversion_error(index, error))
}
pub(super) fn parse_sql_date(index: usize, value: &str) -> rusqlite::Result<NaiveDate> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|error| conversion_error(index, error))
}
pub(super) fn parse_sql_datetime(index: usize, value: &str) -> rusqlite::Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .map(|date| date.with_timezone(&Utc))
        .map_err(|error| conversion_error(index, error))
}
pub(super) fn parse_sql_enum<T: FromStr<Err = nemo_domain::DomainError>>(
    index: usize,
    value: &str,
) -> rusqlite::Result<T> {
    value.parse().map_err(|error| conversion_error(index, error))
}
pub(super) fn conversion_error(
    index: usize,
    error: impl std::error::Error + Send + Sync + 'static,
) -> SqlError {
    SqlError::FromSqlConversionFailure(index, Type::Text, Box::new(error))
}

/// Traduit une erreur SQLite en erreur applicative : une seule voie, jamais le
/// texte brut de SQLite. Les unicités qu'un utilisateur peut provoquer disent quoi
/// changer ; les autres contraintes renvoient vers `nemo doctor`.
pub(super) fn map_sql_error(error: SqlError) -> CoreError {
    if let Some(columns) = nemo_fs::sqlite::unique_constraint_columns(&error) {
        let columns: Vec<&str> = columns.iter().map(String::as_str).collect();
        match columns.as_slice() {
            ["academic_years.label"] => {
                return CoreError::Conflict(
                    "une année porte déjà ce libellé ; choisis-en un autre (`nemo year list` \
                     montre les années)"
                        .to_owned(),
                );
            }
            ["courses.academic_year_id", "courses.slug"] => {
                return CoreError::Conflict(
                    "un cours de cette année occupe déjà le même dossier (nom identique une fois \
                     simplifié) ; choisis un autre nom (`nemo course list` montre les cours)"
                        .to_owned(),
                );
            }
            // Deux démarrages simultanés : le second perd la course sur l'index unique.
            [index] if index.contains("idx_review_iterations_single_current") => {
                return CoreError::Conflict(
                    "une itération de revue est déjà ouverte ; reprends-la avec `nemo iter \
                     resume` ou annule-la avec `nemo iter cancel` avant d'en démarrer une autre"
                        .to_owned(),
                );
            }
            _ => {}
        }
    }
    let explained = nemo_fs::sqlite::explain(&error, None, nemo_fs::sqlite::Role::VaultDatabase);
    match explained.kind {
        nemo_fs::sqlite::Kind::Constraint => CoreError::Conflict(explained.message),
        _ => CoreError::Persistence(explained.message),
    }
}
