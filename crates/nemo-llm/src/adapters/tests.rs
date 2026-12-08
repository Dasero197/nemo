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

use super::*;
use crate::ProviderConfigError;

struct StaticResolver;

impl CredentialResolver for StaticResolver {
    fn resolve(&self, profile: &ProviderProfile) -> Result<Option<String>, ProviderConfigError> {
        if profile.credential_env.is_some() { Ok(Some("test-secret".to_owned())) } else { Ok(None) }
    }
}

fn request(model: &str) -> StructuredRequest {
    StructuredRequest {
        model: model.to_owned(),
        prompt_version: crate::DIGEST_PROMPT_VERSION.to_owned(),
        system_prompt: "Réponds avec du JSON conforme au schéma.".to_owned(),
        user_prompt: "Prépare un digest.".to_owned(),
        response_schema: json!({"type":"object","properties":{"ok":{"type":"boolean"}}}),
        temperature: 0.2,
        max_output_tokens: 1_024,
    }
}

#[test]
fn retry_after_parser_accepts_delta_seconds_and_rejects_unbounded_values() {
    let two_seconds = HeaderValue::from_static("2");
    assert_eq!(parse_retry_after(&two_seconds), Some(Duration::from_secs(2)));
    let oversized = HeaderValue::from_static("86401");
    assert_eq!(parse_retry_after(&oversized), None);
    let invalid = HeaderValue::from_static("later");
    assert_eq!(parse_retry_after(&invalid), None);
    let future_date = (Utc::now() + chrono::TimeDelta::seconds(15)).to_rfc2822();
    let date_header = HeaderValue::from_bytes(future_date.as_bytes())
        .unwrap_or_else(|error| panic!("date HTTP valide : {error}"));
    assert!(parse_retry_after(&date_header).is_some());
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
                    let content_length = String::from_utf8_lossy(&bytes[..header_end])
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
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
    let schema = crate::digest_schema()?;
    let normalized = normalized_provider_schema(&schema, false)?;
    let result = &normalized["properties"]["result"];
    let item = &result["properties"]["items"]["items"];
    let evidence = &item["properties"]["evidence"]["items"];
    assert_eq!(normalized["properties"]["schema_version"]["type"], "integer");
    assert_eq!(normalized["properties"]["outcome"]["enum"], json!(["success", "blocked"]));
    assert!(item["required"].as_array().is_some_and(|required| {
        required.iter().any(|value| value.as_str() == Some("latex"))
            && required.iter().any(|value| value.as_str() == Some("explanation"))
            && item["properties"]
                .as_object()
                .is_some_and(|properties| required.len() == properties.len())
    }));
    assert!(item["properties"]["latex"]["anyOf"].is_array());
    assert!(item["properties"]["presentation"]["properties"]["compact"]["anyOf"].is_array());
    assert!(item["properties"]["presentation"]["properties"]["detailed"]["anyOf"].is_array());
    assert!(evidence["properties"]["page_number"]["anyOf"].is_array());
    assert_eq!(evidence["additionalProperties"], Value::Bool(false));
    assert!(normalized.to_string().contains("\"anyOf\""));
    assert!(!normalized.to_string().contains("$ref"));
    assert!(!normalized.to_string().contains("allOf"));
    assert!(!normalized.to_string().contains("oneOf"));
    Ok(())
}

#[test]
fn normalized_gemini_schema_uses_json_schema_types_and_nullable_type_arrays()
-> Result<(), Box<dyn Error>> {
    let schema = crate::digest_schema()?;
    let normalized = normalized_provider_schema(&schema, true)?;
    let result = &normalized["properties"]["result"];
    let item = &result["properties"]["items"]["items"];
    let evidence = &item["properties"]["evidence"]["items"];
    assert_eq!(normalized["type"], "object");
    assert_eq!(normalized["properties"]["schema_version"]["type"], "integer");
    assert_eq!(normalized["properties"]["result"]["type"], json!(["object", "null"]));
    assert_eq!(item["properties"]["content"]["type"], "string");
    assert_eq!(item["properties"]["latex"]["type"], json!(["string", "null"]));
    assert_eq!(
        item["properties"]["presentation"]["properties"]["compact"]["type"],
        json!(["string", "null"])
    );
    assert_eq!(
        item["properties"]["presentation"]["properties"]["detailed"]["type"],
        json!(["string", "null"])
    );
    assert_eq!(evidence["properties"]["page_number"]["type"], json!(["integer", "null"]));
    assert_eq!(evidence["additionalProperties"], Value::Bool(false));
    assert!(item["required"].as_array().is_some_and(|required| {
        item["properties"].as_object().is_some_and(|properties| required.len() == properties.len())
    }));
    assert!(!normalized.to_string().contains("nullable"));
    Ok(())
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
    assert!(captured.contains("\"responseFormat\""));
    assert!(captured.contains("\"mimeType\":\"APPLICATION_JSON\""));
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
    Ok(())
}

#[test]
fn openai_compatible_adapter_uses_portable_json_mode_and_local_schema_validation()
-> Result<(), Box<dyn Error>> {
    let body = r#"{"choices":[{"message":{"content":"{\"ok\":true}"},"finish_reason":"stop"}]}"#;
    let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
    let profile = profile(ProviderKind::OpenAiCompatible, format!("{base_url}/v1"), false);
    let adapter = ProviderAdapter::from_profile(profile, &StaticResolver)?;
    assert_success(&adapter)?;
    let captured = finish_server(receiver, handle)?;
    assert!(captured.starts_with("POST /v1/chat/completions HTTP/1.1"));
    assert!(captured.contains("\"json_object\""));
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
    Ok(())
}

#[test]
fn missing_native_api_credentials_fail_before_network_access() {
    for kind in [ProviderKind::Anthropic, ProviderKind::Gemini, ProviderKind::OpenAi] {
        let profile = profile(kind, kind.default_base_url().to_owned(), false);
        let adapter = ProviderAdapter::new(profile, None);
        assert!(adapter.is_ok());
        let result =
            adapter.and_then(|adapter| adapter.generate_structured(&request("test-model")));
        assert!(matches!(result, Err(LlmError::InvalidRequest(_))));
    }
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
    let message = result.err().map(|error| error.to_string()).unwrap_or_default();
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
fn gemini_max_tokens_returns_an_actionable_truncation_error() -> Result<(), Box<dyn Error>> {
    let body = r#"{"candidates":[{"content":{"parts":[{"text":"{\"schema_version\":1,\"items\":[{\"content\":\"partiel"}]},"finishReason":"MAX_TOKENS"}],"usageMetadata":{"promptTokenCount":100,"candidatesTokenCount":1024}}"#;
    let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
    let profile = profile(ProviderKind::Gemini, base_url, true);
    let adapter = ProviderAdapter::from_profile(profile, &StaticResolver)?;
    let result = adapter.generate_structured(&request("test-model"));
    let _captured = finish_server(receiver, handle)?;
    let message = result.err().map(|error| error.to_string()).unwrap_or_default();
    assert!(message.contains("réponse tronquée par le fournisseur"));
    assert!(message.contains("MAX_TOKENS"));
    assert!(message.contains("1024"));
    assert!(!message.contains("partiel"));
    Ok(())
}

#[test]
fn http_status_messages_are_actionable_without_error_bodies() {
    assert!(http_provider_status_message(503).contains("temporairement indisponible"));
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
