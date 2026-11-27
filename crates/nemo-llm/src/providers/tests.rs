//! Tests des contrats de configuration, registres et identifiants LLM.

#![allow(clippy::expect_used)]

use super::*;
use super::credentials::{credential_inspection_from_sources, resolve_credential_sources};
use crate::RetryPolicy;
use std::str::FromStr;

    fn profile(id: &str, kind: ProviderKind) -> ProviderProfile {
        ProviderProfile::new(id.to_owned(), kind, "test-model".to_owned())
    }

    #[test]
    fn credential_inspection_reports_keyring_environment_and_missing_without_exposing_values() {
        let keyring = credential_inspection_from_sources(
            Ok(Some("private-test-secret".to_owned())),
            true,
            Some("NEMO_TEST_KEY".to_owned()),
        );
        assert_eq!(keyring.source, CredentialSource::SystemKeyring);
        assert_eq!(keyring.keyring, CredentialKeyringStatus::Present);

        let environment =
            credential_inspection_from_sources(Ok(None), true, Some("NEMO_TEST_KEY".to_owned()));
        assert_eq!(environment.source, CredentialSource::Environment);
        assert_eq!(environment.keyring, CredentialKeyringStatus::Missing);

        let unavailable = credential_inspection_from_sources(
            Err("Secret Service unavailable".to_owned()),
            false,
            Some("NEMO_TEST_KEY".to_owned()),
        );
        assert_eq!(unavailable.source, CredentialSource::None);
        assert_eq!(unavailable.keyring, CredentialKeyringStatus::Unavailable);
        assert!(
            unavailable
                .keyring_error
                .as_deref()
                .is_some_and(|message| message.contains("unavailable"))
        );

        let serialized = serde_json::to_string(&keyring).unwrap_or_default();
        assert!(!serialized.contains("private-test-secret"));
        assert!(serialized.contains("system_keyring"));
    }

    #[test]
    fn profiles_without_retry_settings_keep_safe_defaults_and_validate_custom_limits() {
        let raw = r#"{"id":"openai-main","kind":"openai","model":"test-model"}"#;
        let parsed: ProviderProfile = serde_json::from_str(raw)
            .unwrap_or_else(|error| panic!("profil historique valide : {error}"));
        assert_eq!(parsed.retry_policy, RetryPolicy::default());
        assert!(parsed.validate().is_ok());

        let mut invalid = parsed;
        invalid.retry_policy.max_attempts = 0;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn fallback_chain_is_ordered_and_includes_transitive_profiles() {
        let mut primary = profile("primary", ProviderKind::OpenAi);
        primary.max_context_tokens = Some(65_536);
        primary.fallback_profiles = vec!["secondary".to_owned()];
        let mut secondary = profile("secondary", ProviderKind::Gemini);
        secondary.max_context_tokens = Some(32_768);
        secondary.fallback_profiles = vec!["local".to_owned()];
        let mut local = profile("local", ProviderKind::Ollama);
        local.max_context_tokens = Some(16_384);
        let registry = ProviderRegistry {
            schema_version: ProviderRegistry::CURRENT_SCHEMA_VERSION,
            default_provider: Some("primary".to_owned()),
            providers: vec![primary, secondary, local],
        };

        assert!(registry.validate().is_ok());
        let chain = registry.fallback_chain("primary");
        assert!(chain.is_ok());
        let chain = chain.unwrap_or_default();
        assert_eq!(
            chain.iter().map(|profile| profile.id.as_str()).collect::<Vec<_>>(),
            vec!["primary", "secondary", "local"]
        );
    }

    #[test]
    fn fallback_registry_rejects_missing_profiles_and_cycles_but_allows_incomplete_profiles_during_configuration()
     {
        let mut primary = profile("primary", ProviderKind::OpenAi);
        primary.max_context_tokens = Some(32_768);
        primary.fallback_profiles = vec!["missing".to_owned()];
        let mut registry = ProviderRegistry {
            schema_version: ProviderRegistry::CURRENT_SCHEMA_VERSION,
            default_provider: None,
            providers: vec![primary],
        };
        assert!(registry.validate().is_err());

        let mut primary = profile("primary", ProviderKind::OpenAi);
        primary.max_context_tokens = Some(32_768);
        primary.fallback_profiles = vec!["secondary".to_owned()];
        let mut secondary = profile("secondary", ProviderKind::Gemini);
        secondary.max_context_tokens = Some(32_768);
        secondary.fallback_profiles = vec!["primary".to_owned()];
        registry.providers = vec![primary, secondary];
        assert!(registry.validate().is_err());

        let mut primary = profile("primary", ProviderKind::OpenAi);
        primary.max_context_tokens = Some(32_768);
        primary.fallback_profiles = vec!["secondary".to_owned()];
        let secondary = profile("secondary", ProviderKind::Gemini);
        registry.providers = vec![primary, secondary];
        // Le registre reste modifiable pendant la configuration progressive des profils.
        // La chaîne active refuse les capacités manquantes à sa construction (voir fallback.rs).
        assert!(registry.validate().is_ok());
    }

    #[test]
    fn old_provider_profiles_keep_empty_fallbacks_and_unknown_context() {
        let raw = r#"{"id":"openai-main","kind":"openai","model":"test-model"}"#;
        let parsed = serde_json::from_str::<ProviderProfile>(raw).ok();
        assert!(parsed.as_ref().is_some_and(|profile| profile.fallback_profiles.is_empty()));
        assert!(parsed.as_ref().is_some_and(|profile| profile.max_context_tokens.is_none()));
    }

    #[test]
    fn credential_resolution_prefers_keyring_then_uses_environment_fallback() {
        let mut profile = profile("openai-main", ProviderKind::OpenAi);
        profile.credential_env = Some("OPENAI_API_KEY".to_owned());

        assert_eq!(
            resolve_credential_sources(
                &profile,
                Ok(Some("keyring-secret".to_owned())),
                Some("environment-secret".to_owned()),
            ),
            Ok(Some("keyring-secret".to_owned())),
        );
        assert_eq!(
            resolve_credential_sources(&profile, Ok(None), Some("environment-secret".to_owned())),
            Ok(Some("environment-secret".to_owned())),
        );
        assert_eq!(
            resolve_credential_sources(
                &profile,
                Err("keyring inaccessible".to_owned()),
                Some("environment-secret".to_owned()),
            ),
            Ok(Some("environment-secret".to_owned())),
        );
    }

    #[test]
    fn missing_keyring_and_environment_credential_is_reported_without_accessing_a_store() {
        let profile = profile("openai-main", ProviderKind::OpenAi);
        assert_eq!(
            resolve_credential_sources(&profile, Ok(None), None),
            Err(ProviderConfigError::MissingProviderCredential("openai-main".to_owned())),
        );
        assert_eq!(
            resolve_credential_sources(&profile, Err("keyring inaccessible".to_owned()), None),
            Err(ProviderConfigError::CredentialStore("keyring inaccessible".to_owned())),
        );
    }

    #[test]
    fn optional_credentials_do_not_break_local_providers_when_keyring_is_unavailable() {
        let local = profile("ollama-local", ProviderKind::Ollama);
        assert_eq!(resolve_credential_sources(&local, Ok(None), None), Ok(None));
        assert_eq!(
            resolve_credential_sources(&local, Err("keyring inaccessible".to_owned()), None),
            Ok(None),
        );
    }

    #[test]
    fn protocol_mapping_keeps_native_and_compatible_providers_distinct() {
        assert_eq!(ProviderKind::Anthropic.protocol(), ProviderProtocol::AnthropicMessages);
        assert_eq!(ProviderKind::Gemini.protocol(), ProviderProtocol::GeminiGenerateContent);
        assert_eq!(ProviderKind::OpenAi.protocol(), ProviderProtocol::OpenAiChatCompletions);
        assert_eq!(
            ProviderKind::OpenAiCompatible.protocol(),
            ProviderProtocol::OpenAiChatCompletions
        );
        assert_eq!(ProviderKind::LlamaCpp.protocol(), ProviderProtocol::OpenAiChatCompletions);
        assert_eq!(ProviderKind::Ollama.protocol(), ProviderProtocol::OllamaChat);
    }

    #[test]
    fn provider_kind_serializes_with_the_cli_identifier() -> Result<(), Box<dyn std::error::Error>>
    {
        let serialized = serde_json::to_string(&ProviderKind::OpenAiCompatible)?;
        assert_eq!(serialized, "\"openai-compatible\"");
        let parsed: ProviderKind = serde_json::from_str(&serialized)?;
        assert_eq!(parsed, ProviderKind::OpenAiCompatible);
        assert_eq!(serde_json::to_string(&ProviderKind::OpenAi)?, "\"openai\"");
        Ok(())
    }

    #[test]
    fn runtime_configuration_defaults_are_backward_compatible_and_validated() {
        let raw = r#"{
            "id":"legacy",
            "kind":"openai-compatible",
            "model":"test-model"
        }"#;
        let profile: ProviderProfile = serde_json::from_str(raw).expect("legacy profile");
        assert_eq!(profile.runtime, super::ProviderRuntimeConfig::default());
        assert!(profile.validate().is_ok());

        let mut invalid = profile.clone();
        invalid.runtime.max_requests_per_minute = Some(0);
        assert!(invalid.validate().is_err());

        let mut invalid = profile.clone();
        invalid.runtime.max_tokens_per_minute = Some(0);
        assert!(invalid.validate().is_err());

        let mut invalid = profile.clone();
        invalid.runtime.max_concurrent_requests = 129;
        assert!(invalid.validate().is_err());

        let mut invalid = profile;
        invalid.runtime.cooldown_max_seconds = 1;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn runtime_configuration_roundtrips_without_secret_values() {
        let mut profile = ProviderProfile::new(
            "runtime-profile".to_owned(),
            ProviderKind::OpenAiCompatible,
            "test-model".to_owned(),
        );
        profile.runtime = super::ProviderRuntimeConfig {
            max_requests_per_minute: Some(60),
            max_tokens_per_minute: Some(90_000),
            max_concurrent_requests: 3,
            cooldown_base_seconds: 20,
            cooldown_max_seconds: 240,
        };
        let serialized = serde_json::to_string(&profile).expect("serialize");
        let parsed: ProviderProfile = serde_json::from_str(&serialized).expect("deserialize");
        assert_eq!(parsed.runtime, profile.runtime);
        assert!(!serialized.contains("api-key-value"));
    }

    #[test]
    fn provider_kind_parser_accepts_common_aliases() -> Result<(), ProviderConfigError> {
        assert_eq!("claude".parse::<ProviderKind>()?, ProviderKind::Anthropic);
        assert_eq!("google".parse::<ProviderKind>()?, ProviderKind::Gemini);
        assert_eq!("openai".parse::<ProviderKind>()?, ProviderKind::OpenAi);
        assert_eq!("compatible".parse::<ProviderKind>()?, ProviderKind::OpenAiCompatible);
        assert_eq!("llama.cpp".parse::<ProviderKind>()?, ProviderKind::LlamaCpp);
        assert!("unknown".parse::<ProviderKind>().is_err());
        Ok(())
    }

    #[test]
    fn registry_add_update_default_and_remove_are_consistent() -> Result<(), ProviderConfigError> {
        let mut registry = ProviderRegistry::default();
        registry.upsert(profile("openai-main", ProviderKind::OpenAiCompatible))?;
        assert_eq!(registry.default_provider, None);
        registry.upsert(profile("gemini-main", ProviderKind::Gemini))?;
        registry.set_default("gemini-main")?;
        assert_eq!(registry.default_profile().map(|item| item.kind), Some(ProviderKind::Gemini));
        registry.remove("gemini-main")?;
        assert_eq!(registry.default_provider, None);
        assert!(registry.validate().is_ok());
        Ok(())
    }

    #[test]
    fn registry_rejects_duplicates_and_missing_default() {
        let duplicate = ProviderRegistry {
            schema_version: ProviderRegistry::CURRENT_SCHEMA_VERSION,
            default_provider: Some("same".to_owned()),
            providers: vec![
                profile("same", ProviderKind::Gemini),
                profile("same", ProviderKind::Anthropic),
            ],
        };
        assert!(duplicate.validate().is_err());
        let missing = ProviderRegistry {
            schema_version: ProviderRegistry::CURRENT_SCHEMA_VERSION,
            default_provider: Some("missing".to_owned()),
            providers: Vec::new(),
        };
        assert!(missing.validate().is_err());
    }

    #[test]
    fn defaults_resolve_explicit_configured_legacy_and_unique_in_order()
    -> Result<(), ProviderConfigError> {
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
    fn digest_generation_defaults_validate_numeric_bounds() -> Result<(), ProviderConfigError> {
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
    fn question_and_quiz_defaults_validate_supported_ranges() -> Result<(), ProviderConfigError> {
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
    fn profiles_never_serialize_secret_values() -> Result<(), Box<dyn std::error::Error>> {
        let mut value = profile("claude", ProviderKind::Anthropic);
        value.credential_env = Some("ANTHROPIC_API_KEY".to_owned());
        let serialized = serde_json::to_string(&value)?;
        assert!(serialized.contains("ANTHROPIC_API_KEY"));
        assert!(!serialized.contains("sk-secret"));
        Ok(())
    }

    #[test]
    fn rejects_remote_plain_http_but_allows_local_runtimes() {
        let mut remote = profile("openai", ProviderKind::OpenAiCompatible);
        remote.base_url = Some("http://api.example.com/v1".to_owned());
        assert!(remote.validate().is_err());
        let mut local = profile("ollama", ProviderKind::Ollama);
        local.base_url = Some("http://127.0.0.1:11434".to_owned());
        assert!(local.validate().is_ok());
        let mut https_local = profile("local-https", ProviderKind::LlamaCpp);
        https_local.base_url = Some("https://llm.lan.example/v1".to_owned());
        assert!(https_local.validate().is_ok());
        let mut invalid_port = profile("invalid-port", ProviderKind::LlamaCpp);
        invalid_port.base_url = Some("http://127.0.0.1:not-a-port".to_owned());
        assert!(invalid_port.validate().is_err());
        let mut invalid_ipv6 = profile("invalid-ipv6", ProviderKind::LlamaCpp);
        invalid_ipv6.base_url = Some("http://[not-ipv6]:8080".to_owned());
        assert!(invalid_ipv6.validate().is_err());
        let mut compatible_local = profile("compatible-local", ProviderKind::OpenAiCompatible);
        compatible_local.base_url = Some("http://127.0.0.1:1234/v1".to_owned());
        assert!(compatible_local.validate().is_ok());
    }

    #[test]
    fn provider_profile_default_ratios_load_without_recursive_deserialization() {
        let profile = ProviderProfile::new(
            "default-ratios".to_owned(),
            ProviderKind::OpenAiCompatible,
            "arbitrary-model".to_owned(),
        );

        assert_eq!(profile.digest_budget_ratios, ProviderDigestBudgetRatios::default());
    }

    #[test]
    fn partial_provider_digest_ratios_merge_with_external_defaults() {
        let defaults = ProviderDigestBudgetRatios::default();
        let configured: ProviderDigestBudgetRatios =
            serde_json::from_str(r#"{"map_overlap_divisor":8,"reduce_fan_in_divisor":3}"#)
                .expect("ratios partiels fusionnés avec les defaults externes");

        assert_eq!(configured.map_overlap_divisor, 8);
        assert_eq!(configured.reduce_fan_in_divisor, 3);
        assert_eq!(configured.map_input_context_divisor, defaults.map_input_context_divisor);
        assert_eq!(configured.tokens_per_byte_numerator, defaults.tokens_per_byte_numerator);
    }

    #[test]
    fn digest_budgets_are_profile_driven_and_provider_kind_agnostic() {
        let kinds = [
            ProviderKind::Anthropic,
            ProviderKind::Gemini,
            ProviderKind::OpenAi,
            ProviderKind::OpenAiCompatible,
            ProviderKind::Ollama,
            ProviderKind::LlamaCpp,
        ];
        let expected = {
            let mut configured = profile("reference", ProviderKind::OpenAi);
            configured.model = "arbitrary-model-a".to_owned();
            configured.max_context_tokens = Some(32_768);
            configured.max_supported_output_tokens = Some(4_096);
            configured.digest_token_budgets().expect("budgets dérivés")
        };

        for (index, kind) in kinds.into_iter().enumerate() {
            let mut configured = profile(&format!("provider-{index}"), kind);
            configured.model = "arbitrary-model-b".to_owned();
            configured.max_context_tokens = Some(32_768);
            configured.max_supported_output_tokens = Some(4_096);
            assert_eq!(configured.digest_token_budgets(), Ok(expected));
        }
    }

    #[test]
    fn profile_serializes_capabilities_and_default_ratios_as_provider_configuration() {
        let mut configured = profile("provider", ProviderKind::OpenAiCompatible);
        configured.max_context_tokens = Some(32_768);
        configured.max_supported_output_tokens = Some(4_096);
        let serialized = serde_json::to_value(&configured).expect("profil sérialisé");
        assert_eq!(serialized["max_context_tokens"], 32_768);
        assert_eq!(serialized["max_supported_output_tokens"], 4_096);
        assert_eq!(serialized["model_contract"]["context_utilization_percent"], 85);
        assert_eq!(serialized["model_contract"]["output_utilization_percent"], 85);
        assert_eq!(serialized["model_contract"]["tokenizer"]["backend"], "provider_estimate");
        assert!(serialized["digest_budget_ratios"].is_object());
        assert_eq!(serialized["digest_budget_ratios"]["single_shot_output_compression_divisor"], 4);
        assert!(serialized.get("max_output_tokens").is_none());
    }

    #[test]
    fn profiles_without_declared_model_capacities_do_not_guess_them() {
        let configured = profile("provider", ProviderKind::OpenAiCompatible);
        assert!(configured.digest_token_budgets().is_err());
        assert!(configured.max_context_tokens.is_none());
        assert!(configured.max_supported_output_tokens.is_none());
    }

    #[test]
    fn retry_budgets_never_exceed_context_remaining_after_reserved_input() {
        let mut configured = profile("provider", ProviderKind::OpenAiCompatible);
        configured.max_context_tokens = Some(4_096);
        configured.max_supported_output_tokens = Some(512);
        configured.digest_budget_ratios.map_input_context_divisor = 1;
        let budgets = configured.digest_token_budgets().expect("budgets dérivés");
        let effective_context = percent_of(
            configured.max_context_tokens.expect("capacité de contexte configurée"),
            configured.model_contract.context_utilization_percent,
        );
        let overhead = configured.model_contract.request_accounting.fixed_overhead_tokens
            + configured.model_contract.request_accounting.per_message_overhead_tokens
            + configured.model_contract.request_accounting.per_tool_overhead_tokens;

        assert_eq!(
            budgets.map_input_tokens + budgets.map_output_retry_cap + overhead,
            effective_context
        );
        assert!(budgets.map_output_retry_cap >= budgets.map_output_tokens);
        assert!(
            budgets.map_input_tokens + budgets.map_output_retry_cap + overhead <= effective_context
        );
        assert!(
            budgets.single_shot_input_tokens + budgets.single_shot_output_retry_cap + overhead
                <= effective_context
        );
        assert!(
            budgets.reduce_input_tokens + budgets.reduce_output_retry_cap + overhead
                <= effective_context
        );
    }

    #[test]
    fn legacy_provider_profiles_receive_external_model_contract_defaults() {
        let mut value = serde_json::to_value(profile("legacy", ProviderKind::OpenAiCompatible))
            .expect("profil sérialisé");
        value.as_object_mut().expect("objet").remove("model_contract");
        value.as_object_mut().expect("objet").remove("max_input_tokens");
        let migrated: ProviderProfile =
            serde_json::from_value(value).expect("profil historique lisible");
        assert_eq!(migrated.model_contract, ProviderModelContract::default());
        assert_eq!(migrated.max_input_tokens, None);
    }

    #[test]
    fn model_contract_rejects_invalid_utilization_and_tokenizer_metadata() {
        let mut configured = profile("provider", ProviderKind::OpenAiCompatible);
        configured.model_contract.context_utilization_percent = 0;
        assert!(configured.validate().is_err());

        configured.model_contract = ProviderModelContract::default();
        configured.model_contract.tokenizer.backend = ProviderTokenizerBackend::Tiktoken;
        configured.model_contract.tokenizer.encoding = None;
        assert!(configured.validate().is_err());

        configured.model_contract.tokenizer.backend = ProviderTokenizerBackend::HuggingFace;
        configured.model_contract.tokenizer.tokenizer_file = Some("tokenizer.json".to_owned());
        configured.model_contract.tokenizer.sha256 = Some("bad-hash".to_owned());
        assert!(configured.validate().is_err());
    }

    #[test]
    fn separate_input_output_accounting_uses_declared_input_cap_and_utilization() {
        let mut configured = profile("separate", ProviderKind::OpenAiCompatible);
        configured.max_context_tokens = Some(32_768);
        configured.max_input_tokens = Some(16_384);
        configured.max_supported_output_tokens = Some(4_096);
        configured.model_contract.context_accounting =
            ProviderContextAccounting::SeparateInputOutput;
        configured.model_contract.context_utilization_percent = 80;
        configured.model_contract.output_utilization_percent = 75;
        let budgets = configured.digest_token_budgets().expect("budgets distincts");
        assert!(budgets.single_shot_input_tokens <= 13_107);
        assert!(budgets.map_input_tokens <= 13_107);
        assert!(budgets.reduce_input_tokens <= 13_107);
        assert!(budgets.single_shot_output_tokens <= 3_072);
        assert!(budgets.map_output_tokens <= 3_072);
        assert!(budgets.reduce_output_tokens <= 3_072);
    }

    #[test]
    fn profile_rejects_input_capacity_above_declared_context_window() {
        let mut configured = profile("input-over-context", ProviderKind::OpenAiCompatible);
        configured.max_context_tokens = Some(16_384);
        configured.max_input_tokens = Some(32_768);
        assert!(configured.validate().is_err());
    }

    #[test]
    fn context_accounting_modes_parse_provider_independently() {
        assert_eq!(
            ProviderContextAccounting::from_str("shared-window"),
            Ok(ProviderContextAccounting::SharedWindow)
        );
        assert_eq!(
            ProviderContextAccounting::from_str("separate-input-output"),
            Ok(ProviderContextAccounting::SeparateInputOutput)
        );
        assert!(ProviderContextAccounting::from_str("model-specific-magic").is_err());
    }

    #[test]
    fn request_accounting_and_tokenizer_contract_serialize_with_provider_profile() {
        let mut configured = profile("provider", ProviderKind::OpenAiCompatible);
        configured.model_contract.tokenizer.backend = ProviderTokenizerBackend::HuggingFace;
        configured.model_contract.tokenizer.tokenizer_file =
            Some("models/tokenizer.json".to_owned());
        configured.model_contract.tokenizer.sha256 = Some("a".repeat(64));
        configured.model_contract.request_accounting.per_message_overhead_tokens = 4;
        let serialized = serde_json::to_value(&configured).expect("profil sérialisé");
        assert_eq!(serialized["model_contract"]["tokenizer"]["backend"], "hugging_face");
        assert_eq!(
            serialized["model_contract"]["request_accounting"]["per_message_overhead_tokens"],
            4
        );
    }

    #[test]
    fn rejects_invalid_ids_secret_names_and_generation_bounds() {
        assert!(profile("OpenAI", ProviderKind::OpenAiCompatible).validate().is_err());
        let mut invalid = profile("openai", ProviderKind::OpenAiCompatible);
        invalid.credential_env = Some("OPENAI-KEY".to_owned());
        assert_eq!(
            invalid.validate(),
            Err(ProviderConfigError::Invalid(
                "credential_env doit être un nom de variable d'environnement valide (ex. GEMINI_API_KEY), pas la clé API elle-même".to_owned(),
            )),
        );
        let mut invalid_tokens = profile("openai", ProviderKind::OpenAiCompatible);
        invalid_tokens.max_supported_output_tokens = Some(2_048);
        invalid_tokens.max_context_tokens = Some(32_768);
        invalid_tokens.digest_budget_ratios.reduce_fan_in_divisor = u32::MAX;
        assert!(invalid_tokens.digest_token_budgets().is_err());
    }
