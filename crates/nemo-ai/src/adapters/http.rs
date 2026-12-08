//! Primitives HTTP communes et traitements d'erreurs sans divulgation de secrets.

use std::io::Read;
use std::time::Duration;

use chrono::{DateTime, Utc};
use reqwest::{blocking::Response, header::HeaderValue};

use crate::LlmError;

pub(super) fn parse_retry_after(value: &HeaderValue) -> Option<Duration> {
    let value = value.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return (seconds <= 86_400).then(|| Duration::from_secs(seconds));
    }
    let target = DateTime::parse_from_rfc2822(value).ok()?.with_timezone(&Utc);
    let milliseconds = (target - Utc::now()).num_milliseconds();
    if milliseconds <= 0 || milliseconds > 86_400_000 {
        return None;
    }
    u64::try_from(milliseconds).ok().map(Duration::from_millis)
}

pub(super) fn http_provider_status_message(status: u16) -> String {
    match status {
        400 => "requête fournisseur invalide".to_owned(),
        401 => "authentification fournisseur refusée".to_owned(),
        403 => "autorisation fournisseur refusée".to_owned(),
        404 => "modèle ou endpoint fournisseur introuvable".to_owned(),
        429 => "quota ou débit fournisseur dépassé".to_owned(),
        500 => "erreur interne du fournisseur".to_owned(),
        502 => "passerelle fournisseur indisponible temporairement".to_owned(),
        503 => {
            "fournisseur temporairement indisponible ou surchargé ; réessaie plus tard".to_owned()
        }
        504 => "fournisseur dépassé par le délai de réponse".to_owned(),
        _ => format!("erreur HTTP {status}"),
    }
}

pub(super) fn checked_header_value(value: &str) -> Result<HeaderValue, LlmError> {
    let mut header = HeaderValue::from_bytes(value.as_bytes()).map_err(|_| {
        LlmError::InvalidRequest(
            "identifiant fournisseur incompatible avec un en-tête HTTP".to_owned(),
        )
    })?;
    header.set_sensitive(true);
    Ok(header)
}

pub(super) fn map_transport_error(error: reqwest::Error) -> LlmError {
    if error.is_timeout() {
        LlmError::Timeout
    } else {
        // Ne pas formatter reqwest::Error : son URL pourrait contenir une clé Gemini.
        LlmError::Transport(
            "requête HTTP fournisseur échouée (détails sensibles masqués)".to_owned(),
        )
    }
}

pub(super) fn read_limited(response: Response, limit: u64) -> Result<String, LlmError> {
    let mut bytes = Vec::new();
    response
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| LlmError::Transport("lecture de la réponse fournisseur échouée".to_owned()))?;
    if bytes.len() as u64 > limit {
        return Err(LlmError::InvalidResponse(format!(
            "réponse HTTP supérieure à la limite de {limit} octets"
        )));
    }
    String::from_utf8(bytes)
        .map_err(|_| LlmError::InvalidResponse("réponse HTTP non UTF-8".to_owned()))
}
