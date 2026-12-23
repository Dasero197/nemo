//! Identifiants et préférences canoniques du sous-système ASR.
//!
//! Ces types ne dépendent d'aucun moteur concret. Les chemins d'artefacts et
//! les options techniques détaillées appartiennent à `nemo-asr`.

use std::{collections::BTreeMap, fmt, str::FromStr};

use serde::{Deserialize, Serialize};

/// Moteur ASR logique sélectionnable par l'utilisateur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AsrEngineId {
    #[serde(rename = "faster-whisper")]
    FasterWhisper,
    #[serde(rename = "whisper.cpp")]
    WhisperCpp,
    /// Transcription par un fournisseur distant (profil `nemo-ai` avec la
    /// capacité `transcription`), sans modèle local.
    #[serde(rename = "remote")]
    Remote,
}

impl AsrEngineId {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FasterWhisper => "faster-whisper",
            Self::WhisperCpp => "whisper.cpp",
            Self::Remote => "remote",
        }
    }

    /// Le moteur exécute un modèle local (catalogue, verrou, empreinte).
    #[must_use]
    pub const fn uses_local_model(self) -> bool {
        !matches!(self, Self::Remote)
    }
}

impl fmt::Display for AsrEngineId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for AsrEngineId {
    type Err = AsrIdentifierError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim() {
            "faster-whisper" => Ok(Self::FasterWhisper),
            "whisper.cpp" => Ok(Self::WhisperCpp),
            "remote" => Ok(Self::Remote),
            other => Err(AsrIdentifierError::UnknownEngine(other.to_owned())),
        }
    }
}

/// Identifiant logique indépendant des formats et quantifications upstream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AsrModelId {
    Tiny,
    Base,
    Small,
    Medium,
    #[serde(rename = "large-v3")]
    LargeV3,
}

impl AsrModelId {
    pub const ALL: [Self; 5] = [Self::Tiny, Self::Base, Self::Small, Self::Medium, Self::LargeV3];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tiny => "tiny",
            Self::Base => "base",
            Self::Small => "small",
            Self::Medium => "medium",
            Self::LargeV3 => "large-v3",
        }
    }
}

impl fmt::Display for AsrModelId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for AsrModelId {
    type Err = AsrIdentifierError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim() {
            "tiny" => Ok(Self::Tiny),
            "base" => Ok(Self::Base),
            "small" => Ok(Self::Small),
            "medium" => Ok(Self::Medium),
            "large-v3" => Ok(Self::LargeV3),
            other => Err(AsrIdentifierError::UnknownModel(other.to_owned())),
        }
    }
}

/// Format physique d'un artefact de modèle résolu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelArtifactFormat {
    Ctranslate2Directory,
    GgmlFile,
}

/// Résolution locale vers un fichier unique ou un répertoire multi-fichiers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedModelArtifact {
    File { path: std::path::PathBuf, format: ModelArtifactFormat },
    Directory { path: std::path::PathBuf, format: ModelArtifactFormat },
}

/// Valeurs globales non spécifiques à un moteur.
///
/// Les paramètres de décodage et les threads ne figurent volontairement pas
/// ici : ils ont leur source persistante unique dans un profil technique.
///
/// Le moteur `remote` n'a pas de profil propre ici : il utilise le profil
/// fournisseur par défaut de la capacité `transcription`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AsrPreferences {
    pub default_engine: AsrEngineId,
    pub default_model: AsrModelId,
    pub default_transcribe_set: String,
    pub language: String,
    pub timeout_seconds: u64,
    /// Exécutable whisper.cpp conservé pour les installations ayant un override historique.
    pub whisper_cpp_program: String,
    /// Durée des morceaux d'audio envoyés au fournisseur distant.
    #[serde(default = "default_remote_segment_seconds")]
    pub remote_segment_seconds: u64,
    /// Moteur local préféré (`asr.local.engine`) : celui que désigne
    /// `--engine local` quand le moteur par défaut est distant.
    #[serde(default = "default_local_engine")]
    pub local_engine: AsrEngineId,
}

const fn default_local_engine() -> AsrEngineId {
    AsrEngineId::FasterWhisper
}

/// Moteur demandé pour une seule exécution, sans changer la configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsrEngineRequest {
    /// Le moteur local préféré.
    Local,
    /// Le moteur distant (profil par défaut de la capacité `transcription`).
    Remote,
    /// Un moteur précis.
    Engine(AsrEngineId),
}

/// Bornes de `asr.remote.segment_seconds` : au-delà de 30 minutes, un
/// morceau WAV dépasse la taille admise d'une requête.
pub const REMOTE_SEGMENT_SECONDS_RANGE: std::ops::RangeInclusive<u64> = 60..=1_800;

/// Valeur des transcripts enregistrés avant l'existence du réglage.
const fn default_remote_segment_seconds() -> u64 {
    420
}

impl AsrPreferences {
    /// Résout les préférences depuis les defaults livrés par Nemo puis les
    /// surcharges utilisateur. Les valeurs applicatives ne sont jamais dupliquées
    /// dans ce crate ; un ancien fichier utilisateur peut simplement ne rien
    /// contenir pour les nouvelles clés `asr.*`.
    pub fn from_layers(
        builtin_defaults: &BTreeMap<String, String>,
        user_overrides: &BTreeMap<String, String>,
    ) -> Result<Self, AsrIdentifierError> {
        let preferences = Self {
            default_engine: AsrEngineId::from_str(required_asr_value(
                user_overrides,
                builtin_defaults,
                "asr.default_engine",
            )?)?,
            default_model: AsrModelId::from_str(required_asr_value(
                user_overrides,
                builtin_defaults,
                "asr.default_model",
            )?)?,
            default_transcribe_set: required_asr_value(
                user_overrides,
                builtin_defaults,
                "asr.default_transcribe_set",
            )?
            .trim()
            .to_owned(),
            language: required_asr_value(user_overrides, builtin_defaults, "asr.language")?
                .trim()
                .to_owned(),
            timeout_seconds: required_asr_value(
                user_overrides,
                builtin_defaults,
                "asr.timeout_seconds",
            )?
            .trim()
            .parse::<u64>()
            .map_err(|_| {
                AsrIdentifierError::InvalidPreferences(
                    "asr.timeout_seconds doit être un entier".to_owned(),
                )
            })?,
            whisper_cpp_program: required_asr_value(
                user_overrides,
                builtin_defaults,
                "asr.whisper_cpp_program",
            )?
            .trim()
            .to_owned(),
            remote_segment_seconds: required_asr_value(
                user_overrides,
                builtin_defaults,
                "asr.remote.segment_seconds",
            )?
            .trim()
            .parse::<u64>()
            .map_err(|_| {
                AsrIdentifierError::InvalidPreferences(
                    "asr.remote.segment_seconds doit être un entier".to_owned(),
                )
            })?,
            local_engine: match user_overrides
                .get("asr.local.engine")
                .or_else(|| builtin_defaults.get("asr.local.engine"))
            {
                Some(value) => AsrEngineId::from_str(value)?,
                None => default_local_engine(),
            },
        };
        preferences.validate()?;
        Ok(preferences)
    }

    /// Moteur local préféré : le moteur par défaut s'il est local, sinon
    /// `asr.local.engine`.
    #[must_use]
    pub const fn preferred_local_engine(&self) -> AsrEngineId {
        if self.default_engine.uses_local_model() { self.default_engine } else { self.local_engine }
    }

    /// Moteur effectif d'une demande ponctuelle.
    #[must_use]
    pub const fn engine_for(&self, request: AsrEngineRequest) -> AsrEngineId {
        match request {
            AsrEngineRequest::Local => self.preferred_local_engine(),
            AsrEngineRequest::Remote => AsrEngineId::Remote,
            AsrEngineRequest::Engine(engine) => engine,
        }
    }

    /// Préférences d'une exécution qui utilise `engine` à la place du moteur
    /// par défaut ; le reste de la configuration est inchangé.
    #[must_use]
    pub fn with_engine(&self, engine: AsrEngineId) -> Self {
        let mut preferences = self.clone();
        preferences.default_engine = engine;
        preferences
    }

    /// Valide les préférences indépendamment de leur stockage utilisateur.
    pub fn validate(&self) -> Result<(), AsrIdentifierError> {
        validate_existing_profile_id(&self.default_transcribe_set)?;
        validate_language(&self.language)?;
        if self.whisper_cpp_program.trim().is_empty()
            || self.whisper_cpp_program.chars().count() > 2_048
            || self.whisper_cpp_program.chars().any(char::is_control)
        {
            return Err(AsrIdentifierError::InvalidPreferences(
                "asr.whisper_cpp_program doit être un nom ou chemin d’exécutable valide".to_owned(),
            ));
        }
        if !REMOTE_SEGMENT_SECONDS_RANGE.contains(&self.remote_segment_seconds) {
            return Err(AsrIdentifierError::InvalidPreferences(
                "asr.remote.segment_seconds doit être compris entre 60 et 1800".to_owned(),
            ));
        }
        if !self.local_engine.uses_local_model() {
            return Err(AsrIdentifierError::InvalidPreferences(
                "asr.local.engine doit valoir faster-whisper ou whisper.cpp".to_owned(),
            ));
        }
        if !(1..=86_400).contains(&self.timeout_seconds) {
            return Err(AsrIdentifierError::InvalidPreferences(
                "asr.timeout_seconds doit être compris entre 1 et 86400".to_owned(),
            ));
        }
        Ok(())
    }
}

fn required_asr_value<'a>(
    user_overrides: &'a BTreeMap<String, String>,
    builtin_defaults: &'a BTreeMap<String, String>,
    key: &'static str,
) -> Result<&'a str, AsrIdentifierError> {
    user_overrides
        .get(key)
        .or_else(|| builtin_defaults.get(key))
        .map(String::as_str)
        .ok_or_else(|| AsrIdentifierError::MissingPreference(key.to_owned()))
}

/// Erreurs de parsing/validation des identifiants et préférences ASR.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AsrIdentifierError {
    #[error("moteur ASR inconnu : `{0}` (attendu : faster-whisper, whisper.cpp ou remote)")]
    UnknownEngine(String),
    #[error("modèle ASR inconnu : `{0}` (attendu : tiny, base, small, medium ou large-v3)")]
    UnknownModel(String),
    #[error("identifiant de profil technique invalide : `{0}`")]
    InvalidProfileId(String),
    #[error(
        "identifiant de profil technique réservé par Windows : `{0}` ; choisis un autre nom, par exemple `{0}-fr`"
    )]
    ReservedProfileId(String),
    #[error("code de langue ASR invalide : `{0}`")]
    InvalidLanguage(String),
    #[error("préférence ASR absente des defaults intégrés : `{0}`")]
    MissingPreference(String),
    #[error("préférences ASR invalides : {0}")]
    InvalidPreferences(String),
}

/// Noms de périphériques réservés par Windows, inutilisables comme nom de fichier.
const WINDOWS_RESERVED_NAMES: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Vérifie la forme d'un identifiant de profil, sans refuser les noms réservés Windows.
///
/// À utiliser pour relire un profil déjà présent sur le disque : un set créé par une
/// version qui acceptait `aux` ou `con` doit rester lisible, listable et clonable.
pub fn validate_existing_profile_id(value: &str) -> Result<(), AsrIdentifierError> {
    let valid = !value.is_empty()
        && value.len() <= 48
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && value.as_bytes().last().is_some_and(u8::is_ascii_alphanumeric);
    if valid { Ok(()) } else { Err(AsrIdentifierError::InvalidProfileId(value.to_owned())) }
}

/// Vérifie un identifiant stable et sûr pour un nom de fichier, noms réservés Windows exclus.
///
/// À utiliser pour créer un profil ; la relecture passe par
/// [`validate_existing_profile_id`].
pub fn validate_profile_id(value: &str) -> Result<(), AsrIdentifierError> {
    validate_existing_profile_id(value)?;
    if WINDOWS_RESERVED_NAMES.contains(&value) {
        return Err(AsrIdentifierError::ReservedProfileId(value.to_owned()));
    }
    Ok(())
}

/// Accepte `auto` ou un code ISO de deux ou trois lettres, conforme au contrat TranscriptionOptions.
pub fn validate_language(value: &str) -> Result<(), AsrIdentifierError> {
    let normalized = value.trim();
    let valid = normalized == "auto"
        || ((2..=3).contains(&normalized.len())
            && normalized.bytes().all(|byte| byte.is_ascii_alphabetic()));
    if valid { Ok(()) } else { Err(AsrIdentifierError::InvalidLanguage(value.to_owned())) }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::{
        AsrEngineId, AsrIdentifierError, AsrModelId, AsrPreferences, ModelArtifactFormat,
        validate_existing_profile_id, validate_profile_id,
    };

    #[test]
    fn profile_ids_reject_windows_reserved_device_names() {
        for name in ["con", "prn", "aux", "nul", "com1", "com9", "lpt1", "lpt9"] {
            assert_eq!(
                validate_profile_id(name),
                Err(AsrIdentifierError::ReservedProfileId(name.to_owned())),
                "{name}"
            );
        }
        assert!(validate_profile_id("con-fr").is_ok());
        assert!(validate_profile_id("com10").is_ok());
        assert!(validate_profile_id("rapide").is_ok());
        // Un profil déjà sur le disque reste lisible.
        assert!(validate_existing_profile_id("aux").is_ok());
        assert!(validate_existing_profile_id("Aux").is_err());
    }

    #[test]
    fn logical_model_ids_are_canonical_and_round_trip() {
        for model in AsrModelId::ALL {
            assert_eq!(AsrModelId::from_str(model.as_str()), Ok(model));
        }
        assert_eq!(AsrModelId::ALL.len(), 5);
    }

    #[test]
    fn engine_ids_are_unambiguous() {
        assert_eq!(AsrEngineId::from_str("faster-whisper"), Ok(AsrEngineId::FasterWhisper));
        assert_eq!(AsrEngineId::from_str("whisper.cpp"), Ok(AsrEngineId::WhisperCpp));
        assert_eq!(AsrEngineId::from_str("remote"), Ok(AsrEngineId::Remote));
        assert!(!AsrEngineId::Remote.uses_local_model());
        assert!(AsrEngineId::from_str("whisper").is_err());
    }

    #[test]
    fn preferences_merge_overrides_and_keep_defaults_for_older_configs()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::collections::BTreeMap;

        let builtins = BTreeMap::from([
            ("asr.default_engine".to_owned(), "faster-whisper".to_owned()),
            ("asr.default_model".to_owned(), "small".to_owned()),
            ("asr.default_transcribe_set".to_owned(), "standard".to_owned()),
            ("asr.language".to_owned(), "auto".to_owned()),
            ("asr.timeout_seconds".to_owned(), "21600".to_owned()),
            ("asr.whisper_cpp_program".to_owned(), "whisper-cli".to_owned()),
            ("asr.remote.segment_seconds".to_owned(), "420".to_owned()),
        ]);
        let empty_overrides = BTreeMap::new();
        let defaults = AsrPreferences::from_layers(&builtins, &empty_overrides)?;
        assert_eq!(defaults.default_model, AsrModelId::Small);
        assert_eq!(defaults.default_engine, AsrEngineId::FasterWhisper);

        let overrides = BTreeMap::from([
            ("asr.default_engine".to_owned(), "whisper.cpp".to_owned()),
            ("asr.default_model".to_owned(), "large-v3".to_owned()),
            ("asr.default_transcribe_set".to_owned(), "standard-cpu".to_owned()),
            ("asr.language".to_owned(), "fr".to_owned()),
            ("asr.timeout_seconds".to_owned(), "7200".to_owned()),
        ]);
        let preferences = AsrPreferences::from_layers(&builtins, &overrides)?;
        assert_eq!(preferences.default_engine, AsrEngineId::WhisperCpp);
        assert_eq!(preferences.default_model, AsrModelId::LargeV3);
        assert_eq!(preferences.default_transcribe_set, "standard-cpu");
        assert_eq!(preferences.language, "fr");
        Ok(())
    }

    #[test]
    fn large_v3_turbo_is_not_a_logical_nemo_model() {
        assert_eq!(AsrModelId::ALL.len(), 5);
        assert!(AsrModelId::from_str("large-v3-turbo").is_err());
    }

    #[test]
    fn missing_builtin_asr_values_are_not_silently_replaced() {
        use std::collections::BTreeMap;

        assert!(AsrPreferences::from_layers(&BTreeMap::new(), &BTreeMap::new()).is_err());
    }

    #[test]
    fn language_validation_matches_the_shared_transcription_contract() {
        use super::validate_language;

        assert!(validate_language("auto").is_ok());
        assert!(validate_language("fr").is_ok());
        assert!(validate_language("eng").is_ok());
        assert!(validate_language("fr-CA").is_err());
        assert!(validate_language("français").is_err());
    }

    #[test]
    fn artifact_formats_serialize_with_stable_names() -> Result<(), Box<dyn std::error::Error>> {
        let directory = serde_json::to_string(&ModelArtifactFormat::Ctranslate2Directory)?;
        let file = serde_json::to_string(&ModelArtifactFormat::GgmlFile)?;
        assert_eq!(directory, "\"ctranslate2_directory\"");
        assert_eq!(file, "\"ggml_file\"");
        Ok(())
    }

    #[test]
    fn an_engine_request_resolves_without_changing_the_configuration()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::AsrEngineRequest;
        use std::collections::BTreeMap;

        let builtins = BTreeMap::from([
            ("asr.default_engine".to_owned(), "remote".to_owned()),
            ("asr.default_model".to_owned(), "small".to_owned()),
            ("asr.default_transcribe_set".to_owned(), "standard".to_owned()),
            ("asr.language".to_owned(), "auto".to_owned()),
            ("asr.timeout_seconds".to_owned(), "21600".to_owned()),
            ("asr.whisper_cpp_program".to_owned(), "whisper-cli".to_owned()),
            ("asr.remote.segment_seconds".to_owned(), "420".to_owned()),
        ]);
        // Sans `asr.local.engine`, le moteur local préféré est faster-whisper.
        let remote = AsrPreferences::from_layers(&builtins, &BTreeMap::new())?;
        assert_eq!(remote.engine_for(AsrEngineRequest::Local), AsrEngineId::FasterWhisper);
        let overrides = BTreeMap::from([("asr.local.engine".to_owned(), "whisper.cpp".to_owned())]);
        let remote = AsrPreferences::from_layers(&builtins, &overrides)?;
        assert_eq!(remote.engine_for(AsrEngineRequest::Local), AsrEngineId::WhisperCpp);
        assert_eq!(remote.engine_for(AsrEngineRequest::Remote), AsrEngineId::Remote);

        // Moteur par défaut local : `local` le désigne.
        let local = remote.with_engine(AsrEngineId::FasterWhisper);
        assert_eq!(local.engine_for(AsrEngineRequest::Local), AsrEngineId::FasterWhisper);
        assert_eq!(remote.default_engine, AsrEngineId::Remote);

        let invalid = BTreeMap::from([("asr.local.engine".to_owned(), "remote".to_owned())]);
        assert!(AsrPreferences::from_layers(&builtins, &invalid).is_err());
        Ok(())
    }
}
