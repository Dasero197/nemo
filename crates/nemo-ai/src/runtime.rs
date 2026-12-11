//! Gestionnaire runtime partagé : quotas RPM/TPM et journaliers, concurrence,
//! cooldowns et réservations persistées.
//!
//! Les limites sont explicites et configurées par profil : Nemo ne déduit jamais
//! les quotas commerciaux d'un fournisseur. Une limite non renseignée reste
//! inconnue et n'est pas appliquée.
//!
//! L'état est conservé dans une base SQLite (`ai/runtime.sqlite3` du répertoire de
//! données utilisateur pour le gestionnaire global). Chaque réservation est prise
//! dans une transaction `BEGIN IMMEDIATE` : plusieurs processus Nemo et plusieurs
//! Vaults utilisant le même compte partagent donc les mêmes compteurs. Une
//! réservation reste « active » le temps de l'appel ; si le processus s'arrête
//! brutalement, son bail expire et la place de concurrence est récupérée, tandis
//! que ses tokens restent comptés dans les fenêtres (l'appel a pu être facturé).

use std::{
    path::Path,
    sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use crate::{
    AiCallObserver, AttemptReport, LlmError, LlmProvider, NoopCallObserver, ProviderCapabilities,
    ProviderRuntimeConfig, ProviderTokenBudgetRatios, QuotaKind, QuotaWaitNotice, RetryPolicy,
    RetryStats, RetryingProvider, StructuredRequest, StructuredResponse, TokenUsage,
};

const MINUTE_MS: i64 = 60_000;
const DAY_MS: i64 = 86_400_000;
/// Garde-fou technique : durée après laquelle une réservation active d'un processus
/// disparu libère sa place de concurrence. Elle dépasse le timeout maximal d'un
/// appel ([`crate::MAX_PROVIDER_TIMEOUT_SECONDS`]) d'une marge de 5 minutes, pour
/// qu'aucune réservation d'un appel encore actif n'expire.
const RESERVATION_LEASE_MS: i64 = 35 * MINUTE_MS;
/// Intervalle maximal entre deux réévaluations d'une attente (autres processus,
/// annulation).
const POLL_INTERVAL: Duration = Duration::from_secs(1);
/// Intervalle de réévaluation d'une attente de concurrence. Une place libérée
/// par un autre processus n'est pas signalée : on la redécouvre par sondage.
const CONCURRENCY_POLL_INTERVAL: Duration = Duration::from_millis(50);
const MAX_COOLDOWN_SECONDS: u64 = 86_400;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
}

fn duration_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn ledger_error(error: rusqlite::Error) -> LlmError {
    LlmError::Provider(format!("registre runtime IA indisponible : {error}"))
}

/// Comportement face à un cooldown actif.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CooldownMode {
    /// Échouer immédiatement : une route fallback suivante peut être essayée.
    Fail,
    /// Attendre la fin du cooldown (dernière route disponible).
    Wait,
    /// Attendre un cooldown court (au plus la durée donnée), échouer au-delà :
    /// le profil choisi n'est pas abandonné pour une pause de quelques secondes.
    WaitUpTo(Duration),
}

/// Pause maximale attendue sur le profil principal avant de basculer en secours.
pub const PRIMARY_COOLDOWN_WAIT: Duration = Duration::from_secs(60);

/// Cooldown actif d'un compte de quotas, tel que listé par `nemo ai cooldowns`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CooldownEntry {
    /// Groupe de quotas (`quota_group`) ou identifiant du profil.
    pub quota_key: String,
    /// Fin du cooldown, en millisecondes depuis l'époque Unix.
    pub until_ms: i64,
    /// Durée restante en millisecondes.
    pub remaining_ms: u64,
    /// Échecs transitoires consécutifs ayant conduit à ce cooldown.
    pub consecutive_failures: u32,
    /// Profils configurés partageant ce compte (renseigné par `AiEngine`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub profile_ids: Vec<String>,
}

struct RuntimeInner {
    /// `None` uniquement si SQLite n'a pas pu ouvrir une base en mémoire : chaque
    /// appel échoue alors explicitement au lieu de contourner les limites.
    connection: Mutex<Option<Connection>>,
    changed: Condvar,
}

/// État runtime partagé entre tous les appels qui utilisent le même compte.
#[derive(Clone)]
pub struct ProviderRuntimeManager {
    inner: Arc<RuntimeInner>,
}

impl Default for ProviderRuntimeManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ProviderRuntimeManager {
    /// Crée un gestionnaire isolé en mémoire, utile aux tests et aux intégrations
    /// qui ne souhaitent pas partager leurs compteurs.
    #[must_use]
    pub fn new() -> Self {
        match Connection::open_in_memory().and_then(Self::from_connection) {
            Ok(manager) => manager,
            Err(error) => {
                tracing::error!(%error, "registre runtime IA en mémoire indisponible");
                Self::with_connection(None)
            }
        }
    }

    /// Ouvre (ou crée) un registre persistant partagé entre processus.
    pub fn open(path: &Path) -> Result<Self, LlmError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                LlmError::Provider(format!("dossier du registre runtime IA : {error}"))
            })?;
        }
        let connection = Connection::open(path).map_err(ledger_error)?;
        connection.busy_timeout(Duration::from_secs(10)).map_err(ledger_error)?;
        connection.pragma_update(None, "journal_mode", "WAL").map_err(ledger_error)?;
        Self::from_connection(connection).map_err(ledger_error)
    }

    /// Gestionnaire partagé à l'échelle de l'utilisateur, persisté dans
    /// `ai/runtime.sqlite3` du répertoire de données Nemo. Échoue si ce registre
    /// est indisponible : un repli en mémoire ferait valoir les quotas pour ce
    /// seul processus, sans que l'utilisateur le sache.
    pub fn global() -> Result<Self, LlmError> {
        static GLOBAL: OnceLock<ProviderRuntimeManager> = OnceLock::new();
        if let Some(manager) = GLOBAL.get() {
            return Ok(manager.clone());
        }
        let root = nemo_config::user_data_directory()
            .map_err(|error| LlmError::Provider(error.to_string()))?;
        let manager = Self::open(&root.join("ai").join("runtime.sqlite3"))?;
        Ok(GLOBAL.get_or_init(|| manager).clone())
    }

    fn from_connection(connection: Connection) -> Result<Self, rusqlite::Error> {
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS ai_runtime_reservations (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                quota_key TEXT NOT NULL,
                started_at_ms INTEGER NOT NULL,
                tokens INTEGER NOT NULL,
                active INTEGER NOT NULL,
                lease_expires_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS ai_runtime_reservations_key_time
                ON ai_runtime_reservations(quota_key, started_at_ms);
            CREATE TABLE IF NOT EXISTS ai_runtime_cooldowns (
                quota_key TEXT PRIMARY KEY,
                until_ms INTEGER NOT NULL,
                consecutive_failures INTEGER NOT NULL
            );",
        )?;
        Ok(Self::with_connection(Some(connection)))
    }

    fn with_connection(connection: Option<Connection>) -> Self {
        Self {
            inner: Arc::new(RuntimeInner {
                connection: Mutex::new(connection),
                changed: Condvar::new(),
            }),
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, Option<Connection>>, LlmError> {
        let guard = self.inner.connection.lock().map_err(|_| {
            LlmError::Provider("verrou du gestionnaire runtime indisponible".to_owned())
        })?;
        if guard.is_none() {
            return Err(LlmError::Provider("registre runtime IA indisponible".to_owned()));
        }
        Ok(guard)
    }

    /// Durée de cooldown restante pour un compte (groupe de quotas ou profil).
    #[must_use]
    pub fn cooldown_remaining(&self, quota_key: &str) -> Option<Duration> {
        let guard = self.lock().ok()?;
        let until: Option<i64> = guard
            .as_ref()?
            .query_row(
                "SELECT until_ms FROM ai_runtime_cooldowns WHERE quota_key = ?1",
                params![quota_key],
                |row| row.get(0),
            )
            .optional()
            .ok()?;
        let remaining = until?.saturating_sub(now_ms());
        (remaining > 0).then(|| Duration::from_millis(u64::try_from(remaining).unwrap_or(0)))
    }

    /// Cooldowns encore actifs, du plus long au plus court.
    pub fn active_cooldowns(&self) -> Result<Vec<CooldownEntry>, LlmError> {
        let guard = self.lock()?;
        let Some(connection) = guard.as_ref() else {
            return Err(LlmError::Provider("registre runtime IA indisponible".to_owned()));
        };
        let now = now_ms();
        let mut statement = connection
            .prepare(
                "SELECT quota_key, until_ms, consecutive_failures FROM ai_runtime_cooldowns
                 WHERE until_ms > ?1 ORDER BY until_ms DESC, quota_key",
            )
            .map_err(ledger_error)?;
        let rows = statement
            .query_map(params![now], |row| {
                let until_ms: i64 = row.get(1)?;
                let failures: i64 = row.get(2)?;
                Ok(CooldownEntry {
                    quota_key: row.get(0)?,
                    until_ms,
                    remaining_ms: u64::try_from(until_ms.saturating_sub(now)).unwrap_or(0),
                    consecutive_failures: u32::try_from(failures).unwrap_or(u32::MAX),
                    profile_ids: Vec::new(),
                })
            })
            .map_err(ledger_error)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(ledger_error)
    }

    /// Efface le cooldown d'un compte (`Some`) ou tous les cooldowns (`None`).
    /// Retourne le nombre de comptes libérés ; les quotas RPM/TPM/RPD sont conservés.
    pub fn clear_cooldowns(&self, quota_key: Option<&str>) -> Result<usize, LlmError> {
        let guard = self.lock()?;
        let Some(connection) = guard.as_ref() else {
            return Err(LlmError::Provider("registre runtime IA indisponible".to_owned()));
        };
        let cleared = match quota_key {
            Some(key) => connection
                .execute("DELETE FROM ai_runtime_cooldowns WHERE quota_key = ?1", params![key]),
            None => connection.execute("DELETE FROM ai_runtime_cooldowns", []),
        }
        .map_err(ledger_error)?;
        drop(guard);
        self.inner.changed.notify_all();
        Ok(cleared)
    }

    /// Attend une place de concurrence et une capacité disponible avant un appel.
    fn acquire(
        &self,
        profile_id: &str,
        config: &ProviderRuntimeConfig,
        estimated_tokens: u64,
        cooldown_mode: CooldownMode,
        observer: &dyn AiCallObserver,
    ) -> Result<RuntimePermit, LlmError> {
        config.validate().map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
        if profile_id.trim().is_empty() || profile_id.len() > 64 {
            return Err(LlmError::InvalidRequest(
                "identifiant de profil runtime invalide".to_owned(),
            ));
        }
        for (limit, quota) in
            [(config.max_tokens_per_minute, "TPM"), (config.max_tokens_per_day, "TPD")]
        {
            if let Some(limit) = limit
                && estimated_tokens > limit
            {
                return Err(LlmError::ProviderQuotaExceeded {
                    quota,
                    requested: estimated_tokens,
                    limit,
                });
            }
        }
        let quota_key = config.quota_key(profile_id).to_owned();
        let tokens = i64::try_from(estimated_tokens).unwrap_or(i64::MAX);
        let max_wait = config.max_quota_wait_seconds.map(Duration::from_secs);
        let wait_started = Instant::now();
        let mut announced: Option<QuotaKind> = None;

        loop {
            if observer.is_cancelled() {
                return Err(LlmError::Cancelled);
            }
            let mut guard = self.lock()?;
            let Some(connection) = guard.as_mut() else {
                return Err(LlmError::Provider("registre runtime IA indisponible".to_owned()));
            };
            match try_reserve(connection, &quota_key, config, tokens).map_err(ledger_error)? {
                Reservation::Granted(id) => {
                    drop(guard);
                    return Ok(RuntimePermit {
                        inner: Arc::clone(&self.inner),
                        id,
                        quota_wait: wait_started.elapsed(),
                    });
                }
                Reservation::Wait(quota, wait) => {
                    let give_up = match cooldown_mode {
                        CooldownMode::Fail => true,
                        CooldownMode::WaitUpTo(maximum) => wait > maximum,
                        CooldownMode::Wait => false,
                    };
                    if quota == QuotaKind::Cooldown && give_up {
                        return Err(LlmError::ProviderCoolingDown {
                            profile_id: profile_id.to_owned(),
                            retry_after_ms: duration_ms(wait).max(1),
                        });
                    }
                    // Une attente de concurrence a une durée inconnue : on n'abandonne
                    // qu'après avoir réellement attendu le maximum configuré. Pour les
                    // fenêtres et cooldowns, la durée est connue et on échoue sans attendre.
                    let known_wait = (quota != QuotaKind::Concurrency).then_some(wait);
                    let projected = wait_started.elapsed() + known_wait.unwrap_or_default();
                    if max_wait.is_some_and(|maximum| projected > maximum) {
                        return Err(LlmError::ProviderQuotaWaitExceeded {
                            profile_id: profile_id.to_owned(),
                            quota: quota.as_str(),
                            retry_after_ms: duration_ms(wait),
                        });
                    }
                    if announced != Some(quota) {
                        announced = Some(quota);
                        tracing::info!(
                            profile_id,
                            quota = quota.as_str(),
                            wait_ms = duration_ms(wait),
                            "attente d'une limite locale"
                        );
                        observer.quota_wait(&QuotaWaitNotice {
                            profile_id: profile_id.to_owned(),
                            quota,
                            wait: known_wait,
                        });
                    }
                    let sleep = wait.clamp(Duration::from_millis(1), POLL_INTERVAL);
                    drop(self.inner.changed.wait_timeout(guard, sleep).map_err(|_| {
                        LlmError::Provider("verrou du gestionnaire runtime indisponible".to_owned())
                    })?);
                }
            }
        }
    }

    /// Nombre total et nombre actif de réservations d'une clé de quota (tests).
    #[cfg(test)]
    pub(crate) fn reservation_counts(&self, quota_key: &str) -> Result<(i64, i64), LlmError> {
        let guard = self.lock()?;
        let Some(connection) = guard.as_ref() else {
            return Err(LlmError::Provider("registre runtime IA indisponible".to_owned()));
        };
        connection
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(active), 0) FROM ai_runtime_reservations WHERE quota_key = ?1",
                params![quota_key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(ledger_error)
    }

    /// Réinitialise le cooldown exponentiel après un succès.
    pub(crate) fn record_success(&self, profile_id: &str, config: &ProviderRuntimeConfig) {
        if let Ok(guard) = self.lock()
            && let Some(connection) = guard.as_ref()
        {
            let result = connection.execute(
                "DELETE FROM ai_runtime_cooldowns WHERE quota_key = ?1",
                params![config.quota_key(profile_id)],
            );
            if let Err(error) = result {
                tracing::warn!(%error, "réinitialisation du cooldown IA impossible");
            }
        }
        self.inner.changed.notify_all();
    }

    /// Active un cooldown après l'épuisement des retries d'un profil.
    pub(crate) fn record_failure(
        &self,
        profile_id: &str,
        config: &ProviderRuntimeConfig,
        error: &LlmError,
    ) {
        if !is_cooldown_failure(error) {
            return;
        }
        let Ok(mut guard) = self.lock() else {
            return;
        };
        let Some(connection) = guard.as_mut() else {
            return;
        };
        let quota_key = config.quota_key(profile_id);
        let server_seconds = error.retry_after().map_or(0, |duration| duration.as_secs());
        let result = (|| -> Result<(), rusqlite::Error> {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let previous: Option<i64> = transaction
                .query_row(
                    "SELECT consecutive_failures FROM ai_runtime_cooldowns WHERE quota_key = ?1",
                    params![quota_key],
                    |row| row.get(0),
                )
                .optional()?;
            let failures = previous.unwrap_or(0).saturating_add(1);
            let exponent = u32::try_from(failures.saturating_sub(1)).unwrap_or(31).min(31);
            let multiplier = 1_u64.checked_shl(exponent).unwrap_or(u64::MAX);
            let local_seconds = config
                .cooldown_base_seconds
                .saturating_mul(multiplier)
                .min(config.cooldown_max_seconds);
            // Retry-After est honoré jusqu'à 24 h, même si le cooldown local est plus court.
            let seconds = local_seconds.max(server_seconds.min(MAX_COOLDOWN_SECONDS));
            let until = now_ms()
                .saturating_add(i64::try_from(seconds.saturating_mul(1_000)).unwrap_or(i64::MAX));
            transaction.execute(
                "INSERT INTO ai_runtime_cooldowns(quota_key, until_ms, consecutive_failures)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(quota_key) DO UPDATE SET until_ms = excluded.until_ms,
                     consecutive_failures = excluded.consecutive_failures",
                params![quota_key, until, failures],
            )?;
            transaction.commit()
        })();
        if let Err(error) = result {
            tracing::warn!(%error, "enregistrement du cooldown IA impossible");
        }
        drop(guard);
        self.inner.changed.notify_all();
    }
}

enum Reservation {
    Granted(i64),
    Wait(QuotaKind, Duration),
}

/// Évalue toutes les limites dans une transaction exclusive et réserve si possible.
fn try_reserve(
    connection: &mut Connection,
    quota_key: &str,
    config: &ProviderRuntimeConfig,
    tokens: i64,
) -> Result<Reservation, rusqlite::Error> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let now = now_ms();
    transaction.execute(
        "UPDATE ai_runtime_reservations SET active = 0
         WHERE active = 1 AND lease_expires_at_ms <= ?1",
        params![now],
    )?;
    // Deux jours : une journée calendaire de changement d'heure dure 25 heures.
    transaction.execute(
        "DELETE FROM ai_runtime_reservations
         WHERE active = 0 AND started_at_ms < ?1",
        params![now.saturating_sub(2 * DAY_MS)],
    )?;

    let cooldown_until: Option<i64> = transaction
        .query_row(
            "SELECT until_ms FROM ai_runtime_cooldowns WHERE quota_key = ?1",
            params![quota_key],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(until) = cooldown_until.filter(|until| *until > now) {
        transaction.commit()?;
        return Ok(Reservation::Wait(QuotaKind::Cooldown, millis(until - now)));
    }

    let uses_day = config.max_requests_per_day.is_some() || config.max_tokens_per_day.is_some();
    let day = QuotaDay::at(now, config.daily_reset());
    let horizon = if uses_day {
        day.start_ms.min(now.saturating_sub(DAY_MS))
    } else {
        now.saturating_sub(MINUTE_MS)
    };
    let records = {
        let mut statement = transaction.prepare(
            "SELECT started_at_ms, tokens FROM ai_runtime_reservations
             WHERE quota_key = ?1 AND started_at_ms > ?2 ORDER BY started_at_ms",
        )?;
        statement
            .query_map(params![quota_key, horizon], |row| {
                Ok(WindowRecord { started_at_ms: row.get(0)?, tokens: row.get(1)? })
            })?
            .collect::<Result<Vec<_>, _>>()?
    };
    let waits = [
        window_wait(
            &records,
            now,
            MINUTE_MS,
            config.max_requests_per_minute.map(u64::from),
            None,
            tokens,
        )
        .map(|wait| (QuotaKind::RequestsPerMinute, wait)),
        window_wait(&records, now, MINUTE_MS, None, config.max_tokens_per_minute, tokens)
            .map(|wait| (QuotaKind::TokensPerMinute, wait)),
        day.wait(&records, now, config.max_requests_per_day.map(u64::from), None, tokens)
            .map(|wait| (QuotaKind::RequestsPerDay, wait)),
        day.wait(&records, now, None, config.max_tokens_per_day, tokens)
            .map(|wait| (QuotaKind::TokensPerDay, wait)),
    ];
    if let Some((quota, wait)) = waits.into_iter().flatten().max_by_key(|(_, wait)| *wait) {
        transaction.commit()?;
        return Ok(Reservation::Wait(quota, wait));
    }

    let active: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM ai_runtime_reservations WHERE quota_key = ?1 AND active = 1",
        params![quota_key],
        |row| row.get(0),
    )?;
    if active >= i64::from(config.max_concurrent_requests) {
        transaction.commit()?;
        return Ok(Reservation::Wait(QuotaKind::Concurrency, CONCURRENCY_POLL_INTERVAL));
    }

    transaction.execute(
        "INSERT INTO ai_runtime_reservations(quota_key, started_at_ms, tokens, active, lease_expires_at_ms)
         VALUES (?1, ?2, ?3, 1, ?4)",
        params![quota_key, now, tokens, now.saturating_add(RESERVATION_LEASE_MS)],
    )?;
    let id = transaction.last_insert_rowid();
    transaction.commit()?;
    Ok(Reservation::Granted(id))
}

fn millis(value: i64) -> Duration {
    Duration::from_millis(u64::try_from(value.max(1)).unwrap_or(1))
}

#[derive(Debug, Clone, Copy)]
struct WindowRecord {
    started_at_ms: i64,
    tokens: i64,
}

/// Attente nécessaire pour qu'une nouvelle requête respecte une limite de
/// requêtes ou de tokens sur une fenêtre glissante. `records` est trié par date.
/// Journée de quota : depuis la dernière remise à zéro configurée (heure locale
/// dans le fuseau du fournisseur), ou les dernières 24 heures sans réglage.
struct QuotaDay {
    start_ms: i64,
    /// Fin de la journée calendaire ; `None` en fenêtre glissante.
    end_ms: Option<i64>,
}

impl QuotaDay {
    fn at(now: i64, reset: Option<(chrono_tz::Tz, chrono::NaiveTime)>) -> Self {
        reset
            .and_then(|(zone, time)| calendar_day(now, zone, time))
            .unwrap_or(Self { start_ms: now.saturating_sub(DAY_MS), end_ms: None })
    }

    fn wait(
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
fn calendar_day(now: i64, zone: chrono_tz::Tz, time: chrono::NaiveTime) -> Option<QuotaDay> {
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

fn window_wait(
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
            let release = in_window.get(index)?.started_at_ms.saturating_add(window_ms);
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
                    return Some(millis(record.started_at_ms.saturating_add(window_ms) - now));
                }
            }
        }
    }
    None
}

/// Erreurs transitoires qui justifient de mettre un profil en pause.
/// Les refus d'authentification (401/403) n'en font pas partie : attendre ne les
/// résout pas. Ils restent éligibles au fallback et échouent immédiatement sinon.
fn is_cooldown_failure(error: &LlmError) -> bool {
    matches!(
        error,
        LlmError::Timeout
            | LlmError::Transport(_)
            | LlmError::ProviderHttpStatus { status: 408 | 425 | 429 | 500 | 502 | 503 | 504, .. }
    )
}

/// Tokens d'entrée estimés (instructions, prompt et schéma), sans la sortie.
fn estimate_input_tokens(request: &StructuredRequest, ratios: &ProviderTokenBudgetRatios) -> u64 {
    let schema = request.response_schema.to_string();
    let prompt_bytes = request
        .system_prompt
        .len()
        .saturating_add(request.user_prompt.len())
        .saturating_add(schema.len());
    ratios.estimate_tokens_for_bytes(prompt_bytes).unwrap_or(u64::MAX)
}

/// Tokens réservés auprès des quotas : entrée estimée plus sortie maximale demandée.
fn estimate_request_tokens(request: &StructuredRequest, ratios: &ProviderTokenBudgetRatios) -> u64 {
    estimate_input_tokens(request, ratios).saturating_add(u64::from(request.max_output_tokens))
}

struct RuntimePermit {
    inner: Arc<RuntimeInner>,
    id: i64,
    quota_wait: Duration,
}

impl RuntimePermit {
    /// Corrige la réservation à la hausse avec l'usage réel communiqué.
    fn finish(&self, usage: Option<TokenUsage>) {
        let Some(actual_tokens) = usage.and_then(|usage| usage.total_tokens) else {
            return;
        };
        let Ok(guard) = self.inner.connection.lock() else {
            return;
        };
        let Some(connection) = guard.as_ref() else {
            return;
        };
        // Ne jamais sous-compter une estimation déjà réservée.
        let result = connection.execute(
            "UPDATE ai_runtime_reservations SET tokens = MAX(tokens, ?2) WHERE id = ?1",
            params![self.id, i64::try_from(actual_tokens).unwrap_or(i64::MAX)],
        );
        if let Err(error) = result {
            tracing::warn!(%error, "mise à jour de la réservation IA impossible");
        }
    }
}

impl Drop for RuntimePermit {
    fn drop(&mut self) {
        if let Ok(guard) = self.inner.connection.lock()
            && let Some(connection) = guard.as_ref()
        {
            let result = connection.execute(
                "UPDATE ai_runtime_reservations SET active = 0 WHERE id = ?1",
                params![self.id],
            );
            if let Err(error) = result {
                tracing::warn!(%error, "libération de la réservation IA impossible");
            }
        }
        self.inner.changed.notify_all();
    }
}

/// Décorateur qui réserve les quotas et une place de concurrence par tentative
/// HTTP, puis rapporte la tentative à l'observateur.
pub struct QuotaManagedProvider<'a> {
    inner: &'a dyn LlmProvider,
    profile_id: String,
    config: ProviderRuntimeConfig,
    token_budget_ratios: ProviderTokenBudgetRatios,
    manager: ProviderRuntimeManager,
    cooldown_mode: CooldownMode,
}

impl<'a> QuotaManagedProvider<'a> {
    pub fn new(
        inner: &'a dyn LlmProvider,
        profile_id: impl Into<String>,
        config: ProviderRuntimeConfig,
        manager: ProviderRuntimeManager,
    ) -> Result<Self, LlmError> {
        Self::new_with_token_budget_ratios(
            inner,
            profile_id,
            config,
            ProviderTokenBudgetRatios::default(),
            manager,
        )
    }

    /// Construit une limite TPM utilisant l'estimateur du profil fournisseur actif.
    pub fn new_with_token_budget_ratios(
        inner: &'a dyn LlmProvider,
        profile_id: impl Into<String>,
        config: ProviderRuntimeConfig,
        token_budget_ratios: ProviderTokenBudgetRatios,
        manager: ProviderRuntimeManager,
    ) -> Result<Self, LlmError> {
        config.validate().map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
        token_budget_ratios
            .validate()
            .map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
        Ok(Self {
            inner,
            profile_id: profile_id.into(),
            config,
            token_budget_ratios,
            manager,
            cooldown_mode: CooldownMode::Fail,
        })
    }

    /// Choisit d'attendre ou d'échouer pendant un cooldown actif.
    #[must_use]
    pub fn with_cooldown_mode(mut self, mode: CooldownMode) -> Self {
        self.cooldown_mode = mode;
        self
    }
}

impl LlmProvider for QuotaManagedProvider<'_> {
    fn id(&self) -> &'static str {
        self.inner.id()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.inner.capabilities()
    }

    fn structured_output_mode(&self) -> Option<crate::ProviderStructuredOutputMode> {
        self.inner.structured_output_mode()
    }

    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        self.generate_structured_observed(request, &NoopCallObserver)
    }

    fn generate_structured_observed(
        &self,
        request: &StructuredRequest,
        observer: &dyn AiCallObserver,
    ) -> Result<StructuredResponse, LlmError> {
        request.validate()?;
        let estimated_input_tokens = estimate_input_tokens(request, &self.token_budget_ratios);
        let estimated_tokens = estimate_request_tokens(request, &self.token_budget_ratios);
        let permit = self.manager.acquire(
            &self.profile_id,
            &self.config,
            estimated_tokens,
            self.cooldown_mode,
            observer,
        )?;
        let started = Instant::now();
        let result = self.inner.generate_structured_observed(request, observer);
        let duration = started.elapsed();
        if let Ok(response) = &result {
            permit.finish(response.usage);
        }
        observer.attempt_finished(&AttemptReport {
            profile_id: self.profile_id.clone(),
            provider_kind: self.inner.id(),
            model: request.model.clone(),
            estimated_input_tokens,
            reserved_output_tokens: u64::from(request.max_output_tokens),
            usage: result.as_ref().ok().and_then(|response| response.usage),
            duration,
            quota_wait: permit.quota_wait,
            failure_code: result.as_ref().err().map(LlmError::safe_failure_code),
            finish_reason: result.as_ref().ok().and_then(|response| response.finish_reason.clone()),
        });
        drop(permit);
        result
    }

    fn validate_response(
        &self,
        response: &StructuredResponse,
        requested_model: &str,
    ) -> Result<(), LlmError> {
        self.inner.validate_response(response, requested_model)
    }

    fn retry_stats(&self) -> RetryStats {
        self.inner.retry_stats()
    }

    fn provider_profiles_used(&self) -> Vec<String> {
        self.inner.provider_profiles_used()
    }

    fn routing_signature(&self) -> Option<String> {
        self.inner.routing_signature()
    }
}

/// Décorateur complet pour un profil sans chaîne fallback : quotas par tentative,
/// retry par profil et cooldown après épuisement des retries. Sans route
/// alternative, un cooldown actif est attendu plutôt que transformé en échec.
pub struct ManagedProvider<'a> {
    inner: &'a dyn LlmProvider,
    profile_id: String,
    runtime: ProviderRuntimeConfig,
    retry_policy: RetryPolicy,
    token_budget_ratios: ProviderTokenBudgetRatios,
    manager: ProviderRuntimeManager,
    stats: Mutex<RetryStats>,
    used: Mutex<bool>,
}

impl<'a> ManagedProvider<'a> {
    pub fn new(
        inner: &'a dyn LlmProvider,
        profile_id: impl Into<String>,
        runtime: ProviderRuntimeConfig,
        retry_policy: RetryPolicy,
        manager: ProviderRuntimeManager,
    ) -> Result<Self, LlmError> {
        Self::new_with_token_budget_ratios(
            inner,
            profile_id,
            runtime,
            retry_policy,
            ProviderTokenBudgetRatios::default(),
            manager,
        )
    }

    /// Construit le décorateur avec les ratios propres au profil actif.
    pub fn new_with_token_budget_ratios(
        inner: &'a dyn LlmProvider,
        profile_id: impl Into<String>,
        runtime: ProviderRuntimeConfig,
        retry_policy: RetryPolicy,
        token_budget_ratios: ProviderTokenBudgetRatios,
        manager: ProviderRuntimeManager,
    ) -> Result<Self, LlmError> {
        runtime.validate().map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
        retry_policy.validate().map_err(LlmError::InvalidRequest)?;
        token_budget_ratios
            .validate()
            .map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
        Ok(Self {
            inner,
            profile_id: profile_id.into(),
            runtime,
            retry_policy,
            token_budget_ratios,
            manager,
            stats: Mutex::new(RetryStats::default()),
            used: Mutex::new(false),
        })
    }
}

impl LlmProvider for ManagedProvider<'_> {
    fn id(&self) -> &'static str {
        self.inner.id()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.inner.capabilities()
    }

    fn structured_output_mode(&self) -> Option<crate::ProviderStructuredOutputMode> {
        self.inner.structured_output_mode()
    }

    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        self.generate_structured_observed(request, &NoopCallObserver)
    }

    fn generate_structured_observed(
        &self,
        request: &StructuredRequest,
        observer: &dyn AiCallObserver,
    ) -> Result<StructuredResponse, LlmError> {
        let limited = QuotaManagedProvider::new_with_token_budget_ratios(
            self.inner,
            self.profile_id.clone(),
            self.runtime.clone(),
            self.token_budget_ratios.clone(),
            self.manager.clone(),
        )?
        .with_cooldown_mode(CooldownMode::Wait);
        let retrying = RetryingProvider::new(&limited, self.retry_policy)?;
        let result = retrying.generate_structured_observed(request, observer);
        let retry_stats = retrying.stats();
        if let Ok(mut stats) = self.stats.lock() {
            stats.attempts = stats.attempts.saturating_add(retry_stats.attempts);
            stats.retries = stats.retries.saturating_add(retry_stats.retries);
        }
        match &result {
            Ok(_) => {
                self.manager.record_success(&self.profile_id, &self.runtime);
                if let Ok(mut used) = self.used.lock() {
                    *used = true;
                }
            }
            Err(error) => self.manager.record_failure(&self.profile_id, &self.runtime, error),
        }
        result
    }

    fn validate_response(
        &self,
        response: &StructuredResponse,
        requested_model: &str,
    ) -> Result<(), LlmError> {
        self.inner.validate_response(response, requested_model)
    }

    fn manages_retry_policy(&self) -> bool {
        true
    }

    fn retry_stats(&self) -> RetryStats {
        self.stats.lock().map_or_else(|_| RetryStats::default(), |stats| *stats)
    }

    fn provider_profiles_used(&self) -> Vec<String> {
        if self.used.lock().is_ok_and(|used| *used) {
            vec![self.profile_id.clone()]
        } else {
            Vec::new()
        }
    }

    fn routing_signature(&self) -> Option<String> {
        self.inner.routing_signature()
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::VecDeque,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        thread,
        time::Duration,
    };

    use rusqlite::params;

    use super::{
        CooldownMode, DAY_MS, ManagedProvider, ProviderRuntimeManager, QuotaDay,
        QuotaManagedProvider, WindowRecord, estimate_request_tokens, now_ms, window_wait,
    };
    use crate::{
        AiCallObserver, AttemptReport, LlmError, LlmProvider, ProviderCapabilities,
        ProviderRuntimeConfig, ProviderTokenBudgetRatios, QuotaKind, QuotaWaitNotice, RetryPolicy,
        StructuredRequest, StructuredResponse, TokenUsage,
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    struct ScriptedProvider {
        outcomes: Mutex<VecDeque<Result<StructuredResponse, LlmError>>>,
        calls: AtomicUsize,
        active: AtomicUsize,
        max_active: AtomicUsize,
    }

    impl ScriptedProvider {
        fn new(outcomes: impl IntoIterator<Item = Result<StructuredResponse, LlmError>>) -> Self {
            Self {
                outcomes: Mutex::new(outcomes.into_iter().collect()),
                calls: AtomicUsize::new(0),
                active: AtomicUsize::new(0),
                max_active: AtomicUsize::new(0),
            }
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::Relaxed)
        }
    }

    impl LlmProvider for ScriptedProvider {
        fn id(&self) -> &'static str {
            "openai-compatible"
        }
        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                structured_json: true,
                json_schema: false,
                streaming: false,
                max_context_tokens: Some(32_768),
            }
        }
        fn generate_structured(
            &self,
            _request: &StructuredRequest,
        ) -> Result<StructuredResponse, LlmError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_active.fetch_max(active, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(20));
            self.active.fetch_sub(1, Ordering::SeqCst);
            self.outcomes
                .lock()
                .map_err(|_| LlmError::Provider("test lock".to_owned()))?
                .pop_front()
                .unwrap_or_else(|| Err(LlmError::Transport("script exhausted".to_owned())))
        }
    }

    #[derive(Default)]
    struct RecordingObserver {
        waits: Mutex<Vec<QuotaWaitNotice>>,
        attempts: Mutex<Vec<AttemptReport>>,
        cancel_on_wait: bool,
        cancelled: std::sync::atomic::AtomicBool,
    }

    impl AiCallObserver for RecordingObserver {
        fn is_cancelled(&self) -> bool {
            self.cancelled.load(Ordering::SeqCst)
        }
        fn quota_wait(&self, notice: &QuotaWaitNotice) {
            if let Ok(mut waits) = self.waits.lock() {
                waits.push(notice.clone());
            }
            if self.cancel_on_wait {
                self.cancelled.store(true, Ordering::SeqCst);
            }
        }
        fn attempt_finished(&self, report: &AttemptReport) {
            if let Ok(mut attempts) = self.attempts.lock() {
                attempts.push(report.clone());
            }
        }
    }

    fn request() -> StructuredRequest {
        StructuredRequest {
            model: "test-model".to_owned(),
            prompt_version: "test-v1".to_owned(),
            system_prompt: "instructions".to_owned(),
            user_prompt: "course text".to_owned(),
            response_schema: serde_json::json!({"type":"object"}),
            temperature: 0.1,
            max_output_tokens: 128,
        }
    }

    fn response() -> StructuredResponse {
        StructuredResponse {
            provider_id: "openai-compatible".to_owned(),
            provider_profile_id: None,
            model: "test-model".to_owned(),
            output_text: "{\"ok\":true}".to_owned(),
            raw_response: None,
            usage: Some(TokenUsage {
                input_tokens: Some(4),
                output_tokens: Some(3),
                total_tokens: Some(7),
                reasoning_tokens: None,
            }),
            finish_reason: None,
        }
    }

    fn reservation_count(
        manager: &ProviderRuntimeManager,
        key: &str,
    ) -> Result<i64, Box<dyn std::error::Error>> {
        let guard = manager.lock()?;
        let connection = guard.as_ref().ok_or("connexion absente")?;
        Ok(connection.query_row(
            "SELECT COUNT(*) FROM ai_runtime_reservations WHERE quota_key = ?1",
            params![key],
            |row| row.get(0),
        )?)
    }

    #[test]
    fn estimates_prompt_schema_and_reserved_output_tokens() {
        let estimate = estimate_request_tokens(&request(), &ProviderTokenBudgetRatios::default());
        assert!(estimate >= 128);
        assert!(estimate < 512);
    }

    #[test]
    fn runtime_tpm_estimation_uses_the_active_profile_token_ratio() {
        let request = request();
        let default_ratios = ProviderTokenBudgetRatios::default();
        let mut denser_ratio = default_ratios.clone();
        denser_ratio.tokens_per_byte_numerator =
            denser_ratio.tokens_per_byte_denominator.saturating_mul(2);
        denser_ratio.tokens_per_byte_denominator = default_ratios.tokens_per_byte_denominator;

        let default_estimate = estimate_request_tokens(&request, &default_ratios);
        let denser_estimate = estimate_request_tokens(&request, &denser_ratio);
        assert!(denser_estimate > default_estimate);
    }

    #[test]
    fn rpm_window_waits_until_the_oldest_request_expires() {
        let now = 1_000_000;
        let records = [WindowRecord { started_at_ms: now - 30_000, tokens: 10 }];
        let wait = window_wait(&records, now, 60_000, Some(1), None, 1);
        assert_eq!(wait, Some(Duration::from_secs(30)));
    }

    #[test]
    fn tpm_window_releases_only_the_oldest_records_needed() {
        let now = 1_000_000;
        let records = [
            WindowRecord { started_at_ms: now - 50_000, tokens: 40 },
            WindowRecord { started_at_ms: now - 10_000, tokens: 40 },
        ];
        let wait = window_wait(&records, now, 60_000, None, Some(100), 50);
        assert_eq!(wait, Some(Duration::from_secs(10)));
    }

    #[test]
    fn day_window_counts_requests_older_than_a_minute() {
        let now = 10 * DAY_MS;
        let records = [
            WindowRecord { started_at_ms: now - 3_600_000, tokens: 1 },
            WindowRecord { started_at_ms: now - 2 * DAY_MS, tokens: 1 },
        ];
        assert_eq!(window_wait(&records, now, 60_000, Some(1), None, 1), None);
        assert_eq!(
            window_wait(&records, now, DAY_MS, Some(1), None, 1),
            Some(Duration::from_millis(u64::try_from(DAY_MS - 3_600_000).unwrap_or(0)))
        );
    }

    #[test]
    fn rejects_a_single_request_larger_than_the_tpm_quota() -> TestResult {
        let provider = ScriptedProvider::new([Ok(response())]);
        let config = ProviderRuntimeConfig {
            max_tokens_per_minute: Some(1),
            ..ProviderRuntimeConfig::default()
        };
        let limited = QuotaManagedProvider::new(
            &provider,
            "profile-tpm",
            config,
            ProviderRuntimeManager::new(),
        )?;
        assert!(matches!(
            limited.generate_structured(&request()),
            Err(LlmError::ProviderQuotaExceeded { quota: "TPM", .. })
        ));
        assert_eq!(provider.calls(), 0);
        Ok(())
    }

    #[test]
    fn authentication_failures_do_not_put_a_profile_in_cooldown() {
        let manager = ProviderRuntimeManager::new();
        let config = ProviderRuntimeConfig::default();
        for status in [401, 403] {
            manager.record_failure(
                "profile-auth",
                &config,
                &LlmError::ProviderHttpStatus { status, retry_after: None, message: String::new() },
            );
        }
        assert_eq!(manager.cooldown_remaining("profile-auth"), None);
    }

    #[test]
    fn cooldown_blocks_a_profile_and_survives_a_reopen() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("runtime.sqlite3");
        let config = ProviderRuntimeConfig::default();
        ProviderRuntimeManager::open(&path)?.record_failure(
            "profile-cooldown",
            &config,
            &LlmError::ProviderHttpStatus {
                status: 503,
                retry_after: None,
                message: "private body".to_owned(),
            },
        );
        let reopened = ProviderRuntimeManager::open(&path)?;
        assert!(reopened.cooldown_remaining("profile-cooldown").is_some());
        let provider = ScriptedProvider::new([Ok(response())]);
        let limited = QuotaManagedProvider::new(
            &provider,
            "profile-cooldown",
            config.clone(),
            reopened.clone(),
        )?;
        assert!(matches!(
            limited.generate_structured(&request()),
            Err(LlmError::ProviderCoolingDown { .. })
        ));
        assert_eq!(provider.calls(), 0);
        reopened.record_success("profile-cooldown", &config);
        assert!(reopened.cooldown_remaining("profile-cooldown").is_none());
        Ok(())
    }

    #[test]
    fn cooldowns_are_listed_and_cleared_without_touching_quotas() -> TestResult {
        let directory = tempfile::tempdir()?;
        let manager = ProviderRuntimeManager::open(&directory.path().join("runtime.sqlite3"))?;
        let config = ProviderRuntimeConfig::default();
        let overloaded =
            LlmError::ProviderHttpStatus { status: 503, retry_after: None, message: String::new() };
        manager.record_failure("profile-a", &config, &overloaded);
        manager.record_failure("profile-a", &config, &overloaded);
        manager.record_failure("profile-b", &config, &overloaded);
        let active = manager.active_cooldowns()?;
        assert_eq!(active.len(), 2);
        assert_eq!(active[0].quota_key, "profile-a");
        assert_eq!(active[0].consecutive_failures, 2);
        assert!(active[0].remaining_ms > active[1].remaining_ms);
        assert_eq!(manager.clear_cooldowns(Some("profile-a"))?, 1);
        assert!(manager.cooldown_remaining("profile-a").is_none());
        assert!(manager.cooldown_remaining("profile-b").is_some());
        assert_eq!(manager.clear_cooldowns(None)?, 1);
        assert!(manager.active_cooldowns()?.is_empty());
        Ok(())
    }

    #[test]
    fn a_short_cooldown_is_awaited_when_the_mode_allows_it() -> TestResult {
        let directory = tempfile::tempdir()?;
        let manager = ProviderRuntimeManager::open(&directory.path().join("runtime.sqlite3"))?;
        let config = ProviderRuntimeConfig {
            cooldown_base_seconds: 1,
            cooldown_max_seconds: 1,
            ..ProviderRuntimeConfig::default()
        };
        let overloaded =
            LlmError::ProviderHttpStatus { status: 503, retry_after: None, message: String::new() };
        manager.record_failure("profile-short", &config, &overloaded);

        let provider = ScriptedProvider::new([Ok(response())]);
        let too_short = QuotaManagedProvider::new(
            &provider,
            "profile-short",
            config.clone(),
            manager.clone(),
        )?
        .with_cooldown_mode(CooldownMode::WaitUpTo(Duration::from_millis(10)));
        assert!(matches!(
            too_short.generate_structured(&request()),
            Err(LlmError::ProviderCoolingDown { .. })
        ));
        assert_eq!(provider.calls(), 0);

        let patient =
            QuotaManagedProvider::new(&provider, "profile-short", config, manager.clone())?
                .with_cooldown_mode(CooldownMode::WaitUpTo(Duration::from_secs(5)));
        patient.generate_structured(&request())?;
        assert_eq!(provider.calls(), 1);
        Ok(())
    }

    #[test]
    fn calendar_quota_day_resets_at_the_provider_midnight() -> TestResult {
        use chrono::TimeZone;
        let zone = chrono_tz::America::Los_Angeles;
        let at = |day: u32, hour: u32, minute: u32| {
            zone.with_ymd_and_hms(2026, 12, day, hour, minute, 0)
                .single()
                .map(|instant| instant.timestamp_millis())
                .ok_or("date ambiguë")
        };
        // 20 requêtes la veille au soir (heure du Pacifique), aucune aujourd'hui.
        let yesterday = (0..20)
            .map(|index| Ok(WindowRecord { started_at_ms: at(10, 22, index)?, tokens: 1 }))
            .collect::<Result<Vec<_>, &str>>()?;
        let now = at(11, 0, 30)?;
        let calendar = QuotaDay::at(now, pacific(None));
        assert_eq!(calendar.start_ms, at(11, 0, 0)?);
        assert!(calendar.wait(&yesterday, now, Some(20), None, 1).is_none(), "nouvelle journée");
        // Sans fuseau, la fenêtre glissante de 24 h compte encore la veille.
        let rolling = QuotaDay::at(now, None);
        assert!(rolling.wait(&yesterday, now, Some(20), None, 1).is_some());
        // Journée épuisée : l'attente court jusqu'au prochain minuit du fuseau.
        let today = (0..20)
            .map(|index| Ok(WindowRecord { started_at_ms: at(11, 1, index)?, tokens: 1 }))
            .collect::<Result<Vec<_>, &str>>()?;
        let later = at(11, 9, 0)?;
        let wait = QuotaDay::at(later, pacific(None))
            .wait(&today, later, Some(20), None, 1)
            .ok_or("journée épuisée")?;
        assert_eq!(wait, Duration::from_secs(15 * 3_600));
        // Remise à zéro à 07:30 : à 07:00 on est encore dans la journée de la
        // veille (commencée la veille à 07:30), à 08:00 dans la nouvelle.
        let morning = pacific(Some("07:30"));
        let before = QuotaDay::at(at(11, 7, 0)?, morning);
        assert_eq!((before.start_ms, before.end_ms), (at(10, 7, 30)?, Some(at(11, 7, 30)?)));
        let after = QuotaDay::at(at(11, 8, 0)?, morning);
        assert_eq!((after.start_ms, after.end_ms), (at(11, 7, 30)?, Some(at(12, 7, 30)?)));
        Ok(())
    }

    fn pacific(time: Option<&str>) -> Option<(chrono_tz::Tz, chrono::NaiveTime)> {
        ProviderRuntimeConfig {
            daily_reset_timezone: Some("America/Los_Angeles".to_owned()),
            daily_reset_time: time.map(str::to_owned),
            ..ProviderRuntimeConfig::default()
        }
        .daily_reset()
    }

    #[test]
    fn daily_reset_settings_are_validated() {
        let config = |zone: Option<&str>, time: Option<&str>| ProviderRuntimeConfig {
            daily_reset_timezone: zone.map(str::to_owned),
            daily_reset_time: time.map(str::to_owned),
            ..ProviderRuntimeConfig::default()
        };
        assert!(config(Some("Europe/Paris"), Some("07:30")).validate().is_ok());
        assert!(config(Some("UTC"), None).validate().is_ok());
        assert!(config(Some("Mars/Olympus"), None).validate().is_err(), "fuseau inconnu");
        assert!(config(Some("UTC"), Some("25:00")).validate().is_err(), "heure invalide");
        assert!(config(None, Some("07:30")).validate().is_err(), "heure sans fuseau");
        assert!(config(None, None).daily_reset().is_none(), "sans réglage : 24 h glissantes");
    }

    #[test]
    fn reservations_are_shared_between_managers_and_quota_groups() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("runtime.sqlite3");
        let config = ProviderRuntimeConfig {
            max_requests_per_day: Some(1),
            max_quota_wait_seconds: Some(1),
            quota_group: Some("gemini-account".to_owned()),
            ..ProviderRuntimeConfig::default()
        };
        // Premier processus / Vault : profil A consomme l'unique requête du jour.
        let first_provider = ScriptedProvider::new([Ok(response())]);
        let first = QuotaManagedProvider::new(
            &first_provider,
            "profile-a",
            config.clone(),
            ProviderRuntimeManager::open(&path)?,
        )?;
        first.generate_structured(&request())?;

        // Second gestionnaire indépendant, autre profil du même compte.
        let second_provider = ScriptedProvider::new([Ok(response())]);
        let observer = RecordingObserver::default();
        let second = QuotaManagedProvider::new(
            &second_provider,
            "profile-b",
            config,
            ProviderRuntimeManager::open(&path)?,
        )?;
        let result = second.generate_structured_observed(&request(), &observer);
        assert!(matches!(
            result,
            Err(LlmError::ProviderQuotaWaitExceeded { quota: "requests_per_day", .. })
        ));
        assert_eq!(second_provider.calls(), 0);
        Ok(())
    }

    #[test]
    fn quota_waits_are_observable_and_cancellable() -> TestResult {
        let manager = ProviderRuntimeManager::new();
        let config = ProviderRuntimeConfig {
            max_requests_per_minute: Some(1),
            ..ProviderRuntimeConfig::default()
        };
        let provider = ScriptedProvider::new([Ok(response()), Ok(response())]);
        let limited = QuotaManagedProvider::new(&provider, "profile-wait", config, manager)?;
        let observer = RecordingObserver { cancel_on_wait: true, ..RecordingObserver::default() };
        limited.generate_structured_observed(&request(), &observer)?;
        let second = limited.generate_structured_observed(&request(), &observer);
        assert!(matches!(second, Err(LlmError::Cancelled)));
        assert_eq!(provider.calls(), 1);
        let waits = observer.waits.lock().map_err(|_| "mutex")?.clone();
        assert_eq!(waits.len(), 1);
        assert_eq!(waits[0].quota, QuotaKind::RequestsPerMinute);
        assert!(waits[0].wait.is_some_and(|wait| wait > Duration::from_secs(50)));
        let attempts = observer.attempts.lock().map_err(|_| "mutex")?.clone();
        assert_eq!(attempts.len(), 1, "seule la tentative réellement envoyée est rapportée");
        assert_eq!(attempts[0].profile_id, "profile-wait");
        assert_eq!(attempts[0].failure_code, None);
        Ok(())
    }

    #[test]
    fn expired_leases_release_concurrency_after_a_crash() -> TestResult {
        let manager = ProviderRuntimeManager::new();
        {
            let guard = manager.lock()?;
            let connection = guard.as_ref().ok_or("connexion absente")?;
            // Réservation laissée active par un processus disparu, bail expiré.
            connection.execute(
                "INSERT INTO ai_runtime_reservations(quota_key, started_at_ms, tokens, active, lease_expires_at_ms)
                 VALUES ('profile-crash', ?1, 1, 1, ?2)",
                params![now_ms() - 2 * 60_000, now_ms() - 1],
            )?;
        }
        let provider = ScriptedProvider::new([Ok(response())]);
        let limited = QuotaManagedProvider::new(
            &provider,
            "profile-crash",
            ProviderRuntimeConfig {
                max_concurrent_requests: 1,
                max_quota_wait_seconds: Some(1),
                ..ProviderRuntimeConfig::default()
            },
            manager.clone(),
        )?;
        limited.generate_structured(&request())?;
        assert_eq!(provider.calls(), 1);
        assert_eq!(reservation_count(&manager, "profile-crash")?, 2);
        Ok(())
    }

    #[test]
    fn concurrency_limit_serializes_calls_for_one_profile() -> TestResult {
        let provider = Arc::new(ScriptedProvider::new([Ok(response()), Ok(response())]));
        let manager = ProviderRuntimeManager::new();
        // Une attente de concurrence courte ne doit pas être refusée d'avance :
        // sa durée est inconnue, le moteur attend réellement la place.
        let config = ProviderRuntimeConfig {
            max_concurrent_requests: 1,
            max_quota_wait_seconds: Some(1),
            ..ProviderRuntimeConfig::default()
        };
        let mut threads = Vec::new();
        for _ in 0..2 {
            let provider = Arc::clone(&provider);
            let manager = manager.clone();
            let config = config.clone();
            threads.push(thread::spawn(move || -> Result<(), LlmError> {
                let limited = QuotaManagedProvider::new(
                    provider.as_ref(),
                    "profile-concurrency",
                    config,
                    manager,
                )?;
                limited.generate_structured(&request()).map(|_| ())
            }));
        }
        for handle in threads {
            handle.join().map_err(|_| "thread")??;
        }
        assert_eq!(provider.max_active.load(Ordering::SeqCst), 1);
        assert_eq!(provider.calls(), 2);
        Ok(())
    }

    const CHILD_MODE_ENV: &str = "NEMO_AI_RUNTIME_CHILD_MODE";
    const CHILD_DB_ENV: &str = "NEMO_AI_RUNTIME_CHILD_DB";
    const CHILD_GO_ENV: &str = "NEMO_AI_RUNTIME_CHILD_GO";
    const CHILD_TEST: &str = "runtime::tests::multi_process_child_entrypoint";

    /// Point d'entrée des processus enfants : sans variable d'environnement, ce
    /// test ne fait rien. Les tests multi-processus relancent le binaire de test
    /// courant sur ce seul test pour obtenir de vrais processus concurrents qui
    /// partagent le même registre SQLite.
    #[test]
    fn multi_process_child_entrypoint() -> TestResult {
        let (Ok(mode), Ok(database), Ok(go)) = (
            std::env::var(CHILD_MODE_ENV),
            std::env::var(CHILD_DB_ENV),
            std::env::var(CHILD_GO_ENV),
        ) else {
            return Ok(());
        };
        // Barrière de départ : tous les enfants démarrent ensemble.
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !std::path::Path::new(&go).exists() {
            if std::time::Instant::now() > deadline {
                return Err("barrière de départ jamais levée".into());
            }
            thread::sleep(Duration::from_millis(5));
        }
        let manager = ProviderRuntimeManager::open(std::path::Path::new(&database))?;
        let outcome = match mode.as_str() {
            "rpm" => {
                let provider = ScriptedProvider::new([Ok(response())]);
                let config = ProviderRuntimeConfig {
                    max_requests_per_minute: Some(3),
                    max_concurrent_requests: 16,
                    max_quota_wait_seconds: Some(1),
                    ..ProviderRuntimeConfig::default()
                };
                let limited = QuotaManagedProvider::new(&provider, "profile-mp", config, manager)?;
                match limited.generate_structured(&request()) {
                    Ok(_) => "GRANTED".to_owned(),
                    Err(LlmError::ProviderQuotaWaitExceeded { quota: "rpm", .. }) => {
                        "DENIED".to_owned()
                    }
                    Err(error) => format!("ERROR {error}"),
                }
            }
            "concurrency" => {
                let provider = SlowProvider;
                let config = ProviderRuntimeConfig {
                    max_concurrent_requests: 1,
                    ..ProviderRuntimeConfig::default()
                };
                let limited =
                    QuotaManagedProvider::new(&provider, "profile-mp-conc", config, manager)?;
                let started = now_ms();
                limited.generate_structured(&request())?;
                // L'horodatage de début est pris dans le fournisseur (permis acquis).
                format!("WINDOW {} {}", started, now_ms())
            }
            "cooldown" => {
                let provider = ScriptedProvider::new([Ok(response())]);
                let limited = QuotaManagedProvider::new(
                    &provider,
                    "profile-mp-cool",
                    ProviderRuntimeConfig::default(),
                    manager,
                )?
                .with_cooldown_mode(CooldownMode::Fail);
                match limited.generate_structured(&request()) {
                    Err(LlmError::ProviderCoolingDown { .. }) if provider.calls() == 0 => {
                        "COOLING".to_owned()
                    }
                    Ok(_) => "CALLED".to_owned(),
                    Err(error) => format!("ERROR {error}"),
                }
            }
            other => return Err(format!("mode enfant inconnu : {other}").into()),
        };
        report_line(&format!("NEMO-CHILD-RESULT {outcome}"))?;
        Ok(())
    }

    /// Fichier de compte rendu d'un processus enfant (pas d'écriture terminal).
    fn report_path(database: &std::path::Path, pid: u32) -> std::path::PathBuf {
        database.with_extension(format!("{pid}.out"))
    }

    fn report_line(line: &str) -> std::io::Result<()> {
        use std::io::Write as _;
        let database = std::env::var(CHILD_DB_ENV).map_err(std::io::Error::other)?;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(report_path(std::path::Path::new(&database), std::process::id()))?;
        writeln!(file, "{line}")
    }

    /// Fournisseur lent qui consigne l'intervalle pendant lequel il est actif.
    struct SlowProvider;

    impl LlmProvider for SlowProvider {
        fn id(&self) -> &'static str {
            "openai-compatible"
        }
        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                structured_json: true,
                json_schema: false,
                streaming: false,
                max_context_tokens: Some(32_768),
            }
        }
        fn generate_structured(
            &self,
            _request: &StructuredRequest,
        ) -> Result<StructuredResponse, LlmError> {
            let start = now_ms();
            thread::sleep(Duration::from_millis(150));
            report_line(&format!("NEMO-CHILD-ACTIVE {start} {}", now_ms()))
                .map_err(|error| LlmError::Provider(error.to_string()))?;
            Ok(response())
        }
    }

    /// Lance `count` processus enfants dans `mode`, lève la barrière et
    /// retourne leurs comptes rendus.
    fn run_children(
        mode: &str,
        database: &std::path::Path,
        count: usize,
    ) -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let executable = std::env::current_exe()?;
        let go = database.with_extension("go");
        let mut children = Vec::new();
        for _ in 0..count {
            children.push(
                std::process::Command::new(&executable)
                    .args(["--exact", CHILD_TEST, "--nocapture", "--test-threads=1"])
                    .env(CHILD_MODE_ENV, mode)
                    .env(CHILD_DB_ENV, database)
                    .env(CHILD_GO_ENV, &go)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::piped())
                    .spawn()?,
            );
        }
        std::fs::write(&go, b"go")?;
        let mut outputs = Vec::new();
        for child in children {
            let pid = child.id();
            let output = child.wait_with_output()?;
            if !output.status.success() {
                return Err(format!(
                    "processus enfant en échec : {}",
                    String::from_utf8_lossy(&output.stderr)
                )
                .into());
            }
            outputs.push(std::fs::read_to_string(report_path(database, pid))?);
        }
        std::fs::remove_file(&go)?;
        Ok(outputs)
    }

    fn child_results(outputs: &[String]) -> Vec<String> {
        outputs
            .iter()
            .flat_map(|output| output.lines())
            .filter_map(|line| {
                line.split_once("NEMO-CHILD-RESULT ").map(|(_, rest)| rest.to_owned())
            })
            .collect()
    }

    #[test]
    fn rpm_limit_is_enforced_across_real_processes() -> TestResult {
        let directory = tempfile::tempdir()?;
        let database = directory.path().join("runtime.sqlite3");
        // Crée le schéma avant le départ pour mesurer uniquement la concurrence.
        drop(ProviderRuntimeManager::open(&database)?);
        let outputs = run_children("rpm", &database, 8)?;
        let results = child_results(&outputs);
        assert_eq!(results.len(), 8, "chaque enfant doit rapporter un résultat : {outputs:?}");
        let granted = results.iter().filter(|result| *result == "GRANTED").count();
        let denied = results.iter().filter(|result| *result == "DENIED").count();
        assert_eq!((granted, denied), (3, 5), "résultats : {results:?}");
        let manager = ProviderRuntimeManager::open(&database)?;
        assert_eq!(reservation_count(&manager, "profile-mp")?, 3);
        Ok(())
    }

    #[test]
    fn concurrency_limit_is_enforced_across_real_processes() -> TestResult {
        let directory = tempfile::tempdir()?;
        let database = directory.path().join("runtime.sqlite3");
        drop(ProviderRuntimeManager::open(&database)?);
        let outputs = run_children("concurrency", &database, 4)?;
        let mut windows = outputs
            .iter()
            .flat_map(|output| output.lines())
            .filter_map(|line| line.split_once("NEMO-CHILD-ACTIVE ").map(|(_, rest)| rest))
            .map(|rest| -> Result<(i64, i64), Box<dyn std::error::Error>> {
                let (start, end) = rest.split_once(' ').ok_or("intervalle illisible")?;
                Ok((start.parse()?, end.parse()?))
            })
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(windows.len(), 4, "sorties : {outputs:?}");
        windows.sort_unstable();
        for pair in windows.windows(2) {
            assert!(
                pair[1].0 >= pair[0].1,
                "deux processus ont appelé le fournisseur en même temps : {windows:?}"
            );
        }
        let manager = ProviderRuntimeManager::open(&database)?;
        let guard = manager.lock()?;
        let connection = guard.as_ref().ok_or("connexion absente")?;
        let active: i64 = connection.query_row(
            "SELECT COUNT(*) FROM ai_runtime_reservations WHERE active = 1",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(active, 0, "aucune réservation ne doit rester active");
        Ok(())
    }

    #[test]
    fn cooldown_recorded_by_one_process_blocks_another() -> TestResult {
        let directory = tempfile::tempdir()?;
        let database = directory.path().join("runtime.sqlite3");
        let manager = ProviderRuntimeManager::open(&database)?;
        manager.record_failure(
            "profile-mp-cool",
            &ProviderRuntimeConfig::default(),
            &LlmError::ProviderHttpStatus {
                status: 429,
                retry_after: Some(Duration::from_secs(120)),
                message: "rate limited".to_owned(),
            },
        );
        assert!(manager.cooldown_remaining("profile-mp-cool").is_some());
        drop(manager);
        let outputs = run_children("cooldown", &database, 2)?;
        assert_eq!(child_results(&outputs), ["COOLING", "COOLING"], "sorties : {outputs:?}");
        Ok(())
    }

    #[test]
    fn managed_provider_applies_retry_and_reports_stats() -> TestResult {
        let provider = ScriptedProvider::new([
            Err(LlmError::ProviderHttpStatus {
                status: 503,
                retry_after: None,
                message: "busy".to_owned(),
            }),
            Ok(response()),
        ]);
        let managed = ManagedProvider::new(
            &provider,
            "profile-retry",
            ProviderRuntimeConfig::default(),
            RetryPolicy {
                max_attempts: 2,
                base_delay_ms: 1,
                max_delay_ms: 1,
                jitter_percent: 0,
                ..RetryPolicy::default()
            },
            ProviderRuntimeManager::new(),
        )?;
        let observer = RecordingObserver::default();
        assert!(managed.generate_structured_observed(&request(), &observer).is_ok());
        assert_eq!(managed.retry_stats().attempts, 2);
        assert_eq!(managed.retry_stats().retries, 1);
        assert_eq!(managed.provider_profiles_used(), vec!["profile-retry".to_owned()]);
        let attempts = observer.attempts.lock().map_err(|_| "mutex")?.clone();
        assert_eq!(attempts.len(), 2, "chaque tentative HTTP est rapportée séparément");
        assert_eq!(attempts[0].failure_code, Some("HTTP 503"));
        assert_eq!(attempts[1].failure_code, None);
        let _ = CooldownMode::Wait;
        Ok(())
    }
}
