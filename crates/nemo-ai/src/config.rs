//! Lecture et écriture de la configuration propre aux providers IA.
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::{ProviderConfigError, ProviderRegistry, SecretStore};

mod backup;
mod bindings;
mod fs_guard;
mod keys;
mod migration;
mod store;

pub use backup::RegistryBackup;
pub use bindings::{
    CredentialCleanup, KeptKey, KeySlotOwner, KeyTarget, LedgerReport, LeftKey, RemovedKey,
};
pub(crate) use bindings::{connection_slot, provider_slot};
pub use keys::{
    DetachKey, DetachedCredential, FormerOwnKey, KeyInventory, Rebinding, StoredCredentialResolver,
    StoredKey, StoredKeyOrigin, StoredKeyState,
};

const MAX_AI_CONFIG_BYTES: u64 = 1024 * 1024;

/// Ce qu'une modification du registre a fait autour du fichier.
#[derive(Debug, Default)]
pub struct UpdateReport {
    /// Sort des clés que la modification a déplacées ou laissées.
    pub credentials: CredentialCleanup,
    /// Copie prise avant un retrait de profil ou de connexion.
    pub backup: Option<RegistryBackup>,
    /// Les liaisons de clés n'ont pas pu être écrites après la publication du
    /// registre : la modification a bien eu lieu, des clés marquées « à retirer »
    /// peuvent rester signalées jusqu'à la prochaine écriture réussie.
    pub bindings_error: Option<String>,
}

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

    /// Noms des variables d'identifiant que la configuration désigne, pour les
    /// profils comme pour les connexions, sans doublon et sans lire aucune valeur.
    /// L'appelant s'en sert pour les cacher aux outils qu'il lance.
    #[must_use]
    pub fn credential_variable_names(&self) -> Vec<String> {
        self.providers.credential_variable_names()
    }
}

/// Store atomique d'un fichier TOML de configuration des providers, et des
/// clés que ses profils et connexions lisent dans le trousseau.
pub struct AiConfigStore {
    path: PathBuf,
    legacy_path: Option<PathBuf>,
    lock_wait: std::time::Duration,
    secrets: Arc<dyn SecretStore>,
}

#[cfg(test)]
mod key_tests;
#[cfg(test)]
mod tests;
