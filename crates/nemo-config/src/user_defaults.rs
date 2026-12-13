//! Préférences transversales de l'utilisateur (`nemo config defaults`).
//!
//! Ce registre ne contient que des références et paramètres non secrets ; aucun
//! jeton d'API n'y est admis. Chaque fonctionnalité lit les clés qui la concernent.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Plafond absolu du nombre de questions demandées en une génération.
pub const MAX_QUESTION_GENERATION_COUNT: usize = 500;

/// Erreur de validation ou de résolution d'une préférence utilisateur.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum UserDefaultsError {
    #[error("préférence invalide : {0}")]
    Invalid(String),
    #[error("référence `{0}` introuvable")]
    NotFound(String),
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
        "digest.enrichment",
        "digest.temperature",
        "digest.max_output_tokens",
        "digest.timeout_seconds",
        "digest.compaction",
        "compaction.provider",
        "compaction.nettoyage.provider",
        "compaction.condensation.provider",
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
        "asr.remote.provider",
        "asr.remote.segment_seconds",
        "extract.ocr",
        "extract.ocr_languages",
        "update.check",
        "notifications.enabled",
        "notifications.events",
        "notifications.min_task_seconds",
        "notifications.input_wait_seconds",
        "notifications.when_focus_unknown",
        "notifications.backend",
        "notifications.focus_detection",
    ];

    pub fn validate(&self) -> Result<(), UserDefaultsError> {
        if self.schema_version != Self::CURRENT_SCHEMA_VERSION {
            return Err(UserDefaultsError::Invalid(format!(
                "version des defaults {} non prise en charge (attendue {})",
                self.schema_version,
                Self::CURRENT_SCHEMA_VERSION
            )));
        }
        for (key, value) in &self.values {
            if !Self::SUPPORTED_KEYS.contains(&key.as_str()) {
                return Err(UserDefaultsError::Invalid(format!(
                    "clé de default inconnue `{key}` ; clés disponibles : {}",
                    Self::SUPPORTED_KEYS.join(", ")
                )));
            }
            if value.trim().is_empty()
                || value.chars().count() > 2_048
                || value.chars().any(char::is_control)
            {
                return Err(UserDefaultsError::Invalid(format!(
                    "valeur de default vide, trop longue ou invalide pour `{key}`"
                )));
            }
            match key.as_str() {
                "extract.ocr" if !matches!(value.as_str(), "true" | "false") => {
                    return Err(UserDefaultsError::Invalid(
                        "extract.ocr doit valoir true ou false".to_owned(),
                    ));
                }
                "digest.compaction"
                    if !matches!(
                        value.as_str(),
                        "auto" | "normalisation" | "nettoyage" | "condensation"
                    ) =>
                {
                    return Err(UserDefaultsError::Invalid(
                        "digest.compaction doit valoir auto, normalisation, nettoyage ou condensation"
                            .to_owned(),
                    ));
                }
                "digest.enrichment" if !matches!(value.as_str(), "true" | "false") => {
                    return Err(UserDefaultsError::Invalid(
                        "digest.enrichment doit valoir true ou false".to_owned(),
                    ));
                }
                "update.check" if !matches!(value.as_str(), "true" | "false") => {
                    return Err(UserDefaultsError::Invalid(
                        "update.check doit valoir true ou false".to_owned(),
                    ));
                }
                "notifications.enabled" | "notifications.focus_detection"
                    if !matches!(value.as_str(), "true" | "false") =>
                {
                    return Err(UserDefaultsError::Invalid(format!(
                        "{key} doit valoir true ou false"
                    )));
                }
                "notifications.min_task_seconds"
                    if !value.parse::<u64>().is_ok_and(|seconds| seconds <= 86_400) =>
                {
                    return Err(UserDefaultsError::Invalid(
                        "notifications.min_task_seconds doit être compris entre 0 et 86400"
                            .to_owned(),
                    ));
                }
                "notifications.input_wait_seconds"
                    if !value.parse::<u64>().is_ok_and(|seconds| seconds <= 3_600) =>
                {
                    return Err(UserDefaultsError::Invalid(
                        "notifications.input_wait_seconds doit être compris entre 0 et 3600"
                            .to_owned(),
                    ));
                }
                "notifications.when_focus_unknown"
                    if !matches!(value.as_str(), "notify" | "skip") =>
                {
                    return Err(UserDefaultsError::Invalid(
                        "notifications.when_focus_unknown doit valoir notify ou skip".to_owned(),
                    ));
                }
                "notifications.backend"
                    if !matches!(value.as_str(), "auto" | "terminal" | "system") =>
                {
                    return Err(UserDefaultsError::Invalid(
                        "notifications.backend doit valoir auto, terminal ou system".to_owned(),
                    ));
                }
                "notifications.events"
                    if !value.split(',').map(str::trim).filter(|item| !item.is_empty()).all(
                        |item| matches!(item, "task_completed" | "task_failed" | "input_required"),
                    ) =>
                {
                    return Err(UserDefaultsError::Invalid(
                        "notifications.events accepte task_completed, task_failed, input_required"
                            .to_owned(),
                    ));
                }
                "extract.ocr_languages" if !matches!(value.as_str(), "fra" | "eng" | "fra+eng") => {
                    return Err(UserDefaultsError::Invalid(
                        "extract.ocr_languages doit valoir fra, eng ou fra+eng".to_owned(),
                    ));
                }
                "digest.temperature" => {
                    let temperature = value.parse::<f32>().map_err(|_| {
                        UserDefaultsError::Invalid(
                            "digest.temperature doit être un nombre".to_owned(),
                        )
                    })?;
                    if !temperature.is_finite() || !(0.0..=2.0).contains(&temperature) {
                        return Err(UserDefaultsError::Invalid(
                            "digest.temperature doit être comprise entre 0 et 2".to_owned(),
                        ));
                    }
                }
                "digest.detail_level"
                    if !matches!(value.as_str(), "concise" | "standard" | "detailed") =>
                {
                    return Err(UserDefaultsError::Invalid(
                        "digest.detail_level doit valoir concise, standard ou detailed".to_owned(),
                    ));
                }
                "digest.max_output_tokens" => {
                    let tokens = value.parse::<u32>().map_err(|_| {
                        UserDefaultsError::Invalid(
                            "digest.max_output_tokens doit être un entier".to_owned(),
                        )
                    })?;
                    if tokens == 0 {
                        return Err(UserDefaultsError::Invalid(
                            "digest.max_output_tokens historique doit être strictement positif"
                                .to_owned(),
                        ));
                    }
                }
                "digest.timeout_seconds" => {
                    let seconds = value.parse::<u64>().map_err(|_| {
                        UserDefaultsError::Invalid(
                            "digest.timeout_seconds doit être un entier".to_owned(),
                        )
                    })?;
                    if !(1..=600).contains(&seconds) {
                        return Err(UserDefaultsError::Invalid(
                            "digest.timeout_seconds doit être compris entre 1 et 600".to_owned(),
                        ));
                    }
                }
                "question_generation.max_questions" => {
                    let count = value.parse::<usize>().map_err(|_| {
                        UserDefaultsError::Invalid(
                            "question_generation.max_questions doit être un entier".to_owned(),
                        )
                    })?;
                    if !(1..=MAX_QUESTION_GENERATION_COUNT).contains(&count) {
                        return Err(UserDefaultsError::Invalid(format!(
                            "question_generation.max_questions doit être compris entre 1 et {}",
                            MAX_QUESTION_GENERATION_COUNT
                        )));
                    }
                }
                "quiz.count" => {
                    let count = value.parse::<usize>().map_err(|_| {
                        UserDefaultsError::Invalid("quiz.count doit être un entier".to_owned())
                    })?;
                    if !(1..=100).contains(&count) {
                        return Err(UserDefaultsError::Invalid(
                            "quiz.count doit être compris entre 1 et 100".to_owned(),
                        ));
                    }
                }
                "quiz.repeat_after_days" => {
                    value.parse::<u32>().map_err(|_| {
                        UserDefaultsError::Invalid(
                            "quiz.repeat_after_days doit être un entier non négatif".to_owned(),
                        )
                    })?;
                }
                "asr.default_engine"
                    if !matches!(value.as_str(), "faster-whisper" | "whisper.cpp" | "remote") =>
                {
                    return Err(UserDefaultsError::Invalid(
                        "asr.default_engine doit valoir faster-whisper, whisper.cpp ou remote"
                            .to_owned(),
                    ));
                }
                "asr.remote.segment_seconds" => {
                    let seconds = value.trim().parse::<u64>().map_err(|_| {
                        UserDefaultsError::Invalid(
                            "asr.remote.segment_seconds doit être un entier".to_owned(),
                        )
                    })?;
                    if !(60..=1_800).contains(&seconds) {
                        return Err(UserDefaultsError::Invalid(
                            "asr.remote.segment_seconds doit être compris entre 60 et 1800"
                                .to_owned(),
                        ));
                    }
                }
                "asr.default_model"
                    if !matches!(
                        value.as_str(),
                        "tiny" | "base" | "small" | "medium" | "large-v3"
                    ) =>
                {
                    return Err(UserDefaultsError::Invalid(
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
                        return Err(UserDefaultsError::Invalid(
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
                    return Err(UserDefaultsError::Invalid(
                        "asr.language doit être auto ou un code alphanumérique court".to_owned(),
                    ));
                }
                "asr.timeout_seconds" => {
                    let seconds = value.trim().parse::<u64>().map_err(|_| {
                        UserDefaultsError::Invalid(
                            "asr.timeout_seconds doit être un entier".to_owned(),
                        )
                    })?;
                    if !(1..=86_400).contains(&seconds) {
                        return Err(UserDefaultsError::Invalid(
                            "asr.timeout_seconds doit être compris entre 1 et 86400".to_owned(),
                        ));
                    }
                }
                "asr.whisper_cpp_program" => {
                    if value.trim().is_empty()
                        || value.chars().count() > 2_048
                        || value.chars().any(char::is_control)
                    {
                        return Err(UserDefaultsError::Invalid(
                            "asr.whisper_cpp_program doit être un nom ou chemin d’exécutable valide".to_owned(),
                        ));
                    }
                }
                "asr.legacy_model_reference"
                    if value.trim().is_empty()
                        || value.chars().count() > 2_048
                        || value.chars().any(char::is_control) =>
                {
                    return Err(UserDefaultsError::Invalid(
                        "asr.legacy_model_reference est invalide".to_owned(),
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn set(&mut self, key: &str, value: &str) -> Result<(), UserDefaultsError> {
        let key = key.trim();
        let value = value.trim();
        if !Self::SUPPORTED_KEYS.contains(&key) {
            return Err(UserDefaultsError::Invalid(format!(
                "clé de default inconnue `{key}` ; clés disponibles : {}",
                Self::SUPPORTED_KEYS.join(", ")
            )));
        }
        if value.is_empty() || value.chars().count() > 2_048 || value.chars().any(char::is_control)
        {
            return Err(UserDefaultsError::Invalid(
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

    pub fn reset(&mut self, key: Option<&str>) -> Result<(), UserDefaultsError> {
        match key {
            Some(key) => {
                if !Self::SUPPORTED_KEYS.contains(&key) {
                    return Err(UserDefaultsError::Invalid(format!(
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
    ) -> Result<ResolvedDefault, UserDefaultsError> {
        self.validate()?;
        if !Self::SUPPORTED_KEYS.contains(&key) {
            return Err(UserDefaultsError::Invalid(format!("clé de default inconnue `{key}`")));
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
                return Err(UserDefaultsError::NotFound(format!(
                    "`{value}` (sélection pour `{key}`)"
                )));
            }
            return Ok(ResolvedDefault { value: value.to_owned(), source });
        }
        if available.is_empty() {
            return Err(UserDefaultsError::NotFound(format!(
                "aucune option disponible pour `{key}`"
            )));
        }
        Err(UserDefaultsError::Invalid(format!(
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

#[cfg(test)]
mod tests {
    use super::{DefaultSource, DefaultsRegistry, UserDefaultsError};

    #[test]
    fn defaults_resolve_explicit_configured_legacy_and_unique_in_order()
    -> Result<(), UserDefaultsError> {
        let mut defaults = DefaultsRegistry::default();
        let choices = vec!["claude".to_owned(), "gemini".to_owned()];
        assert_eq!(
            defaults.resolve("digest.provider", None, None, &["only".to_owned()])?.source,
            DefaultSource::UniqueOption
        );
        assert!(defaults.resolve("digest.provider", None, None, &choices).is_err());
        assert_eq!(
            defaults.resolve("digest.provider", None, Some("claude"), &choices)?.source,
            DefaultSource::LegacyProviderDefault
        );
        defaults.set("digest.provider", "gemini")?;
        assert_eq!(
            defaults.resolve("digest.provider", None, Some("claude"), &choices)?.value,
            "gemini"
        );
        assert_eq!(
            defaults.resolve("digest.provider", Some("claude"), None, &choices)?.source,
            DefaultSource::Explicit
        );
        assert!(defaults.resolve("digest.provider", None, None, &choices).is_ok());
        Ok(())
    }

    #[test]
    fn digest_generation_defaults_validate_numeric_bounds() -> Result<(), UserDefaultsError> {
        let mut defaults = DefaultsRegistry::default();
        defaults.set("digest.temperature", "0.7")?;
        defaults.set("digest.max_output_tokens", "8192")?;
        defaults.set("digest.timeout_seconds", "240")?;
        assert!(defaults.set("digest.temperature", "NaN").is_err());
        assert_eq!(defaults.values.get("digest.temperature").map(String::as_str), Some("0.7"));
        assert!(defaults.set("digest.temperature", "2.1").is_err());
        assert!(defaults.set("digest.max_output_tokens", "0").is_err());
        assert!(defaults.set("digest.timeout_seconds", "601").is_err());
        Ok(())
    }

    #[test]
    fn question_and_quiz_defaults_validate_supported_ranges() -> Result<(), UserDefaultsError> {
        let mut defaults = DefaultsRegistry::default();
        defaults.set("digest.detail_level", "detailed")?;
        defaults.set("question_generation.max_questions", "50")?;
        defaults.set("quiz.count", "5")?;
        defaults.set("quiz.repeat_after_days", "0")?;
        assert!(defaults.set("question_generation.max_questions", "0").is_err());
        assert!(defaults.set("question_generation.max_questions", "501").is_err());
        assert!(defaults.set("quiz.count", "101").is_err());
        assert!(defaults.set("quiz.repeat_after_days", "-1").is_err());
        assert!(defaults.set("digest.detail_level", "maximum").is_err());
        defaults.set("digest.enrichment", "true")?;
        assert!(defaults.set("digest.enrichment", "oui").is_err());
        assert_eq!(
            defaults.values.get("question_generation.max_questions").map(String::as_str),
            Some("50")
        );
        Ok(())
    }

    #[test]
    fn defaults_reject_unknown_keys_and_empty_values() {
        let mut defaults = DefaultsRegistry::default();
        assert!(defaults.set("api_key", "secret").is_err());
        assert!(defaults.set("digest.provider", " ").is_err());
        assert!(defaults.set("digest.provider", "claude").is_ok());
        assert!(defaults.reset(Some("unsupported.key")).is_err());
    }

    #[test]
    fn notification_defaults_are_validated() {
        let mut defaults = DefaultsRegistry::default();
        assert!(defaults.set("notifications.enabled", "false").is_ok());
        assert!(defaults.set("notifications.enabled", "non").is_err());
        assert!(defaults.set("notifications.events", "task_failed,input_required").is_ok());
        assert!(defaults.set("notifications.events", "task_failed,unknown").is_err());
        assert!(defaults.set("notifications.min_task_seconds", "0").is_ok());
        assert!(defaults.set("notifications.min_task_seconds", "-5").is_err());
        assert!(defaults.set("notifications.input_wait_seconds", "3600").is_ok());
        assert!(defaults.set("notifications.input_wait_seconds", "3601").is_err());
        assert!(defaults.set("notifications.when_focus_unknown", "skip").is_ok());
        assert!(defaults.set("notifications.backend", "dbus").is_err());
        assert!(defaults.set("notifications.focus_detection", "true").is_ok());
    }
}
