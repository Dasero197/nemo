//! Clés des fournisseurs, toujours rapportées à leur cible : lecture,
//! enregistrement, copie, suppression et nouvelle liaison.
//!
//! Toute écriture passe par le verrou du registre et suit la même règle :
//! une clé liée à une autre cible est d'abord retirée (ou l'opération
//! s'arrête), la nouvelle est écrite et relue, puis liée à la cible actuelle.
//! Une interruption entre l'écriture et la liaison laisse une entrée sans
//! liaison qui contient la bonne clé : elle reste acceptée.
use std::sync::Arc;

use super::{
    bindings::{BINDINGS_FILE, CredentialBindings, KeyTarget, connection_slot, provider_slot},
    fs_guard::config_parent,
    *,
};
use crate::providers::credentials::{
    KeyringRead, checked_credential, connection_account, credential_inspection, environment_value,
    invalid_account, profile_keyring_account, provider_account, read_account,
    resolve_connection_sources, resolve_credential_sources, store_account_credential,
};
use crate::{
    CredentialResolver, ProviderConnection, ProviderCredentialInspection, ProviderProfile,
    SecretStore,
};

/// Lit les clés en respectant leurs liaisons : une clé saisie pour une autre
/// cible que celle du profil n'est jamais lue, donc jamais envoyée.
#[derive(Clone)]
pub struct StoredCredentialResolver {
    secrets: Arc<dyn SecretStore>,
    bindings: PathBuf,
}

impl std::fmt::Debug for StoredCredentialResolver {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StoredCredentialResolver")
            .field("bindings", &self.bindings)
            .finish_non_exhaustive()
    }
}

impl StoredCredentialResolver {
    /// Une entrée liée ailleurs n'est dite refusée que si une clé y est
    /// vraiment : sa valeur sert à le savoir, puis est jetée sans être rendue.
    /// Une liaison sans clé (jamais saisie, déjà retirée) se lit comme absente.
    fn read(&self, slot: &str, target: &KeyTarget) -> Result<KeyringRead, ProviderConfigError> {
        let bindings = CredentialBindings::load(&self.bindings)?;
        let read = KeyringRead::from_store(read_account(&*self.secrets, slot));
        Ok(match (bindings.refusal(slot, target), read) {
            (Some(bound), KeyringRead::Value(_)) => KeyringRead::Refused(bound),
            (_, read) => read,
        })
    }

    /// Clé d'une connexion, pour les appels qui précèdent tout profil.
    pub fn resolve_connection(
        &self,
        connection: &ProviderConnection,
    ) -> Result<Option<String>, ProviderConfigError> {
        let slot = connection_account(&connection.id)?;
        let read = self.read(&slot, &KeyTarget::of_connection(connection))?;
        let environment = environment_value(connection.credential_env.as_deref())?;
        resolve_connection_sources(connection, read, environment)
    }

    /// Diagnostic de la clé d'un profil, sans sa valeur.
    #[must_use]
    pub fn inspect_profile(&self, profile: &ProviderProfile) -> ProviderCredentialInspection {
        let read = profile_keyring_account(profile)
            .and_then(|slot| self.read(&slot, &KeyTarget::of_profile(profile)))
            .unwrap_or_else(|error| KeyringRead::Failed(invalid_account(&error)));
        credential_inspection(read, profile.credential_env.clone(), profile.connection.clone())
    }

    /// Diagnostic de la clé d'une connexion, sans sa valeur.
    #[must_use]
    pub fn inspect_connection(
        &self,
        connection: &ProviderConnection,
    ) -> ProviderCredentialInspection {
        let read = connection_account(&connection.id)
            .and_then(|slot| self.read(&slot, &KeyTarget::of_connection(connection)))
            .unwrap_or_else(|error| KeyringRead::Failed(invalid_account(&error)));
        credential_inspection(read, connection.credential_env.clone(), Some(connection.id.clone()))
    }

    /// Le profil a-t-il une clé propre utilisable pour sa cible actuelle ?
    pub fn has_own_credential(
        &self,
        profile: &ProviderProfile,
    ) -> Result<bool, ProviderConfigError> {
        let slot = provider_account(&profile.id)?;
        match self.read(&slot, &KeyTarget::of_profile(profile))? {
            KeyringRead::Value(_) => Ok(true),
            KeyringRead::Missing | KeyringRead::Refused(_) => Ok(false),
            KeyringRead::Failed(error) => Err(ProviderConfigError::CredentialStore(error)),
        }
    }
}

impl CredentialResolver for StoredCredentialResolver {
    fn resolve(&self, profile: &ProviderProfile) -> Result<Option<String>, ProviderConfigError> {
        let slot = profile_keyring_account(profile)?;
        let read = self.read(&slot, &KeyTarget::of_profile(profile))?;
        let environment = match &read {
            KeyringRead::Value(value) if !value.trim().is_empty() => None,
            _ => environment_value(profile.credential_env.as_deref())?,
        };
        resolve_credential_sources(profile, read, environment)
    }
}

/// Liaison d'une clé à déplacer vers la cible actuelle de son propriétaire.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Rebinding {
    pub slot: String,
    /// Cible notée jusqu'ici ; `None` pour une clé jamais liée.
    pub previous: Option<KeyTarget>,
    pub target: KeyTarget,
}

impl AiConfigStore {
    /// Coffre des clés utilisé à la place du trousseau du système (tests,
    /// intégrateurs).
    #[must_use]
    pub fn with_secret_store(mut self, secrets: Arc<dyn SecretStore>) -> Self {
        self.secrets = secrets;
        self
    }

    pub(super) fn bindings_path(&self) -> PathBuf {
        config_parent(&self.path).join(BINDINGS_FILE)
    }

    /// Lecteur des clés de ce registre.
    #[must_use]
    pub fn credential_resolver(&self) -> StoredCredentialResolver {
        StoredCredentialResolver {
            secrets: Arc::clone(&self.secrets),
            bindings: self.bindings_path(),
        }
    }

    /// Enregistre la clé propre d'un profil, liée à sa cible actuelle.
    pub fn store_profile_credential(
        &self,
        profile_id: &str,
        credential: &str,
    ) -> Result<(), ProviderConfigError> {
        let credential = checked_credential(credential)?;
        let _lock = self.lock()?;
        let config = self.load()?;
        let profile = own_key_profile(&config, profile_id)?;
        let mut bindings = CredentialBindings::load(&self.bindings_path())?;
        self.store_bound(
            &mut bindings,
            &provider_slot(profile_id),
            &KeyTarget::of_profile(profile),
            credential,
        )
    }

    /// Enregistre la clé d'une connexion partagée, liée à sa cible actuelle.
    pub fn store_connection_credential(
        &self,
        connection_id: &str,
        credential: &str,
    ) -> Result<(), ProviderConfigError> {
        let credential = checked_credential(credential)?;
        let _lock = self.lock()?;
        let config = self.load()?;
        let connection = config_connection(&config, connection_id)?;
        let mut bindings = CredentialBindings::load(&self.bindings_path())?;
        self.store_bound(
            &mut bindings,
            &connection_slot(connection_id),
            &KeyTarget::of_connection(connection),
            credential,
        )
    }

    /// Recopie la clé propre d'un profil dans une connexion, sans l'afficher.
    /// Seule une clé saisie pour l'adresse de la connexion est recopiée ;
    /// `false` si le profil n'a aucune clé propre.
    pub fn copy_profile_credential_to_connection(
        &self,
        profile_id: &str,
        connection_id: &str,
    ) -> Result<bool, ProviderConfigError> {
        let _lock = self.lock()?;
        let config = self.load()?;
        let profile = config
            .providers
            .get(profile_id)
            .ok_or_else(|| ProviderConfigError::NotFound(profile_id.to_owned()))?;
        let connection = config_connection(&config, connection_id)?;
        let target = KeyTarget::of_connection(connection);
        let source = provider_account(profile_id)?;
        let mut bindings = CredentialBindings::load(&self.bindings_path())?;
        let source_target = match bindings.get(&source) {
            Some(binding) => binding.target(),
            None if profile.connection.is_none() => KeyTarget::of_profile(profile),
            None => {
                return Err(ProviderConfigError::Invalid(format!(
                    "la clé propre de `{profile_id}` date d'avant son rattachement à une connexion : son adresse est inconnue, elle n'est pas recopiée"
                )));
            }
        };
        if source_target != target {
            return Err(ProviderConfigError::CredentialBoundElsewhere {
                owner: profile_id.to_owned(),
                bound_url: source_target.base_url,
                live_url: target.base_url,
            });
        }
        let Some(value) =
            read_account(&*self.secrets, &source).map_err(ProviderConfigError::CredentialStore)?
        else {
            return Ok(false);
        };
        self.store_bound(&mut bindings, &connection_slot(connection_id), &target, &value)?;
        Ok(true)
    }

    /// Recopie la clé d'une connexion dans l'entrée propre d'un profil détaché,
    /// sans l'afficher, si le profil vise la même cible. `false` si la connexion
    /// n'a aucune clé.
    pub fn copy_connection_credential_to_profile(
        &self,
        connection_id: &str,
        profile_id: &str,
    ) -> Result<bool, ProviderConfigError> {
        let _lock = self.lock()?;
        let config = self.load()?;
        let connection = config_connection(&config, connection_id)?;
        let profile = own_key_profile(&config, profile_id)?;
        let source = connection_slot(connection_id);
        let mut bindings = CredentialBindings::load(&self.bindings_path())?;
        let connection_target = KeyTarget::of_connection(connection);
        let target = KeyTarget::of_profile(profile);
        let bound = bindings.refusal(&source, &connection_target).unwrap_or(connection_target);
        if bound != target {
            return Err(ProviderConfigError::CredentialBoundElsewhere {
                owner: connection_id.to_owned(),
                bound_url: bound.base_url,
                live_url: target.base_url,
            });
        }
        let Some(value) =
            read_account(&*self.secrets, &source).map_err(ProviderConfigError::CredentialStore)?
        else {
            return Ok(false);
        };
        self.store_bound(&mut bindings, &provider_slot(profile_id), &target, &value)?;
        Ok(true)
    }

    /// Retire la clé propre d'un profil, qu'il existe encore ou non. `false`
    /// si aucune clé n'était enregistrée.
    pub fn delete_profile_credential(&self, profile_id: &str) -> Result<bool, ProviderConfigError> {
        self.delete_slot(&provider_account(profile_id)?)
    }

    /// Retire la clé d'une connexion, qu'elle existe encore ou non.
    pub fn delete_connection_credential(
        &self,
        connection_id: &str,
    ) -> Result<bool, ProviderConfigError> {
        self.delete_slot(&connection_account(connection_id)?)
    }

    /// Liaison actuelle de la clé propre d'un profil et cible qu'elle prendrait.
    pub fn profile_rebinding(&self, profile_id: &str) -> Result<Rebinding, ProviderConfigError> {
        let config = self.load()?;
        let profile = own_key_profile(&config, profile_id)?;
        self.rebinding(provider_slot(profile_id), KeyTarget::of_profile(profile))
    }

    /// Liaison actuelle de la clé d'une connexion et cible qu'elle prendrait.
    pub fn connection_rebinding(
        &self,
        connection_id: &str,
    ) -> Result<Rebinding, ProviderConfigError> {
        let config = self.load()?;
        let connection = config_connection(&config, connection_id)?;
        self.rebinding(connection_slot(connection_id), KeyTarget::of_connection(connection))
    }

    /// Lie la clé déjà enregistrée à la cible actuelle de son propriétaire,
    /// telle que [`profile_rebinding`](Self::profile_rebinding) ou
    /// [`connection_rebinding`](Self::connection_rebinding) l'a décrite. Si la
    /// cible a changé depuis, rien n'est lié.
    pub fn rebind(&self, rebinding: &Rebinding) -> Result<(), ProviderConfigError> {
        let _lock = self.lock()?;
        let config = self.load()?;
        let live = super::bindings::slots_in_use(&config.providers);
        if live.get(&rebinding.slot) != Some(&rebinding.target) {
            return Err(ProviderConfigError::Invalid(format!(
                "la cible de `{}` a changé pendant l'opération ; relance-la",
                rebinding.slot
            )));
        }
        let mut bindings = CredentialBindings::load(&self.bindings_path())?;
        bindings.bind(&rebinding.slot, &rebinding.target);
        bindings.save(&self.bindings_path())
    }

    fn rebinding(&self, slot: String, target: KeyTarget) -> Result<Rebinding, ProviderConfigError> {
        let bindings = CredentialBindings::load(&self.bindings_path())?;
        let previous = bindings.get(&slot).map(super::bindings::KeyBinding::target);
        Ok(Rebinding { slot, previous, target })
    }

    fn delete_slot(&self, slot: &str) -> Result<bool, ProviderConfigError> {
        let _lock = self.lock()?;
        let removed = self.secrets.delete(slot).map_err(ProviderConfigError::CredentialStore)?;
        let mut bindings = CredentialBindings::load(&self.bindings_path())?;
        if bindings.unbind(slot).is_some() {
            bindings.save(&self.bindings_path())?;
        }
        Ok(removed)
    }

    /// Règle d'écriture, verrou tenu : retire d'abord une clé liée ailleurs,
    /// écrit et relit la nouvelle, puis la lie à `target`.
    fn store_bound(
        &self,
        bindings: &mut CredentialBindings,
        slot: &str,
        target: &KeyTarget,
        credential: &str,
    ) -> Result<(), ProviderConfigError> {
        if bindings.refusal(slot, target).is_some() {
            self.secrets.delete(slot).map_err(ProviderConfigError::CredentialStore)?;
            bindings.unbind(slot);
            bindings.save(&self.bindings_path())?;
        }
        store_account_credential(&*self.secrets, slot, credential)?;
        bindings.bind(slot, target);
        bindings.save(&self.bindings_path())
    }
}

/// Profil qui lit sa propre entrée : un profil rattaché lit celle de sa connexion.
fn own_key_profile<'a>(
    config: &'a AiConfig,
    profile_id: &str,
) -> Result<&'a ProviderProfile, ProviderConfigError> {
    let profile = config
        .providers
        .get(profile_id)
        .ok_or_else(|| ProviderConfigError::NotFound(profile_id.to_owned()))?;
    if let Some(connection) = profile.connection.as_deref() {
        return Err(ProviderConfigError::Invalid(format!(
            "le profil `{profile_id}` lit la clé de sa connexion `{connection}`"
        )));
    }
    Ok(profile)
}

fn config_connection<'a>(
    config: &'a AiConfig,
    connection_id: &str,
) -> Result<&'a ProviderConnection, ProviderConfigError> {
    config
        .providers
        .connection(connection_id)
        .ok_or_else(|| ProviderConfigError::NotFound(connection_id.to_owned()))
}
