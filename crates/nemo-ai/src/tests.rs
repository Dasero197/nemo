use crate::{AiCapability, ProviderKind, ProviderProfile, StructuredRequest, StructuredResponse};

#[test]
fn capability_names_are_stable_and_functional() {
    assert_eq!(AiCapability::TextGeneration.as_str(), "text_generation");
    assert_eq!(AiCapability::Decision.as_str(), "decision");
    assert_eq!(AiCapability::Transcription.as_str(), "transcription");
    assert_eq!(AiCapability::Embeddings.as_str(), "embeddings");
}

#[test]
fn legacy_provider_profile_defaults_to_text_generation() -> Result<(), Box<dyn std::error::Error>> {
    let profile: ProviderProfile =
        serde_json::from_str(r#"{"id":"legacy-model","kind":"ollama","model":"qwen"}"#)?;
    assert_eq!(profile.capabilities, vec![AiCapability::TextGeneration]);
    Ok(())
}

#[test]
fn one_profile_can_declare_multiple_capabilities() {
    let mut profile =
        ProviderProfile::new("local-model".to_owned(), ProviderKind::Ollama, "qwen".to_owned());
    profile.capabilities = vec![AiCapability::TextGeneration, AiCapability::Decision];
    assert!(profile.supports(AiCapability::TextGeneration));
    assert!(profile.supports(AiCapability::Decision));
    assert!(!profile.supports(AiCapability::Transcription));
}

#[test]
fn provider_defaults_are_independent_by_capability() {
    use crate::ProviderRegistry;

    let mut text =
        ProviderProfile::new("text-main".to_owned(), ProviderKind::Ollama, "qwen-text".to_owned());
    text.capabilities = vec![AiCapability::TextGeneration];
    let mut judge = ProviderProfile::new(
        "judge-main".to_owned(),
        ProviderKind::OpenAiCompatible,
        "judge-model".to_owned(),
    );
    judge.capabilities = vec![AiCapability::Decision];

    let mut registry = ProviderRegistry::default();
    assert!(registry.upsert(text).is_ok());
    assert!(registry.upsert(judge).is_ok());
    assert!(registry.set_default_for(AiCapability::TextGeneration, "text-main").is_ok());
    assert!(registry.set_default_for(AiCapability::Decision, "judge-main").is_ok());

    let text_default = registry.resolve_for(AiCapability::TextGeneration, None);
    let decision_default = registry.resolve_for(AiCapability::Decision, None);
    assert!(matches!(text_default, Ok(value) if value.profile.id == "text-main"));
    assert!(matches!(decision_default, Ok(value) if value.profile.id == "judge-main"));
}

#[test]
fn reduce_fan_in_is_derived_from_profile_ratios_and_has_a_safe_minimum()
-> Result<(), Box<dyn std::error::Error>> {
    let mut profile = ProviderProfile::new(
        "reduce-budget".to_owned(),
        ProviderKind::Ollama,
        "test-model".to_owned(),
    );
    profile.max_context_tokens = Some(1_048_576);
    profile.max_input_tokens = Some(1_048_576);
    profile.max_supported_output_tokens = Some(65_536);
    profile.token_budget_ratios.reduce_input_context_divisor = 8;

    // Contrat des ratios : (32 * 2) / 8 / 2 = 4.
    assert_eq!(profile.token_budgets()?.reduce_max_children, 4);

    profile.token_budget_ratios.reduce_input_context_divisor = 4;
    assert_eq!(profile.token_budgets()?.reduce_max_children, 8);

    profile.token_budget_ratios.reduce_fan_in_divisor = u32::MAX;
    assert_eq!(profile.token_budgets()?.reduce_max_children, 2);
    Ok(())
}

#[test]
fn structured_response_without_profile_id_remains_backward_compatible() {
    let raw = r#"{"provider_id":"openai","model":"model-a","output_text":"{}","raw_response":null,"usage":null}"#;
    let parsed = serde_json::from_str::<StructuredResponse>(raw);
    assert!(parsed.as_ref().is_ok_and(|response| response.provider_profile_id.is_none()));
    assert!(parsed.is_ok_and(|response| response.validate_for("openai", "model-a").is_ok()));
}

#[test]
fn provider_response_must_match_requested_identity_and_size() {
    let response = StructuredResponse {
        provider_id: "ollama".to_owned(),
        provider_profile_id: None,
        model: "gemma-local".to_owned(),
        output_text: "{}".to_owned(),
        raw_response: None,
        usage: None,
        finish_reason: None,
    };
    assert!(response.validate_for("ollama", "gemma-local").is_ok());
    assert!(response.validate_for("other", "gemma-local").is_err());
}

#[test]
fn structured_request_rejects_invalid_bounds() {
    let request = StructuredRequest {
        model: "model-a".to_owned(),
        prompt_version: "digest-v6".to_owned(),
        system_prompt: "system".to_owned(),
        user_prompt: "user".to_owned(),
        response_schema: serde_json::json!({"type": "object"}),
        temperature: 0.2,
        max_output_tokens: 4_096,
    };
    assert!(request.validate().is_ok());
    let mut invalid = request;
    invalid.temperature = f32::NAN;
    assert!(invalid.validate().is_err());
}
