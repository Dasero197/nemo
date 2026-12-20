//! Structures typées du fichier des valeurs par défaut et son erreur.

use std::{collections::BTreeMap, path::PathBuf};

use serde::Deserialize;
use thiserror::Error;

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
    /// Pages console où l'utilisateur crée une clé et consulte ses quotas.
    #[serde(default)]
    pub provider_pages: ProviderPagesDefaults,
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
            provider_pages: ProviderPagesDefaults::default(),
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

/// Pages console d'un fournisseur, citées telles quelles à l'utilisateur.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderPages {
    /// Création et gestion des clés API.
    pub api_keys: String,
    /// Consultation des quotas (RPM, TPM, RPD) du compte.
    pub rate_limits: String,
}

/// Pages console des fournisseurs qui en publient. Les services compatibles OpenAI
/// et les serveurs locaux n'en ont pas de commune.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderPagesDefaults {
    pub gemini: ProviderPages,
    pub anthropic: ProviderPages,
    pub openai: ProviderPages,
}

impl Default for ProviderPagesDefaults {
    fn default() -> Self {
        let pages = |api_keys: &str, rate_limits: &str| ProviderPages {
            api_keys: api_keys.to_owned(),
            rate_limits: rate_limits.to_owned(),
        };
        Self {
            gemini: pages(
                "https://aistudio.google.com/apikey",
                "https://aistudio.google.com/usage?tab=rate-limit",
            ),
            anthropic: pages(
                "https://platform.claude.com/settings/keys",
                "https://platform.claude.com/usage/limits",
            ),
            openai: pages(
                "https://platform.openai.com/api-keys",
                "https://platform.openai.com/settings/organization/limits",
            ),
        }
    }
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
