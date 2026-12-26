use super::*;

impl nemo_core::ReviewIterationRepository for SqliteStore {
    fn create_review_iteration(&self, iteration: &ReviewIteration) -> CoreResult<()> {
        if iteration.revision != 0
            || iteration.state != ReviewIterationState::InProgress
            || iteration.completed_at.is_some()
        {
            return Err(CoreError::Conflict(
                "une nouvelle itération doit commencer à la révision zéro en état in_progress"
                    .to_owned(),
            ));
        }
        let items_json = serde_json::to_string(&iteration.items).map_err(|error| {
            CoreError::Persistence(format!("sérialisation des éléments de revue : {error}"))
        })?;
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection.execute(
            "INSERT INTO review_iterations(id,kind,scope_type,scope_ref,title,state,cursor,revision_mode,items_json,revision,created_at,updated_at,completed_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,0,?10,?11,NULL)",
            params![iteration.id.to_string(), iteration.kind, iteration.scope_type, iteration.scope_ref,
                iteration.title, iteration.state.as_str(), i64::try_from(iteration.cursor).unwrap_or(i64::MAX),
                iteration.revision_mode, items_json, iteration.created_at.to_rfc3339(), iteration.updated_at.to_rfc3339()],
        ).map_err(map_sql_error)?;
        Ok(())
    }

    fn get_review_iteration(&self, id: ReviewIterationId) -> CoreResult<Option<ReviewIteration>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection.query_row(
            "SELECT id,kind,scope_type,scope_ref,title,state,cursor,revision_mode,items_json,revision,created_at,updated_at,completed_at
             FROM review_iterations WHERE id=?1",
            params![id.to_string()], row_to_review_iteration,
        ).optional().map_err(map_sql_error)
    }

    fn current_review_iteration(&self) -> CoreResult<Option<ReviewIteration>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection.query_row(
            "SELECT id,kind,scope_type,scope_ref,title,state,cursor,revision_mode,items_json,revision,created_at,updated_at,completed_at
             FROM review_iterations WHERE state IN ('in_progress','suspended','awaiting_confirmation')
             ORDER BY created_at DESC,id DESC LIMIT 1",
            [], row_to_review_iteration,
        ).optional().map_err(map_sql_error)
    }

    fn list_review_iterations(&self, limit: usize) -> CoreResult<Vec<ReviewIteration>> {
        let limit = i64::try_from(limit.clamp(1, 100)).unwrap_or(100);
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection.prepare(
            "SELECT id,kind,scope_type,scope_ref,title,state,cursor,revision_mode,items_json,revision,created_at,updated_at,completed_at
             FROM review_iterations ORDER BY created_at DESC,id DESC LIMIT ?1"
        ).map_err(map_sql_error)?;
        let rows =
            statement.query_map(params![limit], row_to_review_iteration).map_err(map_sql_error)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(map_sql_error)
    }

    fn save_review_iteration(&self, iteration: &ReviewIteration) -> CoreResult<ReviewIteration> {
        let items_json = serde_json::to_string(&iteration.items).map_err(|error| {
            CoreError::Persistence(format!("sérialisation des éléments de revue : {error}"))
        })?;
        let next_revision = iteration.revision.checked_add(1).ok_or_else(|| {
            CoreError::Conflict(
                "le compteur de révision de l'itération est épuisé ; lance un nouveau digest avec `nemo digest run`"
                    .to_owned(),
            )
        })?;
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let changed = transaction.execute(
            "UPDATE review_iterations SET state=?1,cursor=?2,revision_mode=?3,items_json=?4,revision=revision+1,updated_at=?5,completed_at=?6
             WHERE id=?7 AND revision=?8",
            params![iteration.state.as_str(), i64::try_from(iteration.cursor).unwrap_or(i64::MAX), iteration.revision_mode, items_json,
                iteration.updated_at.to_rfc3339(), iteration.completed_at.map(|value| value.to_rfc3339()),
                iteration.id.to_string(), i64::try_from(iteration.revision).unwrap_or(i64::MAX)],
        ).map_err(map_sql_error)?;
        if changed != 1 {
            return Err(CoreError::Conflict(
                "une autre commande a modifié l'itération en même temps ; vérifie son état avec `nemo iter show`, puis relance ton choix"
                    .to_owned(),
            ));
        }
        transaction.commit().map_err(map_sql_error)?;
        let mut saved = iteration.clone();
        saved.revision = next_revision;
        Ok(saved)
    }
}
