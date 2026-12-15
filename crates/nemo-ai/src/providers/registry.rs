//! Registre des profils et résolution par capacité fonctionnelle.
use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use super::{ProviderConfigError, ProviderProfile};
use crate::AiCapability;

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
}

impl Default for ProviderRegistry {
    fn default() -> Self {
        Self {
            schema_version: Self::CURRENT_SCHEMA_VERSION,
            legacy_default_provider: None,
            default_providers: BTreeMap::new(),
            providers: Vec::new(),
        }
    }
}

impl ProviderRegistry {
    /// Version 1 n'a qu'un défaut unique ; la version 2 introduit les defaults
    /// par capacité et la version 3 le mode de sortie structuré. La version 4
    /// retire le défaut unique : seuls restent les defaults par capacité.
    pub const CURRENT_SCHEMA_VERSION: u32 = 4;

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
                self.schema_version = Self::CURRENT_SCHEMA_VERSION;
            }
            Self::CURRENT_SCHEMA_VERSION => {
                if self.legacy_default_provider.is_some() {
                    return Err(ProviderConfigError::Invalid(format!(
                        "`default_provider` n'existe plus dans le registre v{} : choisis un défaut par capacité dans `default_providers`",
                        Self::CURRENT_SCHEMA_VERSION
                    )));
                }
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
        if self.schema_version != Self::CURRENT_SCHEMA_VERSION
            || self.legacy_default_provider.is_some()
        {
            return Err(ProviderConfigError::Invalid(format!(
                "registre v{} non migré (attendu : v{}) ; il doit passer par `migrate_legacy_schema`",
                self.schema_version,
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
            [] => Err(ProviderConfigError::NotFound(format!(
                "aucun profil compatible avec `{capability}`"
            ))),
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
