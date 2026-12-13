//! Lecture et écriture de la configuration propre aux providers IA.
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{ProviderConfigError, ProviderRegistry};

mod fs_guard;
mod migration;
mod store;

const MAX_AI_CONFIG_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiConfig {
    pub schema_version: u32,
    #[serde(default)]
    pub providers: ProviderRegistry,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            schema_version: Self::CURRENT_SCHEMA_VERSION,
            providers: ProviderRegistry::default(),
        }
    }
}

impl AiConfig {
    pub const CURRENT_SCHEMA_VERSION: u32 = 1;

    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        if self.schema_version != Self::CURRENT_SCHEMA_VERSION {
            return Err(ProviderConfigError::Invalid(format!(
                "version de configuration IA {} non prise en charge",
                self.schema_version
            )));
        }
        self.providers.validate()
    }
}

/// Store atomique d'un fichier TOML de configuration des providers.
pub struct AiConfigStore {
    path: PathBuf,
    legacy_path: Option<PathBuf>,
}

#[cfg(test)]
mod tests;
