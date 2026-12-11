use chrono::Utc;
use rusqlite::{Connection, params};

use crate::StoreError;

pub(super) const MIGRATION_1: &str = include_str!("../../migrations/0001_foundation.sql");
pub(super) const MIGRATION_2: &str = include_str!("../../migrations/0002_search_index.sql");
pub(super) const MIGRATION_3: &str =
    include_str!("../../migrations/0003_search_document_titles.sql");
pub(super) const MIGRATION_4: &str =
    include_str!("../../migrations/0004_processing_job_attempts.sql");
pub(super) const MIGRATION_5: &str =
    include_str!("../../migrations/0005_topic_suggestion_review.sql");
pub(super) const MIGRATION_6: &str = include_str!("../../migrations/0006_review_iterations.sql");
pub(super) const MIGRATION_7: &str =
    include_str!("../../migrations/0007_question_version_integrity.sql");
const MIGRATION_8: &str = include_str!("../../migrations/0008_quiz_attempt_persistence.sql");
const MIGRATION_9: &str = include_str!("../../migrations/0009_lab_report_source.sql");
const MIGRATION_10: &str = include_str!("../../migrations/0010_material_archival.sql");
const MIGRATION_11: &str = include_str!("../../migrations/0011_course_transcription_profile.sql");
const MIGRATION_12: &str = include_str!("../../migrations/0012_source_question_proposals.sql");
const MIGRATION_13: &str = include_str!("../../migrations/0013_package_imports.sql");
const LATEST_MIGRATION_VERSION: i64 = 13;

/// Refuse an incomplete or newer migration ledger before changing the schema.
/// A database with an unsupported version must be opened by a compatible Nemo
/// release; applying older migrations on top of it could corrupt its schema.
fn validate_migration_history(connection: &Connection) -> Result<(), StoreError> {
    let mut statement =
        connection.prepare("SELECT version FROM schema_migrations ORDER BY version ASC")?;
    let versions = statement.query_map([], |row| row.get::<_, i64>(0))?;
    for (expected_version, version) in (1_i64..).zip(versions) {
        let version = version?;
        if version > LATEST_MIGRATION_VERSION {
            return Err(StoreError::Migration(format!(
                "la base utilise la migration SQLite {version}, mais cette version de Nemo ne prend en charge que jusqu'à {LATEST_MIGRATION_VERSION}; mets Nemo à jour avant d'ouvrir cette base"
            )));
        }
        if version != expected_version {
            return Err(StoreError::Migration(format!(
                "historique des migrations SQLite incomplet ou incohérent : version {expected_version} attendue, version {version} trouvée"
            )));
        }
    }

    Ok(())
}

pub(super) fn migrate(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY NOT NULL, applied_at TEXT NOT NULL
        );",
    )?;
    validate_migration_history(connection)?;

    let applied = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 1)",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !applied {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(MIGRATION_1)?;
        transaction.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES (1, ?1)",
            params![Utc::now().to_rfc3339()],
        )?;
        transaction.commit()?;
    }

    let search_migration_applied = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 2)",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !search_migration_applied {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(MIGRATION_2)?;
        transaction.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES (2, ?1)",
            params![Utc::now().to_rfc3339()],
        )?;
        transaction.commit()?;
    }

    let search_titles_migration_applied = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 3)",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !search_titles_migration_applied {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(MIGRATION_3)?;
        transaction.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES (3, ?1)",
            params![Utc::now().to_rfc3339()],
        )?;
        transaction.commit()?;
    }

    let processing_jobs_migration_applied = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 4)",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !processing_jobs_migration_applied {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(MIGRATION_4)?;
        transaction.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES (4, ?1)",
            params![Utc::now().to_rfc3339()],
        )?;
        transaction.commit()?;
    }

    let topic_suggestions_migration_applied = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 5)",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !topic_suggestions_migration_applied {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(MIGRATION_5)?;
        transaction.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES (5, ?1)",
            params![Utc::now().to_rfc3339()],
        )?;
        transaction.commit()?;
    }

    let review_iterations_migration_applied = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 6)",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !review_iterations_migration_applied {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(MIGRATION_6)?;
        transaction.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES (6, ?1)",
            params![Utc::now().to_rfc3339()],
        )?;
        transaction.commit()?;
    }

    let question_integrity_migration_applied = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 7)",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !question_integrity_migration_applied {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(MIGRATION_7)?;
        transaction.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES (7, ?1)",
            params![Utc::now().to_rfc3339()],
        )?;
        transaction.commit()?;
    }

    let quiz_attempt_migration_applied = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 8)",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !quiz_attempt_migration_applied {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(MIGRATION_8)?;
        transaction.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES (8, ?1)",
            params![Utc::now().to_rfc3339()],
        )?;
        transaction.commit()?;
    }

    let lab_report_migration_applied = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 9)",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !lab_report_migration_applied {
        connection.pragma_update(None, "foreign_keys", "OFF")?;
        let migration_result = (|| {
            let transaction = connection.unchecked_transaction()?;
            transaction.execute_batch(MIGRATION_9)?;

            // Check the rebuilt table before committing. If an old database
            // already contains an orphaned reference, the migration must roll
            // back instead of recording v9 as applied on an invalid schema.
            let mut statement = transaction.prepare("PRAGMA foreign_key_check")?;
            let mut rows = statement.query([])?;
            if rows.next()?.is_some() {
                return Err(StoreError::Migration(
                    "la migration des provenances de ressources a détecté des références invalides"
                        .to_owned(),
                ));
            }
            drop(rows);
            drop(statement);

            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (9, ?1)",
                params![Utc::now().to_rfc3339()],
            )?;
            transaction.commit()?;
            Ok::<(), StoreError>(())
        })();
        let foreign_keys_result = connection.pragma_update(None, "foreign_keys", "ON");
        migration_result?;
        foreign_keys_result?;
    }

    let material_archival_migration_applied = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 10)",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !material_archival_migration_applied {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(MIGRATION_10)?;
        transaction.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES (10, ?1)",
            params![Utc::now().to_rfc3339()],
        )?;
        transaction.commit()?;
    }

    let course_transcription_profile_applied = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 11)",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !course_transcription_profile_applied {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(MIGRATION_11)?;
        transaction.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES (11, ?1)",
            params![Utc::now().to_rfc3339()],
        )?;
        transaction.commit()?;
    }

    let source_questions_migration_applied = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 12)",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !source_questions_migration_applied {
        connection.pragma_update(None, "foreign_keys", "OFF")?;
        let migration_result = (|| {
            let transaction = connection.unchecked_transaction()?;
            transaction.execute_batch(MIGRATION_12)?;
            let mut statement = transaction.prepare("PRAGMA foreign_key_check")?;
            let mut rows = statement.query([])?;
            if rows.next()?.is_some() {
                return Err(StoreError::Migration(
                    "la migration des questions sources a détecté des références invalides"
                        .to_owned(),
                ));
            }
            drop(rows);
            drop(statement);
            transaction.execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (12, ?1)",
                params![Utc::now().to_rfc3339()],
            )?;
            transaction.commit()?;
            Ok::<(), StoreError>(())
        })();
        let foreign_keys_result = connection.pragma_update(None, "foreign_keys", "ON");
        migration_result?;
        foreign_keys_result?;
    }

    let package_imports_applied = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = 13)",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !package_imports_applied {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(MIGRATION_13)?;
        transaction.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES (13, ?1)",
            params![Utc::now().to_rfc3339()],
        )?;
        transaction.commit()?;
    }
    Ok(())
}
