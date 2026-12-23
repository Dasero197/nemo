//! Catalogue des clés de `defaults.toml` (`nemo config defaults`).
//!
//! Chaque clé est déclarée une seule fois, avec la règle de ses valeurs et la
//! commande qui la règle. La validation, les messages d'erreur, la liste de
//! `nemo config defaults list` et les commandes de configuration en dérivent :
//! aucune autre copie des valeurs acceptées n'est tenue à jour à la main.
#![warn(missing_docs)]

use crate::UserDefaultsError;

/// Profil de normalisation audio (`audio.profile`).
pub const AUDIO_PROFILE_KEY: &str = "audio.profile";
/// Débruiteur vocal appliqué par défaut (`audio.voice_enhancement`).
pub const AUDIO_VOICE_ENHANCEMENT_KEY: &str = "audio.voice_enhancement";
/// Modèle RNNoise utilisé par le filtre `arnndn`.
pub const AUDIO_RNNOISE_MODEL_KEY: &str = "audio.rnnoise.model";
/// Part du signal débruité par RNNoise dans le mélange final, en pourcentage.
pub const AUDIO_RNNOISE_MIX_PERCENT_KEY: &str = "audio.rnnoise.mix_percent";
/// Atténuation maximale appliquée par DeepFilterNet, en décibels.
pub const AUDIO_DEEP_FILTER_ATTENUATION_KEY: &str = "audio.deep_filter.attenuation_limit_db";
/// Post-filtre de DeepFilterNet, qui atténue davantage les zones très bruitées.
pub const AUDIO_DEEP_FILTER_POST_FILTER_KEY: &str = "audio.deep_filter.post_filter";

/// Profils de normalisation audio, du plus léger au plus poussé.
pub const AUDIO_PROFILES: &[&str] = &["minimal", "speech", "lecture-room"];
/// Débruiteurs vocaux ; `none` n'en applique aucun.
pub const VOICE_ENHANCEMENT_METHODS: &[&str] = &["none", "rnnoise", "deep-filter"];
/// Modèles RNNoise livrés avec les ressources audio.
pub const RNNOISE_MODELS: &[&str] = &["std", "sh", "bd", "cb", "lq", "mp"];
/// Événements qui peuvent déclencher une notification.
pub const NOTIFICATION_EVENTS: &[&str] = &["task_completed", "task_failed", "input_required"];
/// Modes de compaction d'une transcription avant un digest.
pub const DIGEST_COMPACTIONS: &[&str] = &["auto", "normalisation", "nettoyage", "condensation"];
/// Modèles du catalogue ASR local.
pub const ASR_MODELS: &[&str] = &["tiny", "base", "small", "medium", "large-v3"];

const BOOLEANS: &[&str] = &["true", "false"];

/// Lit un nombre décimal saisi par l'utilisateur : la virgule ou le point séparent la partie
/// décimale (`0,5` comme `0.5`). Un nombre qui contient les deux (`1,000.5`), plusieurs
/// virgules, un espace ou une valeur non finie (`inf`, `NaN`) est refusé. Les formes
/// historiques `1e0` restent lisibles, pour les fichiers déjà écrits.
#[must_use]
pub fn parse_decimal(text: &str) -> Option<f64> {
    let separators = text.matches(',').count();
    let value = match separators {
        0 => text.parse::<f64>().ok()?,
        1 if !text.contains('.') => text.replacen(',', ".", 1).parse::<f64>().ok()?,
        _ => return None,
    };
    value.is_finite().then_some(value)
}

/// Forme enregistrée d'un nombre décimal : point décimal, plus courte écriture
/// (`0,50` donne `0.5`, `1e0` donne `1`). `None` si `text` n'est pas un nombre.
#[must_use]
pub fn normalize_decimal(text: &str) -> Option<String> {
    parse_decimal(text).map(|value| value.to_string())
}

/// Valeurs acceptées par une clé.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ValueRule {
    /// `true` ou `false`.
    Bool,
    /// Une valeur de la liste.
    OneOf(&'static [&'static str]),
    /// Des valeurs de la liste, séparées par des virgules.
    ListOf(&'static [&'static str]),
    /// Un entier compris entre les deux bornes, incluses.
    Integer {
        /// Plus petite valeur acceptée.
        min: u64,
        /// Plus grande valeur acceptée.
        max: u64,
    },
    /// Un nombre fini compris entre les deux bornes, incluses.
    Decimal {
        /// Plus petite valeur acceptée.
        min: f64,
        /// Plus grande valeur acceptée.
        max: f64,
    },
    /// Un chemin absolu.
    AbsolutePath,
    /// Un identifiant : minuscules, chiffres et tirets, commençant par une
    /// lettre, d'au plus `max_len` octets.
    Slug {
        /// Longueur maximale, en octets.
        max_len: usize,
    },
    /// `auto`, ou un code de langue de deux ou trois lettres.
    Language,
    /// Un texte d'une ligne (nom de programme, référence).
    Text,
}

/// Commande qui règle une clé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyOwner {
    /// `nemo config defaults set`.
    Defaults,
    /// `nemo config asr`, qui vérifie les dépendances entre moteur, modèle et set.
    Asr,
    /// `nemo config audio`.
    Audio,
    /// Écrite par Nemo pendant une migration, jamais par l'utilisateur.
    Migration,
    /// Encore lue dans un ancien fichier, plus modifiable.
    Obsolete,
}

/// Déclaration d'une clé de `defaults.toml`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeySpec {
    /// Nom de la clé, par exemple `quiz.count`.
    pub key: &'static str,
    /// Valeurs acceptées.
    pub rule: ValueRule,
    /// Commande qui la règle.
    pub owner: KeyOwner,
}

const fn spec(key: &'static str, rule: ValueRule, owner: KeyOwner) -> KeySpec {
    KeySpec { key, rule, owner }
}

use KeyOwner::{Asr, Audio, Defaults, Migration, Obsolete};
use ValueRule::{AbsolutePath, Bool, Decimal, Integer, Language, ListOf, OneOf, Slug, Text};

/// Toutes les clés de `defaults.toml`, dans l'ordre où `nemo config defaults list`
/// les présente.
pub const KEY_SPECS: &[KeySpec] = &[
    spec("vault.path", AbsolutePath, Defaults),
    spec("digest.detail_level", OneOf(&["concise", "standard", "detailed"]), Defaults),
    spec("digest.temperature", Decimal { min: 0.0, max: 2.0 }, Defaults),
    spec("digest.timeout_seconds", Integer { min: 1, max: 600 }, Defaults),
    spec("digest.enrichment", Bool, Defaults),
    spec("digest.compaction", OneOf(DIGEST_COMPACTIONS), Defaults),
    spec(
        "question_generation.max_questions",
        Integer { min: 1, max: crate::MAX_QUESTION_GENERATION_COUNT as u64 },
        Defaults,
    ),
    spec("quiz.count", Integer { min: 1, max: 100 }, Defaults),
    spec("quiz.repeat_after_days", Integer { min: 0, max: 365 }, Defaults),
    spec("extract.ocr", Bool, Defaults),
    spec("extract.ocr_languages", OneOf(&["fra", "eng", "fra+eng"]), Defaults),
    spec("update.check", Bool, Defaults),
    spec("notifications.enabled", Bool, Defaults),
    spec("notifications.events", ListOf(NOTIFICATION_EVENTS), Defaults),
    spec("notifications.min_task_seconds", Integer { min: 0, max: 86_400 }, Defaults),
    spec("notifications.input_wait_seconds", Integer { min: 0, max: 3_600 }, Defaults),
    spec("notifications.when_focus_unknown", OneOf(&["notify", "skip"]), Defaults),
    spec("notifications.backend", OneOf(&["auto", "terminal", "system"]), Defaults),
    spec("notifications.focus_detection", Bool, Defaults),
    spec("onboarding.postpone_hours", Integer { min: 1, max: 720 }, Defaults),
    spec("workload.warn_calls", Integer { min: 0, max: 1_000_000 }, Defaults),
    spec("workload.confirm_calls", Integer { min: 0, max: 1_000_000 }, Defaults),
    spec("workload.warn_amplification", Integer { min: 0, max: 1_000 }, Defaults),
    spec("workload.confirm_amplification", Integer { min: 0, max: 1_000 }, Defaults),
    spec("digest.model", Text, Obsolete),
    spec("digest.max_output_tokens", Integer { min: 1, max: u32::MAX as u64 }, Obsolete),
    spec("asr.default_engine", OneOf(&["faster-whisper", "whisper.cpp", "remote"]), Asr),
    spec("asr.default_model", OneOf(ASR_MODELS), Asr),
    spec("asr.default_transcribe_set", Slug { max_len: 48 }, Asr),
    spec("asr.language", Language, Asr),
    spec("asr.timeout_seconds", Integer { min: 1, max: 86_400 }, Asr),
    spec("asr.whisper_cpp_program", Text, Asr),
    spec("asr.local.engine", OneOf(&["faster-whisper", "whisper.cpp"]), Asr),
    spec("asr.remote.segment_seconds", Integer { min: 60, max: 1_800 }, Asr),
    spec("asr.legacy_model_reference", Text, Migration),
    spec(AUDIO_PROFILE_KEY, OneOf(AUDIO_PROFILES), Audio),
    spec(AUDIO_VOICE_ENHANCEMENT_KEY, OneOf(VOICE_ENHANCEMENT_METHODS), Audio),
    spec(AUDIO_RNNOISE_MODEL_KEY, OneOf(RNNOISE_MODELS), Audio),
    spec(AUDIO_RNNOISE_MIX_PERCENT_KEY, Integer { min: 1, max: 100 }, Audio),
    spec(AUDIO_DEEP_FILTER_ATTENUATION_KEY, Integer { min: 1, max: 100 }, Audio),
    spec(AUDIO_DEEP_FILTER_POST_FILTER_KEY, Bool, Audio),
];

/// Déclaration de `key`, si elle existe.
#[must_use]
pub fn key_spec(key: &str) -> Option<&'static KeySpec> {
    KEY_SPECS.iter().find(|spec| spec.key == key)
}

impl ValueRule {
    /// `true` si `value` respecte la règle.
    #[must_use]
    pub fn accepts(&self, value: &str) -> bool {
        match *self {
            Self::Bool => BOOLEANS.contains(&value),
            Self::OneOf(choices) => choices.contains(&value),
            Self::ListOf(choices) => value
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .all(|item| choices.contains(&item)),
            Self::Integer { min, max } => {
                value.parse::<u64>().is_ok_and(|number| (min..=max).contains(&number))
            }
            Self::Decimal { min, max } => {
                parse_decimal(value).is_some_and(|number| (min..=max).contains(&number))
            }
            Self::AbsolutePath => std::path::Path::new(value).is_absolute(),
            Self::Slug { max_len } => {
                value.len() <= max_len
                    && value.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                    })
                    && value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                    && value.as_bytes().last().is_some_and(u8::is_ascii_alphanumeric)
            }
            Self::Language => {
                value == "auto"
                    || ((2..=3).contains(&value.len())
                        && value.bytes().all(|byte| byte.is_ascii_alphabetic()))
            }
            Self::Text => !value.trim().is_empty() && !value.chars().any(char::is_control),
        }
    }

    /// Valeurs acceptées, en clair : « true ou false », « 1 à 100 »…
    #[must_use]
    pub fn describe(&self) -> String {
        match *self {
            Self::Bool => join_choices(BOOLEANS),
            Self::OneOf(choices) => join_choices(choices),
            Self::ListOf(choices) => format!("{} (séparés par des virgules)", choices.join(", ")),
            Self::Integer { min, max } => format!("entier de {min} à {max}"),
            Self::Decimal { min, max } => {
                format!("nombre de {min} à {max} (virgule ou point décimal)")
            }
            Self::AbsolutePath => "chemin absolu".to_owned(),
            Self::Slug { max_len } => format!(
                "identifiant de {max_len} caractères au plus (minuscules, chiffres et tirets, commençant par une lettre)"
            ),
            Self::Language => "auto, ou un code de langue de 2 ou 3 lettres".to_owned(),
            Self::Text => "texte d'une ligne".to_owned(),
        }
    }

    /// Valeurs possibles quand la règle en fixe la liste.
    #[must_use]
    pub const fn choices(&self) -> Option<&'static [&'static str]> {
        match *self {
            Self::Bool => Some(BOOLEANS),
            Self::OneOf(choices) | Self::ListOf(choices) => Some(choices),
            _ => None,
        }
    }

    /// Type de valeur, tel que `nemo config defaults list` l'affiche.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Bool => "booléen",
            Self::OneOf(_) => "enum",
            Self::ListOf(_) => "liste",
            Self::Integer { .. } => "entier",
            Self::Decimal { .. } => "nombre",
            Self::AbsolutePath => "chemin",
            Self::Slug { .. } => "identifiant",
            Self::Language => "langue",
            Self::Text => "texte",
        }
    }
}

impl KeySpec {
    /// Vérifie `value` ; l'erreur nomme la clé et les valeurs acceptées.
    pub fn check(&self, value: &str) -> Result<(), UserDefaultsError> {
        if self.rule.accepts(value) {
            return Ok(());
        }
        let expected = match self.rule {
            ValueRule::Bool | ValueRule::OneOf(_) => {
                format!("doit valoir {}", self.rule.describe())
            }
            ValueRule::ListOf(_) => format!("accepte {}", self.rule.describe()),
            _ => format!("doit être : {}", self.rule.describe()),
        };
        Err(UserDefaultsError::Invalid(format!("{} {expected} (reçu `{value}`)", self.key)))
    }
}

/// « a, b ou c ».
fn join_choices(choices: &[&str]) -> String {
    match choices {
        [] => String::new(),
        [single] => (*single).to_owned(),
        [head @ .., last] => format!("{} ou {last}", head.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DefaultsRegistry;

    #[test]
    fn every_supported_key_is_declared_once() {
        let mut declared: Vec<&str> = KEY_SPECS.iter().map(|spec| spec.key).collect();
        declared.sort_unstable();
        let before = declared.len();
        declared.dedup();
        assert_eq!(declared.len(), before, "clé déclarée deux fois");
        let mut supported = DefaultsRegistry::SUPPORTED_KEYS.to_vec();
        supported.sort_unstable();
        assert_eq!(declared, supported);
    }

    #[test]
    fn rules_accept_their_bounds_and_refuse_beyond() {
        let integer = Integer { min: 1, max: 100 };
        assert!(integer.accepts("1") && integer.accepts("100") && integer.accepts("7"));
        // Les consommateurs lisent la valeur telle quelle : un fichier édité à la
        // main avec des espaces est refusé au chargement, pas à l'usage.
        assert!(!integer.accepts(" 7") && !integer.accepts("7 "));
        assert!(!integer.accepts("0") && !integer.accepts("101") && !integer.accepts("-1"));
        let decimal = Decimal { min: 0.0, max: 2.0 };
        assert!(decimal.accepts("0.7") && !decimal.accepts("NaN") && !decimal.accepts("2.1"));
        assert!(!decimal.accepts(" 0.7"));
        // La virgule décimale du français est acceptée ; les formes ambiguës ne le sont pas.
        assert!(decimal.accepts("0,5") && decimal.accepts("1e0") && decimal.accepts("2"));
        assert!(
            !decimal.accepts("1,000.5") && !decimal.accepts("1,5,5") && !decimal.accepts("inf")
        );
        assert!(!decimal.accepts("2,1") && !decimal.accepts(""));
        assert!(ListOf(NOTIFICATION_EVENTS).accepts("task_failed, input_required"));
        assert!(!ListOf(NOTIFICATION_EVENTS).accepts("task_failed,unknown"));
        assert!(Slug { max_len: 48 }.accepts("cours-2"));
        assert!(!Slug { max_len: 48 }.accepts("Cours") && !Slug { max_len: 48 }.accepts("x-"));
        assert!(Language.accepts("auto") && Language.accepts("fr") && !Language.accepts("fr1"));
        assert!(!Text.accepts("ligne\nsuivante"));
    }

    #[test]
    fn errors_name_the_key_and_what_it_accepts() {
        let error = key_spec("digest.detail_level").map(|spec| spec.check("maximum"));
        let Some(Err(UserDefaultsError::Invalid(message))) = error else {
            panic!("digest.detail_level devrait refuser `maximum`");
        };
        assert_eq!(
            message,
            "digest.detail_level doit valoir concise, standard ou detailed (reçu `maximum`)"
        );
    }

    #[test]
    fn decimals_are_normalised_to_a_point_and_their_shortest_form() {
        assert_eq!(normalize_decimal("0,50").as_deref(), Some("0.5"));
        assert_eq!(normalize_decimal("1e0").as_deref(), Some("1"));
        assert_eq!(normalize_decimal("0.5000000000000000001").as_deref(), Some("0.5"));
        assert_eq!(normalize_decimal("1,0,0"), None);
        assert_eq!(parse_decimal("0,7"), Some(0.7));
    }
}
