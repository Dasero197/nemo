//! Lecture du catalogue de consommation : résumés, agrégats et listes filtrées.
use super::*;

pub(super) const FILTER: &str = "(?1 IS NULL OR occurred_at >= ?1)
    AND (?2 IS NULL OR occurred_at < ?2)
    AND (?3 IS NULL OR provider_profile_id = ?3)
    AND (?4 IS NULL OR model = ?4)
    AND (?5 IS NULL OR capability = ?5)
    AND (?6 IS NULL OR operation_type = ?6)
    AND (?7 IS NULL OR operation_id = ?7)
    AND (?8 IS NULL OR provider_kind = ?8)";

pub(super) fn bounds(query: &AiUsageQuery) -> (Option<String>, Option<String>) {
    (query.since.map(|value| value.to_rfc3339()), query.until.map(|value| value.to_rfc3339()))
}

impl AiUsageStore {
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
                    finish_reason, cost, currency, pricing_version, reserved_output_tokens,
                    input_audio_bytes, input_audio_ms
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
                        input_audio_bytes: row.get::<_, Option<i64>>(25)?.map(from_i64),
                        input_audio_ms: row.get::<_, Option<i64>>(26)?.map(from_i64),
                    })
                },
            )
            .map_err(sql_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql_error)?;
        Ok(rows)
    }

    /// Les sommes passent par `TOTAL` (réel) puis `CAST` (entier saturé à `i64::MAX`) : `SUM`
    /// d'entiers lève « integer overflow » dès que deux lignes aberrantes dépassent `i64`, et
    /// rendrait toute la consommation illisible.
    pub(super) fn aggregate_by(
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
                    CAST(TOTAL(estimated_input_tokens) AS INTEGER),
                    CAST(TOTAL(reported_input_tokens) AS INTEGER),
                    CAST(TOTAL(reported_output_tokens) AS INTEGER),
                    CAST(TOTAL(reported_total_tokens) AS INTEGER),
                    CAST(TOTAL(duration_ms) AS INTEGER),
                    CAST(TOTAL(quota_wait_ms) AS INTEGER),
                    COALESCE(SUM(CASE WHEN cost IS NULL THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN attempt_number > 1 THEN 1 ELSE 0 END), 0),
                    CAST(TOTAL(reserved_output_tokens) AS INTEGER),
                    CAST(TOTAL(input_audio_bytes) AS INTEGER),
                    CAST(TOTAL(input_audio_ms) AS INTEGER)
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
                        input_audio_bytes: from_i64(row.get(13)?),
                        input_audio_ms: from_i64(row.get(14)?),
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
