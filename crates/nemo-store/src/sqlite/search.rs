use super::*;

/// Sépare le texte d'origine des mots repliés que l'index y ajoute (voir
/// [`indexed_content`]). Caractère de contrôle : il n'apparaît pas dans un texte et le
/// tokenizer le traite comme un séparateur.
const FOLD_SEPARATOR: &str = "\n\u{1e}\n";
const FOLD_SEPARATOR_CHAR: char = '\u{1e}';

/// Texte à indexer : le texte d'origine, suivi des mots que le tokenizer de SQLite ne
/// replie pas seul (`cœur`, `Straße`, `København`) sous leur forme normalisée, la même
/// que celle des requêtes.
fn indexed_content(original: &str) -> String {
    let supplement = nemo_search::fold_supplement(original);
    if supplement.is_empty() {
        original.to_owned()
    } else {
        format!("{original}{FOLD_SEPARATOR}{supplement}")
    }
}

fn original_content(stored: &str) -> &str {
    stored.split_once(FOLD_SEPARATOR).map_or(stored, |(original, _)| original)
}

/// Types de documents d'index dont la cible est un run de traitement.
const RUN_DOCUMENT_TYPES: &str = "'extraction','transcript'";

/// Supprime les documents d'index de `target_type` dont le run appartient à un traitement
/// de la ressource, sauf `keep_run_id`.
pub(super) fn delete_run_documents(
    connection: &Connection,
    target_type: &str,
    material_id: &str,
    keep_run_id: Option<&str>,
) -> CoreResult<usize> {
    connection
        .execute(
            "DELETE FROM search_documents
             WHERE target_type=?1 AND target_id IN (
               SELECT r.id FROM processing_runs r
               JOIN processing_jobs j ON j.id=r.job_id
               WHERE j.target_type IN ('material','resource') AND j.target_id=?2
             ) AND (?3 IS NULL OR target_id<>?3)",
            params![target_type, material_id, keep_run_id],
        )
        .map_err(map_sql_error)
}

fn upsert_document(
    connection: &Connection,
    target_type: &str,
    target_id: &str,
    title: &str,
    content: &str,
) -> CoreResult<()> {
    let target_type = target_type.trim();
    let target_id = target_id.trim();
    let title = title.trim();
    if target_type.is_empty() || target_type.len() > 64 {
        return Err(CoreError::Conflict("le type de cible d'indexation est invalide ; lance `nemo doctor` pour le diagnostiquer".to_owned()));
    }
    if target_id.is_empty() || target_id.len() > 128 {
        return Err(CoreError::Conflict("l'identifiant de cible d'indexation est invalide ; lance `nemo doctor` pour le diagnostiquer".to_owned()));
    }
    if title.is_empty() || title.len() > 4096 {
        return Err(CoreError::Conflict("le titre de cible d'indexation est invalide ; lance `nemo doctor` pour le diagnostiquer".to_owned()));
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

    // Le séparateur ne peut pas apparaître dans le texte d'origine : sinon une
    // reconstruction de l'index couperait le texte de l'utilisateur à cet endroit.
    let content = indexed_content(&content.replace(FOLD_SEPARATOR_CHAR, " "));
    let document_id = format!("{target_type}:{target_id}");
    connection
        .execute(
            "INSERT INTO search_documents(id,target_type,target_id,title,content,updated_at)
             VALUES (?1,?2,?3,?4,?5,?6)
             ON CONFLICT(target_type,target_id) DO UPDATE SET
               title=excluded.title, content=excluded.content, updated_at=excluded.updated_at",
            params![document_id, target_type, target_id, title, content, Utc::now().to_rfc3339()],
        )
        .map_err(map_sql_error)?;
    Ok(())
}

impl SearchRepository for SqliteStore {
    fn index_document(
        &self,
        target_type: &str,
        target_id: &str,
        title: &str,
        content: &str,
    ) -> CoreResult<()> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        upsert_document(&connection, target_type, target_id, title, content)
    }

    fn replace_run_documents(
        &self,
        target_type: &str,
        material_id: &str,
        run_id: &str,
        title: &str,
        content: &str,
    ) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        upsert_document(&transaction, target_type, run_id, title, content)?;
        delete_run_documents(&transaction, target_type, material_id, Some(run_id))?;
        transaction.commit().map_err(map_sql_error)
    }

    fn search_documents(&self, query: &str, limit: usize) -> CoreResult<Vec<SearchHit>> {
        if limit == 0 || limit > nemo_core::MAX_SEARCH_HITS {
            return Err(CoreError::Conflict(format!(
                "la limite de recherche doit être comprise entre 1 et {}",
                nemo_core::MAX_SEARCH_HITS
            )));
        }
        let fts_query = build_fts_query(query)?;
        let terms = query_terms(query);
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT d.target_id, d.target_type,
                    COALESCE(NULLIF(d.title, ''), d.target_id),
                    snippet(search_fts, 2, '[', ']', ' … ', 24),
                    CASE
                      WHEN d.target_type='material' THEN d.target_id
                      WHEN j.target_type='material' THEN j.target_id
                    END,
                    d.content
             FROM search_fts
             JOIN search_documents d ON d.rowid=search_fts.rowid
             LEFT JOIN processing_runs r
               ON d.target_type IN ('extraction','transcript') AND r.id=d.target_id
             LEFT JOIN processing_jobs j ON j.id=r.job_id
             WHERE search_fts MATCH ?1
               AND (d.target_type NOT IN ('extraction','transcript') OR NOT EXISTS (
                 SELECT 1 FROM materials m
                 WHERE m.id=j.target_id AND m.archived_at IS NOT NULL
               ))
             ORDER BY bm25(search_fts), d.updated_at DESC
             LIMIT ?2",
            )
            .map_err(map_sql_error)?;
        let rows = statement
            .query_map(params![fts_query, i64::try_from(limit).unwrap_or(100)], |row| {
                let snippet: String = row.get(3)?;
                let content: String = row.get(5)?;
                Ok(SearchHit {
                    id: row.get(0)?,
                    target_type: row.get(1)?,
                    title: row.get(2)?,
                    snippet: original_snippet(&snippet, original_content(&content), &terms),
                    material_id: row.get(4)?,
                })
            })
            .map_err(map_sql_error)?;
        collect_rows(rows)
    }

    fn material_content(&self, material_id: &str) -> CoreResult<Option<String>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let stored = connection
            .query_row(
                "SELECT content FROM search_documents WHERE target_type='material' AND target_id=?1",
                [material_id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(map_sql_error)?;
        Ok(stored.map(|content| original_content(&content).to_owned()))
    }

    fn rebuild_search_index(&self) -> CoreResult<usize> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        purge_stale_run_documents(&transaction)?;
        let count = refold_index(&transaction)?;
        set_fold_version(&transaction, nemo_search::FOLD_VERSION)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(count)
    }
}

/// Recalcule les mots repliés de tous les documents indexés puis reconstruit la projection
/// FTS5. Renvoie le nombre de documents.
fn refold_index(transaction: &Transaction<'_>) -> CoreResult<usize> {
    let stored = {
        let mut statement = transaction
            .prepare("SELECT rowid, content FROM search_documents")
            .map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))
                .map_err(map_sql_error)?,
        )?
    };
    for (rowid, content) in stored {
        let refreshed = indexed_content(original_content(&content));
        if refreshed != content {
            transaction
                .execute(
                    "UPDATE search_documents SET content=?1 WHERE rowid=?2",
                    params![refreshed, rowid],
                )
                .map_err(map_sql_error)?;
        }
    }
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
    usize::try_from(count).map_err(|error| CoreError::Persistence(error.to_string()))
}

/// Version de la règle de repli avec laquelle l'index a été construit (`user_version` de
/// SQLite ; 0 pour un vault antérieur à ce suivi).
fn set_fold_version(connection: &Connection, version: u32) -> CoreResult<()> {
    connection.pragma_update(None, "user_version", version).map_err(map_sql_error)
}

/// À l'ouverture : un index construit avec une autre version de la règle de repli (voir
/// [`nemo_search::FOLD_VERSION`]) est recalculé depuis les textes déjà stockés, sans relire
/// les originaux. Un échec n'empêche jamais d'ouvrir le vault : `nemo index rebuild`
/// reste la réparation, et la version n'est alors pas enregistrée (le prochain démarrage
/// réessaie).
pub(super) fn refresh_stale_fold_index(connection: &Connection) {
    let refresh = || -> CoreResult<()> {
        let version: u32 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(map_sql_error)?;
        if version == nemo_search::FOLD_VERSION {
            return Ok(());
        }
        let transaction = Transaction::new_unchecked(connection, TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        refold_index(&transaction)?;
        set_fold_version(&transaction, nemo_search::FOLD_VERSION)?;
        transaction.commit().map_err(map_sql_error)
    };
    // Échec ignoré : la version reste ancienne et le prochain démarrage réessaie.
    let _ = refresh();
}

/// Retire de l'index les textes de traitements qui ne doivent plus être trouvés : run
/// disparu ou run remplacé par un plus récent de la même ressource.
pub(super) fn purge_stale_run_documents(connection: &Connection) -> CoreResult<()> {
    connection
        .execute(
            &format!(
                "DELETE FROM search_documents
                 WHERE target_type IN ({RUN_DOCUMENT_TYPES})
                   AND NOT EXISTS (SELECT 1 FROM processing_runs r WHERE r.id=search_documents.target_id)"
            ),
            [],
        )
        .map_err(map_sql_error)?;
    connection
        .execute(
            &format!(
                "DELETE FROM search_documents
                 WHERE target_type IN ({RUN_DOCUMENT_TYPES}) AND EXISTS (
                   SELECT 1 FROM processing_runs r
                   JOIN processing_jobs j ON j.id=r.job_id
                   WHERE r.id=search_documents.target_id
                     AND j.target_type IN ('material','resource')
                     AND EXISTS (
                       SELECT 1 FROM search_documents d2
                       JOIN processing_runs r2 ON r2.id=d2.target_id
                       JOIN processing_jobs j2 ON j2.id=r2.job_id
                       WHERE d2.target_type=search_documents.target_type
                         AND j2.target_type IN ('material','resource')
                         AND j2.target_id=j.target_id
                         AND (r2.created_at>r.created_at
                              OR (r2.created_at=r.created_at AND r2.id>r.id))
                     )
                 )"
            ),
            [],
        )
        .map_err(map_sql_error)?;
    Ok(())
}

fn query_terms(query: &str) -> Vec<String> {
    nemo_search::normalize(query)
        .split(|character: char| !character.is_alphanumeric())
        .filter(|term| !term.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Extrait montré à l'utilisateur : celui de l'index quand ses mots surlignés figurent dans
/// le texte d'origine, sinon (la correspondance vient d'un mot replié ajouté par l'index)
/// une fenêtre du texte d'origine autour du premier mot qui correspond.
fn original_snippet(fts_snippet: &str, original: &str, terms: &[String]) -> String {
    let cleaned = fts_snippet.replace(FOLD_SEPARATOR_CHAR, " ");
    let lowered = original.to_lowercase();
    let mut highlights_in_original = true;
    let mut rest = cleaned.as_str();
    while let Some(start) = rest.find('[') {
        let Some(length) = rest[start + 1..].find(']') else { break };
        let word = &rest[start + 1..start + 1 + length];
        if !lowered.contains(&word.to_lowercase()) {
            highlights_in_original = false;
            break;
        }
        rest = &rest[start + 1 + length + 1..];
    }
    if highlights_in_original {
        return cleaned;
    }
    let words: Vec<&str> = original.split_whitespace().collect();
    let found = words.iter().position(|word| {
        let folded = nemo_search::normalize(word);
        folded.split(|character: char| !character.is_alphanumeric()).any(|part| {
            !part.is_empty() && terms.iter().any(|term| part.starts_with(term.as_str()))
        })
    });
    let Some(index) = found else { return cleaned };
    let start = index.saturating_sub(10);
    let end = (index + 14).min(words.len());
    let mut parts: Vec<String> = words[start..end].iter().map(|word| (*word).to_owned()).collect();
    let target = words[index];
    let core_start = target.find(char::is_alphanumeric).unwrap_or(0);
    let core_end = target
        .char_indices()
        .rev()
        .find(|(_, character)| character.is_alphanumeric())
        .map_or(target.len(), |(position, character)| position + character.len_utf8());
    parts[index - start] = format!(
        "{}[{}]{}",
        &target[..core_start],
        &target[core_start..core_end],
        &target[core_end..]
    );
    let mut text = parts.join(" ");
    if start > 0 {
        text = format!("… {text}");
    }
    if end < words.len() {
        text.push_str(" …");
    }
    text
}

fn build_fts_query(query: &str) -> CoreResult<String> {
    let mut terms = Vec::new();
    // Même normalisation que celle de l'indexation : « coeur » trouve « cœur ».
    let query = nemo_search::normalize(query);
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
