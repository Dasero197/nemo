//! Registre des profils et résolution par capacité fonctionnelle.
use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use super::{ProviderConfigError, ProviderConnection, ProviderProfile, TargetChangeReport};
use crate::AiCapability;

/// Ce qu'a changé l'enregistrement d'une connexion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConnectionChange {
    /// Profils rattachés : ils ont repris la cible de la connexion.
    pub attached: Vec<String>,
    /// Profils dont l'adresse a changé, avec les valeurs remises à zéro.
    pub retargeted: Vec<TargetChangeReport>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultSource {
    Explicit,
    CapabilityDefault,
    UniqueCompatibleProfile,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedDefault {
    pub value: String,
    pub source: DefaultSource,
}

/// Profil supprimé avec ses références.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RetiredProfile {
    pub id: String,
    /// Capacités dont il était le défaut ; elles n'ont plus de défaut explicite.
    pub cleared_defaults: Vec<AiCapability>,
    /// Profils dont la chaîne de secours le citait.
    pub pruned_fallbacks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedProvider<'a> {
    pub profile: &'a ProviderProfile,
    pub source: DefaultSource,
}

/// Registre non secret des profils.
///
/// Un profil par défaut se choisit par capacité (`default_providers`) : chaque
/// fonctionnalité déclare la capacité dont elle a besoin et reçoit le défaut de
/// cette capacité. Il n'existe pas de défaut global.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderRegistry {
    pub schema_version: u32,
    /// Défaut unique des registres v1 à v3, qui ne concernait que le texte. Lu
    /// pour la migration, versé dans `default_providers[text_generation]`, jamais
    /// réécrit.
    #[serde(default, rename = "default_provider", skip_serializing)]
    pub(crate) legacy_default_provider: Option<String>,
    #[serde(default)]
    pub default_providers: BTreeMap<AiCapability, String>,
    #[serde(default)]
    pub providers: Vec<ProviderProfile>,
    /// Connexions partagées (type, adresse, clé) auxquelles des profils se rattachent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connections: Vec<ProviderConnection>,
}

impl Default for ProviderRegistry {
    fn default() -> Self {
        // Un registre vide n'a besoin d'aucune connexion : il naît dans la version
        // minimale, que les opérations sur les connexions relèvent au besoin.
        Self {
            schema_version: Self::PRE_CONNECTIONS_SCHEMA_VERSION,
            legacy_default_provider: None,
            default_providers: BTreeMap::new(),
            providers: Vec::new(),
            connections: Vec::new(),
        }
    }
}

impl ProviderRegistry {
    /// Noms des variables d'identifiant des profils et des connexions, sans
    /// doublon, dans l'ordre où le registre les déclare.
    #[must_use]
    pub fn credential_variable_names(&self) -> Vec<String> {
        let profiles = self.providers.iter().map(|p| p.credential_env.as_deref());
        let connections = self.connections.iter().map(|c| c.credential_env.as_deref());
        let mut names: Vec<String> = Vec::new();
        for name in profiles.chain(connections).flatten() {
            if !names.iter().any(|known| known == name) {
                names.push(name.to_owned());
            }
        }
        names
    }

    /// Version 1 n'a qu'un défaut unique ; la version 2 introduit les defaults
    /// par capacité et la version 3 le mode de sortie structuré. La version 4
    /// retire le défaut unique : seuls restent les defaults par capacité. La
    /// version 5 ajoute les connexions partagées et les valeurs écrites par un
    /// rafraîchissement (`discovered`).
    ///
    /// Le fichier porte la version minimale qui décrit son contenu
    /// ([`Self::required_schema_version`]) : sans connexion, valeur rafraîchie ni
    /// fenêtre Ollama confirmée (`large_context_confirmed`) il reste en v4 et un Nemo plus ancien continue de le lire ; sinon il passe
    /// en v5, que ce Nemo plus ancien refuse au lieu d'ignorer en silence la clé
    /// partagée de ses profils.
    pub const CURRENT_SCHEMA_VERSION: u32 = 5;

    /// Dernière version qui ne connaît pas les connexions partagées.
    pub const PRE_CONNECTIONS_SCHEMA_VERSION: u32 = 4;

    /// Version minimale capable de décrire ce registre.
    #[must_use]
    pub fn required_schema_version(&self) -> u32 {
        let uses_v5 = !self.connections.is_empty()
            || self.providers.iter().any(|profile| {
                profile.connection.is_some()
                    || !profile.discovered.is_empty()
                    || profile.large_context_confirmed.is_some()
            });
        if uses_v5 { Self::CURRENT_SCHEMA_VERSION } else { Self::PRE_CONNECTIONS_SCHEMA_VERSION }
    }

    /// Migre les registres v1 à v3 vers le schéma courant sans perdre les profils.
    ///
    /// Avant les capacités, tout profil faisait de la génération de texte : un
    /// profil historique sans capacité déclarée reçoit `text_generation` (valeur
    /// par défaut de la désérialisation), et l'ancien défaut unique devient le
    /// défaut de `text_generation` quand aucun n'est encore choisi.
    pub fn migrate_legacy_schema(&mut self) -> Result<(), ProviderConfigError> {
        match self.schema_version {
            1..=3 => {
                if let Some(id) = self.legacy_default_provider.take() {
                    let supports_text = self
                        .get(&id)
                        .is_some_and(|profile| profile.supports(AiCapability::TextGeneration));
                    if supports_text {
                        self.default_providers.entry(AiCapability::TextGeneration).or_insert(id);
                    }
                }
                self.schema_version = self.required_schema_version();
            }
            Self::PRE_CONNECTIONS_SCHEMA_VERSION..=Self::CURRENT_SCHEMA_VERSION => {
                if self.legacy_default_provider.is_some() {
                    return Err(ProviderConfigError::Invalid(format!(
                        "`default_provider` n'existe plus dans le registre v{} : choisis un défaut par capacité dans `default_providers`",
                        self.schema_version
                    )));
                }
                self.schema_version = self.schema_version.max(self.required_schema_version());
            }
            other => {
                return Err(ProviderConfigError::Invalid(format!(
                    "version du registre {other} non prise en charge (attendues : 1 à {})",
                    Self::CURRENT_SCHEMA_VERSION
                )));
            }
        }
        self.validate()
    }

    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        if !(self.required_schema_version()..=Self::CURRENT_SCHEMA_VERSION)
            .contains(&self.schema_version)
            || self.legacy_default_provider.is_some()
        {
            return Err(ProviderConfigError::Invalid(format!(
                "registre v{} non migré (attendu : v{} à v{}) ; il doit passer par `migrate_legacy_schema`",
                self.schema_version,
                self.required_schema_version(),
                Self::CURRENT_SCHEMA_VERSION
            )));
        }
        let mut ids = HashSet::with_capacity(self.providers.len());
        for profile in &self.providers {
            profile.validate()?;
            if !ids.insert(profile.id.as_str()) {
                return Err(ProviderConfigError::Invalid(format!(
                    "identifiant fournisseur dupliqué : `{}`",
                    profile.id
                )));
            }
        }
        self.validate_quota_groups(&ids)?;
        self.validate_connections()?;
        for profile in &self.providers {
            for fallback_id in &profile.fallback_profiles {
                let candidate = self.get(fallback_id).ok_or_else(|| {
                    ProviderConfigError::Invalid(format!(
                        "profil fallback `{fallback_id}` référencé par `{}` introuvable",
                        profile.id
                    ))
                })?;
                if !profile.capabilities.iter().any(|capability| candidate.supports(*capability)) {
                    return Err(ProviderConfigError::Invalid(format!(
                        "le profil fallback `{}` ne partage aucune capacité avec `{}`",
                        candidate.id, profile.id
                    )));
                }
            }
            if !profile.fallback_profiles.is_empty() {
                self.fallback_chain(&profile.id)?;
            }
        }
        for (capability, id) in &self.default_providers {
            if !self
                .providers
                .iter()
                .any(|profile| profile.id == *id && profile.supports(*capability))
            {
                return Err(ProviderConfigError::Invalid(format!(
                    "le fournisseur par défaut `{id}` ne supporte pas la capacité `{capability}`"
                )));
            }
        }
        Ok(())
    }

    /// Chaque connexion est valide et unique ; chaque profil rattaché désigne une
    /// connexion existante du même type et en reflète exactement l'adresse et la clé.
    fn validate_connections(&self) -> Result<(), ProviderConfigError> {
        let mut ids = HashSet::with_capacity(self.connections.len());
        for connection in &self.connections {
            connection.validate()?;
            if !ids.insert(connection.id.as_str()) {
                return Err(ProviderConfigError::Invalid(format!(
                    "identifiant de connexion dupliqué : `{}`",
                    connection.id
                )));
            }
        }
        for profile in &self.providers {
            let Some(connection_id) = profile.connection.as_deref() else { continue };
            let connection = self.connection(connection_id).ok_or_else(|| {
                ProviderConfigError::Invalid(format!(
                    "connexion `{connection_id}` référencée par `{}` introuvable",
                    profile.id
                ))
            })?;
            if connection.kind != profile.kind {
                return Err(ProviderConfigError::Invalid(format!(
                    "le profil `{}` ({}) ne peut pas utiliser la connexion `{connection_id}` ({})",
                    profile.id,
                    profile.kind.as_str(),
                    connection.kind.as_str()
                )));
            }
            if !connection.is_reflected_by(profile) {
                return Err(ProviderConfigError::Invalid(format!(
                    "le profil `{}` diverge de sa connexion `{connection_id}` (adresse, HTTP ou variable d'identifiant) ; rattache-le de nouveau ou détache-le",
                    profile.id
                )));
            }
        }
        Ok(())
    }

    /// Un groupe de quotas partage un seul compteur : tous ses profils doivent
    /// déclarer les mêmes limites, et son nom ne doit pas être celui d'un profil
    /// (les compteurs du profil et du groupe seraient fusionnés).
    fn validate_quota_groups(&self, ids: &HashSet<&str>) -> Result<(), ProviderConfigError> {
        let mut groups: std::collections::HashMap<&str, &ProviderProfile> =
            std::collections::HashMap::new();
        for profile in &self.providers {
            let Some(group) = profile.runtime.quota_group.as_deref() else { continue };
            if ids.contains(group) {
                return Err(ProviderConfigError::Invalid(format!(
                    "le groupe de quotas `{group}` porte le nom d'un profil fournisseur"
                )));
            }
            match groups.get(group) {
                None => {
                    groups.insert(group, profile);
                }
                Some(first) => {
                    let (left, right) = (&first.runtime, &profile.runtime);
                    if left.max_requests_per_minute != right.max_requests_per_minute
                        || left.max_tokens_per_minute != right.max_tokens_per_minute
                        || left.max_requests_per_day != right.max_requests_per_day
                        || left.max_tokens_per_day != right.max_tokens_per_day
                        || left.daily_reset_timezone != right.daily_reset_timezone
                        || left.daily_reset_time != right.daily_reset_time
                        || left.max_concurrent_requests != right.max_concurrent_requests
                        || left.cooldown_base_seconds != right.cooldown_base_seconds
                        || left.cooldown_max_seconds != right.cooldown_max_seconds
                    {
                        return Err(ProviderConfigError::Invalid(format!(
                            "les profils `{}` et `{}` partagent le groupe de quotas `{group}` mais déclarent des limites différentes",
                            first.id, profile.id
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    pub fn upsert(&mut self, profile: ProviderProfile) -> Result<(), ProviderConfigError> {
        profile.validate()?;
        if let Some(existing) = self.providers.iter_mut().find(|item| item.id == profile.id) {
            *existing = profile;
        } else {
            self.providers.push(profile);
        }
        // Un profil qui note des valeurs rafraîchies exige la v5 ; jamais de baisse ici,
        // l'enregistrement écrit la version minimale.
        self.schema_version = self.schema_version.max(self.required_schema_version());
        self.validate()
    }

    pub fn remove(&mut self, id: &str) -> Result<(), ProviderConfigError> {
        let Some(index) = self.providers.iter().position(|profile| profile.id == id) else {
            return Err(ProviderConfigError::NotFound(id.to_owned()));
        };
        self.providers.remove(index);
        self.default_providers.retain(|_, default_id| default_id != id);
        self.validate()
    }

    /// Supprime un profil et ses références : défauts de capacité et chaînes de
    /// secours des autres profils. Rend ce qui a été retiré, pour l'annoncer.
    pub fn retire_profile(&mut self, id: &str) -> Result<RetiredProfile, ProviderConfigError> {
        if self.get(id).is_none() {
            return Err(ProviderConfigError::NotFound(id.to_owned()));
        }
        let mut next = self.clone();
        let cleared_defaults = next.default_capabilities_of(id);
        let mut pruned_fallbacks = Vec::new();
        for profile in &mut next.providers {
            let before = profile.fallback_profiles.len();
            profile.fallback_profiles.retain(|fallback| fallback != id);
            if profile.fallback_profiles.len() != before {
                pruned_fallbacks.push(profile.id.clone());
            }
        }
        next.remove(id)?;
        *self = next;
        Ok(RetiredProfile { id: id.to_owned(), cleared_defaults, pruned_fallbacks })
    }

    #[must_use]
    pub fn connection(&self, id: &str) -> Option<&ProviderConnection> {
        self.connections.iter().find(|connection| connection.id == id)
    }

    /// Profils rattachés à une connexion, dans l'ordre du registre.
    #[must_use]
    pub fn profiles_using(&self, connection_id: &str) -> Vec<&ProviderProfile> {
        self.providers
            .iter()
            .filter(|profile| profile.connection.as_deref() == Some(connection_id))
            .collect()
    }

    /// Ajoute ou met à jour une connexion, puis recopie sa cible dans ses profils.
    ///
    /// Le type d'une connexion utilisée ne change pas : ses profils désignent des
    /// modèles de ce type. Un profil dont l'adresse change perd les valeurs
    /// propres à l'ancienne cible, comme après `providers add`.
    pub fn upsert_connection(
        &mut self,
        connection: ProviderConnection,
    ) -> Result<ConnectionChange, ProviderConfigError> {
        connection.validate()?;
        let attached: Vec<String> =
            self.profiles_using(&connection.id).iter().map(|profile| profile.id.clone()).collect();
        if let Some(existing) = self.connection(&connection.id)
            && existing.kind != connection.kind
            && !attached.is_empty()
        {
            return Err(ProviderConfigError::Invalid(format!(
                "la connexion `{}` est utilisée par {} : son type ne peut pas changer ; détache d'abord ces profils",
                connection.id,
                attached.join(", ")
            )));
        }
        // Modifié sur une copie : un registre invalide reste inchangé.
        let mut next = self.clone();
        let mut retargeted = Vec::new();
        for profile in &mut next.providers {
            if profile.connection.as_deref() == Some(connection.id.as_str()) {
                let previous = profile.model_target();
                connection.apply_to(profile);
                retargeted.extend(profile.reset_after_target_change(&previous));
            }
        }
        if let Some(existing) =
            next.connections.iter_mut().find(|existing| existing.id == connection.id)
        {
            *existing = connection;
        } else {
            next.connections.push(connection);
        }
        next.schema_version = Self::CURRENT_SCHEMA_VERSION;
        next.validate()?;
        *self = next;
        Ok(ConnectionChange { attached, retargeted })
    }

    /// Supprime une connexion qu'aucun profil n'utilise plus.
    pub fn remove_connection(&mut self, id: &str) -> Result<(), ProviderConfigError> {
        let Some(index) = self.connections.iter().position(|connection| connection.id == id) else {
            return Err(ProviderConfigError::ConnectionNotFound(id.to_owned()));
        };
        let attached: Vec<&str> =
            self.profiles_using(id).iter().map(|profile| profile.id.as_str()).collect();
        if !attached.is_empty() {
            return Err(ProviderConfigError::Invalid(format!(
                "la connexion `{id}` est encore utilisée par {} ; détache-les d'abord",
                attached.join(", ")
            )));
        }
        self.connections.remove(index);
        self.validate()
    }

    /// Rattache un profil à une connexion de même type et lui en recopie la cible.
    /// Si l'adresse change, le profil perd les valeurs propres à l'ancienne cible.
    pub fn attach_connection(
        &mut self,
        profile_id: &str,
        connection_id: &str,
    ) -> Result<Option<TargetChangeReport>, ProviderConfigError> {
        let connection = self
            .connection(connection_id)
            .cloned()
            .ok_or_else(|| ProviderConfigError::ConnectionNotFound(connection_id.to_owned()))?;
        let mut next = self.clone();
        let profile = next
            .providers
            .iter_mut()
            .find(|profile| profile.id == profile_id)
            .ok_or_else(|| ProviderConfigError::NotFound(profile_id.to_owned()))?;
        if profile.kind != connection.kind {
            return Err(ProviderConfigError::Invalid(format!(
                "le profil `{profile_id}` ({}) ne peut pas utiliser la connexion `{connection_id}` ({})",
                profile.kind.as_str(),
                connection.kind.as_str()
            )));
        }
        let previous = profile.model_target();
        connection.apply_to(profile);
        let report = profile.reset_after_target_change(&previous);
        next.schema_version = Self::CURRENT_SCHEMA_VERSION;
        next.validate()?;
        *self = next;
        Ok(report)
    }

    /// Détache un profil de sa connexion ; il garde l'adresse recopiée et reprend
    /// sa propre entrée de trousseau. Retourne la connexion quittée.
    pub fn detach_connection(&mut self, profile_id: &str) -> Result<String, ProviderConfigError> {
        let mut next = self.clone();
        let profile = next
            .providers
            .iter_mut()
            .find(|profile| profile.id == profile_id)
            .ok_or_else(|| ProviderConfigError::NotFound(profile_id.to_owned()))?;
        let previous = profile.connection.take().ok_or_else(|| {
            ProviderConfigError::Invalid(format!(
                "le profil `{profile_id}` n'utilise aucune connexion"
            ))
        })?;
        next.validate()?;
        *self = next;
        Ok(previous)
    }

    /// Définit un default pour une seule capacité sans affecter les autres.
    pub fn set_default_for(
        &mut self,
        capability: AiCapability,
        id: &str,
    ) -> Result<(), ProviderConfigError> {
        let profile = self.get(id).ok_or_else(|| ProviderConfigError::NotFound(id.to_owned()))?;
        if !profile.supports(capability) {
            return Err(ProviderConfigError::Invalid(format!(
                "le profil `{id}` ne supporte pas `{capability}`"
            )));
        }
        self.default_providers.insert(capability, id.to_owned());
        self.validate()
    }

    /// Retire le défaut d'une capacité ; renvoie le profil qui l'occupait.
    pub fn clear_default_for(&mut self, capability: AiCapability) -> Option<String> {
        self.default_providers.remove(&capability)
    }

    /// Profil par défaut déclaré pour une capacité, sans résolution implicite.
    #[must_use]
    pub fn default_for(&self, capability: AiCapability) -> Option<&ProviderProfile> {
        self.default_providers.get(&capability).and_then(|id| self.get(id))
    }

    /// Capacités dont ce profil est le défaut, dans l'ordre de la taxonomie.
    #[must_use]
    pub fn default_capabilities_of(&self, id: &str) -> Vec<AiCapability> {
        self.default_providers
            .iter()
            .filter(|(_, default_id)| default_id.as_str() == id)
            .map(|(capability, _)| *capability)
            .collect()
    }

    #[must_use]
    pub fn get(&self, id: &str) -> Option<&ProviderProfile> {
        self.providers.iter().find(|profile| profile.id == id)
    }

    /// Le profil `id`, ou l'erreur partagée « profil introuvable » qui nomme la commande
    /// qui liste les profils.
    pub fn require(&self, id: &str) -> Result<&ProviderProfile, ProviderConfigError> {
        self.get(id).ok_or_else(|| ProviderConfigError::NotFound(id.to_owned()))
    }

    /// Variante mutable de [`Self::require`].
    pub fn require_mut(&mut self, id: &str) -> Result<&mut ProviderProfile, ProviderConfigError> {
        self.providers
            .iter_mut()
            .find(|profile| profile.id == id)
            .ok_or_else(|| ProviderConfigError::NotFound(id.to_owned()))
    }

    pub fn resolve_for(
        &self,
        capability: AiCapability,
        explicit_profile: Option<&str>,
    ) -> Result<ResolvedProvider<'_>, ProviderConfigError> {
        if let Some(id) = explicit_profile {
            let profile =
                self.get(id).ok_or_else(|| ProviderConfigError::NotFound(id.to_owned()))?;
            if !profile.supports(capability) {
                return Err(ProviderConfigError::Invalid(format!(
                    "le profil `{id}` ne supporte pas la capacité demandée `{capability}`"
                )));
            }
            return Ok(ResolvedProvider { profile, source: DefaultSource::Explicit });
        }
        if let Some(id) = self.default_providers.get(&capability) {
            let profile = self.get(id).ok_or_else(|| ProviderConfigError::NotFound(id.clone()))?;
            if !profile.supports(capability) {
                return Err(ProviderConfigError::Invalid(format!(
                    "le fournisseur par défaut `{id}` ne supporte pas la capacité demandée `{capability}`"
                )));
            }
            return Ok(ResolvedProvider { profile, source: DefaultSource::CapabilityDefault });
        }
        let candidates: Vec<_> =
            self.providers.iter().filter(|profile| profile.supports(capability)).collect();
        match candidates.as_slice() {
            [profile] => {
                Ok(ResolvedProvider { profile, source: DefaultSource::UniqueCompatibleProfile })
            }
            [] => Err(ProviderConfigError::NoCompatibleProfile(capability)),
            _ => Err(ProviderConfigError::Invalid(format!(
                "plusieurs profils supportent `{capability}` ; choisis le défaut de cette capacité avec `nemo config providers defaults set {capability} <profil>` ou passe un profil explicitement"
            ))),
        }
    }

    /// Retourne uniquement les routes de la chaîne qui déclarent la capacité demandée.
    /// Les profils configurés pour d'autres capacités sont ignorés sans modifier
    /// l'ordre relatif des routes compatibles.
    pub fn fallback_chain_for(
        &self,
        id: &str,
        capability: AiCapability,
    ) -> Result<Vec<ProviderProfile>, ProviderConfigError> {
        let primary = self.get(id).ok_or_else(|| ProviderConfigError::NotFound(id.to_owned()))?;
        if !primary.supports(capability) {
            return Err(ProviderConfigError::Invalid(format!(
                "le profil `{id}` ne supporte pas la capacité demandée `{capability}`"
            )));
        }
        Ok(self
            .fallback_chain(id)?
            .into_iter()
            .filter(|profile| profile.supports(capability))
            .collect())
    }

    pub fn fallback_chain(&self, id: &str) -> Result<Vec<ProviderProfile>, ProviderConfigError> {
        fn visit(
            registry: &ProviderRegistry,
            id: &str,
            visiting: &mut HashSet<String>,
            visited: &mut HashSet<String>,
            output: &mut Vec<ProviderProfile>,
        ) -> Result<(), ProviderConfigError> {
            if visiting.contains(id) {
                return Err(ProviderConfigError::Invalid(
                    "cycle détecté dans les profils fallback".to_owned(),
                ));
            }
            if visited.contains(id) {
                return Ok(());
            }
            let profile = registry
                .get(id)
                .cloned()
                .ok_or_else(|| ProviderConfigError::NotFound(id.to_owned()))?;
            visiting.insert(id.to_owned());
            output.push(profile.clone());
            for child in &profile.fallback_profiles {
                visit(registry, child, visiting, visited, output)?;
            }
            visiting.remove(id);
            visited.insert(id.to_owned());
            Ok(())
        }
        let mut visiting = HashSet::new();
        let mut visited = HashSet::new();
        let mut output = Vec::new();
        visit(self, id, &mut visiting, &mut visited, &mut output)?;
        Ok(output)
    }
}
