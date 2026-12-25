//! Transcription audio par l'API Interactions de Gemini.
//!
//! Protocole (documentation officielle consultée le 2026-12-11) :
//! - <https://ai.google.dev/gemini-api/docs/transcribe> : `POST {base}/interactions`,
//!   en-tête `x-goog-api-key`, `generation_config.transcription_config` avec
//!   `mode` (`verbatim` + `timestamp_granularities: ["word"]`), `language_codes`
//!   et `custom_vocabulary` (1 000 termes au plus) ; texte dans
//!   `steps[].content[]` de type `text`, mots dans les annotations `word_info`
//!   (`start_offset`/`end_offset` au format `"0.100s"`, `language_code`) ;
//! - <https://ai.google.dev/api/interactions-api> (`AudioContent`) : audio en
//!   ligne dans le champ `data` (base64) avec `mime_type` ; `store` ; champs
//!   d'usage `total_input_tokens`, `total_output_tokens`, `total_thought_tokens`,
//!   `total_tokens` ; statuts `completed`, `failed`, `cancelled`, etc. ;
//! - <https://ai.google.dev/gemini-api/docs/file-input-methods> : données en
//!   ligne limitées à 100 Mo par requête.

use std::collections::BTreeMap;

use reqwest::{blocking::RequestBuilder, header::CONTENT_TYPE};
use serde::Serialize;
use serde_json::Value;

use super::{
    ProviderAdapter, RawExchange,
    base64::{base64_encode, base64_encoded_len},
    http::map_transport_error,
};
use crate::{
    AudioTranscriber, AudioTranscriptionRequest, AudioTranscriptionResponse, LlmError,
    ProviderKind, TokenUsage, TranscribedWord, transcription::valid_language_tag,
};

/// Taille maximale du corps d'une requête Interactions avec audio en ligne
/// (« 100 MB per request or payload »). La valeur retenue est en octets décimaux,
/// la plus prudente des deux lectures possibles de « MB ».
const GEMINI_MAX_INLINE_REQUEST_BYTES: usize = 100_000_000;
/// Nombre maximal de termes de `custom_vocabulary` documenté par Gemini.
const GEMINI_MAX_VOCABULARY_TERMS: usize = 1_000;

impl AudioTranscriber for ProviderAdapter {
    fn id(&self) -> &'static str {
        self.profile.kind.as_str()
    }

    fn transcribe(
        &self,
        request: &AudioTranscriptionRequest,
    ) -> Result<AudioTranscriptionResponse, LlmError> {
        if !self.profile.kind.supports_audio_transcription() {
            return Err(LlmError::Unsupported(format!(
                "le protocole `{}` ne propose pas de transcription audio dans Nemo",
                self.profile.kind.as_str()
            )));
        }
        request.validate()?;
        if request.model != self.profile.model {
            return Err(LlmError::InvalidRequest(
                "le modèle de la requête ne correspond pas au profil sélectionné".to_owned(),
            ));
        }
        let span = tracing::info_span!(
            "audio_transcription_request",
            provider = self.profile.kind.as_str(),
            profile_id = %self.profile.id,
            model = %request.model,
            audio_bytes = u64::try_from(request.audio.bytes.len()).unwrap_or(u64::MAX),
            word_timestamps = request.word_timestamps,
        );
        let _entered = span.enter();
        let started = std::time::Instant::now();
        let result = match self.profile.kind {
            ProviderKind::Gemini => self.gemini_transcribe(request),
            ProviderKind::Anthropic
            | ProviderKind::OpenAi
            | ProviderKind::OpenAiCompatible
            | ProviderKind::Ollama
            | ProviderKind::LlamaCpp => Err(LlmError::Unsupported(
                "transcription audio non prise en charge par ce protocole".to_owned(),
            )),
        };
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        match &result {
            Ok(response) => tracing::info!(
                duration_ms,
                words = u64::try_from(response.words.len()).unwrap_or(u64::MAX),
                input_tokens = ?response.usage.and_then(|usage| usage.input_tokens),
                output_tokens = ?response.usage.and_then(|usage| usage.output_tokens),
                "transcription fournisseur reçue"
            ),
            Err(error) => tracing::warn!(
                duration_ms,
                failure_code = error.safe_failure_code(),
                "échec d'une transcription fournisseur"
            ),
        }
        result
    }
}

impl ProviderAdapter {
    /// Envoie la requête de transcription telle que Nemo l'envoie et rend le statut,
    /// les en-têtes et un corps borné, sans interpréter l'erreur. Réservé au sondage.
    pub(crate) fn raw_transcription_exchange(
        &self,
        request: &AudioTranscriptionRequest,
    ) -> Result<RawExchange, LlmError> {
        if self.profile.kind != ProviderKind::Gemini {
            return Err(LlmError::Unsupported(
                "transcription audio non prise en charge par ce protocole".to_owned(),
            ));
        }
        request.validate()?;
        let response =
            self.gemini_transcription_builder(request)?.send().map_err(map_transport_error)?;
        RawExchange::read(response)
    }

    fn gemini_transcribe(
        &self,
        request: &AudioTranscriptionRequest,
    ) -> Result<AudioTranscriptionResponse, LlmError> {
        let (_raw, value) = Self::execute(self.gemini_transcription_builder(request)?)?;
        parse_interaction(&self.profile.id, request, &value)
    }

    fn gemini_transcription_builder(
        &self,
        request: &AudioTranscriptionRequest,
    ) -> Result<RequestBuilder, LlmError> {
        if request.vocabulary.len() > GEMINI_MAX_VOCABULARY_TERMS {
            return Err(LlmError::InvalidRequest(format!(
                "vocabulaire trop long : {GEMINI_MAX_VOCABULARY_TERMS} termes au plus pour Gemini"
            )));
        }
        let encoded_len = base64_encoded_len(request.audio.bytes.len());
        if encoded_len.is_none_or(|length| length > GEMINI_MAX_INLINE_REQUEST_BYTES) {
            return Err(inline_limit_error());
        }
        let audio = base64_encode(&request.audio.bytes);
        let body = serde_json::to_vec(&interaction_request(request, &audio)).map_err(|_| {
            LlmError::InvalidRequest("sérialisation de la requête de transcription".to_owned())
        })?;
        if body.len() > GEMINI_MAX_INLINE_REQUEST_BYTES {
            return Err(inline_limit_error());
        }
        drop(audio);
        let url = format!("{}/interactions", self.profile.effective_base_url());
        let builder = self.authorized_post(&url)?.header(CONTENT_TYPE, "application/json");
        Ok(builder.body(body))
    }
}

fn inline_limit_error() -> LlmError {
    LlmError::InvalidRequest(format!(
        "audio trop volumineux pour un envoi en ligne : la requête Gemini est limitée à {GEMINI_MAX_INLINE_REQUEST_BYTES} octets (base64 compris)"
    ))
}

#[derive(Serialize)]
struct InteractionRequest<'a> {
    model: &'a str,
    input: [AudioInput<'a>; 1],
    generation_config: GenerationConfig<'a>,
    /// Nemo ne demande pas la conservation de l'interaction côté fournisseur.
    store: bool,
}

#[derive(Serialize)]
struct AudioInput<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    data: &'a str,
    mime_type: &'a str,
}

#[derive(Serialize)]
struct GenerationConfig<'a> {
    transcription_config: TranscriptionConfig<'a>,
}

#[derive(Serialize)]
struct TranscriptionConfig<'a> {
    mode: VerbatimMode,
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    language_codes: &'a [String],
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    custom_vocabulary: &'a [String],
}

#[derive(Serialize)]
struct VerbatimMode {
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    timestamp_granularities: Option<[&'static str; 1]>,
}

fn interaction_request<'a>(
    request: &'a AudioTranscriptionRequest,
    audio_base64: &'a str,
) -> InteractionRequest<'a> {
    InteractionRequest {
        model: &request.model,
        input: [AudioInput {
            kind: "audio",
            data: audio_base64,
            mime_type: &request.audio.mime_type,
        }],
        generation_config: GenerationConfig {
            transcription_config: TranscriptionConfig {
                // Le mode verbatim est le seul à fournir les horodatages par mot
                // et la langue détectée.
                mode: VerbatimMode {
                    kind: "verbatim",
                    timestamp_granularities: request.word_timestamps.then_some(["word"]),
                },
                language_codes: &request.language_codes,
                custom_vocabulary: &request.vocabulary,
            },
        },
        store: false,
    }
}

/// Statuts documentés d'une interaction ; tout autre valeur est masquée.
fn known_status(status: Option<&str>) -> &'static str {
    match status {
        Some("in_progress") => "in_progress",
        Some("requires_action") => "requires_action",
        Some("failed") => "failed",
        Some("cancelled") => "cancelled",
        Some("incomplete") => "incomplete",
        Some("requires_continuation") => "requires_continuation",
        Some(_) => "inconnu",
        None => "absent",
    }
}

fn parse_interaction(
    profile_id: &str,
    request: &AudioTranscriptionRequest,
    value: &Value,
) -> Result<AudioTranscriptionResponse, LlmError> {
    let status = value["status"].as_str();
    if status != Some("completed") {
        return Err(LlmError::InvalidResponse(format!(
            "interaction Gemini non terminée (statut `{}`)",
            known_status(status)
        )));
    }
    let steps = value["steps"]
        .as_array()
        .ok_or_else(|| LlmError::InvalidResponse("étapes d'interaction absentes".to_owned()))?;
    let mut text = String::new();
    let mut found_text = false;
    let mut words = Vec::new();
    let mut languages: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let contents = steps
        .iter()
        .filter(|step| step["type"].as_str() == Some("model_output"))
        .filter_map(|step| step["content"].as_array())
        .flatten()
        .filter(|content| content["type"].as_str() == Some("text"));
    for content in contents {
        let Some(segment) = content["text"].as_str() else { continue };
        found_text = true;
        text.push_str(segment);
        let annotations = content["annotations"].as_array().map(Vec::as_slice).unwrap_or_default();
        for annotation in annotations {
            if annotation["type"].as_str() != Some("word_info") {
                continue;
            }
            if let Some(code) =
                annotation["language_code"].as_str().filter(|code| valid_language_tag(code))
            {
                let rank = languages.len();
                let entry = languages.entry(code.to_owned()).or_insert((0, rank));
                entry.0 = entry.0.saturating_add(1);
            }
            if request.word_timestamps {
                words.extend(parse_word(annotation)?);
            }
        }
    }
    if !found_text {
        return Err(LlmError::InvalidResponse(
            "aucun texte de transcription dans la réponse Gemini".to_owned(),
        ));
    }
    // Langue la plus fréquente parmi les mots ; à égalité, la première rencontrée.
    let detected_language = languages
        .into_iter()
        .max_by(|(_, (left_count, left_rank)), (_, (right_count, right_rank))| {
            left_count.cmp(right_count).then(right_rank.cmp(left_rank))
        })
        .map(|(code, _)| code);
    Ok(AudioTranscriptionResponse {
        provider_id: ProviderKind::Gemini.as_str().to_owned(),
        provider_profile_id: profile_id.to_owned(),
        // Conserver le modèle explicitement demandé, comme pour la génération structurée.
        model: request.model.clone(),
        text,
        words,
        detected_language,
        usage: interaction_usage(&value["usage"]),
    })
}

/// Mot horodaté ; `None` pour une annotation sans texte. Les instants sont
/// obligatoires dès que les horodatages par mot ont été demandés.
fn parse_word(annotation: &Value) -> Result<Option<TranscribedWord>, LlmError> {
    let Some(text) = annotation["text"].as_str().map(str::trim).filter(|text| !text.is_empty())
    else {
        return Ok(None);
    };
    let start_ms = annotation["start_offset"].as_str().and_then(parse_offset_ms);
    let end_ms = annotation["end_offset"].as_str().and_then(parse_offset_ms);
    match (start_ms, end_ms) {
        (Some(start_ms), Some(end_ms)) if start_ms <= end_ms => {
            Ok(Some(TranscribedWord { text: text.to_owned(), start_ms, end_ms }))
        }
        _ => Err(LlmError::InvalidResponse(
            "horodatage de mot absent ou invalide dans la réponse Gemini".to_owned(),
        )),
    }
}

/// Convertit une durée protobuf JSON (`"12s"`, `"0.100s"`) en millisecondes.
/// Les fractions plus fines que la milliseconde sont tronquées.
fn parse_offset_ms(value: &str) -> Option<u64> {
    let seconds = value.strip_suffix('s')?;
    let (whole, fraction) = seconds.split_once('.').unwrap_or((seconds, ""));
    if whole.is_empty()
        || !whole.bytes().all(|byte| byte.is_ascii_digit())
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
        || fraction.len() > 9
    {
        return None;
    }
    let mut millis = whole.parse::<u64>().ok()?.checked_mul(1_000)?;
    let mut scale = 100_u64;
    for digit in fraction.bytes().take(3) {
        millis = millis.checked_add(u64::from(digit.checked_sub(b'0')?).checked_mul(scale)?)?;
        scale /= 10;
    }
    Some(millis)
}

fn interaction_usage(usage: &Value) -> Option<TokenUsage> {
    let input = usage["total_input_tokens"].as_u64();
    let output = usage["total_output_tokens"].as_u64();
    if input.is_none() && output.is_none() {
        return None;
    }
    Some(TokenUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: usage["total_tokens"]
            .as_u64()
            .or_else(|| input.zip(output).map(|(input, output)| input.saturating_add(output))),
        reasoning_tokens: usage["total_thought_tokens"].as_u64(),
    })
}

#[cfg(test)]
mod tests;
