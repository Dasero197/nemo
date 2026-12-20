//! Transcribe Sets versionnés : options techniques, sans contexte pédagogique.
//!
//! Les sets intégrés sont embarqués et immuables. Les sets utilisateurs sont
//! stockés séparément dans le répertoire de configuration passé au store.

use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use nemo_core::{
    AsrEngineId, AsrIdentifierError, DeepFilterSettings, RnnoiseSettings, VoiceEnhancement,
    VoiceEnhancementMethod, validate_profile_id,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const TRANSCRIBE_SET_SCHEMA_VERSION: u32 = 1;
pub const MAX_TRANSCRIBE_SET_BYTES: u64 = 256 * 1024;
pub const BUILTIN_STANDARD_ID: &str = "standard";
const BUILTIN_STANDARD_TOML: &str = include_str!("../profiles/standard.toml");
static TEMPORARY_FILE_SEQUENCE: AtomicU64 = AtomicU64::new(1);

/// Un Transcribe Set sépare les options communes des options propres à chaque moteur.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscribeSet {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub description: String,
    pub common: CommonTranscribeOptions,
    pub engines: EngineTranscribeOptions,
    /// Réglages des débruiteurs vocaux. Ils ne s'appliquent qu'à la demande
    /// explicite (`--voice-enhancement`), jamais d'office.
    #[serde(default, skip_serializing_if = "VoiceEnhancementOptions::is_empty")]
    pub voice_enhancement: VoiceEnhancementOptions,
}

/// Réglages des débruiteurs vocaux neuronaux. Une section absente garde les
/// réglages par défaut de Nemo pour ce débruiteur.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceEnhancementOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rnnoise: Option<RnnoiseSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deep_filter: Option<DeepFilterSettings>,
}

impl VoiceEnhancementOptions {
    fn is_empty(&self) -> bool {
        self.rnnoise.is_none() && self.deep_filter.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommonTranscribeOptions {
    pub execution: CommonExecutionOptions,
    pub decoding: CommonDecodingOptions,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommonExecutionOptions {
    pub threads: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommonDecodingOptions {
    pub beam_size: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineTranscribeOptions {
    pub faster_whisper: Option<FasterWhisperTranscribeOptions>,
    pub whisper_cpp: Option<WhisperCppTranscribeOptions>,
}

/// Options faster-whisper. Les champs `Option` sont facultatifs : absents, le
/// worker applique la valeur par défaut de faster-whisper. Ils ne sont transmis
/// que s'ils sont renseignés, pour que les sets existants gardent leurs options.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FasterWhisperTranscribeOptions {
    /// Type de calcul CTranslate2 ; `int8` est le défaut CPU du profil standard.
    pub compute_type: String,
    pub condition_on_previous_text: bool,
    pub temperature: Vec<f32>,
    /// Tirages par température de repli supérieure à 0 (5 dans faster-whisper).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub best_of: Option<u32>,
    pub compression_ratio_threshold: f32,
    pub log_prob_threshold: f32,
    pub no_speech_threshold: f32,
    /// Pénalité appliquée aux tokens déjà produits (1.0 : aucune).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repetition_penalty: Option<f32>,
    /// Interdit la répétition de tout n-gramme de cette taille (0 : aucune).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_repeat_ngram_size: Option<u32>,
    /// Saute les silences plus longs que ce seuil (secondes) quand une
    /// hallucination est probable. Active les horodatages par mot du moteur.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hallucination_silence_threshold: Option<f32>,
    pub vad_filter: bool,
    /// Réglages de Silero VAD ; absents, ceux de faster-whisper s'appliquent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vad_parameters: Option<VadParameters>,
}

/// Options whisper.cpp. Les champs facultatifs absents gardent la valeur par
/// défaut de `whisper-cli` et ne sont pas transmis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WhisperCppTranscribeOptions {
    pub condition_on_previous_text: bool,
    pub temperature: f32,
    pub temperature_increment: f32,
    pub no_speech_threshold: f32,
    /// Tirages par température de repli supérieure à 0 (`--best-of`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub best_of: Option<u32>,
    /// Seuil d'entropie au-delà duquel le décodage est repris (`--entropy-thold`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entropy_threshold: Option<f32>,
    /// Log-probabilité moyenne sous laquelle le décodage est repris (`--logprob-thold`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_prob_threshold: Option<f32>,
    /// Supprime les tokens non vocaux (`--suppress-nst`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub suppress_non_speech_tokens: bool,
    /// Active Silero VAD (`--vad`). Exige le modèle VAD GGML du catalogue.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub vad_filter: bool,
    /// Réglages de Silero VAD ; absents, ceux de `whisper-cli` s'appliquent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vad_parameters: Option<VadParameters>,
}

/// Réglages de Silero VAD, communs aux deux moteurs locaux. La parole détectée
/// est seule transcrite ; les horodatages restent ceux de l'audio complet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VadParameters {
    /// Probabilité de parole au-delà de laquelle une trame est de la parole.
    pub threshold: f32,
    /// Durée minimale d'un passage de parole retenu.
    pub min_speech_duration_ms: u32,
    /// Silence nécessaire pour clore un passage de parole.
    pub min_silence_duration_ms: u32,
    /// Marge ajoutée de part et d'autre de chaque passage de parole.
    pub speech_pad_ms: u32,
    /// Durée maximale d'un passage avant découpe ; absente, aucune limite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_speech_duration_s: Option<f32>,
}

impl VadParameters {
    fn validate(&self, section: &str) -> Result<(), TranscribeSetError> {
        let invalid = |field: &str, bounds: &str| {
            TranscribeSetError::Invalid(format!(
                "{section}.vad_parameters.{field} doit être {bounds}"
            ))
        };
        if !self.threshold.is_finite() || !(0.0..=1.0).contains(&self.threshold) {
            return Err(invalid("threshold", "compris entre 0 et 1"));
        }
        if self.min_speech_duration_ms > 60_000 {
            return Err(invalid("min_speech_duration_ms", "inférieur ou égal à 60000"));
        }
        if self.min_silence_duration_ms > 60_000 {
            return Err(invalid("min_silence_duration_ms", "inférieur ou égal à 60000"));
        }
        if self.speech_pad_ms > 10_000 {
            return Err(invalid("speech_pad_ms", "inférieur ou égal à 10000"));
        }
        if self
            .max_speech_duration_s
            .is_some_and(|value| !value.is_finite() || !(1.0..=3600.0).contains(&value))
        {
            return Err(invalid("max_speech_duration_s", "compris entre 1 et 3600"));
        }
        Ok(())
    }

    /// Paramètres au format `vad_parameters` de faster-whisper.
    fn faster_whisper_json(&self) -> Value {
        let mut parameters = json!({
            "threshold": self.threshold,
            "min_speech_duration_ms": self.min_speech_duration_ms,
            "min_silence_duration_ms": self.min_silence_duration_ms,
            "speech_pad_ms": self.speech_pad_ms,
        });
        if let Some(value) = self.max_speech_duration_s {
            parameters["max_speech_duration_s"] = json!(value);
        }
        parameters
    }
}

impl TranscribeSet {
    /// Analyse et valide un document TOML versionné.
    pub fn parse(source: &str) -> Result<Self, TranscribeSetError> {
        if source.len() as u64 > MAX_TRANSCRIBE_SET_BYTES {
            return Err(TranscribeSetError::Invalid(format!(
                "le Transcribe Set dépasse {MAX_TRANSCRIBE_SET_BYTES} octets"
            )));
        }
        let set: Self = toml::from_str(source)
            .map_err(|source| TranscribeSetError::Parse { path: "<mémoire>".into(), source })?;
        set.validate()?;
        Ok(set)
    }

    /// Vérifie les bornes, l'identité et les sections disponibles.
    pub fn validate(&self) -> Result<(), TranscribeSetError> {
        if self.schema_version != TRANSCRIBE_SET_SCHEMA_VERSION {
            return Err(TranscribeSetError::Invalid(format!(
                "version de schéma {} non supportée (attendue {})",
                self.schema_version, TRANSCRIBE_SET_SCHEMA_VERSION
            )));
        }
        validate_profile_id(&self.id).map_err(TranscribeSetError::Identifier)?;
        validate_display_text(&self.name, "name", 80)?;
        validate_display_text(&self.description, "description", 512)?;
        if !(1..=64).contains(&self.common.execution.threads) {
            return Err(TranscribeSetError::Invalid(
                "common.execution.threads doit être compris entre 1 et 64".to_owned(),
            ));
        }
        if !(1..=20).contains(&self.common.decoding.beam_size) {
            return Err(TranscribeSetError::Invalid(
                "common.decoding.beam_size doit être compris entre 1 et 20".to_owned(),
            ));
        }
        if self.engines.faster_whisper.is_none() && self.engines.whisper_cpp.is_none() {
            return Err(TranscribeSetError::Invalid(
                "au moins une section [engines.*] doit être définie".to_owned(),
            ));
        }
        if let Some(options) = &self.engines.faster_whisper {
            validate_faster_whisper_options(options)?;
        }
        if let Some(options) = &self.engines.whisper_cpp {
            validate_whisper_cpp_options(options)?;
        }
        if let Some(settings) = self.voice_enhancement.rnnoise {
            settings.validate().map_err(|_| {
                TranscribeSetError::Invalid(
                    "voice_enhancement.rnnoise.mix_percent doit être compris entre 1 et 100"
                        .to_owned(),
                )
            })?;
        }
        if let Some(settings) = self.voice_enhancement.deep_filter {
            settings.validate().map_err(|_| {
                TranscribeSetError::Invalid(
                    "voice_enhancement.deep_filter.attenuation_limit_db doit être compris entre 1 \
                     et 100"
                        .to_owned(),
                )
            })?;
        }
        Ok(())
    }

    /// Débruitage vocal demandé, avec les réglages de ce set ou, à défaut,
    /// ceux de Nemo.
    #[must_use]
    pub fn voice_enhancement(&self, method: VoiceEnhancementMethod) -> VoiceEnhancement {
        match method {
            VoiceEnhancementMethod::Rnnoise => {
                VoiceEnhancement::Rnnoise(self.voice_enhancement.rnnoise.unwrap_or_default())
            }
            VoiceEnhancementMethod::DeepFilter => {
                VoiceEnhancement::DeepFilter(self.voice_enhancement.deep_filter.unwrap_or_default())
            }
        }
    }

    /// Vérifie que le set possède une section explicitement prise en charge par le moteur.
    pub fn validate_for_engine(&self, engine: AsrEngineId) -> Result<(), TranscribeSetError> {
        self.validate()?;
        let supported = match engine {
            AsrEngineId::FasterWhisper => self.engines.faster_whisper.is_some(),
            AsrEngineId::WhisperCpp => self.engines.whisper_cpp.is_some(),
            // Le moteur distant n'a aucun paramètre de décodage local.
            AsrEngineId::Remote => true,
        };
        if supported {
            Ok(())
        } else {
            Err(TranscribeSetError::UnsupportedEngine { set_id: self.id.clone(), engine })
        }
    }

    /// Retourne les seuls paramètres moteur appartenant à la section sélectionnée.
    ///
    /// Les options communes (threads et beam size) sont ajoutées explicitement. Le
    /// résultat est validé par `validate_for_engine` avant toute sérialisation worker.
    pub fn engine_options(&self, engine: AsrEngineId) -> Result<Value, TranscribeSetError> {
        self.validate_for_engine(engine)?;
        let options = match engine {
            AsrEngineId::FasterWhisper => {
                let options = self.engines.faster_whisper.as_ref().ok_or_else(|| {
                    TranscribeSetError::UnsupportedEngine { set_id: self.id.clone(), engine }
                })?;
                let mut projected = json!({
                    "compute_type": options.compute_type,
                    "beam_size": self.common.decoding.beam_size,
                    "condition_on_previous_text": options.condition_on_previous_text,
                    "temperature": options.temperature,
                    "compression_ratio_threshold": options.compression_ratio_threshold,
                    "log_prob_threshold": options.log_prob_threshold,
                    "no_speech_threshold": options.no_speech_threshold,
                    "vad_filter": options.vad_filter,
                });
                // Les options facultatives ne sont transmises que si le set les
                // renseigne : un set existant garde exactement ses options.
                if let Some(value) = options.best_of {
                    projected["best_of"] = json!(value);
                }
                if let Some(value) = options.repetition_penalty {
                    projected["repetition_penalty"] = json!(value);
                }
                if let Some(value) = options.no_repeat_ngram_size {
                    projected["no_repeat_ngram_size"] = json!(value);
                }
                if let Some(value) = options.hallucination_silence_threshold {
                    // faster-whisper n'applique ce seuil qu'avec les horodatages par mot.
                    projected["hallucination_silence_threshold"] = json!(value);
                    projected["word_timestamps"] = json!(true);
                }
                // Les réglages VAD ne servent que si le VAD est actif : le
                // désactiver ne demande pas de les retirer du set.
                if let Some(parameters) =
                    options.vad_parameters.as_ref().filter(|_| options.vad_filter)
                {
                    projected["vad_parameters"] = parameters.faster_whisper_json();
                }
                projected
            }
            AsrEngineId::WhisperCpp => {
                let options = self.engines.whisper_cpp.as_ref().ok_or_else(|| {
                    TranscribeSetError::UnsupportedEngine { set_id: self.id.clone(), engine }
                })?;
                let mut projected = json!({
                    "beam_size": self.common.decoding.beam_size,
                    "condition_on_previous_text": options.condition_on_previous_text,
                    "temperature": options.temperature,
                    "temperature_increment": options.temperature_increment,
                    "no_speech_threshold": options.no_speech_threshold,
                });
                if let Some(value) = options.best_of {
                    projected["best_of"] = json!(value);
                }
                if let Some(value) = options.entropy_threshold {
                    projected["entropy_threshold"] = json!(value);
                }
                if let Some(value) = options.log_prob_threshold {
                    projected["log_prob_threshold"] = json!(value);
                }
                if options.suppress_non_speech_tokens {
                    projected["suppress_non_speech_tokens"] = json!(true);
                }
                if options.vad_filter {
                    projected["vad_filter"] = json!(true);
                    if let Some(parameters) = &options.vad_parameters {
                        projected["vad_parameters"] = parameters.faster_whisper_json();
                    }
                }
                projected
            }
            AsrEngineId::Remote => json!({}),
        };
        Ok(options)
    }

    /// Sérialise le set complet ; aucune option inconnue n'est supprimée implicitement.
    pub fn to_toml(&self) -> Result<String, TranscribeSetError> {
        self.validate()?;
        toml::to_string_pretty(self).map_err(TranscribeSetError::Serialize)
    }

    /// Parse le profil standard embarqué ; toute dérive du fichier livré est une erreur.
    pub fn builtin_standard() -> Result<Self, TranscribeSetError> {
        Self::parse(BUILTIN_STANDARD_TOML)
    }

    /// Vrai si le moteur exige un modèle auxiliaire installé à part : seul
    /// whisper.cpp avec VAD en a besoin (faster-whisper embarque Silero VAD).
    #[must_use]
    pub fn requires_vad_model(&self, engine: AsrEngineId) -> bool {
        engine == AsrEngineId::WhisperCpp
            && self.engines.whisper_cpp.as_ref().is_some_and(|options| options.vad_filter)
    }
}

fn validate_faster_whisper_options(
    options: &FasterWhisperTranscribeOptions,
) -> Result<(), TranscribeSetError> {
    if !matches!(
        options.compute_type.as_str(),
        "int8" | "int8_float32" | "int16" | "float16" | "float32" | "bfloat16"
    ) {
        return Err(TranscribeSetError::Invalid(
            "engines.faster_whisper.compute_type doit être un type CTranslate2 connu".to_owned(),
        ));
    }
    if options.temperature.is_empty() || options.temperature.len() > 10 {
        return Err(TranscribeSetError::Invalid(
            "engines.faster_whisper.temperature doit contenir de 1 à 10 valeurs".to_owned(),
        ));
    }
    if options.temperature.iter().any(|value| !value.is_finite() || !(0.0..=1.0).contains(value)) {
        return Err(TranscribeSetError::Invalid(
            "les températures faster-whisper doivent être finies et comprises entre 0 et 1"
                .to_owned(),
        ));
    }
    if !options.compression_ratio_threshold.is_finite()
        || !(0.0..=10.0).contains(&options.compression_ratio_threshold)
        || options.compression_ratio_threshold == 0.0
        || !options.log_prob_threshold.is_finite()
        || !(-20.0..=0.0).contains(&options.log_prob_threshold)
        || !options.no_speech_threshold.is_finite()
        || !(0.0..=1.0).contains(&options.no_speech_threshold)
    {
        return Err(TranscribeSetError::Invalid("seuil faster-whisper hors limites".to_owned()));
    }
    validate_best_of(options.best_of, "engines.faster_whisper")?;
    if options
        .repetition_penalty
        .is_some_and(|value| !value.is_finite() || !(1.0..=3.0).contains(&value))
    {
        return Err(TranscribeSetError::Invalid(
            "engines.faster_whisper.repetition_penalty doit être compris entre 1 et 3".to_owned(),
        ));
    }
    if options.no_repeat_ngram_size.is_some_and(|value| value > 20) {
        return Err(TranscribeSetError::Invalid(
            "engines.faster_whisper.no_repeat_ngram_size doit être compris entre 0 et 20"
                .to_owned(),
        ));
    }
    if options
        .hallucination_silence_threshold
        .is_some_and(|value| !value.is_finite() || !(0.1..=60.0).contains(&value))
    {
        return Err(TranscribeSetError::Invalid(
            "engines.faster_whisper.hallucination_silence_threshold doit être compris entre 0.1 et 60 secondes"
                .to_owned(),
        ));
    }
    if let Some(parameters) = &options.vad_parameters {
        parameters.validate("engines.faster_whisper")?;
    }
    Ok(())
}

fn validate_whisper_cpp_options(
    options: &WhisperCppTranscribeOptions,
) -> Result<(), TranscribeSetError> {
    if !options.temperature.is_finite()
        || !(0.0..=1.0).contains(&options.temperature)
        || !options.temperature_increment.is_finite()
        || !(0.0..=1.0).contains(&options.temperature_increment)
        || !options.no_speech_threshold.is_finite()
        || !(0.0..=1.0).contains(&options.no_speech_threshold)
    {
        return Err(TranscribeSetError::Invalid("options whisper.cpp hors limites".to_owned()));
    }
    validate_best_of(options.best_of, "engines.whisper_cpp")?;
    if options
        .entropy_threshold
        .is_some_and(|value| !value.is_finite() || !(0.0..=10.0).contains(&value))
    {
        return Err(TranscribeSetError::Invalid(
            "engines.whisper_cpp.entropy_threshold doit être compris entre 0 et 10".to_owned(),
        ));
    }
    if options
        .log_prob_threshold
        .is_some_and(|value| !value.is_finite() || !(-20.0..=0.0).contains(&value))
    {
        return Err(TranscribeSetError::Invalid(
            "engines.whisper_cpp.log_prob_threshold doit être compris entre -20 et 0".to_owned(),
        ));
    }
    if let Some(parameters) = &options.vad_parameters {
        parameters.validate("engines.whisper_cpp")?;
    }
    Ok(())
}

fn validate_best_of(value: Option<u32>, section: &str) -> Result<(), TranscribeSetError> {
    if value.is_some_and(|value| !(1..=10).contains(&value)) {
        return Err(TranscribeSetError::Invalid(format!(
            "{section}.best_of doit être compris entre 1 et 10"
        )));
    }
    Ok(())
}

fn validate_display_text(
    value: &str,
    field: &str,
    maximum: usize,
) -> Result<(), TranscribeSetError> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > maximum
        || trimmed.chars().any(|character| character.is_control() && !character.is_whitespace())
    {
        return Err(TranscribeSetError::Invalid(format!(
            "{field} doit être non vide, contenir au plus {maximum} caractères et ne pas contenir de contrôle"
        )));
    }
    Ok(())
}

/// Résumé destiné au listing, sans exposer les détails d'implémentation du TOML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TranscribeSetSummary {
    pub id: String,
    pub name: String,
    pub description: String,
    pub builtin: bool,
    pub supports_faster_whisper: bool,
    pub supports_whisper_cpp: bool,
}

/// Stockage des sets personnalisés. `root` est normalement le sous-dossier
/// `transcribe-sets` du répertoire de configuration XDG/ProjectDirs de Nemo.
#[derive(Debug, Clone)]
pub struct TranscribeSetStore {
    root: PathBuf,
}

impl TranscribeSetStore {
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn load(&self, id: &str) -> Result<TranscribeSet, TranscribeSetError> {
        validate_profile_id(id).map_err(TranscribeSetError::Identifier)?;
        if id == BUILTIN_STANDARD_ID {
            return TranscribeSet::builtin_standard();
        }
        self.validate_existing_root()?;
        let path = self.root.join(format!("{id}.toml"));
        let set = read_set_file(&path)?;
        if set.id != id {
            return Err(TranscribeSetError::Invalid(format!(
                "l'ID `{}` ne correspond pas à la référence `{id}` du fichier {}",
                set.id,
                path.display()
            )));
        }
        Ok(set)
    }

    pub fn list(&self) -> Result<Vec<TranscribeSetSummary>, TranscribeSetError> {
        let builtin = TranscribeSet::builtin_standard()?;
        let mut output = vec![summary_from_set(&builtin, true)];
        let metadata = match fs::symlink_metadata(&self.root) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(output),
            Err(source) => return Err(io_error(&self.root, source)),
        };
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(TranscribeSetError::Invalid(format!(
                "le répertoire de sets doit être un dossier réel, non symbolique : {}",
                self.root.display()
            )));
        }
        let entries = fs::read_dir(&self.root).map_err(|source| io_error(&self.root, source))?;
        let mut custom = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|source| io_error(&self.root, source))?;
            let path = entry.path();
            if path.extension().and_then(|value| value.to_str()) != Some("toml") {
                continue;
            }
            let file_stem = path.file_stem().and_then(|value| value.to_str()).ok_or_else(|| {
                TranscribeSetError::Invalid(format!(
                    "nom de fichier Transcribe Set non UTF-8 : {}",
                    path.display()
                ))
            })?;
            validate_profile_id(file_stem).map_err(TranscribeSetError::Identifier)?;
            if file_stem == BUILTIN_STANDARD_ID {
                return Err(TranscribeSetError::Invalid(
                    "un fichier utilisateur ne peut pas remplacer le set intégré `standard`"
                        .to_owned(),
                ));
            }
            let set = read_set_file(&path)?;
            if set.id != file_stem {
                return Err(TranscribeSetError::Invalid(format!(
                    "l'ID `{}` ne correspond pas au nom de fichier {}",
                    set.id,
                    path.display()
                )));
            }
            custom.push(summary_from_set(&set, false));
        }
        custom.sort_by(|left, right| left.id.cmp(&right.id));
        output.extend(custom);
        Ok(output)
    }

    /// Crée un set utilisateur validé sans écraser un set existant.
    pub fn create(&self, set: TranscribeSet) -> Result<TranscribeSet, TranscribeSetError> {
        set.validate()?;
        if set.id == BUILTIN_STANDARD_ID {
            return Err(TranscribeSetError::Invalid(
                "l'ID `standard` est réservé au profil intégré".to_owned(),
            ));
        }
        self.save_new(&set)?;
        Ok(set)
    }

    /// Clone un set intégré ou personnalisé vers un nouvel ID utilisateur.
    pub fn clone_set(
        &self,
        source_id: &str,
        new_id: &str,
    ) -> Result<TranscribeSet, TranscribeSetError> {
        validate_profile_id(new_id).map_err(TranscribeSetError::Identifier)?;
        if new_id == BUILTIN_STANDARD_ID {
            return Err(TranscribeSetError::Invalid(
                "l'ID `standard` est réservé au profil intégré".to_owned(),
            ));
        }
        let mut set = self.load(source_id)?;
        set.id = new_id.to_owned();
        set.name = format!("{} (copie)", set.name);
        if set.name.chars().count() > 80 {
            set.name = set.name.chars().take(80).collect();
        }
        set.validate()?;
        self.save_new(&set)?;
        Ok(set)
    }

    /// Importe un TOML validé sans écraser un set utilisateur existant.
    pub fn import_file(&self, source: &Path) -> Result<TranscribeSet, TranscribeSetError> {
        let set = read_set_file(source)?;
        if set.id == BUILTIN_STANDARD_ID {
            return Err(TranscribeSetError::Invalid(
                "l'ID `standard` est réservé au profil intégré ; importe-le sous un nouvel ID"
                    .to_owned(),
            ));
        }
        self.save_new(&set)?;
        Ok(set)
    }

    /// Exporte un set vers un nouveau fichier, sans écrasement.
    pub fn export_file(&self, id: &str, destination: &Path) -> Result<(), TranscribeSetError> {
        let set = self.load(id)?;
        let serialized = set.to_toml()?;
        write_new_file(destination, serialized.as_bytes())
    }

    /// Supprime un set utilisateur ; le set intégré et le set par défaut sont protégés.
    pub fn delete(&self, id: &str, default_id: Option<&str>) -> Result<(), TranscribeSetError> {
        validate_profile_id(id).map_err(TranscribeSetError::Identifier)?;
        if id == BUILTIN_STANDARD_ID {
            return Err(TranscribeSetError::Invalid(
                "le Transcribe Set intégré `standard` ne peut pas être supprimé".to_owned(),
            ));
        }
        if default_id == Some(id) {
            return Err(TranscribeSetError::Invalid(format!(
                "le Transcribe Set `{id}` est le défaut actif ; sélectionne un autre défaut avant suppression"
            )));
        }
        self.validate_existing_root()?;
        let path = self.root.join(format!("{id}.toml"));
        let metadata = fs::symlink_metadata(&path).map_err(|source| io_error(&path, source))?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(TranscribeSetError::Invalid(format!(
                "refus de supprimer un chemin non régulier : {}",
                path.display()
            )));
        }
        fs::remove_file(&path).map_err(|source| io_error(&path, source))
    }

    fn save_new(&self, set: &TranscribeSet) -> Result<(), TranscribeSetError> {
        set.validate()?;
        if set.id == BUILTIN_STANDARD_ID {
            return Err(TranscribeSetError::Invalid(
                "le profil intégré `standard` est protégé".to_owned(),
            ));
        }
        let serialized = set.to_toml()?;
        fs::create_dir_all(&self.root).map_err(|source| io_error(&self.root, source))?;
        self.validate_existing_root()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&self.root, fs::Permissions::from_mode(0o700))
                .map_err(|source| io_error(&self.root, source))?;
        }
        write_new_file(&self.root.join(format!("{}.toml", set.id)), serialized.as_bytes())
    }

    fn validate_existing_root(&self) -> Result<(), TranscribeSetError> {
        let metadata =
            fs::symlink_metadata(&self.root).map_err(|source| io_error(&self.root, source))?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(TranscribeSetError::Invalid(format!(
                "le répertoire de sets doit être un dossier réel, non symbolique : {}",
                self.root.display()
            )));
        }
        Ok(())
    }
}

fn summary_from_set(set: &TranscribeSet, builtin: bool) -> TranscribeSetSummary {
    TranscribeSetSummary {
        id: set.id.clone(),
        name: set.name.clone(),
        description: set.description.clone(),
        builtin,
        supports_faster_whisper: set.engines.faster_whisper.is_some(),
        supports_whisper_cpp: set.engines.whisper_cpp.is_some(),
    }
}

fn read_set_file(path: &Path) -> Result<TranscribeSet, TranscribeSetError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| io_error(path, source))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(TranscribeSetError::Invalid(format!(
            "le Transcribe Set doit être un fichier régulier, non symbolique : {}",
            path.display()
        )));
    }
    if metadata.len() > MAX_TRANSCRIBE_SET_BYTES {
        return Err(TranscribeSetError::Invalid(format!(
            "le Transcribe Set dépasse {MAX_TRANSCRIBE_SET_BYTES} octets : {}",
            path.display()
        )));
    }
    let file = fs::File::open(path).map_err(|source| io_error(path, source))?;
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_TRANSCRIBE_SET_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| io_error(path, source))?;
    if bytes.len() as u64 > MAX_TRANSCRIBE_SET_BYTES {
        return Err(TranscribeSetError::Invalid(format!(
            "le Transcribe Set dépasse {MAX_TRANSCRIBE_SET_BYTES} octets : {}",
            path.display()
        )));
    }
    let source = std::str::from_utf8(&bytes).map_err(|error| {
        TranscribeSetError::Invalid(format!(
            "le Transcribe Set {} n'est pas UTF-8 : {error}",
            path.display()
        ))
    })?;
    let set: TranscribeSet = toml::from_str(source)
        .map_err(|source| TranscribeSetError::Parse { path: path.to_path_buf(), source })?;
    set.validate()?;
    Ok(set)
}

fn write_new_file(path: &Path, bytes: &[u8]) -> Result<(), TranscribeSetError> {
    if bytes.len() as u64 > MAX_TRANSCRIBE_SET_BYTES {
        return Err(TranscribeSetError::Invalid(format!(
            "le fichier Transcribe Set dépasse {MAX_TRANSCRIBE_SET_BYTES} octets"
        )));
    }
    let parent =
        path.parent().filter(|value| !value.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let parent_metadata =
        fs::symlink_metadata(parent).map_err(|source| io_error(parent, source))?;
    if parent_metadata.file_type().is_symlink() || !parent_metadata.is_dir() {
        return Err(TranscribeSetError::Invalid(format!(
            "le dossier parent doit être un répertoire réel, non symbolique : {}",
            parent.display()
        )));
    }
    match fs::symlink_metadata(path) {
        Ok(_) => return Err(TranscribeSetError::AlreadyExists(path.to_path_buf())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(source) => return Err(io_error(path, source)),
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|source| {
            TranscribeSetError::Invalid(format!("horloge système indisponible : {source}"))
        })?
        .as_nanos();
    let sequence = TEMPORARY_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary =
        parent.join(format!(".transcribe-set-{}-{nonce}-{sequence}.partial", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut owns_temporary = false;
    let result = (|| -> Result<(), TranscribeSetError> {
        let mut file = options.open(&temporary).map_err(|source| io_error(&temporary, source))?;
        owns_temporary = true;
        file.write_all(bytes).map_err(|source| io_error(&temporary, source))?;
        file.sync_all().map_err(|source| io_error(&temporary, source))?;
        // Publication sans jamais remplacer un fichier créé en course (lien
        // physique, ou renommage contrôlé sur une clé exFAT/FAT).
        nemo_core::publish_file_new(&temporary, path).map_err(|source| {
            if source.kind() == io::ErrorKind::AlreadyExists {
                TranscribeSetError::AlreadyExists(path.to_path_buf())
            } else {
                io_error(path, source)
            }
        })?;
        if let Ok(directory) = fs::File::open(parent) {
            let _sync_directory = directory.sync_all();
        }
        Ok(())
    })();
    if result.is_err() && owns_temporary {
        let _remove_temporary = fs::remove_file(&temporary);
    }
    result
}

fn io_error(path: &Path, source: io::Error) -> TranscribeSetError {
    TranscribeSetError::Io { path: path.to_path_buf(), source }
}

/// Erreurs de lecture, validation et persistance des Transcribe Sets.
#[derive(Debug, thiserror::Error)]
pub enum TranscribeSetError {
    #[error("Transcribe Set invalide : {0}")]
    Invalid(String),
    #[error(transparent)]
    Identifier(#[from] AsrIdentifierError),
    #[error("impossible d'accéder à {path} : {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("TOML invalide dans {path} : {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("sérialisation TOML impossible : {0}")]
    Serialize(#[from] toml::ser::Error),
    #[error("le fichier existe déjà : {0}")]
    AlreadyExists(PathBuf),
    #[error("le Transcribe Set `{set_id}` ne possède pas d'options pour {engine}")]
    UnsupportedEngine { set_id: String, engine: AsrEngineId },
}

#[cfg(test)]
mod tests {
    use std::fs;

    use nemo_core::AsrEngineId;

    use super::{BUILTIN_STANDARD_ID, TranscribeSet, TranscribeSetStore};

    #[test]
    fn builtin_standard_is_valid_for_both_engines() -> Result<(), Box<dyn std::error::Error>> {
        let set = TranscribeSet::builtin_standard()?;
        assert_eq!(set.id, BUILTIN_STANDARD_ID);
        assert!(set.validate_for_engine(AsrEngineId::FasterWhisper).is_ok());
        assert!(set.validate_for_engine(AsrEngineId::WhisperCpp).is_ok());
        assert_eq!(set.common.execution.threads, 4);
        assert_eq!(set.common.decoding.beam_size, 5);
        Ok(())
    }

    #[test]
    fn invalid_engine_specific_values_are_rejected() -> Result<(), Box<dyn std::error::Error>> {
        let source = include_str!("../profiles/standard.toml");
        let invalid_compute = source.replace("compute_type = \"int8\"", "compute_type = \"int4\"");
        assert!(TranscribeSet::parse(&invalid_compute).is_err());
        assert!(source.contains("temperature_increment = 0.4"));
        let invalid_temperature =
            source.replace("temperature_increment = 0.4", "temperature_increment = 4.0");
        assert!(TranscribeSet::parse(&invalid_temperature).is_err());
        Ok(())
    }

    #[test]
    fn engine_options_are_projected_from_the_selected_engine_section()
    -> Result<(), Box<dyn std::error::Error>> {
        let set = TranscribeSet::builtin_standard()?;
        let faster = set.engine_options(AsrEngineId::FasterWhisper)?;
        assert_eq!(faster["compute_type"].as_str(), Some("int8"));
        assert_eq!(faster["beam_size"].as_u64(), Some(5));
        assert_eq!(faster["condition_on_previous_text"].as_bool(), Some(false));
        assert_eq!(faster["temperature"].as_array().map(Vec::len), Some(3));
        assert_eq!(faster["best_of"].as_u64(), Some(2));
        assert_eq!(faster["vad_filter"].as_bool(), Some(true));
        assert_eq!(faster["vad_parameters"]["min_silence_duration_ms"].as_u64(), Some(1000));
        assert_eq!(faster["vad_parameters"]["speech_pad_ms"].as_u64(), Some(400));
        // Options coûteuses ou risquées laissées au choix de l'utilisateur.
        assert!(faster.get("hallucination_silence_threshold").is_none());
        assert!(faster.get("word_timestamps").is_none());

        let whisper_cpp = set.engine_options(AsrEngineId::WhisperCpp)?;
        assert_eq!(whisper_cpp["beam_size"].as_u64(), Some(5));
        assert_eq!(whisper_cpp["condition_on_previous_text"].as_bool(), Some(false));
        assert!(
            whisper_cpp["temperature_increment"]
                .as_f64()
                .is_some_and(|value| (value - 0.4).abs() < 0.0001)
        );
        assert_eq!(whisper_cpp["best_of"].as_u64(), Some(2));
        assert_eq!(whisper_cpp["suppress_non_speech_tokens"].as_bool(), Some(true));
        assert_eq!(whisper_cpp["vad_filter"].as_bool(), Some(true));
        assert_eq!(whisper_cpp["vad_parameters"]["speech_pad_ms"].as_u64(), Some(400));
        assert!(set.requires_vad_model(AsrEngineId::WhisperCpp));
        assert!(!set.requires_vad_model(AsrEngineId::FasterWhisper));
        assert!(
            whisper_cpp["no_speech_threshold"]
                .as_f64()
                .is_some_and(|value| (value - 0.6).abs() < 0.0001)
        );
        assert!(whisper_cpp.get("compute_type").is_none());
        Ok(())
    }

    const SET_WITHOUT_OPTIONAL_OPTIONS: &str = r#"
schema_version = 1
id = "legacy"
name = "Ancien set"
description = "Set écrit avant les options facultatives"
[common.execution]
threads = 8
[common.decoding]
beam_size = 5
[engines.faster_whisper]
compute_type = "int8"
condition_on_previous_text = false
temperature = [0.0, 0.2, 0.4, 0.6]
compression_ratio_threshold = 2.4
log_prob_threshold = -1.0
no_speech_threshold = 0.6
vad_filter = false
[engines.whisper_cpp]
condition_on_previous_text = false
temperature = 0.0
temperature_increment = 0.2
no_speech_threshold = 0.6
"#;

    #[test]
    fn a_set_written_before_the_optional_options_keeps_exactly_its_engine_options()
    -> Result<(), Box<dyn std::error::Error>> {
        let set = TranscribeSet::parse(SET_WITHOUT_OPTIONAL_OPTIONS)?;
        let faster = set.engine_options(AsrEngineId::FasterWhisper)?;
        let mut keys = faster.as_object().ok_or("objet")?.keys().cloned().collect::<Vec<_>>();
        keys.sort();
        assert_eq!(
            keys,
            [
                "beam_size",
                "compression_ratio_threshold",
                "compute_type",
                "condition_on_previous_text",
                "log_prob_threshold",
                "no_speech_threshold",
                "temperature",
                "vad_filter",
            ]
        );
        let whisper_cpp = set.engine_options(AsrEngineId::WhisperCpp)?;
        assert_eq!(whisper_cpp.as_object().map(serde_json::Map::len), Some(5));
        assert!(!set.requires_vad_model(AsrEngineId::WhisperCpp));
        // Le TOML réécrit ne gagne aucun champ facultatif.
        assert!(!set.to_toml()?.contains("vad_parameters"));
        assert!(!set.to_toml()?.contains("voice_enhancement"));
        Ok(())
    }

    #[test]
    fn voice_enhancement_settings_come_from_the_set_or_from_nemo()
    -> Result<(), Box<dyn std::error::Error>> {
        use nemo_core::{
            DeepFilterSettings, RnnoiseModel, RnnoiseSettings, VoiceEnhancement,
            VoiceEnhancementMethod,
        };
        let standard = TranscribeSet::builtin_standard()?;
        assert_eq!(
            standard.voice_enhancement(VoiceEnhancementMethod::Rnnoise),
            VoiceEnhancement::Rnnoise(RnnoiseSettings { model: RnnoiseModel::Sh, mix_percent: 50 })
        );
        assert_eq!(
            standard.voice_enhancement(VoiceEnhancementMethod::DeepFilter),
            VoiceEnhancement::DeepFilter(DeepFilterSettings {
                attenuation_limit_db: 6,
                post_filter: false
            })
        );
        // Le débruitage n'entre jamais dans les options du moteur ASR.
        let faster = standard.engine_options(AsrEngineId::FasterWhisper)?;
        assert!(faster.get("voice_enhancement").is_none());

        // Un set sans section garde les réglages par défaut de Nemo.
        let older = TranscribeSet::parse(SET_WITHOUT_OPTIONAL_OPTIONS)?;
        assert_eq!(
            older.voice_enhancement(VoiceEnhancementMethod::Rnnoise),
            VoiceEnhancement::Rnnoise(RnnoiseSettings::default())
        );
        assert_eq!(
            older.voice_enhancement(VoiceEnhancementMethod::DeepFilter),
            VoiceEnhancement::DeepFilter(DeepFilterSettings::default())
        );

        // Réglages personnalisés, conservés à la réécriture.
        let source = include_str!("../profiles/standard.toml");
        let tuned = TranscribeSet::parse(
            &source
                .replace("model = \"sh\"", "model = \"std\"")
                .replace("mix_percent = 50", "mix_percent = 80")
                .replace("attenuation_limit_db = 6", "attenuation_limit_db = 18")
                .replace("post_filter = false", "post_filter = true"),
        )?;
        assert_eq!(
            tuned.voice_enhancement(VoiceEnhancementMethod::Rnnoise),
            VoiceEnhancement::Rnnoise(RnnoiseSettings {
                model: RnnoiseModel::Std,
                mix_percent: 80
            })
        );
        assert_eq!(
            tuned.voice_enhancement(VoiceEnhancementMethod::DeepFilter),
            VoiceEnhancement::DeepFilter(DeepFilterSettings {
                attenuation_limit_db: 18,
                post_filter: true
            })
        );
        assert_eq!(TranscribeSet::parse(&tuned.to_toml()?)?, tuned);

        for invalid in [
            source.replace("mix_percent = 50", "mix_percent = 0"),
            source.replace("mix_percent = 50", "mix_percent = 101"),
            source.replace("model = \"sh\"", "model = \"xx\""),
            source.replace("mix_percent = 50", "mix_percent = 50\nstrength = 2"),
            source.replace("attenuation_limit_db = 6", "attenuation_limit_db = 0"),
            source.replace("attenuation_limit_db = 6", "attenuation_limit_db = 101"),
            source.replace("post_filter = false", "post_filter = false\npf_beta = 0.02"),
        ] {
            assert!(TranscribeSet::parse(&invalid).is_err());
        }
        Ok(())
    }

    #[test]
    fn optional_options_are_projected_with_their_engine_names()
    -> Result<(), Box<dyn std::error::Error>> {
        let source = SET_WITHOUT_OPTIONAL_OPTIONS.replace(
            "vad_filter = false\n[engines.whisper_cpp]",
            concat!(
                "vad_filter = true\n",
                "best_of = 2\n",
                "repetition_penalty = 1.1\n",
                "no_repeat_ngram_size = 4\n",
                "hallucination_silence_threshold = 2.0\n",
                "[engines.faster_whisper.vad_parameters]\n",
                "threshold = 0.5\n",
                "min_speech_duration_ms = 250\n",
                "min_silence_duration_ms = 1000\n",
                "speech_pad_ms = 400\n",
                "[engines.whisper_cpp]"
            ),
        );
        // La section whisper.cpp est la dernière : les lignes ajoutées lui appartiennent.
        let source = format!(
            "{source}best_of = 2\nentropy_threshold = 2.4\nlog_prob_threshold = -1.0\nsuppress_non_speech_tokens = true\nvad_filter = true\n[engines.whisper_cpp.vad_parameters]\nthreshold = 0.5\nmin_speech_duration_ms = 250\nmin_silence_duration_ms = 1000\nspeech_pad_ms = 400\nmax_speech_duration_s = 30.0\n"
        );
        let set = TranscribeSet::parse(&source)?;
        let faster = set.engine_options(AsrEngineId::FasterWhisper)?;
        assert_eq!(faster["vad_filter"].as_bool(), Some(true));
        assert_eq!(faster["best_of"].as_u64(), Some(2));
        assert_eq!(faster["no_repeat_ngram_size"].as_u64(), Some(4));
        // Le seuil de silence de faster-whisper n'agit qu'avec les horodatages par mot.
        assert_eq!(faster["word_timestamps"].as_bool(), Some(true));
        assert_eq!(faster["vad_parameters"]["min_silence_duration_ms"].as_u64(), Some(1000));
        assert!(faster["vad_parameters"].get("max_speech_duration_s").is_none());

        let whisper_cpp = set.engine_options(AsrEngineId::WhisperCpp)?;
        assert_eq!(whisper_cpp["suppress_non_speech_tokens"].as_bool(), Some(true));
        assert_eq!(whisper_cpp["vad_parameters"]["speech_pad_ms"].as_u64(), Some(400));
        assert!(set.requires_vad_model(AsrEngineId::WhisperCpp));
        assert!(!set.requires_vad_model(AsrEngineId::FasterWhisper));
        // Aller-retour TOML sans perte.
        assert_eq!(TranscribeSet::parse(&set.to_toml()?)?, set);
        Ok(())
    }

    #[test]
    fn optional_options_outside_their_bounds_are_rejected() {
        let faster_section = |lines: &str| {
            SET_WITHOUT_OPTIONAL_OPTIONS.replace(
                "vad_filter = false\n[engines.whisper_cpp]",
                &format!("vad_filter = true\n{lines}[engines.whisper_cpp]"),
            )
        };
        for source in [
            faster_section("best_of = 0\n"),
            faster_section("repetition_penalty = 0.5\n"),
            faster_section("hallucination_silence_threshold = 0.0\n"),
            faster_section(concat!(
                "[engines.faster_whisper.vad_parameters]\n",
                "threshold = 1.5\n",
                "min_speech_duration_ms = 250\n",
                "min_silence_duration_ms = 1000\n",
                "speech_pad_ms = 400\n",
            )),
            // Faute de frappe : les champs inconnus restent refusés.
            faster_section("vad_paramaters = 1\n"),
            format!("{SET_WITHOUT_OPTIONAL_OPTIONS}entropy_threshold = -1.0\n"),
            format!("{SET_WITHOUT_OPTIONAL_OPTIONS}best_of = 11\n"),
        ] {
            assert_ne!(source, SET_WITHOUT_OPTIONAL_OPTIONS);
            assert!(TranscribeSet::parse(&source).is_err(), "{source}");
        }
    }

    #[test]
    fn a_set_without_the_selected_engine_section_is_rejected()
    -> Result<(), Box<dyn std::error::Error>> {
        let source = r#"
schema_version = 1
id = "cpu-only"
name = "CPU"
description = "Test"
[common.execution]
threads = 2
[common.decoding]
beam_size = 3
[engines.faster_whisper]
compute_type = "int8"
condition_on_previous_text = false
temperature = [0.0]
compression_ratio_threshold = 2.4
log_prob_threshold = -1.0
no_speech_threshold = 0.6
vad_filter = false
"#;
        let set = TranscribeSet::parse(source)?;
        assert!(matches!(
            set.validate_for_engine(AsrEngineId::WhisperCpp),
            Err(super::TranscribeSetError::UnsupportedEngine { .. })
        ));
        Ok(())
    }

    #[test]
    fn create_validates_and_publishes_a_new_custom_set() -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let store = TranscribeSetStore::new(root.path().join("transcribe-sets"));
        let mut set = TranscribeSet::builtin_standard()?;
        set.id = "custom-standard".to_owned();
        set.name = "Standard personnalisé".to_owned();
        let created = store.create(set)?;
        assert_eq!(created.id, "custom-standard");
        assert_eq!(store.load("custom-standard")?, created);
        assert!(store.create(created).is_err());
        Ok(())
    }

    #[test]
    fn clone_and_import_create_custom_files_without_overwriting()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let store = TranscribeSetStore::new(root.path().join("transcribe-sets"));
        let clone = store.clone_set(BUILTIN_STANDARD_ID, "standard-cpu")?;
        assert_eq!(clone.id, "standard-cpu");
        assert!(store.load("standard-cpu").is_ok());
        assert!(store.clone_set(BUILTIN_STANDARD_ID, "standard-cpu").is_err());

        let exported = root.path().join("portable.toml");
        store.export_file("standard-cpu", &exported)?;
        let imported_root = root.path().join("imported");
        let imported = TranscribeSetStore::new(&imported_root);
        let import_path = root.path().join("import-copy.toml");
        fs::copy(&exported, &import_path)?;
        let loaded = imported.import_file(&import_path)?;
        assert_eq!(loaded.id, "standard-cpu");
        assert!(imported.import_file(&import_path).is_err());
        Ok(())
    }

    #[test]
    fn builtin_and_default_sets_cannot_be_deleted() -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let store = TranscribeSetStore::new(root.path().join("transcribe-sets"));
        assert!(store.delete(BUILTIN_STANDARD_ID, None).is_err());
        store.clone_set(BUILTIN_STANDARD_ID, "custom")?;
        assert!(store.delete("custom", Some("custom")).is_err());
        store.delete("custom", Some(BUILTIN_STANDARD_ID))?;
        assert!(store.load("custom").is_err());
        Ok(())
    }

    #[test]
    fn load_rejects_a_file_whose_internal_id_does_not_match_its_name()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let sets = root.path().join("transcribe-sets");
        fs::create_dir_all(&sets)?;
        let mut source = TranscribeSet::builtin_standard()?.to_toml()?;
        source = source.replace("id = \"standard\"", "id = \"other\"");
        fs::write(sets.join("expected.toml"), source)?;
        let store = TranscribeSetStore::new(&sets);
        assert!(store.load("expected").is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn store_refuses_a_symbolic_link_as_its_root() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir()?;
        let actual = root.path().join("actual");
        let link = root.path().join("linked");
        fs::create_dir(&actual)?;
        symlink(&actual, &link)?;
        let store = TranscribeSetStore::new(&link);
        assert!(store.list().is_err());
        assert!(store.load("custom").is_err());
        Ok(())
    }

    #[test]
    fn ids_cannot_escape_the_profile_directory() {
        for id in ["../escape", "Upper", ".hidden", "a/../b", "", "a--"] {
            let source =
                format!("schema_version = 1\nid = {id:?}\nname = \"Bad\"\ndescription = \"Bad\"\n");
            assert!(TranscribeSet::parse(&source).is_err());
        }
    }
}
