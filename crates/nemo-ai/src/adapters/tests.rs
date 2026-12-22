//! Tests de contrat HTTP des adaptateurs fournisseurs.

use chrono::Utc;
use reqwest::header::HeaderValue;
use serde_json::json;

use std::{
    error::Error,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::mpsc::{self, Receiver},
    thread::{self, JoinHandle},
    time::Duration,
};

use super::response::output_limit_finish_reason;
use super::*;
use crate::{ProviderConfigError, ProviderStructuredOutputMode};

struct StaticResolver;

impl CredentialResolver for StaticResolver {
    fn resolve(&self, profile: &ProviderProfile) -> Result<Option<String>, ProviderConfigError> {
        if profile.credential_env.is_some() { Ok(Some("test-secret".to_owned())) } else { Ok(None) }
    }
}

fn request(model: &str) -> StructuredRequest {
    StructuredRequest {
        model: model.to_owned(),
        prompt_version: "provider-contract-v1".to_owned(),
        system_prompt: "Réponds avec du JSON conforme au schéma.".to_owned(),
        user_prompt: "Prépare un digest.".to_owned(),
        response_schema: json!({"type":"object","properties":{"ok":{"type":"boolean"}}}),
        temperature: 0.2,
        max_output_tokens: 1_024,
    }
}

#[test]
fn retry_after_parser_accepts_delta_seconds_and_rejects_unbounded_values()
-> Result<(), Box<dyn Error>> {
    let two_seconds = HeaderValue::from_static("2");
    assert_eq!(parse_retry_after(&two_seconds), Some(Duration::from_secs(2)));
    let oversized = HeaderValue::from_static("86401");
    assert_eq!(parse_retry_after(&oversized), None);
    let invalid = HeaderValue::from_static("later");
    assert_eq!(parse_retry_after(&invalid), None);
    let future_date = (Utc::now() + chrono::TimeDelta::seconds(60)).to_rfc2822();
    let date_header = HeaderValue::from_bytes(future_date.as_bytes())?;
    assert!(parse_retry_after(&date_header).is_some());
    Ok(())
}

fn profile(kind: ProviderKind, base_url: String, needs_key: bool) -> ProviderProfile {
    let mut profile =
        ProviderProfile::new("test-provider".to_owned(), kind, "test-model".to_owned());
    profile.base_url = Some(base_url);
    if needs_key {
        profile.credential_env = Some("TEST_PROVIDER_KEY".to_owned());
    }
    profile
}

struct TestServer {
    base_url: String,
    receiver: Receiver<String>,
    handle: JoinHandle<()>,
}

fn spawn_server(body: &'static str, status: &'static str) -> Result<TestServer, Box<dyn Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let (sender, receiver) = mpsc::channel();
    let response_body = body.to_owned();
    let handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let request = read_request(&mut stream);
            let _ = sender.send(request);
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    Ok(TestServer { base_url: format!("http://{address}"), receiver, handle })
}

fn spawn_delayed_server(
    body: &'static str,
    status: &'static str,
    delay: Duration,
) -> Result<TestServer, Box<dyn Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let (sender, receiver) = mpsc::channel();
    let response_body = body.to_owned();
    let handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let request = read_request(&mut stream);
            let _ = sender.send(request);
            thread::sleep(delay);
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    Ok(TestServer { base_url: format!("http://{address}"), receiver, handle })
}

fn read_request(stream: &mut TcpStream) -> String {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 4096];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                bytes.extend_from_slice(&buffer[..read]);
                if let Some(header_end) = find_header_end(&bytes) {
                    let content_length =
                        String::from_utf8_lossy(&bytes[..header_end]).lines().find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                                .flatten()
                        });
                    let content_length = content_length.unwrap_or_default();
                    if bytes.len() >= header_end.saturating_add(4).saturating_add(content_length) {
                        break;
                    }
                }
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn find_header_end(bytes: &[u8]) -> Option<usize> {
    bytes.windows(4).position(|window| window == b"\r\n\r\n")
}

fn finish_server(
    receiver: Receiver<String>,
    handle: JoinHandle<()>,
) -> Result<String, Box<dyn Error>> {
    let captured = receiver.recv_timeout(Duration::from_secs(5))?;
    handle.join().map_err(|_| std::io::Error::other("thread HTTP de test paniqué"))?;
    Ok(captured)
}

fn assert_success(adapter: &ProviderAdapter) -> Result<(), Box<dyn Error>> {
    let response = adapter.generate_structured(&request("test-model"))?;
    assert_eq!(response.output_text, "{\"ok\":true}");
    assert_eq!(response.provider_id, adapter.id());
    assert_eq!(response.model, "test-model");
    assert!(response.raw_response.is_some());
    Ok(())
}

#[test]
fn normalized_openai_schema_inlines_refs_and_makes_every_property_required()
-> Result<(), Box<dyn Error>> {
    let schema = json!({
        "$defs": {
            "payload": {
                "type": "object",
                "properties": {
                    "label": {"type": "string"},
                    "count": {"type": "integer"}
                },
                "required": ["label"]
            }
        },
        "type": "object",
        "properties": {
            "payload": {"$ref": "#/$defs/payload"},
            "optional": {"type": "string"}
        },
        "required": ["payload"]
    });
    let normalized = normalized_provider_schema(&schema, false)?;
    let payload = &normalized["properties"]["payload"];
    assert_eq!(payload["type"], "object");
    assert_eq!(payload["required"], json!(["count", "label"]));
    assert!(payload["properties"]["count"]["anyOf"].is_array());
    assert!(normalized["properties"]["optional"]["anyOf"].is_array());
    assert_eq!(payload["additionalProperties"], Value::Bool(false));
    assert!(!normalized.to_string().contains("$ref"));
    assert!(!normalized.to_string().contains("$defs"));
    Ok(())
}

#[test]
fn normalized_gemini_schema_uses_json_schema_type_arrays_for_optional_properties()
-> Result<(), Box<dyn Error>> {
    let schema = json!({
        "type": "object",
        "properties": {
            "required_text": {"type": "string"},
            "optional_text": {"type": "string"},
            "optional_count": {"type": "integer"}
        },
        "required": ["required_text"]
    });
    let normalized = normalized_provider_schema(&schema, true)?;
    assert_eq!(normalized["properties"]["required_text"]["type"], "string");
    assert_eq!(normalized["properties"]["optional_text"]["type"], json!(["string", "null"]));
    assert_eq!(normalized["properties"]["optional_count"]["type"], json!(["integer", "null"]));
    assert_eq!(normalized["additionalProperties"], Value::Bool(false));
    assert!(!normalized.to_string().contains("nullable"));
    Ok(())
}

#[test]
fn schema_normalizer_rejects_external_and_unresolved_references() {
    let external = json!({"$ref": "https://example.invalid/schema.json"});
    let unresolved = json!({"$ref": "#/$defs/missing"});
    assert!(normalized_provider_schema(&external, false).is_err());
    assert!(normalized_provider_schema(&unresolved, true).is_err());
}

#[test]
fn anthropic_messages_adapter_sends_native_headers_schema_and_parses_content()
-> Result<(), Box<dyn Error>> {
    let body = r#"{"content":[{"type":"text","text":"{\"ok\":true}"}],"usage":{"input_tokens":10,"output_tokens":5}}"#;
    let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
    let profile = profile(ProviderKind::Anthropic, base_url, true);
    let adapter = ProviderAdapter::from_profile(profile, &StaticResolver)?;
    assert_success(&adapter)?;
    let captured = finish_server(receiver, handle)?;
    assert!(captured.starts_with("POST /v1/messages HTTP/1.1"));
    assert!(captured.to_ascii_lowercase().contains("x-api-key: test-secret"));
    assert!(captured.to_ascii_lowercase().contains("anthropic-version: 2023-06-01"));
    assert!(captured.contains("\"output_config\""));
    assert!(captured.contains("\"max_tokens\":1024"));
    Ok(())
}

#[test]
fn gemini_adapter_uses_api_key_header_and_parses_candidate() -> Result<(), Box<dyn Error>> {
    let body = r#"{"candidates":[{"content":{"parts":[{"text":"{\"ok\":true}"}]}}],"usageMetadata":{"promptTokenCount":10,"candidatesTokenCount":5}}"#;
    let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
    let profile = profile(ProviderKind::Gemini, format!("{base_url}/v1beta"), true);
    let adapter = ProviderAdapter::from_profile(profile, &StaticResolver)?;
    assert_success(&adapter)?;
    let captured = finish_server(receiver, handle)?;
    assert!(captured.starts_with("POST /v1beta/models/test-model:generateContent HTTP/1.1"));
    assert!(captured.to_ascii_lowercase().contains("x-goog-api-key: test-secret"));
    assert!(captured.contains("\"responseMimeType\":\"application/json\""));
    assert!(captured.contains("\"responseJsonSchema\""));
    assert!(captured.contains("\"maxOutputTokens\":1024"));
    assert!(!captured.contains("\"responseFormat\""));
    assert!(!captured.contains("?key="));
    Ok(())
}

#[test]
fn openai_adapter_uses_json_schema_chat_completions() -> Result<(), Box<dyn Error>> {
    let body = r#"{"choices":[{"message":{"content":"{\"ok\":true}"},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":5}}"#;
    let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
    let profile = profile(ProviderKind::OpenAi, format!("{base_url}/v1"), true);
    let adapter = ProviderAdapter::from_profile(profile, &StaticResolver)?;
    assert_success(&adapter)?;
    let captured = finish_server(receiver, handle)?;
    assert!(captured.starts_with("POST /v1/chat/completions HTTP/1.1"));
    assert!(captured.to_ascii_lowercase().contains("authorization: bearer test-secret"));
    assert!(captured.contains("\"json_schema\""));
    assert!(captured.contains("\"max_completion_tokens\":1024"));
    Ok(())
}

#[test]
fn openai_compatible_adapter_uses_portable_json_mode_and_prompt_schema()
-> Result<(), Box<dyn Error>> {
    let body = r#"{"choices":[{"message":{"content":"{\"ok\":true}"},"finish_reason":"stop"}]}"#;
    let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
    let mut profile = profile(ProviderKind::OpenAiCompatible, format!("{base_url}/v1"), false);
    profile.max_context_tokens = Some(32_768);
    let adapter = ProviderAdapter::from_profile(profile, &StaticResolver)?;
    assert_success(&adapter)?;
    let captured = finish_server(receiver, handle)?;
    assert!(captured.starts_with("POST /v1/chat/completions HTTP/1.1"));
    // L'API `/v1` d'Ollama n'expose pas `num_ctx` : seul le protocole natif l'envoie.
    assert!(!captured.contains("num_ctx"), "{captured}");
    assert!(captured.contains("\"json_object\""));
    assert!(captured.contains("\"max_tokens\":1024"));
    assert!(captured.contains("Le JSON doit respecter ce schéma JSON"));
    assert!(!captured.to_ascii_lowercase().contains("authorization:"));
    assert!(!adapter.capabilities().json_schema);
    Ok(())
}

#[test]
fn ollama_adapter_uses_native_schema_format_and_non_streaming_chat() -> Result<(), Box<dyn Error>> {
    let body = r#"{"message":{"content":"{\"ok\":true}"},"prompt_eval_count":10,"eval_count":5}"#;
    let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
    let profile = profile(ProviderKind::Ollama, base_url, false);
    let adapter = ProviderAdapter::from_profile(profile, &StaticResolver)?;
    assert_success(&adapter)?;
    let captured = finish_server(receiver, handle)?;
    assert!(captured.starts_with("POST /api/chat HTTP/1.1"));
    assert!(captured.contains("\"format\""));
    assert!(captured.contains("\"stream\":false"));
    assert!(captured.contains("\"num_predict\":1024"));
    assert!(!captured.contains("num_ctx"), "sans contexte déclaré, le défaut du serveur reste");
    Ok(())
}

#[test]
fn ollama_adapter_sends_the_declared_context_window_as_num_ctx() -> Result<(), Box<dyn Error>> {
    let body = r#"{"message":{"content":"{\"ok\":true}"},"prompt_eval_count":10,"eval_count":5}"#;
    let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
    let mut provider_profile = profile(ProviderKind::Ollama, base_url, false);
    provider_profile.max_context_tokens = Some(32_768);
    let adapter = ProviderAdapter::from_profile(provider_profile, &StaticResolver)?;
    assert_success(&adapter)?;
    let captured = finish_server(receiver, handle)?;
    assert!(captured.contains("\"num_ctx\":32768"));
    Ok(())
}

#[test]
fn llama_cpp_adapter_uses_openai_compatible_server_route() -> Result<(), Box<dyn Error>> {
    let body = r#"{"choices":[{"message":{"content":"{\"ok\":true}"}}]}"#;
    let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
    let profile = profile(ProviderKind::LlamaCpp, base_url, false);
    let adapter = ProviderAdapter::from_profile(profile, &StaticResolver)?;
    assert_success(&adapter)?;
    let captured = finish_server(receiver, handle)?;
    assert!(captured.starts_with("POST /v1/chat/completions HTTP/1.1"));
    assert!(captured.contains("\"json_schema\""));
    assert!(captured.contains("\"max_tokens\":1024"));
    Ok(())
}

#[test]
fn openai_json_object_override_is_used_and_reported_by_the_adapter() -> Result<(), Box<dyn Error>> {
    let body = r#"{"choices":[{"message":{"content":"{\"ok\":true}"},"finish_reason":"stop"}]}"#;
    let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
    let mut provider_profile = profile(ProviderKind::OpenAi, format!("{base_url}/v1"), true);
    provider_profile.structured_output_mode = ProviderStructuredOutputMode::JsonObject;
    let adapter = ProviderAdapter::from_profile(provider_profile, &StaticResolver)?;
    assert!(!adapter.capabilities().json_schema);
    let _result = adapter.generate_structured(&request("test-model"))?;
    let captured = finish_server(receiver, handle)?;
    assert!(captured.contains("\"response_format\":{\"type\":\"json_object\"}"));
    assert!(
        captured
            .contains("Le consommateur reste responsable de la validation sémantique du résultat")
    );
    Ok(())
}

#[test]
fn openai_compatible_can_declare_native_json_schema_support() -> Result<(), Box<dyn Error>> {
    let body = r#"{"choices":[{"message":{"content":"{\"ok\":true}"},"finish_reason":"stop"}]}"#;
    let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
    let mut provider_profile =
        profile(ProviderKind::OpenAiCompatible, format!("{base_url}/v1"), false);
    provider_profile.structured_output_mode = ProviderStructuredOutputMode::JsonSchema;
    let adapter = ProviderAdapter::from_profile(provider_profile, &StaticResolver)?;
    assert!(adapter.capabilities().json_schema);
    let _result = adapter.generate_structured(&request("test-model"))?;
    let captured = finish_server(receiver, handle)?;
    assert!(captured.contains("\"type\":\"json_schema\""));
    assert!(captured.contains("\"strict\":true"));
    Ok(())
}

#[test]
fn gemini_json_object_mode_omits_the_native_schema_parameter() -> Result<(), Box<dyn Error>> {
    let body = r#"{"candidates":[{"content":{"parts":[{"text":"{\"ok\":true}"}]},"finishReason":"STOP"}]}"#;
    let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
    let mut provider_profile = profile(ProviderKind::Gemini, base_url, true);
    provider_profile.structured_output_mode = ProviderStructuredOutputMode::JsonObject;
    let adapter = ProviderAdapter::from_profile(provider_profile, &StaticResolver)?;
    assert!(!adapter.capabilities().json_schema);
    let _result = adapter.generate_structured(&request("test-model"))?;
    let captured = finish_server(receiver, handle)?;
    assert!(captured.contains("\"responseMimeType\":\"application/json\""));
    assert!(!captured.contains("responseJsonSchema"));
    assert!(
        captured
            .contains("Le consommateur reste responsable de la validation sémantique du résultat")
    );
    Ok(())
}

#[test]
fn ollama_json_object_mode_uses_json_format_and_keeps_schema_in_prompt()
-> Result<(), Box<dyn Error>> {
    let body = r#"{"message":{"role":"assistant","content":"{\"ok\":true}"},"done":true}"#;
    let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
    let mut provider_profile = profile(ProviderKind::Ollama, base_url, false);
    provider_profile.structured_output_mode = ProviderStructuredOutputMode::JsonObject;
    let adapter = ProviderAdapter::from_profile(provider_profile, &StaticResolver)?;
    assert!(!adapter.capabilities().json_schema);
    let _result = adapter.generate_structured(&request("test-model"))?;
    let captured = finish_server(receiver, handle)?;
    assert!(captured.contains("\"format\":\"json\""));
    assert!(
        captured
            .contains("Le consommateur reste responsable de la validation sémantique du résultat")
    );
    Ok(())
}

#[test]
fn anthropic_rejects_json_object_override_before_network_access() {
    let mut provider_profile =
        profile(ProviderKind::Anthropic, "http://127.0.0.1:12345".to_owned(), true);
    provider_profile.structured_output_mode = ProviderStructuredOutputMode::JsonObject;
    assert!(ProviderAdapter::new(provider_profile, Some("test-secret".to_owned())).is_err());
}

#[test]
fn missing_native_api_credentials_fail_before_network_access() {
    for kind in [ProviderKind::Anthropic, ProviderKind::Gemini, ProviderKind::OpenAi] {
        let profile = profile(kind, kind.default_base_url().to_owned(), false);
        let adapter = ProviderAdapter::new(profile, None);
        assert!(adapter.is_ok());
        let result =
            adapter.and_then(|adapter| adapter.generate_structured(&request("test-model")));
        assert!(matches!(result, Err(LlmError::MissingCredential { .. })));
    }
}

#[test]
fn declared_json_object_mode_is_reported_for_every_protocol_that_supports_it()
-> Result<(), Box<dyn Error>> {
    for kind in [
        ProviderKind::Gemini,
        ProviderKind::OpenAi,
        ProviderKind::OpenAiCompatible,
        ProviderKind::Ollama,
        ProviderKind::LlamaCpp,
    ] {
        let mut provider_profile = profile(kind, "http://127.0.0.1:12345".to_owned(), false);
        provider_profile.structured_output_mode = ProviderStructuredOutputMode::JsonObject;
        let adapter = ProviderAdapter::new(provider_profile, None)?;
        let capabilities = adapter.capabilities();
        assert!(capabilities.structured_json, "{kind:?}");
        assert!(!capabilities.json_schema, "{kind:?}");
        assert!(!capabilities.streaming, "{kind:?}");
    }
    Ok(())
}

#[test]
fn provider_error_does_not_expose_server_body_or_credentials() -> Result<(), Box<dyn Error>> {
    let TestServer { base_url, receiver, handle } =
        spawn_server("{\"error\":\"test-secret leaked\"}", "401 Unauthorized")?;
    let profile = profile(ProviderKind::OpenAi, format!("{base_url}/v1"), true);
    let adapter = ProviderAdapter::from_profile(profile, &StaticResolver)?;
    let result = adapter.generate_structured(&request("test-model"));
    let captured = finish_server(receiver, handle)?;
    assert!(captured.to_ascii_lowercase().contains("authorization: bearer test-secret"));
    let message = match result {
        Err(error) => error.to_string(),
        Ok(_) => String::new(),
    };
    assert!(message.contains("401"));
    assert!(!message.contains("test-secret"));
    assert!(!message.contains("leaked"));
    Ok(())
}

#[test]
fn output_limit_finish_reasons_are_detected_for_native_and_compatible_protocols() {
    let gemini = json!({"candidates": [{"finishReason": "MAX_TOKENS"}]});
    let anthropic = json!({"stop_reason": "max_tokens"});
    let openai = json!({"choices": [{"finish_reason": "length"}]});
    let ollama = json!({"done_reason": "length"});
    let stopped = json!({"candidates": [{"finishReason": "STOP"}]});

    assert_eq!(output_limit_finish_reason(ProviderKind::Gemini, &gemini), Some("MAX_TOKENS"));
    assert_eq!(output_limit_finish_reason(ProviderKind::Anthropic, &anthropic), Some("max_tokens"));
    assert_eq!(output_limit_finish_reason(ProviderKind::OpenAi, &openai), Some("length"));
    assert_eq!(output_limit_finish_reason(ProviderKind::OpenAiCompatible, &openai), Some("length"));
    assert_eq!(output_limit_finish_reason(ProviderKind::LlamaCpp, &openai), Some("length"));
    assert_eq!(output_limit_finish_reason(ProviderKind::Ollama, &ollama), Some("length"));
    assert_eq!(output_limit_finish_reason(ProviderKind::Gemini, &stopped), None);
}

#[test]
fn gemini_max_tokens_preserves_partial_output_raw_response_and_usage() -> Result<(), Box<dyn Error>>
{
    let body = r#"{"candidates":[{"content":{"parts":[{"text":"{\"schema_version\":1,\"items\":[{\"content\":\"partiel"}]},"finishReason":"MAX_TOKENS"}],"usageMetadata":{"promptTokenCount":100,"candidatesTokenCount":1024}}"#;
    let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
    let profile = profile(ProviderKind::Gemini, base_url, true);
    let adapter = ProviderAdapter::from_profile(profile, &StaticResolver)?;
    let response = adapter.generate_structured(&request("test-model"))?;
    let _captured = finish_server(receiver, handle)?;

    assert_eq!(response.finish_reason.as_deref(), Some("MAX_TOKENS"));
    assert!(response.output_text.contains("partiel"));
    assert_eq!(response.raw_response.as_deref(), Some(body));
    let usage = response
        .usage
        .ok_or_else(|| std::io::Error::other("Gemini token usage was not preserved"))?;
    assert_eq!(usage.input_tokens, Some(100));
    assert_eq!(usage.output_tokens, Some(1_024));
    assert_eq!(usage.total_tokens, Some(1_124));
    Ok(())
}

#[test]
fn truncated_response_without_text_still_preserves_raw_body_and_usage() -> Result<(), Box<dyn Error>>
{
    let body = r#"{"candidates":[{"finishReason":"MAX_TOKENS"}],"usageMetadata":{"promptTokenCount":40,"candidatesTokenCount":512}}"#;
    let value: serde_json::Value = serde_json::from_str(body)?;
    let profile = profile(ProviderKind::Gemini, "http://127.0.0.1".to_owned(), true);
    let response = response::parse_response(&profile, body.to_owned(), &value)?;

    assert!(response.output_text.is_empty());
    assert_eq!(response.finish_reason.as_deref(), Some("MAX_TOKENS"));
    assert_eq!(response.raw_response.as_deref(), Some(body));
    let usage = response
        .usage
        .ok_or_else(|| std::io::Error::other("truncated token usage was not preserved"))?;
    assert_eq!(usage.input_tokens, Some(40));
    assert_eq!(usage.output_tokens, Some(512));
    Ok(())
}

#[test]
fn each_protocol_keeps_raw_response_and_usage_when_output_is_truncated()
-> Result<(), Box<dyn Error>> {
    let fixtures = [
        (
            ProviderKind::Anthropic,
            json!({"content":[{"type":"text","text":"{\"partial\":"}],"stop_reason":"max_tokens","usage":{"input_tokens":10,"output_tokens":100}}),
        ),
        (
            ProviderKind::Gemini,
            json!({"candidates":[{"content":{"parts":[{"text":"{\"partial\":"}]},"finishReason":"MAX_TOKENS"}],"usageMetadata":{"promptTokenCount":10,"candidatesTokenCount":100}}),
        ),
        (
            ProviderKind::OpenAi,
            json!({"choices":[{"message":{"content":"{\"partial\":"},"finish_reason":"length"}],"usage":{"prompt_tokens":10,"completion_tokens":100}}),
        ),
        (
            ProviderKind::OpenAiCompatible,
            json!({"choices":[{"message":{"content":"{\"partial\":"},"finish_reason":"length"}],"usage":{"prompt_tokens":10,"completion_tokens":100}}),
        ),
        (
            ProviderKind::LlamaCpp,
            json!({"choices":[{"message":{"content":"{\"partial\":"},"finish_reason":"length"}],"usage":{"prompt_tokens":10,"completion_tokens":100}}),
        ),
        (
            ProviderKind::Ollama,
            json!({"message":{"content":"{\"partial\":"},"done_reason":"length","prompt_eval_count":10,"eval_count":100}),
        ),
    ];

    for (kind, value) in fixtures {
        let raw = serde_json::to_string(&value)?;
        let profile = profile(kind, "http://127.0.0.1".to_owned(), kind != ProviderKind::Ollama);
        let response = response::parse_response(&profile, raw.clone(), &value)?;
        assert_eq!(response.raw_response.as_deref(), Some(raw.as_str()), "{kind:?}");
        assert!(response.finish_reason.is_some(), "{kind:?}");
        let usage = response
            .usage
            .ok_or_else(|| std::io::Error::other(format!("usage missing for {kind:?}")))?;
        assert_eq!(usage.input_tokens, Some(10), "{kind:?}");
        assert_eq!(usage.output_tokens, Some(100), "{kind:?}");
    }
    Ok(())
}

#[test]
fn http_status_messages_are_actionable_without_error_bodies() {
    assert!(http_provider_status_message(503).contains("temporairement indisponible"));
    assert!(http_provider_status_message(529).contains("surchargé temporairement"));
    assert!(http_provider_status_message(429).contains("quota"));
    assert!(http_provider_status_message(404).contains("modèle"));
    assert!(http_provider_status_message(401).contains("authentification"));
}

#[test]
fn model_mismatch_and_invalid_credential_are_rejected_before_request() {
    let profile = profile(ProviderKind::Ollama, "http://127.0.0.1:11434".to_owned(), false);
    let adapter = ProviderAdapter::new(profile.clone(), Some("bad\nsecret".to_owned()));
    assert!(adapter.is_err());
    let adapter = ProviderAdapter::new(profile, None);
    assert!(adapter.is_ok());
    if let Ok(adapter) = adapter {
        assert!(matches!(
            adapter.generate_structured(&request("other-model")),
            Err(LlmError::InvalidRequest(_))
        ));
    }
}

#[test]
fn adapter_capabilities_match_each_protocol_contract() -> Result<(), Box<dyn Error>> {
    for kind in [
        ProviderKind::Anthropic,
        ProviderKind::Gemini,
        ProviderKind::OpenAi,
        ProviderKind::OpenAiCompatible,
        ProviderKind::Ollama,
        ProviderKind::LlamaCpp,
    ] {
        let adapter =
            ProviderAdapter::new(profile(kind, "http://127.0.0.1:12345".to_owned(), false), None)?;
        let capabilities = adapter.capabilities();
        assert!(capabilities.structured_json, "{kind:?}");
        assert_eq!(capabilities.json_schema, kind != ProviderKind::OpenAiCompatible, "{kind:?}");
        assert!(!capabilities.streaming, "{kind:?}");
    }
    Ok(())
}

#[test]
fn openai_compatible_protocol_keeps_the_original_schema_in_its_prompt() -> Result<(), Box<dyn Error>>
{
    let body = r#"{"choices":[{"message":{"content":"{\"ok\":true}"},"finish_reason":"stop"}]}"#;
    let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
    let profile = profile(ProviderKind::OpenAiCompatible, format!("{base_url}/v1"), false);
    let adapter = ProviderAdapter::from_profile(profile, &StaticResolver)?;
    let mut request = request("test-model");
    request.response_schema = json!({"$ref": "https://schemas.example.invalid/complex.json"});
    let response = adapter.generate_structured(&request)?;
    assert_eq!(response.output_text, "{\"ok\":true}");
    let captured = finish_server(receiver, handle)?;
    assert!(captured.contains("https://schemas.example.invalid/complex.json"));
    Ok(())
}

#[test]
fn provider_redirects_are_not_followed() -> Result<(), Box<dyn Error>> {
    let TestServer { base_url, receiver, handle } = spawn_server("{}", "302 Found")?;
    let profile = profile(ProviderKind::Ollama, base_url, false);
    let adapter = ProviderAdapter::from_profile(profile, &StaticResolver)?;
    let result = adapter.generate_structured(&request("test-model"));
    let captured = finish_server(receiver, handle)?;
    assert!(captured.starts_with("POST /api/chat HTTP/1.1"));
    assert!(matches!(result, Err(LlmError::ProviderHttpStatus { status: 302, .. })));
    Ok(())
}

#[test]
fn adapter_timeout_is_reported_as_a_timeout() -> Result<(), Box<dyn Error>> {
    let TestServer { base_url, receiver, handle } =
        spawn_delayed_server("{}", "200 OK", Duration::from_secs(2))?;
    let mut provider_profile = profile(ProviderKind::Ollama, base_url, false);
    provider_profile.timeout_seconds = 1;
    let adapter = ProviderAdapter::from_profile(provider_profile, &StaticResolver)?;
    let result = adapter.generate_structured(&request("test-model"));
    let _captured = finish_server(receiver, handle)?;
    assert!(matches!(result, Err(LlmError::Timeout)));
    Ok(())
}

#[test]
fn adapter_rejects_a_success_status_with_a_non_json_body() -> Result<(), Box<dyn Error>> {
    let TestServer { base_url, receiver, handle } = spawn_server("not-json", "200 OK")?;
    let provider_profile = profile(ProviderKind::Ollama, base_url, false);
    let adapter = ProviderAdapter::from_profile(provider_profile, &StaticResolver)?;
    let result = adapter.generate_structured(&request("test-model"));
    let _captured = finish_server(receiver, handle)?;
    assert!(
        matches!(result, Err(LlmError::InvalidResponse(message)) if message.ends_with("réponse HTTP non JSON"))
    );
    Ok(())
}

#[test]
fn gemini_daily_quota_429_pauses_the_profile_for_an_hour() {
    let body = json!({
        "error": {
            "code": 429,
            "status": "RESOURCE_EXHAUSTED",
            "message": "You exceeded your current quota.",
            "details": [
                {
                    "@type": "type.googleapis.com/google.rpc.QuotaFailure",
                    "violations": [{
                        "quotaMetric": "generativelanguage.googleapis.com/generate_content_free_tier_requests",
                        "quotaId": "GenerateRequestsPerDayPerProjectPerModel-FreeTier"
                    }]
                },
                { "@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": "37s" }
            ]
        }
    })
    .to_string();
    let signals = super::http::rate_limit_signals(429, &body);
    assert!(signals.daily_quota);
    assert_eq!(signals.retry_delay, Some(Duration::from_secs(37)));
    assert_eq!(
        super::http::effective_retry_after(None, signals),
        Some(super::http::DAILY_QUOTA_COOLDOWN)
    );
}

#[test]
fn per_minute_429_keeps_the_advised_delay_and_other_statuses_are_ignored() {
    let body = json!({
        "error": {
            "details": [
                {
                    "@type": "type.googleapis.com/google.rpc.QuotaFailure",
                    "violations": [{ "quotaId": "GenerateRequestsPerMinutePerProjectPerModel" }]
                },
                { "@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": "12.5s" }
            ]
        }
    })
    .to_string();
    let signals = super::http::rate_limit_signals(429, &body);
    assert!(!signals.daily_quota);
    assert_eq!(
        super::http::effective_retry_after(None, signals),
        Some(Duration::from_millis(12_500))
    );
    assert_eq!(
        super::http::effective_retry_after(Some(Duration::from_secs(3)), signals),
        Some(Duration::from_secs(3)),
        "l'en-tête Retry-After prime"
    );
    let openai = json!({"error": {"message": "Rate limit reached for requests per day (RPD)", "type": "requests"}}).to_string();
    assert!(super::http::rate_limit_signals(429, &openai).daily_quota);
    assert_eq!(super::http::rate_limit_signals(503, &openai), Default::default());
    assert_eq!(super::http::rate_limit_signals(429, "pas du json"), Default::default());
    assert!(super::http::rate_limit_signals(429, "Daily request limit exceeded").daily_quota);
    let minute = json!({"error": {"message": "Rate limit reached for requests per minute (RPM)"}})
        .to_string();
    assert!(!super::http::rate_limit_signals(429, &minute).daily_quota);
}

#[test]
fn client_errors_keep_only_short_alphabetic_identifiers() {
    let openai = r#"{"error":{"message":"Invalid value for temperature: sk-proj-abc123","type":"invalid_request_error","param":"temperature","code":null}}"#;
    assert_eq!(
        super::http::provider_error_identifiers(400, openai).as_deref(),
        Some("invalid_request_error / temperature")
    );
    let gemini = r#"{"error":{"code":400,"message":"x","status":"INVALID_ARGUMENT"}}"#;
    assert_eq!(
        super::http::provider_error_identifiers(400, gemini).as_deref(),
        Some("INVALID_ARGUMENT")
    );
    let echoed = r#"{"error":{"type":"sk-ant-api03-SECRET9","code":"bad key with spaces"}}"#;
    assert_eq!(super::http::provider_error_identifiers(400, echoed), None);
    assert_eq!(super::http::provider_error_identifiers(401, openai), None);
    assert_eq!(super::http::provider_error_identifiers(500, openai), None);
    assert_eq!(super::http::provider_error_identifiers(400, "plain text"), None);
}

/// Un corps qui s'arrête au milieu et ne reprend pas dépasse le délai : c'est un
/// délai dépassé, pas une connexion perdue.
#[test]
fn a_stalled_response_body_is_a_timeout_and_a_closed_one_a_transport_failure()
-> Result<(), Box<dyn Error>> {
    use std::io::Write;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let server = std::thread::spawn(move || {
        let mut handlers = Vec::new();
        for (index, stream) in listener.incoming().take(2).enumerate() {
            let Ok(mut stream) = stream else { return };
            handlers.push(std::thread::spawn(move || {
                let mut buffer = [0_u8; 1024];
                let _ = std::io::Read::read(&mut stream, &mut buffer);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-length: 1000\r\nconnection: close\r\n\r\n12345",
                );
                let _ = stream.flush();
                if index == 0 {
                    std::thread::sleep(Duration::from_millis(1_500));
                }
            }));
        }
        for handler in handlers {
            let _ = handler.join();
        }
    });
    let client =
        reqwest::blocking::Client::builder().timeout(Duration::from_millis(400)).build()?;
    let stalled = client.get(format!("http://{address}/")).send()?;
    assert!(matches!(super::http::read_limited(stalled, 4_096), Err(LlmError::Timeout)));
    let closed = client.get(format!("http://{address}/")).send()?;
    match super::http::read_limited(closed, 4_096) {
        Err(LlmError::Transport(message)) => {
            assert_eq!(message, "connexion interrompue en cours de réponse");
        }
        other => panic!("échec de transport attendu : {other:?}"),
    }
    let _ = server.join();
    Ok(())
}

#[test]
fn a_block_with_partial_text_is_reported_as_a_block() -> Result<(), Box<dyn Error>> {
    let cases = [
        (
            ProviderKind::Gemini,
            r#"{"candidates":[{"finishReason":"SAFETY","content":{"parts":[{"text":"{\"questions\": [{\"pro"}]}}]}"#,
            "SAFETY",
        ),
        (
            ProviderKind::Anthropic,
            r#"{"stop_reason":"refusal","content":[{"type":"text","text":"{\"items\": [{\"ti"}]}"#,
            "refusal",
        ),
        (
            ProviderKind::OpenAi,
            r#"{"choices":[{"finish_reason":"content_filter","message":{"content":"{\"a\": \"b"}}]}"#,
            "refusal",
        ),
    ];
    for (kind, body, reason) in cases {
        let value: serde_json::Value = serde_json::from_str(body)?;
        let profile = profile(kind, "http://127.0.0.1".to_owned(), true);
        let message = match response::parse_response(&profile, body.to_owned(), &value) {
            Err(error) => error.to_string(),
            Ok(_) => return Err("a blocked reply must be an error".into()),
        };
        assert!(
            message.contains("réponse bloquée par le fournisseur") && message.contains(reason),
            "{message}"
        );
    }
    Ok(())
}

struct CancelAfterRequest(std::sync::atomic::AtomicBool);

impl crate::AiCallObserver for CancelAfterRequest {
    fn is_cancelled(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[test]
fn a_cancellation_does_not_wait_for_a_provider_that_never_answers() -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let base_url = format!("http://{}", listener.local_addr()?);
    let (accepted, accepted_signal) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let server = thread::spawn(move || {
        if let Ok((stream, _)) = listener.accept() {
            let _ = accepted.send(());
            // Garde la connexion ouverte sans répondre jusqu'à la fin du test.
            let _ = released.recv();
            drop(stream);
        }
    });
    let adapter = ProviderAdapter::from_profile(
        profile(ProviderKind::OpenAiCompatible, base_url, false),
        &StaticResolver,
    )?;
    let observer =
        std::sync::Arc::new(CancelAfterRequest(std::sync::atomic::AtomicBool::new(false)));
    let canceller = std::sync::Arc::clone(&observer);
    let cancel = thread::spawn(move || {
        let _ = accepted_signal.recv_timeout(Duration::from_secs(10));
        canceller.0.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let started = std::time::Instant::now();
    let result = adapter.generate_structured_observed(&request("test-model"), observer.as_ref());
    assert!(matches!(result, Err(LlmError::Cancelled)), "{result:?}");
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    let _ = release.send(());
    let _ = cancel.join();
    let _ = server.join();
    Ok(())
}
