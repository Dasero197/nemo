//! Ouverture, schéma SQLite et enregistrement des événements de consommation.
use super::*;

pub(super) const ADDED_COLUMNS: &[(&str, &str)] = &[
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
    ("input_audio_bytes", "INTEGER"),
    ("input_audio_ms", "INTEGER"),
];

impl AiUsageStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AiStorageError> {
        if let Some(parent) = path.as_ref().parent() {
            nemo_fs::create_dir_all_private(parent).map_err(|error| {
                AiStorageError::Persistence(format!(
                    "création du répertoire de consommation IA : {error}"
                ))
            })?;
        }
        let at = |error: rusqlite::Error| sql_error_at(&error, Some(path.as_ref()));
        nemo_fs::ensure_private_file(path.as_ref()).map_err(|error| {
            AiStorageError::Persistence(format!("création de la base de consommation IA : {error}"))
        })?;
        let connection = Connection::open(path.as_ref()).map_err(at)?;
        connection.busy_timeout(std::time::Duration::from_secs(10)).map_err(at)?;
        nemo_fs::sqlite::enable_wal(&connection).map_err(at)?;
        Self::initialize(connection)
    }

    /// Catalogue éphémère, utile aux tests et aux intégrations sans persistance.
    pub fn open_in_memory() -> Result<Self, AiStorageError> {
        Self::initialize(Connection::open_in_memory().map_err(sql_error)?)
    }

    pub(super) fn initialize(connection: Connection) -> Result<Self, AiStorageError> {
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
                let added = connection.execute_batch(&format!(
                    "ALTER TABLE ai_usage_events ADD COLUMN {column} {definition}"
                ));
                // Un autre processus Nemo peut avoir ajouté la colonne entre la
                // lecture du schéma et cette instruction.
                if let Err(error) = added
                    && !error.to_string().contains("duplicate column name")
                {
                    return Err(sql_error(error));
                }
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

    pub(super) fn lock(&self) -> Result<std::sync::MutexGuard<'_, Connection>, AiStorageError> {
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
                finish_reason, cost, currency, pricing_version, reserved_output_tokens,
                input_audio_bytes, input_audio_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                       ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27)",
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
                    event.input_audio_bytes.map(to_i64),
                    event.input_audio_ms.map(to_i64),
                ],
            )
            .map_err(sql_error)?;
        Ok(())
    }
}
