//! Préférences audio de l'utilisateur, gérées par `nemo config audio` : profil
//! de normalisation et débruitage vocal appliqués quand une commande ne les
//! précise pas. Résolues comme les préférences ASR : valeur de l'utilisateur,
//! sinon valeur livrée avec Nemo.

use std::collections::BTreeMap;

use crate::{
    AudioEnhancementPreset, CoreError, CoreResult, DeepFilterSettings, RnnoiseModel,
    RnnoiseSettings, VoiceEnhancement, VoiceEnhancementMethod,
};

// Noms des clés et valeurs acceptées : déclarés une seule fois par `nemo-config`.
pub use nemo_config::{
    AUDIO_DEEP_FILTER_ATTENUATION_KEY, AUDIO_DEEP_FILTER_POST_FILTER_KEY, AUDIO_PROFILE_KEY,
    AUDIO_RNNOISE_MIX_PERCENT_KEY, AUDIO_RNNOISE_MODEL_KEY, AUDIO_VOICE_ENHANCEMENT_KEY,
};
use nemo_config::{AUDIO_PROFILES, RNNOISE_MODELS, VOICE_ENHANCEMENT_METHODS};

/// Préférences audio résolues.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioPreferences {
    /// Profil de normalisation appliqué sans `--enhance`.
    pub profile: AudioEnhancementPreset,
    /// Débruiteur appliqué sans `--voice-enhancement` ; `None` : aucun.
    pub voice_enhancement: Option<VoiceEnhancementMethod>,
    pub rnnoise: RnnoiseSettings,
    pub deep_filter: DeepFilterSettings,
}

impl AudioPreferences {
    /// Résout chaque clé depuis les surcharges de l'utilisateur, sinon depuis
    /// les defaults livrés. Une clé absente des deux est une erreur : Nemo ne
    /// remplace pas silencieusement une valeur livrée manquante.
    pub fn from_layers(
        builtin_defaults: &BTreeMap<String, String>,
        user_overrides: &BTreeMap<String, String>,
    ) -> CoreResult<Self> {
        let value = |key: &'static str| -> CoreResult<&str> {
            user_overrides
                .get(key)
                .or_else(|| builtin_defaults.get(key))
                .map(|value| value.trim())
                .ok_or_else(|| {
                    CoreError::InvalidArgument(format!("préférence audio `{key}` absente"))
                })
        };
        let percent = |key: &'static str| -> CoreResult<u8> {
            value(key)?.parse::<u8>().map_err(|_| {
                CoreError::InvalidArgument(format!("{key} doit être un entier de 1 à 100"))
            })
        };
        let preferences = Self {
            profile: parse_audio_profile(value(AUDIO_PROFILE_KEY)?)?,
            voice_enhancement: parse_voice_enhancement(value(AUDIO_VOICE_ENHANCEMENT_KEY)?)?,
            rnnoise: RnnoiseSettings {
                model: parse_rnnoise_model(value(AUDIO_RNNOISE_MODEL_KEY)?)?,
                mix_percent: percent(AUDIO_RNNOISE_MIX_PERCENT_KEY)?,
            }
            .validate()?,
            deep_filter: DeepFilterSettings {
                attenuation_limit_db: percent(AUDIO_DEEP_FILTER_ATTENUATION_KEY)?,
                post_filter: match value(AUDIO_DEEP_FILTER_POST_FILTER_KEY)? {
                    "true" => true,
                    "false" => false,
                    _ => {
                        return Err(CoreError::InvalidArgument(format!(
                            "{AUDIO_DEEP_FILTER_POST_FILTER_KEY} doit valoir true ou false"
                        )));
                    }
                },
            }
            .validate()?,
        };
        Ok(preferences)
    }

    /// Débruitage `method` avec les réglages configurés.
    #[must_use]
    pub const fn voice_enhancement_with(self, method: VoiceEnhancementMethod) -> VoiceEnhancement {
        match method {
            VoiceEnhancementMethod::Rnnoise => VoiceEnhancement::Rnnoise(self.rnnoise),
            VoiceEnhancementMethod::DeepFilter => VoiceEnhancement::DeepFilter(self.deep_filter),
        }
    }

    /// Débruitage appliqué par défaut, avec ses réglages ; `None` s'il est désactivé.
    #[must_use]
    pub fn default_voice_enhancement(self) -> Option<VoiceEnhancement> {
        self.voice_enhancement.map(|method| self.voice_enhancement_with(method))
    }
}

/// Nom d'un profil de normalisation dans la configuration et la CLI.
#[must_use]
pub const fn audio_profile_name(profile: AudioEnhancementPreset) -> &'static str {
    match profile {
        AudioEnhancementPreset::Minimal => "minimal",
        AudioEnhancementPreset::Speech => "speech",
        AudioEnhancementPreset::LectureRoom => "lecture-room",
    }
}

/// Nom d'un débruiteur dans la configuration et la CLI ; `none` s'il n'y en a pas.
#[must_use]
pub const fn voice_enhancement_name(method: Option<VoiceEnhancementMethod>) -> &'static str {
    match method {
        None => "none",
        Some(VoiceEnhancementMethod::Rnnoise) => "rnnoise",
        Some(VoiceEnhancementMethod::DeepFilter) => "deep-filter",
    }
}

/// Profil de normalisation nommé `value` dans la configuration ou la CLI.
pub fn parse_audio_profile(value: &str) -> CoreResult<AudioEnhancementPreset> {
    AudioEnhancementPreset::ALL
        .into_iter()
        .find(|profile| audio_profile_name(*profile) == value)
        .ok_or_else(|| unknown_value(AUDIO_PROFILE_KEY, AUDIO_PROFILES, value))
}

fn parse_voice_enhancement(value: &str) -> CoreResult<Option<VoiceEnhancementMethod>> {
    std::iter::once(None)
        .chain(VoiceEnhancementMethod::ALL.into_iter().map(Some))
        .find(|method| voice_enhancement_name(*method) == value)
        .ok_or_else(|| unknown_value(AUDIO_VOICE_ENHANCEMENT_KEY, VOICE_ENHANCEMENT_METHODS, value))
}

fn parse_rnnoise_model(value: &str) -> CoreResult<RnnoiseModel> {
    RnnoiseModel::ALL
        .into_iter()
        .find(|model| model.as_str() == value)
        .ok_or_else(|| unknown_value(AUDIO_RNNOISE_MODEL_KEY, RNNOISE_MODELS, value))
}

fn unknown_value(key: &str, accepted: &'static [&'static str], value: &str) -> CoreError {
    CoreError::InvalidArgument(format!(
        "{key} doit valoir {} (reçu `{value}`)",
        nemo_config::ValueRule::OneOf(accepted).describe()
    ))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    /// Les noms des types de `nemo-core` sont exactement les valeurs que
    /// `nemo-config` accepte, dans le même ordre.
    #[test]
    fn audio_names_match_the_values_the_configuration_accepts() {
        let profiles: Vec<&str> =
            AudioEnhancementPreset::ALL.into_iter().map(audio_profile_name).collect();
        assert_eq!(profiles, AUDIO_PROFILES);
        let methods: Vec<&str> = std::iter::once(None)
            .chain(VoiceEnhancementMethod::ALL.into_iter().map(Some))
            .map(voice_enhancement_name)
            .collect();
        assert_eq!(methods, VOICE_ENHANCEMENT_METHODS);
        let models: Vec<&str> = RnnoiseModel::ALL.into_iter().map(RnnoiseModel::as_str).collect();
        assert_eq!(models, RNNOISE_MODELS);
        let asr_models: Vec<&str> =
            crate::AsrModelId::ALL.into_iter().map(crate::AsrModelId::as_str).collect();
        assert_eq!(asr_models, nemo_config::ASR_MODELS);
    }

    fn shipped() -> &'static BTreeMap<String, String> {
        &nemo_config::defaults().user_defaults
    }

    #[test]
    fn nemo_ships_the_speech_profile_without_voice_enhancement() -> CoreResult<()> {
        let preferences = AudioPreferences::from_layers(shipped(), &BTreeMap::new())?;
        assert_eq!(preferences.profile, AudioEnhancementPreset::Speech);
        assert_eq!(preferences.voice_enhancement, None);
        assert_eq!(preferences.default_voice_enhancement(), None);
        assert_eq!(preferences.rnnoise, RnnoiseSettings::default());
        assert_eq!(preferences.deep_filter, DeepFilterSettings::default());
        Ok(())
    }

    #[test]
    fn user_values_override_the_shipped_ones() -> CoreResult<()> {
        let user = BTreeMap::from([
            (AUDIO_PROFILE_KEY.to_owned(), "lecture-room".to_owned()),
            (AUDIO_VOICE_ENHANCEMENT_KEY.to_owned(), "deep-filter".to_owned()),
            (AUDIO_DEEP_FILTER_ATTENUATION_KEY.to_owned(), "12".to_owned()),
            (AUDIO_DEEP_FILTER_POST_FILTER_KEY.to_owned(), "true".to_owned()),
        ]);
        let preferences = AudioPreferences::from_layers(shipped(), &user)?;
        assert_eq!(preferences.profile, AudioEnhancementPreset::LectureRoom);
        assert_eq!(
            preferences.default_voice_enhancement(),
            Some(VoiceEnhancement::DeepFilter(DeepFilterSettings {
                attenuation_limit_db: 12,
                post_filter: true
            }))
        );
        assert_eq!(
            preferences.voice_enhancement_with(VoiceEnhancementMethod::Rnnoise),
            VoiceEnhancement::Rnnoise(RnnoiseSettings::default())
        );
        Ok(())
    }

    #[test]
    fn invalid_or_missing_values_are_refused() {
        for (key, value) in [
            (AUDIO_PROFILE_KEY, "broadcast"),
            (AUDIO_VOICE_ENHANCEMENT_KEY, "deep_filter"),
            (AUDIO_RNNOISE_MODEL_KEY, "xx"),
            (AUDIO_RNNOISE_MIX_PERCENT_KEY, "0"),
            (AUDIO_DEEP_FILTER_ATTENUATION_KEY, "101"),
            (AUDIO_DEEP_FILTER_POST_FILTER_KEY, "yes"),
        ] {
            let user = BTreeMap::from([(key.to_owned(), value.to_owned())]);
            assert!(AudioPreferences::from_layers(shipped(), &user).is_err(), "{key}={value}");
        }
        assert!(AudioPreferences::from_layers(&BTreeMap::new(), &BTreeMap::new()).is_err());
    }

    #[test]
    fn configuration_names_round_trip() -> CoreResult<()> {
        for profile in [
            AudioEnhancementPreset::Minimal,
            AudioEnhancementPreset::Speech,
            AudioEnhancementPreset::LectureRoom,
        ] {
            assert_eq!(parse_audio_profile(audio_profile_name(profile))?, profile);
        }
        for method in
            [None, Some(VoiceEnhancementMethod::Rnnoise), Some(VoiceEnhancementMethod::DeepFilter)]
        {
            assert_eq!(parse_voice_enhancement(voice_enhancement_name(method))?, method);
        }
        Ok(())
    }
}

#[cfg(test)]
mod invalid_value_tests {
    use super::*;

    #[test]
    fn unknown_value_is_an_invalid_argument_not_a_conflict() {
        let error = unknown_value("audio.profile", &["a", "b"], "z");
        assert!(matches!(error, CoreError::InvalidArgument(_)), "{error:?}");
        assert!(!error.to_string().starts_with("conflit"));
    }
}
