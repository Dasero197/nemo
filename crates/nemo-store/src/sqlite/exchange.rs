//! Lecture et écriture des lignes portables des packages (`nemo export` / `nemo import`).
use nemo_core::{
    ExchangeApplied, ExchangeBatch, ExchangeRepository, ExchangeRow, ExchangeTable, ImportedPackage,
};
use rusqlite::types::{Value as SqlValue, ValueRef};

use super::*;

/// Nombre maximal de paramètres par requête `IN (…)`.
const IN_CHUNK: usize = 400;

fn table_columns(connection: &Connection, table: ExchangeTable) -> CoreResult<Vec<String>> {
    let mut statement = connection
        .prepare(&format!("PRAGMA table_info({})", table.table_name()))
        .map_err(map_sql_error)?;
    let columns = statement
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(map_sql_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_sql_error)?;
    if columns.is_empty() {
        return Err(CoreError::Persistence(format!(
            "table `{}` absente du schéma",
            table.table_name()
        )));
    }
    Ok(columns)
}

fn to_json(value: ValueRef<'_>) -> CoreResult<serde_json::Value> {
    Ok(match value {
        ValueRef::Null => serde_json::Value::Null,
        ValueRef::Integer(number) => serde_json::Value::from(number),
        ValueRef::Real(number) => serde_json::Number::from_f64(number)
            .map(serde_json::Value::Number)
            .ok_or_else(|| CoreError::Persistence("nombre réel non représentable".to_owned()))?,
        ValueRef::Text(bytes) => serde_json::Value::String(
            String::from_utf8(bytes.to_vec())
                .map_err(|_| CoreError::Persistence("texte SQLite non UTF-8".to_owned()))?,
        ),
        ValueRef::Blob(_) => {
            return Err(CoreError::Persistence("colonne binaire non exportable".to_owned()));
        }
    })
}

fn to_sql(value: &serde_json::Value) -> CoreResult<SqlValue> {
    Ok(match value {
        serde_json::Value::Null => SqlValue::Null,
        serde_json::Value::Bool(flag) => SqlValue::Integer(i64::from(*flag)),
        serde_json::Value::Number(number) => match number.as_i64() {
            Some(integer) => SqlValue::Integer(integer),
            None => SqlValue::Real(number.as_f64().ok_or_else(|| {
                CoreError::Conflict("nombre importé non représentable".to_owned())
            })?),
        },
        serde_json::Value::String(text) => SqlValue::Text(text.clone()),
        serde_json::Value::Array(_) | serde_json::Value::Object(_) => {
            return Err(CoreError::Conflict(
                "valeur importée structurée : une colonne attend un texte ou un nombre".to_owned(),
            ));
        }
    })
}

fn row_exists(
    connection: &Connection,
    table: ExchangeTable,
    row: &ExchangeRow,
) -> CoreResult<bool> {
    let keys = table.key_columns();
    let condition =
        keys.iter().map(|column| format!("{column} IS ?")).collect::<Vec<_>>().join(" AND ");
    let values = keys
        .iter()
        .map(|column| to_sql(row.get(*column).unwrap_or(&serde_json::Value::Null)))
        .collect::<CoreResult<Vec<_>>>()?;
    connection
        .query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM {} WHERE {condition})", table.table_name()),
            rusqlite::params_from_iter(values),
            |result| result.get::<_, bool>(0),
        )
        .map_err(map_sql_error)
}

/// États intermédiaires pour amener une version brouillon à son état d'origine, en
/// respectant le trigger de transition.
fn version_path(state: &str) -> CoreResult<&'static [&'static str]> {
    Ok(match state {
        "draft" => &[],
        "pending_review" => &["pending_review"],
        "approved" => &["pending_review", "approved"],
        "rejected" => &["rejected"],
        "archived" => &["archived"],
        _ => return Err(CoreError::Conflict(format!("état de version importé inconnu : {state}"))),
    })
}

fn text(row: &ExchangeRow, column: &str) -> Option<String> {
    row.get(column).and_then(serde_json::Value::as_str).map(str::to_owned)
}

impl ExchangeRepository for SqliteStore {
    fn exchange_rows(
        &self,
        table: ExchangeTable,
        column: &str,
        values: &[String],
    ) -> CoreResult<Vec<ExchangeRow>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let columns = table_columns(&connection, table)?;
        if !columns.iter().any(|known| known == column) {
            return Err(CoreError::Conflict(format!(
                "colonne `{column}` inconnue dans `{}`",
                table.table_name()
            )));
        }
        let order = table.key_columns().join(",");
        // Les versions de questions citent leurs notions par identifiant : un package
        // ne doit jamais citer une notion fusionnée, absente de son contenu.
        let redirects = if matches!(table, ExchangeTable::QuestionVersions) {
            load_topic_redirects(&connection)?
        } else {
            TopicRedirects::new()
        };
        let mut rows = Vec::new();
        for chunk in values.chunks(IN_CHUNK) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let mut statement = connection
                .prepare(&format!(
                    "SELECT {} FROM {} WHERE {column} IN ({placeholders}) ORDER BY {order}",
                    columns.join(","),
                    table.table_name()
                ))
                .map_err(map_sql_error)?;
            let mut result =
                statement.query(rusqlite::params_from_iter(chunk.iter())).map_err(map_sql_error)?;
            while let Some(sql_row) = result.next().map_err(map_sql_error)? {
                let mut row = ExchangeRow::new();
                for (index, name) in columns.iter().enumerate() {
                    row.insert(
                        name.clone(),
                        to_json(sql_row.get_ref(index).map_err(map_sql_error)?)?,
                    );
                }
                redirect_exchange_row(&redirects, &mut row);
                rows.push(row);
            }
        }
        Ok(rows)
    }

    fn exchange_apply(&self, batch: &ExchangeBatch) -> CoreResult<ExchangeApplied> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        // Violations déjà présentes dans le vault : seules les nouvelles bloquent l'import.
        let baseline = foreign_key_violations(&transaction)?;
        let mut applied = ExchangeApplied::default();
        let mut schema: std::collections::BTreeMap<ExchangeTable, Vec<String>> =
            std::collections::BTreeMap::new();
        let redirects = load_topic_redirects(&transaction)?;
        let mut absorbed_local_ids = std::collections::HashSet::<String>::new();
        let mut versions = Vec::new();
        let mut questions = Vec::new();
        let mut inserted_ids: Vec<(ExchangeTable, String)> = Vec::new();
        for (table, row) in &batch.rows {
            if !schema.contains_key(table) {
                schema.insert(*table, table_columns(&transaction, *table)?);
            }
            let columns = schema.get(table).map(Vec::as_slice).unwrap_or_default();
            if let Some(unknown) = row.keys().find(|key| !columns.contains(key)) {
                return Err(CoreError::Conflict(format!(
                    "colonne importée `{unknown}` inconnue dans `{}`",
                    table.table_name()
                )));
            }
            if table.key_columns().iter().any(|key| !row.contains_key(*key)) {
                return Err(CoreError::Conflict(format!(
                    "ligne importée sans clé dans `{}`",
                    table.table_name()
                )));
            }
            // Une notion fusionnée dans ce vault reste fusionnée : le package ne la recrée pas,
            // ses liens et sa parenté visent la notion conservée (une notion ne peut pas à la
            // fois exister et être redirigée).
            let mut row = row.clone();
            if !absorb_topic_references(&redirects, *table, &mut row) {
                if matches!(table, ExchangeTable::Topics)
                    && let Some(id) = text(&row, "id")
                {
                    absorbed_local_ids.insert(id);
                }
                applied.already_present = applied.already_present.saturating_add(1);
                continue;
            }
            if row_exists(&transaction, *table, &row)? {
                applied.already_present = applied.already_present.saturating_add(1);
                continue;
            }
            match table {
                // La contrainte SQL ne vérifie que l'alphabet : une portion de pages
                // importée doit être canonique, sinon elle casserait les lectures.
                ExchangeTable::SessionMaterials => {
                    if let Some(pages) = text(&row, "page_ranges") {
                        let parsed = pages.parse::<nemo_domain::PageRanges>().map_err(|error| {
                            CoreError::Conflict(format!(
                                "package refusé : portion de pages `{pages}` invalide ({error})"
                            ))
                        })?;
                        row.insert(
                            "page_ranges".to_owned(),
                            serde_json::Value::from(parsed.to_string()),
                        );
                    }
                }
                ExchangeTable::QuestionVersions => {
                    redirect_exchange_row(&redirects, &mut row);
                    let id = text(&row, "id").unwrap_or_default();
                    let state = text(&row, "state").unwrap_or_else(|| "draft".to_owned());
                    versions.push((id, state, row.get("approved_at").cloned()));
                    row.insert("state".to_owned(), serde_json::Value::from("draft"));
                    row.insert("approved_at".to_owned(), serde_json::Value::Null);
                }
                ExchangeTable::QuizQuestions => {
                    let id = text(&row, "id").unwrap_or_default();
                    questions.push((
                        id,
                        row.get("active_version_id").cloned(),
                        row.get("active_state").cloned(),
                    ));
                    row.insert("active_version_id".to_owned(), serde_json::Value::Null);
                    row.insert("active_state".to_owned(), serde_json::Value::from("draft"));
                }
                _ => {}
            }
            let names = row.keys().cloned().collect::<Vec<_>>();
            let values = row.values().map(to_sql).collect::<CoreResult<Vec<_>>>()?;
            transaction
                .execute(
                    &format!(
                        "INSERT INTO {}({}) VALUES ({})",
                        table.table_name(),
                        names.join(","),
                        vec!["?"; names.len()].join(",")
                    ),
                    rusqlite::params_from_iter(values),
                )
                .map_err(|error| insertion_error(*table, &error))?;
            if let Some(id) = text(&row, "id") {
                inserted_ids.push((*table, id));
            }
            applied.inserted = applied.inserted.saturating_add(1);
        }
        // Les options sont insérées tant que la version est brouillon ; on rejoue ensuite
        // le cycle de vie jusqu'à l'état d'origine.
        for (id, state, approved_at) in versions {
            for step in version_path(&state)? {
                transaction
                    .execute("UPDATE question_versions SET state=?1 WHERE id=?2", params![step, id])
                    .map_err(map_sql_error)?;
            }
            transaction
                .execute(
                    "UPDATE question_versions SET approved_at=?1 WHERE id=?2",
                    params![to_sql(&approved_at.unwrap_or(serde_json::Value::Null))?, id],
                )
                .map_err(map_sql_error)?;
        }
        for (id, active_version, active_state) in questions {
            transaction
                .execute(
                    "UPDATE quiz_questions SET active_version_id=?1, active_state=?2 WHERE id=?3",
                    params![
                        to_sql(&active_version.unwrap_or(serde_json::Value::Null))?,
                        to_sql(&active_state.unwrap_or_else(|| serde_json::Value::from("draft")))?,
                        id
                    ],
                )
                .map_err(|error| {
                    CoreError::Conflict(format!("version active d'une question importée : {error}"))
                })?;
        }
        // Les contraintes SQL ne disent rien des dates, énumérations et JSON :
        // chaque ligne insérée est relue par le lecteur typé de sa table, pour
        // qu'une valeur invalide refuse le package au lieu de casser les listes
        // de tout le vault.
        for (table, id) in &inserted_ids {
            validate_typed_row(&transaction, *table, id)?;
        }
        let package = &batch.package;
        transaction
            .execute(
                "INSERT INTO imported_packages(import_id,package_id,archive_sha256,source_vault_id,
                    scope_kind,root_origin_id,target_key,format_version,imported_at,report_json)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![
                    package.import_id,
                    package.package_id,
                    package.archive_sha256,
                    package.source_vault_id,
                    package.scope_kind,
                    package.root_origin_id,
                    package.target_key,
                    package.format_version,
                    package.imported_at,
                    package.report_json
                ],
            )
            .map_err(map_sql_error)?;
        for origin in batch.origins.iter().filter(|origin| {
            !(origin.entity_type == ExchangeTable::Topics.entity_type()
                && absorbed_local_ids.contains(&origin.local_id))
        }) {
            transaction
                .execute(
                    "INSERT OR IGNORE INTO import_entity_origins(import_id,entity_type,local_id,origin_id)
                     VALUES (?1,?2,?3,?4)",
                    params![package.import_id, origin.entity_type, origin.local_id, origin.origin_id],
                )
                .map_err(map_sql_error)?;
        }
        for material in &batch.reactivate_materials {
            transaction
                .execute(
                    "UPDATE materials SET archived_at=NULL WHERE id=?1 AND archived_at IS NOT NULL",
                    params![material],
                )
                .map_err(map_sql_error)?;
        }
        // Une marque sensible suit le SHA, même si le package crée une nouvelle identité
        // dans un autre cours ou vient d'une version antérieure à la confidentialité.
        transaction
            .execute(
                "UPDATE materials AS target SET sensitive=1
                 WHERE sensitive=0 AND EXISTS (
                   SELECT 1 FROM materials AS marked
                   WHERE marked.sha256=target.sha256 AND marked.sensitive=1
                 )",
                [],
            )
            .map_err(map_sql_error)?;
        for material in &batch.restore_material_originals {
            let changed = transaction
                .execute("UPDATE materials SET original_removed=0 WHERE id=?1", params![material])
                .map_err(map_sql_error)?;
            if changed == 0 {
                return Err(CoreError::Conflict(
                    "un original à rétablir a disparu pendant l'import ; rien n'a été validé"
                        .to_owned(),
                ));
            }
        }
        let violations = foreign_key_violations(&transaction)?;
        if violations.difference(&baseline).next().is_some() {
            return Err(CoreError::Conflict(
                "l'import laisserait des références invalides ; rien n'a été écrit".to_owned(),
            ));
        }
        transaction.commit().map_err(map_sql_error)?;
        Ok(applied)
    }

    fn imported_package(&self, import_id: &str) -> CoreResult<Option<ImportedPackage>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection
            .query_row(
                "SELECT import_id,package_id,archive_sha256,source_vault_id,scope_kind,
                        root_origin_id,target_key,format_version,imported_at,report_json
                 FROM imported_packages WHERE import_id=?1",
                params![import_id],
                imported_package_row,
            )
            .optional()
            .map_err(map_sql_error)
    }

    fn imported_packages(&self, package_id: &str) -> CoreResult<Vec<ImportedPackage>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT import_id,package_id,archive_sha256,source_vault_id,scope_kind,
                        root_origin_id,target_key,format_version,imported_at,report_json
                 FROM imported_packages WHERE package_id=?1 ORDER BY imported_at DESC",
            )
            .map_err(map_sql_error)?;
        statement
            .query_map(params![package_id], imported_package_row)
            .map_err(map_sql_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sql_error)
    }
}

fn imported_package_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ImportedPackage> {
    Ok(ImportedPackage {
        import_id: row.get(0)?,
        package_id: row.get(1)?,
        archive_sha256: row.get(2)?,
        source_vault_id: row.get(3)?,
        scope_kind: row.get(4)?,
        root_origin_id: row.get(5)?,
        target_key: row.get(6)?,
        format_version: row.get(7)?,
        imported_at: row.get(8)?,
        report_json: row.get(9)?,
    })
}

/// Violation de clé étrangère : table, ligne, table parente et contrainte.
type ForeignKeyViolation = (String, Option<i64>, String, i64);

/// Violations de clés étrangères présentes dans la base.
fn foreign_key_violations(
    transaction: &rusqlite::Transaction<'_>,
) -> CoreResult<std::collections::BTreeSet<ForeignKeyViolation>> {
    let mut statement = transaction.prepare("PRAGMA foreign_key_check").map_err(map_sql_error)?;
    let rows = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
        .map_err(map_sql_error)?;
    rows.collect::<Result<_, _>>().map_err(map_sql_error)
}

/// Relit une ligne importée avec le lecteur typé qu'utilisent les listes.
fn validate_typed_row(
    connection: &rusqlite::Connection,
    table: ExchangeTable,
    id: &str,
) -> CoreResult<()> {
    fn check<T>(
        connection: &rusqlite::Connection,
        sql: &str,
        id: &str,
        mapper: fn(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<()> {
        connection.query_row(sql, params![id], mapper).map(|_| ())
    }
    let result = match table {
        ExchangeTable::AcademicYears => check(
            connection,
            "SELECT id,label,start_date,end_date,timezone,is_active,created_at FROM academic_years WHERE id=?1",
            id,
            row_to_year,
        ),
        ExchangeTable::Courses => check(
            connection,
            "SELECT id,academic_year_id,name,slug,status,created_at,updated_at,transcription_profile_json FROM courses WHERE id=?1",
            id,
            row_to_course,
        ),
        ExchangeTable::Sessions => check(
            connection,
            "SELECT id,course_id,session_date,title,status,summary,created_at,updated_at FROM sessions WHERE id=?1",
            id,
            row_to_session,
        ),
        ExchangeTable::Materials => check(
            connection,
            "SELECT id,course_id,source_kind,media_kind,original_name,stored_path,sha256,size_bytes,metadata_json,created_at,archived_at,sensitive,original_removed FROM materials WHERE id=?1",
            id,
            row_to_material,
        ),
        ExchangeTable::ProcessingJobs => check(
            connection,
            "SELECT id,target_type,target_id,job_type,state,progress,stage,attempt_count,max_attempts,started_at,finished_at,error_code,error_message,created_at,updated_at FROM processing_jobs WHERE id=?1",
            id,
            row_to_processing_job,
        ),
        ExchangeTable::ProcessingRuns => check(
            connection,
            "SELECT id,job_id,attempt_number,engine,engine_version,model_id,options_json,prompt_version,input_manifest_path,output_path,schema_version,validation_state,state,error_code,error_message,created_at,finished_at,input_manifest_sha256,input_manifest_size_bytes,output_sha256,output_size_bytes FROM processing_runs WHERE id=?1",
            id,
            row_to_processing_run,
        ),
        ExchangeTable::Topics => check(
            connection,
            "SELECT id,course_id,name,slug,parent_id,aliases_json,description,review_state FROM topics WHERE id=?1",
            id,
            row_to_topic,
        ),
        ExchangeTable::QuizQuestions => check(
            connection,
            "SELECT id,course_id,question_type,active_version_id,active_state,created_at FROM quiz_questions WHERE id=?1",
            id,
            row_to_question,
        ),
        ExchangeTable::QuestionVersions => check(
            connection,
            "SELECT id,question_id,version_no,payload_json,state,created_at,approved_at FROM question_versions WHERE id=?1",
            id,
            row_to_question_version,
        ),
        _ => Ok(()),
    };
    result.map_err(|error| {
        CoreError::Conflict(format!(
            "package refusé : valeur invalide dans `{}` ({error})",
            table.table_name()
        ))
    })
}

/// Erreur d'insertion d'une ligne importée, en français et sans le texte SQL d'origine :
/// une contrainte refuse le package, toute autre erreur reste une erreur de base.
fn insertion_error(table: ExchangeTable, error: &rusqlite::Error) -> CoreError {
    let explained = nemo_fs::sqlite::explain(error, None, nemo_fs::sqlite::Role::VaultDatabase);
    if explained.kind != nemo_fs::sqlite::Kind::Constraint {
        return CoreError::Persistence(explained.message);
    }
    let detail = match nemo_fs::sqlite::unique_constraint_columns(error) {
        Some(columns) => format!("doublon sur {}", columns.join(", ")),
        None => "une référence vers un élément absent ou une valeur refusée".to_owned(),
    };
    CoreError::Conflict(format!(
        "package refusé : une ligne de `{}` enfreint une règle de ce vault ({detail})",
        table.table_name()
    ))
}

#[cfg(test)]
mod insertion_error_tests {
    use super::*;

    #[test]
    fn a_unique_violation_is_a_french_refusal_without_sql_text() {
        let error = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE),
            Some("UNIQUE constraint failed: courses.academic_year_id, courses.slug".to_owned()),
        );
        let CoreError::Conflict(message) = insertion_error(ExchangeTable::Courses, &error) else {
            panic!("une contrainte refuse le package");
        };
        assert!(message.starts_with("package refusé"), "{message}");
        assert!(
            message.contains("doublon sur courses.academic_year_id, courses.slug"),
            "{message}"
        );
        assert!(!message.contains("UNIQUE constraint"), "{message}");
    }
}
