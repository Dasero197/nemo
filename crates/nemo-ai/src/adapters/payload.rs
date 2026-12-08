//! Construction des endpoints et payloads propres aux protocoles LLM.

use serde_json::{Value, json};

use crate::{ProviderKind, ProviderProfile, StructuredRequest};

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
) -> Value {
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
        ProviderKind::Gemini => json!({
            "systemInstruction": {"parts": [{"text": request.system_prompt}]},
            "contents": [{"role": "user", "parts": [{"text": request.user_prompt}]}],
            "generationConfig": {
                "temperature": request.temperature,
                "maxOutputTokens": request.max_output_tokens,
                "responseFormat": {
                    "text": {
                        "mimeType": "APPLICATION_JSON",
                        "schema": schema
                    }
                }
            }
        }),
        ProviderKind::OpenAi => json!({
            "model": request.model,
            "messages": [
                {"role": "system", "content": request.system_prompt},
                {"role": "user", "content": request.user_prompt}
            ],
            "temperature": request.temperature,
            "max_completion_tokens": request.max_output_tokens,
            "stream": false,
            "response_format": {
                "type": "json_schema",
                "json_schema": {
                    "name": "nemo_structured_output",
                    "strict": true,
                    "schema": schema
                }
            }
        }),
        ProviderKind::LlamaCpp => json!({
            "model": request.model,
            "messages": [
                {"role": "system", "content": request.system_prompt},
                {"role": "user", "content": request.user_prompt}
            ],
            "temperature": request.temperature,
            "max_tokens": request.max_output_tokens,
            "stream": false,
            "response_format": {
                "type": "json_schema",
                "json_schema": {
                    "name": "nemo_structured_output",
                    "strict": true,
                    "schema": schema
                }
            }
        }),
        ProviderKind::OpenAiCompatible => {
            let system = format!(
                "{}\n\nLe JSON doit respecter ce schéma JSON. Nemo validera aussi localement chaque champ et chaque provenance :\n{}",
                request.system_prompt, request.response_schema
            );
            json!({
                "model": request.model,
                "messages": [
                    {"role": "system", "content": system},
                    {"role": "user", "content": request.user_prompt}
                ],
                "temperature": request.temperature,
                "max_tokens": request.max_output_tokens,
                "stream": false,
                "response_format": {"type": "json_object"}
            })
        }
        ProviderKind::Ollama => json!({
            "model": request.model,
            "messages": [
                {"role": "system", "content": request.system_prompt},
                {"role": "user", "content": request.user_prompt}
            ],
            "format": schema,
            "stream": false,
            "options": {
                "temperature": request.temperature,
                "num_predict": request.max_output_tokens
            }
        }),
    }
}
