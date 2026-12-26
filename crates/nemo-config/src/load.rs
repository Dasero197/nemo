//! Chargement des defaults : analyse, fichiers externes ou installés, instance partagée.

use std::{collections::BTreeMap, fs, path::Path, sync::OnceLock};

use directories::ProjectDirs;

use crate::{
    DefaultsError, DefaultsFile,
    legacy::{
        fill_missing_keys, migrate_legacy_llm_defaults, rename_legacy_keys,
        strip_retired_audio_defaults, strip_retired_provider_defaults,
    },
    paths::user_config_directory,
};

pub(crate) const EMBEDDED_DEFAULTS: &str = include_str!("../../../config/defaults.json");
const MAX_DEFAULTS_BYTES: u64 = 1024 * 1024;

static DEFAULTS: OnceLock<Result<DefaultsFile, String>> = OnceLock::new();

impl DefaultsFile {
    /// Parse un JSON et valide l'ensemble des valeurs avant de le rendre accessible.
    ///
    /// Un fichier écrit par une version antérieure est d'abord normalisé (réglages
    /// retirés ignorés, bloc `llm` migré puis retiré, anciens noms renommés), puis complété
    /// par les clés du fichier embarqué qu'il ne contient pas. Un profil audio
    /// personnalisé par des clés retirées est gardé dans
    /// [`DefaultsFile::retired_audio_profile`].
    pub fn parse(source: &str) -> Result<Self, DefaultsError> {
        let mut value: serde_json::Value = serde_json::from_str(source)
            .map_err(|error| DefaultsError::Invalid(describe_json_error(&error)))?;
        strip_retired_provider_defaults(&mut value);
        let retired_audio_profile = strip_retired_audio_defaults(&mut value);
        migrate_legacy_llm_defaults(&mut value)?;
        rename_legacy_keys(&mut value)?;
        let embedded: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)
            .map_err(|error| DefaultsError::Invalid(format!("defaults embarqués : {error}")))?;
        fill_missing_keys(&mut value, &embedded);
        let mut defaults: Self = serde_json::from_value(value)
            .map_err(|error| DefaultsError::Invalid(error.to_string()))?;
        defaults.validate()?;
        defaults.retired_audio_profile = retired_audio_profile;
        Ok(defaults)
    }
}

/// Charge les surcharges non secrètes du fichier `defaults.toml`, validées.
///
/// La configuration est lue sans dépendance au crate CLI afin que l'application puisse
/// résoudre le même moteur/modèle/set que `nemo config defaults`, avec le même
/// chargeur que la CLI (`load_user_defaults`).
pub fn load_user_default_overrides() -> Result<BTreeMap<String, String>, DefaultsError> {
    let path = user_config_directory()?.join("defaults.toml");
    Ok(crate::load_user_defaults(&path)?.values)
}

/// L'analyse et les éventuelles lectures disque ne se produisent qu'une seule fois.
pub fn initialize() -> Result<&'static DefaultsFile, DefaultsError> {
    let result = DEFAULTS.get_or_init(load_defaults);
    match result {
        Ok(defaults) => Ok(defaults),
        Err(message) => Err(DefaultsError::Loaded(message.clone())),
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
    let raw = match nemo_fs::read_bounded_to_string(path, MAX_DEFAULTS_BYTES) {
        Ok(Some(raw)) => raw,
        Ok(None) => {
            return Err(DefaultsError::Read {
                path: path.to_path_buf(),
                source: std::io::Error::new(std::io::ErrorKind::NotFound, "fichier introuvable"),
            });
        }
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::InvalidInput | std::io::ErrorKind::InvalidData
            ) =>
        {
            return Err(DefaultsError::Invalid(format!("fichier {} : {error}", path.display())));
        }
        Err(source) => return Err(DefaultsError::Read { path: path.to_path_buf(), source }),
    };
    DefaultsFile::parse(&raw).map_err(|error| match error {
        DefaultsError::Invalid(detail) => {
            DefaultsError::Invalid(format!("fichier {} : {detail}", path.display()))
        }
        other => other,
    })
}

/// Décrit une erreur d'analyse JSON en français, avec sa position.
fn describe_json_error(error: &serde_json::Error) -> String {
    let reason = match error.classify() {
        serde_json::error::Category::Eof => "le fichier se termine trop tôt",
        serde_json::error::Category::Syntax => "JSON mal formé",
        serde_json::error::Category::Data => "valeur inattendue",
        serde_json::error::Category::Io => "lecture impossible",
    };
    format!("{reason} (ligne {}, colonne {})", error.line(), error.column())
}

fn load_defaults() -> Result<DefaultsFile, String> {
    if let Some(path) = std::env::var_os("NEMO_DEFAULTS_PATH") {
        return load_from_path(Path::new(&path)).map_err(|error| error.to_string());
    }
    if let Some(project_dirs) = ProjectDirs::from("org", "Nemo", "Nemo") {
        let installed_path = project_dirs.data_dir().join("defaults.json");
        match fs::symlink_metadata(&installed_path) {
            Ok(_) => {
                return load_from_path(&installed_path).map_err(|error| error.to_string());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!("inspection de {} : {error}", installed_path.display()));
            }
        }
    }
    DefaultsFile::parse(EMBEDDED_DEFAULTS).map_err(|error| error.to_string())
}
