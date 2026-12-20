use super::*;

/// Store de la configuration IA d'un répertoire de configuration Nemo.
///
/// La configuration vit dans `ai/providers.toml` et appartient à `nemo-ai` ;
/// l'ancien `providers.toml` n'est lu qu'une fois pour la migration, sans être modifié.
pub(crate) fn provider_config_store_in(config_directory: &Path) -> AiConfigStore {
    AiConfigStore::new(config_directory.join("ai").join("providers.toml"))
        .with_legacy_path(config_directory.join("providers.toml"))
}

pub(crate) fn load_provider_registry(store: &AiConfigStore) -> Result<ProviderRegistry> {
    Ok(store.load().context("lecture de la configuration des fournisseurs IA")?.providers)
}

pub(crate) fn save_provider_registry(
    store: &AiConfigStore,
    registry: &ProviderRegistry,
) -> Result<()> {
    let config =
        AiConfig { schema_version: AiConfig::CURRENT_SCHEMA_VERSION, providers: registry.clone() };
    store.save(&config).context("enregistrement de la configuration des fournisseurs IA")
}

mod connections;
mod credentials;
mod doctor;
mod limits;
mod models;
mod profile;
mod refresh;
mod runtime;
mod summary;

pub(crate) use connections::*;
pub(crate) use credentials::*;
pub(crate) use doctor::provider_doctor_checks;
pub(crate) use limits::*;
pub(crate) use models::*;
pub(crate) use profile::*;
pub(crate) use refresh::*;
pub(crate) use runtime::*;
pub(crate) use summary::*;
