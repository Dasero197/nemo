use chrono::Utc;
use rusqlite::{Connection, Transaction, TransactionBehavior, params};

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
const MIGRATION_14: &str = include_str!("../../migrations/0014_question_evidence_unique.sql");
const MIGRATION_15: &str = include_str!("../../migrations/0015_session_material_page_ranges.sql");
const MIGRATION_16: &str = include_str!("../../migrations/0016_course_lifecycle.sql");
const MIGRATION_17: &str = include_str!("../../migrations/0017_topic_redirects.sql");
const MIGRATION_18: &str = include_str!("../../migrations/0018_material_privacy.sql");
const MIGRATION_19: &str = include_str!("../../migrations/0019_processing_run_fingerprints.sql");
const LATEST_MIGRATION_VERSION: i64 = 19;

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
            return Err(StoreError::SchemaTooNew {
                found: version,
                supported: LATEST_MIGRATION_VERSION,
            });
        }
        if version != expected_version {
            return Err(StoreError::Migration(format!(
                "historique des migrations SQLite incomplet ou incohérent : version {expected_version} attendue, version {version} trouvée ; restaure une sauvegarde saine avec `nemo backup list` puis `nemo restore <sauvegarde> --to <dossier>`"
            )));
        }
    }

    Ok(())
}

/// Étapes du schéma, dans l'ordre. Les migrations qui reconstruisent des tables (9, 12 et 16)
/// s'exécutent clés étrangères désactivées puis vérifient toutes les références avant
/// d'être enregistrées.
const MIGRATIONS: [(i64, &str, Option<&str>); 19] = [
    (1, MIGRATION_1, None),
    (2, MIGRATION_2, None),
    (3, MIGRATION_3, None),
    (4, MIGRATION_4, None),
    (5, MIGRATION_5, None),
    (6, MIGRATION_6, None),
    (7, MIGRATION_7, None),
    (8, MIGRATION_8, None),
    (
        9,
        MIGRATION_9,
        Some("la migration des provenances de ressources a détecté des références invalides"),
    ),
    (10, MIGRATION_10, None),
    (11, MIGRATION_11, None),
    (
        12,
        MIGRATION_12,
        Some("la migration des questions sources a détecté des références invalides"),
    ),
    (13, MIGRATION_13, None),
    (14, MIGRATION_14, None),
    (15, MIGRATION_15, None),
    (
        16,
        MIGRATION_16,
        Some("la migration du cycle de vie des cours a détecté des références invalides"),
    ),
    (17, MIGRATION_17, None),
    (18, MIGRATION_18, None),
    (19, MIGRATION_19, None),
];

pub(super) fn migrate(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY NOT NULL, applied_at TEXT NOT NULL
        );",
    )?;
    validate_migration_history(connection)?;

    for (version, script, foreign_key_failure) in MIGRATIONS {
        if migration_applied(connection, version)? {
            continue;
        }
        match foreign_key_failure {
            None => apply_migration(connection, version, script, None)?,
            Some(message) => {
                // Le pragma ne change pas dans une transaction : il encadre l'étape.
                connection.pragma_update(None, "foreign_keys", "OFF")?;
                let result = apply_migration(connection, version, script, Some(message));
                let foreign_keys_result = connection.pragma_update(None, "foreign_keys", "ON");
                result?;
                foreign_keys_result?;
            }
        }
    }
    Ok(())
}

fn migration_applied(connection: &Connection, version: i64) -> Result<bool, StoreError> {
    Ok(connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = ?1)",
        [version],
        |row| row.get::<_, bool>(0),
    )?)
}

/// Applique une étape sous verrou d'écriture (`BEGIN IMMEDIATE`). Le registre est relu
/// dans la transaction : si un autre processus Nemo vient d'appliquer l'étape, elle est
/// ignorée au lieu d'échouer sur une table ou une colonne déjà présente.
fn apply_migration(
    connection: &Connection,
    version: i64,
    script: &str,
    foreign_key_failure: Option<&str>,
) -> Result<(), StoreError> {
    let transaction = Transaction::new_unchecked(connection, TransactionBehavior::Immediate)?;
    if migration_applied(&transaction, version)? {
        return Ok(());
    }
    transaction.execute_batch(script)?;
    if let Some(message) = foreign_key_failure {
        // Une base ancienne qui contient déjà une référence orpheline doit rester intacte
        // plutôt qu'enregistrer l'étape sur un schéma invalide.
        let mut statement = transaction.prepare("PRAGMA foreign_key_check")?;
        let mut rows = statement.query([])?;
        if rows.next()?.is_some() {
            return Err(StoreError::Migration(message.to_owned()));
        }
    }
    transaction.execute(
        "INSERT INTO schema_migrations(version, applied_at) VALUES (?1, ?2)",
        params![version, Utc::now().to_rfc3339()],
    )?;
    transaction.commit()?;
    Ok(())
}
