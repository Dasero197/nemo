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
        "digest.model",
        "digest.detail_level",
        "digest.enrichment",
        "digest.temperature",
        "digest.max_output_tokens",
        "digest.timeout_seconds",
        "digest.compaction",
        "transcript.hesitations",
        "question_generation.max_questions",
        "quiz.count",
        "quiz.repeat_after_days",
        "asr.default_engine",
        "asr.default_model",
        "asr.default_transcribe_set",
        "asr.language",
        "asr.timeout_seconds",
        "asr.whisper_cpp_program",
        "asr.local.engine",
        "asr.legacy_model_reference",
        "asr.remote.segment_seconds",
        "audio.profile",
        "audio.voice_enhancement",
        "audio.rnnoise.model",
        "audio.rnnoise.mix_percent",
        "audio.deep_filter.attenuation_limit_db",
        "audio.deep_filter.post_filter",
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
        "onboarding.postpone_hours",
        "workload.warn_calls",
        "workload.confirm_calls",
        "workload.warn_amplification",
        "workload.confirm_amplification",
    ];

    /// Clés retirées : le profil fournisseur d'une fonctionnalité est désormais
    /// le défaut de la capacité qu'elle déclare (registre `nemo-ai`). Un ancien
    /// fichier qui les contient reste lisible ; `take_retired_keys` les extrait
    /// pour la migration et elles ne sont plus jamais réécrites.
    pub const RETIRED_KEYS: &'static [&'static str] = &[
        "digest.provider",
        "compaction.provider",
        "compaction.nettoyage.provider",
        "compaction.condensation.provider",
        "asr.remote.provider",
    ];

    /// Retire et renvoie les clés de `RETIRED_KEYS` présentes dans le fichier.
    pub fn take_retired_keys(&mut self) -> BTreeMap<String, String> {
        let mut retired = BTreeMap::new();
        for key in Self::RETIRED_KEYS {
            if let Some(value) = self.values.remove(*key) {
                retired.insert((*key).to_owned(), value);
            }
        }
        retired
    }

    pub fn validate(&self) -> Result<(), UserDefaultsError> {
        if self.schema_version != Self::CURRENT_SCHEMA_VERSION {
            return Err(UserDefaultsError::Invalid(format!(
                "version des defaults {} non prise en charge (attendue {})",
                self.schema_version,
                Self::CURRENT_SCHEMA_VERSION
            )));
        }
        for (key, value) in &self.values {
            if Self::RETIRED_KEYS.contains(&key.as_str()) {
                continue;
            }
            if !Self::SUPPORTED_KEYS.contains(&key.as_str()) {
                return Err(UserDefaultsError::Invalid(format!(
                    "clé de default inconnue `{key}` ; clés disponibles : {}",
                    Self::SUPPORTED_KEYS.join(", ")
                )));
            }
            if (value.trim().is_empty() && !Self::allows_empty(key))
                || value.chars().count() > 2_048
                || value.chars().any(char::is_control)
            {
                return Err(UserDefaultsError::Invalid(format!(
                    "valeur de default vide, trop longue ou invalide pour `{key}`"
                )));
            }
            let Some(spec) = crate::key_spec(key) else {
                return Err(UserDefaultsError::Invalid(format!("clé de default inconnue `{key}`")));
            };
            spec.check(value)?;
        }
        Ok(())
    }

    /// Vrai si `key` accepte une valeur vide (liste de mots : aucun mot).
    fn allows_empty(key: &str) -> bool {
        matches!(
            crate::key_spec(key).map(|spec| spec.rule),
            Some(crate::ValueRule::WordList { .. })
        )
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
        if (value.is_empty() && !Self::allows_empty(key))
            || value.chars().count() > 2_048
            || value.chars().any(char::is_control)
        {
            return Err(UserDefaultsError::Invalid(format!(
                "valeur de default vide, trop longue ou invalide pour `{key}`"
            )));
        }
        // Un nombre décimal s'écrit toujours avec un point et sa plus courte forme : la virgule
        // saisie par l'utilisateur et les écritures comme `1e0` ne sont pas gardées telles quelles.
        // Une liste de mots s'écrit en minuscules, sans doublon, séparée par des virgules.
        let stored = match crate::key_spec(key).map(|spec| spec.rule) {
            Some(crate::ValueRule::Decimal { .. }) => {
                crate::normalize_decimal(value).unwrap_or_else(|| value.to_owned())
            }
            Some(crate::ValueRule::WordList { max_words, max_chars }) => {
                crate::parse_word_list(value, max_words, max_chars)
                    .map_or_else(|_| value.to_owned(), |words| words.join(","))
            }
            _ => value.to_owned(),
        };
        let previous = self.values.insert(key.to_owned(), stored);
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
                // Une clé présente dans le fichier se retire même si elle n'est plus
                // prise en charge : c'est le remède que promet le message de chargement.
                if self.values.remove(key).is_none() && !Self::SUPPORTED_KEYS.contains(&key) {
                    return Err(UserDefaultsError::Invalid(format!(
                        "clé de default inconnue `{key}`"
                    )));
                }
            }
            None => self.values.clear(),
        }
        self.validate()
    }
}

#[cfg(test)]
mod tests {
    use super::{DefaultsRegistry, UserDefaultsError};

    #[test]
    fn empty_value_error_names_the_key() {
        let mut defaults = DefaultsRegistry::default();
        let message = match defaults.set("audio.profile", "  ") {
            Err(error) => error.to_string(),
            Ok(()) => String::new(),
        };
        assert!(message.contains("`audio.profile`"), "{message}");
    }

    #[test]
    fn every_value_error_names_the_key() {
        let long = "x".repeat(3_000);
        for (key, value) in [
            ("audio.profile", ""),
            ("audio.profile", "a\nb"),
            ("audio.profile", long.as_str()),
            ("quiz.count", "abc"),
        ] {
            let mut defaults = DefaultsRegistry::default();
            defaults.values.insert(key.to_owned(), value.to_owned());
            let message = defaults.validate().err().map(|error| error.to_string());
            let expected = key.to_owned();
            assert!(
                message.as_deref().is_some_and(|text| text.contains(&expected)),
                "validate {key}={value:.20}: {message:?}"
            );
            let mut defaults = DefaultsRegistry::default();
            let message = defaults.set(key, value).err().map(|error| error.to_string());
            assert!(
                message.as_deref().is_some_and(|text| text.contains(&expected)),
                "set {key}={value:.20}: {message:?}"
            );
        }
    }

    #[test]
    fn audio_preferences_are_checked_value_by_value() -> Result<(), UserDefaultsError> {
        let mut defaults = DefaultsRegistry::default();
        defaults.set("audio.voice_enhancement", "deep-filter")?;
        defaults.set("audio.profile", "lecture-room")?;
        defaults.set("audio.rnnoise.model", "bd")?;
        defaults.set("audio.deep_filter.post_filter", "true")?;
        for (key, value) in [
            ("audio.voice_enhancement", "deepfilter"),
            ("audio.profile", "broadcast"),
            ("audio.rnnoise.model", "xx"),
            ("audio.rnnoise.mix_percent", "0"),
            ("audio.deep_filter.attenuation_limit_db", "200"),
            ("audio.deep_filter.post_filter", "yes"),
            ("audio.unknown", "1"),
        ] {
            assert!(defaults.set(key, value).is_err(), "{key}={value}");
        }
        assert_eq!(
            defaults.values.get("audio.voice_enhancement").map(String::as_str),
            Some("deep-filter")
        );
        Ok(())
    }

    #[test]
    fn reset_removes_an_unknown_key_present_in_the_file() -> Result<(), UserDefaultsError> {
        let mut defaults = DefaultsRegistry::default();
        defaults.values.insert("quiz.cout".to_owned(), "5".to_owned());
        defaults.values.insert("quiz.count".to_owned(), "5".to_owned());
        assert!(defaults.validate().is_err());
        defaults.reset(Some("quiz.cout"))?;
        assert!(!defaults.values.contains_key("quiz.cout"));
        assert!(defaults.values.contains_key("quiz.count"));
        // Absente du fichier et inconnue : toujours refusée.
        assert!(defaults.reset(Some("quiz.cout")).is_err());
        Ok(())
    }

    #[test]
    fn retired_provider_keys_are_readable_then_extracted() -> Result<(), UserDefaultsError> {
        let mut defaults = DefaultsRegistry::default();
        defaults.values.insert("digest.provider".to_owned(), "gemini".to_owned());
        defaults.values.insert("asr.remote.provider".to_owned(), "gemini".to_owned());
        defaults.values.insert("quiz.count".to_owned(), "5".to_owned());
        defaults.validate()?;
        assert!(defaults.set("digest.provider", "claude").is_err());
        let retired = defaults.take_retired_keys();
        assert_eq!(retired.len(), 2);
        assert_eq!(retired.get("digest.provider").map(String::as_str), Some("gemini"));
        assert_eq!(defaults.values.len(), 1);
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
    fn workload_thresholds_are_bounded_and_zero_disables_them() -> Result<(), UserDefaultsError> {
        let mut defaults = DefaultsRegistry::default();
        defaults.set("workload.warn_calls", "40")?;
        defaults.set("workload.confirm_calls", "0")?;
        defaults.set("workload.warn_amplification", "1000")?;
        defaults.set("workload.confirm_amplification", "0")?;
        assert!(defaults.set("workload.warn_calls", "1000001").is_err());
        assert!(defaults.set("workload.confirm_calls", "-1").is_err());
        assert!(defaults.set("workload.warn_amplification", "1001").is_err());
        assert!(defaults.set("workload.confirm_amplification", "beaucoup").is_err());
        assert_eq!(defaults.values.get("workload.confirm_calls").map(String::as_str), Some("0"));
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
        assert!(defaults.set("quiz.count", " ").is_err());
        assert!(defaults.set("quiz.count", "5").is_ok());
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

    #[test]
    fn the_hesitation_list_is_stored_normalised_and_may_be_empty() -> Result<(), UserDefaultsError>
    {
        let key = "transcript.hesitations";
        let mut defaults = DefaultsRegistry::default();
        defaults.set(key, " Euh, HUM ,euh,ben ")?;
        assert_eq!(defaults.values.get(key).map(String::as_str), Some("euh,hum,ben"));
        assert!(defaults.set(key, "euh,,hum").is_err());
        assert!(defaults.set(key, "a1").is_err());
        assert_eq!(defaults.values.get(key).map(String::as_str), Some("euh,hum,ben"));
        // Liste vide : le filtre est désactivé, la valeur reste dans le fichier.
        defaults.set(key, "")?;
        assert_eq!(defaults.values.get(key).map(String::as_str), Some(""));
        defaults.validate()?;
        assert!(defaults.set("quiz.count", "").is_err());
        defaults.reset(Some(key))?;
        assert!(!defaults.values.contains_key(key));
        Ok(())
    }

    #[test]
    fn a_decimal_is_stored_with_a_point_whatever_the_way_it_was_typed() {
        for (typed, stored) in [("0,5", "0.5"), ("1e0", "1"), ("0.50", "0.5"), ("2", "2")] {
            let mut defaults = DefaultsRegistry::default();
            assert!(defaults.set("digest.temperature", typed).is_ok(), "{typed}");
            assert_eq!(
                defaults.values.get("digest.temperature").map(String::as_str),
                Some(stored),
                "{typed}"
            );
        }
        let mut defaults = DefaultsRegistry::default();
        assert!(defaults.set("digest.temperature", "2,5").is_err());
        assert!(!defaults.values.contains_key("digest.temperature"));
    }
}
