//! Registre SQLite du runtime : schéma, réservations, cooldowns et permis de concurrence.
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use fs2::FileExt;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::windows::{QuotaDay, WindowRecord, millis, window_wait};
use crate::{
    AiCallObserver, LlmError, ProviderRuntimeConfig, QuotaKind, QuotaWaitNotice, TokenUsage,
};

pub(super) const MINUTE_MS: i64 = 60_000;

pub(super) const DAY_MS: i64 = 86_400_000;

/// Garde-fou technique : durée après laquelle une réservation active d'un processus
/// disparu libère sa place de concurrence. Elle dépasse le timeout maximal d'un
/// appel ([`crate::MAX_PROVIDER_TIMEOUT_SECONDS`]) d'une marge de 5 minutes, pour
/// qu'aucune réservation d'un appel encore actif n'expire.
pub(super) const RESERVATION_LEASE_MS: i64 = 35 * MINUTE_MS;

/// Intervalle maximal entre deux réévaluations d'une attente (autres processus,
/// annulation).
pub(super) const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Intervalle de réévaluation d'une attente de concurrence. Une place libérée
/// par un autre processus n'est pas signalée : on la redécouvre par sondage.
pub(super) const CONCURRENCY_POLL_INTERVAL: Duration = Duration::from_millis(50);

pub(super) const MAX_COOLDOWN_SECONDS: u64 = 86_400;

/// Âge minimal d'un fichier de propriétaire sans verrou avant de le supprimer :
/// un processus qui vient de créer le sien ne l'a peut-être pas encore verrouillé.
const OWNER_FILE_SWEEP_AGE: Duration = Duration::from_secs(60);

pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
}

pub(super) fn duration_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

pub(super) fn ledger_error(error: rusqlite::Error) -> LlmError {
    ledger_error_at(&error, None)
}

pub(super) fn ledger_error_at(error: &rusqlite::Error, file: Option<&Path>) -> LlmError {
    let explained = nemo_fs::sqlite::explain(error, file, nemo_fs::sqlite::Role::Disposable);
    LlmError::LocalRegistry(explained.message)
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

pub(super) struct RuntimeInner {
    /// `None` uniquement si SQLite n'a pas pu ouvrir une base en mémoire : chaque
    /// appel échoue alors explicitement au lieu de contourner les limites.
    pub(super) connection: Mutex<Option<Connection>>,
    pub(super) changed: Condvar,
    /// Propriétaire des réservations de ce processus (registre persistant
    /// seulement) ; absent, seules les échéances de bail libèrent une place.
    pub(super) owner: Option<RuntimeOwner>,
}

/// Processus propriétaire des réservations d'un registre partagé.
///
/// Le processus garde un verrou exclusif sur `runtime-owners/<id>.lock` pendant
/// toute sa vie ; le système le relâche à sa mort, quelle qu'en soit la cause
/// (arrêt forcé, crash, `SIGKILL`). Une réservation active dont le verrou du
/// propriétaire est libre appartient donc à un processus disparu : sa place de
/// concurrence est rendue tout de suite, sans attendre l'échéance du bail.
pub(super) struct RuntimeOwner {
    pub(super) id: String,
    directory: PathBuf,
    _lock: File,
}

impl RuntimeOwner {
    fn acquire(directory: PathBuf) -> std::io::Result<Self> {
        nemo_fs::create_dir_all_private(&directory)?;
        let id = uuid::Uuid::now_v7().simple().to_string();
        let file =
            nemo_fs::private_create_new().write(true).open(directory.join(format!("{id}.lock")))?;
        file.try_lock_exclusive()?;
        Ok(Self { id, directory, _lock: file })
    }

    /// Indique si le processus `owner` a disparu : son fichier manque, ou son
    /// verrou peut être pris. Un identifiant mal formé n'est jamais touché.
    fn is_gone(&self, owner: &str) -> bool {
        if owner == self.id || !is_owner_id(owner) {
            return false;
        }
        let path = self.directory.join(format!("{owner}.lock"));
        match File::open(&path) {
            Ok(file) => {
                if file.try_lock_exclusive().is_err() {
                    return false;
                }
                drop(file);
                let _ = std::fs::remove_file(&path);
                true
            }
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        }
    }

    /// Supprime les fichiers de propriétaires disparus (un par processus passé).
    fn sweep_stale_files(&self) {
        let Ok(entries) = std::fs::read_dir(&self.directory) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(owner) = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_suffix(".lock"))
            else {
                continue;
            };
            let old_enough = entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age >= OWNER_FILE_SWEEP_AGE);
            if old_enough {
                self.is_gone(owner);
            }
        }
    }
}

fn is_owner_id(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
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
                Self::with_connection(None, None)
            }
        }
    }

    /// Ouvre (ou crée) un registre persistant partagé entre processus.
    pub fn open(path: &Path) -> Result<Self, LlmError> {
        if let Some(parent) = path.parent() {
            nemo_fs::create_dir_all_private(parent).map_err(|error| {
                LlmError::LocalRegistry(format!("dossier du registre runtime IA : {error}"))
            })?;
        }
        let at = |error: rusqlite::Error| ledger_error_at(&error, Some(path));
        nemo_fs::ensure_private_file(path).map_err(|error| {
            LlmError::LocalRegistry(format!("création du registre runtime IA : {error}"))
        })?;
        let connection = Connection::open(path).map_err(at)?;
        connection.busy_timeout(Duration::from_secs(10)).map_err(at)?;
        nemo_fs::sqlite::enable_wal(&connection).map_err(at)?;
        let owners = path.parent().unwrap_or_else(|| Path::new(".")).join("runtime-owners");
        let owner = match RuntimeOwner::acquire(owners) {
            Ok(owner) => {
                owner.sweep_stale_files();
                Some(owner)
            }
            Err(error) => {
                // Sans verrou de processus, les places d'un processus disparu ne se
                // libèrent qu'à l'échéance du bail : c'est le comportement antérieur.
                tracing::warn!(%error, "propriétaire du registre runtime IA indisponible");
                None
            }
        };
        Self::with_schema(connection, owner).map_err(ledger_error)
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
            .map_err(|error| LlmError::LocalRegistry(error.to_string()))?;
        let manager = Self::open(&root.join("ai").join("runtime.sqlite3"))?;
        Ok(GLOBAL.get_or_init(|| manager).clone())
    }

    pub(super) fn from_connection(connection: Connection) -> Result<Self, rusqlite::Error> {
        Self::with_schema(connection, None)
    }

    fn with_schema(
        connection: Connection,
        owner: Option<RuntimeOwner>,
    ) -> Result<Self, rusqlite::Error> {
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
        // Ajout de 0.5.x : processus propriétaire d'une réservation (NULL pour
        // les lignes antérieures, qui ne se libèrent qu'à l'échéance du bail).
        let has_owner = connection
            .prepare(
                "SELECT 1 FROM pragma_table_info('ai_runtime_reservations') WHERE name = 'owner'",
            )?
            .exists([])?;
        if !has_owner {
            // Deux processus peuvent migrer en même temps : la colonne ajoutée par
            // l'autre entre la lecture et l'ajout n'est pas une erreur.
            match connection
                .execute("ALTER TABLE ai_runtime_reservations ADD COLUMN owner TEXT", [])
            {
                Ok(_) => {}
                Err(rusqlite::Error::SqliteFailure(_, Some(message)))
                    if message.contains("duplicate column name") => {}
                Err(error) => return Err(error),
            }
        }
        Ok(Self::with_connection(Some(connection), owner))
    }

    pub(super) fn with_connection(
        connection: Option<Connection>,
        owner: Option<RuntimeOwner>,
    ) -> Self {
        Self {
            inner: Arc::new(RuntimeInner {
                connection: Mutex::new(connection),
                changed: Condvar::new(),
                owner,
            }),
        }
    }

    pub(super) fn lock(&self) -> Result<MutexGuard<'_, Option<Connection>>, LlmError> {
        let guard = self.inner.connection.lock().map_err(|_| {
            LlmError::LocalRegistry("verrou du gestionnaire runtime indisponible".to_owned())
        })?;
        if guard.is_none() {
            return Err(LlmError::LocalRegistry(
                "verrou interne indisponible ; relance la commande".to_owned(),
            ));
        }
        Ok(guard)
    }

    /// Durée de cooldown restante pour un compte (groupe de quotas ou profil).
    /// La fin lue est ramenée au maximum que `config` permet d'écrire, comme le
    /// fait la réservation : une horloge avancée puis corrigée n'allonge pas la pause.
    #[must_use]
    pub fn cooldown_remaining(
        &self,
        quota_key: &str,
        config: &ProviderRuntimeConfig,
    ) -> Option<Duration> {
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
        let now = now_ms();
        let remaining =
            until?.min(latest_cooldown_end(now, config.cooldown_max_seconds)).saturating_sub(now);
        (remaining > 0).then(|| Duration::from_millis(u64::try_from(remaining).unwrap_or(0)))
    }

    /// Cooldowns encore actifs, du plus long au plus court. `max_seconds_for`
    /// donne la durée maximale configurée pour un compte ; chaque fin lue est
    /// ramenée à ce que la réservation aurait accepté.
    pub fn active_cooldowns(
        &self,
        max_seconds_for: &dyn Fn(&str) -> u64,
    ) -> Result<Vec<CooldownEntry>, LlmError> {
        let guard = self.lock()?;
        let Some(connection) = guard.as_ref() else {
            return Err(LlmError::LocalRegistry(
                "verrou interne indisponible ; relance la commande".to_owned(),
            ));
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
                let quota_key: String = row.get(0)?;
                let until_ms = row
                    .get::<_, i64>(1)?
                    .min(latest_cooldown_end(now, max_seconds_for(&quota_key)));
                let failures: i64 = row.get(2)?;
                Ok(CooldownEntry {
                    quota_key,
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
            return Err(LlmError::LocalRegistry(
                "verrou interne indisponible ; relance la commande".to_owned(),
            ));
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
    pub(crate) fn acquire(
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
                return Err(LlmError::LocalRegistry(
                    "verrou interne indisponible ; relance la commande".to_owned(),
                ));
            };
            match try_reserve(connection, &quota_key, config, tokens, self.inner.owner.as_ref())
                .map_err(ledger_error)?
            {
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
                        LlmError::LocalRegistry(
                            "verrou du gestionnaire runtime indisponible".to_owned(),
                        )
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
            return Err(LlmError::LocalRegistry(
                "verrou interne indisponible ; relance la commande".to_owned(),
            ));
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

pub(super) enum Reservation {
    Granted(i64),
    Wait(QuotaKind, Duration),
}

/// Évalue toutes les limites dans une transaction exclusive et réserve si possible.
pub(super) fn try_reserve(
    connection: &mut Connection,
    quota_key: &str,
    config: &ProviderRuntimeConfig,
    tokens: i64,
    owner: Option<&RuntimeOwner>,
) -> Result<Reservation, rusqlite::Error> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let now = now_ms();
    transaction.execute(
        "UPDATE ai_runtime_reservations SET active = 0
         WHERE active = 1 AND lease_expires_at_ms <= ?1",
        params![now],
    )?;
    if let Some(owner) = owner {
        release_gone_owners(&transaction, owner)?;
    }
    // Deux jours : une journée calendaire de changement d'heure dure 25 heures.
    transaction.execute(
        "DELETE FROM ai_runtime_reservations
         WHERE active = 0 AND started_at_ms < ?1",
        params![now.saturating_sub(2 * DAY_MS)],
    )?;

    clamp_future_dates(&transaction, quota_key, config, now)?;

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
        "INSERT INTO ai_runtime_reservations(quota_key, started_at_ms, tokens, active, lease_expires_at_ms, owner)
         VALUES (?1, ?2, ?3, 1, ?4, ?5)",
        params![
            quota_key,
            now,
            tokens,
            now.saturating_add(RESERVATION_LEASE_MS),
            owner.map(|owner| owner.id.as_str())
        ],
    )?;
    let id = transaction.last_insert_rowid();
    transaction.commit()?;
    Ok(Reservation::Granted(id))
}

/// Ramène à des valeurs plausibles les dates écrites par une horloge en avance
/// puis corrigée : une réservation datée dans le futur, un bail ou un cooldown
/// plus lointain que le maximum possible bloqueraient le profil pendant tout
/// l'écart, sans qu'aucune commande ne puisse les purger.
fn clamp_future_dates(
    transaction: &rusqlite::Transaction<'_>,
    quota_key: &str,
    config: &ProviderRuntimeConfig,
    now: i64,
) -> Result<(), rusqlite::Error> {
    transaction.execute(
        "UPDATE ai_runtime_reservations SET started_at_ms = ?2
         WHERE quota_key = ?1 AND started_at_ms > ?2",
        params![quota_key, now],
    )?;
    transaction.execute(
        "UPDATE ai_runtime_reservations SET lease_expires_at_ms = ?2
         WHERE quota_key = ?1 AND active = 1 AND lease_expires_at_ms > ?2",
        params![quota_key, now.saturating_add(RESERVATION_LEASE_MS)],
    )?;
    transaction.execute(
        "UPDATE ai_runtime_cooldowns SET until_ms = ?2
         WHERE quota_key = ?1 AND until_ms > ?2",
        params![quota_key, latest_cooldown_end(now, config.cooldown_max_seconds)],
    )?;
    Ok(())
}

/// Fin la plus lointaine qu'un cooldown puisse avoir : la durée maximale
/// configurée (au moins 24 h, plafond d'un `Retry-After`). Une seule règle pour
/// la réservation et pour les lectures.
fn latest_cooldown_end(now: i64, cooldown_max_seconds: u64) -> i64 {
    let longest_ms =
        i64::try_from(cooldown_max_seconds.max(MAX_COOLDOWN_SECONDS).saturating_mul(1_000))
            .unwrap_or(i64::MAX);
    now.saturating_add(longest_ms)
}

/// Rend les places de concurrence des processus disparus (arrêt forcé, crash) :
/// sans cela, une réservation orpheline bloquerait le profil jusqu'à l'échéance
/// de son bail, soit 35 minutes.
fn release_gone_owners(
    transaction: &rusqlite::Transaction<'_>,
    owner: &RuntimeOwner,
) -> Result<(), rusqlite::Error> {
    let owners = {
        let mut statement = transaction.prepare(
            "SELECT DISTINCT owner FROM ai_runtime_reservations
             WHERE active = 1 AND owner IS NOT NULL AND owner != ?1",
        )?;
        statement
            .query_map(params![owner.id], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?
    };
    for gone in owners.iter().filter(|candidate| owner.is_gone(candidate)) {
        let released = transaction.execute(
            "UPDATE ai_runtime_reservations SET active = 0 WHERE active = 1 AND owner = ?1",
            params![gone],
        )?;
        tracing::info!(
            owner = %gone,
            released,
            "places de concurrence d'un processus Nemo disparu libérées"
        );
    }
    Ok(())
}

/// Erreurs transitoires qui justifient de mettre un profil en pause.
/// Les refus d'authentification (401/403) n'en font pas partie : attendre ne les
/// résout pas. Ils restent éligibles au fallback et échouent immédiatement sinon.
pub(super) fn is_cooldown_failure(error: &LlmError) -> bool {
    matches!(
        error,
        LlmError::Timeout
            | LlmError::Transport(_)
            | LlmError::ProviderHttpStatus {
                status: 408 | 425 | 429 | 500 | 502 | 503 | 504 | 529,
                ..
            }
    )
}

/// Réservation active ; la place de concurrence est libérée à sa destruction.
pub(crate) struct RuntimePermit {
    inner: Arc<RuntimeInner>,
    id: i64,
    pub(super) quota_wait: Duration,
}

impl RuntimePermit {
    /// Temps passé à attendre les limites locales avant d'obtenir la réservation.
    pub(crate) const fn quota_wait(&self) -> Duration {
        self.quota_wait
    }

    /// Corrige la réservation à la hausse avec l'usage réel communiqué.
    pub(crate) fn finish(&self, usage: Option<TokenUsage>) {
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
