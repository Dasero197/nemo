//! Construction des endpoints et payloads propres aux protocoles LLM.

use serde_json::{Value, json};

use crate::{ProviderKind, ProviderProfile, ProviderStructuredOutputMode, StructuredRequest};

pub(super) fn endpoint(profile: &ProviderProfile) -> String {
    let base = profile.effective_base_url();
    match profile.kind {
        ProviderKind::Anthropic => format!("{base}/v1/messages"),
        ProviderKind::Gemini => format!("{base}/models/{}:generateContent", profile.model),
        ProviderKind::OpenAi | ProviderKind::OpenAiCompatible => {
            format!("{base}/chat/completions")
        }
        ProviderKind::Ollama => format!("{base}/api/chat"),
        ProviderKind::LlamaCpp if base.ends_with("/v1") => {
            format!("{base}/chat/completions")
        }
        ProviderKind::LlamaCpp => format!("{base}/v1/chat/completions"),
    }
}

pub(super) fn request_payload(
    profile: &ProviderProfile,
    request: &StructuredRequest,
    schema: &Value,
    output_mode: ProviderStructuredOutputMode,
) -> Value {
    let output_mode = match output_mode {
        ProviderStructuredOutputMode::ProtocolDefault => {
            profile.kind.default_structured_output_mode()
        }
        explicit => explicit,
    };
    match profile.kind {
        ProviderKind::Anthropic => json!({
            "model": request.model,
            "max_tokens": request.max_output_tokens,
            "temperature": request.temperature,
            "system": request.system_prompt,
            "messages": [{"role": "user", "content": request.user_prompt}],
            "output_config": {
                "format": {
                    "type": "json_schema",
                    "schema": schema
                }
            }
        }),
        ProviderKind::Gemini => {
            let mut generation_config = json!({
                "temperature": request.temperature,
                "maxOutputTokens": request.max_output_tokens,
                "responseMimeType": "application/json"
            });
            if output_mode == ProviderStructuredOutputMode::JsonSchema {
                generation_config["responseJsonSchema"] = schema.clone();
            }
            json!({
                "systemInstruction": {"parts": [{"text": system_prompt(request, output_mode)}]},
                "contents": [{"role": "user", "parts": [{"text": request.user_prompt}]}],
                "generationConfig": generation_config
            })
        }
        ProviderKind::OpenAi => json!({
            "model": request.model,
            "messages": [
                {"role": "system", "content": system_prompt(request, output_mode)},
                {"role": "user", "content": request.user_prompt}
            ],
            "temperature": request.temperature,
            "max_completion_tokens": request.max_output_tokens,
            "stream": false,
            "response_format": chat_response_format(output_mode, schema)
        }),
        ProviderKind::LlamaCpp => json!({
            "model": request.model,
            "messages": [
                {"role": "system", "content": system_prompt(request, output_mode)},
                {"role": "user", "content": request.user_prompt}
            ],
            "temperature": request.temperature,
            "max_tokens": request.max_output_tokens,
            "stream": false,
            "response_format": chat_response_format(output_mode, schema)
        }),
        ProviderKind::OpenAiCompatible => json!({
            "model": request.model,
            "messages": [
                {"role": "system", "content": system_prompt(request, output_mode)},
                {"role": "user", "content": request.user_prompt}
            ],
            "temperature": request.temperature,
            "max_tokens": request.max_output_tokens,
            "stream": false,
            "response_format": chat_response_format(output_mode, schema)
        }),
        ProviderKind::Ollama => {
            let mut options = json!({
                "temperature": request.temperature,
                "num_predict": request.max_output_tokens
            });
            // Sans `num_ctx`, Ollama applique le contexte par défaut de son serveur, souvent
            // bien plus petit que celui du modèle, et tronque l'entrée sans erreur. La fenêtre
            // déclarée du profil est celle sur laquelle Nemo planifie ses budgets.
            if let Some(context) = profile.max_context_tokens {
                options["num_ctx"] = json!(context);
            }
            json!({
                "model": request.model,
                "messages": [
                    {"role": "system", "content": system_prompt(request, output_mode)},
                    {"role": "user", "content": request.user_prompt}
                ],
                "format": match output_mode {
                    ProviderStructuredOutputMode::JsonSchema => schema.clone(),
                    ProviderStructuredOutputMode::JsonObject => Value::String("json".to_owned()),
                    ProviderStructuredOutputMode::ProtocolDefault => schema.clone(),
                },
                "stream": false,
                "options": options
            })
        }
    }
}

fn chat_response_format(output_mode: ProviderStructuredOutputMode, schema: &Value) -> Value {
    match output_mode {
        ProviderStructuredOutputMode::JsonSchema => json!({
            "type": "json_schema",
            "json_schema": {
                "name": "nemo_structured_output",
                "strict": true,
                "schema": schema
            }
        }),
        ProviderStructuredOutputMode::JsonObject => json!({"type": "json_object"}),
        ProviderStructuredOutputMode::ProtocolDefault => json!({
            "type": "json_schema",
            "json_schema": {
                "name": "nemo_structured_output",
                "strict": true,
                "schema": schema
            }
        }),
    }
}

fn system_prompt(request: &StructuredRequest, output_mode: ProviderStructuredOutputMode) -> String {
    if output_mode == ProviderStructuredOutputMode::JsonObject {
        format!(
            "{}\n\nLe JSON doit respecter ce schéma JSON. Le consommateur reste responsable de la validation sémantique du résultat :\n{}",
            request.system_prompt, request.response_schema
        )
    } else {
        request.system_prompt.clone()
    }
}
