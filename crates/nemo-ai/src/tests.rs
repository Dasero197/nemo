use crate::{
    AiCapability, ProviderConfigError, ProviderKind, ProviderProfile, StructuredRequest,
    StructuredResponse,
};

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
fn missing_capability_default_names_the_capability_and_the_command_that_adds_a_profile() {
    let registry = crate::ProviderRegistry::default();
    let Err(error) = registry.resolve_for(AiCapability::Transcription, None) else {
        panic!("an empty registry cannot resolve a capability");
    };
    assert_eq!(error, ProviderConfigError::NoCompatibleProfile(AiCapability::Transcription));
    let text = error.to_string();
    assert!(!text.contains("introuvable"), "{text}");
    assert!(text.contains("la capacité `transcription`"), "{text}");
    assert!(text.contains("nemo config providers add"), "{text}");
    assert!(text.contains("--capability <capacité>"), "{text}");
}

#[test]
fn undeclared_model_limits_name_the_commands_that_declare_them() {
    let profile = ProviderProfile::new("p1".to_owned(), ProviderKind::Ollama, "m".to_owned());
    let Err(error) = profile.token_budgets() else {
        panic!("a profile without limits has no budgets");
    };
    let text = error.to_string();
    assert!(text.contains("`p1`"), "{text}");
    assert!(!text.contains("providers refresh"), "{text}");
    assert!(
        text.contains("nemo config providers set-context-limit <profil> --tokens <n>"),
        "{text}"
    );
    assert!(text.contains("nemo config providers set-model-limits <profil>"), "{text}");
}

#[test]
fn undeclared_model_limits_offer_refresh_only_where_the_provider_publishes_them() {
    let profile = ProviderProfile::new("g1".to_owned(), ProviderKind::Gemini, "m".to_owned());
    let Err(error) = profile.token_budgets() else {
        panic!("a profile without limits has no budgets");
    };
    let text = error.to_string();
    assert!(text.contains("nemo config providers refresh --profile <profil> --no-probe"), "{text}");
    let profile = ProviderProfile::new("o1".to_owned(), ProviderKind::OpenAi, "m".to_owned());
    let Err(error) = profile.token_budgets() else {
        panic!("a profile without limits has no budgets");
    };
    let text = error.to_string();
    assert!(!text.contains("providers refresh"), "{text}");
    assert!(text.contains("nemo config providers set-model-limits <profil>"), "{text}");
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

#[test]
fn an_overloaded_provider_is_transient_like_a_503() {
    use crate::{LlmError, LlmFailureKind};
    for status in [503, 529] {
        let error =
            LlmError::ProviderHttpStatus { status, retry_after: None, message: String::new() };
        assert!(error.is_retryable(), "{status}");
        assert!(error.is_fallback_eligible(), "{status}");
        assert_eq!(error.failure_kind().1, LlmFailureKind::Unavailable, "{status}");
        assert_eq!(error.safe_failure_code(), format!("HTTP {status}"));
    }
}

#[test]
fn rejected_keys_missing_models_and_unreadable_replies_have_their_own_failure_kind() {
    use crate::{LlmError, LlmFailureKind};
    let http =
        |status| LlmError::ProviderHttpStatus { status, retry_after: None, message: String::new() };
    assert_eq!(http(401).failure_kind().1, LlmFailureKind::CredentialRejected);
    assert_eq!(http(403).failure_kind().1, LlmFailureKind::CredentialRejected);
    assert_eq!(http(404).failure_kind().1, LlmFailureKind::ModelNotFound);
    assert_eq!(
        LlmError::InvalidResponse("réponse bloquée par le fournisseur (SAFETY)".to_owned())
            .failure_kind()
            .1,
        LlmFailureKind::Blocked
    );
    assert_eq!(
        LlmError::unreadable_response("réponse HTTP non JSON").failure_kind().1,
        LlmFailureKind::InvalidResponse
    );
    assert_eq!(
        LlmError::InvalidResponse("JSON des questions non conforme : champ absent".to_owned())
            .failure_kind()
            .1,
        LlmFailureKind::Other
    );
    assert_eq!(LlmError::Transport("coupé".to_owned()).failure_kind().1, LlmFailureKind::Transport);
    let wait = |quota| {
        LlmError::ProviderQuotaWaitExceeded {
            profile_id: "p".to_owned(),
            quota,
            retry_after_ms: 5_000,
        }
        .failure_kind()
        .1
    };
    assert_eq!(wait("cooldown"), LlmFailureKind::CoolingDown { retry_after_ms: 5_000 });
    assert_eq!(
        wait("rpm"),
        LlmFailureKind::QuotaWait { quota: "rpm", retry_after_ms: Some(5_000) }
    );
    assert_eq!(
        wait("concurrency"),
        LlmFailureKind::QuotaWait { quota: "concurrency", retry_after_ms: None }
    );
    assert_eq!(
        LlmError::InvalidResponse("réponse tronquée par le fournisseur (length)".to_owned())
            .failure_kind()
            .1,
        LlmFailureKind::OutputTruncated
    );
}
