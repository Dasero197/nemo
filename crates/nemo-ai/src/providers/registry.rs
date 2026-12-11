//! Registre des profils et résolution par capacité fonctionnelle.
use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use super::{ProviderConfigError, ProviderProfile};
use crate::AiCapability;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultSource {
    Explicit,
    CapabilityDefault,
    LegacyTextGenerationDefault,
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
/// `default_provider` est conservé pour lire les fichiers historiques (il ne
/// s'applique qu'à `text_generation`). Les nouveaux defaults sont indépendants
/// par capacité dans `default_providers`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderRegistry {
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_provider: Option<String>,
    #[serde(default)]
    pub default_providers: BTreeMap<AiCapability, String>,
    #[serde(default)]
    pub providers: Vec<ProviderProfile>,
}

impl Default for ProviderRegistry {
    fn default() -> Self {
        Self {
            schema_version: Self::CURRENT_SCHEMA_VERSION,
            default_provider: None,
            default_providers: BTreeMap::new(),
            providers: Vec::new(),
        }
    }
}

impl ProviderRegistry {
    /// Version 1 reste lisible avec un défaut unique ; la version 2 introduit
    /// les defaults par capacité. La version 3 ajoute le mode de sortie structuré.
    pub const CURRENT_SCHEMA_VERSION: u32 = 3;

    /// Migre les registres v1/v2 vers le schéma courant sans perdre les profils.
    pub fn migrate_legacy_schema(&mut self) -> Result<(), ProviderConfigError> {
        match self.schema_version {
            1 => {
                if let Some(id) = self.default_provider.clone() {
                    self.default_providers.entry(AiCapability::TextGeneration).or_insert(id);
                }
                self.schema_version = Self::CURRENT_SCHEMA_VERSION;
            }
            2 => self.schema_version = Self::CURRENT_SCHEMA_VERSION,
            Self::CURRENT_SCHEMA_VERSION => {}
            other => {
                return Err(ProviderConfigError::Invalid(format!(
                    "version du registre {other} non prise en charge (attendues : 1, 2 ou {})",
                    Self::CURRENT_SCHEMA_VERSION
                )));
            }
        }
        self.validate()
    }

    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        if !matches!(self.schema_version, 1 | 2 | Self::CURRENT_SCHEMA_VERSION) {
            return Err(ProviderConfigError::Invalid(format!(
                "version du registre {} non prise en charge (attendues : 1, 2 ou {})",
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
        if let Some(id) = &self.default_provider {
            if !self
                .providers
                .iter()
                .any(|profile| profile.id == *id && profile.supports(AiCapability::TextGeneration))
            {
                return Err(ProviderConfigError::Invalid(format!(
                    "le fournisseur historique par défaut `{id}` est absent ou ne supporte pas text_generation"
                )));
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
        if self.default_provider.as_deref() == Some(id) {
            self.default_provider = None;
        }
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
        if capability == AiCapability::TextGeneration {
            self.default_provider = Some(id.to_owned());
        }
        self.validate()
    }

    pub fn clear_default_for(&mut self, capability: AiCapability) {
        self.default_providers.remove(&capability);
        if capability == AiCapability::TextGeneration {
            self.default_provider = None;
        }
    }

    /// API de compatibilité : le default historique ne concerne que le texte.
    pub fn set_default(&mut self, id: &str) -> Result<(), ProviderConfigError> {
        let profile = self.get(id).ok_or_else(|| ProviderConfigError::NotFound(id.to_owned()))?;
        if !profile.supports(AiCapability::TextGeneration) {
            return Err(ProviderConfigError::Invalid(format!(
                "le profil `{id}` ne supporte pas text_generation"
            )));
        }
        self.default_provider = Some(id.to_owned());
        self.default_providers.insert(AiCapability::TextGeneration, id.to_owned());
        self.validate()
    }

    pub fn clear_default(&mut self) {
        self.default_provider = None;
        self.default_providers.remove(&AiCapability::TextGeneration);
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
        if capability == AiCapability::TextGeneration {
            if let Some(id) = &self.default_provider {
                let profile =
                    self.get(id).ok_or_else(|| ProviderConfigError::NotFound(id.clone()))?;
                if !profile.supports(AiCapability::TextGeneration) {
                    return Err(ProviderConfigError::Invalid(format!(
                        "le fournisseur historique par défaut `{id}` ne supporte pas text_generation"
                    )));
                }
                return Ok(ResolvedProvider {
                    profile,
                    source: DefaultSource::LegacyTextGenerationDefault,
                });
            }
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
                "plusieurs profils supportent `{capability}` ; définir un provider par défaut ou choisir un profil explicitement"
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

    #[must_use]
    pub fn default_profile(&self) -> Option<&ProviderProfile> {
        self.default_providers
            .get(&AiCapability::TextGeneration)
            .or(self.default_provider.as_ref())
            .and_then(|id| self.get(id))
    }
}
