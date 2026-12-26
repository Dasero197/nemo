//! Décodage et validation des réponses propres aux protocoles LLM.

use serde_json::Value;

use crate::{LlmError, ProviderKind, ProviderProfile, StructuredResponse, TokenUsage};

/// Repère les terminaisons indiquant que le fournisseur a atteint son plafond
/// de sortie. Le corps et l'usage doivent être conservés pour que le moteur
/// puisse persister la tentative avant de l'escalader ou de la replanifier.
pub(super) fn output_limit_finish_reason(kind: ProviderKind, value: &Value) -> Option<&str> {
    let reason = response_finish_reason(kind, value)?;
    matches!(
        reason.to_ascii_lowercase().as_str(),
        "max_tokens" | "maxtokens" | "max_output_tokens" | "length"
    )
    .then_some(reason)
}

fn response_finish_reason(kind: ProviderKind, value: &Value) -> Option<&str> {
    match kind {
        ProviderKind::Gemini => value["candidates"][0]["finishReason"].as_str(),
        ProviderKind::Anthropic => value["stop_reason"].as_str(),
        ProviderKind::OpenAi | ProviderKind::OpenAiCompatible | ProviderKind::LlamaCpp => {
            value["choices"][0]["finish_reason"].as_str()
        }
        ProviderKind::Ollama => value["done_reason"].as_str(),
    }
}

pub(super) fn parse_response(
    profile: &ProviderProfile,
    raw: String,
    value: &Value,
) -> Result<StructuredResponse, LlmError> {
    // Une terminaison par limite de sortie n'est pas une erreur de transport :
    // le moteur doit recevoir le corps brut et les compteurs de tokens pour les
    // persister avant de décider d'escalader le budget ou de replanifier Reduce.
    let truncated = output_limit_finish_reason(profile.kind, value).is_some();
    let parsed = parse_output_and_usage(profile, value, truncated);
    // Un blocage de sécurité ou un refus du modèle remplace « contenu absent »
    // ou un texte partiel : la raison (une énumération connue, sans contenu)
    // est la vraie cause, pas le JSON coupé qui en résulte. `OTHER` (Gemini)
    // reste ambigu : il ne compte que si la réponse est illisible.
    let blocked = blocked_reason(profile.kind, value);
    let (output_text, usage) = match (parsed, blocked) {
        (Err(LlmError::InvalidResponse(_)), Some(reason)) => {
            return Err(blocked_error(reason));
        }
        (Ok(_), Some(reason)) if reason != "OTHER" => return Err(blocked_error(reason)),
        (parsed, _) => parsed?,
    };

    let response = StructuredResponse {
        provider_id: profile.kind.as_str().to_owned(),
        provider_profile_id: Some(profile.id.clone()),
        // Conserver l'alias explicitement demandé ; le modèle effectif retourné
        // par le service reste disponible dans raw_response pour l'audit.
        model: profile.model.clone(),
        output_text,
        raw_response: Some(raw),
        usage,
        finish_reason: response_finish_reason(profile.kind, value).map(str::to_owned),
    };
    response.validate_for_profile(profile.kind.as_str(), &profile.id, &profile.model)?;
    Ok(response)
}

fn blocked_error(reason: &str) -> LlmError {
    LlmError::InvalidResponse(format!("{} ({reason})", crate::contracts::BLOCKED_RESPONSE_PREFIX))
}

fn parse_output_and_usage(
    profile: &ProviderProfile,
    value: &Value,
    truncated: bool,
) -> Result<(String, Option<TokenUsage>), LlmError> {
    Ok(match profile.kind {
        ProviderKind::Anthropic => (
            output_or_empty_when_truncated(
                collect_text(value["content"].as_array().map(Vec::as_slice)),
                truncated,
            )?,
            usage_from_fields(
                value["usage"]["input_tokens"].as_u64(),
                value["usage"]["output_tokens"].as_u64(),
                value["usage"]["thinking_tokens"].as_u64(),
            ),
        ),
        ProviderKind::Gemini => (
            output_or_empty_when_truncated(
                collect_gemini_text(&value["candidates"][0]["content"]["parts"]),
                truncated,
            )?,
            gemini_usage(&value["usageMetadata"]),
        ),
        ProviderKind::OpenAi | ProviderKind::OpenAiCompatible | ProviderKind::LlamaCpp => (
            output_or_empty_when_truncated(
                collect_content_value(&value["choices"][0]["message"]["content"]),
                truncated,
            )?,
            usage_from_fields(
                value["usage"]["prompt_tokens"].as_u64(),
                value["usage"]["completion_tokens"].as_u64(),
                value["usage"]["completion_tokens_details"]["reasoning_tokens"].as_u64(),
            ),
        ),
        ProviderKind::Ollama => (
            output_or_empty_when_truncated(
                value["message"]["content"]
                    .as_str()
                    .filter(|text| !text.trim().is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        LlmError::unreadable_response("contenu de réponse Ollama absent")
                    }),
                truncated,
            )?,
            usage_from_fields(
                value["prompt_eval_count"].as_u64(),
                value["eval_count"].as_u64(),
                None,
            ),
        ),
    })
}

/// Raison d'un refus ou d'un blocage, limitée à des valeurs connues.
fn blocked_reason(kind: ProviderKind, value: &Value) -> Option<&'static str> {
    const GEMINI: [&str; 6] =
        ["SAFETY", "RECITATION", "BLOCKLIST", "PROHIBITED_CONTENT", "SPII", "OTHER"];
    match kind {
        ProviderKind::Gemini => {
            let finish = value["candidates"][0]["finishReason"].as_str();
            let block = value["promptFeedback"]["blockReason"].as_str();
            GEMINI.into_iter().find(|known| finish == Some(*known) || block == Some(*known))
        }
        ProviderKind::Anthropic => {
            (value["stop_reason"].as_str() == Some("refusal")).then_some("refusal")
        }
        ProviderKind::OpenAi | ProviderKind::OpenAiCompatible | ProviderKind::LlamaCpp => {
            let message = &value["choices"][0]["message"];
            let refused = message["refusal"].as_str().is_some_and(|text| !text.is_empty())
                || value["choices"][0]["finish_reason"].as_str() == Some("content_filter");
            refused.then_some("refusal")
        }
        ProviderKind::Ollama => None,
    }
}

fn output_or_empty_when_truncated(
    output: Result<String, LlmError>,
    truncated: bool,
) -> Result<String, LlmError> {
    match output {
        Ok(text) => Ok(text),
        Err(_) if truncated => Ok(String::new()),
        Err(error) => Err(error),
    }
}

fn collect_text(blocks: Option<&[Value]>) -> Result<String, LlmError> {
    let blocks = blocks.ok_or_else(|| LlmError::unreadable_response("blocs de contenu absents"))?;
    let mut output = String::new();
    for block in blocks {
        if block["type"].as_str() == Some("text")
            && let Some(text) = block["text"].as_str()
        {
            output.push_str(text);
        }
    }
    non_empty_output(output)
}

fn collect_gemini_text(parts: &Value) -> Result<String, LlmError> {
    let values =
        parts.as_array().ok_or_else(|| LlmError::unreadable_response("parties Gemini absentes"))?;
    let mut output = String::new();
    for part in values {
        if let Some(text) = part["text"].as_str() {
            output.push_str(text);
        }
    }
    non_empty_output(output)
}

fn collect_content_value(content: &Value) -> Result<String, LlmError> {
    if let Some(text) = content.as_str() {
        return non_empty_output(text.to_owned());
    }
    let blocks = content
        .as_array()
        .ok_or_else(|| LlmError::unreadable_response("contenu OpenAI absent ou non textuel"))?;
    let mut output = String::new();
    for block in blocks {
        if let Some(text) = block["text"].as_str() {
            output.push_str(text);
        }
    }
    non_empty_output(output)
}

fn non_empty_output(output: String) -> Result<String, LlmError> {
    if output.trim().is_empty() {
        Err(LlmError::unreadable_response("texte généré vide"))
    } else {
        Ok(output)
    }
}

/// Usage Gemini : `candidatesTokenCount` exclut les jetons de raisonnement,
/// pourtant facturés comme de la sortie et comptés dans les quotas. La sortie
/// les inclut donc, comme `completion_tokens` chez OpenAI, et le total reprend
/// celui que le fournisseur déclare.
fn gemini_usage(metadata: &Value) -> Option<TokenUsage> {
    let reasoning = metadata["thoughtsTokenCount"].as_u64();
    let output = metadata["candidatesTokenCount"]
        .as_u64()
        .map(|candidates| candidates.saturating_add(reasoning.unwrap_or(0)));
    let mut usage = usage_from_fields(metadata["promptTokenCount"].as_u64(), output, reasoning)?;
    if let Some(total) = metadata["totalTokenCount"].as_u64() {
        usage.total_tokens = Some(total);
    }
    Some(usage)
}

fn usage_from_fields(
    input: Option<u64>,
    output: Option<u64>,
    reasoning: Option<u64>,
) -> Option<TokenUsage> {
    if input.is_none() && output.is_none() {
        return None;
    }
    Some(TokenUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: input.zip(output).map(|(input, output)| input.saturating_add(output)),
        reasoning_tokens: reasoning,
    })
}
