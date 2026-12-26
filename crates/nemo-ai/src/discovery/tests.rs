use std::error::Error;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::json;

use super::listing::{
    NextPage, Page, enrich_from_llama_props, enrich_from_ollama_show, paginated,
    parse_anthropic_page, parse_gemini_page, parse_ollama_tags, parse_openai_list,
};
use super::probe::{
    api_key_rejected, classify, embedding_dimensions, probe_route, silent_wav, unreachable_outcome,
};
use super::rate_limits::{gemini_quota_violations, limits_from_violations};
use super::*;
use crate::adapters::RawExchange;

type TestResult = Result<(), Box<dyn Error>>;

fn exchange(status: u16, body: &str, headers: &[(&'static str, &'static str)]) -> RawExchange {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        map.insert(*name, HeaderValue::from_static(value));
    }
    RawExchange { status, headers: map, body: body.to_owned() }
}

/// Classe la réponse d'un sondage de génération.
fn classify_generation(
    kind: ProviderKind,
    exchange: &RawExchange,
    check: super::probe::SuccessCheck,
) -> (ProbeOutcome, ObservedRateLimits) {
    classify(kind, &probe_route(kind, AiCapability::TextGeneration), exchange, check)
}

fn available(_: &str) -> ProbeOutcome {
    ProbeOutcome::Available { embedding_dimensions: None }
}

#[test]
fn gemini_listing_reads_limits_methods_and_next_page() -> TestResult {
    let page = parse_gemini_page(&json!({
        "models": [
            {
                "name": "models/gemini-2.5-flash",
                "displayName": "Gemini 2.5 Flash",
                "inputTokenLimit": 1_048_576,
                "outputTokenLimit": 65_536,
                "supportedGenerationMethods": ["generateContent", "countTokens"],
                "thinking": true
            },
            {
                "name": "models/gemini-embedding-001",
                "inputTokenLimit": 2_048,
                "supportedGenerationMethods": ["embedContent"]
            },
            { "name": "" }
        ],
        "nextPageToken": "page-2"
    }))?;
    assert_eq!(page.next, NextPage::Cursor("page-2".to_owned()));
    assert_eq!(page.models.len(), 2);
    let flash = &page.models[0];
    assert_eq!(flash.id, "gemini-2.5-flash");
    assert_eq!(flash.context_tokens, Some(1_048_576));
    assert_eq!(flash.output_tokens, Some(65_536));
    assert_eq!(flash.thinking, Some(true));
    assert_eq!(flash.evidence(AiCapability::TextGeneration), Evidence::Stated);
    assert_eq!(flash.evidence(AiCapability::Decision), Evidence::Stated);
    assert_eq!(flash.evidence(AiCapability::Embeddings), Evidence::Denied);
    assert_eq!(flash.evidence(AiCapability::Transcription), Evidence::Unknown);
    let embedding = &page.models[1];
    assert_eq!(embedding.evidence(AiCapability::Embeddings), Evidence::Stated);
    assert_eq!(embedding.evidence(AiCapability::TextGeneration), Evidence::Denied);
    assert_eq!(embedding.evidence(AiCapability::Transcription), Evidence::Denied);
    Ok(())
}

#[test]
fn anthropic_listing_reads_capabilities_lifecycle_and_cursor() -> TestResult {
    let page = parse_anthropic_page(&json!({
        "data": [{
            "id": "claude-sonnet-4-5",
            "display_name": "Claude Sonnet 4.5",
            "created_at": "2025-09-29T00:00:00Z",
            "max_input_tokens": 200_000,
            "max_tokens": 64_000,
            "capabilities": {
                "thinking": { "supported": true },
                "structured_outputs": { "supported": false },
                "image_input": { "supported": true }
            },
            "lifecycle": "deprecated"
        }],
        "has_more": true,
        "last_id": "claude-sonnet-4-5"
    }))?;
    assert_eq!(page.next, NextPage::Cursor("claude-sonnet-4-5".to_owned()));
    let model = &page.models[0];
    assert_eq!(model.created_at, Some(1_759_104_000));
    assert_eq!(model.context_tokens, Some(200_000));
    assert_eq!(model.output_tokens, Some(64_000));
    assert_eq!(model.thinking, Some(true));
    assert_eq!(model.structured_output, Some(false));
    assert_eq!(model.input_modalities, ["text", "image"]);
    assert!(model.is_deprecated());
    assert_eq!(model.evidence(AiCapability::TextGeneration), Evidence::Stated);
    assert_eq!(model.evidence(AiCapability::Embeddings), Evidence::Denied);
    assert_eq!(model.evidence(AiCapability::Transcription), Evidence::Denied);
    Ok(())
}

#[test]
fn official_openai_listing_leaves_unknown_what_it_does_not_publish() -> TestResult {
    let fetched = parse_openai_list(
        ProviderKind::OpenAi,
        &json!({ "object": "list", "data": [
            { "id": "gpt-5-mini", "object": "model", "created": 1_754_000_000, "owned_by": "openai" }
        ] }),
    )?;
    assert_eq!(fetched.truncation, None);
    let model = &fetched.models[0];
    assert_eq!(model.created_at, Some(1_754_000_000));
    assert_eq!(model.context_tokens, None);
    assert_eq!(model.evidence(AiCapability::TextGeneration), Evidence::Unknown);
    assert_eq!(model.evidence(AiCapability::Embeddings), Evidence::Unknown);
    assert_eq!(model.evidence(AiCapability::Transcription), Evidence::Denied);
    assert!(parse_openai_list(ProviderKind::OpenAi, &json!({ "models": [] })).is_err());
    Ok(())
}

#[test]
fn compatible_listing_reads_the_fields_services_commonly_add() -> TestResult {
    let models = parse_openai_list(
        ProviderKind::OpenAiCompatible,
        &json!({ "data": [
            {
                "id": "vendor/free-model:free",
                "name": "Free model",
                "context_length": 131_072,
                "top_provider": { "max_completion_tokens": 8_192 },
                "architecture": { "input_modalities": ["text", "image"], "output_modalities": ["text"] },
                "supported_parameters": ["temperature", "response_format"],
                "pricing": { "prompt": "0", "completion": "0" },
                "expiration_date": "2027-01-31"
            },
            { "id": "mistral-small", "max_context_length": 32_768,
              "capabilities": { "completion_chat": true, "vision": false } },
            { "id": "served-by-vllm", "max_model_len": 16_384 },
            { "id": "groq-model", "context_window": 8_192 },
            { "id": "text-embedder", "type": "embedding" },
            { "id": "paid", "pricing": { "prompt": "0.000001", "completion": "0.000002" } },
            { "id": "router", "pricing": { "prompt": "-1", "completion": "-1" } }
        ] }),
    )?.models;
    let free = &models[0];
    assert_eq!(free.display_name.as_deref(), Some("Free model"));
    assert_eq!(free.context_tokens, Some(131_072));
    assert_eq!(free.output_tokens, Some(8_192));
    assert_eq!(free.input_modalities, ["text", "image"]);
    assert_eq!(free.structured_output, Some(true));
    assert_eq!(free.free, Some(true));
    assert!(free.is_deprecated());
    assert_eq!(free.evidence(AiCapability::TextGeneration), Evidence::Stated);
    let mistral = &models[1];
    assert_eq!(mistral.context_tokens, Some(32_768));
    assert_eq!(mistral.input_modalities, ["text"]);
    assert_eq!(mistral.evidence(AiCapability::Decision), Evidence::Stated);
    assert_eq!(models[2].context_tokens, Some(16_384));
    assert_eq!(models[3].context_tokens, Some(8_192));
    assert_eq!(models[4].evidence(AiCapability::Embeddings), Evidence::Stated);
    assert_eq!(models[4].evidence(AiCapability::TextGeneration), Evidence::Denied);
    assert_eq!(models[5].free, Some(false));
    assert_eq!(models[6].free, None);
    Ok(())
}

#[test]
fn ollama_details_give_capabilities_and_architecture_context() -> TestResult {
    let (names, ignored) = parse_ollama_tags(&json!({ "models": [
        { "name": "qwen3:8b" }, { "model": "nomic-embed-text:latest" }, { "name": "bad name" }
    ] }))?;
    assert_eq!(names, ["qwen3:8b", "nomic-embed-text:latest"]);
    assert_eq!(ignored, 1, "un nom avec une espace est écarté et compté");
    let mut model = DiscoveredModel::new("qwen3:8b", ProviderKind::Ollama);
    enrich_from_ollama_show(
        &mut model,
        &json!({
            "capabilities": ["completion", "tools", "thinking"],
            "model_info": { "general.architecture": "qwen3", "qwen3.context_length": 40_960 }
        }),
    );
    assert_eq!(model.context_tokens, Some(40_960));
    assert!(model.context_is_maximum, "Ollama sert la fenêtre que Nemo demande");
    assert_eq!(model.thinking, Some(true));
    assert_eq!(model.evidence(AiCapability::TextGeneration), Evidence::Stated);
    assert_eq!(model.evidence(AiCapability::Embeddings), Evidence::Denied);
    let mut embedder = DiscoveredModel::new("nomic-embed-text:latest", ProviderKind::Ollama);
    enrich_from_ollama_show(&mut embedder, &json!({ "capabilities": ["embedding"] }));
    assert_eq!(embedder.evidence(AiCapability::Embeddings), Evidence::Stated);
    assert_eq!(embedder.evidence(AiCapability::TextGeneration), Evidence::Denied);
    Ok(())
}

#[test]
fn llama_server_props_give_the_served_window_and_modalities() -> TestResult {
    let mut models = parse_openai_list(
        ProviderKind::LlamaCpp,
        &json!({ "data": [{ "id": "model.gguf", "meta": { "n_ctx_train": 131_072 } }] }),
    )?
    .models;
    assert_eq!(models[0].context_tokens, Some(131_072));
    assert!(models[0].context_is_maximum, "fenêtre d'entraînement, pas la fenêtre servie");
    enrich_from_llama_props(
        &mut models[0],
        &json!({
            "default_generation_settings": { "n_ctx": 8_192 },
            "modalities": { "vision": true, "audio": false }
        }),
    );
    assert_eq!(models[0].context_tokens, Some(8_192));
    assert!(!models[0].context_is_maximum);
    assert_eq!(models[0].output_tokens, Some(8_192), "un serveur local génère jusqu'à sa fenêtre");
    assert_eq!(models[0].input_modalities, ["text", "image"]);
    Ok(())
}

#[test]
fn a_maximum_window_is_never_written_into_a_profile() {
    let mut model = DiscoveredModel::new("llama3.2:3b", ProviderKind::Ollama);
    model.context_tokens = Some(131_072);
    model.context_is_maximum = true;
    let listing = ModelListing::new(ProviderKind::Ollama, vec![model]);
    let profile = crate::ProviderProfile::new(
        "local".to_owned(),
        ProviderKind::Ollama,
        "llama3.2:3b".to_owned(),
    );
    let plan = plan_profile_refresh(&profile, Some(&listing), &[]);
    assert_eq!(plan.status, ModelStatus::Listed);
    assert!(plan.updates.is_empty(), "{:?}", plan.updates);
    assert!(plan.manual.is_empty());
}

#[test]
fn models_are_found_under_the_names_their_server_accepts() {
    let ollama = ModelListing::new(
        ProviderKind::Ollama,
        vec![
            DiscoveredModel::new("llama3.1:latest", ProviderKind::Ollama),
            DiscoveredModel::new("registry.local:5000/team/coder:latest", ProviderKind::Ollama),
        ],
    );
    assert!(ollama.get("llama3.1").is_some(), "sans étiquette, Ollama lit :latest");
    assert!(ollama.get("llama3.1:8b").is_none());
    assert!(ollama.get("registry.local:5000/team/coder").is_some());
    let served = ModelListing::new(
        ProviderKind::LlamaCpp,
        vec![DiscoveredModel::new("model.gguf", ProviderKind::LlamaCpp)],
    );
    assert!(served.get("n-importe-quel-nom").is_some(), "un seul modèle servi");
    let gemini = ModelListing::new(
        ProviderKind::Gemini,
        vec![DiscoveredModel::new("flash", ProviderKind::Gemini)],
    );
    assert!(gemini.get("flash-latest").is_none());
}

#[test]
fn support_describes_cost_pages_and_probeable_capabilities() {
    let gemini = DiscoverySupport::for_kind(ProviderKind::Gemini);
    assert_eq!(gemini.probe_cost, ProbeCost::DailyQuota);
    assert!(gemini.can_probe(AiCapability::Transcription));
    assert!(gemini.api_keys_page.as_deref().is_some_and(|page| page.starts_with("https://")));
    let anthropic = DiscoverySupport::for_kind(ProviderKind::Anthropic);
    assert!(!anthropic.can_probe(AiCapability::Embeddings));
    assert!(!anthropic.can_probe(AiCapability::Transcription));
    assert_eq!(anthropic.rate_limits, RateLimitReporting::HeadersPerMinute);
    let ollama = DiscoverySupport::for_kind(ProviderKind::Ollama);
    assert_eq!(ollama.probe_cost, ProbeCost::LocalCompute);
    assert_eq!(ollama.api_keys_page, None);
    assert!(ollama.can_probe(AiCapability::Embeddings));
}

#[test]
fn gemini_quota_refusals_tell_exhausted_from_not_in_plan() {
    let exhausted = r#"{"error":{"code":429,"status":"RESOURCE_EXHAUSTED","details":[
        {"@type":"type.googleapis.com/google.rpc.QuotaFailure","violations":[
            {"quotaMetric":"generativelanguage.googleapis.com/generate_content_free_tier_requests",
             "quotaId":"GenerateRequestsPerDayPerProjectPerModel-FreeTier","quotaValue":"250"}]},
        {"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"37s"}]}}"#;
    let (outcome, limits) = classify_generation(
        ProviderKind::Gemini,
        &exchange(429, exhausted, &[]),
        Box::new(available),
    );
    assert_eq!(
        outcome,
        ProbeOutcome::QuotaExhausted {
            limit: Some(250),
            window: Some(QuotaWindow::Day),
            retry_after_seconds: Some(37)
        }
    );
    assert_eq!(limits.requests_per_day, Some(250));
    assert_eq!(limits.free_tier, Some(true));

    let not_in_plan = r#"{"error":{"code":429,"details":[{"violations":[
        {"quotaId":"GenerateRequestsPerMinutePerProjectPerModel-FreeTier","quotaValue":"0"}]}]}}"#;
    let (outcome, _) = classify_generation(
        ProviderKind::Gemini,
        &exchange(429, not_in_plan, &[]),
        Box::new(available),
    );
    assert_eq!(outcome, ProbeOutcome::NotInPlan);

    let tokens = gemini_quota_violations(
        r#"{"error":{"details":[{"violations":[
            {"quotaId":"GenerateContentInputTokensPerModelPerMinute-FreeTier","quotaValue":"250000"}]}]}}"#,
    );
    assert_eq!(limits_from_violations(&tokens).input_tokens_per_minute, Some(250_000));
}

#[test]
fn probe_classification_reads_headers_and_structured_identifiers_only() {
    let (outcome, limits) = classify_generation(
        ProviderKind::Anthropic,
        &exchange(
            200,
            "{}",
            &[
                ("anthropic-ratelimit-requests-limit", "50"),
                ("anthropic-ratelimit-input-tokens-limit", "30000"),
            ],
        ),
        Box::new(available),
    );
    assert!(outcome.is_available());
    assert_eq!(limits.requests_per_minute, Some(50));
    assert_eq!(limits.input_tokens_per_minute, Some(30_000));

    let (_, compatible) = classify_generation(
        ProviderKind::OpenAiCompatible,
        &exchange(200, "{}", &[("x-ratelimit-limit-requests", "14400")]),
        Box::new(available),
    );
    assert_eq!(compatible.unqualified_requests_limit, Some(14_400));
    assert_eq!(compatible.requests_per_minute, None);

    let (outcome, _) = classify_generation(
        ProviderKind::OpenAi,
        &exchange(429, r#"{"error":{"message":"secret text","code":"insufficient_quota"}}"#, &[]),
        Box::new(available),
    );
    assert_eq!(outcome, ProbeOutcome::NotInPlan);

    let (outcome, _) = classify_generation(
        ProviderKind::OpenAi,
        &exchange(400, r#"{"error":{"message":"sk-leaked","type":"invalid_request_error"}}"#, &[]),
        Box::new(available),
    );
    assert_eq!(
        outcome,
        ProbeOutcome::Rejected { http_status: 400, code: Some("invalid_request_error".to_owned()) }
    );
    assert!(!format!("{outcome:?}").contains("sk-leaked"));

    let invalid_key = r#"{"error":{"code":400,"status":"INVALID_ARGUMENT","details":[{"reason":"API_KEY_INVALID"}]}}"#;
    assert!(api_key_rejected(invalid_key));
    let (outcome, _) = classify_generation(
        ProviderKind::Gemini,
        &exchange(400, invalid_key, &[]),
        Box::new(available),
    );
    assert_eq!(outcome, ProbeOutcome::Unauthorized { http_status: 400 });

    let (outcome, _) =
        classify_generation(ProviderKind::Gemini, &exchange(404, "{}", &[]), Box::new(available));
    assert!(outcome.denies_model());
    let (outcome, _) = classify_generation(
        ProviderKind::Anthropic,
        &exchange(529, "{}", &[]),
        Box::new(available),
    );
    assert!(matches!(outcome, ProbeOutcome::Unavailable { http_status: Some(529), .. }));
}

#[test]
fn embedding_bodies_of_every_protocol_give_their_dimensions() {
    assert_eq!(embedding_dimensions(r#"{"embedding":{"values":[0.1,0.2,0.3]}}"#), Some(3));
    assert_eq!(embedding_dimensions(r#"{"data":[{"embedding":[0.1,0.2]}]}"#), Some(2));
    assert_eq!(embedding_dimensions(r#"{"embeddings":[[0.1]]}"#), Some(1));
    assert_eq!(embedding_dimensions(r#"{"embeddings":[[]]}"#), None);
    assert_eq!(embedding_dimensions("not json"), None);
}

#[test]
fn the_probe_audio_is_one_second_of_valid_silent_wav() {
    let wav = silent_wav();
    assert_eq!(&wav[..4], b"RIFF");
    assert_eq!(&wav[8..16], b"WAVEfmt ");
    assert_eq!(wav.len(), 44 + 32_000);
    assert!(wav[44..].iter().all(|byte| *byte == 0));
}

#[test]
fn a_target_never_shows_its_key_and_requires_one_when_the_protocol_does() -> TestResult {
    let target = DiscoveryTarget::with_credential(
        ProviderKind::Gemini,
        None,
        false,
        Some("AIza-secret-value".to_owned()),
    )?;
    assert!(!format!("{target:?}").contains("secret"));
    assert!(target.base_url().starts_with("https://"));
    assert!(matches!(
        DiscoveryTarget::with_credential(ProviderKind::Anthropic, None, false, None),
        Err(DiscoveryError::MissingCredential(_))
    ));
    assert!(DiscoveryTarget::with_credential(ProviderKind::Ollama, None, true, None).is_ok());
    Ok(())
}

#[test]
fn a_key_given_instead_of_a_variable_name_is_never_echoed() {
    let long_name = "A".repeat(129);
    for given in ["sk-abc123-secret-value", "gemini_api_key", "GEMINI API KEY", long_name.as_str()]
    {
        let error = DiscoveryTarget::from_environment(ProviderKind::Gemini, None, false, given)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        assert!(error.contains("pas la clé elle-même"), "{given}: {error}");
        assert!(!error.contains(given), "{error}");
    }
    let missing = DiscoveryTarget::from_environment(
        ProviderKind::Gemini,
        None,
        false,
        "NEMO_TEST_VARIABLE_THAT_IS_NEVER_SET",
    );
    assert!(matches!(
        missing,
        Err(DiscoveryError::MissingVariable(ref name)) if name == "NEMO_TEST_VARIABLE_THAT_IS_NEVER_SET"
    ));
}

#[test]
fn an_unsupported_capability_is_reported_without_any_request() -> TestResult {
    // Adresse injoignable : un sondage qui enverrait une requête échouerait autrement.
    let target = DiscoveryTarget::with_credential(
        ProviderKind::Anthropic,
        None,
        false,
        Some("key".to_owned()),
    )?;
    let report = ProviderDiscovery::new(target)?.probe("claude-x", AiCapability::Embeddings);
    assert_eq!(report.outcome, ProbeOutcome::Unsupported);
    Ok(())
}

struct Route {
    path_prefix: &'static str,
    status: &'static str,
    body: String,
}

struct TestServer {
    base_url: String,
    requests: Receiver<String>,
    handle: JoinHandle<()>,
}

/// Serveur local qui répond aux requêtes dans l'ordre, une route par requête.
fn spawn_server(routes: Vec<Route>) -> Result<TestServer, Box<dyn Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let (sender, requests) = mpsc::channel();
    let handle = thread::spawn(move || {
        for route in routes {
            let Ok((mut stream, _)) = listener.accept() else { return };
            let request = read_request(&mut stream);
            let (status, body) = if request
                .split_whitespace()
                .nth(1)
                .is_some_and(|path| path.starts_with(route.path_prefix))
            {
                (route.status, route.body)
            } else {
                ("404 Not Found", "{}".to_owned())
            };
            let _ = sender.send(request);
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    Ok(TestServer { base_url: format!("http://{address}"), requests, handle })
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
                let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") else {
                    continue;
                };
                let length = String::from_utf8_lossy(&bytes[..end])
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or_default();
                if bytes.len() >= end + 4 + length {
                    break;
                }
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn finish(server: TestServer) -> Result<Vec<String>, Box<dyn Error>> {
    server.handle.join().map_err(|_| "serveur de test interrompu")?;
    Ok(server.requests.try_iter().collect())
}

#[test]
fn gemini_listing_follows_pages_and_sends_the_key_in_a_header() -> TestResult {
    let server = spawn_server(vec![
        Route {
            path_prefix: "/models?pageSize=1000",
            status: "200 OK",
            body: json!({ "models": [{ "name": "models/b" }], "nextPageToken": "t/2=" })
                .to_string(),
        },
        Route {
            path_prefix: "/models?pageSize=1000&pageToken=t%2F2%3D",
            status: "200 OK",
            body: json!({ "models": [{ "name": "models/a" }] }).to_string(),
        },
    ])?;
    let target = DiscoveryTarget::with_credential(
        ProviderKind::Gemini,
        Some(server.base_url.clone()),
        true,
        Some("gemini-key".to_owned()),
    )?;
    let listing = ProviderDiscovery::new(target)?.list_models()?;
    let ids: Vec<&str> = listing.models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(ids, ["a", "b"]);
    let requests = finish(server)?;
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().all(|request| request.contains("x-goog-api-key: gemini-key")));
    assert!(requests.iter().all(|request| !request.contains("key=")));
    Ok(())
}

#[test]
fn a_refused_key_is_reported_without_the_response_body() -> TestResult {
    let server = spawn_server(vec![Route {
        path_prefix: "/v1/models",
        status: "401 Unauthorized",
        body: json!({ "error": { "message": "invalid x-api-key sk-ant-secret" } }).to_string(),
    }])?;
    let target = DiscoveryTarget::with_credential(
        ProviderKind::Anthropic,
        Some(server.base_url.clone()),
        true,
        Some("sk-ant-secret".to_owned()),
    )?;
    let error = ProviderDiscovery::new(target)?.list_models().err();
    finish(server)?;
    assert_eq!(error, Some(DiscoveryError::Unauthorized(401)));
    assert!(!error.map(|error| error.to_string()).unwrap_or_default().contains("secret"));
    Ok(())
}

#[test]
fn gemini_key_refused_with_a_400_is_a_refused_key() -> TestResult {
    let invalid_key = r#"{"error":{"code":400,"status":"INVALID_ARGUMENT","details":[{"reason":"API_KEY_INVALID"}]}}"#;
    let server = spawn_server(vec![Route {
        path_prefix: "/models?pageSize=1000",
        status: "400 Bad Request",
        body: invalid_key.to_owned(),
    }])?;
    let target = DiscoveryTarget::with_credential(
        ProviderKind::Gemini,
        Some(server.base_url.clone()),
        true,
        Some("bad".to_owned()),
    )?;
    let error = ProviderDiscovery::new(target)?.list_models().err();
    finish(server)?;
    assert_eq!(error, Some(DiscoveryError::Unauthorized(400)));
    Ok(())
}

#[test]
fn ollama_listing_details_each_local_model() -> TestResult {
    let server = spawn_server(vec![
        Route {
            path_prefix: "/api/tags",
            status: "200 OK",
            body: json!({ "models": [{ "name": "qwen3:8b" }] }).to_string(),
        },
        Route {
            path_prefix: "/api/show",
            status: "200 OK",
            body: json!({
                "capabilities": ["completion"],
                "model_info": { "general.architecture": "qwen3", "qwen3.context_length": 40_960 }
            })
            .to_string(),
        },
    ])?;
    let target = DiscoveryTarget::with_credential(
        ProviderKind::Ollama,
        Some(server.base_url.clone()),
        true,
        None,
    )?;
    let listing = ProviderDiscovery::new(target)?.list_models()?;
    let requests = finish(server)?;
    assert_eq!(listing.models[0].context_tokens, Some(40_960));
    assert!(requests[1].contains("\"model\":\"qwen3:8b\""));
    Ok(())
}

#[test]
fn a_generation_probe_sends_the_production_request_and_checks_the_json() -> TestResult {
    let server = spawn_server(vec![Route {
        path_prefix: "/chat/completions",
        status: "200 OK",
        body: json!({
            "choices": [{ "message": { "content": "{\"ok\": true}" }, "finish_reason": "stop" }],
            "usage": { "prompt_tokens": 20, "completion_tokens": 5 }
        })
        .to_string(),
    }])?;
    let target = DiscoveryTarget::with_credential(
        ProviderKind::OpenAiCompatible,
        Some(server.base_url.clone()),
        true,
        Some("compatible-key".to_owned()),
    )?;
    let report = ProviderDiscovery::new(target)?.probe("small-model", AiCapability::Decision);
    let requests = finish(server)?;
    assert_eq!(report.outcome, ProbeOutcome::Available { embedding_dimensions: None });
    assert_eq!(report.capability, AiCapability::Decision);
    assert!(requests[0].contains("authorization: Bearer compatible-key"));
    assert!(requests[0].contains("\"model\":\"small-model\""));
    Ok(())
}

#[test]
fn an_embedding_probe_reports_the_vector_size() -> TestResult {
    let server = spawn_server(vec![Route {
        path_prefix: "/api/embed",
        status: "200 OK",
        body: json!({ "embeddings": [[0.1, 0.2, 0.3, 0.4]] }).to_string(),
    }])?;
    let target = DiscoveryTarget::with_credential(
        ProviderKind::Ollama,
        Some(server.base_url.clone()),
        true,
        None,
    )?;
    let report =
        ProviderDiscovery::new(target)?.probe("nomic-embed-text", AiCapability::Embeddings);
    finish(server)?;
    assert_eq!(report.outcome, ProbeOutcome::Available { embedding_dimensions: Some(4) });
    Ok(())
}

fn listed_model(id: &str, context: u32, output: u32) -> DiscoveredModel {
    let mut model = DiscoveredModel::new(id, ProviderKind::Gemini);
    model.context_tokens = Some(context);
    model.output_tokens = Some(output);
    model.capabilities.insert(AiCapability::TextGeneration, Evidence::Stated);
    model.capabilities.insert(AiCapability::Decision, Evidence::Stated);
    model
}

fn gemini_profile(id: &str, model: &str) -> crate::ProviderProfile {
    crate::ProviderProfile::new(id.to_owned(), ProviderKind::Gemini, model.to_owned())
}

#[test]
fn a_refresh_fills_empty_values_and_keeps_those_set_by_hand() -> TestResult {
    let listing =
        ModelListing::new(ProviderKind::Gemini, vec![listed_model("flash", 1_048_576, 65_536)]);
    let mut profile = gemini_profile("flash-profile", "flash");
    let plan = plan_profile_refresh(&profile, Some(&listing), &[]);
    assert_eq!(plan.status, ModelStatus::Listed);
    assert_eq!(plan.updates.len(), 2);
    let seen = profile.clone();
    apply_refresh(&mut profile, &seen, &plan.updates, "2026-12-20T10:00:00Z")?;
    assert_eq!(profile.max_context_tokens, Some(1_048_576));
    assert_eq!(profile.discovered.max_context_tokens, Some(1_048_576));
    assert_eq!(RefreshField::MaxContextTokens.origin(&profile), ValueOrigin::Discovered);

    // Le fournisseur change ses limites : une valeur écrite par refresh suit.
    let grown =
        ModelListing::new(ProviderKind::Gemini, vec![listed_model("flash", 2_000_000, 65_536)]);
    let plan = plan_profile_refresh(&profile, Some(&grown), &[]);
    assert_eq!(plan.updates.len(), 1);
    assert_eq!(plan.updates[0].proposed, 2_000_000);

    // Une valeur changée à la main n'est plus jamais remplacée.
    profile.max_context_tokens = Some(200_000);
    assert_eq!(RefreshField::MaxContextTokens.origin(&profile), ValueOrigin::Manual);
    let plan = plan_profile_refresh(&profile, Some(&grown), &[]);
    assert!(plan.updates.is_empty());
    assert_eq!(plan.manual.len(), 1);
    assert_eq!(plan.manual[0].published, 2_000_000);
    let forced = FieldUpdate {
        field: RefreshField::MaxContextTokens,
        current: Some(200_000),
        proposed: 2_000_000,
        source: ValueSource::Listing,
    };
    let seen = profile.clone();
    assert!(apply_refresh(&mut profile, &seen, &[forced], "2026-12-20T11:00:00Z").is_err());
    assert_eq!(profile.max_context_tokens, Some(200_000));
    Ok(())
}

#[test]
fn a_refresh_planned_on_an_older_read_changes_nothing() -> TestResult {
    let listing =
        ModelListing::new(ProviderKind::Gemini, vec![listed_model("flash", 1_048_576, 65_536)]);
    let seen = gemini_profile("flash-profile", "flash");
    let plan = plan_profile_refresh(&seen, Some(&listing), &[]);
    assert_eq!(plan.updates.len(), 2);

    // Une autre commande a fixé une limite pendant le rafraîchissement.
    let mut limited = seen.clone();
    limited.max_context_tokens = Some(200_000);
    let before = limited.clone();
    let refused = apply_refresh(&mut limited, &seen, &plan.updates, "2026-12-20T10:00:00Z");
    assert_eq!(refused, Err(RefreshApplyError::Changed("max_context_tokens")));
    assert_eq!(limited, before, "aucune valeur n'est écrite à moitié");

    // Elle a changé de modèle : les valeurs publiées pour l'ancien ne valent plus.
    let mut retargeted = seen.clone();
    retargeted.model = "pro".to_owned();
    let refused = apply_refresh(&mut retargeted, &seen, &plan.updates, "2026-12-20T10:00:00Z");
    assert!(matches!(refused, Err(RefreshApplyError::Changed(_))));
    assert_eq!(retargeted.max_context_tokens, None);

    // Elle l'a rattaché à une connexion : quotas et clé ne sont plus les mêmes.
    let mut attached = seen.clone();
    attached.connection = Some("google".to_owned());
    let refused = apply_refresh(&mut attached, &seen, &plan.updates, "2026-12-20T10:00:00Z");
    assert_eq!(refused, Err(RefreshApplyError::Changed("autre connexion")));

    // Un autre réglage, que le plan ne touche pas, ne bloque rien.
    let mut tuned = seen.clone();
    tuned.temperature = 0.5;
    apply_refresh(&mut tuned, &seen, &plan.updates, "2026-12-20T10:00:00Z")?;
    assert_eq!(tuned.max_context_tokens, Some(1_048_576));
    Ok(())
}

#[test]
fn a_profile_set_before_any_refresh_counts_as_set_by_hand() {
    let listing =
        ModelListing::new(ProviderKind::Gemini, vec![listed_model("flash", 1_048_576, 65_536)]);
    let mut profile = gemini_profile("flash-profile", "flash");
    profile.max_context_tokens = Some(1_048_576);
    profile.max_supported_output_tokens = Some(8_192);
    let plan = plan_profile_refresh(&profile, Some(&listing), &[]);
    assert!(plan.updates.is_empty(), "aucune valeur existante n'est remplacée");
    assert_eq!(plan.manual.len(), 1, "seule la valeur différente est signalée");
}

#[test]
fn quotas_observed_by_a_test_are_proposed_only_with_a_known_window() {
    let mut profile = gemini_profile("compat", "m");
    profile.kind = ProviderKind::OpenAiCompatible;
    let report = |rate_limits: ObservedRateLimits| ProbeReport {
        model: "m".to_owned(),
        capability: AiCapability::TextGeneration,
        outcome: ProbeOutcome::Available { embedding_dimensions: None },
        rate_limits,
        elapsed_ms: 1,
    };
    let unqualified = ObservedRateLimits {
        unqualified_requests_limit: Some(14_400),
        ..ObservedRateLimits::default()
    };
    let plan = plan_profile_refresh(&profile, None, &[report(unqualified)]);
    assert!(plan.updates.is_empty());
    assert_eq!(plan.status, ModelStatus::Unknown);

    let per_minute =
        ObservedRateLimits { requests_per_minute: Some(50), ..ObservedRateLimits::default() };
    let plan = plan_profile_refresh(&profile, None, &[report(per_minute)]);
    assert_eq!(plan.updates[0].field, RefreshField::MaxRequestsPerMinute);
    assert_eq!(plan.updates[0].source, ValueSource::ResponseHeaders);
}

#[test]
fn a_model_is_missing_only_when_the_list_and_the_tests_agree() {
    let listing =
        ModelListing::new(ProviderKind::Gemini, vec![listed_model("flash", 1_048_576, 65_536)]);
    let profile = gemini_profile("old", "old-model");
    let probe = |outcome: ProbeOutcome| ProbeReport {
        model: "old-model".to_owned(),
        capability: AiCapability::TextGeneration,
        outcome,
        rate_limits: ObservedRateLimits::default(),
        elapsed_ms: 1,
    };
    let unconfirmed = plan_profile_refresh(&profile, Some(&listing), &[]);
    assert!(unconfirmed.missing && !unconfirmed.missing_confirmed);
    let confirmed =
        plan_profile_refresh(&profile, Some(&listing), &[probe(ProbeOutcome::NotFound)]);
    assert!(confirmed.missing && confirmed.missing_confirmed);
    // Un modèle que la liste déclare retiré : le fournisseur le dit, sans test.
    let mut retired_model = listed_model("old-model", 200_000, 8_192);
    retired_model.lifecycle = Some("retired".to_owned());
    let retiring = ModelListing::new(ProviderKind::Gemini, vec![retired_model]);
    let retired = plan_profile_refresh(&profile, Some(&retiring), &[]);
    assert_eq!(retired.status, ModelStatus::Retired);
    assert!(retired.missing && retired.missing_confirmed);
    let answering = plan_profile_refresh(&profile, Some(&retiring), &[probe(available(""))]);
    assert!(!answering.missing, "un modèle qui répond existe encore");
    let truncated = listing.clone().with_truncation(Some(TruncationReason::RepeatedCursor));
    let plan = plan_profile_refresh(&profile, Some(&truncated), &[]);
    assert_eq!(plan.status, ModelStatus::Unknown, "une liste coupée ne prouve rien");
    assert!(!plan.missing);
    let empty = ModelListing::new(ProviderKind::Gemini, Vec::new());
    let plan = plan_profile_refresh(&profile, Some(&empty), &[]);
    assert_eq!(
        plan.status,
        ModelStatus::Unknown,
        "une clé qui ne voit aucun modèle est mal réglée"
    );
    assert!(!plan.missing);
    let exhausted =
        ProbeOutcome::QuotaExhausted { limit: None, window: None, retry_after_seconds: None };
    assert!(!plan_profile_refresh(&profile, Some(&listing), &[probe(exhausted)]).missing);
    assert!(!plan_profile_refresh(&profile, None, &[]).missing, "sans liste, rien n'est conclu");
}

#[test]
fn suggestions_rely_only_on_published_criteria() {
    let mut deprecated = listed_model("old", 128_000, 8_192);
    deprecated.lifecycle = Some("deprecated".to_owned());
    let mut unknown_limits = DiscoveredModel::new("mystery", ProviderKind::Gemini);
    unknown_limits.capabilities.insert(AiCapability::TextGeneration, Evidence::Unknown);
    let listing = ModelListing::new(
        ProviderKind::Gemini,
        vec![
            listed_model("current", 128_000, 8_192),
            listed_model("bigger", 1_000_000, 65_536),
            listed_model("smaller", 32_000, 8_192),
            listed_model("same", 128_000, 8_192),
            deprecated,
            unknown_limits,
        ],
    );
    let profile = gemini_profile("main", "current");
    let suggestions = suggest_models(&listing, &[&profile], &[]);
    assert_eq!(suggestions.len(), 1);
    assert_eq!(suggestions[0].model, "bigger");
    assert!(
        suggestions[0]
            .reasons
            .contains(&SuggestionReason::LargerContext { current: 128_000, candidate: 1_000_000 })
    );

    let gone = gemini_profile("gone", "vanished");
    let replacements = suggest_models(&listing, &[&gone], &["bigger"]);
    assert!(
        replacements
            .iter()
            .all(|suggestion| suggestion.reasons[0] == SuggestionReason::CurrentMissing)
    );
    assert!(
        replacements
            .iter()
            .all(|suggestion| suggestion.model != "old" && suggestion.model != "mystery")
    );
}

/// Curseurs demandés, dans l'ordre.
type AskedCursors = std::rc::Rc<std::cell::RefCell<Vec<Option<String>>>>;

/// Pages fournies dans l'ordre ; note chaque curseur demandé.
fn scripted_pages(
    pages: Vec<Result<NextPage, DiscoveryError>>,
) -> (impl FnMut(Option<&str>) -> Result<Page, DiscoveryError>, AskedCursors) {
    let asked = AskedCursors::default();
    let log = std::rc::Rc::clone(&asked);
    let mut pages = pages.into_iter();
    let fetch = move |cursor: Option<&str>| {
        log.borrow_mut().push(cursor.map(str::to_owned));
        let index = log.borrow().len();
        let next = pages.next().unwrap_or(Ok(NextPage::End))?;
        Ok(Page {
            models: vec![DiscoveredModel::new(format!("m{index}"), ProviderKind::Gemini)],
            next,
            ignored: 0,
        })
    };
    (fetch, asked)
}

fn cursor(token: &str) -> Result<NextPage, DiscoveryError> {
    Ok(NextPage::Cursor(token.to_owned()))
}

#[test]
fn pagination_reports_why_a_listing_is_incomplete() -> TestResult {
    let (fetch, _) = scripted_pages(vec![Ok(NextPage::End)]);
    assert_eq!(paginated(fetch)?.truncation, None, "une seule page");
    let (fetch, asked) = scripted_pages(vec![cursor("A"), Ok(NextPage::End)]);
    let fetched = paginated(fetch)?;
    assert_eq!((fetched.models.len(), fetched.truncation), (2, None));
    assert_eq!(*asked.borrow(), [None, Some("A".to_owned())]);
    let (fetch, _) = scripted_pages(vec![cursor("A"), cursor("A")]);
    assert_eq!(paginated(fetch)?.truncation, Some(TruncationReason::RepeatedCursor));
    let (fetch, asked) = scripted_pages(vec![cursor("A"), cursor("B"), cursor("A")]);
    let fetched = paginated(fetch)?;
    assert_eq!(fetched.truncation, Some(TruncationReason::RepeatedCursor), "cycle A, B, A");
    assert_eq!(fetched.models.len(), 3, "les pages lues restent listées");
    assert_eq!(asked.borrow().len(), 3, "aucune page relue");
    let (fetch, _) = scripted_pages(vec![Ok(NextPage::MoreWithoutCursor)]);
    assert_eq!(paginated(fetch)?.truncation, Some(TruncationReason::MissingCursor));
    let distinct = (0..20).map(|index| cursor(&format!("c{index}"))).collect();
    let (fetch, asked) = scripted_pages(distinct);
    assert_eq!(paginated(fetch)?.truncation, Some(TruncationReason::PageLimit));
    assert_eq!(asked.borrow().len(), 20);
    let (fetch, _) =
        scripted_pages(vec![cursor("A"), Err(DiscoveryError::Transport("coupure".to_owned()))]);
    assert_eq!(
        paginated(fetch).err(),
        Some(DiscoveryError::Transport("coupure".to_owned())),
        "une page en erreur fait échouer la liste, jamais une liste partielle"
    );
    Ok(())
}

#[test]
fn gemini_pages_reject_malformed_fields_but_accept_an_empty_page() -> TestResult {
    let empty = parse_gemini_page(&json!({}))?;
    assert!(empty.models.is_empty());
    assert_eq!(empty.next, NextPage::End, "Gemini omet une liste vide");
    assert_eq!(
        parse_gemini_page(&json!({ "models": [], "nextPageToken": "" }))?.next,
        NextPage::End
    );
    assert!(matches!(
        parse_gemini_page(&json!({ "models": "a" })),
        Err(DiscoveryError::InvalidResponse(_))
    ));
    assert!(matches!(
        parse_gemini_page(&json!({ "models": [], "nextPageToken": 2 })),
        Err(DiscoveryError::InvalidResponse(_))
    ));
    Ok(())
}

#[test]
fn anthropic_pages_follow_has_more_even_without_last_id() -> TestResult {
    let page = |value: serde_json::Value| parse_anthropic_page(&value).map(|page| page.next);
    assert_eq!(
        page(json!({ "data": [{ "id": "a" }], "has_more": true, "last_id": "z" }))?,
        NextPage::Cursor("z".to_owned())
    );
    assert_eq!(
        page(json!({ "data": [{ "id": "a" }, { "id": "b" }], "has_more": true }))?,
        NextPage::Cursor("b".to_owned()),
        "sans last_id, la suite part du dernier modèle reçu"
    );
    assert_eq!(page(json!({ "data": [], "has_more": true }))?, NextPage::MoreWithoutCursor);
    assert_eq!(page(json!({ "data": [{ "id": "a" }], "has_more": false }))?, NextPage::End);
    assert!(matches!(page(json!({ "has_more": false })), Err(DiscoveryError::InvalidResponse(_))));
    assert!(matches!(
        page(json!({ "data": [], "has_more": "yes" })),
        Err(DiscoveryError::InvalidResponse(_))
    ));
    Ok(())
}

#[test]
fn an_openai_list_announcing_more_is_incomplete() -> TestResult {
    for kind in [ProviderKind::OpenAi, ProviderKind::OpenAiCompatible] {
        let fetched =
            parse_openai_list(kind, &json!({ "data": [{ "id": "a" }], "has_more": true }))?;
        assert_eq!(fetched.truncation, Some(TruncationReason::MissingCursor));
        let fetched = parse_openai_list(kind, &json!({ "data": [{ "id": "a" }] }))?;
        assert_eq!(fetched.truncation, None);
        assert!(matches!(
            parse_openai_list(kind, &json!({ "data": [], "has_more": 1 })),
            Err(DiscoveryError::InvalidResponse(_))
        ));
    }
    Ok(())
}

#[test]
fn a_server_repeating_its_cursor_yields_an_incomplete_listing() -> TestResult {
    let page = json!({ "data": [{ "id": "claude-a" }], "has_more": true, "last_id": "claude-a" })
        .to_string();
    let server = spawn_server(vec![
        Route { path_prefix: "/v1/models?limit=1000", status: "200 OK", body: page.clone() },
        Route {
            path_prefix: "/v1/models?limit=1000&after_id=claude-a",
            status: "200 OK",
            body: page,
        },
    ])?;
    let target = DiscoveryTarget::with_credential(
        ProviderKind::Anthropic,
        Some(server.base_url.clone()),
        true,
        Some("key".to_owned()),
    )?;
    let listing = ProviderDiscovery::new(target)?.list_models()?;
    assert_eq!(finish(server)?.len(), 2, "la page répétée n'est pas relue en boucle");
    assert!(listing.truncated);
    assert_eq!(listing.truncation, Some(TruncationReason::RepeatedCursor));
    assert_eq!(listing.models.len(), 1, "les doublons sont fusionnés");
    let json = serde_json::to_value(&listing)?;
    assert_eq!(json["truncation"], "repeated_cursor");
    assert_eq!(json["truncated"], true);
    Ok(())
}

#[test]
fn listed_ids_a_profile_would_refuse_are_dropped_and_counted() -> TestResult {
    let long = "x".repeat(300);
    let fetched = parse_openai_list(
        ProviderKind::OpenAiCompatible,
        &json!({ "data": [
            { "id": "good-model" },
            { "id": long },
            { "id": "with space" },
            { "id": "bell\u{7}" },
            { "id": "" },
            { "object": "model" }
        ] }),
    )?;
    let ids: Vec<&str> = fetched.models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(ids, ["good-model"]);
    assert_eq!(fetched.ignored, 5);
    let page = parse_gemini_page(&json!({ "models": [
        { "name": "models/gemini-ok" }, { "name": "models/../tuned?x=1" }
    ] }))?;
    assert_eq!(page.models.len(), 1);
    assert_eq!(page.ignored, 1, "Gemini place l'identifiant dans l'URL");
    Ok(())
}

#[test]
fn display_names_and_string_lists_are_cleaned_and_bounded() -> TestResult {
    let fetched = parse_openai_list(
        ProviderKind::OpenAiCompatible,
        &json!({ "data": [{
            "id": "m",
            "name": "\u{1b}[31mRouge\u{1b}[0m \u{202e}inversé\u{1b}]8;;http://x\u{7}lien",
            "architecture": {
                "input_modalities": (0..40).map(|index| format!("mode{index}")).chain(["y".repeat(65)]).collect::<Vec<_>>()
            }
        }, {
            "id": "long",
            "name": "n".repeat(500)
        }] }),
    )?;
    let model = &fetched.models[0];
    assert_eq!(model.display_name.as_deref(), Some("Rouge inversélien"));
    assert_eq!(model.input_modalities.len(), 32, "liste gardée bornée");
    assert!(model.input_modalities.iter().all(|mode| mode.chars().count() <= 64));
    assert_eq!(
        fetched.models[1].display_name.as_deref().map(|name| name.chars().count()),
        Some(128)
    );
    Ok(())
}

#[test]
fn a_listing_keeps_at_most_ten_thousand_models() -> TestResult {
    let data: Vec<serde_json::Value> =
        (0..10_001).map(|index| json!({ "id": format!("m{index:05}") })).collect();
    let fetched = parse_openai_list(ProviderKind::OpenAiCompatible, &json!({ "data": data }))?;
    assert_eq!(fetched.models.len(), 10_000);
    assert_eq!(fetched.truncation, Some(TruncationReason::EntryLimit));
    let pages: Vec<Result<NextPage, DiscoveryError>> =
        (0..20).map(|index| cursor(&format!("c{index}"))).collect();
    let mut pages = pages.into_iter();
    let big_page = move |_: Option<&str>| {
        Ok(Page {
            models: (0..4_000)
                .map(|index| DiscoveredModel::new(format!("p{index}"), ProviderKind::Gemini))
                .collect(),
            next: pages.next().unwrap_or(Ok(NextPage::End))?,
            ignored: 0,
        })
    };
    let fetched = paginated(big_page)?;
    assert_eq!(fetched.models.len(), 10_000);
    assert_eq!(fetched.truncation, Some(TruncationReason::EntryLimit), "pas de page de plus");
    Ok(())
}

/// Serveur Ollama dont `/api/show` répond après `delay` : la liste, elle, répond
/// tout de suite.
fn spawn_slow_ollama(names: &[&str], delay: Duration) -> Result<TestServer, Box<dyn Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let tags =
        json!({ "models": names.iter().map(|name| json!({ "name": name })).collect::<Vec<_>>() })
            .to_string();
    let (sender, requests) = mpsc::channel();
    let handle = thread::spawn(move || {
        for (index, stream) in listener.incoming().enumerate() {
            let Ok(mut stream) = stream else { return };
            let request = read_request(&mut stream);
            let _ = sender.send(request);
            let body = if index == 0 {
                tags.clone()
            } else {
                // Le client a renoncé avant : plus aucune requête n'arrivera.
                thread::sleep(delay);
                "{}".to_owned()
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            if index > 0 {
                return;
            }
        }
    });
    Ok(TestServer { base_url: format!("http://{address}"), requests, handle })
}

#[test]
fn ollama_details_stop_at_their_time_budget_but_every_name_stays() -> TestResult {
    let names = ["a:1", "b:1", "c:1", "d:1"];
    let server = spawn_slow_ollama(&names, Duration::from_millis(1_500))?;
    let target = DiscoveryTarget::with_credential(
        ProviderKind::Ollama,
        Some(server.base_url.clone()),
        true,
        None,
    )?;
    let discovery = ProviderDiscovery::new(target)?.with_details_budget(Duration::from_millis(700));
    let started = std::time::Instant::now();
    let listing = discovery.list_models()?;
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(2), "la liste tient son budget : {elapsed:?}");
    let ids: Vec<&str> = listing.models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(ids, names, "tous les noms restent listés");
    assert_eq!(listing.details_skipped, 4);
    assert!(listing.details_budget_reached);
    assert!(!listing.truncated, "des détails manquants ne coupent pas la liste");
    let requests = finish(server)?;
    assert_eq!(requests.len(), 2, "aucune requête de détails après le budget");
    Ok(())
}

#[test]
fn ollama_keeps_every_name_beyond_the_detail_request_cap() -> TestResult {
    let names: Vec<String> = (0..600).map(|index| format!("m{index:03}:latest")).collect();
    let mut routes = vec![Route {
        path_prefix: "/api/tags",
        status: "200 OK",
        body: json!({ "models": names.iter().map(|name| json!({ "name": name })).collect::<Vec<_>>() })
            .to_string(),
    }];
    routes.extend((0..500).map(|_| Route {
        path_prefix: "/api/show",
        status: "200 OK",
        body: json!({ "capabilities": ["completion"] }).to_string(),
    }));
    let server = spawn_server(routes)?;
    let target = DiscoveryTarget::with_credential(
        ProviderKind::Ollama,
        Some(server.base_url.clone()),
        true,
        None,
    )?;
    let listing = ProviderDiscovery::new(target)?.list_models()?;
    assert_eq!(finish(server)?.len(), 501);
    assert_eq!(listing.models.len(), 600);
    assert_eq!(listing.details_skipped, 100);
    assert!(!listing.details_budget_reached);
    assert!(!listing.truncated);
    Ok(())
}

#[test]
fn a_404_blames_the_model_only_when_nothing_else_can_be_missing() {
    let not_found = |kind: ProviderKind, capability: AiCapability, body: &str| {
        classify(
            kind,
            &probe_route(kind, capability),
            &exchange(404, body, &[]),
            Box::new(available),
        )
        .0
    };
    let ambiguous = |route: &str| ProbeOutcome::RouteOrModelNotFound { route: route.to_owned() };
    use AiCapability::{Embeddings, TextGeneration, Transcription};
    use ProviderKind::{Anthropic, Gemini, LlamaCpp, Ollama, OpenAi, OpenAiCompatible};
    // Modèle dans le chemin, ou route qui existe toujours.
    assert_eq!(not_found(Gemini, TextGeneration, "{}"), ProbeOutcome::NotFound);
    assert_eq!(not_found(Gemini, Embeddings, "{}"), ProbeOutcome::NotFound);
    assert_eq!(not_found(Anthropic, TextGeneration, "{}"), ProbeOutcome::NotFound);
    assert_eq!(not_found(Ollama, TextGeneration, "404 page not found"), ProbeOutcome::NotFound);
    // Route qu'un service compatible peut ne pas servir.
    assert_eq!(not_found(OpenAiCompatible, Embeddings, "{}"), ambiguous("/embeddings"));
    assert_eq!(not_found(OpenAi, TextGeneration, "{}"), ambiguous("/chat/completions"));
    assert_eq!(not_found(LlamaCpp, Embeddings, ""), ambiguous("/v1/embeddings"));
    assert_eq!(not_found(Gemini, Transcription, "{}"), ambiguous("/interactions"));
    assert_eq!(not_found(Ollama, Embeddings, "404 page not found"), ambiguous("/api/embed"));
    // Le refus nomme le modèle.
    assert_eq!(
        not_found(Ollama, Embeddings, r#"{"error":"model \"x\" not found, try pulling it first"}"#),
        ProbeOutcome::NotFound
    );
    assert_eq!(
        not_found(OpenAiCompatible, Embeddings, r#"{"error":{"code":"model_not_found"}}"#),
        ProbeOutcome::NotFound
    );
    assert_eq!(
        not_found(OpenAi, TextGeneration, r#"{"error":{"type":"not_found_error"}}"#),
        ProbeOutcome::NotFound
    );
    assert!(!ambiguous("/embeddings").denies_model(), "un 404 ambigu ne prouve rien");
}

#[test]
fn a_redirect_is_refused_with_a_neutral_message_and_a_clean_target() {
    let redirected = |location: &'static str| {
        classify_generation(
            ProviderKind::OpenAiCompatible,
            &exchange(301, "", &[("location", location)]),
            Box::new(available),
        )
        .0
    };
    assert_eq!(
        redirected("https://user:pass@other.example:8443/v1/models?key=secret#frag"),
        ProbeOutcome::Redirected {
            http_status: 301,
            location: Some("https://other.example:8443/v1/models".to_owned())
        }
    );
    assert_eq!(
        redirected("/v2/chat?token=x"),
        ProbeOutcome::Redirected { http_status: 301, location: Some("/v2/chat".to_owned()) }
    );
    assert_eq!(
        redirected("javascript:alert(1)"),
        ProbeOutcome::Redirected { http_status: 301, location: None }
    );
    let message = DiscoveryError::Redirect {
        status: 302,
        location: Some("https://other.example/".to_owned()),
    }
    .to_string();
    assert_eq!(
        message,
        "redirection refusée (HTTP 302 vers https://other.example/) : Nemo ne suit pas les redirections, pour ne jamais envoyer la clé à un autre hôte"
    );
    assert!(!message.contains("profil"), "le message ne présume pas d'où vient l'adresse");
}

#[test]
fn only_tests_of_declared_capabilities_confirm_a_disappearance() {
    let listing =
        ModelListing::new(ProviderKind::Gemini, vec![listed_model("flash", 1_048_576, 65_536)]);
    let profile = gemini_profile("old", "old-model");
    let probe = |capability: AiCapability, outcome: ProbeOutcome| ProbeReport {
        model: "old-model".to_owned(),
        capability,
        outcome,
        rate_limits: ObservedRateLimits::default(),
        elapsed_ms: 1,
    };
    let undeclared = plan_profile_refresh(
        &profile,
        Some(&listing),
        &[probe(AiCapability::Embeddings, ProbeOutcome::NotFound)],
    );
    assert!(undeclared.missing, "absent de la liste");
    assert!(!undeclared.missing_confirmed, "un test d'embeddings ne parle pas de ce profil");
    let declared = plan_profile_refresh(
        &profile,
        Some(&listing),
        &[probe(AiCapability::TextGeneration, ProbeOutcome::NotFound)],
    );
    assert!(declared.missing_confirmed);
    let ambiguous = plan_profile_refresh(
        &profile,
        Some(&listing),
        &[probe(
            AiCapability::TextGeneration,
            ProbeOutcome::RouteOrModelNotFound { route: "/chat/completions".to_owned() },
        )],
    );
    assert!(!ambiguous.missing_confirmed, "un 404 ambigu ne confirme rien");
    let answered = plan_profile_refresh(
        &profile,
        Some(&listing),
        &[probe(
            AiCapability::Embeddings,
            ProbeOutcome::Available { embedding_dimensions: Some(8) },
        )],
    );
    assert!(!answered.missing, "un modèle qui répond existe, quel que soit le test");
}

#[test]
fn a_rate_limited_listing_keeps_the_advised_delay_and_names_the_quota_page() {
    let rate_limited = |headers: &[(&'static str, &'static str)], body: &str| match json_body(
        exchange(429, body, headers),
        Some("https://quota.example/limits"),
    ) {
        Err(DiscoveryError::Http { status: 429, message }) => message,
        other => format!("inattendu : {other:?}"),
    };
    let from_header = rate_limited(&[("retry-after", "7")], "");
    assert!(from_header.contains("réessaie dans 7 s"), "{from_header}");
    assert!(from_header.contains("<https://quota.example/limits>"), "{from_header}");
    let gemini = r#"{"error":{"code":429,"status":"RESOURCE_EXHAUSTED","details":[
        {"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"31s"}]}}"#;
    let from_body = rate_limited(&[], gemini);
    assert!(from_body.contains("réessaie dans 31 s"), "{from_body}");
    let without_delay = rate_limited(&[], "");
    assert!(without_delay.contains("réessaie plus tard"), "{without_delay}");
    match json_body(exchange(429, "", &[]), None) {
        Err(DiscoveryError::Http { message, .. }) => assert!(!message.contains("quota à relever")),
        other => panic!("inattendu : {other:?}"),
    }
}

#[test]
fn a_per_minute_429_reports_its_window_and_the_published_delay_only() {
    let per_minute = r#"{"error":{"code":429,"status":"RESOURCE_EXHAUSTED","details":[
        {"@type":"type.googleapis.com/google.rpc.QuotaFailure","violations":[
            {"quotaId":"GenerateRequestsPerMinutePerProjectPerModel-FreeTier","quotaValue":"10"}]},
        {"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"31s"}]}}"#;
    let (outcome, limits) = classify_generation(
        ProviderKind::Gemini,
        &exchange(429, per_minute, &[]),
        Box::new(available),
    );
    assert_eq!(
        outcome,
        ProbeOutcome::QuotaExhausted {
            limit: Some(10),
            window: Some(QuotaWindow::Minute),
            retry_after_seconds: Some(31)
        }
    );
    assert_eq!(limits.requests_per_minute, Some(10));

    // Le délai de l'en-tête Retry-After prime sur celui du corps.
    let (outcome, _) = classify_generation(
        ProviderKind::Gemini,
        &exchange(429, per_minute, &[("retry-after", "12")]),
        Box::new(available),
    );
    assert!(
        matches!(outcome, ProbeOutcome::QuotaExhausted { retry_after_seconds: Some(12), .. }),
        "{outcome:?}"
    );

    // Un serveur compatible OpenAI sans corps : délai de l'en-tête, aucune fenêtre inventée.
    let (outcome, limits) = classify_generation(
        ProviderKind::OpenAiCompatible,
        &exchange(429, "", &[("retry-after", "5")]),
        Box::new(available),
    );
    assert_eq!(
        outcome,
        ProbeOutcome::QuotaExhausted { limit: None, window: None, retry_after_seconds: Some(5) }
    );
    assert_eq!(limits.requests_per_minute, None);
    let (outcome, _) = classify_generation(
        ProviderKind::OpenAiCompatible,
        &exchange(429, "", &[]),
        Box::new(available),
    );
    assert_eq!(
        outcome,
        ProbeOutcome::QuotaExhausted { limit: None, window: None, retry_after_seconds: None }
    );
}

#[test]
fn a_probe_that_times_out_is_unavailable_with_a_plain_reason() {
    assert_eq!(
        unreachable_outcome(&crate::LlmError::Timeout),
        ProbeOutcome::Unavailable { http_status: None, detail: "délai dépassé".to_owned() }
    );
}

#[test]
fn a_timeout_is_reported_as_a_timeout_not_an_unreachable_provider() {
    let error = DiscoveryError::from(crate::LlmError::Timeout);
    assert!(matches!(error, DiscoveryError::Timeout), "{error:?}");
    assert!(!error.to_string().contains("injoignable"));
}

/// Serveur qui accepte les connexions, lit la requête et ne répond jamais.
/// Il garde les connexions ouvertes jusqu'à la fin du test.
struct SilentServer {
    base_url: String,
    release: mpsc::Sender<()>,
    handle: JoinHandle<()>,
}

fn spawn_silent_server() -> Result<SilentServer, Box<dyn Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let address = listener.local_addr()?;
    let (release, released) = mpsc::channel::<()>();
    let handle = thread::spawn(move || {
        let mut held = Vec::new();
        while matches!(released.try_recv(), Err(mpsc::TryRecvError::Empty)) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = read_request(&mut stream);
                    held.push(stream);
                }
                Err(_) => thread::sleep(Duration::from_millis(10)),
            }
        }
    });
    Ok(SilentServer { base_url: format!("http://{address}"), release, handle })
}

fn stop_silent(server: SilentServer) -> TestResult {
    let _ = server.release.send(());
    server.handle.join().map_err(|_| "serveur de test interrompu")?;
    Ok(())
}

#[test]
fn a_server_that_never_answers_makes_every_probe_unavailable_on_timeout() -> TestResult {
    let server = spawn_silent_server()?;
    let target = DiscoveryTarget::with_credential(
        ProviderKind::OpenAiCompatible,
        Some(server.base_url.clone()),
        true,
        Some("key".to_owned()),
    )?;
    let discovery = ProviderDiscovery::new(target)?.with_timeouts(Duration::from_millis(200))?;
    for capability in [AiCapability::TextGeneration, AiCapability::Embeddings] {
        let started = std::time::Instant::now();
        let report = discovery.probe("small-model", capability);
        assert!(started.elapsed() < Duration::from_secs(10), "{capability:?}");
        assert_eq!(
            report.outcome,
            ProbeOutcome::Unavailable { http_status: None, detail: "délai dépassé".to_owned() },
            "{capability:?}"
        );
        assert!(!report.outcome.confirms_access() && !report.outcome.denies_model());
    }
    stop_silent(server)
}

#[test]
fn a_server_that_never_answers_makes_the_listing_time_out() -> TestResult {
    let server = spawn_silent_server()?;
    let target = DiscoveryTarget::with_credential(
        ProviderKind::OpenAiCompatible,
        Some(server.base_url.clone()),
        true,
        Some("key".to_owned()),
    )?;
    let discovery = ProviderDiscovery::new(target)?.with_timeouts(Duration::from_millis(200))?;
    let Err(error) = discovery.list_models() else {
        return Err("la liste ne peut pas aboutir".into());
    };
    assert!(matches!(error, DiscoveryError::Timeout), "{error:?}");
    assert!(!error.to_string().contains("injoignable"));
    stop_silent(server)
}

#[test]
fn a_server_that_never_answers_makes_the_gemini_transcription_probe_time_out() -> TestResult {
    let server = spawn_silent_server()?;
    let target = DiscoveryTarget::with_credential(
        ProviderKind::Gemini,
        Some(server.base_url.clone()),
        true,
        Some("key".to_owned()),
    )?;
    let discovery = ProviderDiscovery::new(target)?.with_timeouts(Duration::from_millis(200))?;
    let started = std::time::Instant::now();
    let report = discovery.probe("flash", AiCapability::Transcription);
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(
        report.outcome,
        ProbeOutcome::Unavailable { http_status: None, detail: "délai dépassé".to_owned() }
    );
    assert!(!report.outcome.confirms_access() && !report.outcome.denies_model());
    stop_silent(server)
}
