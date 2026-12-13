//! Tests de contrat HTTP de la transcription Gemini (serveur local simulé).

use std::error::Error;

use serde_json::json;

use super::{base64_encode, parse_offset_ms};
use crate::{
    AudioPayload, AudioTranscriber, AudioTranscriptionRequest, LlmError, ProviderAdapter,
    ProviderKind, ProviderProfile,
    test_support::{ScriptedReply, ScriptedServer},
};

type TestResult = Result<(), Box<dyn Error>>;

const MODEL: &str = "gemini-3.5-transcribe";

fn gemini_profile(base_url: &str) -> ProviderProfile {
    let mut profile =
        ProviderProfile::new("gemini-asr".to_owned(), ProviderKind::Gemini, MODEL.to_owned());
    profile.base_url = Some(format!("{base_url}/v1beta"));
    profile.credential_env = Some("TEST_GEMINI_KEY".to_owned());
    profile
}

fn request(word_timestamps: bool) -> AudioTranscriptionRequest {
    AudioTranscriptionRequest {
        model: MODEL.to_owned(),
        audio: AudioPayload {
            bytes: b"OggS-audio".to_vec(),
            mime_type: "audio/ogg".to_owned(),
            duration_ms: Some(1_500),
        },
        language_codes: if word_timestamps { vec!["fr".to_owned()] } else { Vec::new() },
        vocabulary: if word_timestamps { vec!["Nemo".to_owned()] } else { Vec::new() },
        word_timestamps,
    }
}

fn completed_interaction() -> String {
    json!({
        "id": "interaction-1",
        "status": "completed",
        "steps": [{
            "type": "model_output",
            "content": [{
                "type": "text",
                "text": "Bonjour Nemo",
                "annotations": [
                    {"type": "word_info", "text": "Bonjour", "language_code": "fr",
                     "start_offset": "0.100s", "end_offset": "0.62s",
                     "start_index": 0, "end_index": 7},
                    {"type": "word_info", "text": " Nemo", "language_code": "fr",
                     "start_offset": "1s", "end_offset": "1.4567s",
                     "start_index": 8, "end_index": 12}
                ]
            }]
        }],
        "usage": {"total_input_tokens": 40, "total_output_tokens": 6, "total_tokens": 46}
    })
    .to_string()
}

fn body_of(request: &str) -> Result<serde_json::Value, Box<dyn Error>> {
    let (_, body) = request.split_once("\r\n\r\n").ok_or("requête HTTP sans corps")?;
    Ok(serde_json::from_str(body)?)
}

#[test]
fn gemini_sends_inline_audio_to_interactions_and_parses_word_timestamps() -> TestResult {
    let server =
        ScriptedServer::spawn(vec![ScriptedReply::json("200 OK", completed_interaction())])?;
    let adapter =
        ProviderAdapter::new(gemini_profile(&server.base_url), Some("test-secret".to_owned()))?;
    let response = adapter.transcribe(&request(true))?;
    let requests = server.finish()?;

    assert_eq!(requests.len(), 1);
    let captured = &requests[0];
    assert!(captured.starts_with("POST /v1beta/interactions HTTP/1.1"));
    assert!(captured.to_ascii_lowercase().contains("x-goog-api-key: test-secret"));
    assert!(!captured.contains("?key="));
    let body = body_of(captured)?;
    assert_eq!(body["model"], MODEL);
    assert_eq!(
        body["input"],
        json!([{"type": "audio", "data": base64_encode(b"OggS-audio"), "mime_type": "audio/ogg"}])
    );
    assert_eq!(
        body["generation_config"]["transcription_config"],
        json!({
            "mode": {"type": "verbatim", "timestamp_granularities": ["word"]},
            "language_codes": ["fr"],
            "custom_vocabulary": ["Nemo"]
        })
    );
    assert_eq!(body["store"], false);
    assert!(!captured.contains("duration_ms"), "la durée locale n'est pas envoyée");

    assert_eq!(response.provider_id, "gemini");
    assert_eq!(response.provider_profile_id, "gemini-asr");
    assert_eq!(response.model, MODEL);
    assert_eq!(response.text, "Bonjour Nemo");
    assert_eq!(response.detected_language.as_deref(), Some("fr"));
    let words: Vec<_> = response
        .words
        .iter()
        .map(|word| (word.text.as_str(), word.start_ms, word.end_ms))
        .collect();
    assert_eq!(words, [("Bonjour", 100, 620), ("Nemo", 1_000, 1_456)]);
    let usage = response.usage.ok_or("usage absent")?;
    assert_eq!(
        (usage.input_tokens, usage.output_tokens, usage.total_tokens),
        (Some(40), Some(6), Some(46))
    );
    Ok(())
}

#[test]
fn gemini_omits_optional_settings_and_words_when_not_requested() -> TestResult {
    let server =
        ScriptedServer::spawn(vec![ScriptedReply::json("200 OK", completed_interaction())])?;
    let adapter =
        ProviderAdapter::new(gemini_profile(&server.base_url), Some("test-secret".to_owned()))?;
    let response = adapter.transcribe(&request(false))?;
    let body = body_of(&server.finish()?[0])?;
    assert_eq!(
        body["generation_config"]["transcription_config"],
        json!({"mode": {"type": "verbatim"}})
    );
    assert!(response.words.is_empty());
    assert_eq!(response.text, "Bonjour Nemo");
    Ok(())
}

#[test]
fn provider_errors_never_expose_the_body_or_the_key() -> TestResult {
    let server = ScriptedServer::spawn(vec![ScriptedReply::json(
        "401 Unauthorized",
        r#"{"error":"test-secret leaked"}"#,
    )])?;
    let adapter =
        ProviderAdapter::new(gemini_profile(&server.base_url), Some("test-secret".to_owned()))?;
    let error = adapter.transcribe(&request(true)).err().ok_or("erreur attendue")?;
    server.finish()?;
    assert!(matches!(error, LlmError::ProviderHttpStatus { status: 401, .. }));
    let message = error.to_string();
    assert!(!message.contains("test-secret"));
    assert!(!message.contains("leaked"));
    Ok(())
}

#[test]
fn incomplete_interactions_and_missing_word_offsets_are_rejected() -> TestResult {
    let failed = json!({"status": "failed", "steps": []}).to_string();
    let unknown = json!({"status": "test-secret", "steps": []}).to_string();
    let missing_offsets = json!({
        "status": "completed",
        "steps": [{"type": "model_output", "content": [{
            "type": "text", "text": "Bonjour",
            "annotations": [{"type": "word_info", "text": "Bonjour"}]
        }]}]
    })
    .to_string();
    let no_text = json!({"status": "completed", "steps": [{"type": "thought"}]}).to_string();
    let server = ScriptedServer::spawn(vec![
        ScriptedReply::json("200 OK", failed),
        ScriptedReply::json("200 OK", unknown),
        ScriptedReply::json("200 OK", missing_offsets),
        ScriptedReply::json("200 OK", no_text),
    ])?;
    let adapter =
        ProviderAdapter::new(gemini_profile(&server.base_url), Some("test-secret".to_owned()))?;
    let failed = adapter.transcribe(&request(true)).err().ok_or("échec attendu")?;
    assert!(matches!(&failed, LlmError::InvalidResponse(message) if message.contains("`failed`")));
    let unknown = adapter.transcribe(&request(true)).err().ok_or("échec attendu")?;
    assert!(!unknown.to_string().contains("test-secret"), "statut inconnu masqué");
    let offsets = adapter.transcribe(&request(true)).err().ok_or("échec attendu")?;
    assert!(matches!(offsets, LlmError::InvalidResponse(_)));
    let no_text = adapter.transcribe(&request(true)).err().ok_or("échec attendu")?;
    assert!(matches!(no_text, LlmError::InvalidResponse(_)));
    assert_eq!(server.finish()?.len(), 4);
    Ok(())
}

#[test]
fn invalid_requests_and_other_protocols_fail_before_any_network_call() -> TestResult {
    // Aucun serveur n'écoute sur ce port : un appel réseau échouerait en transport.
    let unreachable = "http://127.0.0.1:9";
    let gemini = ProviderAdapter::new(gemini_profile(unreachable), Some("test-secret".to_owned()))?;

    let mut too_many_terms = request(true);
    too_many_terms.vocabulary = (0..1_001).map(|index| format!("terme-{index}")).collect();
    assert!(matches!(gemini.transcribe(&too_many_terms), Err(LlmError::InvalidRequest(_))));

    let mut wrong_model = request(true);
    wrong_model.model = "autre-modele".to_owned();
    assert!(matches!(gemini.transcribe(&wrong_model), Err(LlmError::InvalidRequest(_))));

    let mut bad_mime = request(true);
    bad_mime.audio.mime_type = "video/mp4".to_owned();
    assert!(matches!(gemini.transcribe(&bad_mime), Err(LlmError::InvalidRequest(_))));

    let mut bad_language = request(true);
    bad_language.language_codes = vec!["fr_FR".to_owned()];
    assert!(matches!(gemini.transcribe(&bad_language), Err(LlmError::InvalidRequest(_))));

    let mut empty = request(true);
    empty.audio.bytes.clear();
    assert!(matches!(gemini.transcribe(&empty), Err(LlmError::InvalidRequest(_))));

    let without_key = ProviderAdapter::new(gemini_profile(unreachable), None)?;
    assert!(matches!(
        without_key.transcribe(&request(true)),
        Err(LlmError::MissingCredential { .. })
    ));

    let mut ollama =
        ProviderProfile::new("local".to_owned(), ProviderKind::Ollama, MODEL.to_owned());
    ollama.base_url = Some(unreachable.to_owned());
    let ollama = ProviderAdapter::new(ollama, None)?;
    assert!(matches!(ollama.transcribe(&request(true)), Err(LlmError::Unsupported(_))));
    Ok(())
}

#[test]
fn audio_payload_debug_never_prints_the_audio() {
    let rendered = format!("{:?}", request(true));
    assert!(rendered.contains("bytes_len: 10"));
    assert!(!rendered.contains("OggS"));
}

#[test]
fn protobuf_durations_are_converted_to_milliseconds() {
    assert_eq!(parse_offset_ms("0s"), Some(0));
    assert_eq!(parse_offset_ms("0.100s"), Some(100));
    assert_eq!(parse_offset_ms("1.5s"), Some(1_500));
    assert_eq!(parse_offset_ms("12.3456789s"), Some(12_345));
    assert_eq!(parse_offset_ms("90s"), Some(90_000));
    for invalid in ["", "s", "1", "-1s", "1.2.3s", "a.1s", ".5s", "1.0000000001s"] {
        assert_eq!(parse_offset_ms(invalid), None, "{invalid}");
    }
}

#[test]
fn base64_matches_rfc_4648_test_vectors() {
    let vectors = [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ];
    for (input, expected) in vectors {
        assert_eq!(base64_encode(input.as_bytes()), expected);
    }
    assert_eq!(base64_encode(&[0xfb, 0xff, 0xbf]), "+/+/");
}
