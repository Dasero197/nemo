//! Migration idempotente des anciennes préférences de transcription vers l'architecture ASR.
//!
//! La migration est exécutée avant le chargement des préférences par la CLI et NemoApp.
//! Elle conserve une copie du fichier source, ne modifie jamais le set intégré `standard`
//! et publie la nouvelle configuration seulement après avoir préparé le set personnalisé.
//! Elle ne met pas à niveau les sets existants : c'est le rôle de
//! [`crate::TranscribeSetStore::open`], réservé aux commandes ASR.

use nemo_fs::ReadablePath;
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use fs2::FileExt;
use nemo_core::{AsrModelId, validate_language};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{TranscribeSet, TranscribeSetError, TranscribeSetStore};

const LEGACY_DEFAULTS_SCHEMA_VERSION: u32 = 1;
const CURRENT_DEFAULTS_SCHEMA_VERSION: u32 = 2;
const MAX_DEFAULTS_BYTES: u64 = 1024 * 1024;
const MAX_DEFAULT_VALUES: usize = 256;
pub(crate) const LEGACY_THREADS_SET_PREFIX: &str = "legacy-threads-";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AsrMigrationReport {
    pub migrated: bool,
    pub migrated_fields: Vec<String>,
    /// Ancien chemin de modèle conservé comme référence inactive, non interprétée.
    pub legacy_model_reference: Option<String>,
}

#[derive(Debug, Error)]
pub enum AsrMigrationError {
    #[error("migration de configuration ASR impossible : {0}")]
    Invalid(String),
    #[error("accès au fichier {path} impossible : {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(
        "defaults.toml illisible ({0}) ; corrige le fichier, ou repars des valeurs livrées avec `nemo config defaults reset`"
    )]
    Parse(String),
    #[error("sérialisation defaults TOML impossible : {0}")]
    Serialize(#[from] toml::ser::Error),
    #[error(transparent)]
    TranscribeSet(#[from] TranscribeSetError),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct UserDefaultsFile {
    schema_version: u32,
    #[serde(default)]
    values: BTreeMap<String, String>,
}

/// Migre `defaults.toml` v1 vers v2, sans toucher aux données du vault.
///
/// `defaults_path` est explicite pour permettre à la CLI et aux tests d'utiliser
/// exactement le même protocole avec leurs répertoires de configuration.
pub fn migrate_legacy_configuration(
    config_directory: &Path,
    defaults_path: &Path,
) -> Result<AsrMigrationReport, AsrMigrationError> {
    match fs::symlink_metadata(config_directory) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // Un répertoire de configuration absent ne peut contenir ni fichier source
            // ni swap de reprise : c'est le cas normal d'une première installation.
            return Ok(AsrMigrationReport::default());
        }
        Err(source) => return Err(io_error(config_directory, source)),
    }
    if defaults_path.parent() != Some(config_directory)
        || defaults_path.file_name().and_then(|name| name.to_str()) != Some("defaults.toml")
    {
        return Err(AsrMigrationError::Invalid(
            "le fichier de préférences doit être defaults.toml directement situé dans le répertoire de configuration Nemo"
                .to_owned(),
        ));
    }

    let lock = lock_configuration(config_directory)?;
    let result = migrate_locked(config_directory, defaults_path);
    let unlock_result = lock.release();
    result.and_then(|report| {
        unlock_result?;
        Ok(report)
    })
}

/// Verrou exclusif des migrations du répertoire de configuration : la
/// migration de `defaults.toml` et la mise à niveau des sets ne
/// s'entrecroisent jamais, même entre deux processus.
pub(crate) struct ConfigurationLock {
    file: fs::File,
    path: PathBuf,
}

impl ConfigurationLock {
    pub(crate) fn release(self) -> Result<(), AsrMigrationError> {
        FileExt::unlock(&self.file).map_err(|source| io_error(&self.path, source))
    }
}

/// Prend [`ConfigurationLock`] ; le répertoire doit être un dossier réel.
pub(crate) fn lock_configuration(
    config_directory: &Path,
) -> Result<ConfigurationLock, AsrMigrationError> {
    let directory_metadata = fs::symlink_metadata(config_directory)
        .map_err(|source| io_error(config_directory, source))?;
    if directory_metadata.file_type().is_symlink() || !directory_metadata.is_dir() {
        return Err(AsrMigrationError::Invalid(format!(
            "le répertoire de configuration doit être un dossier réel, non symbolique : {}",
            config_directory.readable()
        )));
    }
    let path = config_directory.join(".asr-config-migration.lock");
    reject_symlink_or_non_file_if_present(&path)?;
    let mut options = OpenOptions::new();
    options.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&path).map_err(|source| io_error(&path, source))?;
    file.lock_exclusive().map_err(|source| io_error(&path, source))?;
    Ok(ConfigurationLock { file, path })
}

fn migrate_locked(
    config_directory: &Path,
    defaults_path: &Path,
) -> Result<AsrMigrationReport, AsrMigrationError> {
    recover_interrupted_replace(defaults_path)?;
    let metadata = match fs::symlink_metadata(defaults_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(AsrMigrationReport::default());
        }
        Err(source) => return Err(io_error(defaults_path, source)),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(AsrMigrationError::Invalid(format!(
            "defaults.toml doit être un fichier régulier non symbolique : {}",
            defaults_path.readable()
        )));
    }
    if metadata.len() > MAX_DEFAULTS_BYTES {
        return Err(AsrMigrationError::Invalid(format!(
            "defaults.toml dépasse {MAX_DEFAULTS_BYTES} octets"
        )));
    }
    let raw = fs::read(defaults_path).map_err(|source| io_error(defaults_path, source))?;
    if raw.len() as u64 > MAX_DEFAULTS_BYTES {
        return Err(AsrMigrationError::Invalid(format!(
            "defaults.toml dépasse {MAX_DEFAULTS_BYTES} octets"
        )));
    }
    let source = std::str::from_utf8(&raw).map_err(|error| {
        AsrMigrationError::Invalid(format!("defaults.toml n'est pas un fichier UTF-8 : {error}"))
    })?;
    let mut document: UserDefaultsFile = toml::from_str(source).map_err(|error| {
        AsrMigrationError::Parse(nemo_config::describe_toml_error(source, &error).to_string())
    })?;
    if document.schema_version == CURRENT_DEFAULTS_SCHEMA_VERSION {
        if document.values.get("asr.default_model").is_some_and(|model| model == "large-v3-turbo") {
            document.values.insert("asr.default_model".to_owned(), "large-v3".to_owned());
            let serialized = toml::to_string_pretty(&document)?;
            create_backup(defaults_path, &raw)?;
            atomic_replace_defaults(defaults_path, serialized.as_bytes())?;
            return Ok(AsrMigrationReport {
                migrated: true,
                migrated_fields: vec!["asr.default_model large-v3-turbo → large-v3".to_owned()],
                legacy_model_reference: None,
            });
        }
        return Ok(AsrMigrationReport::default());
    }
    if document.schema_version != LEGACY_DEFAULTS_SCHEMA_VERSION {
        return Err(AsrMigrationError::Invalid(format!(
            "version defaults {} non prise en charge (attendue {} ou {})",
            document.schema_version,
            LEGACY_DEFAULTS_SCHEMA_VERSION,
            CURRENT_DEFAULTS_SCHEMA_VERSION
        )));
    }
    validate_legacy_values(&document.values)?;

    let mut report = AsrMigrationReport { migrated: true, ..AsrMigrationReport::default() };
    let mut next_values = document.values.clone();
    let explicit_modern_transcribe_set = next_values.contains_key("asr.default_transcribe_set");
    let mut pending_thread_set: Option<(TranscribeSetStore, TranscribeSet)> = None;

    if let Some(language) = next_values.remove("transcription.language") {
        if !next_values.contains_key("asr.language") {
            // La 0.4 acceptait `pt-br`, `fr-FR` ou `french` : une valeur historique
            // ne bloque jamais le chargement. Le sous-tag primaire est gardé s'il
            // est valide, sinon la détection automatique s'applique.
            let primary =
                language.split(['-', '_']).next().unwrap_or_default().to_ascii_lowercase();
            if validate_language(&language).is_ok() {
                next_values.insert("asr.language".to_owned(), language);
                report.migrated_fields.push("transcription.language → asr.language".to_owned());
            } else if validate_language(&primary).is_ok() {
                next_values.insert("asr.language".to_owned(), primary.clone());
                report.migrated_fields.push(format!(
                    "transcription.language `{language}` → asr.language `{primary}`"
                ));
            } else {
                report.migrated_fields.push(format!(
                    "transcription.language `{language}` ignorée : langue non reconnue, `auto` appliqué"
                ));
            }
        } else {
            report.migrated_fields.push("transcription.language → asr.language".to_owned());
        }
    }

    if let Some(timeout) = next_values.remove("transcription.timeout_seconds") {
        if !next_values.contains_key("asr.timeout_seconds") {
            let seconds = timeout.parse::<u64>().map_err(|_| {
                AsrMigrationError::Invalid(
                    "transcription.timeout_seconds historique n'est pas un entier ; corrige defaults.toml avant la migration"
                        .to_owned(),
                )
            })?;
            if !(1..=86_400).contains(&seconds) {
                return Err(AsrMigrationError::Invalid(
                    "transcription.timeout_seconds historique doit être compris entre 1 et 86400"
                        .to_owned(),
                ));
            }
            next_values.insert("asr.timeout_seconds".to_owned(), timeout);
        }
        report
            .migrated_fields
            .push("transcription.timeout_seconds → asr.timeout_seconds".to_owned());
    }

    if let Some(program) = next_values.remove("transcription.program") {
        if !next_values.contains_key("asr.whisper_cpp_program") {
            validate_program(&program)?;
            next_values.insert("asr.whisper_cpp_program".to_owned(), program);
        }
        // Un override legacy d'exécutable implique que l'utilisateur avait choisi
        // whisper.cpp, sauf si une préférence ASR plus récente le contredit déjà.
        next_values
            .entry("asr.default_engine".to_owned())
            .or_insert_with(|| "whisper.cpp".to_owned());
        report.migrated_fields.push("transcription.program → asr.whisper_cpp_program".to_owned());
        if next_values.get("asr.default_engine").is_some_and(|engine| engine == "whisper.cpp") {
            report.migrated_fields.push("moteur historique conservé : whisper.cpp".to_owned());
        }
    }

    if let Some(model) = next_values.remove("transcription.model") {
        if model == "large-v3-turbo" {
            next_values
                .entry("asr.default_model".to_owned())
                .or_insert_with(|| "large-v3".to_owned());
            report
                .migrated_fields
                .push("ancien modèle large-v3-turbo remplacé par large-v3".to_owned());
        } else if let Ok(model_id) = model.parse::<AsrModelId>() {
            next_values
                .entry("asr.default_model".to_owned())
                .or_insert_with(|| model_id.to_string());
            report
                .migrated_fields
                .push("transcription.model (ID logique) → asr.default_model".to_owned());
        } else {
            // Les chemins arbitraires ne sont jamais interprétés comme un modèle du catalogue.
            // La référence reste visible et inactive jusqu'à une décision explicite de l'utilisateur.
            next_values
                .entry("asr.legacy_model_reference".to_owned())
                .or_insert_with(|| model.clone());
            report.legacy_model_reference = Some(model);
            report.migrated_fields.push(
                "ancien chemin de modèle conservé comme référence inactive (clean break)"
                    .to_owned(),
            );
        }
    }

    if let Some(threads) = next_values.remove("transcription.threads") {
        if explicit_modern_transcribe_set {
            // Une sélection ASR écrite par une version récente prime sur l'ancien
            // réglage global des threads, même si celui-ci est désormais obsolète.
            report.migrated_fields.push(
                "Profil technique ASR récent conservé ; ancienne préférence transcription.threads ignorée"
                    .to_owned(),
            );
        } else {
            let thread_count = threads.parse::<usize>().map_err(|_| {
                AsrMigrationError::Invalid(
                    "transcription.threads historique n'est pas un entier ; corrige defaults.toml avant la migration"
                        .to_owned(),
                )
            })?;
            if !(1..=64).contains(&thread_count) {
                return Err(AsrMigrationError::Invalid(
                    "transcription.threads historique doit être compris entre 1 et 64".to_owned(),
                ));
            }
            let store = TranscribeSetStore::new(config_directory.join("transcribe-sets"));
            let base = store.load("standard").map_err(|error| {
                AsrMigrationError::Invalid(format!(
                    "impossible de migrer transcription.threads : le profil technique intégré `standard` est invalide ({error})"
                ))
            })?;
            if base.common.execution.threads != thread_count {
                let (migrated_id, pending_set) =
                    prepare_migrated_thread_set(&store, &base, thread_count)?;
                if let Some(set) = pending_set {
                    pending_thread_set = Some((store, set));
                }
                next_values.insert("asr.default_transcribe_set".to_owned(), migrated_id.clone());
                report.migrated_fields.push(format!(
                    "transcription.threads → profil technique personnalisé `{migrated_id}`"
                ));
            } else {
                report.migrated_fields.push(
                    "transcription.threads déjà identique au profil technique standard".to_owned(),
                );
            }
        }
    }

    if let Some(program) = next_values.get("asr.whisper_cpp_program") {
        validate_program(program)?;
    }
    if let Some(language) = next_values.get("asr.language") {
        validate_language(language)
            .map_err(|error| AsrMigrationError::Invalid(error.to_string()))?;
    }
    if let Some(timeout) = next_values.get("asr.timeout_seconds") {
        let seconds = timeout.parse::<u64>().map_err(|_| {
            AsrMigrationError::Invalid("asr.timeout_seconds doit être un entier".to_owned())
        })?;
        if !(1..=86_400).contains(&seconds) {
            return Err(AsrMigrationError::Invalid(
                "asr.timeout_seconds doit être compris entre 1 et 86400".to_owned(),
            ));
        }
    }
    if let Some(model) = next_values.get("asr.default_model").cloned() {
        if model == "large-v3-turbo" {
            next_values.insert("asr.default_model".to_owned(), "large-v3".to_owned());
            report.migrated_fields.push("asr.default_model large-v3-turbo → large-v3".to_owned());
        } else {
            model
                .parse::<AsrModelId>()
                .map_err(|error| AsrMigrationError::Invalid(error.to_string()))?;
        }
    }
    if let Some(engine) = next_values.get("asr.default_engine")
        && !matches!(engine.as_str(), "faster-whisper" | "whisper.cpp")
    {
        return Err(AsrMigrationError::Invalid(format!(
            "asr.default_engine historique inconnu : `{engine}`"
        )));
    }

    document.values = next_values;
    document.schema_version = CURRENT_DEFAULTS_SCHEMA_VERSION;
    if document.values.len() > MAX_DEFAULT_VALUES {
        return Err(AsrMigrationError::Invalid(format!(
            "defaults.toml contient plus de {MAX_DEFAULT_VALUES} valeurs"
        )));
    }

    let serialized = toml::to_string_pretty(&document)?;
    if serialized.len() as u64 > MAX_DEFAULTS_BYTES {
        return Err(AsrMigrationError::Invalid(
            "defaults.toml migré dépasse la taille maximale".to_owned(),
        ));
    }
    create_backup(defaults_path, &raw)?;
    // Le profil technique n'est créé qu'après validation complète de la nouvelle
    // configuration. Un échec de parsing ne laisse donc pas de profil orphelin.
    if let Some((store, set)) = pending_thread_set {
        store.create(set)?;
    }
    atomic_replace_defaults(defaults_path, serialized.as_bytes())?;
    Ok(report)
}

fn prepare_migrated_thread_set(
    store: &TranscribeSetStore,
    base: &TranscribeSet,
    threads: usize,
) -> Result<(String, Option<TranscribeSet>), AsrMigrationError> {
    let id = format!("{LEGACY_THREADS_SET_PREFIX}{threads}");
    if base.id == id {
        if base.common.execution.threads == threads {
            return Ok((id, None));
        }
        return Err(AsrMigrationError::Invalid(format!(
            "le set `{id}` existe déjà comme profil de base avec un nombre de threads différent ; renomme ce profil avant la migration"
        )));
    }

    let expected = legacy_thread_copy(base, threads);
    expected.validate()?;

    let target = store.root().join(format!("{id}.toml"));
    match fs::symlink_metadata(&target) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(AsrMigrationError::Invalid(format!(
                "le chemin cible du set migré n'est pas un fichier régulier : {}",
                target.readable()
            )));
        }
        Ok(_) => {
            let existing = store.load(&id)?;
            if existing != expected {
                return Err(AsrMigrationError::Invalid(format!(
                    "un profil technique `{id}` existe déjà avec un contenu différent ; aucun fichier n'a été écrasé"
                )));
            }
            return Ok((id, None));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(source) => return Err(io_error(&target, source)),
    }
    Ok((id, Some(expected)))
}

/// Copie de `base` créée pour une ancienne préférence `transcription.threads`.
pub(crate) fn legacy_thread_copy(base: &TranscribeSet, threads: usize) -> TranscribeSet {
    let mut copy = base.clone();
    copy.id = format!("{LEGACY_THREADS_SET_PREFIX}{threads}");
    copy.name = truncate_chars(&format!("{} (migré)", base.name), 80);
    copy.description = truncate_chars(
        &format!(
            "Copie de `{}` créée lors de la migration de l'ancienne préférence transcription.threads={threads}.",
            base.id
        ),
        512,
    );
    copy.common.execution.threads = threads;
    copy
}

fn validate_legacy_values(values: &BTreeMap<String, String>) -> Result<(), AsrMigrationError> {
    if values.len() > MAX_DEFAULT_VALUES
        || values.iter().any(|(key, value)| {
            key.trim().is_empty()
                || key.len() > 128
                || value.trim().is_empty()
                || value.chars().count() > 2_048
                || value.chars().any(char::is_control)
        })
    {
        return Err(AsrMigrationError::Invalid(
            "defaults.toml contient des clés ou valeurs vides, trop longues ou invalides"
                .to_owned(),
        ));
    }
    Ok(())
}

fn validate_program(program: &str) -> Result<(), AsrMigrationError> {
    if program.trim().is_empty()
        || program.chars().count() > 2_048
        || program.chars().any(char::is_control)
    {
        return Err(AsrMigrationError::Invalid(
            "l'ancien exécutable whisper.cpp est vide, trop long ou contient un caractère de contrôle"
                .to_owned(),
        ));
    }
    Ok(())
}

fn reject_symlink_or_non_file_if_present(path: &Path) -> Result<(), AsrMigrationError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            Err(AsrMigrationError::Invalid(format!(
                "le fichier de verrou doit être régulier et non symbolique : {}",
                path.readable()
            )))
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io_error(path, source)),
    }
}

/// Termine un remplacement interrompu entre ses deux renommages par une version
/// précédente (Windows), qui passait par un fichier `.swap`.
pub(crate) fn recover_interrupted_replace(path: &Path) -> Result<(), AsrMigrationError> {
    let file_name = path.file_name().and_then(|name| name.to_str()).ok_or_else(|| {
        AsrMigrationError::Invalid(format!("nom de fichier invalide : {}", path.readable()))
    })?;
    let swap = path.with_file_name(format!(".{file_name}.asr-migrate.swap"));
    let current_exists = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(AsrMigrationError::Invalid(format!(
                "{file_name} doit être un fichier régulier non symbolique : {}",
                path.readable()
            )));
        }
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(source) => return Err(io_error(path, source)),
    };
    match fs::symlink_metadata(&swap) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(AsrMigrationError::Invalid(format!(
                "fichier de récupération de migration invalide : {}",
                swap.readable()
            )));
        }
        Ok(_) if !current_exists => {
            fs::rename(&swap, path).map_err(|source| io_error(path, source))?;
        }
        Ok(_) => {
            fs::remove_file(&swap).map_err(|source| io_error(&swap, source))?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(source) => return Err(io_error(&swap, source)),
    }
    Ok(())
}

fn create_backup(path: &Path, original: &[u8]) -> Result<(), AsrMigrationError> {
    write_backup(path, original, "pre-asr-v2").map(|_| ())
}

/// Sauvegarde `original` à côté de `path`, sous `<fichier>.<suffixe>.bak`, ou
/// sous un nom horodaté si une autre sauvegarde occupe déjà ce nom. Retourne
/// le chemin de la sauvegarde.
pub(crate) fn write_backup(
    path: &Path,
    original: &[u8],
    suffix: &str,
) -> Result<PathBuf, AsrMigrationError> {
    let file_name = path.file_name().and_then(|name| name.to_str()).ok_or_else(|| {
        AsrMigrationError::Invalid(format!("nom de fichier invalide : {}", path.readable()))
    })?;
    let mut backup = path.with_file_name(format!("{file_name}.{suffix}.bak"));
    if let Ok(existing) = fs::symlink_metadata(&backup) {
        if existing.file_type().is_symlink() || !existing.is_file() {
            return Err(AsrMigrationError::Invalid(format!(
                "la sauvegarde de migration existe mais n'est pas un fichier régulier : {}",
                backup.readable()
            )));
        }
        if fs::read(&backup).map_err(|source| io_error(&backup, source))? != original {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|source| {
                    AsrMigrationError::Invalid(format!("horloge système indisponible : {source}"))
                })?
                .as_nanos();
            backup = path.with_file_name(format!("{file_name}.{suffix}-{nonce}.bak"));
        }
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(&backup) {
        Ok(mut file) => {
            file.write_all(original).map_err(|source| io_error(&backup, source))?;
            file.sync_all().map_err(|source| io_error(&backup, source))?;
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(source) => return Err(io_error(&backup, source)),
    }
    Ok(backup)
}

fn atomic_replace_defaults(path: &Path, contents: &[u8]) -> Result<(), AsrMigrationError> {
    atomic_replace(path, contents)
}

/// Remplace `path` sans jamais laisser de fichier tronqué : écriture complète
/// d'un fichier temporaire voisin, puis renommage.
pub(crate) fn atomic_replace(path: &Path, contents: &[u8]) -> Result<(), AsrMigrationError> {
    // `rename` remplace aussi un fichier existant sous Windows : plus besoin du
    // fichier `.swap` des versions précédentes, que `recover_interrupted_replace` sait encore
    // restaurer après une migration interrompue.
    nemo_fs::write_atomic(path, contents, nemo_fs::Mode::Private)
        .map_err(|source| io_error(path, source))
}

fn truncate_chars(value: &str, maximum: usize) -> String {
    value.chars().take(maximum).collect()
}

fn io_error(path: &Path, source: io::Error) -> AsrMigrationError {
    AsrMigrationError::Io { path: path.to_path_buf(), source }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use tempfile::tempdir;

    use super::migrate_legacy_configuration;
    use nemo_core::AsrEngineId;

    use crate::TranscribeSetStore;

    fn write_legacy_defaults(
        directory: &Path,
        values: &str,
    ) -> std::io::Result<std::path::PathBuf> {
        let path = directory.join("defaults.toml");
        fs::write(&path, format!("schema_version = 1\n\n[values]\n{values}"))?;
        Ok(path)
    }

    fn write_current_defaults(directory: &Path, set: &str) -> std::io::Result<std::path::PathBuf> {
        let path = directory.join("defaults.toml");
        fs::write(
            &path,
            format!("schema_version = 2\n\n[values]\n\"asr.default_transcribe_set\" = \"{set}\"\n"),
        )?;
        Ok(path)
    }

    /// Lire `defaults.toml` ne touche jamais aux sets, même à une copie d'un
    /// ancien `standard` : seule l'ouverture du magasin la met à niveau.
    #[test]
    fn reading_the_defaults_never_writes_a_set() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempdir()?;
        let legacy_path =
            crate::legacy_sets::tests::write_untouched_legacy_copy(directory.path(), 8)?;
        let original = fs::read(&legacy_path)?;
        // Un set qui n'est pas un fichier ne gêne pas non plus.
        fs::create_dir(legacy_path.with_file_name("legacy-threads-4.toml"))?;
        let defaults_path = write_current_defaults(directory.path(), "legacy-threads-8")?;

        let report = migrate_legacy_configuration(directory.path(), &defaults_path)?;
        assert!(!report.migrated);
        assert_eq!(fs::read(&legacy_path)?, original);
        assert!(
            !legacy_path.with_file_name("legacy-threads-8.toml.pre-standard-update.bak").exists()
        );
        Ok(())
    }

    #[test]
    fn migrates_legacy_preferences_and_is_idempotent() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempdir()?;
        let defaults_path = write_legacy_defaults(
            directory.path(),
            r#"
"transcription.language" = "fr"
"transcription.timeout_seconds" = "900"
"transcription.program" = "/opt/whisper-custom"
"transcription.model" = "/home/user/models/ggml-small.bin"
"transcription.threads" = "2"
"#,
        )?;

        let report = migrate_legacy_configuration(directory.path(), &defaults_path)?;
        assert!(report.migrated);
        assert_eq!(
            report.legacy_model_reference.as_deref(),
            Some("/home/user/models/ggml-small.bin")
        );

        let migrated = fs::read_to_string(&defaults_path)?;
        let parsed: toml::Value = toml::from_str(&migrated)?;
        assert_eq!(parsed["schema_version"].as_integer(), Some(2));
        let values = parsed.get("values").and_then(toml::Value::as_table).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "values table missing")
        })?;
        assert_eq!(values.get("asr.language").and_then(toml::Value::as_str), Some("fr"));
        assert_eq!(values.get("asr.timeout_seconds").and_then(toml::Value::as_str), Some("900"));
        assert_eq!(
            values.get("asr.whisper_cpp_program").and_then(toml::Value::as_str),
            Some("/opt/whisper-custom")
        );
        assert_eq!(
            values.get("asr.default_engine").and_then(toml::Value::as_str),
            Some("whisper.cpp")
        );
        assert_eq!(
            values.get("asr.legacy_model_reference").and_then(toml::Value::as_str),
            Some("/home/user/models/ggml-small.bin")
        );
        for legacy_key in [
            "transcription.language",
            "transcription.timeout_seconds",
            "transcription.program",
            "transcription.model",
            "transcription.threads",
        ] {
            assert!(
                !values.contains_key(legacy_key),
                "ancienne clé encore présente : {legacy_key}"
            );
        }

        let store = TranscribeSetStore::new(directory.path().join("transcribe-sets"));
        let migrated_set = store.load("legacy-threads-2")?;
        assert_eq!(migrated_set.common.execution.threads, 2);
        assert!(migrated_set.validate_for_engine(AsrEngineId::FasterWhisper).is_ok());
        assert!(migrated_set.validate_for_engine(AsrEngineId::WhisperCpp).is_ok());
        assert!(directory.path().join("defaults.toml.pre-asr-v2.bak").is_file());

        let first_contents = fs::read(&defaults_path)?;
        let second_report = migrate_legacy_configuration(directory.path(), &defaults_path)?;
        let second_contents = fs::read(&defaults_path)?;
        assert!(!second_report.migrated);
        assert!(second_report.migrated_fields.is_empty());
        assert_eq!(first_contents, second_contents);
        assert_eq!(store.list()?.iter().filter(|set| set.id == "legacy-threads-2").count(), 1);
        Ok(())
    }

    #[test]
    fn newer_asr_preferences_take_precedence_over_legacy_values()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempdir()?;
        let defaults_path = write_legacy_defaults(
            directory.path(),
            r#"
"transcription.language" = "fr"
"transcription.timeout_seconds" = "900"
"transcription.program" = "legacy-whisper-cli"
"transcription.model" = "medium"
"asr.default_engine" = "faster-whisper"
"asr.default_model" = "tiny"
"asr.language" = "de"
"asr.timeout_seconds" = "1200"
"asr.whisper_cpp_program" = "/opt/new-whisper-cli"
"asr.default_transcribe_set" = "standard"
"transcription.threads" = "2"
"#,
        )?;

        migrate_legacy_configuration(directory.path(), &defaults_path)?;
        let migrated = fs::read_to_string(&defaults_path)?;
        let parsed: toml::Value = toml::from_str(&migrated)?;
        let values = parsed.get("values").and_then(toml::Value::as_table).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "values table missing")
        })?;
        assert_eq!(
            values.get("asr.default_engine").and_then(toml::Value::as_str),
            Some("faster-whisper")
        );
        assert_eq!(values.get("asr.default_model").and_then(toml::Value::as_str), Some("tiny"));
        assert_eq!(values.get("asr.language").and_then(toml::Value::as_str), Some("de"));
        assert_eq!(values.get("asr.timeout_seconds").and_then(toml::Value::as_str), Some("1200"));
        assert_eq!(
            values.get("asr.whisper_cpp_program").and_then(toml::Value::as_str),
            Some("/opt/new-whisper-cli")
        );
        assert_eq!(
            values.get("asr.default_transcribe_set").and_then(toml::Value::as_str),
            Some("standard")
        );
        assert_eq!(values.get("asr.legacy_model_reference").and_then(toml::Value::as_str), None);
        assert!(!directory.path().join("transcribe-sets/legacy-threads-2.toml").exists());
        Ok(())
    }

    #[test]
    fn logical_legacy_model_id_is_migrated_into_catalogue_preference()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempdir()?;
        let defaults_path =
            write_legacy_defaults(directory.path(), r#""transcription.model" = "medium""#)?;

        migrate_legacy_configuration(directory.path(), &defaults_path)?;
        let migrated = fs::read_to_string(&defaults_path)?;
        let parsed: toml::Value = toml::from_str(&migrated)?;
        let values = parsed.get("values").and_then(toml::Value::as_table).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "values table missing")
        })?;
        assert_eq!(values.get("asr.default_model").and_then(toml::Value::as_str), Some("medium"));
        assert_eq!(values.get("asr.legacy_model_reference").and_then(toml::Value::as_str), None);
        Ok(())
    }

    #[test]
    fn invalid_legacy_threads_do_not_modify_defaults_or_create_a_backup()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempdir()?;
        let defaults_path =
            write_legacy_defaults(directory.path(), r#""transcription.threads" = "0""#)?;
        let original = fs::read(&defaults_path)?;

        assert!(migrate_legacy_configuration(directory.path(), &defaults_path).is_err());
        assert_eq!(fs::read(&defaults_path)?, original);
        assert!(!directory.path().join("defaults.toml.pre-asr-v2.bak").exists());
        assert!(!directory.path().join("transcribe-sets/legacy-threads-0.toml").exists());
        Ok(())
    }

    #[test]
    fn invalid_modern_preferences_do_not_leave_a_migrated_thread_set()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempdir()?;
        let defaults_path = write_legacy_defaults(
            directory.path(),
            r#"
"transcription.threads" = "2"
"asr.timeout_seconds" = "0"
"#,
        )?;
        let original = fs::read(&defaults_path)?;

        assert!(migrate_legacy_configuration(directory.path(), &defaults_path).is_err());
        assert_eq!(fs::read(&defaults_path)?, original);
        assert!(!directory.path().join("transcribe-sets/legacy-threads-2.toml").exists());
        Ok(())
    }

    #[test]
    fn interrupted_windows_swap_is_restored_before_noop_detection()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempdir()?;
        let defaults_path = directory.path().join("defaults.toml");
        let swap_path = directory.path().join(".defaults.toml.asr-migrate.swap");
        fs::write(
            &swap_path,
            "schema_version = 2\n\n[values]\n\"asr.default_model\" = \"small\"\n",
        )?;

        let report = migrate_legacy_configuration(directory.path(), &defaults_path)?;
        assert!(!report.migrated);
        assert!(defaults_path.is_file());
        assert!(!swap_path.exists());
        let restored = fs::read_to_string(defaults_path)?;
        assert!(restored.contains("schema_version = 2"));
        Ok(())
    }

    #[test]
    fn migrates_removed_turbo_default_to_large_v3_idempotently()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempdir()?;
        let defaults_path = directory.path().join("defaults.toml");
        fs::write(
            &defaults_path,
            "schema_version = 2\n\n[values]\n\"asr.default_model\" = \"large-v3-turbo\"\n",
        )?;

        let first = migrate_legacy_configuration(directory.path(), &defaults_path)?;
        assert!(first.migrated);
        assert!(
            first
                .migrated_fields
                .iter()
                .any(|field| field.as_str() == "asr.default_model large-v3-turbo → large-v3")
        );
        let migrated: toml::Value = toml::from_str(&fs::read_to_string(&defaults_path)?)?;
        let values = migrated.get("values").and_then(toml::Value::as_table).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "values absente")
        })?;
        assert_eq!(values.get("asr.default_model").and_then(toml::Value::as_str), Some("large-v3"));
        assert!(directory.path().join("defaults.toml.pre-asr-v2.bak").is_file());

        let second = migrate_legacy_configuration(directory.path(), &defaults_path)?;
        assert!(!second.migrated);
        assert!(second.migrated_fields.is_empty());
        Ok(())
    }

    #[test]
    fn a_broken_defaults_file_is_explained_in_french_with_the_recovery_command()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let defaults_path = directory.path().join("defaults.toml");
        fs::write(&defaults_path, "schema_version = 2\n[values\n")?;
        let message = migrate_legacy_configuration(directory.path(), &defaults_path)
            .err()
            .ok_or("erreur attendue")?
            .to_string();
        assert!(message.contains("defaults.toml illisible (ligne 2"), "{message}");
        assert!(message.contains("nemo config defaults reset"), "{message}");
        assert!(!message.contains("TOML parse error") && !message.contains('\n'), "{message}");
        Ok(())
    }
}
