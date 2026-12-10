//! Catalogue persistant des consommations IA.
use std::{path::Path, sync::Mutex};

use chrono::{DateTime, Utc};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::AiStorageError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiUsageEvent {
    pub occurred_at: DateTime<Utc>,
    pub operation_id: Option<String>,
    pub operation_type: String,
    pub capability: String,
    pub provider_profile_id: String,
    pub provider_kind: String,
    pub model: String,
    pub status: String,
    pub estimated_input_tokens: u64,
    pub reported_input_tokens: Option<u64>,
    pub reported_output_tokens: Option<u64>,
    pub reported_total_tokens: Option<u64>,
    pub duration_ms: u64,
    pub retry_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiUsageSummary {
    pub request_count: u64,
    pub succeeded_count: u64,
    pub failed_count: u64,
    pub estimated_input_tokens: u64,
    pub reported_input_tokens: u64,
    pub reported_output_tokens: u64,
    pub reported_total_tokens: u64,
    pub duration_ms: u64,
}

/// Base de données partagée entre les vaults pour mesurer la consommation d'un compte provider.
pub struct AiUsageStore {
    connection: Mutex<Connection>,
}

impl AiUsageStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AiStorageError> {
        if let Some(parent) = path.as_ref().parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                AiStorageError::Persistence(format!("création du répertoire de consommation IA : {error}"))
            })?;
        }
        let connection = Connection::open(path.as_ref()).map_err(sql_error)?;
        connection.pragma_update(None, "journal_mode", "WAL").map_err(sql_error)?;
        connection.pragma_update(None, "foreign_keys", "ON").map_err(sql_error)?;
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS ai_usage_events (
                id INTEGER PRIMARY KEY,
                occurred_at TEXT NOT NULL,
                operation_id TEXT,
                operation_type TEXT NOT NULL,
                capability TEXT NOT NULL,
                provider_profile_id TEXT NOT NULL,
                provider_kind TEXT NOT NULL,
                model TEXT NOT NULL,
                status TEXT NOT NULL,
                estimated_input_tokens INTEGER NOT NULL,
                reported_input_tokens INTEGER,
                reported_output_tokens INTEGER,
                reported_total_tokens INTEGER,
                duration_ms INTEGER NOT NULL,
                retry_count INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_ai_usage_profile_time
                ON ai_usage_events(provider_profile_id, occurred_at);
            CREATE INDEX IF NOT EXISTS idx_ai_usage_capability_time
                ON ai_usage_events(capability, occurred_at);"
        ).map_err(sql_error)?;
        Ok(Self { connection: Mutex::new(connection) })
    }

    pub fn record(&self, event: &AiUsageEvent) -> Result<(), AiStorageError> {
        let connection = self.connection.lock().map_err(|_| {
            AiStorageError::Persistence("verrou du catalogue de consommation IA indisponible".to_owned())
        })?;
        connection.execute(
            "INSERT INTO ai_usage_events (
                occurred_at, operation_id, operation_type, capability,
                provider_profile_id, provider_kind, model, status,
                estimated_input_tokens, reported_input_tokens, reported_output_tokens,
                reported_total_tokens, duration_ms, retry_count
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                event.occurred_at.to_rfc3339(), event.operation_id, event.operation_type,
                event.capability, event.provider_profile_id, event.provider_kind, event.model,
                event.status, to_i64(event.estimated_input_tokens),
                event.reported_input_tokens.map(to_i64), event.reported_output_tokens.map(to_i64),
                event.reported_total_tokens.map(to_i64), to_i64(event.duration_ms),
                to_i64(event.retry_count),
            ],
        ).map_err(sql_error)?;
        Ok(())
    }

    pub fn summary_since(
        &self,
        since: DateTime<Utc>,
        provider_profile_id: Option<&str>,
        capability: Option<&str>,
    ) -> Result<AiUsageSummary, AiStorageError> {
        let connection = self.connection.lock().map_err(|_| {
            AiStorageError::Persistence("verrou du catalogue de consommation IA indisponible".to_owned())
        })?;
        let mut statement = connection.prepare(
            "SELECT COUNT(*),
                    COALESCE(SUM(CASE WHEN status = 'succeeded' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN status <> 'succeeded' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(estimated_input_tokens), 0),
                    COALESCE(SUM(reported_input_tokens), 0),
                    COALESCE(SUM(reported_output_tokens), 0),
                    COALESCE(SUM(reported_total_tokens), 0),
                    COALESCE(SUM(duration_ms), 0)
             FROM ai_usage_events
             WHERE occurred_at >= ?1
               AND (?2 IS NULL OR provider_profile_id = ?2)
               AND (?3 IS NULL OR capability = ?3)"
        ).map_err(sql_error)?;
        let summary = statement.query_row(
            params![since.to_rfc3339(), provider_profile_id, capability],
            |row| Ok(AiUsageSummary {
                request_count: from_i64(row.get(0)?),
                succeeded_count: from_i64(row.get(1)?),
                failed_count: from_i64(row.get(2)?),
                estimated_input_tokens: from_i64(row.get(3)?),
                reported_input_tokens: from_i64(row.get(4)?),
                reported_output_tokens: from_i64(row.get(5)?),
                reported_total_tokens: from_i64(row.get(6)?),
                duration_ms: from_i64(row.get(7)?),
            }),
        ).map_err(sql_error)?;
        Ok(summary)
    }
}

fn to_i64(value: u64) -> i64 { i64::try_from(value).unwrap_or(i64::MAX) }
fn from_i64(value: i64) -> u64 { u64::try_from(value).unwrap_or(0) }
fn sql_error(error: rusqlite::Error) -> AiStorageError {
    AiStorageError::Persistence(format!("catalogue de consommation IA : {error}"))
}
