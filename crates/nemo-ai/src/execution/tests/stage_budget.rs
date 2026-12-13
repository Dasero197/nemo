//! Tests du moteur d'exécution : stage budget.
use super::*;

#[test]
fn stage_specific_input_budget_is_enforced() -> Result<(), Box<dyn std::error::Error>> {
    let mut profile = ProviderProfile::new(
        "test-profile".to_owned(),
        crate::ProviderKind::Ollama,
        "test-model".to_owned(),
    );
    profile.max_context_tokens = Some(8_192);
    profile.max_input_tokens = Some(8_192);
    profile.max_supported_output_tokens = Some(2_048);

    let request = StructuredRequest {
        model: "test-model".to_owned(),
        prompt_version: "test-v1".to_owned(),
        system_prompt: "You are a careful structured-output assistant.".to_owned(),
        user_prompt: "Analyse the supplied material. ".repeat(128),
        response_schema: serde_json::json!({"type": "object"}),
        temperature: 0.0,
        max_output_tokens: 128,
    };
    let (_, accounting, _) = BudgetEngine::safe_structured_request(&profile, &request)?;
    let required = u32::try_from(accounting.upper_bound_total_tokens)?;
    assert!(required > 1);

    let mut tokenizer = LocalTokenizer::new();
    assert!(
        !safe_request_with_stage_budgets(&profile, &request, &mut tokenizer, required - 1, 0,)?
    );

    let mut tokenizer = LocalTokenizer::new();
    assert!(safe_request_with_stage_budgets(&profile, &request, &mut tokenizer, required, 0,)?);
    Ok(())
}
