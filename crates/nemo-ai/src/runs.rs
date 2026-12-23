//! Registre des opérations IA complètes (« runs »).
//!
//! Un run regroupe toutes les exécutions et reprises d'une même opération métier.
//! Son manifeste (`vault/ai/runs/<operation_id>/run.json`) conserve le type,
//! la version sémantique, l'empreinte des entrées et de la route, l'éventuelle
//! clé métier, l'état, le rapport et le résultat final. Il permet de retrouver
//! une opération terminée ou incomplète pour les mêmes entrées au lieu de tout
//! recalculer, et de n'autoriser un recalcul complet qu'explicitement.
//!
//! Un verrou exclusif (`run.lock`) est tenu pendant chaque exécution : deux
//! processus ne peuvent pas exécuter, et donc facturer, la même opération en
//! même temps. Le système libère ce verrou si le processus meurt.

use std::{
    fs,
    path::{Path, PathBuf},
};

use chrono::{DateTime, Utc};
use nemo_vault::Vault;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{AiExecutionReport, AiStorageError};

pub const AI_RUN_SCHEMA_VERSION: u32 = 1;
const MAX_RUN_ARTIFACT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_BUSINESS_KEY_CHARS: usize = 256;

/// État d'une opération complète.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiRunState {
    /// Exécution en cours, ou interrompue par un arrêt brutal du processus
    /// (le verrou n'est alors plus tenu).
    Running,
    Completed,
    /// Annulée par l'appelant ; reprenable.
    Interrupted,
    /// Échec ; reprenable, les étapes validées restent checkpointées.
    Failed,
}

impl AiRunState {
    /// Libellé français de l'état, pour les vues destinées à l'utilisateur ;
    /// le JSON garde la valeur technique.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Running => "en cours",
            Self::Completed => "terminée",
            Self::Interrupted => "interrompue",
            Self::Failed => "échouée",
        }
    }
}

/// Politique de réutilisation d'une opération existante.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AiRunPolicy {
    /// Réutilise le résultat d'une opération terminée aux mêmes entrées, ou
    /// reprend une opération incomplète. Aucun recalcul silencieux.
    #[default]
    ReuseOrResume,
    /// Recalcul complet demandé explicitement : nouvelle opération, aucun
    /// checkpoint ni résultat antérieur réutilisé.
    Recompute,
    /// Recalcul complet demandé, sans payer deux fois : reprend l'opération
    /// la plus récente aux mêmes entrées quand elle est incomplète
    /// (interrompue, échouée ou arrêtée net), sinon crée une nouvelle
    /// opération comme `Recompute`. Un résultat terminé n'est jamais servi.
    RecomputeOrResume,
}

/// Manifeste d'une opération complète.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiRunRecord {
    pub schema_version: u32,
    pub operation_id: String,
    pub operation_type: String,
    pub semantic_version: String,
    /// Clé métier stable fournie par l'appelant (ex. révision d'une source).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub business_key: Option<String>,
    /// Empreinte du type, de la version, des entrées et de la route sémantique.
    pub input_fingerprint: String,
    pub state: AiRunState,
    /// Nombre d'exécutions (première exécution et reprises).
    pub executions: u32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<AiExecutionReport>,
    /// Estimation de sortie calibrée (pourcentage de l'entrée) figée à la
    /// création de l'opération : une reprise garde les mêmes budgets, donc les
    /// mêmes requêtes et les mêmes checkpoints.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibrated_output_percent: Option<u8>,
}

/// Identité d'une exécution demandée, utilisée pour retrouver un run.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AiRunIdentity<'a> {
    pub operation_type: &'a str,
    pub semantic_version: &'a str,
    pub business_key: Option<&'a str>,
    pub input_fingerprint: &'a str,
    pub calibrated_output_percent: Option<u8>,
}

/// Verrou exclusif d'une opération, libéré à la destruction.
///
/// Il repose sur une transaction SQLite `EXCLUSIVE` ouverte sur un fichier
/// dédié : le verrou est exclusif entre processus comme entre connexions d'un
/// même processus, et le système le libère si le processus meurt.
pub(crate) struct AiRunLock {
    _connection: rusqlite::Connection,
}

/// Accès au registre des opérations d'un Vault.
#[derive(Debug, Clone)]
pub struct AiRunStore {
    root: PathBuf,
}

impl AiRunStore {
    #[must_use]
    pub fn open(vault: &Vault) -> Self {
        Self { root: vault.root().join("ai").join("runs") }
    }

    fn run_dir(&self, operation_id: &str) -> Result<PathBuf, AiStorageError> {
        Uuid::parse_str(operation_id).map_err(|_| {
            AiStorageError::Conflict("identifiant d'opération IA invalide".to_owned())
        })?;
        Ok(self.root.join(operation_id))
    }

    /// Manifeste d'une opération, s'il existe.
    pub fn get(&self, operation_id: &str) -> Result<Option<AiRunRecord>, AiStorageError> {
        let path = self.run_dir(operation_id)?.join("run.json");
        read_json(&path)
    }

    /// Résultat final d'une opération terminée.
    pub fn result(&self, operation_id: &str) -> Result<Option<Value>, AiStorageError> {
        let path = self.run_dir(operation_id)?.join("result.json");
        read_json(&path)
    }

    /// Toutes les opérations, les plus anciennes d'abord.
    pub fn list(&self) -> Result<Vec<AiRunRecord>, AiStorageError> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(persistence("lecture du registre des opérations IA", &error)),
        };
        let mut records = Vec::new();
        for entry in entries {
            let entry = entry
                .map_err(|error| persistence("lecture du registre des opérations IA", &error))?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
            if Uuid::parse_str(&name).is_err() {
                continue;
            }
            // Un manifeste illisible (écriture interrompue, version plus récente)
            // ne doit pas bloquer toutes les opérations IA du vault.
            match self.get(&name) {
                Ok(Some(record)) => records.push(record),
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(operation_id = %name, %error, "manifeste d'opération IA ignoré");
                }
            }
        }
        records.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.operation_id.cmp(&right.operation_id))
        });
        Ok(records)
    }

    /// Opération la plus récente correspondant à une identité métier.
    ///
    /// Avec une clé métier, l'opération de même type et même clé est retenue même
    /// si les entrées ont changé : sa reprise ne recalcule que les unités dont le
    /// contenu a changé. Sans clé, seule une opération aux entrées identiques est
    /// retenue.
    pub fn find_latest(
        &self,
        operation_type: &str,
        business_key: Option<&str>,
        input_fingerprint: &str,
    ) -> Result<Option<AiRunRecord>, AiStorageError> {
        Ok(self.list()?.into_iter().rev().find(|record| {
            record.operation_type == operation_type
                && match business_key {
                    Some(key) => record.business_key.as_deref() == Some(key),
                    None => record.input_fingerprint == input_fingerprint,
                }
        }))
    }

    /// Prend le verrou exclusif de l'opération ; `None` si une autre exécution le tient.
    pub(crate) fn try_lock(&self, operation_id: &str) -> Result<Option<AiRunLock>, AiStorageError> {
        let directory = self.run_dir(operation_id)?;
        ensure_directory(&directory)?;
        exclusive_lock(&directory.join("run.lock"))
    }

    /// Réserve une identité d'opération (type et clé métier, ou type et entrées)
    /// pour toute la durée d'une exécution ; `None` si une autre exécution la
    /// tient. Sans cette réservation, deux lancements simultanés d'une opération
    /// encore inexistante tireraient deux identifiants et appelleraient tous
    /// deux le fournisseur.
    pub(crate) fn try_claim(
        &self,
        identity_sha256: &str,
    ) -> Result<Option<AiRunLock>, AiStorageError> {
        if identity_sha256.len() != 64
            || !identity_sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(AiStorageError::Conflict("identité d'opération IA invalide".to_owned()));
        }
        let directory = self.root.with_file_name("claims");
        ensure_directory(&directory)?;
        exclusive_lock(&directory.join(format!("{identity_sha256}.lock")))
    }

    /// Enregistre le début d'une exécution (verrou déjà tenu).
    pub(crate) fn begin(
        &self,
        _lock: &AiRunLock,
        operation_id: &str,
        identity: AiRunIdentity<'_>,
    ) -> Result<AiRunRecord, AiStorageError> {
        if let Some(key) = identity.business_key
            && (key.trim().is_empty()
                || key.chars().count() > MAX_BUSINESS_KEY_CHARS
                || key.chars().any(char::is_control))
        {
            return Err(AiStorageError::Conflict("clé métier d'opération IA invalide".to_owned()));
        }
        let now = Utc::now();
        let record = match self.get(operation_id)? {
            Some(existing) => {
                if existing.operation_type != identity.operation_type {
                    return Err(AiStorageError::Conflict(format!(
                        "l'opération IA `{operation_id}` appartient au type `{}`",
                        existing.operation_type
                    )));
                }
                AiRunRecord {
                    semantic_version: identity.semantic_version.to_owned(),
                    business_key: identity
                        .business_key
                        .map(str::to_owned)
                        .or(existing.business_key),
                    input_fingerprint: identity.input_fingerprint.to_owned(),
                    state: AiRunState::Running,
                    executions: existing.executions.saturating_add(1),
                    updated_at: now,
                    failure_code: None,
                    report: None,
                    ..existing
                }
            }
            None => AiRunRecord {
                schema_version: AI_RUN_SCHEMA_VERSION,
                operation_id: operation_id.to_owned(),
                operation_type: identity.operation_type.to_owned(),
                semantic_version: identity.semantic_version.to_owned(),
                business_key: identity.business_key.map(str::to_owned),
                input_fingerprint: identity.input_fingerprint.to_owned(),
                state: AiRunState::Running,
                executions: 1,
                created_at: now,
                updated_at: now,
                failure_code: None,
                report: None,
                calibrated_output_percent: identity.calibrated_output_percent,
            },
        };
        // Un résultat antérieur ne doit jamais être servi pour de nouvelles entrées.
        let result_path = self.run_dir(operation_id)?.join("result.json");
        match fs::remove_file(&result_path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(persistence("retrait d'un résultat IA périmé", &error)),
        }
        self.write(&record)?;
        Ok(record)
    }

    /// Enregistre le résultat final et le rapport d'une exécution réussie.
    pub(crate) fn complete(
        &self,
        _lock: &AiRunLock,
        operation_id: &str,
        report: &AiExecutionReport,
        result: &Value,
    ) -> Result<(), AiStorageError> {
        let directory = self.run_dir(operation_id)?;
        write_atomic(&directory.join("result.json"), &to_json(result)?)?;
        let mut record = self.get(operation_id)?.ok_or_else(|| AiStorageError::NotFound {
            entity: "opération IA",
            reference: operation_id.to_owned(),
        })?;
        record.state = AiRunState::Completed;
        record.report = Some(report.clone());
        record.failure_code = None;
        record.updated_at = Utc::now();
        self.write(&record)
    }

    /// Enregistre l'échec ou l'interruption d'une exécution.
    pub(crate) fn finish_unsuccessfully(
        &self,
        _lock: &AiRunLock,
        operation_id: &str,
        state: AiRunState,
        failure_code: &str,
    ) -> Result<(), AiStorageError> {
        let Some(mut record) = self.get(operation_id)? else { return Ok(()) };
        record.state = state;
        record.failure_code = Some(failure_code.to_owned());
        record.updated_at = Utc::now();
        self.write(&record)
    }

    fn write(&self, record: &AiRunRecord) -> Result<(), AiStorageError> {
        let path = self.run_dir(&record.operation_id)?.join("run.json");
        write_atomic(&path, &to_json(record)?)
    }
}

fn to_json<T: Serialize>(value: &T) -> Result<Vec<u8>, AiStorageError> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| {
        AiStorageError::Persistence(format!("sérialisation d'une opération IA : {error}"))
    })?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_RUN_ARTIFACT_BYTES {
        return Err(AiStorageError::Conflict("artefact d'opération IA trop volumineux".to_owned()));
    }
    Ok(bytes)
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>, AiStorageError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() => {
            return Err(AiStorageError::Conflict(
                "un artefact d'opération IA n'est pas un fichier ordinaire".to_owned(),
            ));
        }
        Ok(metadata) if metadata.len() > MAX_RUN_ARTIFACT_BYTES => {
            return Err(AiStorageError::Conflict(
                "artefact d'opération IA trop volumineux".to_owned(),
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(persistence("lecture d'une opération IA", &error)),
    }
    let bytes = nemo_fs::read_bounded_required(path, MAX_RUN_ARTIFACT_BYTES)
        .map_err(|error| persistence("lecture d'une opération IA", &error))?;
    serde_json::from_slice(&bytes).map(Some).map_err(|error| {
        AiStorageError::Persistence(format!("manifeste d'opération IA illisible : {error}"))
    })
}

/// Verrou exclusif non bloquant tenu par une transaction SQLite : relâché par
/// le système à la fin du processus, même brutale.
fn exclusive_lock(path: &Path) -> Result<Option<AiRunLock>, AiStorageError> {
    let lock_error = |error: rusqlite::Error| {
        let explained =
            nemo_fs::sqlite::explain(&error, Some(path), nemo_fs::sqlite::Role::Disposable);
        AiStorageError::Persistence(format!(
            "verrouillage de l'opération IA : {}",
            explained.message
        ))
    };
    nemo_fs::ensure_private_file(path).map_err(|error| {
        AiStorageError::Persistence(format!("verrouillage de l'opération IA : {error}"))
    })?;
    let connection = rusqlite::Connection::open(path).map_err(lock_error)?;
    connection.busy_timeout(std::time::Duration::ZERO).map_err(lock_error)?;
    match connection.execute_batch("BEGIN EXCLUSIVE") {
        Ok(()) => Ok(Some(AiRunLock { _connection: connection })),
        Err(rusqlite::Error::SqliteFailure(failure, _))
            if matches!(
                failure.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(lock_error(error)),
    }
}

fn ensure_directory(directory: &Path) -> Result<(), AiStorageError> {
    nemo_fs::create_dir_all_private(directory)
        .map_err(|error| persistence("création du dossier d'opération IA", &error))?;
    let metadata = fs::symlink_metadata(directory)
        .map_err(|error| persistence("inspection du dossier d'opération IA", &error))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(AiStorageError::Conflict(
            "le dossier d'opération IA n'est pas un dossier ordinaire".to_owned(),
        ));
    }
    Ok(())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), AiStorageError> {
    let Some(directory) = path.parent() else {
        return Err(AiStorageError::Conflict("chemin d'opération IA invalide".to_owned()));
    };
    ensure_directory(directory)?;
    nemo_fs::write_atomic(path, bytes, nemo_fs::Mode::Private)
        .map_err(|error| persistence("écriture atomique d'une opération IA", &error))
}

fn persistence(context: &str, error: &std::io::Error) -> AiStorageError {
    AiStorageError::Persistence(format!("{context} : {error}"))
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};

    use super::AiRunStore;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[cfg(unix)]
    #[test]
    fn run_lock_files_are_private() -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir()?;
        let lock = directory.path().join("run.lock");
        let held = super::exclusive_lock(&lock)?;
        assert!(held.is_some());
        assert_eq!(std::fs::metadata(&lock)?.permissions().mode() & 0o777, 0o600);
        Ok(())
    }

    const CHILD_VAULT_ENV: &str = "NEMO_AI_RUN_LOCK_CHILD_VAULT";
    const CHILD_OPERATION_ENV: &str = "NEMO_AI_RUN_LOCK_CHILD_OPERATION";
    const CHILD_MODE_ENV: &str = "NEMO_AI_RUN_LOCK_CHILD_MODE";
    const CHILD_TEST: &str = "runs::tests::run_lock_child_entrypoint";

    /// Processus enfant : tente le verrou, imprime le résultat, puis le garde
    /// jusqu'à être tué (`hold`) ou rend la main (`probe`).
    #[test]
    fn run_lock_child_entrypoint() -> TestResult {
        let (Ok(vault), Ok(operation_id), Ok(mode)) = (
            std::env::var(CHILD_VAULT_ENV),
            std::env::var(CHILD_OPERATION_ENV),
            std::env::var(CHILD_MODE_ENV),
        ) else {
            return Ok(());
        };
        let store = AiRunStore { root: std::path::PathBuf::from(&vault) };
        let lock = store.try_lock(&operation_id)?;
        let state = if lock.is_some() { "ACQUIRED" } else { "BUSY" };
        // Compte rendu par fichier : les crates n'écrivent jamais sur le terminal.
        std::fs::write(
            std::path::Path::new(&vault).join(format!("{}.{mode}.out", std::process::id())),
            state,
        )?;
        if mode == "hold" {
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
        drop(lock);
        Ok(())
    }

    fn child(
        root: &std::path::Path,
        operation_id: &str,
        mode: &str,
    ) -> std::io::Result<std::process::Child> {
        Command::new(std::env::current_exe()?)
            .args(["--exact", CHILD_TEST, "--nocapture", "--test-threads=1"])
            .env(CHILD_VAULT_ENV, root)
            .env(CHILD_OPERATION_ENV, operation_id)
            .env(CHILD_MODE_ENV, mode)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    }

    fn report(root: &std::path::Path, pid: u32, mode: &str) -> std::path::PathBuf {
        root.join(format!("{pid}.{mode}.out"))
    }

    fn probe(
        root: &std::path::Path,
        operation_id: &str,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let mut process = child(root, operation_id, "probe")?;
        let pid = process.id();
        if !process.wait()?.success() {
            return Err("processus enfant en échec".into());
        }
        Ok(std::fs::read_to_string(report(root, pid, "probe"))?)
    }

    #[test]
    fn run_lock_excludes_other_processes_and_is_released_when_its_holder_dies() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = AiRunStore { root: directory.path().to_path_buf() };
        let operation_id = uuid::Uuid::now_v7().to_string();

        // Tenu par ce processus : un autre processus est refusé.
        let held = store.try_lock(&operation_id)?.ok_or("verrou indisponible")?;
        assert!(store.try_lock(&operation_id)?.is_none(), "exclusif dans le même processus");
        assert_eq!(probe(directory.path(), &operation_id)?, "BUSY");
        drop(held);
        assert_eq!(probe(directory.path(), &operation_id)?, "ACQUIRED");

        // Tenu par un processus qui est tué : le verrou est libéré par le système.
        let mut holder = child(directory.path(), &operation_id, "hold")?;
        let holder_report = report(directory.path(), holder.id(), "hold");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !holder_report.exists() {
            if std::time::Instant::now() > deadline || holder.try_wait()?.is_some() {
                return Err("le processus détenteur n'a pas pris le verrou".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // Laisse au fichier le temps d'être entièrement écrit.
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(std::fs::read_to_string(&holder_report)?, "ACQUIRED");
        assert!(store.try_lock(&operation_id)?.is_none());
        holder.kill()?;
        holder.wait()?;
        assert!(
            store.try_lock(&operation_id)?.is_some(),
            "verrou libéré après la mort du détenteur"
        );
        Ok(())
    }
}
