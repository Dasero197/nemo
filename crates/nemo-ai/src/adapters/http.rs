//! Primitives HTTP communes et traitements d'erreurs sans divulgation de secrets.

use std::io::Read;
use std::time::Duration;

use chrono::{DateTime, Utc};
use reqwest::{blocking::Response, header::HeaderValue};

use crate::LlmError;

pub(crate) fn parse_retry_after(value: &HeaderValue) -> Option<Duration> {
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

/// Pause appliquée à un profil dont le quota **journalier** est épuisé.
///
/// Réessayer quelques secondes plus tard est inutile et consomme une requête à
/// chaque unité : le profil est mis en pause une heure (le cooldown est partagé
/// entre processus), et la chaîne passe directement au profil de secours. Ce
/// n'est pas une estimation du quota : seulement un délai avant de réessayer.
pub(crate) const DAILY_QUOTA_COOLDOWN: Duration = Duration::from_secs(3_600);

/// Signaux extraits d'un corps d'erreur, sans en garder le texte.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RateLimitSignals {
    /// Le fournisseur indique un quota par jour (requêtes ou jetons).
    pub(crate) daily_quota: bool,
    /// Délai conseillé dans le corps (Gemini : `RetryInfo.retryDelay`).
    pub(crate) retry_delay: Option<Duration>,
}

/// Lit les signaux d'un 429 : `QuotaFailure.violations[].quotaId` /
/// `quotaMetric` et `RetryInfo.retryDelay` (Gemini), ou `error.message` /
/// `error.code` / `error.type` (OpenAI et compatibles).
pub(crate) fn rate_limit_signals(status: u16, body: &str) -> RateLimitSignals {
    if status != 429 {
        return RateLimitSignals::default();
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        // Corps en texte brut : seul le libellé peut signaler un quota journalier.
        let excerpt: String = body.chars().take(2_048).collect();
        return RateLimitSignals { daily_quota: mentions_daily_quota(&excerpt), retry_delay: None };
    };
    let error = value.get("error").unwrap_or(&value);
    let mut markers: Vec<&str> = ["message", "code", "type", "status"]
        .iter()
        .filter_map(|key| error.get(*key).and_then(serde_json::Value::as_str))
        .collect();
    let mut retry_delay = None;
    for detail in error.get("details").and_then(serde_json::Value::as_array).into_iter().flatten() {
        for violation in
            detail.get("violations").and_then(serde_json::Value::as_array).into_iter().flatten()
        {
            for key in ["quotaId", "quotaMetric"] {
                if let Some(marker) = violation.get(key).and_then(serde_json::Value::as_str) {
                    markers.push(marker);
                }
            }
        }
        if let Some(delay) = detail.get("retryDelay").and_then(serde_json::Value::as_str) {
            retry_delay = parse_duration_seconds(delay);
        }
    }
    let daily_quota = markers.iter().any(|marker| mentions_daily_quota(marker));
    RateLimitSignals { daily_quota, retry_delay }
}

/// Identifiants structurés d'un refus 4xx (`type`, `code`, `status`, `param`),
/// pour orienter le diagnostic sans jamais reprendre le texte libre du corps.
///
/// Seuls des identifiants courts faits de lettres, `_`, `.` et `-` sont gardés :
/// un identifiant contenant des chiffres pourrait être une clé recopiée par un
/// gateway, il est donc écarté.
pub(crate) fn provider_error_identifiers(status: u16, body: &str) -> Option<String> {
    if !(400..=499).contains(&status) || status == 401 || status == 403 || status == 429 {
        return None;
    }
    let value = serde_json::from_str::<serde_json::Value>(body).ok()?;
    let error = value.get("error").unwrap_or(&value);
    let mut identifiers: Vec<&str> = Vec::new();
    for key in ["type", "code", "status", "param"] {
        let Some(candidate) = error.get(key).and_then(serde_json::Value::as_str) else {
            continue;
        };
        let safe = !candidate.is_empty()
            && candidate.len() <= 48
            && candidate
                .bytes()
                .all(|byte| byte.is_ascii_alphabetic() || matches!(byte, b'_' | b'.' | b'-'));
        if safe && !identifiers.contains(&candidate) {
            identifiers.push(candidate);
        }
    }
    (!identifiers.is_empty()).then(|| identifiers.join(" / "))
}

/// Libellés de quota journalier : `PerDay` (Gemini), « per day » (OpenAI, Groq),
/// « daily », « RPD » (requests per day).
fn mentions_daily_quota(marker: &str) -> bool {
    let lower = marker.to_ascii_lowercase();
    ["perday", "per day", "per_day", "daily", "(rpd)", " rpd "]
        .iter()
        .any(|needle| lower.contains(needle))
}

/// Délai retenu : en-tête Retry-After, sinon délai du corps ; une heure au moins
/// pour un quota journalier.
pub(crate) fn effective_retry_after(
    header: Option<Duration>,
    signals: RateLimitSignals,
) -> Option<Duration> {
    let advised = header.or(signals.retry_delay);
    if signals.daily_quota {
        Some(advised.map_or(DAILY_QUOTA_COOLDOWN, |delay| delay.max(DAILY_QUOTA_COOLDOWN)))
    } else {
        advised
    }
}

/// « 37s », « 1.5s » → durée (au plus 24 h).
fn parse_duration_seconds(value: &str) -> Option<Duration> {
    let seconds: f64 = value.trim().strip_suffix('s')?.parse().ok()?;
    (seconds.is_finite() && (0.0..=86_400.0).contains(&seconds))
        .then(|| Duration::from_secs_f64(seconds))
}

/// Pourquoi Nemo ne suit aucune redirection.
pub(crate) const REDIRECT_REASON: &str =
    "Nemo ne suit pas les redirections, pour ne jamais envoyer la clé à un autre hôte";

/// Longueur affichée au plus d'une cible de redirection.
const MAX_REDIRECT_TARGET_CHARS: usize = 200;

/// Cible d'une redirection, sans requête, fragment ni identifiants : schéma,
/// hôte et chemin d'une adresse absolue, chemin seul d'une adresse relative.
pub(crate) fn redirect_target(headers: &reqwest::header::HeaderMap) -> Option<String> {
    let location = headers.get(reqwest::header::LOCATION)?.to_str().ok()?.trim();
    let shown = match reqwest::Url::parse(location) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => {
            let host = url.host_str()?;
            let port = url.port().map(|port| format!(":{port}")).unwrap_or_default();
            format!("{}://{host}{port}{}", url.scheme(), url.path())
        }
        Ok(_) => return None,
        Err(_) => location.split(['?', '#']).next().unwrap_or_default().to_owned(),
    };
    let shown: String = shown.chars().filter(|character| !character.is_control()).collect();
    if shown.is_empty() {
        return None;
    }
    Some(if shown.chars().count() > MAX_REDIRECT_TARGET_CHARS {
        let cut: String = shown.chars().take(MAX_REDIRECT_TARGET_CHARS).collect();
        format!("{cut}…")
    } else {
        shown
    })
}

pub(crate) fn http_provider_status_message(status: u16) -> String {
    match status {
        400 => "requête fournisseur invalide".to_owned(),
        401 => "authentification fournisseur refusée".to_owned(),
        403 => "autorisation fournisseur refusée".to_owned(),
        // Le profil peut tenir son adresse d'une connexion : l'appelant qui sait
        // d'où vient l'adresse dit quoi corriger.
        300..=399 => format!("redirection refusée (HTTP {status}) : {REDIRECT_REASON}"),
        404 => "modèle ou endpoint fournisseur introuvable".to_owned(),
        413 => "requête trop volumineuse pour le fournisseur ; pour une transcription, réduis `asr.remote.segment_seconds`".to_owned(),
        429 => "quota ou débit fournisseur dépassé".to_owned(),
        500 => "erreur interne du fournisseur".to_owned(),
        502 => "passerelle fournisseur indisponible temporairement".to_owned(),
        503 => {
            "fournisseur temporairement indisponible ou surchargé ; réessaie plus tard".to_owned()
        }
        504 => "fournisseur dépassé par le délai de réponse".to_owned(),
        529 => "fournisseur surchargé temporairement ; réessaie plus tard".to_owned(),
        _ => format!("erreur HTTP {status}"),
    }
}

pub(crate) fn checked_header_value(value: &str) -> Result<HeaderValue, LlmError> {
    let mut header = HeaderValue::from_bytes(value.as_bytes()).map_err(|_| {
        LlmError::InvalidRequest(
            "identifiant fournisseur incompatible avec un en-tête HTTP".to_owned(),
        )
    })?;
    header.set_sensitive(true);
    Ok(header)
}

pub(crate) fn map_transport_error(error: reqwest::Error) -> LlmError {
    if error.is_timeout() {
        LlmError::Timeout
    } else {
        // Ne pas formater reqwest::Error : son URL et ses détails restent hors des messages.
        LlmError::Transport(
            "requête HTTP fournisseur échouée (détails sensibles masqués)".to_owned(),
        )
    }
}

/// Lit au plus `limit` octets d'un corps d'erreur, sans échouer s'il est plus
/// long ni s'il n'est pas UTF-8 : seuls des signaux structurés en sont extraits.
pub(crate) fn read_error_prefix(response: Response, limit: u64) -> String {
    let mut bytes = Vec::new();
    // Une lecture interrompue laisse le préfixe déjà reçu, toujours exploitable.
    let _read = response.take(limit).read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Une lecture de corps qui dépasse le délai est un délai dépassé, pas une
/// connexion perdue : la correction n'est pas la même.
pub(crate) fn map_body_read_error(error: std::io::Error) -> LlmError {
    let timed_out = error.kind() == std::io::ErrorKind::TimedOut
        || error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<reqwest::Error>())
            .is_some_and(reqwest::Error::is_timeout);
    if timed_out {
        LlmError::Timeout
    } else {
        LlmError::Transport("connexion interrompue en cours de réponse".to_owned())
    }
}

pub(crate) fn read_limited(response: Response, limit: u64) -> Result<String, LlmError> {
    let mut bytes = Vec::new();
    response.take(limit.saturating_add(1)).read_to_end(&mut bytes).map_err(map_body_read_error)?;
    if bytes.len() as u64 > limit {
        return Err(LlmError::unreadable_response(format!(
            "réponse HTTP supérieure à la limite de {limit} octets"
        )));
    }
    String::from_utf8(bytes).map_err(|_| LlmError::unreadable_response("réponse HTTP non UTF-8"))
}
