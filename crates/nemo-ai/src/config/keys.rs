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
    bindings::{
        BINDINGS_FILE, CredentialBindings, KeySlotOwner, KeyTarget, connection_slot, provider_slot,
    },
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
        if profile.connection.as_deref() == Some(connection_id) {
            return Err(ProviderConfigError::Invalid(format!(
                "le profil `{profile_id}` lit déjà la clé de la connexion `{connection_id}` : rien à recopier"
            )));
        }
        let target = KeyTarget::of_connection(connection);
        // La clé que le profil envoie vraiment : celle de sa connexion s'il est
        // rattaché, jamais une entrée propre qu'il ne lit plus.
        let source = profile_keyring_account(profile)?;
        let mut bindings = CredentialBindings::load(&self.bindings_path())?;
        // Une entrée en usage sans liaison précède ce registre : elle vaut pour
        // la cible actuelle de son propriétaire.
        let source_target = bindings
            .get(&source)
            .map_or_else(|| KeyTarget::of_profile(profile), super::bindings::KeyBinding::target);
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

    /// Ce que [`prepare_detached_credential`](Self::prepare_detached_credential)
    /// ferait de la clé d'un profil rattaché, sans rien écrire.
    pub fn detached_credential_preview(
        &self,
        profile_id: &str,
        choice: Option<DetachKey>,
    ) -> Result<DetachedCredential, ProviderConfigError> {
        let config = self.load()?;
        let bindings = CredentialBindings::load(&self.bindings_path())?;
        Ok(self.detach_plan(&config, &bindings, profile_id, choice)?.0)
    }

    /// Donne à un profil encore rattaché la clé qu'il lira une fois détaché.
    ///
    /// Une clé propre ne reste que si elle a été saisie pour l'adresse que le
    /// profil garde (celle de sa connexion) ; sinon la clé de la connexion la
    /// remplace, ou elle est retirée si la connexion n'en a pas. Quand les deux
    /// valent et diffèrent, `choice` tranche ; sans lui, rien ne change et
    /// [`DetachedCredential::Ambiguous`] est rendu. `DetachKey::Own` garde aussi
    /// une clé propre d'adresse inconnue ou autre, et la lie à cette adresse.
    ///
    /// Le profil, encore rattaché, ne lit pas son entrée propre : une
    /// interruption avant l'écriture du registre ne change rien à ce qu'il envoie.
    pub fn prepare_detached_credential(
        &self,
        profile_id: &str,
        choice: Option<DetachKey>,
    ) -> Result<DetachedCredential, ProviderConfigError> {
        let _lock = self.lock()?;
        let config = self.load()?;
        let mut bindings = CredentialBindings::load(&self.bindings_path())?;
        let (outcome, write) = self.detach_plan(&config, &bindings, profile_id, choice)?;
        let slot = provider_slot(profile_id);
        match write {
            DetachWrite::Nothing => {}
            DetachWrite::Bind(target) => {
                bindings.bind(&slot, &target);
                bindings.save(&self.bindings_path())?;
            }
            DetachWrite::Copy(target, value) => {
                self.store_bound(&mut bindings, &slot, &target, &value)?;
            }
            DetachWrite::Remove => {
                self.secrets.delete(&slot).map_err(ProviderConfigError::CredentialStore)?;
                if bindings.unbind(&slot).is_some() {
                    bindings.save(&self.bindings_path())?;
                }
            }
        }
        Ok(outcome)
    }

    fn detach_plan(
        &self,
        config: &AiConfig,
        bindings: &CredentialBindings,
        profile_id: &str,
        choice: Option<DetachKey>,
    ) -> Result<(DetachedCredential, DetachWrite), ProviderConfigError> {
        let profile = config
            .providers
            .get(profile_id)
            .ok_or_else(|| ProviderConfigError::NotFound(profile_id.to_owned()))?;
        let Some(connection_id) = profile.connection.as_deref() else {
            return Err(ProviderConfigError::Invalid(format!(
                "le profil `{profile_id}` n'est rattaché à aucune connexion"
            )));
        };
        let connection = config_connection(config, connection_id)?;
        let target = KeyTarget::of_connection(connection);
        let own_slot = provider_account(profile_id)?;
        let shared_slot = connection_account(connection_id)?;
        let own = match read_account(&*self.secrets, &own_slot) {
            Ok(own) => own,
            // Aucun service de secrets : aucune clé n'existe à garder ni à recopier.
            Err(error) if error.failure() == crate::SecretStoreFailure::Unavailable => {
                return Ok((DetachedCredential::KeyringUnavailable, DetachWrite::Nothing));
            }
            Err(error) => return Err(ProviderConfigError::CredentialStore(error)),
        };
        let shared = read_account(&*self.secrets, &shared_slot)
            .map_err(ProviderConfigError::CredentialStore)?
            .filter(|_| bindings.refusal(&shared_slot, &target).is_none());
        let former = match bindings.get(&own_slot).map(super::bindings::KeyBinding::target) {
            Some(bound) if bound == target => None,
            Some(bound) => Some(FormerOwnKey::BoundTo(bound.base_url)),
            None => Some(FormerOwnKey::UnknownAddress),
        };
        let no_shared_key = || {
            ProviderConfigError::Invalid(format!(
                "la connexion `{connection_id}` n'a aucune clé à recopier dans `{profile_id}`"
            ))
        };
        Ok(match (own, former, shared) {
            (None, _, Some(_)) if choice == Some(DetachKey::Own) => {
                return Err(ProviderConfigError::Invalid(format!(
                    "`{profile_id}` n'a aucune clé propre à garder"
                )));
            }
            (None, _, Some(shared)) => (
                DetachedCredential::CopiedFromConnection { replaced: None },
                DetachWrite::Copy(target, shared),
            ),
            (None, _, None) => match choice {
                Some(DetachKey::Own) => {
                    return Err(ProviderConfigError::Invalid(format!(
                        "`{profile_id}` n'a aucune clé propre à garder"
                    )));
                }
                Some(DetachKey::Connection) => return Err(no_shared_key()),
                None => (DetachedCredential::None { removed: None }, DetachWrite::Nothing),
            },
            // La clé propre vaut pour l'adresse gardée.
            (Some(own), None, shared) => match (shared, choice) {
                (Some(shared), Some(DetachKey::Connection)) if shared != own => (
                    DetachedCredential::CopiedFromConnection { replaced: None },
                    DetachWrite::Copy(target, shared),
                ),
                (Some(shared), None) if shared != own => {
                    (DetachedCredential::Ambiguous, DetachWrite::Nothing)
                }
                (None, Some(DetachKey::Connection)) => return Err(no_shared_key()),
                _ => (DetachedCredential::OwnKept, DetachWrite::Nothing),
            },
            // Saisie pour une autre adresse, ou avant les liaisons : elle ne
            // reste que sur demande explicite.
            (Some(_), Some(_), _) if choice == Some(DetachKey::Own) => {
                (DetachedCredential::OwnKept, DetachWrite::Bind(target))
            }
            (Some(_), Some(former), Some(shared)) => (
                DetachedCredential::CopiedFromConnection { replaced: Some(former) },
                DetachWrite::Copy(target, shared),
            ),
            (Some(_), Some(_), None) if choice == Some(DetachKey::Connection) => {
                return Err(no_shared_key());
            }
            (Some(_), Some(former), None) => {
                (DetachedCredential::None { removed: Some(former) }, DetachWrite::Remove)
            }
        })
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

    /// Toutes les clés de Nemo que le registre, le registre des liaisons et,
    /// s'il sait les énumérer, le trousseau connaissent, avec leur état. Aucune
    /// valeur n'est rendue : elle sert à dire si la clé existe, puis est jetée.
    pub fn key_inventory(&self) -> Result<KeyInventory, ProviderConfigError> {
        let config = self.load()?;
        let registry = &config.providers;
        let bindings = CredentialBindings::load(&self.bindings_path())?;
        let mut slots: Vec<(String, StoredKeyOrigin, Vec<String>)> = Vec::new();
        for connection in &registry.connections {
            let users =
                registry.profiles_using(&connection.id).iter().map(|p| p.id.clone()).collect();
            slots.push((connection_slot(&connection.id), StoredKeyOrigin::InUse, users));
        }
        for profile in &registry.providers {
            let origin = if profile.connection.is_none() {
                StoredKeyOrigin::InUse
            } else {
                StoredKeyOrigin::Unused
            };
            let users =
                if profile.connection.is_none() { vec![profile.id.clone()] } else { Vec::new() };
            slots.push((provider_slot(&profile.id), origin, users));
        }
        for orphan in bindings.report(registry).orphans {
            slots.push((orphan.slot, StoredKeyOrigin::Orphan, Vec::new()));
        }
        let (found, searched, search_error) = match self.secrets.list_accounts() {
            Ok(Some(accounts)) => (accounts, true, None),
            Ok(None) => (Vec::new(), false, None),
            Err(error) => (Vec::new(), false, Some(error.to_string())),
        };
        for account in found {
            // Seules les entrées au format de Nemo : jamais une autre application.
            if KeySlotOwner::of_slot(&account).is_some()
                && !slots.iter().any(|(slot, _, _)| *slot == account)
            {
                slots.push((account, StoredKeyOrigin::Found, Vec::new()));
            }
        }
        let keys = slots
            .into_iter()
            .map(|(slot, origin, used_by)| {
                let state = match read_account(&*self.secrets, &slot) {
                    Ok(Some(_)) => StoredKeyState::Present,
                    Ok(None) => StoredKeyState::Absent,
                    Err(error) => StoredKeyState::Unreadable {
                        failure: error.failure(),
                        reason: error.to_string(),
                    },
                };
                StoredKey { slot, origin, used_by, state }
            })
            .collect();
        Ok(KeyInventory { keys, searched, search_error })
    }

    /// Retire la clé d'une entrée de Nemo (`provider:<id>`, `connection:<id>`),
    /// que son propriétaire existe ou non. `false` si elle n'avait pas de clé.
    pub fn delete_credential_slot(&self, slot: &str) -> Result<bool, ProviderConfigError> {
        let account = match KeySlotOwner::of_slot(slot) {
            Some(KeySlotOwner::Profile(id)) => provider_account(&id)?,
            Some(KeySlotOwner::Connection(id)) => connection_account(&id)?,
            None => {
                return Err(ProviderConfigError::Invalid(format!(
                    "`{slot}` n'est pas une entrée de Nemo"
                )));
            }
        };
        self.delete_slot(&account)
    }

    /// Entrées du registre des liaisons sans propriétaire, et retraits en
    /// attente, sans interroger le trousseau.
    pub fn ledger_report(&self) -> Result<super::LedgerReport, ProviderConfigError> {
        let config = self.load()?;
        Ok(CredentialBindings::load(&self.bindings_path())?.report(&config.providers))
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

/// Pourquoi une entrée figure dans l'inventaire des clés.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredKeyOrigin {
    /// Lue par une connexion ou un profil du registre.
    InUse,
    /// Entrée propre d'un profil rattaché, qui lit celle de sa connexion.
    Unused,
    /// Son profil ou sa connexion a quitté le registre.
    Orphan,
    /// Trouvée dans le trousseau, inconnue du registre et des liaisons.
    Found,
}

/// État d'une entrée du trousseau ; sa valeur n'est jamais rendue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum StoredKeyState {
    Present,
    Absent,
    Unreadable { failure: crate::SecretStoreFailure, reason: String },
}

/// Une entrée de l'inventaire des clés.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StoredKey {
    pub slot: String,
    pub origin: StoredKeyOrigin,
    /// Profils qui envoient cette clé.
    pub used_by: Vec<String>,
    pub state: StoredKeyState,
}

/// Les clés de Nemo, d'après le registre, les liaisons et le trousseau.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KeyInventory {
    pub keys: Vec<StoredKey>,
    /// Le trousseau a été parcouru à la recherche d'entrées inconnues.
    pub searched: bool,
    /// Pourquoi ce parcours a échoué.
    pub search_error: Option<String>,
}

/// Clé que garde un profil détaché quand la sienne et celle de sa connexion
/// valent toutes deux et diffèrent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetachKey {
    Own,
    Connection,
}

/// Ancienne clé propre d'un profil rattaché, qui ne vaut pas pour l'adresse
/// qu'il garde en se détachant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FormerOwnKey {
    /// Saisie pour cette autre adresse.
    BoundTo(String),
    /// Antérieure aux liaisons : son adresse est inconnue.
    UnknownAddress,
}

/// Sort de la clé d'un profil qu'on détache de sa connexion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "credential", rename_all = "snake_case")]
pub enum DetachedCredential {
    /// Sa clé propre vaut pour l'adresse qu'il garde.
    OwnKept,
    /// La clé de la connexion a été recopiée, à la place de `replaced` s'il y en avait une.
    CopiedFromConnection { replaced: Option<FormerOwnKey> },
    /// La connexion n'a pas de clé ; `removed` : ancienne clé propre retirée.
    None { removed: Option<FormerOwnKey> },
    /// Sa clé propre et celle de la connexion valent et diffèrent : rien n'a changé.
    Ambiguous,
    /// Aucun service de secrets ne répond : il n'y a aucune clé à recopier.
    KeyringUnavailable,
}

/// Écriture qu'appelle le sort d'une clé au détachement.
enum DetachWrite {
    Nothing,
    Bind(KeyTarget),
    Copy(KeyTarget, String),
    Remove,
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
        .ok_or_else(|| ProviderConfigError::ConnectionNotFound(connection_id.to_owned()))
}
