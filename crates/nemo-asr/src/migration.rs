//! Migration idempotente des anciennes préférences de transcription vers l'architecture ASR.
//!
//! La migration est exécutée avant le chargement des préférences par la CLI et NemoApp.
//! Elle conserve une copie du fichier source, ne modifie jamais le set intégré `standard`
//! et publie la nouvelle configuration seulement après avoir préparé le set personnalisé.

use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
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
const LEGACY_THREADS_SET_PREFIX: &str = "legacy-threads-";
/// Versions précédentes du set intégré `standard`, la plus ancienne d'abord.
/// Une copie `legacy-threads-N` identique à l'une d'elles n'a jamais été
/// modifiée par l'utilisateur : elle suit alors le `standard` courant.
const PREVIOUS_STANDARD_TOML: &[&str] = &[include_str!("../profiles/history/standard-0.5.toml")];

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
    #[error("configuration defaults TOML invalide : {0}")]
    Parse(#[from] toml::de::Error),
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
    let directory_metadata = match fs::symlink_metadata(config_directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // Un répertoire de configuration absent ne peut contenir ni fichier source
            // ni swap de reprise : c'est le cas normal d'une première installation.
            return Ok(AsrMigrationReport::default());
        }
        Err(source) => return Err(io_error(config_directory, source)),
    };
    if directory_metadata.file_type().is_symlink() || !directory_metadata.is_dir() {
        return Err(AsrMigrationError::Invalid(format!(
            "le répertoire de configuration doit être un dossier réel, non symbolique : {}",
            config_directory.display()
        )));
    }
    if defaults_path.parent() != Some(config_directory)
        || defaults_path.file_name().and_then(|name| name.to_str()) != Some("defaults.toml")
    {
        return Err(AsrMigrationError::Invalid(
            "le fichier de préférences doit être defaults.toml directement situé dans le répertoire de configuration Nemo"
                .to_owned(),
        ));
    }

    let lock_path = config_directory.join(".asr-config-migration.lock");
    reject_symlink_or_non_file_if_present(&lock_path)?;
    let mut lock_options = OpenOptions::new();
    lock_options.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        lock_options.mode(0o600);
    }
    let lock = lock_options.open(&lock_path).map_err(|source| io_error(&lock_path, source))?;
    lock.lock_exclusive().map_err(|source| io_error(&lock_path, source))?;

    let result = upgrade_untouched_legacy_thread_sets(config_directory).and_then(|upgraded| {
        let mut report = migrate_locked(config_directory, defaults_path)?;
        if !upgraded.is_empty() {
            report.migrated = true;
            report.migrated_fields.extend(upgraded);
        }
        Ok(report)
    });
    let unlock_result = FileExt::unlock(&lock).map_err(|source| io_error(&lock_path, source));
    result.and_then(|report| {
        unlock_result?;
        Ok(report)
    })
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
            defaults_path.display()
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
    let mut document: UserDefaultsFile = toml::from_str(source)?;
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
                "Transcribe Set ASR récent conservé ; ancienne préférence transcription.threads ignorée"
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
                    "impossible de migrer transcription.threads : le Transcribe Set intégré `standard` est invalide ({error})"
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
                    "transcription.threads → Transcribe Set personnalisé `{migrated_id}`"
                ));
            } else {
                report.migrated_fields.push(
                    "transcription.threads déjà identique au Transcribe Set standard".to_owned(),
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
    if let Some(engine) = next_values.get("asr.default_engine") {
        if !matches!(engine.as_str(), "faster-whisper" | "whisper.cpp") {
            return Err(AsrMigrationError::Invalid(format!(
                "asr.default_engine historique inconnu : `{engine}`"
            )));
        }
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
    // Le Transcribe Set n'est créé qu'après validation complète de la nouvelle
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
                target.display()
            )));
        }
        Ok(_) => {
            let existing = store.load(&id)?;
            if existing != expected {
                return Err(AsrMigrationError::Invalid(format!(
                    "un Transcribe Set `{id}` existe déjà avec un contenu différent ; aucun fichier n'a été écrasé"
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
fn legacy_thread_copy(base: &TranscribeSet, threads: usize) -> TranscribeSet {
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

/// Aligne sur le `standard` courant chaque copie `legacy-threads-N` restée
/// identique à une version précédente de `standard` ; ses threads sont
/// conservés. Une copie modifiée par l'utilisateur, ou illisible, n'est jamais
/// touchée. L'ancien fichier est sauvegardé à côté (`.pre-standard-update.bak`).
fn upgrade_untouched_legacy_thread_sets(
    config_directory: &Path,
) -> Result<Vec<String>, AsrMigrationError> {
    let root = config_directory.join("transcribe-sets");
    let metadata = match fs::symlink_metadata(&root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(io_error(&root, source)),
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        // Le magasin refusera ce répertoire avec un message explicite.
        return Ok(Vec::new());
    }
    let current = TranscribeSet::builtin_standard()?;
    let previous = PREVIOUS_STANDARD_TOML
        .iter()
        .map(|source| TranscribeSet::parse(source))
        .collect::<Result<Vec<_>, _>>()?;
    let store = TranscribeSetStore::new(&root);
    let mut ids = Vec::new();
    for entry in fs::read_dir(&root).map_err(|source| io_error(&root, source))? {
        let name = entry.map_err(|source| io_error(&root, source))?.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        // Un remplacement interrompu laisse `.<id>.toml.asr-migrate.swap`.
        let file = name
            .strip_prefix('.')
            .and_then(|rest| rest.strip_suffix(".asr-migrate.swap"))
            .unwrap_or(name);
        if let Some(id) = file.strip_suffix(".toml")
            && id.starts_with(LEGACY_THREADS_SET_PREFIX)
            && !ids.iter().any(|known| known == id)
        {
            ids.push(id.to_owned());
        }
    }
    ids.sort();

    let mut upgraded = Vec::new();
    for id in ids {
        recover_interrupted_replace(&root.join(format!("{id}.toml")))?;
        let Ok(existing) = store.load(&id) else {
            continue;
        };
        let threads = existing.common.execution.threads;
        if !previous.iter().any(|base| legacy_thread_copy(base, threads) == existing) {
            continue;
        }
        let next = legacy_thread_copy(&current, threads);
        if next == existing {
            continue;
        }
        next.validate()?;
        let path = root.join(format!("{id}.toml"));
        reject_symlink_or_non_file_if_present(&path)?;
        let original = fs::read(&path).map_err(|source| io_error(&path, source))?;
        write_backup(&path, &original, "pre-standard-update")?;
        atomic_replace(&path, next.to_toml()?.as_bytes())?;
        upgraded.push(format!(
            "Transcribe Set `{id}` aligné sur le `standard` actuel ({threads} threads conservés)"
        ));
    }
    Ok(upgraded)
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
                path.display()
            )))
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io_error(path, source)),
    }
}

/// Termine un remplacement interrompu entre ses deux renommages (Windows).
fn recover_interrupted_replace(path: &Path) -> Result<(), AsrMigrationError> {
    let file_name = path.file_name().and_then(|name| name.to_str()).ok_or_else(|| {
        AsrMigrationError::Invalid(format!("nom de fichier invalide : {}", path.display()))
    })?;
    let swap = path.with_file_name(format!(".{file_name}.asr-migrate.swap"));
    let current_exists = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(AsrMigrationError::Invalid(format!(
                "{file_name} doit être un fichier régulier non symbolique : {}",
                path.display()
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
                swap.display()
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
    write_backup(path, original, "pre-asr-v2")
}

/// Sauvegarde `original` à côté de `path`, sous `<fichier>.<suffixe>.bak`, ou
/// sous un nom horodaté si une autre sauvegarde occupe déjà ce nom.
fn write_backup(path: &Path, original: &[u8], suffix: &str) -> Result<(), AsrMigrationError> {
    let file_name = path.file_name().and_then(|name| name.to_str()).ok_or_else(|| {
        AsrMigrationError::Invalid(format!("nom de fichier invalide : {}", path.display()))
    })?;
    let mut backup = path.with_file_name(format!("{file_name}.{suffix}.bak"));
    if let Ok(existing) = fs::symlink_metadata(&backup) {
        if existing.file_type().is_symlink() || !existing.is_file() {
            return Err(AsrMigrationError::Invalid(format!(
                "la sauvegarde de migration existe mais n'est pas un fichier régulier : {}",
                backup.display()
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
    Ok(())
}

fn atomic_replace_defaults(path: &Path, contents: &[u8]) -> Result<(), AsrMigrationError> {
    atomic_replace(path, contents)
}

/// Remplace `path` sans jamais laisser de fichier tronqué : écriture complète
/// d'un fichier temporaire voisin, puis renommage.
fn atomic_replace(path: &Path, contents: &[u8]) -> Result<(), AsrMigrationError> {
    let parent = path.parent().ok_or_else(|| {
        AsrMigrationError::Invalid(format!("répertoire parent absent : {}", path.display()))
    })?;
    let file_name = path.file_name().and_then(|name| name.to_str()).ok_or_else(|| {
        AsrMigrationError::Invalid(format!("nom de fichier invalide : {}", path.display()))
    })?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|source| {
            AsrMigrationError::Invalid(format!("horloge système indisponible : {source}"))
        })?
        .as_nanos();
    let temporary =
        parent.join(format!(".{file_name}.asr-migrate-{}-{nonce}.partial", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| -> Result<(), AsrMigrationError> {
        let mut file = options.open(&temporary).map_err(|source| io_error(&temporary, source))?;
        file.write_all(contents).map_err(|source| io_error(&temporary, source))?;
        file.sync_all().map_err(|source| io_error(&temporary, source))?;

        #[cfg(windows)]
        {
            let swap = path.with_file_name(format!(".{file_name}.asr-migrate.swap"));
            fs::rename(path, &swap).map_err(|source| io_error(path, source))?;
            if let Err(source) = fs::rename(&temporary, path) {
                let _restore = fs::rename(&swap, path);
                return Err(io_error(path, source));
            }
            fs::remove_file(&swap).map_err(|source| io_error(&swap, source))?;
        }
        #[cfg(not(windows))]
        {
            fs::rename(&temporary, path).map_err(|source| io_error(path, source))?;
        }
        if let Ok(directory) = File::open(parent) {
            let _sync_directory = directory.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _remove_temporary = fs::remove_file(&temporary);
    }
    result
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

    /// Copie `legacy-threads-N` telle qu'une migration 0.5.x l'a écrite.
    fn write_untouched_legacy_copy(
        directory: &Path,
        threads: usize,
    ) -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
        let base = crate::TranscribeSet::parse(super::PREVIOUS_STANDARD_TOML[0])?;
        let copy = super::legacy_thread_copy(&base, threads);
        let sets = directory.join("transcribe-sets");
        fs::create_dir_all(&sets)?;
        let path = sets.join(format!("legacy-threads-{threads}.toml"));
        fs::write(&path, copy.to_toml()?)?;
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

    #[test]
    fn an_untouched_legacy_copy_follows_the_current_standard_and_keeps_its_threads()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempdir()?;
        let legacy_path = write_untouched_legacy_copy(directory.path(), 8)?;
        let original = fs::read(&legacy_path)?;
        let defaults_path = write_current_defaults(directory.path(), "legacy-threads-8")?;

        let report = migrate_legacy_configuration(directory.path(), &defaults_path)?;
        assert!(report.migrated);
        assert!(report.migrated_fields.iter().any(|field| field.contains("legacy-threads-8")));

        let store = TranscribeSetStore::new(directory.path().join("transcribe-sets"));
        let upgraded = store.load("legacy-threads-8")?;
        let expected = super::legacy_thread_copy(&crate::TranscribeSet::builtin_standard()?, 8);
        assert_eq!(upgraded, expected);
        assert_eq!(upgraded.common.execution.threads, 8);
        assert!(upgraded.engine_options(AsrEngineId::FasterWhisper)?["vad_filter"] == true);
        // L'ancienne copie reste disponible, hors de la liste des sets.
        let backup = legacy_path.with_file_name("legacy-threads-8.toml.pre-standard-update.bak");
        assert_eq!(fs::read(backup)?, original);
        assert_eq!(store.list()?.len(), 2);

        // Deuxième passage : rien à faire, rien à signaler.
        let again = migrate_legacy_configuration(directory.path(), &defaults_path)?;
        assert!(!again.migrated);
        assert_eq!(store.load("legacy-threads-8")?, expected);
        Ok(())
    }

    #[test]
    fn a_legacy_copy_edited_by_the_user_is_never_upgraded() -> Result<(), Box<dyn std::error::Error>>
    {
        let directory = tempdir()?;
        let legacy_path = write_untouched_legacy_copy(directory.path(), 8)?;
        let edited = fs::read_to_string(&legacy_path)?.replace("beam_size = 5", "beam_size = 3");
        fs::write(&legacy_path, &edited)?;
        let defaults_path = write_current_defaults(directory.path(), "legacy-threads-8")?;

        let report = migrate_legacy_configuration(directory.path(), &defaults_path)?;
        assert!(!report.migrated);
        assert_eq!(fs::read_to_string(&legacy_path)?, edited);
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
}
