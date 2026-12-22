//! Découverte des modèles d'un fournisseur : liste, limites, capacités déclarées,
//! quotas annoncés et sondage.
//!
//! Chaque type de fournisseur publie des données différentes. Une stratégie par type
//! lit uniquement ce que le fournisseur publie, sans catalogue figé dans Nemo : ce
//! qui n'est pas publié reste inconnu ([`Evidence::Unknown`]) et peut être vérifié
//! par un sondage, dont le coût est décrit par [`DiscoverySupport`].

use std::time::Duration;

use reqwest::blocking::Client;
use serde_json::Value;
use thiserror::Error;

use crate::{
    AiCapability, LlmError, ProviderConfigError, ProviderKind,
    adapters::{RawExchange, authorize, http::map_transport_error, provider_http_client},
};

mod listing;
mod model;
mod probe;
mod rate_limits;
mod refresh;
mod support;
mod target;

pub use model::{DiscoveredModel, Evidence, ModelListing, TruncationReason};
pub use probe::{PROBE_MAX_OUTPUT_TOKENS, ProbeOutcome, ProbeReport, QuotaWindow};
pub use rate_limits::ObservedRateLimits;
pub use refresh::{
    FieldUpdate, ManualValue, ModelStatus, ModelSuggestion, ProfileRefresh, RefreshApplyError,
    RefreshField, SuggestionReason, ValueOrigin, ValueSource, apply_refresh, plan_profile_refresh,
    suggest_models,
};
pub use support::{DiscoverySupport, ProbeCost, RateLimitReporting, Support};
pub use target::DiscoveryTarget;

/// Délai d'une requête de liste : courte, sans génération.
const LISTING_TIMEOUT: Duration = Duration::from_secs(30);

/// Erreurs d'une découverte. Le corps d'une réponse d'erreur n'y est jamais recopié.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum DiscoveryError {
    #[error("{0}")]
    Invalid(String),
    /// L'adresse est en HTTP vers une machine distante, sans autorisation ;
    /// la commande appelante sait quelle option ou commande l'accorde.
    #[error("{}", ProviderConfigError::InsecureHttp)]
    InsecureHttp,
    #[error("aucune clé disponible pour `{0}`")]
    MissingCredential(String),
    /// Le nom reçu n'est pas un nom de variable ; il n'est jamais recopié, car
    /// c'est souvent la clé elle-même.
    #[error(
        "nom de variable d'environnement invalide : il faut le nom de la variable qui contient la clé (ex. GEMINI_API_KEY), pas la clé elle-même"
    )]
    InvalidVariableName,
    /// La variable nommée est absente ou vide.
    #[error("la variable `{0}` est absente ou vide")]
    MissingVariable(String),
    /// Le coffre des clés n'a pas pu lire la clé.
    #[error("{0}")]
    CredentialStore(crate::SecretStoreError),
    /// La clé enregistrée a été saisie pour une autre adresse : elle n'est pas lue.
    #[error(
        "la clé enregistrée pour `{owner}` valait pour {bound_url} ; `{owner}` vise maintenant {live_url} : Nemo ne l'enverra pas à une autre adresse"
    )]
    CredentialBoundElsewhere { owner: String, bound_url: String, live_url: String },
    #[error("le fournisseur refuse la clé ou l'accès (HTTP {0})")]
    Unauthorized(u16),
    /// Le fournisseur renvoie ailleurs ; seule la cible épurée est gardée.
    #[error("{}", redirect_message(*status, location.as_deref()))]
    Redirect { status: u16, location: Option<String> },
    #[error("le fournisseur a répondu HTTP {status} : {message}")]
    Http { status: u16, message: String },
    #[error("fournisseur injoignable : {0}")]
    Transport(String),
    /// Le fournisseur ne répond pas (ou s'arrête de répondre) dans le délai.
    #[error("le fournisseur n'a pas répondu dans le délai")]
    Timeout,
    #[error("réponse inattendue du fournisseur : {0}")]
    InvalidResponse(String),
}

/// Message neutre d'une redirection refusée : il ne dit pas quelle adresse
/// corriger, l'appelant le sait.
#[must_use]
pub fn redirect_message(status: u16, location: Option<&str>) -> String {
    let target = location.map(|location| format!(" vers {location}")).unwrap_or_default();
    format!(
        "redirection refusée (HTTP {status}{target}) : {}",
        crate::adapters::http::REDIRECT_REASON
    )
}

impl From<LlmError> for DiscoveryError {
    fn from(error: LlmError) -> Self {
        match error {
            LlmError::MissingCredential { profile_id } => Self::MissingCredential(profile_id),
            LlmError::Transport(message) => Self::Transport(message),
            LlmError::Timeout => Self::Timeout,
            LlmError::InvalidResponse(message) => Self::InvalidResponse(message),
            other => Self::Invalid(other.to_string()),
        }
    }
}

/// Interroge un fournisseur pour une cible donnée (adresse et clé).
pub struct ProviderDiscovery {
    target: DiscoveryTarget,
    client: Client,
    /// Temps accordé aux détails des modèles locaux, une requête par modèle.
    details_budget: Duration,
    /// Délai d'un sondage imposé à la place du délai par défaut du protocole.
    probe_timeout: Option<Duration>,
}

impl ProviderDiscovery {
    pub fn new(target: DiscoveryTarget) -> Result<Self, DiscoveryError> {
        let client = provider_http_client(LISTING_TIMEOUT)?;
        let details_budget =
            Duration::from_secs(nemo_config::defaults().ai.discovery.local_details_budget_seconds);
        Ok(Self { target, client, details_budget, probe_timeout: None })
    }

    #[cfg(test)]
    fn with_details_budget(mut self, budget: Duration) -> Self {
        self.details_budget = budget;
        self
    }

    /// Délais raccourcis pour les tests : liste et sondage.
    #[cfg(test)]
    fn with_timeouts(mut self, timeout: Duration) -> Result<Self, DiscoveryError> {
        self.client = provider_http_client(timeout)?;
        self.probe_timeout = Some(timeout);
        Ok(self)
    }

    #[must_use]
    pub const fn kind(&self) -> ProviderKind {
        self.target.kind()
    }

    /// Ce que ce type de fournisseur publie et ce que coûte un sondage.
    #[must_use]
    pub fn support(&self) -> DiscoverySupport {
        DiscoverySupport::for_kind(self.target.kind())
    }

    /// Liste les modèles visibles avec cette clé, avec ce que le fournisseur en dit.
    pub fn list_models(&self) -> Result<ModelListing, DiscoveryError> {
        let fetched = listing::fetch(self)?.bounded();
        let mut models = fetched.models;
        models.sort_by(|left, right| left.id.cmp(&right.id));
        models.dedup_by(|left, right| left.id == right.id);
        let mut listing =
            ModelListing::new(self.target.kind(), models).with_truncation(fetched.truncation);
        listing.ignored = fetched.ignored;
        listing.details_skipped = fetched.details_skipped;
        listing.details_budget_reached = fetched.details_budget_reached;
        Ok(listing)
    }

    /// Sonde un modèle pour une capacité, avec la requête que Nemo enverrait.
    ///
    /// `text_generation` et `decision` partagent le même sondage (génération JSON).
    /// Une capacité que le protocole ne permet pas de sonder rend
    /// [`ProbeOutcome::Unsupported`] sans aucune requête.
    #[must_use]
    pub fn probe(&self, model: &str, capability: AiCapability) -> ProbeReport {
        probe::run(&self.target, model, capability, self.probe_timeout)
    }

    fn get_json(&self, url: &str) -> Result<Value, DiscoveryError> {
        let builder = authorize(
            self.client.get(url),
            self.target.kind(),
            self.target.credential(),
            self.target.owner(),
        )?;
        let response = builder.send().map_err(map_transport_error)?;
        json_body(RawExchange::read(response)?, self.support().rate_limits_page.as_deref())
    }

    /// `POST` JSON qui doit aboutir dans `timeout`, corps compris.
    fn post_json_within(
        &self,
        url: &str,
        body: &Value,
        timeout: Duration,
    ) -> Result<Value, DiscoveryError> {
        let builder = authorize(
            self.client.post(url).timeout(timeout),
            self.target.kind(),
            self.target.credential(),
            self.target.owner(),
        )?;
        let response = builder.json(body).send().map_err(map_transport_error)?;
        json_body(RawExchange::read(response)?, self.support().rate_limits_page.as_deref())
    }
}

/// Message d'un 429 : le délai conseillé (en-tête `Retry-After` ou, pour
/// Gemini, `retryDelay`) et, pour un service distant, la page où lire le quota.
fn rate_limited_message(exchange: &RawExchange, rate_limits_page: Option<&str>) -> String {
    let header = exchange
        .headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(crate::adapters::http::parse_retry_after);
    let signals = crate::adapters::http::rate_limit_signals(429, &exchange.body);
    let retry_after = header.or(signals.retry_delay);
    let mut message = crate::adapters::http::http_provider_status_message(429);
    match retry_after {
        Some(delay) => message
            .push_str(&format!(" ; réessaie dans {} s", delay.as_millis().div_ceil(1_000).max(1))),
        None => message.push_str(" ; réessaie plus tard"),
    }
    if let Some(page) = rate_limits_page {
        message.push_str(&format!(" (quota à relever sur <{page}>)"));
    }
    message
}

fn json_body(
    exchange: RawExchange,
    rate_limits_page: Option<&str>,
) -> Result<Value, DiscoveryError> {
    match exchange.status {
        200..=299 => serde_json::from_str(&exchange.body)
            .map_err(|_| DiscoveryError::InvalidResponse("corps non JSON".to_owned())),
        status @ (401 | 403) => Err(DiscoveryError::Unauthorized(status)),
        // Gemini refuse une clé invalide par un 400, pas par un 401.
        400 if probe::api_key_rejected(&exchange.body) => Err(DiscoveryError::Unauthorized(400)),
        status @ 300..=399 => Err(DiscoveryError::Redirect {
            status,
            location: crate::adapters::http::redirect_target(&exchange.headers),
        }),
        429 => Err(DiscoveryError::Http {
            status: 429,
            message: rate_limited_message(&exchange, rate_limits_page),
        }),
        status => Err(DiscoveryError::Http {
            status,
            message: crate::adapters::http::http_provider_status_message(status),
        }),
    }
}

#[cfg(test)]
mod tests;
