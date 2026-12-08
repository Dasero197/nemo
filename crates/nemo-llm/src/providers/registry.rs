//! Registres des profils LLM et des defaults transversaux.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use super::{MAX_FALLBACK_PROFILES, ProviderConfigError, ProviderProfile};

/// Registre séparé du vault ; les profils ne contiennent que des réglages non secrets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderRegistry {
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_provider: Option<String>,
    #[serde(default)]
    pub providers: Vec<ProviderProfile>,
}

impl Default for ProviderRegistry {
    fn default() -> Self {
        Self {
            schema_version: Self::CURRENT_SCHEMA_VERSION,
            default_provider: None,
            providers: Vec::new(),
        }
    }
}

impl ProviderRegistry {
    pub const CURRENT_SCHEMA_VERSION: u32 = 1;

    /// Valide l'ensemble du registre, y compris l'unicité des identifiants.
    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        if self.schema_version != Self::CURRENT_SCHEMA_VERSION {
            return Err(ProviderConfigError::Invalid(format!(
                "version du registre {} non prise en charge (attendue {})",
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
        for profile in &self.providers {
            for fallback_id in &profile.fallback_profiles {
                if self.get(fallback_id).is_none() {
                    return Err(ProviderConfigError::Invalid(format!(
                        "profil fallback `{fallback_id}` référencé par `{}` introuvable",
                        profile.id
                    )));
                }
            }
            if !profile.fallback_profiles.is_empty() {
                let chain = self.fallback_chain(&profile.id)?;
                // Les profils peuvent être configurés progressivement. Tant qu'une
                // capacité manque dans la chaîne, le registre reste éditable ; la
                // construction effective du FallbackProvider refusera toute route
                // incomplète avant le premier appel réseau.
                let chain_has_complete_capacities = chain.iter().all(|candidate| {
                    candidate.max_context_tokens.is_some()
                        && candidate.max_supported_output_tokens.is_some()
                });
                if chain_has_complete_capacities {
                    let primary_budgets = profile.digest_token_budgets()?;
                    for candidate in chain.iter().skip(1) {
                        let fallback_budgets = candidate.digest_token_budgets()?;
                        if fallback_budgets.single_shot_input_tokens
                            < primary_budgets.single_shot_input_tokens
                            || fallback_budgets.single_shot_output_tokens
                                < primary_budgets.single_shot_output_tokens
                            || fallback_budgets.single_shot_output_retry_cap
                                < primary_budgets.single_shot_output_retry_cap
                            || fallback_budgets.map_input_tokens < primary_budgets.map_input_tokens
                            || fallback_budgets.map_output_tokens
                                < primary_budgets.map_output_tokens
                            || fallback_budgets.map_output_retry_cap
                                < primary_budgets.map_output_retry_cap
                            || fallback_budgets.reduce_input_tokens
                                < primary_budgets.reduce_input_tokens
                            || fallback_budgets.reduce_output_tokens
                                < primary_budgets.reduce_output_tokens
                            || fallback_budgets.reduce_output_retry_cap
                                < primary_budgets.reduce_output_retry_cap
                            || fallback_budgets.reduce_max_children
                                < primary_budgets.reduce_max_children
                        {
                            return Err(ProviderConfigError::Invalid(format!(
                                "le profil fallback `{}` ne peut pas respecter les budgets Digest du profil principal `{}` ; ajuste ses capacités ou ses ratios",
                                candidate.id, profile.id
                            )));
                        }
                    }
                }
            }
        }
        if let Some(default_id) = &self.default_provider {
            if !self.providers.iter().any(|profile| profile.id == *default_id) {
                return Err(ProviderConfigError::Invalid(format!(
                    "le fournisseur par défaut `{default_id}` n'existe pas"
                )));
            }
        }
        Ok(())
    }

    /// Ajoute ou remplace un profil après validation ; aucune sélection implicite si plusieurs profils existent.
    pub fn upsert(&mut self, profile: ProviderProfile) -> Result<(), ProviderConfigError> {
        profile.validate()?;
        if let Some(existing) = self.providers.iter_mut().find(|item| item.id == profile.id) {
            *existing = profile;
        } else {
            self.providers.push(profile);
        }
        self.validate()
    }

    /// Supprime un profil sans toucher au coffre d'identifiants du système.
    pub fn remove(&mut self, id: &str) -> Result<(), ProviderConfigError> {
        let Some(index) = self.providers.iter().position(|profile| profile.id == id) else {
            return Err(ProviderConfigError::NotFound(id.to_owned()));
        };
        self.providers.remove(index);
        if self.default_provider.as_deref() == Some(id) {
            self.default_provider = None;
        }
        self.validate()
    }

    /// Définit explicitement le fournisseur par défaut.
    pub fn set_default(&mut self, id: &str) -> Result<(), ProviderConfigError> {
        if !self.providers.iter().any(|profile| profile.id == id) {
            return Err(ProviderConfigError::NotFound(id.to_owned()));
        }
        self.default_provider = Some(id.to_owned());
        self.validate()
    }

    /// Supprime la sélection legacy sans toucher aux profils configurés.
    pub fn clear_default(&mut self) {
        self.default_provider = None;
    }

    /// Recherche un profil par son identifiant local.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&ProviderProfile> {
        self.providers.iter().find(|profile| profile.id == id)
    }

    /// Résout la chaîne ordonnée sans doublon : primaire, puis ses alternatives
    /// directes et les alternatives de celles-ci. Un cycle est une erreur de configuration.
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
            if output.len() > MAX_FALLBACK_PROFILES {
                return Err(ProviderConfigError::Invalid(format!(
                    "la chaîne fallback dépasse {} profils",
                    MAX_FALLBACK_PROFILES + 1
                )));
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
        if output.len() > MAX_FALLBACK_PROFILES + 1 {
            return Err(ProviderConfigError::Invalid(format!(
                "la chaîne fallback dépasse {} profils",
                MAX_FALLBACK_PROFILES + 1
            )));
        }
        Ok(output)
    }

    /// Retourne le profil par défaut s'il est configuré.
    #[must_use]
    pub fn default_profile(&self) -> Option<&ProviderProfile> {
        self.default_provider.as_deref().and_then(|id| self.get(id))
    }
}

/// Valeurs par défaut transversales de la CLI, séparées du contexte académique.
/// Les valeurs sont des références ou paramètres non secrets ; aucun token API n'y est admis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefaultsRegistry {
    pub schema_version: u32,
    #[serde(default)]
    pub values: BTreeMap<String, String>,
}

impl Default for DefaultsRegistry {
    fn default() -> Self {
        Self { schema_version: Self::CURRENT_SCHEMA_VERSION, values: BTreeMap::new() }
    }
}

impl DefaultsRegistry {
    pub const CURRENT_SCHEMA_VERSION: u32 = 2;

    /// Clés actuellement appliquées par la CLI. La liste s'étend avec les fonctionnalités.
    pub const SUPPORTED_KEYS: &'static [&'static str] = &[
        "vault.path",
        "digest.provider",
        "digest.model",
        "digest.detail_level",
        "digest.temperature",
        "digest.max_output_tokens",
        "digest.timeout_seconds",
        "question_generation.max_questions",
        "quiz.count",
        "quiz.repeat_after_days",
        "asr.default_engine",
        "asr.default_model",
        "asr.default_transcribe_set",
        "asr.language",
        "asr.timeout_seconds",
        "asr.whisper_cpp_program",
        "asr.legacy_model_reference",
        "extract.ocr",
        "extract.ocr_languages",
        "update.check",
    ];

    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        if self.schema_version != Self::CURRENT_SCHEMA_VERSION {
            return Err(ProviderConfigError::Invalid(format!(
                "version des defaults {} non prise en charge (attendue {})",
                self.schema_version,
                Self::CURRENT_SCHEMA_VERSION
            )));
        }
        for (key, value) in &self.values {
            if !Self::SUPPORTED_KEYS.contains(&key.as_str()) {
                return Err(ProviderConfigError::Invalid(format!(
                    "clé de default inconnue `{key}` ; clés disponibles : {}",
                    Self::SUPPORTED_KEYS.join(", ")
                )));
            }
            if value.trim().is_empty()
                || value.chars().count() > 2_048
                || value.chars().any(char::is_control)
            {
                return Err(ProviderConfigError::Invalid(format!(
                    "valeur de default vide, trop longue ou invalide pour `{key}`"
                )));
            }
            match key.as_str() {
                "extract.ocr" if !matches!(value.as_str(), "true" | "false") => {
                    return Err(ProviderConfigError::Invalid(
                        "extract.ocr doit valoir true ou false".to_owned(),
                    ));
                }
                "update.check" if !matches!(value.as_str(), "true" | "false") => {
                    return Err(ProviderConfigError::Invalid(
                        "update.check doit valoir true ou false".to_owned(),
                    ));
                }
                "extract.ocr_languages" if !matches!(value.as_str(), "fra" | "eng" | "fra+eng") => {
                    return Err(ProviderConfigError::Invalid(
                        "extract.ocr_languages doit valoir fra, eng ou fra+eng".to_owned(),
                    ));
                }
                "digest.temperature" => {
                    let temperature = value.parse::<f32>().map_err(|_| {
                        ProviderConfigError::Invalid(
                            "digest.temperature doit être un nombre".to_owned(),
                        )
                    })?;
                    if !temperature.is_finite() || !(0.0..=2.0).contains(&temperature) {
                        return Err(ProviderConfigError::Invalid(
                            "digest.temperature doit être comprise entre 0 et 2".to_owned(),
                        ));
                    }
                }
                "digest.detail_level"
                    if !matches!(value.as_str(), "concise" | "standard" | "detailed") =>
                {
                    return Err(ProviderConfigError::Invalid(
                        "digest.detail_level doit valoir concise, standard ou detailed".to_owned(),
                    ));
                }
                "digest.max_output_tokens" => {
                    let tokens = value.parse::<u32>().map_err(|_| {
                        ProviderConfigError::Invalid(
                            "digest.max_output_tokens doit être un entier".to_owned(),
                        )
                    })?;
                    if tokens == 0 {
                        return Err(ProviderConfigError::Invalid(
                            "digest.max_output_tokens historique doit être strictement positif"
                                .to_owned(),
                        ));
                    }
                }
                "digest.timeout_seconds" => {
                    let seconds = value.parse::<u64>().map_err(|_| {
                        ProviderConfigError::Invalid(
                            "digest.timeout_seconds doit être un entier".to_owned(),
                        )
                    })?;
                    if !(1..=600).contains(&seconds) {
                        return Err(ProviderConfigError::Invalid(
                            "digest.timeout_seconds doit être compris entre 1 et 600".to_owned(),
                        ));
                    }
                }
                "question_generation.max_questions" => {
                    let count = value.parse::<usize>().map_err(|_| {
                        ProviderConfigError::Invalid(
                            "question_generation.max_questions doit être un entier".to_owned(),
                        )
                    })?;
                    if !(1..=crate::MAX_SUPPORTED_QUESTION_DRAFTS).contains(&count) {
                        return Err(ProviderConfigError::Invalid(format!(
                            "question_generation.max_questions doit être compris entre 1 et {}",
                            crate::MAX_SUPPORTED_QUESTION_DRAFTS
                        )));
                    }
                }
                "quiz.count" => {
                    let count = value.parse::<usize>().map_err(|_| {
                        ProviderConfigError::Invalid("quiz.count doit être un entier".to_owned())
                    })?;
                    if !(1..=100).contains(&count) {
                        return Err(ProviderConfigError::Invalid(
                            "quiz.count doit être compris entre 1 et 100".to_owned(),
                        ));
                    }
                }
                "quiz.repeat_after_days" => {
                    value.parse::<u32>().map_err(|_| {
                        ProviderConfigError::Invalid(
                            "quiz.repeat_after_days doit être un entier non négatif".to_owned(),
                        )
                    })?;
                }
                "asr.default_engine"
                    if !matches!(value.as_str(), "faster-whisper" | "whisper.cpp") =>
                {
                    return Err(ProviderConfigError::Invalid(
                        "asr.default_engine doit valoir faster-whisper ou whisper.cpp".to_owned(),
                    ));
                }
                "asr.default_model"
                    if !matches!(
                        value.as_str(),
                        "tiny" | "base" | "small" | "medium" | "large-v3"
                    ) =>
                {
                    return Err(ProviderConfigError::Invalid(
                        "asr.default_model doit être un ID du catalogue ASR".to_owned(),
                    ));
                }
                "asr.default_transcribe_set" => {
                    let valid = !value.is_empty()
                        && value.len() <= 48
                        && value.bytes().all(|byte| {
                            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                        })
                        && value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                        && value.as_bytes().last().is_some_and(u8::is_ascii_alphanumeric);
                    if !valid {
                        return Err(ProviderConfigError::Invalid(
                            "asr.default_transcribe_set doit être un identifiant slug valide"
                                .to_owned(),
                        ));
                    }
                }
                "asr.language"
                    if value != "auto"
                        && (!(2..=3).contains(&value.len())
                            || !value.bytes().all(|byte| byte.is_ascii_alphabetic())) =>
                {
                    return Err(ProviderConfigError::Invalid(
                        "asr.language doit être auto ou un code alphanumérique court".to_owned(),
                    ));
                }
                "asr.timeout_seconds" => {
                    let seconds = value.trim().parse::<u64>().map_err(|_| {
                        ProviderConfigError::Invalid(
                            "asr.timeout_seconds doit être un entier".to_owned(),
                        )
                    })?;
                    if !(1..=86_400).contains(&seconds) {
                        return Err(ProviderConfigError::Invalid(
                            "asr.timeout_seconds doit être compris entre 1 et 86400".to_owned(),
                        ));
                    }
                }
                "asr.whisper_cpp_program" => {
                    if value.trim().is_empty()
                        || value.chars().count() > 2_048
                        || value.chars().any(char::is_control)
                    {
                        return Err(ProviderConfigError::Invalid(
                            "asr.whisper_cpp_program doit être un nom ou chemin d’exécutable valide".to_owned(),
                        ));
                    }
                }
                "asr.legacy_model_reference"
                    if value.trim().is_empty()
                        || value.chars().count() > 2_048
                        || value.chars().any(char::is_control) =>
                {
                    return Err(ProviderConfigError::Invalid(
                        "asr.legacy_model_reference est invalide".to_owned(),
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn set(&mut self, key: &str, value: &str) -> Result<(), ProviderConfigError> {
        let key = key.trim();
        let value = value.trim();
        if !Self::SUPPORTED_KEYS.contains(&key) {
            return Err(ProviderConfigError::Invalid(format!(
                "clé de default inconnue `{key}` ; clés disponibles : {}",
                Self::SUPPORTED_KEYS.join(", ")
            )));
        }
        if value.is_empty() || value.chars().count() > 2_048 || value.chars().any(char::is_control)
        {
            return Err(ProviderConfigError::Invalid(
                "valeur de default vide ou invalide".to_owned(),
            ));
        }
        let previous = self.values.insert(key.to_owned(), value.to_owned());
        if let Err(error) = self.validate() {
            match previous {
                Some(previous) => {
                    self.values.insert(key.to_owned(), previous);
                }
                None => {
                    self.values.remove(key);
                }
            }
            return Err(error);
        }
        Ok(())
    }

    pub fn reset(&mut self, key: Option<&str>) -> Result<(), ProviderConfigError> {
        match key {
            Some(key) => {
                if !Self::SUPPORTED_KEYS.contains(&key) {
                    return Err(ProviderConfigError::Invalid(format!(
                        "clé de default inconnue `{key}`"
                    )));
                }
                self.values.remove(key);
            }
            None => self.values.clear(),
        }
        self.validate()
    }

    /// Résolution sans deviner : explicite > defaults configurés > ancien default provider > option unique.
    pub fn resolve(
        &self,
        key: &str,
        explicit: Option<&str>,
        legacy_default: Option<&str>,
        available: &[String],
    ) -> Result<ResolvedDefault, ProviderConfigError> {
        self.validate()?;
        if !Self::SUPPORTED_KEYS.contains(&key) {
            return Err(ProviderConfigError::Invalid(format!("clé de default inconnue `{key}`")));
        }
        let (candidate, source) = if let Some(value) = explicit {
            (Some(value), DefaultSource::Explicit)
        } else if let Some(value) = self.values.get(key).map(String::as_str) {
            (Some(value), DefaultSource::Configured)
        } else if let Some(value) = legacy_default {
            (Some(value), DefaultSource::LegacyProviderDefault)
        } else if available.len() == 1 {
            (available.first().map(String::as_str), DefaultSource::UniqueOption)
        } else {
            (None, DefaultSource::None)
        };

        if let Some(value) = candidate {
            if !available.iter().any(|option| option.as_str() == value) {
                return Err(ProviderConfigError::NotFound(format!(
                    "`{value}` (sélection pour `{key}`)"
                )));
            }
            return Ok(ResolvedDefault { value: value.to_owned(), source });
        }
        if available.is_empty() {
            return Err(ProviderConfigError::NotFound(format!(
                "aucune option disponible pour `{key}`"
            )));
        }
        Err(ProviderConfigError::Invalid(format!(
            "plusieurs options sont disponibles pour `{key}` ({}); configure `nemo config defaults set {key} <ref>`",
            available.join(", ")
        )))
    }

    /// Retire une référence des defaults lorsqu'un profil ciblé est supprimé.
    pub fn remove_value(&mut self, key: &str, value: &str) {
        if self.values.get(key).is_some_and(|current| current == value) {
            self.values.remove(key);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultSource {
    Explicit,
    Configured,
    LegacyProviderDefault,
    UniqueOption,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedDefault {
    pub value: String,
    pub source: DefaultSource,
}
