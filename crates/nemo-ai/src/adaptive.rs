use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::{
    ProviderContextAccounting, ProviderProfile, ProviderTokenCountingScope,
    ProviderTokenizerBackend, StructuredRequest,
};
use sentencepiece_rs::SentencePieceProcessor;
use tiktoken_rs::CoreBPE;
use tokenizers::Tokenizer;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenPrecision {
    Exact,
    Reported,
    Calibrated,
    Approximate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenCount {
    pub nominal: u64,
    pub upper_bound: u64,
    pub precision: TokenPrecision,
    pub backend: String,
    pub scope: String,
}

enum LocalTokenizerBackend {
    HuggingFace(Box<Tokenizer>),
    SentencePiece(Box<SentencePieceProcessor>),
    Tiktoken(Box<CoreBPE>),
}

pub struct LocalTokenizer {
    backends: HashMap<String, LocalTokenizerBackend>,
}

impl Default for LocalTokenizer {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalTokenizer {
    pub fn new() -> Self {
        Self { backends: HashMap::new() }
    }

    pub fn count_text(
        &mut self,
        profile: &ProviderProfile,
        text: &str,
    ) -> Result<TokenCount, String> {
        let tokenizer = &profile.model_contract.tokenizer;
        let (nominal, precision, backend) = match tokenizer.backend {
            ProviderTokenizerBackend::ProviderEstimate => (
                estimate_profile_ratio(profile, text)?,
                TokenPrecision::Approximate,
                "provider_estimate".to_owned(),
            ),
            ProviderTokenizerBackend::ProviderReported if tokenizer.allow_estimator_fallback => (
                estimate_profile_ratio(profile, text)?,
                TokenPrecision::Approximate,
                "provider_reported_fallback".to_owned(),
            ),
            ProviderTokenizerBackend::ProviderReported => {
                return Err(
                    "le mode `provider_reported` ne donne le décompte des jetons qu'après l'appel"
                        .to_owned(),
                );
            }
            ProviderTokenizerBackend::Tiktoken => {
                let encoding = tokenizer.encoding.as_deref().ok_or_else(|| {
                    "encodage du découpage en jetons (`tokenizer.encoding`) absent".to_owned()
                })?;
                let cache_key = format!("tiktoken:{encoding}");
                if !self.backends.contains_key(&cache_key) {
                    let backend = match encoding {
                        "cl100k_base" => LocalTokenizerBackend::Tiktoken(Box::new(
                            tiktoken_rs::cl100k_base().map_err(|error| error.to_string())?,
                        )),
                        "p50k_base" => LocalTokenizerBackend::Tiktoken(Box::new(
                            tiktoken_rs::p50k_base().map_err(|error| error.to_string())?,
                        )),
                        "p50k_edit" => LocalTokenizerBackend::Tiktoken(Box::new(
                            tiktoken_rs::p50k_edit().map_err(|error| error.to_string())?,
                        )),
                        "r50k_base" => LocalTokenizerBackend::Tiktoken(Box::new(
                            tiktoken_rs::r50k_base().map_err(|error| error.to_string())?,
                        )),
                        "o200k_base" => LocalTokenizerBackend::Tiktoken(Box::new(
                            tiktoken_rs::o200k_base().map_err(|error| error.to_string())?,
                        )),
                        _ => return Err(format!("encodage tiktoken local inconnu: `{encoding}`")),
                    };
                    self.backends.insert(cache_key.clone(), backend);
                }
                let Some(LocalTokenizerBackend::Tiktoken(bpe)) = self.backends.get(&cache_key)
                else {
                    return Err("moteur local tiktoken incohérent".to_owned());
                };
                (bpe.encode_ordinary(text).len() as u64, TokenPrecision::Exact, encoding.to_owned())
            }
            ProviderTokenizerBackend::HuggingFace | ProviderTokenizerBackend::SentencePiece => {
                let configured_file = tokenizer
                    .tokenizer_file
                    .as_deref()
                    .ok_or_else(|| "fichier de découpage en jetons absent".to_owned())?;
                let repair = |cause: String| format!("{cause} ; {}", tokenizer_repair_sentence());
                let resolved_file = resolve_tokenizer_file(configured_file).map_err(repair)?;
                let file = resolved_file.to_string_lossy().into_owned();
                let expected_hash = tokenizer.sha256.as_deref().ok_or_else(|| {
                    "empreinte SHA-256 du fichier de découpage en jetons absente".to_owned()
                })?;
                let backend_name = if tokenizer.backend == ProviderTokenizerBackend::HuggingFace {
                    "hugging_face"
                } else {
                    "sentencepiece"
                };
                let cache_key = format!("{backend_name}:{file}:{expected_hash}");
                if !self.backends.contains_key(&cache_key) {
                    // Les octets chargés sont exactement ceux dont l'empreinte est vérifiée.
                    let bytes = Self::verified_vocab(&file, expected_hash).map_err(repair)?;
                    let backend = if tokenizer.backend == ProviderTokenizerBackend::HuggingFace {
                        LocalTokenizerBackend::HuggingFace(Box::new(
                            Tokenizer::from_bytes(&bytes).map_err(|error| {
                                format!("chargement du fichier de découpage en jetons `{file}` impossible : {error}")
                            })?,
                        ))
                    } else {
                        LocalTokenizerBackend::SentencePiece(
                            Box::new(SentencePieceProcessor::from_serialized_model(&bytes).map_err(|error| {
                                format!("chargement du modèle SentencePiece `{file}` impossible: {error}")
                            })?),
                        )
                    };
                    self.backends.insert(cache_key.clone(), backend);
                }
                let nominal = match self.backends.get(&cache_key) {
                    Some(LocalTokenizerBackend::HuggingFace(tokenizer)) => tokenizer
                        .encode(text, false)
                        .map_err(|error| format!("tokenisation Hugging Face impossible: {error}"))?
                        .get_ids()
                        .len(),
                    Some(LocalTokenizerBackend::SentencePiece(processor)) => processor
                        .encode_to_ids(text)
                        .map_err(|error| {
                            format!("découpage en jetons SentencePiece impossible : {error}")
                        })?
                        .len(),
                    _ => return Err("moteur local de découpage en jetons incohérent".to_owned()),
                };
                (nominal as u64, TokenPrecision::Exact, backend_name.to_owned())
            }
        };
        let uncertainty = u64::from(tokenizer.uncertainty_percent);
        let upper_bound = if precision == TokenPrecision::Exact {
            nominal
        } else {
            nominal.saturating_add(nominal.saturating_mul(uncertainty) / 100)
        };
        Ok(TokenCount {
            nominal,
            upper_bound,
            precision,
            backend,
            scope: match tokenizer.counting_scope {
                ProviderTokenCountingScope::TextOnly => "text_only",
                ProviderTokenCountingScope::ChatMessages => "chat_messages",
                ProviderTokenCountingScope::ChatMessagesAndTools => "chat_messages_and_tools",
                ProviderTokenCountingScope::ProviderSpecific => "provider_specific",
            }
            .to_owned(),
        })
    }

    fn verified_vocab(file: &str, expected: &str) -> Result<Vec<u8>, String> {
        /// Un vocabulaire réel pèse quelques Mio ; la borne évite une lecture démesurée.
        const MAX_VOCAB_BYTES: u64 = 256 * 1024 * 1024;
        let unreadable = |error: std::io::Error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                format!("le fichier de découpage en jetons `{file}` n'existe pas")
            } else {
                format!(
                    "impossible de lire le fichier de découpage en jetons `{file}` : {}",
                    nemo_fs::io_cause(&error)
                )
            }
        };
        let size = fs::metadata(Path::new(file)).map_err(unreadable)?.len();
        if size > MAX_VOCAB_BYTES {
            return Err(format!("vocabulaire local `{file}` trop volumineux"));
        }
        let bytes = fs::read(Path::new(file)).map_err(unreadable)?;
        let hash = hex::encode(Sha256::digest(&bytes));
        if !hash.eq_ignore_ascii_case(expected) {
            return Err(format!(
                "l'empreinte SHA-256 de `{file}` ({hash}) ne correspond pas à celle qui est enregistrée"
            ));
        }
        Ok(bytes)
    }
}

/// Ce qui répare un fichier de découpage en jetons absent, illisible ou modifié.
fn tokenizer_repair_sentence() -> &'static str {
    "corrige-le avec `nemo config providers set-tokenizer <profil> --tokenizer-file <fichier> --sha256 <empreinte>`, ou reviens à l'estimation avec `nemo config providers set-tokenizer <profil> --backend provider-estimate`"
}

/// Vérifie, au moment de l'enregistrer, qu'un fichier de découpage en jetons local existe, se
/// lit et porte l'empreinte annoncée : un fichier introuvable ne doit pas attendre la
/// première opération IA pour se découvrir. Un chemin relatif se lit sous
/// `ai_config_directory`, comme au chargement de la configuration.
///
/// # Errors
/// Retourne la raison, en français, quand le fichier ne convient pas. Les autres moteurs de
/// découpage n'ont pas de fichier à vérifier.
pub fn check_local_tokenizer_file(
    tokenizer: &crate::ProviderTokenizerConfig,
    ai_config_directory: &Path,
) -> Result<(), String> {
    if !matches!(
        tokenizer.backend,
        ProviderTokenizerBackend::HuggingFace | ProviderTokenizerBackend::SentencePiece
    ) {
        return Ok(());
    }
    let (Some(file), Some(expected)) = (tokenizer.tokenizer_file.as_deref(), &tokenizer.sha256)
    else {
        return Ok(());
    };
    // Même base que le chargement de la configuration : le dossier de configuration IA.
    let path = Path::new(file);
    let resolved =
        if path.is_absolute() { path.to_path_buf() } else { ai_config_directory.join(path) };
    LocalTokenizer::verified_vocab(&resolved.to_string_lossy(), expected).map(|_| ())
}

fn resolve_tokenizer_file(file: &str) -> Result<PathBuf, String> {
    let path = Path::new(file);
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    let config_root = nemo_config::user_config_directory().map_err(|error| {
        format!(
            "répertoire de configuration Nemo indisponible pour le fichier de découpage en jetons : {error}"
        )
    })?;
    Ok(config_root.join(path))
}

pub fn estimate_utf8(text: &str) -> u64 {
    let bytes = text.len();
    if bytes == 0 { 0 } else { ((bytes.saturating_add(2)) / 3).max(1) as u64 }
}

fn estimate_profile_ratio(profile: &ProviderProfile, text: &str) -> Result<u64, String> {
    profile
        .token_budget_ratios
        .estimate_tokens_for_bytes(text.len())
        .map_err(|error| error.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptComponentAccounting {
    pub system_instructions_tokens: u64,
    pub user_prompt_tokens: u64,
    pub source_content_tokens: u64,
    pub json_schema_tokens: u64,
    pub metadata_tokens: u64,
    pub tools_tokens: u64,
    pub conversation_overhead_tokens: u64,
    pub multimodal_tokens: u64,
    pub nominal_total_tokens: u64,
    pub upper_bound_total_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanonicalPrompt {
    pub system_instructions: String,
    pub user_prompt: String,
    pub source_content: String,
    pub json_schema: String,
    pub metadata: String,
    pub tools: String,
    pub conversation_overhead: String,
    pub multimodal_descriptors: String,
}

impl CanonicalPrompt {
    pub fn account(&self, profile: &ProviderProfile) -> Result<PromptComponentAccounting, String> {
        let mut tokenizer = LocalTokenizer::new();
        self.account_with_tokenizer(profile, &mut tokenizer)
    }

    fn account_with_tokenizer(
        &self,
        profile: &ProviderProfile,
        tokenizer: &mut LocalTokenizer,
    ) -> Result<PromptComponentAccounting, String> {
        let mut count = |text: &str| tokenizer.count_text(profile, text);
        let system = count(&self.system_instructions)?;
        let user = count(&self.user_prompt)?;
        let source = count(&self.source_content)?;
        let schema = count(&self.json_schema)?;
        let metadata = count(&self.metadata)?;
        let tools = count(&self.tools)?;
        let overhead = count(&self.conversation_overhead)?;
        let multimodal = count(&self.multimodal_descriptors)?;
        // Source and metadata counts are diagnostic subsets of the rendered user
        // prompt, so they must not be added a second time to the wire request.
        let nominal = system
            .nominal
            .saturating_add(user.nominal)
            .saturating_add(schema.nominal)
            .saturating_add(tools.nominal)
            .saturating_add(overhead.nominal)
            .saturating_add(multimodal.nominal);
        let upper = system
            .upper_bound
            .saturating_add(user.upper_bound)
            .saturating_add(schema.upper_bound)
            .saturating_add(tools.upper_bound)
            .saturating_add(overhead.upper_bound)
            .saturating_add(multimodal.upper_bound);
        Ok(PromptComponentAccounting {
            system_instructions_tokens: system.nominal,
            user_prompt_tokens: user.nominal,
            source_content_tokens: source.nominal,
            json_schema_tokens: schema.nominal,
            metadata_tokens: metadata.nominal,
            tools_tokens: tools.nominal,
            conversation_overhead_tokens: overhead.nominal,
            multimodal_tokens: multimodal.nominal,
            nominal_total_tokens: nominal,
            upper_bound_total_tokens: upper,
        })
    }
}

pub fn account_structured_request(
    request: &StructuredRequest,
    profile: &ProviderProfile,
) -> Result<PromptComponentAccounting, String> {
    let mut tokenizer = LocalTokenizer::new();
    account_structured_request_with_tokenizer(request, profile, &mut tokenizer)
}

fn account_structured_request_with_tokenizer(
    request: &StructuredRequest,
    profile: &ProviderProfile,
    tokenizer: &mut LocalTokenizer,
) -> Result<PromptComponentAccounting, String> {
    let json_schema = serde_json::to_string(&request.response_schema)
        .map_err(|error| format!("sérialisation du schéma de requête : {error}"))?;
    let prompt = CanonicalPrompt {
        system_instructions: request.system_prompt.clone(),
        user_prompt: request.user_prompt.clone(),
        source_content: String::new(),
        json_schema,
        metadata: String::new(),
        tools: String::new(),
        conversation_overhead: "{\"role\":\"system\"}{\"role\":\"user\"}".to_owned(),
        multimodal_descriptors: String::new(),
    };
    let mut accounting = prompt.account_with_tokenizer(profile, tokenizer)?;
    let request_contract = &profile.model_contract.request_accounting;
    let overhead = u64::from(request_contract.fixed_overhead_tokens)
        .saturating_add(u64::from(request_contract.per_message_overhead_tokens).saturating_mul(2));
    accounting.conversation_overhead_tokens =
        accounting.conversation_overhead_tokens.saturating_add(overhead);
    accounting.nominal_total_tokens = accounting.nominal_total_tokens.saturating_add(overhead);
    accounting.upper_bound_total_tokens =
        accounting.upper_bound_total_tokens.saturating_add(overhead);
    Ok(accounting)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsableBudgets {
    pub safe_input_tokens: u32,
    pub safe_output_tokens: u32,
    pub nominal_input_tokens: u32,
    pub nominal_output_tokens: u32,
}

pub struct BudgetEngine;

impl BudgetEngine {
    pub fn usable(profile: &ProviderProfile) -> Result<UsableBudgets, String> {
        profile.validate().map_err(|error| error.to_string())?;
        let context = profile
            .max_context_tokens
            .ok_or_else(|| profile.missing_limit_error("max_context_tokens"))?;
        let output = profile
            .max_supported_output_tokens
            .ok_or_else(|| profile.missing_limit_error("max_supported_output_tokens"))?;
        let contract = &profile.model_contract;
        let safe_context = percent(context, contract.context_utilization_percent)
            .saturating_sub(contract.context_safety_reserve_tokens);
        let nominal_input = percent(
            profile.max_input_tokens.unwrap_or(context).min(context),
            contract.context_utilization_percent,
        )
        .saturating_sub(contract.context_safety_reserve_tokens)
        .min(safe_context);
        let nominal_output = percent(output, contract.output_utilization_percent)
            .saturating_sub(contract.output_safety_reserve_tokens);
        if nominal_input == 0 || nominal_output == 0 {
            return Err("les réserves de sécurité ne laissent aucun budget utilisable".to_owned());
        }
        Ok(UsableBudgets {
            safe_input_tokens: nominal_input,
            safe_output_tokens: nominal_output,
            nominal_input_tokens: nominal_input,
            nominal_output_tokens: nominal_output,
        })
    }

    pub fn safe_request(
        profile: &ProviderProfile,
        prompt: &CanonicalPrompt,
        estimated_output_tokens: u64,
    ) -> Result<(bool, PromptComponentAccounting, UsableBudgets), String> {
        let accounting = prompt.account(profile)?;
        let budgets = Self::usable(profile)?;
        let safe = match profile.model_contract.context_accounting {
            ProviderContextAccounting::SharedWindow => {
                let context = profile
                    .max_context_tokens
                    .ok_or_else(|| profile.missing_limit_error("max_context_tokens"))?;
                let safe_context =
                    percent(context, profile.model_contract.context_utilization_percent)
                        .saturating_sub(profile.model_contract.context_safety_reserve_tokens);
                accounting.upper_bound_total_tokens <= u64::from(budgets.safe_input_tokens)
                    && accounting.upper_bound_total_tokens.saturating_add(estimated_output_tokens)
                        <= u64::from(safe_context)
                    && estimated_output_tokens <= u64::from(budgets.safe_output_tokens)
            }
            ProviderContextAccounting::SeparateInputOutput => {
                accounting.upper_bound_total_tokens <= u64::from(budgets.safe_input_tokens)
                    && estimated_output_tokens <= u64::from(budgets.safe_output_tokens)
            }
        };
        Ok((safe, accounting, budgets))
    }

    pub fn safe_structured_request(
        profile: &ProviderProfile,
        request: &StructuredRequest,
    ) -> Result<(bool, PromptComponentAccounting, UsableBudgets), String> {
        let mut tokenizer = LocalTokenizer::new();
        Self::safe_structured_request_with_tokenizer(profile, request, &mut tokenizer)
    }

    pub fn safe_structured_request_with_tokenizer(
        profile: &ProviderProfile,
        request: &StructuredRequest,
        tokenizer: &mut LocalTokenizer,
    ) -> Result<(bool, PromptComponentAccounting, UsableBudgets), String> {
        let accounting = account_structured_request_with_tokenizer(request, profile, tokenizer)?;
        let budgets = Self::usable(profile)?;
        let output_capacity = profile
            .max_supported_output_tokens
            .ok_or_else(|| profile.missing_limit_error("max_supported_output_tokens"))?;
        let safe = request.max_output_tokens <= budgets.safe_output_tokens
            && request.max_output_tokens <= output_capacity
            && match profile.model_contract.context_accounting {
                ProviderContextAccounting::SharedWindow => {
                    let context = profile
                        .max_context_tokens
                        .ok_or_else(|| profile.missing_limit_error("max_context_tokens"))?;
                    accounting.upper_bound_total_tokens <= u64::from(budgets.safe_input_tokens)
                        && accounting
                            .upper_bound_total_tokens
                            .saturating_add(u64::from(request.max_output_tokens))
                            <= u64::from(
                                percent(
                                    context,
                                    profile.model_contract.context_utilization_percent,
                                )
                                .saturating_sub(
                                    profile.model_contract.context_safety_reserve_tokens,
                                ),
                            )
                }
                ProviderContextAccounting::SeparateInputOutput => {
                    accounting.upper_bound_total_tokens <= u64::from(budgets.safe_input_tokens)
                }
            };
        Ok((safe, accounting, budgets))
    }
}

fn percent(value: u32, percent: u8) -> u32 {
    (u64::from(value) * u64::from(percent) / 100) as u32
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PercentileStats {
    pub p50: u64,
    pub p90: u64,
    pub p95: u64,
    pub samples: u32,
}

pub fn percentile_stats(samples: &[u64]) -> Option<PercentileStats> {
    if samples.is_empty() {
        return None;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let percentile = |p: u8| {
        let rank = ((sorted.len() as u128 * u128::from(p)).saturating_add(99)) / 100;
        let index = usize::try_from(rank.saturating_sub(1).min(sorted.len() as u128 - 1))
            .unwrap_or(sorted.len().saturating_sub(1));
        sorted[index]
    };
    Some(PercentileStats {
        p50: percentile(50),
        p90: percentile(90),
        p95: percentile(95),
        samples: u32::try_from(samples.len()).unwrap_or(u32::MAX),
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdaptiveUsageRecord {
    pub stage: String,
    pub content_type: String,
    pub estimated_input_tokens: u64,
    pub reported_input_tokens: Option<u64>,
    pub actual_output_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub duration_ms: u64,
    pub finish_reason: Option<String>,
    pub requested_budget_tokens: u32,
    pub provider: String,
    pub model: String,
    pub tokenizer_version: String,
}

#[cfg(test)]
mod tests {
    use super::{
        BudgetEngine, LocalTokenizer, TokenPrecision, account_structured_request, estimate_utf8,
        percentile_stats,
    };
    use crate::{
        ProviderKind, ProviderProfile, ProviderTokenCountingScope, ProviderTokenizerBackend,
        StructuredRequest,
    };
    use sha2::{Digest, Sha256};

    #[test]
    fn relative_tokenizer_paths_are_resolved_from_nemo_config_directory()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = nemo_config::user_config_directory()?;
        let resolved = super::resolve_tokenizer_file("models/tokenizer.json")?;
        assert_eq!(resolved, root.join("models").join("tokenizer.json"));
        Ok(())
    }

    #[test]
    fn a_missing_or_altered_tokenizer_file_is_refused_in_french_with_the_repair()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let mut tokenizer = crate::ProviderTokenizerConfig {
            backend: ProviderTokenizerBackend::HuggingFace,
            tokenizer_file: Some(directory.path().join("absent.json").display().to_string()),
            sha256: Some("a".repeat(64)),
            ..crate::ProviderTokenizerConfig::default()
        };
        let missing = super::check_local_tokenizer_file(&tokenizer, directory.path())
            .err()
            .ok_or("refus attendu")?;
        assert!(missing.contains("n'existe pas") && !missing.contains("os error"), "{missing}");
        let present = directory.path().join("vocab.json");
        std::fs::write(&present, b"{}")?;
        tokenizer.tokenizer_file = Some(present.display().to_string());
        let altered = super::check_local_tokenizer_file(&tokenizer, directory.path())
            .err()
            .ok_or("refus attendu")?;
        assert!(altered.contains("ne correspond pas"), "{altered}");
        tokenizer.sha256 = Some(hex::encode(Sha256::digest(b"{}")));
        assert!(super::check_local_tokenizer_file(&tokenizer, directory.path()).is_ok());
        // Un chemin relatif se lit sous le dossier de configuration IA, comme au chargement.
        tokenizer.tokenizer_file = Some("vocab.json".to_owned());
        assert!(super::check_local_tokenizer_file(&tokenizer, directory.path()).is_ok());
        tokenizer.tokenizer_file = Some("ai/vocab.json".to_owned());
        assert!(super::check_local_tokenizer_file(&tokenizer, directory.path()).is_err());
        // Les autres moteurs n'ont aucun fichier à vérifier.
        tokenizer.backend = ProviderTokenizerBackend::ProviderEstimate;
        tokenizer.tokenizer_file = Some("absent.json".to_owned());
        assert!(super::check_local_tokenizer_file(&tokenizer, directory.path()).is_ok());
        Ok(())
    }

    #[test]
    fn local_estimator_is_deterministic_and_nonzero_for_nonempty_text() {
        assert_eq!(estimate_utf8(""), 0);
        assert!(estimate_utf8("hello") > 0);
    }

    #[test]
    fn percentiles_are_calculated_without_prompt_content() -> Result<(), Box<dyn std::error::Error>>
    {
        let stats = percentile_stats(&[10, 20, 30, 40, 50])
            .ok_or("les percentiles doivent être calculés pour un échantillon non vide")?;
        assert_eq!(stats.p50, 30);
        assert_eq!(stats.p90, 50);
        assert_eq!(stats.p95, 50);
        assert_eq!(stats.samples, 5);
        Ok(())
    }

    #[test]
    fn structured_request_accounting_includes_schema_and_declared_overhead()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut profile = ProviderProfile::new(
            "request-accounting-test".to_owned(),
            ProviderKind::OpenAiCompatible,
            "test-model".to_owned(),
        );
        profile.max_context_tokens = Some(2_048);
        profile.max_supported_output_tokens = Some(512);
        profile.model_contract.request_accounting.fixed_overhead_tokens = 7;
        profile.model_contract.request_accounting.per_message_overhead_tokens = 3;
        let request = StructuredRequest {
            model: "test-model".to_owned(),
            prompt_version: "test-v1".to_owned(),
            system_prompt: "system".to_owned(),
            user_prompt: "user".to_owned(),
            response_schema: serde_json::json!({"type":"object"}),
            temperature: 0.0,
            max_output_tokens: 16,
        };
        let accounting = account_structured_request(&request, &profile)?;
        assert!(accounting.json_schema_tokens > 0);
        assert!(accounting.conversation_overhead_tokens >= 13);
        Ok(())
    }

    #[test]
    fn structured_request_budget_rejects_an_oversized_full_prompt()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut profile = ProviderProfile::new(
            "request-budget-test".to_owned(),
            ProviderKind::OpenAiCompatible,
            "test-model".to_owned(),
        );
        profile.max_context_tokens = Some(2_048);
        profile.max_supported_output_tokens = Some(512);
        let request = StructuredRequest {
            model: "test-model".to_owned(),
            prompt_version: "test-v1".to_owned(),
            system_prompt: "system".to_owned(),
            user_prompt: "x".repeat(10_000),
            response_schema: serde_json::json!({"type":"object"}),
            temperature: 0.0,
            max_output_tokens: 16,
        };
        let (safe, _, _) = BudgetEngine::safe_structured_request(&profile, &request)?;
        assert!(!safe);
        Ok(())
    }

    #[test]
    fn budget_engine_subtracts_configured_fixed_safety_reserves()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut profile = ProviderProfile::new(
            "safety-reserve-test".to_owned(),
            ProviderKind::OpenAiCompatible,
            "test-model".to_owned(),
        );
        profile.max_context_tokens = Some(2_048);
        profile.max_supported_output_tokens = Some(512);
        profile.model_contract.context_safety_reserve_tokens = 128;
        profile.model_contract.output_safety_reserve_tokens = 32;
        let budgets = BudgetEngine::usable(&profile)?;
        assert_eq!(budgets.safe_input_tokens, 1_612);
        assert_eq!(budgets.safe_output_tokens, 403);
        Ok(())
    }

    #[test]
    fn tiktoken_counts_offline_with_the_selected_encoding() -> Result<(), Box<dyn std::error::Error>>
    {
        let mut profile = ProviderProfile::new(
            "tokenizer-test".to_owned(),
            ProviderKind::OpenAiCompatible,
            "test-model".to_owned(),
        );
        profile.model_contract.tokenizer.backend = ProviderTokenizerBackend::Tiktoken;
        profile.model_contract.tokenizer.encoding = Some("cl100k_base".to_owned());
        let mut tokenizer = LocalTokenizer::new();
        let count = tokenizer.count_text(&profile, "hello world")?;
        assert_eq!(count.nominal, 2);
        assert_eq!(count.precision, TokenPrecision::Exact);
        assert_eq!(count.scope, "text_only");
        Ok(())
    }

    #[test]
    fn provider_reported_backend_requires_an_explicit_local_fallback()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut profile = ProviderProfile::new(
            "reported-tokenizer-test".to_owned(),
            ProviderKind::OpenAiCompatible,
            "test-model".to_owned(),
        );
        profile.model_contract.tokenizer.backend = ProviderTokenizerBackend::ProviderReported;
        profile.model_contract.tokenizer.counting_scope = ProviderTokenCountingScope::ChatMessages;
        profile.model_contract.tokenizer.allow_estimator_fallback = false;
        let mut tokenizer = LocalTokenizer::new();
        assert!(tokenizer.count_text(&profile, "hello").is_err());
        profile.model_contract.tokenizer.allow_estimator_fallback = true;
        let count = tokenizer.count_text(&profile, "hello")?;
        assert_eq!(count.precision, TokenPrecision::Approximate);
        assert_eq!(count.scope, "chat_messages");
        assert!(count.upper_bound >= count.nominal);
        Ok(())
    }

    #[test]
    fn unknown_tiktoken_encoding_is_an_explicit_error() {
        let mut profile = ProviderProfile::new(
            "unknown-tokenizer-test".to_owned(),
            ProviderKind::OpenAiCompatible,
            "test-model".to_owned(),
        );
        profile.model_contract.tokenizer.backend = ProviderTokenizerBackend::Tiktoken;
        profile.model_contract.tokenizer.encoding = Some("unknown-encoding".to_owned());
        let mut tokenizer = LocalTokenizer::new();
        assert!(tokenizer.count_text(&profile, "hello").is_err());
    }

    #[test]
    fn huggingface_tokenizer_json_is_hash_checked_and_cached()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("tokenizer.json");
        let tokenizer_json = r#"{
          "version":"1.0",
          "truncation":null,
          "padding":null,
          "added_tokens":[],
          "normalizer":null,
          "pre_tokenizer":{"type":"Whitespace"},
          "post_processor":null,
          "decoder":null,
          "model":{"type":"WordLevel","vocab":{"[UNK]":0,"hello":1,"world":2},"unk_token":"[UNK]"}
        }"#;
        std::fs::write(&path, tokenizer_json)?;
        let hash = hex::encode(Sha256::digest(tokenizer_json.as_bytes()));
        let mut profile = ProviderProfile::new(
            "tokenizer-test".to_owned(),
            ProviderKind::OpenAiCompatible,
            "test-model".to_owned(),
        );
        profile.model_contract.tokenizer.backend = ProviderTokenizerBackend::HuggingFace;
        profile.model_contract.tokenizer.tokenizer_file = Some(path.to_string_lossy().to_string());
        profile.model_contract.tokenizer.sha256 = Some(hash);
        let mut tokenizer = LocalTokenizer::new();
        let count = tokenizer.count_text(&profile, "hello world")?;
        assert_eq!(count.nominal, 2);
        assert_eq!(count.precision, TokenPrecision::Exact);
        profile.model_contract.tokenizer.sha256 = Some("0".repeat(64));
        assert!(tokenizer.count_text(&profile, "hello world").is_err());
        Ok(())
    }

    #[test]
    fn sentencepiece_model_is_loaded_locally_and_hash_checked()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("tokenizer.model");
        let model = sentencepiece_test_model();
        std::fs::write(&path, &model)?;
        let hash = hex::encode(Sha256::digest(&model));
        let mut profile = ProviderProfile::new(
            "sentencepiece-test".to_owned(),
            ProviderKind::OpenAiCompatible,
            "test-model".to_owned(),
        );
        profile.model_contract.tokenizer.backend = ProviderTokenizerBackend::SentencePiece;
        profile.model_contract.tokenizer.tokenizer_file = Some(path.to_string_lossy().to_string());
        profile.model_contract.tokenizer.sha256 = Some(hash);
        let mut tokenizer = LocalTokenizer::new();
        let count = tokenizer.count_text(&profile, "hello")?;
        assert_eq!(count.nominal, 1);
        assert_eq!(count.precision, TokenPrecision::Exact);
        profile.model_contract.tokenizer.sha256 = Some("0".repeat(64));
        assert!(tokenizer.count_text(&profile, "hello").is_err());
        Ok(())
    }

    fn sentencepiece_test_model() -> Vec<u8> {
        let pieces = [
            sentencepiece_piece("<unk>", 0.0, 2),
            sentencepiece_piece("▁", -5.0, 1),
            sentencepiece_piece("▁hello", 0.0, 1),
        ];
        let mut model = Vec::new();
        for piece in pieces {
            sentencepiece_message_field(&mut model, 1, &piece);
        }
        model
    }

    fn sentencepiece_piece(text: &str, score: f32, kind: u64) -> Vec<u8> {
        let mut piece = Vec::new();
        sentencepiece_message_field(&mut piece, 1, text.as_bytes());
        piece.push((2_u8 << 3) | 5);
        piece.extend_from_slice(&score.to_bits().to_le_bytes());
        sentencepiece_varint_field(&mut piece, 3, kind);
        piece
    }

    fn sentencepiece_message_field(output: &mut Vec<u8>, field: u64, value: &[u8]) {
        sentencepiece_varint(output, (field << 3) | 2);
        sentencepiece_varint(output, u64::try_from(value.len()).unwrap_or(u64::MAX));
        output.extend_from_slice(value);
    }

    fn sentencepiece_varint_field(output: &mut Vec<u8>, field: u64, value: u64) {
        sentencepiece_varint(output, field << 3);
        sentencepiece_varint(output, value);
    }

    fn sentencepiece_varint(output: &mut Vec<u8>, mut value: u64) {
        while value >= 0x80 {
            output.push((value as u8) | 0x80);
            value >>= 7;
        }
        output.push(value as u8);
    }
}
