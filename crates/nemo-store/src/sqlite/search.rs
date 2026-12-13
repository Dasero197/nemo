use super::*;

impl SearchRepository for SqliteStore {
    fn index_document(
        &self,
        target_type: &str,
        target_id: &str,
        title: &str,
        content: &str,
    ) -> CoreResult<()> {
        let target_type = target_type.trim();
        let target_id = target_id.trim();
        let title = title.trim();
        if target_type.is_empty() || target_type.len() > 64 {
            return Err(CoreError::Conflict("type de cible d'indexation invalide".to_owned()));
        }
        if target_id.is_empty() || target_id.len() > 128 {
            return Err(CoreError::Conflict(
                "identifiant de cible d'indexation invalide".to_owned(),
            ));
        }
        if title.is_empty() || title.len() > 4096 {
            return Err(CoreError::Conflict("titre de cible d'indexation invalide".to_owned()));
        }
        if content.trim().is_empty() {
            return Err(CoreError::Conflict("le contenu indexé ne peut pas être vide".to_owned()));
        }
        const MAX_INDEX_DOCUMENT_BYTES: usize = 2 * 1024 * 1024 + 16 * 1024;
        if content.len() > MAX_INDEX_DOCUMENT_BYTES {
            return Err(CoreError::Conflict(
                "contenu trop volumineux pour l'index plein texte".to_owned(),
            ));
        }

        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let document_id = format!("{target_type}:{target_id}");
        connection
            .execute(
                "INSERT INTO search_documents(id,target_type,target_id,title,content,updated_at)
             VALUES (?1,?2,?3,?4,?5,?6)
             ON CONFLICT(target_type,target_id) DO UPDATE SET
               title=excluded.title, content=excluded.content, updated_at=excluded.updated_at",
                params![
                    document_id,
                    target_type,
                    target_id,
                    title,
                    content,
                    Utc::now().to_rfc3339()
                ],
            )
            .map_err(map_sql_error)?;
        Ok(())
    }

    fn search_documents(&self, query: &str, limit: usize) -> CoreResult<Vec<SearchHit>> {
        if limit == 0 || limit > nemo_core::MAX_SEARCH_HITS {
            return Err(CoreError::Conflict(format!(
                "la limite de recherche doit être comprise entre 1 et {}",
                nemo_core::MAX_SEARCH_HITS
            )));
        }
        let fts_query = build_fts_query(query)?;
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT d.target_id, d.target_type,
                    COALESCE(NULLIF(d.title, ''), d.target_id),
                    snippet(search_fts, 2, '[', ']', ' … ', 24),
                    CASE
                      WHEN d.target_type='material' THEN d.target_id
                      WHEN j.target_type='material' THEN j.target_id
                    END
             FROM search_fts
             JOIN search_documents d ON d.rowid=search_fts.rowid
             LEFT JOIN processing_runs r
               ON d.target_type IN ('extraction','transcript') AND r.id=d.target_id
             LEFT JOIN processing_jobs j ON j.id=r.job_id
             WHERE search_fts MATCH ?1
             ORDER BY bm25(search_fts), d.updated_at DESC
             LIMIT ?2",
            )
            .map_err(map_sql_error)?;
        let rows = statement
            .query_map(params![fts_query, i64::try_from(limit).unwrap_or(100)], |row| {
                Ok(SearchHit {
                    id: row.get(0)?,
                    target_type: row.get(1)?,
                    title: row.get(2)?,
                    snippet: row.get(3)?,
                    material_id: row.get(4)?,
                })
            })
            .map_err(map_sql_error)?;
        collect_rows(rows)
    }

    fn rebuild_search_index(&self) -> CoreResult<usize> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        transaction.execute("DELETE FROM search_fts", []).map_err(map_sql_error)?;
        transaction
            .execute(
                "INSERT INTO search_fts(rowid,target_type,target_id,content)
             SELECT rowid,target_type,target_id,content FROM search_documents",
                [],
            )
            .map_err(map_sql_error)?;
        let count = transaction
            .query_row("SELECT COUNT(*) FROM search_documents", [], |row| row.get::<_, i64>(0))
            .map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        usize::try_from(count).map_err(|error| CoreError::Persistence(error.to_string()))
    }
}

fn build_fts_query(query: &str) -> CoreResult<String> {
    let mut terms = Vec::new();
    for term in query.split(|character: char| !character.is_alphanumeric()) {
        if term.is_empty() {
            continue;
        }
        if terms.len() == 16 {
            return Err(CoreError::Conflict(
                "une recherche accepte au maximum 16 termes".to_owned(),
            ));
        }
        if term.chars().count() > 64 {
            return Err(CoreError::Conflict(
                "un terme de recherche ne peut pas dépasser 64 caractères".to_owned(),
            ));
        }
        terms.push(term.to_owned());
    }
    if terms.is_empty() {
        return Err(CoreError::Conflict(
            "la recherche doit contenir au moins un terme alphanumérique".to_owned(),
        ));
    }
    Ok(terms.iter().map(|term| format!("\"{term}\"*")).collect::<Vec<_>>().join(" AND "))
}
