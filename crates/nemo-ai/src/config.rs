//! Lecture et écriture de la configuration propre aux providers IA.
use std::{fs, path::{Path, PathBuf}};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{ProviderConfigError, ProviderRegistry};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiConfig {
    pub schema_version: u32,
    #[serde(default)]
    pub providers: ProviderRegistry,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self { schema_version: Self::CURRENT_SCHEMA_VERSION, providers: ProviderRegistry::default() }
    }
}

impl AiConfig {
    pub const CURRENT_SCHEMA_VERSION: u32 = 1;

    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        if self.schema_version != Self::CURRENT_SCHEMA_VERSION {
            return Err(ProviderConfigError::Invalid(format!(
                "version de configuration IA {} non prise en charge", self.schema_version
            )));
        }
        self.providers.validate()
    }
}

/// Store atomique d'un fichier TOML de configuration des providers.
pub struct AiConfigStore { path: PathBuf }

impl AiConfigStore {
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self { Self { path: path.into() } }

    /// Chemin standard dans le répertoire de configuration Nemo de l'utilisateur.
    pub fn user_default() -> Result<Self, ProviderConfigError> {
        let root = nemo_config::user_config_directory()
            .map_err(|error| ProviderConfigError::Invalid(error.to_string()))?;
        Ok(Self::new(root.join("ai").join("providers.toml")))
    }

    pub fn load(&self) -> Result<AiConfig, ProviderConfigError> {
        match fs::symlink_metadata(&self.path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(AiConfig::default()),
            Err(error) => return Err(ProviderConfigError::Invalid(format!("inspection de la configuration IA : {error}"))),
            Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
                return Err(ProviderConfigError::Invalid("le fichier de configuration IA doit être un fichier régulier".to_owned()));
            }
            Ok(_) => {}
        }
        let raw = fs::read_to_string(&self.path)
            .map_err(|error| ProviderConfigError::Invalid(format!("lecture de la configuration IA : {error}")))?;
        let mut config: AiConfig = toml::from_str(&raw)
            .map_err(|error| ProviderConfigError::Invalid(format!("configuration IA illisible : {error}")))?;
        config.providers.migrate_legacy_schema()?;
        config.validate()?;
        Ok(config)
    }

    pub fn save(&self, config: &AiConfig) -> Result<(), ProviderConfigError> {
        config.validate()?;
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|error| ProviderConfigError::Invalid(format!("création du répertoire de configuration IA : {error}")))?;
            let metadata = fs::symlink_metadata(parent).map_err(|error| ProviderConfigError::Invalid(format!("inspection du répertoire de configuration IA : {error}")))?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(ProviderConfigError::Invalid("le répertoire de configuration IA doit être un répertoire réel".to_owned()));
            }
        }
        if let Ok(metadata) = fs::symlink_metadata(&self.path) {
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                return Err(ProviderConfigError::Invalid("refus d'écraser un chemin de configuration IA non régulier".to_owned()));
            }
        }
        let serialized = toml::to_string_pretty(config)
            .map_err(|error| ProviderConfigError::Invalid(format!("sérialisation de la configuration IA : {error}")))?;
        let temporary = temporary_path(&self.path);
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temporary)
            .map_err(|error| ProviderConfigError::Invalid(format!("création temporaire de la configuration IA : {error}")))?;
        use std::io::Write;
        file.write_all(serialized.as_bytes()).map_err(|error| ProviderConfigError::Invalid(format!("écriture de la configuration IA : {error}")))?;
        file.sync_all().map_err(|error| ProviderConfigError::Invalid(format!("synchronisation de la configuration IA : {error}")))?;
        fs::rename(&temporary, &self.path).map_err(|error| ProviderConfigError::Invalid(format!("publication de la configuration IA : {error}")))?;
        Ok(())
    }
}

fn temporary_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.{}.partial", std::process::id(), Uuid::now_v7()));
    path.with_file_name(name)
}
