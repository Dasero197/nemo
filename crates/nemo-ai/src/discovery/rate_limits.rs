//! Quotas annoncés par un fournisseur, lus sans rien supposer.
//!
//! - Anthropic : en-têtes `anthropic-ratelimit-{requests,tokens,input-tokens,output-tokens}-limit`,
//!   limites par minute ;
//! - OpenAI : en-têtes `x-ratelimit-limit-{requests,tokens}`, limites par minute ;
//! - compatibles OpenAI : mêmes en-têtes, mais la fenêtre dépend du service (Groq
//!   annonce par exemple des requêtes par jour) : valeurs gardées sans fenêtre ;
//! - Gemini : aucun en-tête ; un refus 429 détaille le quota épuisé
//!   (`QuotaFailure.violations[].quotaId`, `quotaMetric`, `quotaValue`).

use reqwest::header::HeaderMap;
use serde::Serialize;
use serde_json::Value;

use crate::ProviderKind;

/// Limites observées pendant un sondage. Une valeur absente n'a pas été publiée.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ObservedRateLimits {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requests_per_minute: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens_per_minute: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_tokens_per_minute: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_tokens_per_minute: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requests_per_day: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens_per_day: Option<u64>,
    /// Limite de requêtes d'un service compatible, fenêtre non documentée.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unqualified_requests_limit: Option<u64>,
    /// Limite de tokens d'un service compatible, fenêtre non documentée.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unqualified_tokens_limit: Option<u64>,
    /// Le quota cité appartient à l'offre gratuite (Gemini `…-FreeTier`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_tier: Option<bool>,
}

impl ObservedRateLimits {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Lit les en-têtes de quota d'une réponse.
    #[must_use]
    pub fn from_headers(kind: ProviderKind, headers: &HeaderMap) -> Self {
        let read = |name: &str| -> Option<u64> {
            headers.get(name)?.to_str().ok()?.trim().parse::<u64>().ok().filter(|value| *value > 0)
        };
        match kind {
            ProviderKind::Anthropic => Self {
                requests_per_minute: read("anthropic-ratelimit-requests-limit"),
                tokens_per_minute: read("anthropic-ratelimit-tokens-limit"),
                input_tokens_per_minute: read("anthropic-ratelimit-input-tokens-limit"),
                output_tokens_per_minute: read("anthropic-ratelimit-output-tokens-limit"),
                ..Self::default()
            },
            ProviderKind::OpenAi => Self {
                requests_per_minute: read("x-ratelimit-limit-requests"),
                tokens_per_minute: read("x-ratelimit-limit-tokens"),
                ..Self::default()
            },
            ProviderKind::OpenAiCompatible | ProviderKind::LlamaCpp | ProviderKind::Ollama => {
                Self {
                    unqualified_requests_limit: read("x-ratelimit-limit-requests"),
                    unqualified_tokens_limit: read("x-ratelimit-limit-tokens"),
                    ..Self::default()
                }
            }
            ProviderKind::Gemini => Self::default(),
        }
    }

    /// Ajoute les valeurs d'une autre observation sans écraser celles déjà lues.
    pub fn merge(&mut self, other: Self) {
        let fill = |slot: &mut Option<u64>, value: Option<u64>| {
            if slot.is_none() {
                *slot = value;
            }
        };
        fill(&mut self.requests_per_minute, other.requests_per_minute);
        fill(&mut self.tokens_per_minute, other.tokens_per_minute);
        fill(&mut self.input_tokens_per_minute, other.input_tokens_per_minute);
        fill(&mut self.output_tokens_per_minute, other.output_tokens_per_minute);
        fill(&mut self.requests_per_day, other.requests_per_day);
        fill(&mut self.tokens_per_day, other.tokens_per_day);
        fill(&mut self.unqualified_requests_limit, other.unqualified_requests_limit);
        fill(&mut self.unqualified_tokens_limit, other.unqualified_tokens_limit);
        if self.free_tier.is_none() {
            self.free_tier = other.free_tier;
        }
    }
}

/// Un quota cité par un refus 429 de Gemini.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct QuotaViolation {
    pub(super) window: Option<super::QuotaWindow>,
    pub(super) tokens: bool,
    pub(super) value: Option<u64>,
    pub(super) free_tier: bool,
}

/// Lit `error.details[].violations[]` d'un refus Gemini (identifiants seulement).
pub(super) fn gemini_quota_violations(body: &str) -> Vec<QuotaViolation> {
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let error = value.get("error").unwrap_or(&value);
    let details =
        error.get("details").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    details
        .iter()
        .filter_map(|detail| detail.get("violations").and_then(Value::as_array))
        .flatten()
        .filter_map(|violation| {
            let quota_id = violation.get("quotaId").and_then(Value::as_str).unwrap_or_default();
            let metric = violation.get("quotaMetric").and_then(Value::as_str).unwrap_or_default();
            if quota_id.is_empty() && metric.is_empty() {
                return None;
            }
            let window = if quota_id.contains("PerDay") {
                Some(super::QuotaWindow::Day)
            } else if quota_id.contains("PerMinute") {
                Some(super::QuotaWindow::Minute)
            } else {
                None
            };
            let value = match violation.get("quotaValue") {
                Some(Value::String(text)) => text.trim().parse().ok(),
                Some(Value::Number(number)) => number.as_u64(),
                _ => None,
            };
            Some(QuotaViolation {
                window,
                tokens: quota_id.contains("Token") || metric.contains("token"),
                value,
                free_tier: quota_id.ends_with("FreeTier") || metric.contains("free_tier"),
            })
        })
        .collect()
}

/// Limites connues grâce aux quotas cités par un refus Gemini.
pub(super) fn limits_from_violations(violations: &[QuotaViolation]) -> ObservedRateLimits {
    let mut limits = ObservedRateLimits::default();
    for violation in violations {
        let Some(value) = violation.value.filter(|value| *value > 0) else { continue };
        let slot = match (violation.window, violation.tokens) {
            (Some(super::QuotaWindow::Minute), false) => &mut limits.requests_per_minute,
            (Some(super::QuotaWindow::Minute), true) => &mut limits.input_tokens_per_minute,
            (Some(super::QuotaWindow::Day), false) => &mut limits.requests_per_day,
            (Some(super::QuotaWindow::Day), true) => &mut limits.tokens_per_day,
            (None, _) => continue,
        };
        slot.get_or_insert(value);
    }
    if !violations.is_empty() {
        limits.free_tier = Some(violations.iter().any(|violation| violation.free_tier));
    }
    limits
}
