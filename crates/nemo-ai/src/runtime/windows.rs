//! Fenêtres de quota : calcul pur des attentes RPM/TPM et des jours calendaires de quota.
use std::time::Duration;

use super::ledger::DAY_MS;

pub(super) fn millis(value: i64) -> Duration {
    Duration::from_millis(u64::try_from(value.max(1)).unwrap_or(1))
}

#[derive(Debug, Clone, Copy)]
pub(super) struct WindowRecord {
    pub(super) started_at_ms: i64,
    pub(super) tokens: i64,
}

/// Attente nécessaire pour qu'une nouvelle requête respecte une limite de
/// requêtes ou de tokens sur une fenêtre glissante. `records` est trié par date.
/// Journée de quota : depuis la dernière remise à zéro configurée (heure locale
/// dans le fuseau du fournisseur), ou les dernières 24 heures sans réglage.
pub(super) struct QuotaDay {
    pub(super) start_ms: i64,
    /// Fin de la journée calendaire ; `None` en fenêtre glissante.
    pub(super) end_ms: Option<i64>,
}

impl QuotaDay {
    pub(super) fn at(now: i64, reset: Option<(chrono_tz::Tz, chrono::NaiveTime)>) -> Self {
        reset
            .and_then(|(zone, time)| calendar_day(now, zone, time))
            .unwrap_or(Self { start_ms: now.saturating_sub(DAY_MS), end_ms: None })
    }

    pub(super) fn wait(
        &self,
        records: &[WindowRecord],
        now: i64,
        max_requests: Option<u64>,
        max_tokens: Option<u64>,
        requested_tokens: i64,
    ) -> Option<Duration> {
        let Some(end) = self.end_ms else {
            return window_wait(records, now, DAY_MS, max_requests, max_tokens, requested_tokens);
        };
        let today = records.iter().filter(|record| record.started_at_ms >= self.start_ms);
        let (count, used) = today.fold((0_u64, 0_i64), |(count, used), record| {
            (count.saturating_add(1), used.saturating_add(record.tokens))
        });
        let requests_exhausted = max_requests.is_some_and(|limit| count >= limit);
        let tokens_exhausted = max_tokens.is_some_and(|limit| {
            used.saturating_add(requested_tokens) > i64::try_from(limit).unwrap_or(i64::MAX)
        });
        (requests_exhausted || tokens_exhausted).then(|| millis(end - now))
    }
}

/// Dernière et prochaine remise à zéro (`time` dans `zone`), en millisecondes UTC.
/// Une heure absente ce jour-là (passage à l'heure d'été) est décalée d'une heure.
pub(super) fn calendar_day(
    now: i64,
    zone: chrono_tz::Tz,
    time: chrono::NaiveTime,
) -> Option<QuotaDay> {
    use chrono::{Days, TimeZone};
    let today = chrono::DateTime::from_timestamp_millis(now)?.with_timezone(&zone).date_naive();
    let reset_on = |date: chrono::NaiveDate| {
        let local = date.and_time(time);
        zone.from_local_datetime(&local)
            .earliest()
            .or_else(|| {
                let shifted = local.checked_add_signed(chrono::TimeDelta::hours(1))?;
                zone.from_local_datetime(&shifted).earliest()
            })
            .map(|instant| instant.timestamp_millis())
    };
    let todays_reset = reset_on(today)?;
    let (start_ms, end_ms) = if now >= todays_reset {
        (todays_reset, reset_on(today.checked_add_days(Days::new(1))?)?)
    } else {
        (reset_on(today.checked_sub_days(Days::new(1))?)?, todays_reset)
    };
    Some(QuotaDay { start_ms, end_ms: Some(end_ms) })
}

pub(super) fn window_wait(
    records: &[WindowRecord],
    now: i64,
    window_ms: i64,
    max_requests: Option<u64>,
    max_tokens: Option<u64>,
    requested_tokens: i64,
) -> Option<Duration> {
    let in_window = records
        .iter()
        .filter(|record| record.started_at_ms > now.saturating_sub(window_ms))
        .collect::<Vec<_>>();
    if let Some(limit) = max_requests {
        let count = u64::try_from(in_window.len()).unwrap_or(u64::MAX);
        if count >= limit {
            // Il faut que `count - limit + 1` enregistrements sortent de la fenêtre.
            let index = usize::try_from(count - limit).unwrap_or(usize::MAX);
            // Une date future (horloge reculée depuis) compte comme maintenant :
            // l'attente ne dépasse jamais la fenêtre.
            let release = in_window.get(index)?.started_at_ms.min(now).saturating_add(window_ms);
            return Some(millis(release - now));
        }
    }
    if let Some(limit) = max_tokens {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut total = in_window
            .iter()
            .fold(0_i64, |sum, record| sum.saturating_add(record.tokens))
            .saturating_add(requested_tokens);
        if total > limit {
            for record in &in_window {
                total = total.saturating_sub(record.tokens);
                if total <= limit {
                    return Some(millis(
                        record.started_at_ms.min(now).saturating_add(window_ms) - now,
                    ));
                }
            }
        }
    }
    None
}
