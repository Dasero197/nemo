//! Sondage d'un modèle : une requête minimale, celle que Nemo enverrait.
//!
//! - génération (`text_generation`, `decision`) : réponse JSON imposée par schéma,
//!   avec l'adaptateur de production ;
//! - embeddings : `:embedContent` (Gemini), `/embeddings` (OpenAI et compatibles,
//!   llama.cpp), `/api/embed` (Ollama) ;
//! - transcription : une seconde de silence envoyée à l'API Interactions (Gemini).
//!
//! Le corps d'un refus n'est lu que pour ses identifiants structurés.

use std::time::{Duration, Instant};

use reqwest::header::RETRY_AFTER;
use serde::Serialize;
use serde_json::{Value, json};

use super::{
    DiscoverySupport, DiscoveryTarget,
    rate_limits::{ObservedRateLimits, gemini_quota_violations, limits_from_violations},
};
use crate::{
    AiCapability, AudioPayload, AudioTranscriptionRequest, ProviderAdapter, ProviderKind,
    ProviderProfile, StructuredRequest,
    adapters::{
        RawExchange, authorize,
        http::{
            http_provider_status_message, map_transport_error, parse_retry_after,
            provider_error_identifiers, rate_limit_signals, redirect_target,
        },
        provider_http_client,
    },
};

/// Délai d'un sondage distant : une génération courte.
const REMOTE_PROBE_TIMEOUT: Duration = Duration::from_secs(120);
/// Délai d'un sondage local : le premier appel charge le modèle en mémoire.
const LOCAL_PROBE_TIMEOUT: Duration = Duration::from_secs(300);
/// Plafond de sortie du sondage de génération. Les modèles qui raisonnent
/// décomptent leur réflexion de ce plafond ; seuls les tokens produits sont facturés.
pub const PROBE_MAX_OUTPUT_TOKENS: u32 = 2_048;
const PROBE_PROMPT_VERSION: &str = "nemo-probe-v1";

/// Fenêtre d'un quota cité par le fournisseur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaWindow {
    Minute,
    Day,
}

/// Résultat d'un sondage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ProbeOutcome {
    /// Le modèle a répondu dans le format attendu par Nemo.
    Available {
        /// Taille des vecteurs, pour un sondage d'embeddings.
        #[serde(skip_serializing_if = "Option::is_none")]
        embedding_dimensions: Option<usize>,
    },
    /// Le modèle répond, mais pas dans le format attendu (JSON, transcription…).
    InvalidOutput,
    /// Le modèle est accessible, mais son quota est épuisé pour le moment.
    QuotaExhausted {
        #[serde(skip_serializing_if = "Option::is_none")]
        limit: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        window: Option<QuotaWindow>,
        #[serde(skip_serializing_if = "Option::is_none")]
        retry_after_seconds: Option<u64>,
    },
    /// L'offre du compte n'inclut pas ce modèle (quota nul, crédit épuisé).
    NotInPlan,
    /// Clé refusée ou accès interdit.
    Unauthorized { http_status: u16 },
    /// Modèle inconnu ou invisible avec cette clé : le 404 ne pouvait viser que lui.
    NotFound,
    /// 404 sans dire ce qui manque : ce service ne sert peut-être pas `route`.
    /// Ne prouve jamais la disparition du modèle.
    RouteOrModelNotFound { route: String },
    /// Le fournisseur renvoie ailleurs ; Nemo ne suit pas, pour ne jamais
    /// envoyer la clé à un autre hôte. Seule la cible épurée est gardée.
    Redirected {
        http_status: u16,
        #[serde(skip_serializing_if = "Option::is_none")]
        location: Option<String>,
    },
    /// Requête refusée ; seuls les identifiants structurés du refus sont gardés.
    Rejected {
        http_status: u16,
        #[serde(skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
    /// Fournisseur injoignable, surchargé ou en erreur.
    Unavailable {
        #[serde(skip_serializing_if = "Option::is_none")]
        http_status: Option<u16>,
        detail: String,
    },
    /// Nemo ne sait pas sonder cette capacité avec ce protocole : aucune requête.
    Unsupported,
}

impl ProbeOutcome {
    #[must_use]
    pub const fn is_available(&self) -> bool {
        matches!(self, Self::Available { .. })
    }

    /// Le modèle existe et l'offre l'inclut, même si son quota est épuisé maintenant.
    #[must_use]
    pub const fn confirms_access(&self) -> bool {
        matches!(self, Self::Available { .. } | Self::QuotaExhausted { .. })
    }

    /// Le modèle a disparu ou n'est plus accessible avec cette clé.
    #[must_use]
    pub const fn denies_model(&self) -> bool {
        matches!(self, Self::NotFound | Self::NotInPlan)
    }
}

/// Rapport d'un sondage : résultat, quotas observés et durée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProbeReport {
    pub model: String,
    pub capability: AiCapability,
    pub outcome: ProbeOutcome,
    #[serde(skip_serializing_if = "ObservedRateLimits::is_empty")]
    pub rate_limits: ObservedRateLimits,
    pub elapsed_ms: u64,
}

pub(super) fn run(
    target: &DiscoveryTarget,
    model: &str,
    capability: AiCapability,
    timeout: Option<Duration>,
) -> ProbeReport {
    let timeout = timeout.unwrap_or_else(|| probe_timeout(target.kind()));
    let started = Instant::now();
    let (outcome, rate_limits) = if !DiscoverySupport::for_kind(target.kind()).can_probe(capability)
    {
        (ProbeOutcome::Unsupported, ObservedRateLimits::default())
    } else if !valid_model_id(target.kind(), model) {
        (
            ProbeOutcome::Rejected { http_status: 0, code: Some("invalid_model_id".to_owned()) },
            ObservedRateLimits::default(),
        )
    } else {
        let exchange = match capability {
            AiCapability::TextGeneration | AiCapability::Decision => {
                generation(target, model, timeout)
            }
            AiCapability::Embeddings => embeddings(target, model, timeout),
            AiCapability::Transcription => transcription(target, model, timeout),
        };
        match exchange {
            Ok((exchange, check)) => {
                classify(target.kind(), &probe_route(target.kind(), capability), &exchange, check)
            }
            Err(error) => (unreachable_outcome(&error), ObservedRateLimits::default()),
        }
    };
    ProbeReport {
        model: model.to_owned(),
        capability,
        outcome,
        rate_limits,
        elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    }
}

/// Vérification d'une réponse réussie, propre à chaque sondage.
pub(super) type SuccessCheck = Box<dyn FnOnce(&str) -> ProbeOutcome>;

fn probe_timeout(kind: ProviderKind) -> Duration {
    match kind {
        ProviderKind::Ollama | ProviderKind::LlamaCpp => LOCAL_PROBE_TIMEOUT,
        ProviderKind::Anthropic
        | ProviderKind::Gemini
        | ProviderKind::OpenAi
        | ProviderKind::OpenAiCompatible => REMOTE_PROBE_TIMEOUT,
    }
}

/// Profil éphémère : même adresse, même clé et même protocole que les appels réels.
fn probe_adapter(
    target: &DiscoveryTarget,
    model: &str,
    capability: AiCapability,
    timeout: Duration,
) -> Result<ProviderAdapter, crate::LlmError> {
    let mut profile =
        ProviderProfile::new("nemo-probe".to_owned(), target.kind(), model.to_owned());
    profile.capabilities = vec![capability];
    profile.base_url = Some(target.base_url().to_owned());
    profile.allow_insecure_http = target.allow_insecure_http();
    profile.timeout_seconds = timeout.as_secs().max(1);
    profile.temperature = 0.0;
    ProviderAdapter::new(profile, target.credential().map(str::to_owned))?
        .with_http_timeout(timeout)
}

fn generation(
    target: &DiscoveryTarget,
    model: &str,
    timeout: Duration,
) -> Result<(RawExchange, SuccessCheck), crate::LlmError> {
    let adapter = probe_adapter(target, model, AiCapability::TextGeneration, timeout)?;
    let request = StructuredRequest {
        model: model.to_owned(),
        prompt_version: PROBE_PROMPT_VERSION.to_owned(),
        system_prompt: "Tu vérifies qu'un modèle sait répondre en JSON.".to_owned(),
        user_prompt: "Réponds uniquement avec l'objet JSON {\"ok\": true}.".to_owned(),
        response_schema: json!({
            "type": "object",
            "properties": { "ok": { "type": "boolean" } },
            "required": ["ok"],
            "additionalProperties": false
        }),
        temperature: 0.0,
        max_output_tokens: PROBE_MAX_OUTPUT_TOKENS,
    };
    request.validate()?;
    let exchange = adapter.raw_structured_exchange(&request)?;
    let check: SuccessCheck = Box::new(move |body| {
        let json_ok = adapter.parse_structured_body(body).is_ok_and(|response| {
            serde_json::from_str::<Value>(response.output_text.trim())
                .is_ok_and(|value| value.get("ok").is_some_and(Value::is_boolean))
        });
        if json_ok {
            ProbeOutcome::Available { embedding_dimensions: None }
        } else {
            ProbeOutcome::InvalidOutput
        }
    });
    Ok((exchange, check))
}

fn embeddings(
    target: &DiscoveryTarget,
    model: &str,
    timeout: Duration,
) -> Result<(RawExchange, SuccessCheck), crate::LlmError> {
    let base = target.base_url();
    let (url, body) = match target.kind() {
        ProviderKind::Gemini => (
            format!("{base}/models/{model}:embedContent"),
            json!({ "content": { "parts": [{ "text": "Nemo" }] } }),
        ),
        ProviderKind::OpenAi | ProviderKind::OpenAiCompatible => {
            (format!("{base}/embeddings"), json!({ "model": model, "input": "Nemo" }))
        }
        ProviderKind::LlamaCpp => (
            format!("{}/embeddings", target.openai_v1_base()),
            json!({ "model": model, "input": "Nemo" }),
        ),
        ProviderKind::Ollama => {
            (format!("{base}/api/embed"), json!({ "model": model, "input": "Nemo" }))
        }
        ProviderKind::Anthropic => {
            return Err(crate::LlmError::Unsupported("embeddings".to_owned()));
        }
    };
    let client = provider_http_client(timeout)?;
    let builder = authorize(client.post(&url), target.kind(), target.credential(), target.owner())?;
    let response = builder.json(&body).send().map_err(map_transport_error)?;
    let exchange = RawExchange::read(response)?;
    let check: SuccessCheck = Box::new(|body| match embedding_dimensions(body) {
        Some(dimensions) => ProbeOutcome::Available { embedding_dimensions: Some(dimensions) },
        None => ProbeOutcome::InvalidOutput,
    });
    Ok((exchange, check))
}

/// Taille du premier vecteur : `embedding.values` (Gemini), `data[0].embedding`
/// (OpenAI et compatibles), `embeddings[0]` (Ollama).
pub(super) fn embedding_dimensions(body: &str) -> Option<usize> {
    let value: Value = serde_json::from_str(body).ok()?;
    let vector = value
        .pointer("/embedding/values")
        .or_else(|| value.pointer("/data/0/embedding"))
        .or_else(|| value.pointer("/embeddings/0"))?
        .as_array()?;
    (!vector.is_empty() && vector.iter().all(Value::is_number)).then_some(vector.len())
}

fn transcription(
    target: &DiscoveryTarget,
    model: &str,
    timeout: Duration,
) -> Result<(RawExchange, SuccessCheck), crate::LlmError> {
    let adapter = probe_adapter(target, model, AiCapability::Transcription, timeout)?;
    let request = AudioTranscriptionRequest {
        model: model.to_owned(),
        audio: AudioPayload {
            bytes: silent_wav(),
            mime_type: "audio/wav".to_owned(),
            duration_ms: Some(1_000),
        },
        language_codes: Vec::new(),
        vocabulary: Vec::new(),
        word_timestamps: false,
    };
    let exchange = adapter.raw_transcription_exchange(&request)?;
    let check: SuccessCheck = Box::new(|body| {
        let completed = serde_json::from_str::<Value>(body)
            .is_ok_and(|value| value.get("status").and_then(Value::as_str) == Some("completed"));
        if completed {
            ProbeOutcome::Available { embedding_dimensions: None }
        } else {
            ProbeOutcome::InvalidOutput
        }
    });
    Ok((exchange, check))
}

/// Une seconde de silence, PCM 16 bits mono à 16 kHz.
pub(super) fn silent_wav() -> Vec<u8> {
    const SAMPLE_RATE: u32 = 16_000;
    let data_len: u32 = SAMPLE_RATE * 2;
    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.resize(44 + data_len as usize, 0);
    wav
}

/// Route d'un sondage, pour lire un 404.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ProbeRoute {
    /// Chemin cité quand un 404 ne dit pas ce qui manque.
    pub(super) path: &'static str,
    /// Un 404 ne peut viser que le modèle : il est dans le chemin, ou la route
    /// existe toujours chez ce fournisseur.
    pub(super) model_scoped: bool,
}

/// Route qu'emprunte le sondage d'une capacité.
pub(super) fn probe_route(kind: ProviderKind, capability: AiCapability) -> ProbeRoute {
    let (path, model_scoped) = match (capability, kind) {
        (AiCapability::Transcription, _) => ("/interactions", false),
        (AiCapability::Embeddings, ProviderKind::Gemini) => (":embedContent", true),
        (AiCapability::Embeddings, ProviderKind::Ollama) => ("/api/embed", false),
        (AiCapability::Embeddings, ProviderKind::LlamaCpp) => ("/v1/embeddings", false),
        (AiCapability::Embeddings, _) => ("/embeddings", false),
        (_, ProviderKind::Gemini) => (":generateContent", true),
        (_, ProviderKind::Anthropic) => ("/v1/messages", true),
        (_, ProviderKind::Ollama) => ("/api/chat", true),
        (_, ProviderKind::LlamaCpp) => ("/v1/chat/completions", false),
        (_, ProviderKind::OpenAi | ProviderKind::OpenAiCompatible) => ("/chat/completions", false),
    };
    ProbeRoute { path, model_scoped }
}

/// Un 404 vise le modèle quand le refus le dit : identifiant `model_not_found`
/// ou `not_found_error`, ou corps JSON `{ "error": … }` d'Ollama, dont une route
/// absente répond en texte brut.
fn names_a_missing_model(kind: ProviderKind, body: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    if kind == ProviderKind::Ollama && value.get("error").is_some_and(Value::is_string) {
        return true;
    }
    let error = value.get("error").unwrap_or(&value);
    ["code", "type"]
        .iter()
        .filter_map(|key| error.get(*key).and_then(Value::as_str))
        .any(|identifier| matches!(identifier, "model_not_found" | "not_found_error"))
}

/// Interprète la réponse d'un sondage, sans jamais garder le texte d'un refus.
pub(super) fn classify(
    kind: ProviderKind,
    route: &ProbeRoute,
    exchange: &RawExchange,
    check: SuccessCheck,
) -> (ProbeOutcome, ObservedRateLimits) {
    let mut limits = ObservedRateLimits::from_headers(kind, &exchange.headers);
    let status = exchange.status;
    let outcome = match status {
        200..=299 => check(&exchange.body),
        300..=399 => ProbeOutcome::Redirected {
            http_status: status,
            location: redirect_target(&exchange.headers),
        },
        401 | 403 => ProbeOutcome::Unauthorized { http_status: status },
        404 if route.model_scoped || names_a_missing_model(kind, &exchange.body) => {
            ProbeOutcome::NotFound
        }
        404 => ProbeOutcome::RouteOrModelNotFound { route: route.path.to_owned() },
        429 => {
            let violations = if kind == ProviderKind::Gemini {
                gemini_quota_violations(&exchange.body)
            } else {
                Vec::new()
            };
            limits.merge(limits_from_violations(&violations));
            quota_outcome(exchange, &violations)
        }
        400 if api_key_rejected(&exchange.body) => {
            ProbeOutcome::Unauthorized { http_status: status }
        }
        400..=499 if status != 408 => ProbeOutcome::Rejected {
            http_status: status,
            code: provider_error_identifiers(status, &exchange.body),
        },
        _ => ProbeOutcome::Unavailable {
            http_status: Some(status),
            detail: http_provider_status_message(status),
        },
    };
    (outcome, limits)
}

fn quota_outcome(
    exchange: &RawExchange,
    violations: &[super::rate_limits::QuotaViolation],
) -> ProbeOutcome {
    if violations.iter().any(|violation| violation.value == Some(0))
        || error_identifier(&exchange.body) == Some("insufficient_quota")
    {
        return ProbeOutcome::NotInPlan;
    }
    let signals = rate_limit_signals(429, &exchange.body);
    let header = exchange.headers.get(RETRY_AFTER).and_then(parse_retry_after);
    // Seul un délai publié par le fournisseur est rapporté, jamais une estimation.
    let retry_after_seconds = header.or(signals.retry_delay).map(|delay| delay.as_secs().max(1));
    // Le quota le plus contraignant : celui du jour s'il est cité.
    let cited = violations
        .iter()
        .find(|violation| violation.window == Some(QuotaWindow::Day))
        .or_else(|| violations.first());
    let window = cited
        .and_then(|violation| violation.window)
        .or_else(|| signals.daily_quota.then_some(QuotaWindow::Day));
    ProbeOutcome::QuotaExhausted {
        limit: cited.and_then(|violation| violation.value),
        window,
        retry_after_seconds,
    }
}

/// `error.code` ou `error.type` d'un refus OpenAI, s'il s'agit d'un identifiant court.
fn error_identifier(body: &str) -> Option<&'static str> {
    let value: Value = serde_json::from_str(body).ok()?;
    let error = value.get("error").unwrap_or(&value);
    ["code", "type"]
        .iter()
        .filter_map(|key| error.get(*key).and_then(Value::as_str))
        .any(|identifier| identifier == "insufficient_quota")
        .then_some("insufficient_quota")
}

/// Gemini refuse une clé invalide par un 400 dont `details[].reason` vaut
/// `API_KEY_INVALID` (ou `API_KEY_EXPIRED`).
pub(super) fn api_key_rejected(body: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    let error = value.get("error").unwrap_or(&value);
    error
        .get("details")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|detail| detail.get("reason").and_then(Value::as_str))
        .any(|reason| matches!(reason, "API_KEY_INVALID" | "API_KEY_EXPIRED"))
}

pub(super) fn unreachable_outcome(error: &crate::LlmError) -> ProbeOutcome {
    match error {
        crate::LlmError::MissingCredential { .. } => ProbeOutcome::Unauthorized { http_status: 0 },
        crate::LlmError::Unsupported(_) => ProbeOutcome::Unsupported,
        crate::LlmError::InvalidRequest(_) => {
            ProbeOutcome::Rejected { http_status: 0, code: Some("invalid_request".to_owned()) }
        }
        crate::LlmError::Timeout => {
            ProbeOutcome::Unavailable { http_status: None, detail: "délai dépassé".to_owned() }
        }
        crate::LlmError::Transport(message) => {
            ProbeOutcome::Unavailable { http_status: None, detail: message.clone() }
        }
        other => ProbeOutcome::Unavailable { http_status: None, detail: other.to_string() },
    }
}

/// Un identifiant de modèle placé dans une URL (Gemini) ne doit contenir ni
/// séparateur de chemin ni paramètre.
fn valid_model_id(kind: ProviderKind, model: &str) -> bool {
    let model = model.trim();
    crate::validate_model_id(kind, model).is_ok()
        && !model.chars().any(char::is_whitespace)
        && (kind != ProviderKind::Gemini || !model.contains(['/', '?', '#', '%']))
}
