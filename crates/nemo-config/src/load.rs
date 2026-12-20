//! Chargement des defaults : analyse, fichiers externes ou installés, instance partagée.

use std::{collections::BTreeMap, fs, path::Path, sync::OnceLock};

use directories::ProjectDirs;
use serde::Deserialize;

use crate::{
    DefaultsError, DefaultsFile,
    legacy::{
        migrate_legacy_llm_defaults, strip_retired_audio_defaults, strip_retired_provider_defaults,
    },
    paths::user_config_directory,
};

pub(crate) const EMBEDDED_DEFAULTS: &str = include_str!("../../../config/defaults.json");
const MAX_DEFAULTS_BYTES: u64 = 1024 * 1024;

static DEFAULTS: OnceLock<Result<DefaultsFile, String>> = OnceLock::new();

impl DefaultsFile {
    /// Parse un JSON et valide l'ensemble des valeurs avant de le rendre accessible.
    pub fn parse(source: &str) -> Result<Self, DefaultsError> {
        let mut value: serde_json::Value = serde_json::from_str(source)
            .map_err(|error| DefaultsError::Invalid(error.to_string()))?;
        strip_retired_provider_defaults(&mut value);
        strip_retired_audio_defaults(&mut value);
        migrate_legacy_llm_defaults(&mut value)?;
        let defaults: Self = serde_json::from_value(value)
            .map_err(|error| DefaultsError::Invalid(error.to_string()))?;
        defaults.validate()?;
        Ok(defaults)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct UserDefaultsFile {
    schema_version: u32,
    #[serde(default)]
    values: BTreeMap<String, String>,
}

/// Charge les surcharges non secrètes du fichier `defaults.toml`.
///
/// La configuration est lue sans dépendance au crate CLI afin que l'application puisse
/// résoudre le même moteur/modèle/set que `nemo config defaults`. Les clés autres que
/// `asr.*` sont conservées mais ignorées par `AsrPreferences`.
pub fn load_user_default_overrides() -> Result<BTreeMap<String, String>, DefaultsError> {
    let path = user_config_directory()?.join("defaults.toml");
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(BTreeMap::new());
        }
        Err(source) => return Err(DefaultsError::Read { path, source }),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(DefaultsError::Invalid(format!(
            "les defaults utilisateur doivent être un fichier régulier non symbolique : {}",
            path.display()
        )));
    }
    if metadata.len() > MAX_DEFAULTS_BYTES {
        return Err(DefaultsError::Invalid(format!(
            "le fichier defaults utilisateur dépasse {MAX_DEFAULTS_BYTES} octets"
        )));
    }
    let raw = fs::read_to_string(&path)
        .map_err(|source| DefaultsError::Read { path: path.clone(), source })?;
    let parsed: UserDefaultsFile = toml::from_str(&raw).map_err(|error| {
        DefaultsError::Invalid(format!(
            "analyse des defaults utilisateur {} : {error}",
            path.display()
        ))
    })?;
    if parsed.schema_version != 2 {
        return Err(DefaultsError::Invalid(format!(
            "version des defaults utilisateur {} non prise en charge (attendue 2) ; relance Nemo pour appliquer la migration ASR si ce fichier provient d’une ancienne version",
            parsed.schema_version
        )));
    }
    if parsed.values.len() > 256
        || parsed.values.iter().any(|(key, value)| {
            key.trim().is_empty()
                || key.len() > 128
                || value.trim().is_empty()
                || value.len() > 2_048
                || value.chars().any(char::is_control)
        })
    {
        return Err(DefaultsError::Invalid(
            "les valeurs des defaults utilisateur sont vides, trop longues ou invalides".to_owned(),
        ));
    }
    Ok(parsed.values)
}

/// L'analyse et les éventuelles lectures disque ne se produisent qu'une seule fois.
pub fn initialize() -> Result<&'static DefaultsFile, DefaultsError> {
    let result = DEFAULTS.get_or_init(load_defaults);
    match result {
        Ok(defaults) => Ok(defaults),
        Err(message) => Err(DefaultsError::Invalid(message.clone())),
    }
}

/// Accès partagé à la même instance immuable dans tous les crates.
///
/// Les exécutables doivent appeler [`initialize`] au démarrage pour transformer
/// une erreur de configuration en message explicite plutôt qu'en panic.
#[must_use]
pub fn defaults() -> &'static DefaultsFile {
    match initialize() {
        Ok(defaults) => defaults,
        Err(error) => panic!("{error}"),
    }
}

/// Analyse un fichier externe, utile pour les commandes de diagnostic et les tests.
pub fn load_from_path(path: &Path) -> Result<DefaultsFile, DefaultsError> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|source| DefaultsError::Read { path: path.to_path_buf(), source })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(DefaultsError::Invalid(format!(
            "le fichier doit être régulier et non symbolique : {}",
            path.display()
        )));
    }
    if metadata.len() > MAX_DEFAULTS_BYTES {
        return Err(DefaultsError::Invalid(format!(
            "le fichier dépasse {MAX_DEFAULTS_BYTES} octets"
        )));
    }
    let raw = fs::read_to_string(path)
        .map_err(|source| DefaultsError::Read { path: path.to_path_buf(), source })?;
    DefaultsFile::parse(&raw)
}

pub(crate) fn merge_embedded_user_defaults(installed: &mut DefaultsFile) -> Result<(), String> {
    let embedded = DefaultsFile::parse(EMBEDDED_DEFAULTS).map_err(|error| error.to_string())?;
    for (key, value) in embedded.user_defaults {
        installed.user_defaults.entry(key).or_insert(value);
    }
    installed.validate().map_err(|error| error.to_string())
}

fn load_defaults() -> Result<DefaultsFile, String> {
    if let Some(path) = std::env::var_os("NEMO_DEFAULTS_PATH") {
        let mut installed = load_from_path(Path::new(&path)).map_err(|error| error.to_string())?;
        merge_embedded_user_defaults(&mut installed)?;
        return Ok(installed);
    }
    if let Some(project_dirs) = ProjectDirs::from("org", "Nemo", "Nemo") {
        let installed_path = project_dirs.data_dir().join("defaults.json");
        match fs::symlink_metadata(&installed_path) {
            Ok(_) => {
                let mut installed =
                    load_from_path(&installed_path).map_err(|error| error.to_string())?;
                merge_embedded_user_defaults(&mut installed)?;
                return Ok(installed);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!("inspection de {} : {error}", installed_path.display()));
            }
        }
    }
    DefaultsFile::parse(EMBEDDED_DEFAULTS).map_err(|error| error.to_string())
}
