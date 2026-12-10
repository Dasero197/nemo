//! Catalogue persistant des consommations IA.
//!
//! Une ligne correspond à une tentative HTTP réellement envoyée (`http_attempt`).
//! Les fournisseurs personnalisés qui ne passent pas par la couche de quotas
//! produisent une ligne par appel logique (`logical_call`). Les coûts ne sont
//! calculés que si une tarification versionnée est configurée pour le profil :
//! Nemo n'invente jamais un tarif fournisseur.
use std::{collections::BTreeMap, path::Path, sync::Mutex};

use chrono::{DateTime, Utc};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::AiStorageError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiUsageRecordKind {
    /// Tentative HTTP mesurée par la couche runtime.
    #[default]
    HttpAttempt,
    /// Appel mesuré au niveau du moteur faute de télémétrie par tentative.
    LogicalCall,
}

impl AiUsageRecordKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::HttpAttempt => "http_attempt",
            Self::LogicalCall => "logical_call",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    #[serde(default)]
    pub record_kind: AiUsageRecordKind,
    #[serde(default)]
    pub stage: Option<String>,
    #[serde(default)]
    pub unit_id: Option<String>,
    /// Rang de la tentative HTTP au sein de l'appel logique (à partir de 1).
    #[serde(default)]
    pub attempt_number: Option<u32>,
    /// Code stable sans secret en cas d'échec.
    #[serde(default)]
    pub failure_code: Option<String>,
    #[serde(default)]
    pub quota_wait_ms: u64,
    #[serde(default)]
    pub finish_reason: Option<String>,
    /// Coût calculé avec la tarification configurée, si elle existe.
    #[serde(default)]
    pub cost: Option<f64>,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default)]
    pub pricing_version: Option<String>,
    /// Sortie maximale réservée pour une tentative HTTP (absente des appels logiques).
    #[serde(default)]
    pub reserved_output_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AiUsageSummary {
    pub request_count: u64,
    pub succeeded_count: u64,
    pub failed_count: u64,
    pub estimated_input_tokens: u64,
    pub reported_input_tokens: u64,
    pub reported_output_tokens: u64,
    pub reported_total_tokens: u64,
    pub duration_ms: u64,
    #[serde(default)]
    pub quota_wait_ms: u64,
    /// Coûts connus, par devise. Les tentatives sans tarification n'y figurent pas.
    #[serde(default)]
    pub cost_by_currency: BTreeMap<String, f64>,
    /// Nombre de tentatives dont le coût est inconnu (aucune tarification configurée).
    #[serde(default)]
    pub uncosted_count: u64,
    /// Tentatives HTTP au-delà de la première d'un appel (retry ou fallback).
    #[serde(default)]
    pub repeated_attempt_count: u64,
    /// Sortie maximale réservée par les tentatives HTTP.
    #[serde(default)]
    pub reserved_output_tokens: u64,
}

/// Filtres de consultation ; `None` signifie « tous ».
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AiUsageQuery {
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    pub provider_profile_id: Option<String>,
    pub model: Option<String>,
    pub capability: Option<String>,
    pub operation_type: Option<String>,
    /// Une opération précise (toutes ses exécutions et reprises).
    pub operation_id: Option<String>,
    /// Type de fournisseur (`gemini`, `openai`…), tous profils confondus.
    pub provider_kind: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiUsageGrouping {
    ProviderProfile,
    /// Type de fournisseur (`gemini`, `openai`…).
    ProviderKind,
    Model,
    Capability,
    OperationType,
    /// Jour UTC (`AAAA-MM-JJ`).
    Day,
}

impl AiUsageGrouping {
    const fn column(self) -> &'static str {
        match self {
            Self::ProviderProfile => "provider_profile_id",
            Self::ProviderKind => "provider_kind",
            Self::Model => "model",
            Self::Capability => "capability",
            Self::OperationType => "operation_type",
            Self::Day => "substr(occurred_at, 1, 10)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiUsageAggregate {
    pub key: String,
    pub summary: AiUsageSummary,
}

/// Base de données partagée entre les vaults pour mesurer la consommation d'un compte provider.
pub struct AiUsageStore {
    connection: Mutex<Connection>,
}

const ADDED_COLUMNS: &[(&str, &str)] = &[
    ("record_kind", "TEXT NOT NULL DEFAULT 'logical_call'"),
    ("stage", "TEXT"),
    ("unit_id", "TEXT"),
    ("attempt_number", "INTEGER"),
    ("failure_code", "TEXT"),
    ("quota_wait_ms", "INTEGER NOT NULL DEFAULT 0"),
    ("finish_reason", "TEXT"),
    ("cost", "REAL"),
    ("currency", "TEXT"),
    ("pricing_version", "TEXT"),
    ("reserved_output_tokens", "INTEGER"),
];

impl AiUsageStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AiStorageError> {
        if let Some(parent) = path.as_ref().parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                AiStorageError::Persistence(format!(
                    "création du répertoire de consommation IA : {error}"
                ))
            })?;
        }
        let connection = Connection::open(path.as_ref()).map_err(sql_error)?;
        connection.busy_timeout(std::time::Duration::from_secs(10)).map_err(sql_error)?;
        connection.pragma_update(None, "journal_mode", "WAL").map_err(sql_error)?;
        Self::initialize(connection)
    }

    /// Catalogue éphémère, utile aux tests et aux intégrations sans persistance.
    pub fn open_in_memory() -> Result<Self, AiStorageError> {
        Self::initialize(Connection::open_in_memory().map_err(sql_error)?)
    }

    fn initialize(connection: Connection) -> Result<Self, AiStorageError> {
        connection
            .execute_batch(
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
                ON ai_usage_events(capability, occurred_at);",
            )
            .map_err(sql_error)?;
        // Migration additive des catalogues créés avant la mesure par tentative.
        let existing = {
            let mut statement =
                connection.prepare("PRAGMA table_info(ai_usage_events)").map_err(sql_error)?;
            statement
                .query_map([], |row| row.get::<_, String>(1))
                .map_err(sql_error)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(sql_error)?
        };
        for (column, definition) in ADDED_COLUMNS {
            if !existing.iter().any(|name| name == column) {
                connection
                    .execute_batch(&format!(
                        "ALTER TABLE ai_usage_events ADD COLUMN {column} {definition}"
                    ))
                    .map_err(sql_error)?;
            }
        }
        connection
            .execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_ai_usage_operation
                    ON ai_usage_events(operation_id, occurred_at);",
            )
            .map_err(sql_error)?;
        Ok(Self { connection: Mutex::new(connection) })
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Connection>, AiStorageError> {
        self.connection.lock().map_err(|_| {
            AiStorageError::Persistence(
                "verrou du catalogue de consommation IA indisponible".to_owned(),
            )
        })
    }

    pub fn record(&self, event: &AiUsageEvent) -> Result<(), AiStorageError> {
        let connection = self.lock()?;
        connection
            .execute(
                "INSERT INTO ai_usage_events (
                occurred_at, operation_id, operation_type, capability,
                provider_profile_id, provider_kind, model, status,
                estimated_input_tokens, reported_input_tokens, reported_output_tokens,
                reported_total_tokens, duration_ms, retry_count,
                record_kind, stage, unit_id, attempt_number, failure_code, quota_wait_ms,
                finish_reason, cost, currency, pricing_version, reserved_output_tokens
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                       ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25)",
                params![
                    event.occurred_at.to_rfc3339(),
                    event.operation_id,
                    event.operation_type,
                    event.capability,
                    event.provider_profile_id,
                    event.provider_kind,
                    event.model,
                    event.status,
                    to_i64(event.estimated_input_tokens),
                    event.reported_input_tokens.map(to_i64),
                    event.reported_output_tokens.map(to_i64),
                    event.reported_total_tokens.map(to_i64),
                    to_i64(event.duration_ms),
                    to_i64(event.retry_count),
                    event.record_kind.as_str(),
                    event.stage,
                    event.unit_id,
                    event.attempt_number,
                    event.failure_code,
                    to_i64(event.quota_wait_ms),
                    event.finish_reason,
                    event.cost,
                    event.currency,
                    event.pricing_version,
                    event.reserved_output_tokens.map(to_i64),
                ],
            )
            .map_err(sql_error)?;
        Ok(())
    }

    /// Résumé global depuis une date (API historique).
    pub fn summary_since(
        &self,
        since: DateTime<Utc>,
        provider_profile_id: Option<&str>,
        capability: Option<&str>,
    ) -> Result<AiUsageSummary, AiStorageError> {
        self.summary(&AiUsageQuery {
            since: Some(since),
            provider_profile_id: provider_profile_id.map(str::to_owned),
            capability: capability.map(str::to_owned),
            ..AiUsageQuery::default()
        })
    }

    /// Résumé de toutes les tentatives correspondant aux filtres.
    pub fn summary(&self, query: &AiUsageQuery) -> Result<AiUsageSummary, AiStorageError> {
        Ok(self
            .aggregate_by("'all'", query)?
            .into_iter()
            .next()
            .map(|aggregate| aggregate.summary)
            .unwrap_or_default())
    }

    /// Agrégats regroupés par profil, modèle, capacité, opération ou jour.
    pub fn aggregate(
        &self,
        query: &AiUsageQuery,
        grouping: AiUsageGrouping,
    ) -> Result<Vec<AiUsageAggregate>, AiStorageError> {
        self.aggregate_by(grouping.column(), query)
    }

    /// Tentatives détaillées, les plus récentes d'abord.
    pub fn list(
        &self,
        query: &AiUsageQuery,
        limit: u32,
    ) -> Result<Vec<AiUsageEvent>, AiStorageError> {
        let connection = self.lock()?;
        let mut statement = connection
            .prepare(&format!(
                "SELECT occurred_at, operation_id, operation_type, capability, provider_profile_id,
                    provider_kind, model, status, estimated_input_tokens, reported_input_tokens,
                    reported_output_tokens, reported_total_tokens, duration_ms, retry_count,
                    record_kind, stage, unit_id, attempt_number, failure_code, quota_wait_ms,
                    finish_reason, cost, currency, pricing_version, reserved_output_tokens
             FROM ai_usage_events WHERE {FILTER} ORDER BY occurred_at DESC, id DESC LIMIT ?9"
            ))
            .map_err(sql_error)?;
        let (since, until) = bounds(query);
        let rows = statement
            .query_map(
                params![
                    since,
                    until,
                    query.provider_profile_id,
                    query.model,
                    query.capability,
                    query.operation_type,
                    query.operation_id,
                    query.provider_kind,
                    limit
                ],
                |row| {
                    let occurred_at: String = row.get(0)?;
                    let record_kind: String = row.get(14)?;
                    Ok(AiUsageEvent {
                        occurred_at: DateTime::parse_from_rfc3339(&occurred_at)
                            .map(|value| value.with_timezone(&Utc))
                            .unwrap_or_default(),
                        operation_id: row.get(1)?,
                        operation_type: row.get(2)?,
                        capability: row.get(3)?,
                        provider_profile_id: row.get(4)?,
                        provider_kind: row.get(5)?,
                        model: row.get(6)?,
                        status: row.get(7)?,
                        estimated_input_tokens: from_i64(row.get(8)?),
                        reported_input_tokens: row.get::<_, Option<i64>>(9)?.map(from_i64),
                        reported_output_tokens: row.get::<_, Option<i64>>(10)?.map(from_i64),
                        reported_total_tokens: row.get::<_, Option<i64>>(11)?.map(from_i64),
                        duration_ms: from_i64(row.get(12)?),
                        retry_count: from_i64(row.get(13)?),
                        record_kind: if record_kind == "http_attempt" {
                            AiUsageRecordKind::HttpAttempt
                        } else {
                            AiUsageRecordKind::LogicalCall
                        },
                        stage: row.get(15)?,
                        unit_id: row.get(16)?,
                        attempt_number: row.get(17)?,
                        failure_code: row.get(18)?,
                        quota_wait_ms: from_i64(row.get(19)?),
                        finish_reason: row.get(20)?,
                        cost: row.get(21)?,
                        currency: row.get(22)?,
                        pricing_version: row.get(23)?,
                        reserved_output_tokens: row.get::<_, Option<i64>>(24)?.map(from_i64),
                    })
                },
            )
            .map_err(sql_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql_error)?;
        Ok(rows)
    }

    fn aggregate_by(
        &self,
        key_expression: &str,
        query: &AiUsageQuery,
    ) -> Result<Vec<AiUsageAggregate>, AiStorageError> {
        let connection = self.lock()?;
        let (since, until) = bounds(query);
        let filter_params = params![
            since,
            until,
            query.provider_profile_id,
            query.model,
            query.capability,
            query.operation_type,
            query.operation_id,
            query.provider_kind
        ];
        let mut statement = connection
            .prepare(&format!(
                "SELECT {key_expression} AS grouping_key,
                    COUNT(*),
                    COALESCE(SUM(CASE WHEN status = 'succeeded' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN status <> 'succeeded' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(estimated_input_tokens), 0),
                    COALESCE(SUM(reported_input_tokens), 0),
                    COALESCE(SUM(reported_output_tokens), 0),
                    COALESCE(SUM(reported_total_tokens), 0),
                    COALESCE(SUM(duration_ms), 0),
                    COALESCE(SUM(quota_wait_ms), 0),
                    COALESCE(SUM(CASE WHEN cost IS NULL THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN attempt_number > 1 THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(reserved_output_tokens), 0)
             FROM ai_usage_events WHERE {FILTER}
             GROUP BY grouping_key ORDER BY grouping_key"
            ))
            .map_err(sql_error)?;
        let mut aggregates = statement
            .query_map(filter_params, |row| {
                Ok(AiUsageAggregate {
                    key: row.get(0)?,
                    summary: AiUsageSummary {
                        request_count: from_i64(row.get(1)?),
                        succeeded_count: from_i64(row.get(2)?),
                        failed_count: from_i64(row.get(3)?),
                        estimated_input_tokens: from_i64(row.get(4)?),
                        reported_input_tokens: from_i64(row.get(5)?),
                        reported_output_tokens: from_i64(row.get(6)?),
                        reported_total_tokens: from_i64(row.get(7)?),
                        duration_ms: from_i64(row.get(8)?),
                        quota_wait_ms: from_i64(row.get(9)?),
                        cost_by_currency: BTreeMap::new(),
                        uncosted_count: from_i64(row.get(10)?),
                        repeated_attempt_count: from_i64(row.get(11)?),
                        reserved_output_tokens: from_i64(row.get(12)?),
                    },
                })
            })
            .map_err(sql_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql_error)?;

        let mut costs = connection
            .prepare(&format!(
                "SELECT {key_expression} AS grouping_key, currency, SUM(cost)
             FROM ai_usage_events WHERE {FILTER} AND cost IS NOT NULL AND currency IS NOT NULL
             GROUP BY grouping_key, currency"
            ))
            .map_err(sql_error)?;
        let cost_rows = costs
            .query_map(filter_params, |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, f64>(2)?))
            })
            .map_err(sql_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql_error)?;
        for (key, currency, amount) in cost_rows {
            if let Some(aggregate) = aggregates.iter_mut().find(|aggregate| aggregate.key == key) {
                aggregate.summary.cost_by_currency.insert(currency, amount);
            }
        }
        Ok(aggregates)
    }
}

const FILTER: &str = "(?1 IS NULL OR occurred_at >= ?1)
    AND (?2 IS NULL OR occurred_at < ?2)
    AND (?3 IS NULL OR provider_profile_id = ?3)
    AND (?4 IS NULL OR model = ?4)
    AND (?5 IS NULL OR capability = ?5)
    AND (?6 IS NULL OR operation_type = ?6)
    AND (?7 IS NULL OR operation_id = ?7)
    AND (?8 IS NULL OR provider_kind = ?8)";

fn bounds(query: &AiUsageQuery) -> (Option<String>, Option<String>) {
    (query.since.map(|value| value.to_rfc3339()), query.until.map(|value| value.to_rfc3339()))
}

fn to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}
fn from_i64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}
fn sql_error(error: rusqlite::Error) -> AiStorageError {
    AiStorageError::Persistence(format!("catalogue de consommation IA : {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attempt(profile: &str, model: &str, status: &str, cost: Option<f64>) -> AiUsageEvent {
        AiUsageEvent {
            occurred_at: Utc::now(),
            operation_id: Some("op".to_owned()),
            operation_type: "digest".to_owned(),
            capability: "text_generation".to_owned(),
            provider_profile_id: profile.to_owned(),
            provider_kind: "gemini".to_owned(),
            model: model.to_owned(),
            status: status.to_owned(),
            estimated_input_tokens: 100,
            reported_input_tokens: Some(90),
            reported_output_tokens: Some(10),
            reported_total_tokens: Some(100),
            duration_ms: 5,
            retry_count: 0,
            record_kind: AiUsageRecordKind::HttpAttempt,
            stage: Some("map".to_owned()),
            unit_id: Some("map-1".to_owned()),
            attempt_number: Some(1),
            failure_code: (status != "succeeded").then(|| "HTTP 503".to_owned()),
            quota_wait_ms: 7,
            finish_reason: None,
            cost,
            currency: cost.map(|_| "EUR".to_owned()),
            pricing_version: cost.map(|_| "2026-12".to_owned()),
            reserved_output_tokens: None,
        }
    }

    #[test]
    fn usage_is_filtered_grouped_and_costed_only_when_priced() -> Result<(), AiStorageError> {
        let store = AiUsageStore::open_in_memory()?;
        store.record(&attempt("gemini", "flash", "failed", None))?;
        store.record(&attempt("gemini", "flash", "succeeded", Some(0.25)))?;
        store.record(&attempt("local", "llama", "succeeded", None))?;

        let all = store.summary(&AiUsageQuery::default())?;
        assert_eq!(all.request_count, 3);
        assert_eq!(all.failed_count, 1);
        assert_eq!(all.quota_wait_ms, 21);
        assert_eq!(all.uncosted_count, 2);
        assert_eq!(all.cost_by_currency.get("EUR"), Some(&0.25));

        let by_profile =
            store.aggregate(&AiUsageQuery::default(), AiUsageGrouping::ProviderProfile)?;
        assert_eq!(by_profile.len(), 2);
        assert_eq!(by_profile[0].key, "gemini");
        assert_eq!(by_profile[0].summary.request_count, 2);

        let flash = store.list(
            &AiUsageQuery { model: Some("flash".to_owned()), ..AiUsageQuery::default() },
            10,
        )?;
        assert_eq!(flash.len(), 2);
        assert!(flash.iter().all(|event| event.record_kind == AiUsageRecordKind::HttpAttempt));
        Ok(())
    }

    #[test]
    fn legacy_catalogue_is_migrated_additively() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("usage.sqlite3");
        {
            let connection = Connection::open(&path)?;
            connection.execute_batch(
                "CREATE TABLE ai_usage_events (
                    id INTEGER PRIMARY KEY, occurred_at TEXT NOT NULL, operation_id TEXT,
                    operation_type TEXT NOT NULL, capability TEXT NOT NULL,
                    provider_profile_id TEXT NOT NULL, provider_kind TEXT NOT NULL,
                    model TEXT NOT NULL, status TEXT NOT NULL,
                    estimated_input_tokens INTEGER NOT NULL, reported_input_tokens INTEGER,
                    reported_output_tokens INTEGER, reported_total_tokens INTEGER,
                    duration_ms INTEGER NOT NULL, retry_count INTEGER NOT NULL);
                 INSERT INTO ai_usage_events VALUES (1, '2026-12-01T00:00:00+00:00', 'op', 'digest',
                    'text_generation', 'gemini', 'gemini', 'flash', 'succeeded', 10, NULL, NULL, NULL, 1, 0);",
            )?;
        }
        let store = AiUsageStore::open(&path)?;
        let legacy = store.list(&AiUsageQuery::default(), 10)?;
        assert_eq!(legacy.len(), 1);
        assert_eq!(legacy[0].record_kind, AiUsageRecordKind::LogicalCall);
        store.record(&attempt("gemini", "flash", "succeeded", None))?;
        assert_eq!(store.summary(&AiUsageQuery::default())?.request_count, 2);
        Ok(())
    }
}
