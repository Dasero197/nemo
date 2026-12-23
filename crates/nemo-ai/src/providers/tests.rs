//! Tests de contrat des profils, credentials, capacités et routes.

use std::str::FromStr;

use super::credentials::{
    KeyringRead, credential_inspection, profile_keyring_account, resolve_credential_sources,
};
use super::*;
use crate::{AiCapability, KeyTarget};

fn profile(id: &str, kind: ProviderKind) -> ProviderProfile {
    ProviderProfile::new(id.to_owned(), kind, "test-model".to_owned())
}

fn unreachable_store() -> SecretStoreError {
    SecretStoreError::new(SecretStoreFailure::Unavailable, "keyring inaccessible")
}

#[test]
fn protocol_mapping_keeps_all_six_adapters_distinct() {
    assert_eq!(ProviderKind::Anthropic.protocol(), ProviderProtocol::AnthropicMessages);
    assert_eq!(ProviderKind::Gemini.protocol(), ProviderProtocol::GeminiGenerateContent);
    assert_eq!(ProviderKind::OpenAi.protocol(), ProviderProtocol::OpenAiChatCompletions);
    assert_eq!(ProviderKind::OpenAiCompatible.protocol(), ProviderProtocol::OpenAiChatCompletions);
    assert_eq!(ProviderKind::LlamaCpp.protocol(), ProviderProtocol::OpenAiChatCompletions);
    assert_eq!(ProviderKind::Ollama.protocol(), ProviderProtocol::OllamaChat);
}

#[test]
fn provider_kind_serde_and_aliases_are_stable() -> Result<(), Box<dyn std::error::Error>> {
    for (kind, identifier) in [
        (ProviderKind::Anthropic, "anthropic"),
        (ProviderKind::Gemini, "gemini"),
        (ProviderKind::OpenAi, "openai"),
        (ProviderKind::OpenAiCompatible, "openai-compatible"),
        (ProviderKind::Ollama, "ollama"),
        (ProviderKind::LlamaCpp, "llama-cpp"),
    ] {
        let serialized = serde_json::to_string(&kind)?;
        assert_eq!(serialized, format!("\"{identifier}\""));
        let parsed: ProviderKind = serde_json::from_str(&serialized)?;
        assert_eq!(parsed, kind);
        assert_eq!(ProviderKind::from_str(identifier)?, kind);
    }
    assert_eq!(ProviderKind::from_str("claude")?, ProviderKind::Anthropic);
    assert_eq!(ProviderKind::from_str("google")?, ProviderKind::Gemini);
    assert_eq!(ProviderKind::from_str("llama.cpp")?, ProviderKind::LlamaCpp);
    Ok(())
}

#[test]
fn historical_profiles_default_to_text_generation_and_retry_defaults()
-> Result<(), Box<dyn std::error::Error>> {
    let raw = r#"{"id":"openai-main","kind":"openai","model":"test-model"}"#;
    let parsed: ProviderProfile = serde_json::from_str(raw)?;
    assert_eq!(parsed.capabilities, vec![AiCapability::TextGeneration]);
    assert_eq!(parsed.retry_policy, crate::RetryPolicy::default());
    assert_eq!(parsed.structured_output_mode, ProviderStructuredOutputMode::ProtocolDefault);
    assert_eq!(parsed.effective_structured_output_mode(), ProviderStructuredOutputMode::JsonSchema);
    parsed.validate()?;
    Ok(())
}

#[test]
fn legacy_single_default_becomes_the_text_generation_capability_default()
-> Result<(), Box<dyn std::error::Error>> {
    // Registre v3 : défaut unique, profils sans capacité déclarée (texte implicite).
    let raw = r#"{
        "schema_version": 3,
        "default_provider": "gemini-main",
        "providers": [
            {"id": "gemini-main", "kind": "gemini", "model": "flash"},
            {"id": "ollama-local", "kind": "ollama", "model": "qwen"}
        ]
    }"#;
    let mut registry: ProviderRegistry = serde_json::from_str(raw)?;
    assert!(registry.validate().is_err(), "un registre non migré ne doit pas valider");
    registry.migrate_legacy_schema()?;
    assert_eq!(registry.schema_version, ProviderRegistry::PRE_CONNECTIONS_SCHEMA_VERSION);
    assert!(registry.legacy_default_provider.is_none());
    assert_eq!(
        registry.default_for(AiCapability::TextGeneration).map(|profile| profile.id.as_str()),
        Some("gemini-main")
    );
    assert!(
        registry
            .providers
            .iter()
            .all(|profile| profile.capabilities == [AiCapability::TextGeneration])
    );
    let serialized = serde_json::to_string(&registry)?;
    assert!(!serialized.contains("\"default_provider\""));
    Ok(())
}

#[test]
fn existing_capability_default_wins_over_the_legacy_single_default()
-> Result<(), Box<dyn std::error::Error>> {
    let raw = r#"{
        "schema_version": 2,
        "default_provider": "old",
        "default_providers": {"text_generation": "new"},
        "providers": [
            {"id": "old", "kind": "ollama", "model": "a"},
            {"id": "new", "kind": "ollama", "model": "b"}
        ]
    }"#;
    let mut registry: ProviderRegistry = serde_json::from_str(raw)?;
    registry.migrate_legacy_schema()?;
    assert_eq!(registry.default_capabilities_of("new"), [AiCapability::TextGeneration]);
    assert!(registry.default_capabilities_of("old").is_empty());
    Ok(())
}

#[test]
fn current_schema_refuses_a_single_default() -> Result<(), Box<dyn std::error::Error>> {
    let raw = format!(
        r#"{{"schema_version": {}, "default_provider": "a",
            "providers": [{{"id": "a", "kind": "ollama", "model": "m"}}]}}"#,
        ProviderRegistry::CURRENT_SCHEMA_VERSION
    );
    let mut registry: ProviderRegistry = serde_json::from_str(&raw)?;
    assert!(registry.migrate_legacy_schema().is_err());
    Ok(())
}

#[test]
fn schema_v2_registry_migrates_to_v3_with_the_historical_protocol_default()
-> Result<(), Box<dyn std::error::Error>> {
    let raw = r#"{
        "schema_version": 2,
        "default_provider": "openai-main",
        "default_providers": {"text_generation": "openai-main"},
        "providers": [{"id": "openai-main", "kind": "openai", "model": "test-model"}]
    }"#;
    let mut registry: ProviderRegistry = serde_json::from_str(raw)?;
    registry.migrate_legacy_schema()?;
    assert_eq!(registry.schema_version, ProviderRegistry::PRE_CONNECTIONS_SCHEMA_VERSION);
    let provider = registry.get("openai-main").ok_or("profile migrated but not found")?;
    assert_eq!(provider.structured_output_mode, ProviderStructuredOutputMode::ProtocolDefault,);
    assert_eq!(
        provider.effective_structured_output_mode(),
        ProviderStructuredOutputMode::JsonSchema,
    );
    Ok(())
}

#[test]
fn structured_output_mode_defaults_are_protocol_specific_and_can_be_declared_per_model() {
    let anthropic = profile("anthropic-main", ProviderKind::Anthropic);
    let compatible = profile("compatible-main", ProviderKind::OpenAiCompatible);
    assert_eq!(
        anthropic.effective_structured_output_mode(),
        ProviderStructuredOutputMode::JsonSchema
    );
    assert_eq!(
        compatible.effective_structured_output_mode(),
        ProviderStructuredOutputMode::JsonObject
    );

    let mut compatible_schema = compatible;
    compatible_schema.structured_output_mode = ProviderStructuredOutputMode::JsonSchema;
    assert_eq!(
        compatible_schema.effective_structured_output_mode(),
        ProviderStructuredOutputMode::JsonSchema
    );
    assert!(compatible_schema.validate().is_ok());

    let mut openai_json = profile("openai-json", ProviderKind::OpenAi);
    openai_json.structured_output_mode = ProviderStructuredOutputMode::JsonObject;
    assert_eq!(
        openai_json.effective_structured_output_mode(),
        ProviderStructuredOutputMode::JsonObject
    );
    assert!(openai_json.validate().is_ok());
}

#[test]
fn structured_output_mode_rejects_modes_not_supported_by_the_adapter_protocol() {
    let mut anthropic = profile("anthropic-main", ProviderKind::Anthropic);
    anthropic.structured_output_mode = ProviderStructuredOutputMode::JsonObject;
    let result = anthropic.validate();
    assert!(
        matches!(result, Err(ProviderConfigError::Invalid(message)) if message.contains("json_object"))
    );
}

#[test]
fn structured_output_mode_round_trips_through_provider_toml()
-> Result<(), Box<dyn std::error::Error>> {
    let mut registry = ProviderRegistry::default();
    let mut provider = profile("compatible-schema", ProviderKind::OpenAiCompatible);
    provider.structured_output_mode = ProviderStructuredOutputMode::JsonSchema;
    registry.upsert(provider)?;

    let serialized = toml::to_string(&registry)?;
    let parsed: ProviderRegistry = toml::from_str(&serialized)?;
    let restored =
        parsed.get("compatible-schema").ok_or("provider missing after TOML round-trip")?;
    assert_eq!(restored.structured_output_mode, ProviderStructuredOutputMode::JsonSchema);
    assert_eq!(
        restored.effective_structured_output_mode(),
        ProviderStructuredOutputMode::JsonSchema
    );
    Ok(())
}

#[test]
fn structured_output_mode_serde_names_are_stable() -> Result<(), Box<dyn std::error::Error>> {
    for (mode, expected) in [
        (ProviderStructuredOutputMode::ProtocolDefault, "protocol_default"),
        (ProviderStructuredOutputMode::JsonSchema, "json_schema"),
        (ProviderStructuredOutputMode::JsonObject, "json_object"),
    ] {
        assert_eq!(serde_json::to_string(&mode)?, format!("\"{expected}\""));
        let parsed: ProviderStructuredOutputMode =
            serde_json::from_str(&format!("\"{expected}\""))?;
        assert_eq!(parsed, mode);
    }
    Ok(())
}

#[test]
fn token_budgets_apply_context_and_output_capacity_ratios() -> Result<(), Box<dyn std::error::Error>>
{
    let mut selected = profile("budget-profile", ProviderKind::Ollama);
    selected.max_context_tokens = Some(100_000);
    selected.max_input_tokens = Some(80_000);
    selected.max_supported_output_tokens = Some(20_000);
    selected.model_contract.context_utilization_percent = 100;
    selected.model_contract.output_utilization_percent = 100;
    selected.model_contract.context_safety_reserve_tokens = 0;
    selected.model_contract.output_safety_reserve_tokens = 0;
    selected.model_contract.output_estimation.single_shot_output_percent = 50;
    selected.model_contract.output_estimation.map_output_percent = 100;
    selected.model_contract.output_estimation.reduce_output_percent = 100;
    selected.token_budget_ratios.context_overhead_divisor = 100;
    selected.token_budget_ratios.single_shot_input_context_divisor = 10;
    selected.token_budget_ratios.single_shot_output_capacity_divisor = 2;
    selected.token_budget_ratios.map_input_context_divisor = 20;
    selected.token_budget_ratios.map_output_capacity_divisor = 4;
    selected.token_budget_ratios.reduce_input_context_divisor = 5;
    selected.token_budget_ratios.reduce_output_capacity_divisor = 5;
    selected.token_budget_ratios.reduce_fan_in_multiplier = 2;
    selected.token_budget_ratios.reduce_fan_in_divisor = 2;

    let budgets = selected.token_budgets()?;
    assert_eq!(budgets.single_shot_input_tokens, 8_000);
    assert_eq!(budgets.single_shot_output_tokens, 10_000);
    assert_eq!(budgets.map_input_tokens, 4_000);
    assert_eq!(budgets.map_output_tokens, 5_000);
    assert_eq!(budgets.reduce_input_tokens, 16_000);
    assert_eq!(budgets.reduce_output_tokens, 4_000);
    assert_eq!(budgets.reduce_max_children, 4);
    assert_eq!(budgets.single_shot_output_retry_cap, 20_000);
    assert_eq!(budgets.map_output_retry_cap, 20_000);
    assert_eq!(budgets.reduce_output_retry_cap, 20_000);
    Ok(())
}

#[test]
fn profiles_reject_duplicate_capabilities_and_invalid_remote_http() {
    let mut duplicate = profile("duplicate", ProviderKind::OpenAi);
    duplicate.capabilities = vec![AiCapability::TextGeneration, AiCapability::TextGeneration];
    assert!(duplicate.validate().is_err());

    let mut insecure = profile("remote", ProviderKind::OpenAiCompatible);
    insecure.base_url = Some("http://api.example.invalid".to_owned());
    assert!(insecure.validate().is_err());
    insecure.allow_insecure_http = true;
    assert!(insecure.validate().is_ok());

    let mut loopback = profile("local", ProviderKind::Ollama);
    loopback.base_url = Some("http://127.0.0.1:11434".to_owned());
    assert!(loopback.validate().is_ok());
}

#[test]
fn capability_defaults_are_independent_and_resolution_is_deterministic()
-> Result<(), Box<dyn std::error::Error>> {
    let mut text = profile("text-main", ProviderKind::OpenAi);
    text.capabilities = vec![AiCapability::TextGeneration];
    let mut decision = profile("decision-main", ProviderKind::Anthropic);
    decision.capabilities = vec![AiCapability::Decision];

    let mut registry = ProviderRegistry {
        schema_version: ProviderRegistry::CURRENT_SCHEMA_VERSION,
        legacy_default_provider: None,
        connections: Vec::new(),
        default_providers: Default::default(),
        providers: vec![text, decision],
    };
    registry.set_default_for(AiCapability::TextGeneration, "text-main")?;
    registry.set_default_for(AiCapability::Decision, "decision-main")?;
    registry.validate()?;

    assert_eq!(registry.resolve_for(AiCapability::TextGeneration, None)?.profile.id, "text-main");
    assert_eq!(registry.resolve_for(AiCapability::Decision, None)?.profile.id, "decision-main");
    assert!(registry.resolve_for(AiCapability::Embeddings, None).is_err());
    Ok(())
}

#[test]
fn explicit_and_unique_profile_resolution_respect_the_requested_capability()
-> Result<(), Box<dyn std::error::Error>> {
    let text = profile("text-main", ProviderKind::OpenAi);
    let mut decision = profile("decision-main", ProviderKind::Anthropic);
    decision.capabilities = vec![AiCapability::Decision];
    let registry = ProviderRegistry {
        schema_version: ProviderRegistry::CURRENT_SCHEMA_VERSION,
        legacy_default_provider: None,
        connections: Vec::new(),
        default_providers: Default::default(),
        providers: vec![text, decision],
    };

    let explicit = registry.resolve_for(AiCapability::TextGeneration, Some("text-main"))?;
    assert_eq!(explicit.source, DefaultSource::Explicit);
    assert_eq!(explicit.profile.id, "text-main");

    let unique = registry.resolve_for(AiCapability::Decision, None)?;
    assert_eq!(unique.source, DefaultSource::UniqueCompatibleProfile);
    assert_eq!(unique.profile.id, "decision-main");
    assert!(registry.resolve_for(AiCapability::Decision, Some("text-main")).is_err());
    Ok(())
}

#[test]
fn resolution_rejects_a_programmatically_invalid_capability_default() {
    let text = profile("text-main", ProviderKind::OpenAi);
    let decision = {
        let mut value = profile("decision-main", ProviderKind::Anthropic);
        value.capabilities = vec![AiCapability::Decision];
        value
    };
    let registry = ProviderRegistry {
        schema_version: ProviderRegistry::CURRENT_SCHEMA_VERSION,
        legacy_default_provider: None,
        connections: Vec::new(),
        default_providers: [(AiCapability::TextGeneration, "decision-main".to_owned())]
            .into_iter()
            .collect(),
        providers: vec![text, decision],
    };
    assert!(registry.resolve_for(AiCapability::TextGeneration, None).is_err());
}

#[test]
fn capability_fallback_chain_skips_profiles_without_the_requested_capability()
-> Result<(), Box<dyn std::error::Error>> {
    let mut primary = profile("primary", ProviderKind::OpenAi);
    primary.capabilities = vec![AiCapability::TextGeneration, AiCapability::Decision];
    primary.fallback_profiles = vec!["decision-fallback".to_owned()];

    let mut decision_fallback = profile("decision-fallback", ProviderKind::Anthropic);
    decision_fallback.capabilities = vec![AiCapability::Decision];

    let text_fallback = profile("text-fallback", ProviderKind::Ollama);
    primary.fallback_profiles.push("text-fallback".to_owned());
    let registry = ProviderRegistry {
        schema_version: ProviderRegistry::CURRENT_SCHEMA_VERSION,
        legacy_default_provider: None,
        connections: Vec::new(),
        default_providers: Default::default(),
        providers: vec![primary, decision_fallback, text_fallback],
    };
    registry.validate()?;

    let text_chain = registry.fallback_chain_for("primary", AiCapability::TextGeneration)?;
    assert_eq!(
        text_chain.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(),
        vec!["primary", "text-fallback"]
    );
    let decision_chain = registry.fallback_chain_for("primary", AiCapability::Decision)?;
    assert_eq!(
        decision_chain.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(),
        vec!["primary", "decision-fallback"]
    );
    Ok(())
}

#[test]
fn fallback_validation_rejects_missing_profiles_and_cycles() {
    let mut primary = profile("primary", ProviderKind::OpenAi);
    primary.fallback_profiles = vec!["missing".to_owned()];
    let mut registry = ProviderRegistry {
        schema_version: ProviderRegistry::CURRENT_SCHEMA_VERSION,
        legacy_default_provider: None,
        connections: Vec::new(),
        default_providers: Default::default(),
        providers: vec![primary],
    };
    assert!(registry.validate().is_err());

    let mut primary = profile("primary", ProviderKind::OpenAi);
    primary.fallback_profiles = vec!["secondary".to_owned()];
    let mut secondary = profile("secondary", ProviderKind::Gemini);
    secondary.fallback_profiles = vec!["primary".to_owned()];
    registry.providers = vec![primary, secondary];
    assert!(registry.validate().is_err());
}

#[test]
fn a_credential_variable_name_is_bounded() {
    let mut named = profile("openai-main", ProviderKind::OpenAi);
    named.credential_env = Some(format!("A{}", "_".repeat(127)));
    assert!(named.validate().is_ok(), "128 caractères restent un nom");
    named.credential_env = Some(format!("A{}", "_".repeat(128)));
    assert!(named.validate().is_err(), "au-delà, c'est une clé collée, pas un nom");
}

#[test]
fn credential_resolution_prefers_keyring_then_environment_fallback()
-> Result<(), ProviderConfigError> {
    let mut profile = profile("openai-main", ProviderKind::OpenAi);
    profile.credential_env = Some("OPENAI_API_KEY".to_owned());

    assert_eq!(
        resolve_credential_sources(
            &profile,
            KeyringRead::Value("keyring-secret".to_owned()),
            Some("environment-secret".to_owned()),
        )?,
        Some("keyring-secret".to_owned()),
    );
    assert_eq!(
        resolve_credential_sources(
            &profile,
            KeyringRead::Missing,
            Some("environment-secret".to_owned())
        )?,
        Some("environment-secret".to_owned()),
    );
    assert_eq!(
        resolve_credential_sources(
            &profile,
            KeyringRead::Failed(unreachable_store()),
            Some("environment-secret".to_owned()),
        )?,
        Some("environment-secret".to_owned()),
    );
    assert_eq!(
        resolve_credential_sources(
            &profile,
            KeyringRead::Refused(elsewhere()),
            Some("environment-secret".to_owned()),
        )?,
        Some("environment-secret".to_owned()),
    );
    Ok(())
}

fn elsewhere() -> KeyTarget {
    KeyTarget { kind: ProviderKind::OpenAi, base_url: "https://ancienne.example/v1".to_owned() }
}

/// Une clé saisie pour une autre adresse n'est jamais rendue : sans variable,
/// le profil qui en a besoin le dit ; un serveur local s'en passe.
#[test]
fn a_key_bound_elsewhere_is_never_returned() {
    let openai = profile("openai-main", ProviderKind::OpenAi);
    assert_eq!(
        resolve_credential_sources(&openai, KeyringRead::Refused(elsewhere()), None),
        Err(ProviderConfigError::CredentialBoundElsewhere {
            owner: "openai-main".to_owned(),
            bound_url: "https://ancienne.example/v1".to_owned(),
            live_url: openai.effective_base_url().to_owned(),
        })
    );
    let local = profile("vllm", ProviderKind::OpenAiCompatible);
    assert_eq!(
        resolve_credential_sources(&local, KeyringRead::Refused(elsewhere()), None),
        Ok(None)
    );

    let inspection = credential_inspection(KeyringRead::Refused(elsewhere()), None, None);
    assert_eq!(inspection.keyring, CredentialKeyringStatus::BoundElsewhere);
    assert_eq!(inspection.source, CredentialSource::None);
    assert_eq!(inspection.bound_url.as_deref(), Some("https://ancienne.example/v1"));
}

#[test]
fn missing_native_credentials_are_reported_and_local_credentials_remain_optional() {
    let openai = profile("openai-main", ProviderKind::OpenAi);
    assert_eq!(
        resolve_credential_sources(&openai, KeyringRead::Missing, None),
        Err(ProviderConfigError::MissingProviderCredential("openai-main".to_owned()))
    );

    let local = profile("ollama-local", ProviderKind::Ollama);
    assert_eq!(resolve_credential_sources(&local, KeyringRead::Missing, None), Ok(None));
    assert_eq!(
        resolve_credential_sources(&local, KeyringRead::Failed(unreachable_store()), None),
        Ok(None)
    );
}

#[test]
fn credential_inspection_never_serializes_secret_values() -> Result<(), Box<dyn std::error::Error>>
{
    let inspection = credential_inspection(
        KeyringRead::Value("private-test-secret".to_owned()),
        Some("NEMO_TEST_KEY".to_owned()),
        None,
    );
    assert_eq!(inspection.source, CredentialSource::SystemKeyring);
    assert_eq!(inspection.keyring, CredentialKeyringStatus::Present);
    let serialized = serde_json::to_string(&inspection)?;
    assert!(serialized.contains("system_keyring"));
    assert!(!serialized.contains("private-test-secret"));
    Ok(())
}

#[test]
fn quota_groups_require_identical_limits_and_cannot_shadow_a_profile()
-> Result<(), Box<dyn std::error::Error>> {
    let grouped = |id: &str, rpm: u32| {
        let mut profile = profile(id, ProviderKind::Gemini);
        profile.runtime.quota_group = Some("gemini-account".to_owned());
        profile.runtime.max_requests_per_minute = Some(rpm);
        profile
    };
    let mut registry = ProviderRegistry::default();
    registry.upsert(grouped("gemini-a", 10))?;
    registry.upsert(grouped("gemini-b", 10))?;
    assert!(registry.upsert(grouped("gemini-c", 15)).is_err(), "limites divergentes refusées");

    let mut shadowing = profile("solo", ProviderKind::OpenAi);
    shadowing.runtime.quota_group = Some("gemini-a".to_owned());
    assert!(registry.upsert(shadowing).is_err(), "un groupe ne peut pas porter le nom d'un profil");
    Ok(())
}

#[test]
fn provider_timeout_is_bounded_below_the_runtime_reservation_lease() {
    let mut provider = profile("slow", ProviderKind::OpenAi);
    provider.timeout_seconds = MAX_PROVIDER_TIMEOUT_SECONDS;
    assert!(provider.validate().is_ok());
    provider.timeout_seconds = MAX_PROVIDER_TIMEOUT_SECONDS + 1;
    assert!(provider.validate().is_err());
}

#[test]
fn every_built_in_default_enum_value_parses_without_fallback() -> Result<(), ProviderConfigError> {
    let defaults = &nemo_config::defaults().ai;
    ProviderTokenizerBackend::from_str(&defaults.tokenizer.backend)?;
    ProviderTokenCountingScope::from_str(&defaults.tokenizer.counting_scope)?;
    ProviderContextAccounting::from_str(&defaults.model_contract.context_accounting)?;
    Ok(())
}

#[test]
fn anthropic_profiles_refuse_a_temperature_above_one() -> Result<(), Box<dyn std::error::Error>> {
    let mut anthropic = profile("claude-main", ProviderKind::Anthropic);
    anthropic.temperature = 1.0;
    anthropic.validate()?;
    anthropic.temperature = 1.5;
    assert!(anthropic.validate().is_err());
    let mut openai = profile("openai-main", ProviderKind::OpenAi);
    openai.temperature = 1.5;
    openai.validate()?;
    Ok(())
}

fn gemini_connection(id: &str) -> ProviderConnection {
    let mut connection = ProviderConnection::new(id.to_owned(), ProviderKind::Gemini);
    connection.credential_env = Some("GEMINI_API_KEY".to_owned());
    connection
}

#[test]
fn a_registry_without_connections_keeps_the_pre_connection_schema()
-> Result<(), Box<dyn std::error::Error>> {
    let mut registry = ProviderRegistry::default();
    registry.upsert(profile("gemini-flash", ProviderKind::Gemini))?;
    assert_eq!(
        registry.required_schema_version(),
        ProviderRegistry::PRE_CONNECTIONS_SCHEMA_VERSION
    );
    assert_eq!(registry.schema_version, ProviderRegistry::PRE_CONNECTIONS_SCHEMA_VERSION);
    registry.upsert_connection(gemini_connection("google"))?;
    assert_eq!(registry.schema_version, ProviderRegistry::CURRENT_SCHEMA_VERSION);
    assert_eq!(registry.required_schema_version(), ProviderRegistry::CURRENT_SCHEMA_VERSION);
    Ok(())
}

#[test]
fn a_confirmed_large_window_needs_the_current_schema_and_leaves_with_the_target()
-> Result<(), Box<dyn std::error::Error>> {
    let mut registry = ProviderRegistry::default();
    let mut local = profile("local", ProviderKind::Ollama);
    local.max_context_tokens = Some(131_072);
    local.large_context_confirmed = Some(131_072);
    assert!(local.large_context_is_confirmed());
    registry.upsert(local.clone())?;
    // Un Nemo antérieur refuserait ce champ : le registre annonce la v5.
    assert_eq!(registry.required_schema_version(), ProviderRegistry::CURRENT_SCHEMA_VERSION);

    // Une autre fenêtre n'est pas confirmée par l'ancienne réponse.
    local.max_context_tokens = Some(65_536);
    assert!(!local.large_context_is_confirmed());

    // Un autre modèle remet la fenêtre et sa confirmation à zéro.
    let previous = local.model_target();
    local.model = "other-model".to_owned();
    local.reset_after_target_change(&previous);
    assert_eq!(local.large_context_confirmed, None);
    Ok(())
}

#[test]
fn a_registry_with_connections_cannot_claim_the_pre_connection_schema()
-> Result<(), Box<dyn std::error::Error>> {
    let mut registry = ProviderRegistry::default();
    registry.upsert_connection(gemini_connection("google"))?;
    registry.schema_version = ProviderRegistry::PRE_CONNECTIONS_SCHEMA_VERSION;
    assert!(registry.validate().is_err());
    Ok(())
}

#[test]
fn attaching_a_profile_copies_the_connection_target_and_key_source()
-> Result<(), Box<dyn std::error::Error>> {
    let mut registry = ProviderRegistry::default();
    let mut connection =
        ProviderConnection::new("router".to_owned(), ProviderKind::OpenAiCompatible);
    connection.base_url = Some("https://router.example/v1".to_owned());
    connection.credential_env = Some("ROUTER_KEY".to_owned());
    registry.upsert_connection(connection)?;
    let mut router_best = profile("router-best", ProviderKind::OpenAiCompatible);
    router_best.base_url = Some("https://elsewhere.example/v1".to_owned());
    registry.upsert(router_best)?;
    registry.attach_connection("router-best", "router")?;
    let attached = registry.get("router-best").ok_or("profil absent")?;
    assert_eq!(attached.connection.as_deref(), Some("router"));
    assert_eq!(attached.effective_base_url(), "https://router.example/v1");
    assert_eq!(attached.credential_env.as_deref(), Some("ROUTER_KEY"));
    assert_eq!(registry.profiles_using("router").len(), 1);
    Ok(())
}

#[test]
fn a_profile_cannot_use_a_connection_of_another_kind() -> Result<(), Box<dyn std::error::Error>> {
    let mut registry = ProviderRegistry::default();
    registry.upsert_connection(gemini_connection("google"))?;
    registry.upsert(profile("claude", ProviderKind::Anthropic))?;
    assert!(registry.attach_connection("claude", "google").is_err());
    assert!(registry.get("claude").ok_or("profil absent")?.connection.is_none());
    Ok(())
}

#[test]
fn an_attached_profile_that_diverges_from_its_connection_is_rejected()
-> Result<(), Box<dyn std::error::Error>> {
    let mut registry = ProviderRegistry::default();
    registry.upsert_connection(gemini_connection("google"))?;
    registry.upsert(profile("gemini-flash", ProviderKind::Gemini))?;
    registry.attach_connection("gemini-flash", "google")?;
    let mut diverging = registry.get("gemini-flash").ok_or("profil absent")?.clone();
    diverging.credential_env = Some("OTHER_KEY".to_owned());
    assert!(registry.upsert(diverging).is_err());
    let mut unknown = profile("gemini-pro", ProviderKind::Gemini);
    unknown.connection = Some("missing".to_owned());
    assert!(registry.upsert(unknown).is_err());
    Ok(())
}

#[test]
fn updating_a_connection_retargets_its_profiles_but_never_changes_its_kind()
-> Result<(), Box<dyn std::error::Error>> {
    let mut registry = ProviderRegistry::default();
    let mut local = ProviderConnection::new("local".to_owned(), ProviderKind::Ollama);
    local.base_url = Some("http://127.0.0.1:11434".to_owned());
    registry.upsert_connection(local.clone())?;
    registry.upsert(profile("qwen", ProviderKind::Ollama))?;
    registry.attach_connection("qwen", "local")?;

    let mut qwen = registry.get("qwen").ok_or("profil absent")?.clone();
    qwen.max_context_tokens = Some(8_192);
    registry.upsert(qwen)?;

    local.base_url = Some("http://127.0.0.1:11500".to_owned());
    let change = registry.upsert_connection(local.clone())?;
    assert_eq!(change.attached, vec!["qwen".to_owned()]);
    let [report] = change.retargeted.as_slice() else {
        return Err(format!("un profil recadré attendu : {change:?}").into());
    };
    assert_eq!(report.reset, [ModelBoundValue::ContextWindow]);
    assert_eq!(registry.get("qwen").ok_or("profil absent")?.max_context_tokens, None);
    // Même adresse : rien n'est remis à zéro.
    assert!(registry.upsert_connection(local)?.retargeted.is_empty());
    assert_eq!(
        registry.get("qwen").ok_or("profil absent")?.effective_base_url(),
        "http://127.0.0.1:11500"
    );

    let other_kind = ProviderConnection::new("local".to_owned(), ProviderKind::LlamaCpp);
    let before = toml::to_string(&registry)?;
    assert!(registry.upsert_connection(other_kind).is_err());
    assert_eq!(toml::to_string(&registry)?, before, "un refus laisse le registre intact");
    Ok(())
}

#[test]
fn a_used_connection_cannot_be_removed_and_detaching_keeps_the_target()
-> Result<(), Box<dyn std::error::Error>> {
    let mut registry = ProviderRegistry::default();
    registry.upsert_connection(gemini_connection("google"))?;
    registry.upsert(profile("gemini-flash", ProviderKind::Gemini))?;
    registry.attach_connection("gemini-flash", "google")?;
    assert!(registry.remove_connection("google").is_err());

    assert_eq!(registry.detach_connection("gemini-flash")?, "google");
    assert!(registry.detach_connection("gemini-flash").is_err(), "déjà détaché");
    let detached = registry.get("gemini-flash").ok_or("profil absent")?;
    assert!(detached.connection.is_none());
    assert_eq!(detached.credential_env.as_deref(), Some("GEMINI_API_KEY"));
    registry.remove_connection("google")?;
    assert!(registry.connections.is_empty());
    Ok(())
}

#[test]
fn an_unknown_profile_or_connection_is_named_for_what_it_is() {
    let mut registry = ProviderRegistry::default();
    assert_eq!(
        registry.remove("x").map_err(|error| error.to_string()),
        Err("profil fournisseur `x` introuvable ; `nemo config providers list` montre les profils"
            .to_owned())
    );
    let message = registry.remove_connection("x").err().map(|error| error.to_string());
    assert_eq!(
        message.as_deref(),
        Some("connexion `x` introuvable ; crée-la avec `nemo config providers connections add`")
    );
    let message = registry.attach_connection("p", "x").err().map(|error| error.to_string());
    assert!(message.is_some_and(|message| message.starts_with("connexion `x` introuvable")));
}

#[test]
fn requiring_an_unknown_profile_names_the_listing_command() {
    let mut registry = ProviderRegistry::default();
    let message = registry.require("zz").err().map(|error| error.to_string());
    assert_eq!(
        message.as_deref(),
        Some(
            "profil fournisseur `zz` introuvable ; `nemo config providers list` montre les profils"
        )
    );
    assert!(registry.require_mut("zz").is_err());
}

#[test]
fn openai_compatible_connections_require_an_explicit_url() {
    let connection = ProviderConnection::new("router".to_owned(), ProviderKind::OpenAiCompatible);
    assert!(connection.validate().is_err());
}

#[test]
fn an_attached_profile_reads_the_connection_keyring_entry_never_its_own()
-> Result<(), Box<dyn std::error::Error>> {
    let mut own = profile("google", ProviderKind::Gemini);
    assert_eq!(profile_keyring_account(&own)?, "provider:google");
    own.connection = Some("google".to_owned());
    assert_eq!(profile_keyring_account(&own)?, "connection:google");
    Ok(())
}

#[test]
fn retiring_a_profile_prunes_defaults_and_fallback_chains() -> Result<(), Box<dyn std::error::Error>>
{
    let mut registry = ProviderRegistry::default();
    let mut main = ProviderProfile::new("main".to_owned(), ProviderKind::Ollama, "a".to_owned());
    main.fallback_profiles = vec!["backup".to_owned()];
    registry.upsert(ProviderProfile::new(
        "backup".to_owned(),
        ProviderKind::Ollama,
        "b".to_owned(),
    ))?;
    registry.upsert(main)?;
    registry.set_default_for(AiCapability::TextGeneration, "backup")?;
    let retired = registry.retire_profile("backup")?;
    assert_eq!(retired.cleared_defaults, [AiCapability::TextGeneration]);
    assert_eq!(retired.pruned_fallbacks, ["main"]);
    assert!(registry.get("backup").is_none());
    assert!(registry.get("main").is_some_and(|profile| profile.fallback_profiles.is_empty()));
    assert!(registry.retire_profile("backup").is_err());
    Ok(())
}

#[test]
fn values_written_by_a_refresh_require_the_connections_schema() {
    let mut registry = ProviderRegistry::default();
    let mut profile = ProviderProfile::new("p".to_owned(), ProviderKind::Ollama, "m".to_owned());
    registry.providers.push(profile.clone());
    assert_eq!(
        registry.required_schema_version(),
        ProviderRegistry::PRE_CONNECTIONS_SCHEMA_VERSION
    );
    profile.discovered.max_context_tokens = Some(8_192);
    registry.providers[0] = profile;
    assert_eq!(registry.required_schema_version(), ProviderRegistry::CURRENT_SCHEMA_VERSION);
}

/// Un profil qui sert un modèle précis, avec des valeurs propres à ce modèle et
/// des choix de l'utilisateur.
fn described(model: &str) -> ProviderProfile {
    let mut profile = profile("cloud", ProviderKind::OpenAi);
    profile.model = model.to_owned();
    profile.capabilities = vec![AiCapability::Transcription];
    profile.max_context_tokens = Some(128_000);
    profile.max_input_tokens = Some(100_000);
    profile.max_supported_output_tokens = Some(16_000);
    profile.model_contract.context_utilization_percent = 70;
    profile.structured_output_mode = ProviderStructuredOutputMode::JsonObject;
    profile.pricing = Some(ProviderPricing {
        version: "2026-12".to_owned(),
        currency: "EUR".to_owned(),
        input_per_million: 1.0,
        output_per_million: 2.0,
    });
    // Quota par minute venu d'un rafraîchissement, quota journalier saisi à la main.
    profile.runtime.max_requests_per_minute = Some(15);
    profile.runtime.max_requests_per_day = Some(1_000);
    profile.discovered.max_requests_per_minute = Some(15);
    profile.discovered.max_context_tokens = Some(128_000);
    profile.discovered.refreshed_at = Some("2026-12-01T00:00:00Z".to_owned());
    profile.retry_policy.max_attempts = 5;
    profile.fallback_profiles = vec!["local".to_owned()];
    profile.timeout_seconds = 300;
    profile.temperature = 0.7;
    profile.runtime.max_concurrent_requests = 3;
    profile
}

#[test]
fn a_target_change_resets_only_what_described_the_former_target() {
    let mut profile = described("gpt-a");
    let previous = profile.model_target();
    profile.model = "gpt-b".to_owned();
    let Some(report) = profile.reset_after_target_change(&previous) else {
        panic!("le modèle a changé : un compte rendu est attendu");
    };
    assert_eq!(report.previous.model, "gpt-a");
    assert_eq!(report.target.model, "gpt-b");
    assert_eq!(
        report.reset,
        [
            ModelBoundValue::Capabilities,
            ModelBoundValue::ContextWindow,
            ModelBoundValue::InputLimit,
            ModelBoundValue::OutputLimit,
            ModelBoundValue::ModelContract,
            ModelBoundValue::RefreshedQuotas,
            ModelBoundValue::RefreshedValues,
            ModelBoundValue::Pricing,
            ModelBoundValue::StructuredOutputMode,
        ]
    );
    let defaults =
        ProviderProfile::new("cloud".to_owned(), ProviderKind::OpenAi, "gpt-b".to_owned());
    assert_eq!(profile.capabilities, defaults.capabilities);
    assert_eq!(profile.model_contract, defaults.model_contract);
    assert_eq!(profile.runtime.max_requests_per_minute, defaults.runtime.max_requests_per_minute);
    assert!(profile.discovered.is_empty() && profile.pricing.is_none());

    // Les choix de l'utilisateur restent, quota manuel compris.
    let kept = described("gpt-a");
    assert_eq!(profile.runtime.max_requests_per_day, Some(1_000));
    assert_eq!(profile.retry_policy, kept.retry_policy);
    assert_eq!(profile.fallback_profiles, kept.fallback_profiles);
    assert_eq!(profile.timeout_seconds, 300);
    assert!((profile.temperature - 0.7).abs() < f32::EPSILON);
    assert_eq!(profile.runtime.max_concurrent_requests, 3);
    assert_eq!(profile.token_budget_ratios, kept.token_budget_ratios);
}

#[test]
fn an_unchanged_target_keeps_everything() {
    let mut profile = described("gpt-a");
    let previous = profile.model_target();
    profile.temperature = 0.2;
    assert!(profile.reset_after_target_change(&previous).is_none());
    assert_eq!(profile.pricing, described("gpt-a").pricing);
    assert!(!profile.discovered.is_empty());
}

/// Une valeur saisie à la main n'appartient plus au rafraîchissement, même égale
/// à ce qu'il avait écrit ; les autres gardent leur origine.
#[test]
fn an_explicit_value_leaves_the_refresh_alone_for_that_field_only() {
    use crate::{RefreshField, ValueOrigin};
    let mut profile = described("gpt-a");
    assert_eq!(RefreshField::MaxContextTokens.origin(&profile), ValueOrigin::Discovered);
    RefreshField::MaxContextTokens.forget(&mut profile);
    assert_eq!(RefreshField::MaxContextTokens.origin(&profile), ValueOrigin::Manual);
    assert_eq!(RefreshField::MaxRequestsPerMinute.origin(&profile), ValueOrigin::Discovered);
    assert!(profile.discovered.refreshed_at.is_some());
    RefreshField::MaxRequestsPerMinute.forget(&mut profile);
    assert!(profile.discovered.is_empty(), "la date part avec la dernière valeur");
}

#[test]
fn attaching_to_another_address_resets_the_profile() -> Result<(), Box<dyn std::error::Error>> {
    let mut registry = ProviderRegistry::default();
    let mut proxy = ProviderConnection::new("proxy".to_owned(), ProviderKind::OpenAi);
    proxy.base_url = Some("https://proxy.example/v1".to_owned());
    registry.upsert_connection(proxy)?;
    registry
        .upsert_connection(ProviderConnection::new("openai".to_owned(), ProviderKind::OpenAi))?;
    let mut cloud = described("gpt-a");
    cloud.capabilities = vec![AiCapability::TextGeneration];
    cloud.fallback_profiles.clear();
    registry.upsert(cloud)?;
    assert!(registry.attach_connection("cloud", "openai")?.is_none(), "même adresse");
    registry.detach_connection("cloud")?;
    let report = registry.attach_connection("cloud", "proxy")?.ok_or("adresse changée")?;
    assert!(report.reset.contains(&ModelBoundValue::Pricing), "{report:?}");
    assert_eq!(registry.get("cloud").ok_or("profil absent")?.max_context_tokens, None);
    Ok(())
}

#[test]
fn model_ids_follow_one_rule_for_the_prompt_the_probe_and_the_profile() {
    let long = "m".repeat(257);
    let accepted = [
        (ProviderKind::OpenAi, "gpt-5.1"),
        (ProviderKind::Ollama, "qwen3:8b"),
        (ProviderKind::OpenAiCompatible, "org/model with space"),
        (ProviderKind::Gemini, "gemini-2.5-pro"),
    ];
    for (kind, id) in accepted {
        assert!(validate_model_id(kind, id).is_ok(), "{id}");
    }
    let refused = [
        (ProviderKind::OpenAi, ""),
        (ProviderKind::OpenAi, "   "),
        (ProviderKind::OpenAi, "gpt\u{7}"),
        (ProviderKind::OpenAi, long.as_str()),
        (ProviderKind::Gemini, "models/gemini"),
        (ProviderKind::Gemini, "gemini pro"),
    ];
    for (kind, id) in refused {
        assert!(validate_model_id(kind, id).is_err(), "{id:?}");
        let profile = ProviderProfile::new("p-main".to_owned(), kind, id.to_owned());
        assert!(profile.validate().is_err(), "{id:?}");
    }
}

#[test]
fn environment_variable_names_are_checked_for_the_prompt() {
    assert!(is_valid_environment_name("GEMINI_API_KEY"));
    assert!(is_valid_environment_name("_KEY2"));
    assert!(!is_valid_environment_name(""));
    assert!(!is_valid_environment_name("gemini_key"));
    assert!(!is_valid_environment_name("1KEY"));
    assert!(!is_valid_environment_name("MA CLE"));
}

#[test]
fn a_bad_variable_name_is_refused_with_the_option_the_user_typed() {
    let mut connection = gemini_connection("google");
    connection.credential_env = Some("bad-name".to_owned());
    let mut profile = profile("gemini-main", ProviderKind::Gemini);
    profile.credential_env = Some("bad-name".to_owned());
    for message in [
        connection.validate().err().map(|error| error.to_string()),
        profile.validate().err().map(|error| error.to_string()),
    ] {
        let message = message.unwrap_or_default();
        assert!(message.contains("(--api-key-env)"), "{message}");
        assert!(!message.contains("credential_env"), "{message}");
    }
}

#[test]
fn an_oversized_runtime_limit_names_the_option_the_user_typed() {
    let config = ProviderRuntimeConfig {
        max_tokens_per_minute: Some(u64::MAX),
        ..ProviderRuntimeConfig::default()
    };
    let message = config.validate().err().map(|error| error.to_string()).unwrap_or_default();
    assert!(message.contains("--tpm"), "{message}");
    let config = ProviderRuntimeConfig {
        cooldown_base_seconds: u64::MAX,
        ..ProviderRuntimeConfig::default()
    };
    let message = config.validate().err().map(|error| error.to_string()).unwrap_or_default();
    assert!(message.contains("--cooldown-base-seconds"), "{message}");
}

#[test]
fn runtime_limits_above_the_toml_integer_range_are_refused() {
    for change in [
        |config: &mut ProviderRuntimeConfig, value| config.max_tokens_per_minute = Some(value),
        |config: &mut ProviderRuntimeConfig, value| config.cooldown_max_seconds = value,
        |config: &mut ProviderRuntimeConfig, value| config.max_tokens_per_day = Some(value),
        |config: &mut ProviderRuntimeConfig, value| config.max_quota_wait_seconds = Some(value),
    ] {
        let mut config = ProviderRuntimeConfig::default();
        change(&mut config, u64::MAX);
        assert!(config.validate().is_err());
        let mut config = ProviderRuntimeConfig::default();
        change(&mut config, i64::MAX as u64);
        assert!(config.validate().is_ok());
    }
    let config = ProviderRuntimeConfig {
        cooldown_base_seconds: u64::MAX,
        cooldown_max_seconds: u64::MAX,
        ..ProviderRuntimeConfig::default()
    };
    assert!(config.validate().is_err());
}

fn validation_message(profile: &ProviderProfile) -> String {
    let Err(error) = profile.validate() else { panic!("le profil doit être refusé") };
    error.to_string()
}

#[test]
fn a_refused_limit_names_its_option_and_the_received_value() {
    let mut contract = profile("p", ProviderKind::OpenAi);
    contract.model_contract.context_utilization_percent = 150;
    let message = validation_message(&contract);
    assert!(message.contains("--context-utilization-percent"), "{message}");
    assert!(message.contains("reçu 150"), "{message}");
    assert!(!message.contains("output_utilization"), "une seule règle par message : {message}");

    let mut uncertain = profile("p", ProviderKind::OpenAi);
    uncertain.model_contract.tokenizer.backend = ProviderTokenizerBackend::ProviderEstimate;
    uncertain.model_contract.tokenizer.uncertainty_percent = 90;
    uncertain.model_contract.max_estimation_error_percent = 10;
    let message = validation_message(&uncertain);
    assert!(message.contains("--uncertainty-percent"), "{message}");
    assert!(message.contains("--max-estimation-error-percent"), "{message}");
    assert!(message.contains("90 % et 10 %"), "{message}");

    let mut retry = profile("p", ProviderKind::OpenAi);
    retry.retry_policy.jitter_percent = 150;
    let message = validation_message(&retry);
    assert!(message.contains("--jitter-percent") && message.contains("reçu 150"), "{message}");

    let mut ratios = profile("p", ProviderKind::OpenAi);
    ratios.token_budget_ratios.single_shot_input_context_divisor = 0;
    let message = validation_message(&ratios);
    assert!(message.contains("--single-shot-input-context-divisor"), "{message}");
    assert!(!message.contains("map_input"), "{message}");

    let mut runtime = profile("p", ProviderKind::OpenAi);
    runtime.runtime.max_requests_per_minute = Some(0);
    let message = validation_message(&runtime);
    assert!(message.contains("--rpm") && message.contains("--clear-rpm"), "{message}");

    let mut capacity = profile("p", ProviderKind::OpenAi);
    capacity.max_context_tokens = Some(0);
    capacity.max_input_tokens = Some(5);
    let message = validation_message(&capacity);
    assert!(
        message.contains("--max-context-tokens") && !message.contains("--max-input"),
        "{message}"
    );
}

#[test]
fn output_capacity_and_reserve_refusals_name_options_and_values() {
    let mut zero = profile("p", ProviderKind::OpenAi);
    zero.max_supported_output_tokens = Some(0);
    let message = validation_message(&zero);
    assert!(
        message.contains("--max-output-capacity-tokens") && message.contains("reçu 0"),
        "{message}"
    );

    let mut reserved = profile("p", ProviderKind::OpenAi);
    reserved.max_context_tokens = Some(1000);
    reserved.max_supported_output_tokens = Some(500);
    reserved.model_contract.context_safety_reserve_tokens = 5000;
    let Err(error) = reserved.token_budgets() else { panic!("budget nul attendu") };
    let message = error.to_string();
    assert!(message.contains("--context-safety-reserve-tokens 5000"), "{message}");
    assert!(message.contains("--max-context-tokens 1000"), "{message}");

    let mut output = profile("p", ProviderKind::OpenAi);
    output.max_context_tokens = Some(1000);
    output.max_supported_output_tokens = Some(500);
    output.model_contract.output_safety_reserve_tokens = 500;
    let Err(error) = output.token_budgets() else { panic!("budget nul attendu") };
    let message = error.to_string();
    assert!(message.contains("--output-safety-reserve-tokens 500"), "{message}");
}

#[test]
fn undeclared_limits_advice_carries_the_profile_identifier() {
    let gemini = profile("mon-profil", ProviderKind::Gemini);
    let Err(error) = gemini.token_budgets() else { panic!("limites non déclarées") };
    let message = error.to_string();
    assert!(message.contains("--profile mon-profil --no-probe"), "{message}");
    assert!(!message.contains("<profil>"), "{message}");
    let ollama = profile("local", ProviderKind::Ollama);
    assert!(ollama.declare_limits_advice().contains("set-context-limit local"));
}

#[test]
fn an_invalid_pricing_names_the_profile_the_cause_and_the_command() {
    let mut cloud = profile("cloud", ProviderKind::OpenAi);
    cloud.pricing = Some(ProviderPricing {
        version: "2026-12".to_owned(),
        currency: "eur".to_owned(),
        input_per_million: 1.0,
        output_per_million: 2.0,
    });
    let message = cloud.validate().err().map(|error| error.to_string()).unwrap_or_default();
    assert!(message.contains("profil `cloud`"), "{message}");
    assert!(message.contains("devise `eur`"), "{message}");
    assert!(message.contains("`[providers.providers.pricing]`"), "{message}");
    assert!(message.contains("`ai/providers.toml`"), "{message}");
    assert!(!message.contains("--clear"), "{message}");
    assert!(!message.contains("pricing exige"), "{message}");

    cloud.pricing = Some(ProviderPricing {
        version: "2026-12".to_owned(),
        currency: "EUR".to_owned(),
        input_per_million: -1.0,
        output_per_million: 2.0,
    });
    let message = cloud.validate().err().map(|error| error.to_string()).unwrap_or_default();
    assert!(message.contains("prix doivent être"), "{message}");
}
