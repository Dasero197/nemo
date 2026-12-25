use super::*;

impl ProcessingJobRepository for SqliteStore {
    fn create_processing_job(&self, job: &ProcessingJob) -> CoreResult<()> {
        if job.state != JobState::Queued || job.attempt_count != 0 || job.progress != 0.0 {
            return Err(CoreError::Conflict(
                "un nouveau job doit être en attente, à zéro tentative et sans progression"
                    .to_owned(),
            ));
        }
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        // L'état du cours est relu dans la même transaction que l'insertion : un
        // archivage concurrent ne laisse pas passer un nouveau traitement.
        let course_status = match job.target {
            ProcessingTarget::Session(id) => transaction.query_row(
                "SELECT c.status FROM sessions s JOIN courses c ON c.id=s.course_id WHERE s.id=?1",
                params![id.to_string()],
                |row| row.get::<_, String>(0),
            ),
            ProcessingTarget::Material(id) => transaction.query_row(
                "SELECT c.status FROM materials m JOIN courses c ON c.id=m.course_id
                 WHERE m.id=?1 AND m.archived_at IS NULL",
                params![id.to_string()],
                |row| row.get::<_, String>(0),
            ),
        }
        .optional()
        .map_err(map_sql_error)?;
        if course_status.as_deref() == Some("archived") {
            return Err(CoreError::Conflict(
                "le cours est archivé : il est en lecture seule, aucun traitement n'est possible ; \
                 rouvre-le avec `nemo course reopen <cours>`"
                    .to_owned(),
            ));
        }
        if course_status.is_none() {
            let (entity, reference) = match job.target {
                ProcessingTarget::Session(id) => ("séance", id.to_string()),
                ProcessingTarget::Material(id) => ("ressource", id.to_string()),
            };
            return Err(CoreError::NotFound { entity, reference });
        }
        transaction
            .execute(
                "INSERT INTO processing_jobs(
                    id,target_type,target_id,job_type,state,progress,stage,
                    started_at,finished_at,error_code,error_message,created_at,
                    attempt_count,max_attempts,updated_at
                 ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
                params![
                    job.id.to_string(),
                    job.target.target_type(),
                    job.target.target_id(),
                    job.job_type.as_str(),
                    job.state.as_str(),
                    job.progress,
                    job.stage.map(ProcessingStage::as_str),
                    job.started_at.map(|value| value.to_rfc3339()),
                    job.finished_at.map(|value| value.to_rfc3339()),
                    job.failure.as_ref().map(|failure| failure.code.as_str()),
                    job.failure.as_ref().map(|failure| failure.message.as_str()),
                    job.created_at.to_rfc3339(),
                    i64::from(job.attempt_count),
                    i64::from(job.max_attempts),
                    job.updated_at.to_rfc3339(),
                ],
            )
            .map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn get_processing_job(&self, id: JobId) -> CoreResult<Option<ProcessingJob>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection
            .query_row(
                "SELECT id,target_type,target_id,job_type,state,progress,stage,
                        attempt_count,max_attempts,started_at,finished_at,
                        error_code,error_message,created_at,updated_at
                 FROM processing_jobs WHERE id=?1",
                params![id.to_string()],
                row_to_processing_job,
            )
            .optional()
            .map_err(map_sql_error)
    }

    fn find_processing_jobs_by_prefix(&self, prefix: &str) -> CoreResult<Vec<ProcessingJob>> {
        let prefix = prefix.trim().to_ascii_lowercase();
        if prefix.len() < 4
            || prefix.len() > 36
            || !prefix.chars().all(|value| value.is_ascii_hexdigit())
        {
            return Err(CoreError::InvalidArgument(
                "référence de job invalide : utilise au moins quatre caractères hexadécimaux ; `nemo jobs list` montre les existants"
                    .to_owned(),
            ));
        }
        let pattern = format!("{prefix}%");
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT id,target_type,target_id,job_type,state,progress,stage,
                        attempt_count,max_attempts,started_at,finished_at,
                        error_code,error_message,created_at,updated_at
                 FROM processing_jobs
                 WHERE lower(id) LIKE ?1
                    OR (lower(substr(replace(id,'-',''),1,4) || substr(replace(id,'-',''),21,12)) LIKE ?1)
                 ORDER BY created_at DESC,id DESC LIMIT 2",
            )
            .map_err(map_sql_error)?;
        collect_rows(
            statement.query_map(params![pattern], row_to_processing_job).map_err(map_sql_error)?,
        )
    }

    fn list_processing_jobs(
        &self,
        state: Option<JobState>,
        limit: usize,
    ) -> CoreResult<Vec<ProcessingJob>> {
        if !(1..=100).contains(&limit) {
            return Err(CoreError::InvalidArgument(
                "la limite des jobs doit être comprise entre 1 et 100".to_owned(),
            ));
        }
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT id,target_type,target_id,job_type,state,progress,stage,
                        attempt_count,max_attempts,started_at,finished_at,
                        error_code,error_message,created_at,updated_at
                 FROM processing_jobs
                 WHERE (?1 IS NULL OR state=?1)
                 ORDER BY created_at DESC,id DESC LIMIT ?2",
            )
            .map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(
                    params![state.map(JobState::as_str), limit as i64],
                    row_to_processing_job,
                )
                .map_err(map_sql_error)?,
        )
    }

    fn list_active_processing_jobs_for_course(
        &self,
        course_id: CourseId,
    ) -> CoreResult<Vec<ProcessingJob>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT id,target_type,target_id,job_type,state,progress,stage,
                        attempt_count,max_attempts,started_at,finished_at,
                        error_code,error_message,created_at,updated_at
                 FROM processing_jobs p
                 WHERE p.state IN ('queued','running') AND (
                     (p.target_type='session'
                      AND p.target_id IN (SELECT id FROM sessions WHERE course_id=?1))
                     OR (p.target_type IN ('material','resource')
                      AND p.target_id IN (SELECT id FROM materials WHERE course_id=?1))
                 )
                 ORDER BY created_at,id",
            )
            .map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(params![course_id.to_string()], row_to_processing_job)
                .map_err(map_sql_error)?,
        )
    }

    fn list_processing_jobs_for_target(
        &self,
        target: ProcessingTarget,
        job_type: ProcessingJobType,
        limit: usize,
    ) -> CoreResult<Vec<ProcessingJob>> {
        if !(1..=100).contains(&limit) {
            return Err(CoreError::InvalidArgument(
                "la limite des jobs ciblés doit être comprise entre 1 et 100".to_owned(),
            ));
        }
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT id,target_type,target_id,job_type,state,progress,stage,
                        attempt_count,max_attempts,started_at,finished_at,
                        error_code,error_message,created_at,updated_at
                 FROM processing_jobs
                 WHERE target_type=?1 AND target_id=?2 AND job_type=?3
                 ORDER BY created_at DESC,id DESC LIMIT ?4",
            )
            .map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(
                    params![
                        target.target_type(),
                        target.target_id(),
                        job_type.as_str(),
                        limit as i64
                    ],
                    row_to_processing_job,
                )
                .map_err(map_sql_error)?,
        )
    }

    fn list_processing_runs(&self, job_id: JobId) -> CoreResult<Vec<ProcessingRun>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT id,job_id,attempt_number,engine,engine_version,model_id,
                        options_json,prompt_version,input_manifest_path,output_path,
                        schema_version,validation_state,state,error_code,error_message,
                        created_at,finished_at,input_manifest_sha256,input_manifest_size_bytes,
                        output_sha256,output_size_bytes
                 FROM processing_runs WHERE job_id=?1 ORDER BY attempt_number ASC",
            )
            .map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(params![job_id.to_string()], row_to_processing_run)
                .map_err(map_sql_error)?,
        )
    }

    fn start_processing_attempt(&self, job: &ProcessingJob, run: &ProcessingRun) -> CoreResult<()> {
        if job.state != JobState::Running
            || run.state != ProcessingRunState::Running
            || run.job_id != job.id
            || run.attempt_number != job.attempt_count
            || job.attempt_count == 0
            || job.attempt_count > job.max_attempts
        {
            return Err(CoreError::Conflict(
                "job et run incohérents pour le démarrage d'une tentative".to_owned(),
            ));
        }

        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let changed = transaction
            .execute(
                "UPDATE processing_jobs
                 SET state='running',progress=?1,stage=?2,started_at=?3,finished_at=NULL,
                     error_code=NULL,error_message=NULL,attempt_count=?4,updated_at=?5
                 WHERE id=?6 AND state='queued' AND attempt_count=?7 AND max_attempts>=?4",
                params![
                    job.progress,
                    job.stage.map(ProcessingStage::as_str),
                    job.started_at.map(|value| value.to_rfc3339()),
                    i64::from(job.attempt_count),
                    job.updated_at.to_rfc3339(),
                    job.id.to_string(),
                    i64::from(job.attempt_count - 1),
                ],
            )
            .map_err(map_sql_error)?;
        if changed != 1 {
            return Err(CoreError::Conflict(
                "le job n'est plus en attente ou sa tentative a déjà été démarrée".to_owned(),
            ));
        }
        transaction
            .execute(
                "INSERT INTO processing_runs(
                    id,job_id,engine,engine_version,model_id,options_json,prompt_version,
                    input_manifest_path,output_path,schema_version,validation_state,created_at,
                    attempt_number,state,finished_at,error_code,error_message,
                    input_manifest_sha256,input_manifest_size_bytes
                 ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,NULL,?9,?10,?11,?12,'running',NULL,NULL,NULL,?13,?14)",
                params![
                    run.id.to_string(),
                    run.job_id.to_string(),
                    run.engine,
                    run.engine_version,
                    run.model_id,
                    serde_json::to_string(&run.options)
                        .map_err(|error| CoreError::Persistence(error.to_string()))?,
                    run.prompt_version,
                    run.input_manifest_path,
                    run.schema_version,
                    run.validation_state.as_str(),
                    run.created_at.to_rfc3339(),
                    i64::from(run.attempt_number),
                    run.input_manifest_sha256,
                    run.input_manifest_size_bytes
                        .map(i64::try_from)
                        .transpose()
                        .map_err(|error| CoreError::Persistence(error.to_string()))?,
                ],
            )
            .map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn extend_processing_job_attempt_limit(
        &self,
        job_id: JobId,
        expected_state: JobState,
        expected_attempt_count: u32,
        expected_max_attempts: u32,
        new_max_attempts: u32,
    ) -> CoreResult<()> {
        if !matches!(expected_state, JobState::Failed | JobState::Interrupted)
            || expected_attempt_count != expected_max_attempts
            || new_max_attempts <= expected_max_attempts
        {
            return Err(CoreError::Conflict(
                "le plafond de tentatives ne peut être étendu que pour un job digest échoué/interrompu et arrivé à sa limite".to_owned(),
            ));
        }
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let changed = connection.execute(
            "UPDATE processing_jobs
             SET max_attempts=?1,updated_at=?2
             WHERE id=?3 AND job_type='digest' AND state=?4 AND attempt_count=?5 AND max_attempts=?6",
            params![
                i64::from(new_max_attempts),
                Utc::now().to_rfc3339(),
                job_id.to_string(),
                expected_state.as_str(),
                i64::from(expected_attempt_count),
                i64::from(expected_max_attempts),
            ],
        ).map_err(map_sql_error)?;
        if changed != 1 {
            return Err(CoreError::Conflict(
                "le job a changé pendant l'extension de son plafond de tentatives".to_owned(),
            ));
        }
        Ok(())
    }

    fn persist_processing_job(
        &self,
        job: &ProcessingJob,
        expected_state: JobState,
        finalized_run: Option<&ProcessingRun>,
    ) -> CoreResult<()> {
        if expected_state != job.state && !expected_state.can_transition_to(job.state) {
            return Err(CoreError::Conflict(format!(
                "transition de job non autorisée : {expected_state} -> {}",
                job.state
            )));
        }
        if job.state == JobState::Running && expected_state != JobState::Running {
            return Err(CoreError::Conflict(
                "un job ne peut passer à running qu'en créant atomiquement un nouveau run"
                    .to_owned(),
            ));
        }
        let requires_run_finalization =
            expected_state == JobState::Running && job.state != JobState::Running;
        if requires_run_finalization != finalized_run.is_some() {
            return Err(CoreError::Conflict(
                "la finalisation d'une tentative active doit inclure exactement son run".to_owned(),
            ));
        }
        if let Some(run) = finalized_run {
            let expected_run_state = match job.state {
                JobState::Succeeded => Some(ProcessingRunState::Succeeded),
                JobState::Failed => Some(ProcessingRunState::Failed),
                JobState::Cancelled => Some(ProcessingRunState::Cancelled),
                JobState::Interrupted => Some(ProcessingRunState::Interrupted),
                JobState::Queued | JobState::Running => None,
            };
            if run.job_id != job.id || Some(run.state) != expected_run_state {
                return Err(CoreError::Conflict(
                    "le run finalisé ne correspond pas à l'état terminal du job".to_owned(),
                ));
            }
        }

        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        if job.state == JobState::Queued
            && expected_state != JobState::Queued
            && let ProcessingTarget::Material(material_id) = job.target
        {
            let material_is_active = transaction
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM materials WHERE id=?1 AND archived_at IS NULL)",
                    params![material_id.to_string()],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(map_sql_error)?;
            if !material_is_active {
                return Err(CoreError::Conflict(
                    "impossible de relancer ce job : sa ressource source est archivée".to_owned(),
                ));
            }
        }
        let changed = transaction
            .execute(
                "UPDATE processing_jobs
                 SET state=?1,progress=?2,stage=?3,started_at=?4,finished_at=?5,
                     error_code=?6,error_message=?7,attempt_count=?8,max_attempts=?9,updated_at=?10
                 WHERE id=?11 AND state=?12 AND attempt_count=?8 AND max_attempts=?9
                   AND (state <> 'running' OR progress <= ?2)",
                params![
                    job.state.as_str(),
                    job.progress,
                    job.stage.map(ProcessingStage::as_str),
                    job.started_at.map(|value| value.to_rfc3339()),
                    job.finished_at.map(|value| value.to_rfc3339()),
                    job.failure.as_ref().map(|failure| failure.code.as_str()),
                    job.failure.as_ref().map(|failure| failure.message.as_str()),
                    i64::from(job.attempt_count),
                    i64::from(job.max_attempts),
                    job.updated_at.to_rfc3339(),
                    job.id.to_string(),
                    expected_state.as_str(),
                ],
            )
            .map_err(map_sql_error)?;
        if changed != 1 {
            return Err(CoreError::Conflict(
                "l'état du job a changé depuis sa dernière lecture".to_owned(),
            ));
        }

        if let Some(run) = finalized_run {
            let changed_run = transaction
                .execute(
                    "UPDATE processing_runs
                     SET output_path=?1,validation_state=?2,state=?3,finished_at=?4,
                         error_code=?5,error_message=?6,input_manifest_sha256=?7,
                         input_manifest_size_bytes=?8,output_sha256=?9,output_size_bytes=?10
                     WHERE id=?11 AND job_id=?12 AND attempt_number=?13 AND state='running'",
                    params![
                        run.output_path,
                        run.validation_state.as_str(),
                        run.state.as_str(),
                        run.finished_at.map(|value| value.to_rfc3339()),
                        run.failure.as_ref().map(|failure| failure.code.as_str()),
                        run.failure.as_ref().map(|failure| failure.message.as_str()),
                        run.input_manifest_sha256,
                        run.input_manifest_size_bytes
                            .map(i64::try_from)
                            .transpose()
                            .map_err(|error| CoreError::Persistence(error.to_string()))?,
                        run.output_sha256,
                        run.output_size_bytes
                            .map(i64::try_from)
                            .transpose()
                            .map_err(|error| CoreError::Persistence(error.to_string()))?,
                        run.id.to_string(),
                        run.job_id.to_string(),
                        i64::from(run.attempt_number),
                    ],
                )
                .map_err(map_sql_error)?;
            if changed_run != 1 {
                return Err(CoreError::Conflict(
                    "le run est introuvable ou a déjà été finalisé".to_owned(),
                ));
            }
        }

        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }
}
