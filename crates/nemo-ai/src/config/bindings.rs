//! Liaison de chaque clé enregistrée à la cible pour laquelle elle a été saisie.
//!
//! Le trousseau ne range qu'une valeur par entrée (`provider:<id>`,
//! `connection:<id>`) : rien n'y dit à quelle adresse la clé appartient. Ce
//! registre, `ai/credential-bindings.toml`, le note. Une clé liée à une autre
//! cible que celle que vise aujourd'hui son propriétaire n'est jamais lue, donc
//! jamais envoyée ; une entrée sans liaison (clé antérieure à ce registre) reste
//! acceptée et se lie à la première modification du registre.
use nemo_fs::ReadablePath;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{
    fs_guard::{config_parent, ensure_directory_chain, read_optional_regular_file},
    *,
};
use crate::{ProviderConnection, ProviderKind, ProviderProfile, SecretStore, SecretStoreFailure};

/// Nom du registre des liaisons, à côté de `providers.toml`.
pub(super) const BINDINGS_FILE: &str = "credential-bindings.toml";
const BINDINGS_SCHEMA_VERSION: u32 = 1;

/// Entrée du trousseau propre à un profil.
pub(crate) fn provider_slot(profile_id: &str) -> String {
    format!("provider:{profile_id}")
}

/// Entrée du trousseau d'une connexion partagée.
pub(crate) fn connection_slot(connection_id: &str) -> String {
    format!("connection:{connection_id}")
}

/// Propriétaire d'une entrée du trousseau.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "owner", content = "id", rename_all = "snake_case")]
pub enum KeySlotOwner {
    Profile(String),
    Connection(String),
}

impl KeySlotOwner {
    /// Propriétaire de l'entrée `slot`, telle que la nomme ce registre.
    #[must_use]
    pub fn of_slot(slot: &str) -> Option<Self> {
        if let Some(id) = slot.strip_prefix("provider:") {
            return Some(Self::Profile(id.to_owned()));
        }
        slot.strip_prefix("connection:").map(|id| Self::Connection(id.to_owned()))
    }
}

/// Ce qui reçoit une clé : un protocole et une adresse effective.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KeyTarget {
    pub kind: ProviderKind,
    pub base_url: String,
}

impl KeyTarget {
    #[must_use]
    pub fn of_profile(profile: &ProviderProfile) -> Self {
        Self { kind: profile.kind, base_url: profile.effective_base_url().to_owned() }
    }

    #[must_use]
    pub fn of_connection(connection: &ProviderConnection) -> Self {
        Self { kind: connection.kind, base_url: connection.effective_base_url().to_owned() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct KeyBinding {
    kind: ProviderKind,
    base_url: String,
    bound_at: String,
    /// La cible de la clé a été quittée : la clé attend d'être retirée.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pending_delete: bool,
}

impl KeyBinding {
    fn new(target: &KeyTarget) -> Self {
        Self {
            kind: target.kind,
            base_url: target.base_url.clone(),
            bound_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            pending_delete: false,
        }
    }

    pub(super) fn target(&self) -> KeyTarget {
        KeyTarget { kind: self.kind, base_url: self.base_url.clone() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CredentialBindings {
    schema_version: u32,
    #[serde(default)]
    slots: BTreeMap<String, KeyBinding>,
}

impl Default for CredentialBindings {
    fn default() -> Self {
        Self { schema_version: BINDINGS_SCHEMA_VERSION, slots: BTreeMap::new() }
    }
}

impl CredentialBindings {
    pub(super) fn load(path: &Path) -> Result<Self, ProviderConfigError> {
        let Some(raw) = read_optional_regular_file(path, "registre des liaisons de clés")? else {
            return Ok(Self::default());
        };
        let bindings: Self = toml::from_str(&raw).map_err(|error| {
            ProviderConfigError::Invalid(format!(
                "registre des liaisons de clés {} illisible ({})",
                path.readable(),
                nemo_config::describe_toml_error(&raw, &error)
            ))
        })?;
        if bindings.schema_version != BINDINGS_SCHEMA_VERSION {
            return Err(ProviderConfigError::Invalid(format!(
                "version {} du registre des liaisons de clés {} non prise en charge",
                bindings.schema_version,
                path.readable()
            )));
        }
        Ok(bindings)
    }

    pub(super) fn save(&self, path: &Path) -> Result<(), ProviderConfigError> {
        ensure_directory_chain(config_parent(path), "répertoire de configuration IA")?;
        let serialized = toml::to_string_pretty(self).map_err(|error| {
            ProviderConfigError::Invalid(format!("sérialisation des liaisons de clés : {error}"))
        })?;
        nemo_fs::write_atomic(path, serialized.as_bytes(), nemo_fs::Mode::Private).map_err(
            |error| {
                ProviderConfigError::Invalid(format!(
                    "publication des liaisons de clés {} : {error}",
                    path.readable()
                ))
            },
        )
    }

    pub(super) fn get(&self, slot: &str) -> Option<&KeyBinding> {
        self.slots.get(slot)
    }

    pub(super) fn bind(&mut self, slot: &str, target: &KeyTarget) {
        self.slots.insert(slot.to_owned(), KeyBinding::new(target));
    }

    pub(super) fn unbind(&mut self, slot: &str) -> Option<KeyBinding> {
        self.slots.remove(slot)
    }

    /// La clé de `slot` peut-elle partir vers `target` ? Une entrée sans liaison
    /// est acceptée : elle précède ce registre.
    pub(super) fn refusal(&self, slot: &str, target: &KeyTarget) -> Option<KeyTarget> {
        self.get(slot).map(KeyBinding::target).filter(|bound| bound != target)
    }

    /// Avant d'écrire un registre modifié : lie chaque entrée en usage qui ne
    /// l'est pas encore à sa cible d'avant, puis marque à retirer les clés dont
    /// cette modification déplace le propriétaire. Une liaison déjà fausse avant
    /// la modification (registre édité à la main, ancienne version) n'est jamais
    /// retirée d'office : elle reste refusée et `doctor` la signale.
    ///
    /// Une entrée que le trousseau déclare sans clé n'est pas liée : une liaison
    /// sans clé ne garde rien. Un trousseau injoignable ne déclare rien : l'entrée
    /// est liée, et la liaison se lève à la première modification faite depuis une
    /// session où il répond.
    ///
    /// Rend les entrées marquées par cette modification.
    pub(super) fn prepare(
        &mut self,
        secrets: &dyn SecretStore,
        before: &BTreeMap<String, KeyTarget>,
        after: &BTreeMap<String, KeyTarget>,
    ) -> Vec<String> {
        for (slot, target) in before {
            if !self.slots.contains_key(slot) && may_hold_key(secrets, slot) {
                self.bind(slot, target);
            }
        }
        let mut marked = Vec::new();
        for (slot, new_target) in after {
            let Some(binding) = self.slots.get_mut(slot) else { continue };
            let bound = binding.target();
            if binding.pending_delete || bound == *new_target {
                continue;
            }
            // Déplacée par cette modification, ou recréée ailleurs (profil retiré
            // puis rajouté, entrée propre qui ressert après un détachement).
            let moved_here = before.get(slot).is_none_or(|old_target| *old_target == bound);
            if moved_here {
                binding.pending_delete = true;
                marked.push(slot.clone());
            }
        }
        marked
    }

    /// Retire du trousseau les clés marquées dont la liaison diffère toujours de
    /// la cible de leur propriétaire. Une clé que le trousseau garde reste
    /// marquée : la prochaine modification réessaie. Seul un trousseau qui
    /// répond mais refuse est signalé : sans aucun service de secrets, rien ne
    /// dit qu'une clé y existe, et la liaison suffit à ce qu'elle ne parte
    /// jamais ; elle est retirée, et annoncée, dès qu'il répond.
    pub(super) fn delete_pending(
        &mut self,
        secrets: &dyn SecretStore,
        live: &BTreeMap<String, KeyTarget>,
        reported: &[String],
    ) -> CredentialCleanup {
        let mut cleanup = CredentialCleanup::default();
        let pending: Vec<(String, KeyTarget)> = self
            .slots
            .iter()
            .filter(|(_, binding)| binding.pending_delete)
            .map(|(slot, binding)| (slot.clone(), binding.target()))
            .collect();
        for (slot, bound) in pending {
            if live.get(&slot) == Some(&bound) {
                // La cible est revenue à celle de la clé : elle redevient valable.
                if let Some(binding) = self.slots.get_mut(&slot) {
                    binding.pending_delete = false;
                }
                continue;
            }
            match secrets.delete(&slot) {
                Ok(removed) => {
                    self.slots.remove(&slot);
                    if removed {
                        cleanup.removed.push(RemovedKey { slot, base_url: bound.base_url });
                    }
                }
                Err(error)
                    if reported.contains(&slot)
                        && error.failure() != SecretStoreFailure::Unavailable =>
                {
                    cleanup.kept.push(KeptKey {
                        slot,
                        base_url: bound.base_url,
                        failure: error.failure(),
                        reason: error.to_string(),
                    });
                }
                Err(_) => {}
            }
        }
        cleanup
    }
}

/// Le trousseau garde-t-il peut-être une clé pour `slot` ? Non seulement s'il
/// répond qu'il n'en a pas. Un trousseau injoignable depuis cette session (SSH,
/// conteneur, console sans bureau) n'est pas un trousseau vide : une clé saisie
/// depuis une autre session peut s'y trouver, et sans liaison elle partirait vers
/// la nouvelle adresse. On suppose donc qu'elle existe.
fn may_hold_key(secrets: &dyn SecretStore, slot: &str) -> bool {
    match secrets.get(slot) {
        Ok(value) => value.is_some_and(|value| !value.trim().is_empty()),
        Err(_) => true,
    }
}

impl CredentialBindings {
    /// Après le retrait de leur propriétaire : une entrée qui garde une clé
    /// reste liée et est rendue ; une entrée vide quitte ce registre. Un
    /// trousseau qui ne répond pas laisse la liaison, que `doctor` signale.
    pub(super) fn vacate(&mut self, secrets: &dyn SecretStore, vacated: &[String]) -> Vec<LeftKey> {
        let mut left = Vec::new();
        for slot in vacated {
            if self.get(slot).is_some_and(|binding| binding.pending_delete) {
                continue;
            }
            match secrets.get(slot) {
                Ok(Some(value)) if !value.trim().is_empty() => left.push(LeftKey {
                    slot: slot.clone(),
                    base_url: self.get(slot).map(|binding| binding.target().base_url),
                }),
                Ok(_) => {
                    self.slots.remove(slot);
                }
                Err(_) => {}
            }
        }
        left
    }

    /// Entrées sans propriétaire et retraits en attente, d'après `registry`.
    pub(super) fn report(&self, registry: &ProviderRegistry) -> LedgerReport {
        let mut report = LedgerReport::default();
        let in_use = slots_in_use(registry);
        for (slot, binding) in &self.slots {
            let target = binding.target();
            // Un retrait annoncé n'est « en attente » que si le registre a bien
            // quitté la cible liée : une modification interrompue avant
            // l'écriture du registre laisse la clé envoyée comme avant.
            if binding.pending_delete && in_use.get(slot) != Some(&target) {
                report.pending.push(RemovedKey { slot: slot.clone(), base_url: target.base_url });
                continue;
            }
            let owned = match KeySlotOwner::of_slot(slot) {
                Some(KeySlotOwner::Profile(id)) => registry.get(&id).is_some(),
                Some(KeySlotOwner::Connection(id)) => registry.connection(&id).is_some(),
                None => false,
            };
            if !owned {
                report
                    .orphans
                    .push(LeftKey { slot: slot.clone(), base_url: Some(target.base_url) });
            }
        }
        report
    }
}

/// Entrées propres des profils et des connexions que `before` connaît et
/// `after` plus : profil ou connexion retiré, rattaché ou non.
pub(super) fn vacated_slots(before: &ProviderRegistry, after: &ProviderRegistry) -> Vec<String> {
    let profiles = before
        .providers
        .iter()
        .filter(|profile| after.get(&profile.id).is_none())
        .map(|profile| provider_slot(&profile.id));
    let connections = before
        .connections
        .iter()
        .filter(|connection| after.connection(&connection.id).is_none())
        .map(|connection| connection_slot(&connection.id));
    profiles.chain(connections).collect()
}

/// Entrées du trousseau que lit un registre, avec la cible de chacune. L'entrée
/// propre d'un profil rattaché n'y figure pas : il lit celle de sa connexion.
pub(super) fn slots_in_use(registry: &ProviderRegistry) -> BTreeMap<String, KeyTarget> {
    let mut slots = BTreeMap::new();
    for profile in registry.providers.iter().filter(|profile| profile.connection.is_none()) {
        slots.insert(provider_slot(&profile.id), KeyTarget::of_profile(profile));
    }
    for connection in &registry.connections {
        slots.insert(connection_slot(&connection.id), KeyTarget::of_connection(connection));
    }
    slots
}

/// Ce qu'une modification du registre a fait des clés devenues sans objet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CredentialCleanup {
    /// Clés retirées : leur propriétaire vise désormais une autre cible.
    pub removed: Vec<RemovedKey>,
    /// Clés que le trousseau n'a pas laissé retirer ; Nemo ne les enverra plus.
    pub kept: Vec<KeptKey>,
    /// Clés restées dans le trousseau après le retrait de leur profil ou de
    /// leur connexion : rien ne les retire sans demande explicite.
    pub left: Vec<LeftKey>,
}

impl CredentialCleanup {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.removed.is_empty() && self.kept.is_empty() && self.left.is_empty()
    }
}

/// Clé dont le propriétaire a quitté le registre.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LeftKey {
    pub slot: String,
    /// Adresse pour laquelle la clé avait été saisie, si les liaisons la connaissent.
    pub base_url: Option<String>,
}

/// Ce que dit le registre des liaisons, sans interroger le trousseau.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LedgerReport {
    /// Entrées dont le profil ou la connexion n'existe plus : une clé y est
    /// peut-être restée.
    pub orphans: Vec<LeftKey>,
    /// Clés à retirer que le trousseau n'a pas encore laissé retirer.
    pub pending: Vec<RemovedKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemovedKey {
    pub slot: String,
    /// Adresse pour laquelle la clé avait été saisie.
    pub base_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KeptKey {
    pub slot: String,
    pub base_url: String,
    pub failure: SecretStoreFailure,
    pub reason: String,
}
