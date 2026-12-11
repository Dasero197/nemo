//! Chargement unique des valeurs par défaut livrées avec Nemo.
//!
//! Le fichier `config/defaults.json` est la source de vérité versionnée. Il est
//! installé à côté du binaire dans le répertoire de données Nemo ; en mode
//! développement, ou si le fichier installé est absent, sa copie embarquée est
//! utilisée. La structure validée est conservée dans un `OnceLock` pour toute
//! la durée du processus.
#![forbid(unsafe_code)]

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use directories::ProjectDirs;
use serde::Deserialize;
use thiserror::Error;

mod user_defaults;

pub use user_defaults::{
    DefaultSource, DefaultsRegistry, MAX_QUESTION_GENERATION_COUNT, ResolvedDefault,
    UserDefaultsError,
};

const EMBEDDED_DEFAULTS: &str = include_str!("../../../config/defaults.json");
const MAX_DEFAULTS_BYTES: u64 = 1024 * 1024;
const CURRENT_SCHEMA_VERSION: u32 = 1;

static DEFAULTS: OnceLock<Result<DefaultsFile, String>> = OnceLock::new();

/// Erreur de chargement, d'analyse ou de validation du fichier des defaults.
#[derive(Debug, Error)]
pub enum DefaultsError {
    #[error("configuration des valeurs par défaut invalide : {0}")]
    Invalid(String),
    #[error("impossible de lire le fichier des valeurs par défaut {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// Structure racine immuable des paramètres livrés avec Nemo.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefaultsFile {
    pub schema_version: u32,
    pub app: AppDefaults,
    pub cli: CliDefaults,
    pub user_defaults: BTreeMap<String, String>,
    pub quiz: QuizDefaults,
    pub audio: AudioDefaults,
    pub transcription: TranscriptionDefaults,
    pub document_extraction: DocumentExtractionDefaults,
    pub web_quiz: WebQuizDefaults,
    pub processing: ProcessingDefaults,
    /// Defaults du moteur IA générique. `llm` reste disponible pendant la migration
    /// des consommateurs historiques vers `nemo-ai`.
    #[serde(default)]
    pub ai: AiDefaults,
    pub llm: LlmDefaults,
    pub pdf: PdfDefaults,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppDefaults {
    pub timezone: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CliDefaults {
    /// Résultats par page de `nemo search` ; l'ancienne clé `find_limit` reste lue.
    #[serde(alias = "find_limit")]
    pub search_limit: usize,
    pub history_log_limit: u8,
    pub jobs_list_limit: usize,
    pub digest_runs_limit: usize,
    pub quiz_sessions_limit: usize,
    pub question_list_limit: usize,
    pub review_history_limit: usize,
    pub audio_enhancement: String,
    pub pdf_build_format: String,
    pub pdf_build_profile: String,
    pub pdf_detail_level: String,
    pub transcript_format: String,
    pub quiz_mode: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuizDefaults {
    pub count: usize,
    pub repeat_after_days: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioDefaults {
    pub ffmpeg_program: String,
    pub ffprobe_program: String,
    pub probe_timeout_seconds: u64,
    pub normalization_timeout_seconds: u64,
    pub normalization: AudioNormalizationDefaults,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioNormalizationDefaults {
    pub sample_rate_hz: u32,
    pub channels: u16,
    pub enhancement: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscriptionDefaults {
    pub program: String,
    pub language: String,
    pub threads: usize,
    pub timeout_seconds: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentExtractionDefaults {
    pub ocr: bool,
    pub ocr_languages: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebQuizDefaults {
    pub ttl_minutes: u64,
    pub device_upload_ttl_seconds: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessingDefaults {
    pub max_job_attempts: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiDefaults {
    pub generation: ProviderGenerationDefaults,
    pub base_urls: ProviderBaseUrlsDefaults,
    pub runtime: ProviderRuntimeDefaults,
    pub tokenizer: ProviderTokenizerDefaults,
    pub request_accounting: ProviderRequestAccountingDefaults,
    pub output_estimation: ProviderOutputEstimationDefaults,
    pub model_contract: ProviderModelContractDefaults,
    pub token_budget: ProviderTokenBudgetDefaults,
    pub retry: RetryDefaults,
}

impl Default for AiDefaults {
    fn default() -> Self {
        Self {
            generation: ProviderGenerationDefaults { timeout_seconds: 120, temperature: 0.2 },
            base_urls: ProviderBaseUrlsDefaults {
                anthropic: "https://api.anthropic.com".to_owned(),
                gemini: "https://generativelanguage.googleapis.com/v1beta".to_owned(),
                openai: "https://api.openai.com/v1".to_owned(),
                openai_compatible: "https://api.openai.com/v1".to_owned(),
                ollama: "http://127.0.0.1:11434".to_owned(),
                llama_cpp: "http://127.0.0.1:8080".to_owned(),
            },
            runtime: ProviderRuntimeDefaults {
                max_requests_per_minute: None,
                max_tokens_per_minute: None,
                max_concurrent_requests: 1,
                cooldown_base_seconds: 30,
                cooldown_max_seconds: 300,
                max_requests_per_day: None,
                max_tokens_per_day: None,
                max_quota_wait_seconds: None,
            },
            tokenizer: ProviderTokenizerDefaults {
                backend: "provider_estimate".to_owned(),
                encoding: None,
                tokenizer_file: None,
                revision: None,
                sha256: None,
                counting_scope: "text_only".to_owned(),
                allow_estimator_fallback: true,
                uncertainty_percent: 20,
            },
            request_accounting: ProviderRequestAccountingDefaults {
                fixed_overhead_tokens: 0,
                per_message_overhead_tokens: 0,
                per_tool_overhead_tokens: 0,
            },
            output_estimation: ProviderOutputEstimationDefaults {
                single_shot_output_percent: 50,
                map_output_percent: 20,
                reduce_output_percent: 35,
                expected_output_percent_of_input: 25,
                output_escalation_multiplier: 2,
                reduce_group_shrink_percent: 25,
            },
            model_contract: ProviderModelContractDefaults {
                schema_version: 1,
                context_accounting: "shared_window".to_owned(),
                context_utilization_percent: 85,
                output_utilization_percent: 85,
                max_estimation_error_percent: 20,
                context_safety_reserve_tokens: 0,
                output_safety_reserve_tokens: 0,
            },
            token_budget: ProviderTokenBudgetDefaults {
                context_overhead_divisor: 256,
                single_shot_input_context_divisor: 8,
                single_shot_output_capacity_divisor: 2,
                single_shot_output_compression_divisor: 4,
                map_input_context_divisor: 32,
                map_output_capacity_divisor: 16,
                reduce_input_context_divisor: 4,
                reduce_output_capacity_divisor: 4,
                reduce_fan_in_multiplier: 2,
                reduce_fan_in_divisor: 2,
                tokens_per_byte_numerator: 1,
                tokens_per_byte_denominator: 3,
            },
            retry: RetryDefaults {
                max_attempts: 3,
                base_delay_ms: 500,
                max_delay_ms: 8_000,
                max_retry_after_seconds: 60,
                jitter_percent: 20,
            },
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LlmDefaults {
    pub generation: ProviderGenerationDefaults,
    pub base_urls: ProviderBaseUrlsDefaults,
    pub runtime: ProviderRuntimeDefaults,
    pub tokenizer: ProviderTokenizerDefaults,
    pub request_accounting: ProviderRequestAccountingDefaults,
    pub output_estimation: ProviderOutputEstimationDefaults,
    pub model_contract: ProviderModelContractDefaults,
    pub digest_budget: ProviderTokenBudgetDefaults,
    pub retry: RetryDefaults,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderGenerationDefaults {
    pub timeout_seconds: u64,
    pub temperature: f32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderBaseUrlsDefaults {
    pub anthropic: String,
    pub gemini: String,
    pub openai: String,
    pub openai_compatible: String,
    pub ollama: String,
    pub llama_cpp: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderRuntimeDefaults {
    pub max_requests_per_minute: Option<u32>,
    pub max_tokens_per_minute: Option<u64>,
    pub max_concurrent_requests: u32,
    pub cooldown_base_seconds: u64,
    pub cooldown_max_seconds: u64,
    /// Limite journalière de requêtes (fenêtre glissante de 24 h), inconnue par défaut.
    #[serde(default)]
    pub max_requests_per_day: Option<u32>,
    /// Limite journalière de tokens (fenêtre glissante de 24 h), inconnue par défaut.
    #[serde(default)]
    pub max_tokens_per_day: Option<u64>,
    /// Attente maximale acceptée pour une limite locale avant d'abandonner la route.
    /// `None` : attendre aussi longtemps que nécessaire.
    #[serde(default)]
    pub max_quota_wait_seconds: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderTokenizerDefaults {
    pub backend: String,
    pub encoding: Option<String>,
    pub tokenizer_file: Option<String>,
    pub revision: Option<String>,
    pub sha256: Option<String>,
    pub counting_scope: String,
    pub allow_estimator_fallback: bool,
    pub uncertainty_percent: u8,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderRequestAccountingDefaults {
    pub fixed_overhead_tokens: u32,
    pub per_message_overhead_tokens: u32,
    pub per_tool_overhead_tokens: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderOutputEstimationDefaults {
    pub single_shot_output_percent: u8,
    pub map_output_percent: u8,
    pub reduce_output_percent: u8,
    pub expected_output_percent_of_input: u8,
    pub output_escalation_multiplier: u32,
    pub reduce_group_shrink_percent: u8,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderModelContractDefaults {
    pub schema_version: u32,
    pub context_accounting: String,
    pub context_utilization_percent: u8,
    pub output_utilization_percent: u8,
    pub max_estimation_error_percent: u8,
    pub context_safety_reserve_tokens: u32,
    pub output_safety_reserve_tokens: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderTokenBudgetDefaults {
    pub context_overhead_divisor: u32,
    pub single_shot_input_context_divisor: u32,
    pub single_shot_output_capacity_divisor: u32,
    pub single_shot_output_compression_divisor: u32,
    pub map_input_context_divisor: u32,
    pub map_output_capacity_divisor: u32,
    pub reduce_input_context_divisor: u32,
    pub reduce_output_capacity_divisor: u32,
    /// Multiplie le fan-in Reduce théorique ; ancien nom :
    /// `reduce_output_group_balance_divisor`.
    #[serde(alias = "reduce_output_group_balance_divisor")]
    pub reduce_fan_in_multiplier: u32,
    pub reduce_fan_in_divisor: u32,
    pub tokens_per_byte_numerator: u32,
    pub tokens_per_byte_denominator: u32,
}

/// Alias conservé pour les anciens consommateurs de `LlmDefaults`.
pub type ProviderDigestBudgetDefaults = ProviderTokenBudgetDefaults;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetryDefaults {
    pub max_attempts: u8,
    pub base_delay_ms: u64,
    pub max_delay_ms: u64,
    pub max_retry_after_seconds: u64,
    pub jitter_percent: u8,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PdfDefaults {
    pub theme: PdfThemeDefaults,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PdfThemeDefaults {
    pub name: String,
    pub version: u32,
    pub page: PdfPageDefaults,
    pub typography: PdfTypographyDefaults,
    pub colors: PdfColorDefaults,
    pub element_defaults: PdfElementDefaults,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PdfElementDefaults {
    pub layout: String,
    pub columns: u8,
    pub spacing: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PdfPageDefaults {
    pub size: String,
    pub orientation: String,
    pub margin_top: String,
    pub margin_bottom: String,
    pub margin_left: String,
    pub margin_right: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PdfTypographyDefaults {
    pub body_font: String,
    pub heading_font: String,
    pub body_size: String,
    pub heading_size: String,
    pub line_spacing: f64,
    pub paragraph_spacing: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PdfColorDefaults {
    pub text: String,
    pub accent: String,
    pub border: String,
    pub card: String,
}

fn valid_program_name(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 4096 && !value.chars().any(char::is_control)
}

/// Normalise les anciens fichiers de defaults qui ne déclarent que `llm`.
///
/// `AiDefaults` reprend la structure historique `LlmDefaults`, à l'exception
/// du nom du budget (`digest_budget` devient `token_budget`). Il faut copier
/// toutes les valeurs personnalisées plutôt que désérialiser `ai` avec ses
/// valeurs par défaut, ce qui masquerait les réglages installés par l'utilisateur.
/// Réglages fournisseur retirés car aucun calcul ne les lisait. Un `defaults.json`
/// installé par une version antérieure les contient encore : ils sont ignorés à la
/// lecture au lieu d'empêcher le démarrage.
const RETIRED_PROVIDER_DEFAULTS: [(&str, &str); 4] = [
    ("request_accounting", "multimodal_accounting"),
    ("output_estimation", "map_overlap_percent"),
    ("token_budget", "map_overlap_divisor"),
    ("token_budget", "output_escalation_multiplier"),
];

fn strip_retired_provider_defaults(value: &mut serde_json::Value) {
    for (section, budget_name) in [("ai", "token_budget"), ("llm", "digest_budget")] {
        let Some(block) = value.get_mut(section).and_then(serde_json::Value::as_object_mut) else {
            continue;
        };
        for (group, key) in RETIRED_PROVIDER_DEFAULTS {
            let group = if group == "token_budget" { budget_name } else { group };
            if let Some(fields) = block.get_mut(group).and_then(serde_json::Value::as_object_mut) {
                fields.remove(key);
            }
        }
    }
}

fn migrate_legacy_llm_defaults(value: &mut serde_json::Value) -> Result<(), DefaultsError> {
    let Some(root) = value.as_object_mut() else {
        return Err(DefaultsError::Invalid(
            "la racine des valeurs par défaut doit être un objet JSON".to_owned(),
        ));
    };
    if root.contains_key("ai") {
        return Ok(());
    }

    let legacy = root.get("llm").ok_or_else(|| {
        DefaultsError::Invalid(
            "les valeurs par défaut historiques doivent déclarer le bloc `llm`".to_owned(),
        )
    })?;
    let mut migrated = legacy.as_object().cloned().ok_or_else(|| {
        DefaultsError::Invalid("le bloc historique `llm` doit être un objet JSON".to_owned())
    })?;
    let token_budget = migrated.remove("digest_budget").ok_or_else(|| {
        DefaultsError::Invalid(
            "le bloc historique `llm` ne contient pas `digest_budget`".to_owned(),
        )
    })?;
    migrated.insert("token_budget".to_owned(), token_budget);
    root.insert("ai".to_owned(), serde_json::Value::Object(migrated));
    Ok(())
}

impl DefaultsFile {
    /// Parse un JSON et valide l'ensemble des valeurs avant de le rendre accessible.
    pub fn parse(source: &str) -> Result<Self, DefaultsError> {
        let mut value: serde_json::Value = serde_json::from_str(source)
            .map_err(|error| DefaultsError::Invalid(error.to_string()))?;
        strip_retired_provider_defaults(&mut value);
        migrate_legacy_llm_defaults(&mut value)?;
        let defaults: Self = serde_json::from_value(value)
            .map_err(|error| DefaultsError::Invalid(error.to_string()))?;
        defaults.validate()?;
        Ok(defaults)
    }

    /// Vérifie la version, les types et les bornes sûres du fichier livré.
    pub fn validate(&self) -> Result<(), DefaultsError> {
        let invalid = |message: &str| DefaultsError::Invalid(message.to_owned());
        if self.schema_version != CURRENT_SCHEMA_VERSION {
            return Err(invalid(&format!(
                "schema_version {} non pris en charge (attendu {})",
                self.schema_version, CURRENT_SCHEMA_VERSION
            )));
        }
        if self.app.timezone.parse::<chrono_tz::Tz>().is_err() {
            return Err(invalid("app.timezone doit être un identifiant IANA valide"));
        }
        if !(1..=100).contains(&self.cli.search_limit)
            || !(1..=100).contains(&self.cli.history_log_limit)
            || !(1..=100).contains(&self.cli.jobs_list_limit)
            || !(1..=100).contains(&self.cli.digest_runs_limit)
            || !(1..=100).contains(&self.cli.quiz_sessions_limit)
            || !(1..=500).contains(&self.cli.question_list_limit)
            || !(1..=100).contains(&self.cli.review_history_limit)
        {
            return Err(invalid("une limite CLI par défaut est hors de sa plage autorisée"));
        }
        if !matches!(
            self.cli.audio_enhancement.as_str(),
            "minimal" | "passthrough" | "speech" | "lecture_room" | "broadcast"
        ) || !matches!(self.cli.pdf_build_format.as_str(), "pdf" | "typst")
            || !matches!(
                self.cli.pdf_build_profile.as_str(),
                "essential" | "understanding" | "practice" | "exam" | "complete"
            )
            || !matches!(self.cli.pdf_detail_level.as_str(), "compact" | "standard" | "detailed")
            || !matches!(self.cli.transcript_format.as_str(), "text" | "srt" | "vtt" | "json")
            || self.cli.quiz_mode != "deterministic"
        {
            return Err(invalid("une valeur enum par défaut de la CLI est inconnue"));
        }
        if !(1..=100).contains(&self.quiz.count) || self.quiz.repeat_after_days > 365 {
            return Err(invalid("quiz.count ou quiz.repeat_after_days est hors limites"));
        }
        if !valid_program_name(&self.audio.ffmpeg_program)
            || !valid_program_name(&self.audio.ffprobe_program)
            || !(1..=300).contains(&self.audio.probe_timeout_seconds)
            || !(1..=86_400).contains(&self.audio.normalization_timeout_seconds)
            || !(8_000..=192_000).contains(&self.audio.normalization.sample_rate_hz)
            || !(1..=8).contains(&self.audio.normalization.channels)
            || !matches!(
                self.audio.normalization.enhancement.as_str(),
                "minimal" | "passthrough" | "speech" | "lecture_room" | "broadcast"
            )
        {
            return Err(invalid("audio.normalization contient une valeur hors limites"));
        }
        if !valid_program_name(&self.transcription.program)
            || !(1..=64).contains(&self.transcription.threads)
            || !(1..=86_400).contains(&self.transcription.timeout_seconds)
            || !(self.transcription.language == "auto"
                || (2..=3).contains(&self.transcription.language.len())
                    && self.transcription.language.bytes().all(|byte| byte.is_ascii_alphabetic()))
        {
            return Err(invalid("transcription.language ou transcription.threads est invalide"));
        }
        if self.document_extraction.ocr_languages.trim().is_empty()
            || self.document_extraction.ocr_languages.len() > 128
            || !self
                .document_extraction
                .ocr_languages
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'_' | b'-'))
        {
            return Err(invalid("document_extraction.ocr_languages est invalide"));
        }
        if !(1..=1_440).contains(&self.web_quiz.ttl_minutes)
            || !(60..=3_600).contains(&self.web_quiz.device_upload_ttl_seconds)
        {
            return Err(invalid("web_quiz contient une durée hors limites"));
        }
        if !(1..=10).contains(&self.processing.max_job_attempts) {
            return Err(invalid("processing.max_job_attempts doit être compris entre 1 et 10"));
        }
        self.validate_ai()?;
        self.validate_llm()?;
        self.validate_pdf_theme()?;
        for key in [
            "digest.detail_level",
            "question_generation.max_questions",
            "quiz.count",
            "quiz.repeat_after_days",
        ] {
            if !self.user_defaults.contains_key(key) {
                return Err(invalid(&format!("user_defaults doit contenir `{key}`")));
            }
        }
        let detail =
            self.user_defaults.get("digest.detail_level").map(String::as_str).unwrap_or_default();
        if !matches!(detail, "concise" | "standard" | "detailed") {
            return Err(invalid("user_defaults.digest.detail_level est invalide"));
        }
        // Clé facultative : un fichier installé antérieur ne la contient pas (désactivé).
        if !matches!(
            self.user_defaults.get("digest.enrichment").map(String::as_str),
            None | Some("true" | "false")
        ) {
            return Err(invalid("user_defaults.digest.enrichment doit valoir true ou false"));
        }
        let max_questions = self
            .user_defaults
            .get("question_generation.max_questions")
            .and_then(|value| value.parse::<usize>().ok());
        if !max_questions.is_some_and(|value| (1..=500).contains(&value)) {
            return Err(invalid("user_defaults.question_generation.max_questions est invalide"));
        }
        let quiz_count =
            self.user_defaults.get("quiz.count").and_then(|value| value.parse::<usize>().ok());
        let repeat_days = self
            .user_defaults
            .get("quiz.repeat_after_days")
            .and_then(|value| value.parse::<u32>().ok());
        if quiz_count != Some(self.quiz.count) || repeat_days != Some(self.quiz.repeat_after_days) {
            return Err(invalid(
                "user_defaults.quiz.* doit correspondre aux valeurs quiz.* typées",
            ));
        }
        Ok(())
    }

    fn validate_ai(&self) -> Result<(), DefaultsError> {
        let ai = &self.ai;
        if !(1..=600).contains(&ai.generation.timeout_seconds)
            || !ai.generation.temperature.is_finite()
            || !(0.0..=2.0).contains(&ai.generation.temperature)
        {
            return Err(DefaultsError::Invalid(
                "ai.generation contient une valeur hors limites".to_owned(),
            ));
        }

        let runtime = &ai.runtime;
        if runtime.max_requests_per_minute.is_some_and(|value| !(1..=10_000).contains(&value))
            || runtime
                .max_tokens_per_minute
                .is_some_and(|value| !(1..=1_000_000_000).contains(&value))
            || runtime.max_requests_per_day.is_some_and(|value| !(1..=100_000_000).contains(&value))
            || runtime
                .max_tokens_per_day
                .is_some_and(|value| !(1..=1_000_000_000_000).contains(&value))
            || runtime.max_quota_wait_seconds.is_some_and(|value| !(1..=604_800).contains(&value))
            || !(1..=128).contains(&runtime.max_concurrent_requests)
            || !(1..=3_600).contains(&runtime.cooldown_base_seconds)
            || runtime.cooldown_max_seconds < runtime.cooldown_base_seconds
            || runtime.cooldown_max_seconds > 86_400
        {
            return Err(DefaultsError::Invalid(
                "ai.runtime contient une valeur hors limites".to_owned(),
            ));
        }

        let tokenizer = &ai.tokenizer;
        if !matches!(
            tokenizer.backend.as_str(),
            "provider_estimate"
                | "provider-estimate"
                | "tiktoken"
                | "hugging_face"
                | "hugging-face"
                | "sentence_piece"
                | "sentencepiece"
                | "provider_reported"
                | "provider-reported"
        ) || !matches!(
            tokenizer.counting_scope.as_str(),
            "text_only"
                | "text-only"
                | "chat_messages"
                | "chat-messages"
                | "chat_messages_and_tools"
                | "chat-messages-and-tools"
                | "provider_specific"
                | "provider-specific"
        ) || tokenizer.uncertainty_percent > 100
        {
            return Err(DefaultsError::Invalid(
                "ai.tokenizer contient une valeur inconnue ou hors limites".to_owned(),
            ));
        }
        for (name, value) in [
            ("encoding", tokenizer.encoding.as_deref()),
            ("tokenizer_file", tokenizer.tokenizer_file.as_deref()),
            ("revision", tokenizer.revision.as_deref()),
        ] {
            if value.is_some_and(|value| {
                value.trim().is_empty()
                    || value.len() > 4_096
                    || value.chars().any(char::is_control)
            }) {
                return Err(DefaultsError::Invalid(format!("ai.tokenizer.{name} est invalide")));
            }
        }
        if tokenizer.sha256.as_deref().is_some_and(|hash| {
            hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        }) {
            return Err(DefaultsError::Invalid(
                "ai.tokenizer.sha256 doit contenir 64 caractères hexadécimaux".to_owned(),
            ));
        }
        if tokenizer.backend == "tiktoken"
            && !matches!(
                tokenizer.encoding.as_deref(),
                Some("cl100k_base" | "p50k_base" | "p50k_edit" | "r50k_base" | "o200k_base")
            )
        {
            return Err(DefaultsError::Invalid(
                "ai.tokenizer.encoding doit désigner un encodage tiktoken pris en charge"
                    .to_owned(),
            ));
        }
        if matches!(
            tokenizer.backend.as_str(),
            "hugging_face" | "hugging-face" | "sentence_piece" | "sentencepiece"
        ) && (tokenizer.tokenizer_file.as_deref().is_none_or(str::is_empty)
            || tokenizer.sha256.as_deref().is_none_or(|hash| {
                hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            }))
        {
            return Err(DefaultsError::Invalid(
                "ai.tokenizer exige tokenizer_file et une empreinte SHA-256 valide pour ce backend"
                    .to_owned(),
            ));
        }

        let estimation = &ai.output_estimation;
        if [
            estimation.single_shot_output_percent,
            estimation.map_output_percent,
            estimation.reduce_output_percent,
            estimation.expected_output_percent_of_input,
            estimation.reduce_group_shrink_percent,
        ]
        .into_iter()
        .any(|value| value > 100)
            || estimation.output_escalation_multiplier <= 1
        {
            return Err(DefaultsError::Invalid(
                "ai.output_estimation contient une valeur hors limites".to_owned(),
            ));
        }

        if ai.model_contract.schema_version != 1
            || !matches!(
                ai.model_contract.context_accounting.as_str(),
                "shared_window"
                    | "shared-window"
                    | "separate_input_output"
                    | "separate-input-output"
            )
            || !(1..=100).contains(&ai.model_contract.context_utilization_percent)
            || !(1..=100).contains(&ai.model_contract.output_utilization_percent)
            || ai.model_contract.max_estimation_error_percent > 100
            || ((matches!(tokenizer.backend.as_str(), "provider_estimate" | "provider-estimate")
                || tokenizer.allow_estimator_fallback)
                && tokenizer.uncertainty_percent > ai.model_contract.max_estimation_error_percent)
        {
            return Err(DefaultsError::Invalid(
                "ai.model_contract contient une valeur hors limites ou incompatible avec l'incertitude du tokenizer".to_owned(),
            ));
        }

        let budget = &ai.token_budget;
        let divisors = [
            budget.context_overhead_divisor,
            budget.single_shot_input_context_divisor,
            budget.single_shot_output_capacity_divisor,
            budget.single_shot_output_compression_divisor,
            budget.map_input_context_divisor,
            budget.map_output_capacity_divisor,
            budget.reduce_input_context_divisor,
            budget.reduce_output_capacity_divisor,
            budget.reduce_fan_in_multiplier,
            budget.reduce_fan_in_divisor,
            budget.tokens_per_byte_numerator,
            budget.tokens_per_byte_denominator,
        ];
        if divisors.contains(&0) {
            return Err(DefaultsError::Invalid(
                "ai.token_budget exige des ratios strictement positifs".to_owned(),
            ));
        }

        let retry = &ai.retry;
        if retry.max_attempts == 0
            || retry.base_delay_ms == 0
            || retry.base_delay_ms > retry.max_delay_ms
            || retry.max_retry_after_seconds > 86_400
            || retry.jitter_percent > 50
        {
            return Err(DefaultsError::Invalid(
                "ai.retry contient une valeur hors limites".to_owned(),
            ));
        }

        for (name, value) in [
            ("anthropic", &ai.base_urls.anthropic),
            ("gemini", &ai.base_urls.gemini),
            ("openai", &ai.base_urls.openai),
            ("openai_compatible", &ai.base_urls.openai_compatible),
            ("ollama", &ai.base_urls.ollama),
            ("llama_cpp", &ai.base_urls.llama_cpp),
        ] {
            if !(value.starts_with("http://") || value.starts_with("https://"))
                || value.chars().any(char::is_control)
            {
                return Err(DefaultsError::Invalid(format!("ai.base_urls.{name} est invalide")));
            }
        }
        Ok(())
    }

    fn validate_llm(&self) -> Result<(), DefaultsError> {
        let llm = &self.llm;
        if !(1..=600).contains(&llm.generation.timeout_seconds)
            || !llm.generation.temperature.is_finite()
            || !(0.0..=2.0).contains(&llm.generation.temperature)
        {
            return Err(DefaultsError::Invalid(
                "llm.generation contient une valeur hors limites".to_owned(),
            ));
        }
        let runtime = &llm.runtime;
        if runtime.max_requests_per_minute.is_some_and(|value| !(1..=10_000).contains(&value))
            || runtime
                .max_tokens_per_minute
                .is_some_and(|value| !(1..=1_000_000_000).contains(&value))
            || !(1..=128).contains(&runtime.max_concurrent_requests)
            || !(1..=3_600).contains(&runtime.cooldown_base_seconds)
            || runtime.cooldown_max_seconds < runtime.cooldown_base_seconds
            || runtime.cooldown_max_seconds > 86_400
        {
            return Err(DefaultsError::Invalid(
                "llm.runtime contient une valeur hors limites".to_owned(),
            ));
        }
        let tokenizer = &llm.tokenizer;
        if !matches!(
            tokenizer.backend.as_str(),
            "provider_estimate"
                | "tiktoken"
                | "hugging_face"
                | "sentence_piece"
                | "provider_reported"
        ) || !matches!(
            tokenizer.counting_scope.as_str(),
            "text_only"
                | "text-only"
                | "chat_messages"
                | "chat-messages"
                | "chat_messages_and_tools"
                | "chat-messages-and-tools"
                | "provider_specific"
                | "provider-specific"
        ) || tokenizer.uncertainty_percent > 100
        {
            return Err(DefaultsError::Invalid(
                "llm.tokenizer contient une valeur inconnue ou hors limites".to_owned(),
            ));
        }
        if llm.model_contract.schema_version != 1
            || !matches!(
                llm.model_contract.context_accounting.as_str(),
                "shared_window"
                    | "shared-window"
                    | "separate_input_output"
                    | "separate-input-output"
            )
            || !(1..=100).contains(&llm.model_contract.context_utilization_percent)
            || !(1..=100).contains(&llm.model_contract.output_utilization_percent)
            || llm.model_contract.max_estimation_error_percent > 100
        {
            return Err(DefaultsError::Invalid(
                "llm.model_contract contient une valeur hors limites".to_owned(),
            ));
        }
        let estimation = &llm.output_estimation;
        if [
            estimation.single_shot_output_percent,
            estimation.map_output_percent,
            estimation.reduce_output_percent,
            estimation.expected_output_percent_of_input,
            estimation.reduce_group_shrink_percent,
        ]
        .into_iter()
        .any(|value| value > 100)
            || estimation.output_escalation_multiplier <= 1
        {
            return Err(DefaultsError::Invalid(
                "llm.output_estimation contient une valeur hors limites".to_owned(),
            ));
        }
        if llm.tokenizer.uncertainty_percent > llm.model_contract.max_estimation_error_percent {
            return Err(DefaultsError::Invalid("llm.tokenizer.uncertainty_percent dépasse llm.model_contract.max_estimation_error_percent".to_owned()));
        }
        let digest = &llm.digest_budget;
        let digest_divisors = [
            digest.context_overhead_divisor,
            digest.single_shot_input_context_divisor,
            digest.single_shot_output_capacity_divisor,
            digest.single_shot_output_compression_divisor,
            digest.map_input_context_divisor,
            digest.map_output_capacity_divisor,
            digest.reduce_input_context_divisor,
            digest.reduce_output_capacity_divisor,
            digest.reduce_fan_in_multiplier,
            digest.reduce_fan_in_divisor,
            digest.tokens_per_byte_numerator,
            digest.tokens_per_byte_denominator,
        ];
        if digest_divisors.contains(&0) {
            return Err(DefaultsError::Invalid(
                "llm.digest_budget exige des ratios strictement positifs".to_owned(),
            ));
        }
        let retry = &llm.retry;
        if !(1..=10).contains(&retry.max_attempts)
            || retry.base_delay_ms == 0
            || retry.base_delay_ms > retry.max_delay_ms
            || retry.max_delay_ms > 60_000
            || retry.max_retry_after_seconds > 3_600
            || retry.jitter_percent > 50
        {
            return Err(DefaultsError::Invalid(
                "llm.retry contient une valeur hors limites".to_owned(),
            ));
        }
        for (name, value) in [
            ("anthropic", &llm.base_urls.anthropic),
            ("gemini", &llm.base_urls.gemini),
            ("openai", &llm.base_urls.openai),
            ("openai_compatible", &llm.base_urls.openai_compatible),
            ("ollama", &llm.base_urls.ollama),
            ("llama_cpp", &llm.base_urls.llama_cpp),
        ] {
            if !(value.starts_with("http://") || value.starts_with("https://"))
                || value.chars().any(char::is_control)
            {
                return Err(DefaultsError::Invalid(format!("llm.base_urls.{name} est invalide")));
            }
        }
        Ok(())
    }

    fn validate_pdf_theme(&self) -> Result<(), DefaultsError> {
        let theme = &self.pdf.theme;
        if theme.name.is_empty()
            || theme.version != 1
            || !matches!(theme.page.size.as_str(), "a4" | "a5" | "letter")
            || !matches!(theme.page.orientation.as_str(), "portrait" | "landscape")
            || !matches!(
                theme.element_defaults.layout.as_str(),
                "auto" | "card" | "formula_block" | "code_block"
            )
            || !(1..=4).contains(&theme.element_defaults.columns)
            || theme.element_defaults.spacing.trim().is_empty()
            || !theme.typography.line_spacing.is_finite()
            || !(1.0..=3.0).contains(&theme.typography.line_spacing)
        {
            return Err(DefaultsError::Invalid(
                "pdf.theme contient une valeur invalide".to_owned(),
            ));
        }
        for (field, color) in [
            ("text", &theme.colors.text),
            ("accent", &theme.colors.accent),
            ("border", &theme.colors.border),
            ("card", &theme.colors.card),
        ] {
            if color.len() != 7
                || !color.starts_with('#')
                || !color[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return Err(DefaultsError::Invalid(format!(
                    "pdf.theme.colors.{field} doit être au format #RRGGBB"
                )));
            }
        }
        Ok(())
    }
}

/// Initialise et valide les defaults avant de démarrer les commandes de l'application.
/// Renvoie le répertoire de configuration utilisateur commun aux commandes CLI et à l'application.
///
/// `XDG_CONFIG_HOME` est honoré sur toutes les plateformes où il est défini ; à défaut,
/// le chemin natif de `ProjectDirs` est utilisé. Le répertoire n'est pas créé par cette fonction.
pub fn user_config_directory() -> Result<PathBuf, DefaultsError> {
    if let Some(value) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        let root = PathBuf::from(value);
        if !root.is_absolute() {
            return Err(DefaultsError::Invalid(
                "XDG_CONFIG_HOME doit être un chemin absolu".to_owned(),
            ));
        }
        return Ok(root.join("nemo"));
    }
    ProjectDirs::from("org", "Nemo", "Nemo")
        .map(|directories| directories.config_dir().to_path_buf())
        .ok_or_else(|| {
            DefaultsError::Invalid(
                "impossible de déterminer le répertoire de configuration utilisateur".to_owned(),
            )
        })
}

/// Renvoie le répertoire de données utilisateur de Nemo.
///
/// `XDG_DATA_HOME` est honoré lorsqu'il est défini et absolu ; à défaut, le
/// répertoire natif fourni par `ProjectDirs` est utilisé. Les ressources gérées,
/// les defaults installés et les autres données applicatives partagent cette racine.
pub fn user_data_directory() -> Result<PathBuf, DefaultsError> {
    if let Some(value) = std::env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty()) {
        let root = PathBuf::from(value);
        if !root.is_absolute() {
            return Err(DefaultsError::Invalid(
                "XDG_DATA_HOME doit être un chemin absolu".to_owned(),
            ));
        }
        return Ok(root.join("nemo"));
    }
    #[cfg(target_os = "linux")]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| {
            DefaultsError::Invalid(
                "HOME doit être défini pour déterminer les données Nemo".to_owned(),
            )
        })?;
        if !home.is_absolute() {
            Err(DefaultsError::Invalid("HOME doit être un chemin absolu".to_owned()))
        } else {
            Ok(home.join(".local").join("share").join("nemo"))
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        ProjectDirs::from("org", "Nemo", "Nemo")
            .map(|directories| directories.data_dir().to_path_buf())
            .ok_or_else(|| {
                DefaultsError::Invalid(
                    "impossible de déterminer le répertoire de données utilisateur".to_owned(),
                )
            })
    }
}

/// Renvoie la racine du magasin de ressources externes gérées par Nemo
/// (exécutables téléchargés ou compilés, modèles), sous les données utilisateur.
///
/// Sous Windows, ces fichiers volumineux et propres à la machine vont dans les
/// données locales (`%LOCALAPPDATA%`), jamais dans le profil itinérant
/// synchronisé entre machines. `XDG_DATA_HOME` reste prioritaire partout.
pub fn user_resources_directory() -> Result<PathBuf, DefaultsError> {
    #[cfg(windows)]
    {
        if std::env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty()).is_none() {
            return ProjectDirs::from("org", "Nemo", "Nemo")
                .map(|directories| directories.data_local_dir().join("resources"))
                .ok_or_else(|| {
                    DefaultsError::Invalid(
                        "impossible de déterminer le répertoire de données locales".to_owned(),
                    )
                });
        }
    }
    Ok(user_data_directory()?.join("resources"))
}

/// Renvoie le répertoire de cache utilisateur de Nemo.
pub fn user_cache_directory() -> Result<PathBuf, DefaultsError> {
    if let Some(value) = std::env::var_os("XDG_CACHE_HOME").filter(|value| !value.is_empty()) {
        let root = PathBuf::from(value);
        if !root.is_absolute() {
            return Err(DefaultsError::Invalid(
                "XDG_CACHE_HOME doit être un chemin absolu".to_owned(),
            ));
        }
        return Ok(root.join("nemo"));
    }
    ProjectDirs::from("org", "Nemo", "Nemo")
        .map(|directories| directories.cache_dir().to_path_buf())
        .ok_or_else(|| {
            DefaultsError::Invalid(
                "impossible de déterminer le répertoire de cache utilisateur".to_owned(),
            )
        })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct UserDefaultsFile {
    schema_version: u32,
    #[serde(default)]
    values: BTreeMap<String, String>,
}

/// Charge les surcharges non secrètes du fichier `defaults.toml`.
///
/// La configuration est lue sans dépendance au crate CLI afin que l'application puisse
/// résoudre le même moteur/modèle/set que `nemo config defaults`. Les clés autres que
/// `asr.*` sont conservées mais ignorées par `AsrPreferences`.
pub fn load_user_default_overrides() -> Result<BTreeMap<String, String>, DefaultsError> {
    let path = user_config_directory()?.join("defaults.toml");
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(BTreeMap::new());
        }
        Err(source) => return Err(DefaultsError::Read { path, source }),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(DefaultsError::Invalid(format!(
            "les defaults utilisateur doivent être un fichier régulier non symbolique : {}",
            path.display()
        )));
    }
    if metadata.len() > MAX_DEFAULTS_BYTES {
        return Err(DefaultsError::Invalid(format!(
            "le fichier defaults utilisateur dépasse {MAX_DEFAULTS_BYTES} octets"
        )));
    }
    let raw = fs::read_to_string(&path)
        .map_err(|source| DefaultsError::Read { path: path.clone(), source })?;
    let parsed: UserDefaultsFile = toml::from_str(&raw).map_err(|error| {
        DefaultsError::Invalid(format!(
            "analyse des defaults utilisateur {} : {error}",
            path.display()
        ))
    })?;
    if parsed.schema_version != 2 {
        return Err(DefaultsError::Invalid(format!(
            "version des defaults utilisateur {} non prise en charge (attendue 2) ; relance Nemo pour appliquer la migration ASR si ce fichier provient d’une ancienne version",
            parsed.schema_version
        )));
    }
    if parsed.values.len() > 256
        || parsed.values.iter().any(|(key, value)| {
            key.trim().is_empty()
                || key.len() > 128
                || value.trim().is_empty()
                || value.len() > 2_048
                || value.chars().any(char::is_control)
        })
    {
        return Err(DefaultsError::Invalid(
            "les valeurs des defaults utilisateur sont vides, trop longues ou invalides".to_owned(),
        ));
    }
    Ok(parsed.values)
}

/// L'analyse et les éventuelles lectures disque ne se produisent qu'une seule fois.
pub fn initialize() -> Result<&'static DefaultsFile, DefaultsError> {
    let result = DEFAULTS.get_or_init(load_defaults);
    match result {
        Ok(defaults) => Ok(defaults),
        Err(message) => Err(DefaultsError::Invalid(message.clone())),
    }
}

/// Accès partagé à la même instance immuable dans tous les crates.
///
/// Les exécutables doivent appeler [`initialize`] au démarrage pour transformer
/// une erreur de configuration en message explicite plutôt qu'en panic.
#[must_use]
pub fn defaults() -> &'static DefaultsFile {
    match initialize() {
        Ok(defaults) => defaults,
        Err(error) => panic!("{error}"),
    }
}

/// Analyse un fichier externe, utile pour les commandes de diagnostic et les tests.
pub fn load_from_path(path: &Path) -> Result<DefaultsFile, DefaultsError> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|source| DefaultsError::Read { path: path.to_path_buf(), source })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(DefaultsError::Invalid(format!(
            "le fichier doit être régulier et non symbolique : {}",
            path.display()
        )));
    }
    if metadata.len() > MAX_DEFAULTS_BYTES {
        return Err(DefaultsError::Invalid(format!(
            "le fichier dépasse {MAX_DEFAULTS_BYTES} octets"
        )));
    }
    let raw = fs::read_to_string(path)
        .map_err(|source| DefaultsError::Read { path: path.to_path_buf(), source })?;
    DefaultsFile::parse(&raw)
}

fn merge_embedded_user_defaults(installed: &mut DefaultsFile) -> Result<(), String> {
    let embedded = DefaultsFile::parse(EMBEDDED_DEFAULTS).map_err(|error| error.to_string())?;
    for (key, value) in embedded.user_defaults {
        installed.user_defaults.entry(key).or_insert(value);
    }
    installed.validate().map_err(|error| error.to_string())
}

fn load_defaults() -> Result<DefaultsFile, String> {
    if let Some(path) = std::env::var_os("NEMO_DEFAULTS_PATH") {
        let mut installed = load_from_path(Path::new(&path)).map_err(|error| error.to_string())?;
        merge_embedded_user_defaults(&mut installed)?;
        return Ok(installed);
    }
    if let Some(project_dirs) = ProjectDirs::from("org", "Nemo", "Nemo") {
        let installed_path = project_dirs.data_dir().join("defaults.json");
        match fs::symlink_metadata(&installed_path) {
            Ok(_) => {
                let mut installed =
                    load_from_path(&installed_path).map_err(|error| error.to_string())?;
                merge_embedded_user_defaults(&mut installed)?;
                return Ok(installed);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!("inspection de {} : {error}", installed_path.display()));
            }
        }
    }
    DefaultsFile::parse(EMBEDDED_DEFAULTS).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_defaults_parse_and_validate() {
        let defaults =
            DefaultsFile::parse(EMBEDDED_DEFAULTS).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(defaults.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(defaults.app.timezone, "Africa/Porto-Novo");
    }

    #[test]
    fn retired_provider_settings_from_an_installed_file_are_ignored()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut value: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)?;
        let ai = value.get_mut("ai").and_then(serde_json::Value::as_object_mut).ok_or("ai")?;
        let insert = |block: &mut serde_json::Map<String, serde_json::Value>,
                      group: &str,
                      key: &str,
                      retired: serde_json::Value|
         -> Result<(), Box<dyn std::error::Error>> {
            block
                .get_mut(group)
                .and_then(serde_json::Value::as_object_mut)
                .ok_or("groupe absent")?
                .insert(key.to_owned(), retired);
            Ok(())
        };
        insert(ai, "request_accounting", "multimodal_accounting", "unsupported".into())?;
        insert(ai, "output_estimation", "map_overlap_percent", 3.into())?;
        insert(ai, "token_budget", "map_overlap_divisor", 16.into())?;
        insert(ai, "token_budget", "output_escalation_multiplier", 2.into())?;
        let budget = ai
            .get_mut("token_budget")
            .and_then(serde_json::Value::as_object_mut)
            .ok_or("token_budget")?;
        let multiplier = budget.remove("reduce_fan_in_multiplier").ok_or("multiplicateur")?;
        budget.insert("reduce_output_group_balance_divisor".to_owned(), multiplier);

        let defaults = DefaultsFile::parse(&serde_json::to_string(&value)?)?;
        assert_eq!(defaults.ai.token_budget.reduce_fan_in_multiplier, 2);
        Ok(())
    }

    #[test]
    fn ai_defaults_are_available_and_legacy_defaults_remain_readable() {
        let defaults = DefaultsFile::parse(EMBEDDED_DEFAULTS)
            .unwrap_or_else(|error| panic!("defaults IA invalides : {error}"));
        assert_eq!(defaults.ai.generation.timeout_seconds, 120);
        assert_eq!(defaults.ai.token_budget.map_input_context_divisor, 32);

        let mut legacy: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)
            .unwrap_or_else(|error| panic!("JSON historique invalide : {error}"));
        let root = legacy.as_object_mut().unwrap_or_else(|| panic!("racine JSON invalide"));
        root.remove("ai");
        legacy["llm"]["generation"]["timeout_seconds"] = serde_json::json!(245);
        legacy["llm"]["generation"]["temperature"] = serde_json::json!(0.75);
        legacy["llm"]["base_urls"]["ollama"] = serde_json::json!("http://127.0.0.1:11435");
        legacy["llm"]["runtime"]["max_requests_per_minute"] = serde_json::json!(73);
        legacy["llm"]["runtime"]["max_concurrent_requests"] = serde_json::json!(4);
        legacy["llm"]["tokenizer"]["backend"] = serde_json::json!("tiktoken");
        legacy["llm"]["tokenizer"]["encoding"] = serde_json::json!("cl100k_base");
        legacy["llm"]["request_accounting"]["fixed_overhead_tokens"] = serde_json::json!(12);
        legacy["llm"]["output_estimation"]["map_output_percent"] = serde_json::json!(31);
        legacy["llm"]["model_contract"]["context_utilization_percent"] = serde_json::json!(72);
        legacy["llm"]["model_contract"]["max_estimation_error_percent"] = serde_json::json!(25);
        legacy["llm"]["digest_budget"]["map_input_context_divisor"] = serde_json::json!(19);
        legacy["llm"]["retry"]["max_attempts"] = serde_json::json!(8);
        legacy["llm"]["retry"]["base_delay_ms"] = serde_json::json!(700);

        let old_defaults = DefaultsFile::parse(&legacy.to_string())
            .unwrap_or_else(|error| panic!("anciens defaults non migrables : {error}"));
        assert_eq!(old_defaults.ai.generation.timeout_seconds, 245);
        assert!((old_defaults.ai.generation.temperature - 0.75).abs() < f32::EPSILON);
        assert_eq!(old_defaults.ai.base_urls.ollama, "http://127.0.0.1:11435");
        assert_eq!(old_defaults.ai.runtime.max_requests_per_minute, Some(73));
        assert_eq!(old_defaults.ai.runtime.max_concurrent_requests, 4);
        assert_eq!(old_defaults.ai.tokenizer.backend, "tiktoken");
        assert_eq!(old_defaults.ai.tokenizer.encoding.as_deref(), Some("cl100k_base"));
        assert_eq!(old_defaults.ai.request_accounting.fixed_overhead_tokens, 12);
        assert_eq!(old_defaults.ai.output_estimation.map_output_percent, 31);
        assert_eq!(old_defaults.ai.model_contract.context_utilization_percent, 72);
        assert_eq!(old_defaults.ai.token_budget.map_input_context_divisor, 19);
        assert_eq!(old_defaults.ai.retry.max_attempts, 8);
        assert_eq!(old_defaults.ai.retry.base_delay_ms, 700);
    }

    #[test]
    fn explicit_ai_defaults_are_not_overwritten_by_legacy_llm_values()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut value: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)?;
        value["llm"]["generation"]["timeout_seconds"] = serde_json::json!(240);
        value["ai"]["generation"]["timeout_seconds"] = serde_json::json!(90);

        let defaults = DefaultsFile::parse(&value.to_string())?;
        assert_eq!(defaults.ai.generation.timeout_seconds, 90);
        assert_eq!(defaults.llm.generation.timeout_seconds, 240);
        Ok(())
    }

    #[test]
    fn invalid_ai_runtime_defaults_are_rejected() -> Result<(), Box<dyn std::error::Error>> {
        let mut value: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)?;
        value["ai"]["runtime"]["max_concurrent_requests"] = serde_json::json!(0);
        assert!(DefaultsFile::parse(&value.to_string()).is_err());
        Ok(())
    }

    #[test]
    fn ai_retry_defaults_do_not_have_the_legacy_ten_attempt_ceiling()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut value: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)?;
        value["ai"]["retry"]["max_attempts"] = serde_json::json!(11);
        assert!(DefaultsFile::parse(&value.to_string()).is_ok());
        Ok(())
    }

    #[test]
    fn invalid_ai_token_budget_defaults_are_rejected() -> Result<(), Box<dyn std::error::Error>> {
        let mut value: serde_json::Value = serde_json::from_str(EMBEDDED_DEFAULTS)?;
        value["ai"]["token_budget"]["map_input_context_divisor"] = serde_json::json!(0);
        assert!(DefaultsFile::parse(&value.to_string()).is_err());
        Ok(())
    }

    #[test]
    fn initialization_reuses_one_immutable_instance() {
        let first = initialize().unwrap_or_else(|error| panic!("defaults invalides : {error}"));
        let second = defaults();
        assert!(std::ptr::eq(first, second));
    }

    #[test]
    fn invalid_default_limits_are_rejected() {
        let invalid = EMBEDDED_DEFAULTS.replace("\"search_limit\": 20", "\"search_limit\": 0");
        assert!(DefaultsFile::parse(&invalid).is_err());
    }

    #[test]
    fn older_installed_defaults_receive_new_asr_keys_without_overwriting_existing_values()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut older_source = EMBEDDED_DEFAULTS.to_owned();
        for key in [
            "asr.default_engine",
            "asr.default_model",
            "asr.default_transcribe_set",
            "asr.language",
            "asr.timeout_seconds",
            "asr.whisper_cpp_program",
        ] {
            let line = older_source
                .lines()
                .find(|line| line.trim_start().starts_with(&format!("\"{key}\"")))
                .map(str::to_owned);
            if let Some(line) = line {
                older_source = older_source.replace(&format!("{line}\n"), "");
            }
        }
        older_source = older_source.replace(",\n  }", "\n  }");
        let mut older = DefaultsFile::parse(&older_source)?;
        older.user_defaults.insert("asr.default_model".to_owned(), "tiny".to_owned());
        merge_embedded_user_defaults(&mut older).map_err(std::io::Error::other)?;
        assert_eq!(
            older.user_defaults.get("asr.default_engine").map(String::as_str),
            Some("faster-whisper")
        );
        assert_eq!(older.user_defaults.get("asr.default_model").map(String::as_str), Some("tiny"));
        assert_eq!(
            older.user_defaults.get("asr.default_transcribe_set").map(String::as_str),
            Some("standard")
        );
        assert_eq!(
            older.user_defaults.get("asr.whisper_cpp_program").map(String::as_str),
            Some("whisper-cli")
        );
        Ok(())
    }
}
