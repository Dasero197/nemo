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
    AiCapability, LlmError, ProviderKind,
    adapters::{RawExchange, authorize, http::map_transport_error, provider_http_client},
};

mod listing;
mod model;
mod probe;
mod rate_limits;
mod refresh;
mod support;
mod target;

pub use model::{DiscoveredModel, Evidence, ModelListing};
pub use probe::{PROBE_MAX_OUTPUT_TOKENS, ProbeOutcome, ProbeReport, QuotaWindow};
pub use rate_limits::ObservedRateLimits;
pub use refresh::{
    FieldUpdate, ManualValue, ModelStatus, ModelSuggestion, ProfileRefresh, RefreshField,
    SuggestionReason, ValueOrigin, ValueSource, apply_refresh, plan_profile_refresh,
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
    #[error("aucune clé disponible pour `{0}`")]
    MissingCredential(String),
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
    #[error("le fournisseur a répondu HTTP {status} : {message}")]
    Http { status: u16, message: String },
    #[error("fournisseur injoignable : {0}")]
    Transport(String),
    #[error("réponse inattendue du fournisseur : {0}")]
    InvalidResponse(String),
}

impl From<LlmError> for DiscoveryError {
    fn from(error: LlmError) -> Self {
        match error {
            LlmError::MissingCredential { profile_id } => Self::MissingCredential(profile_id),
            LlmError::Transport(message) => Self::Transport(message),
            LlmError::Timeout => Self::Transport("délai dépassé".to_owned()),
            LlmError::InvalidResponse(message) => Self::InvalidResponse(message),
            other => Self::Invalid(other.to_string()),
        }
    }
}

/// Interroge un fournisseur pour une cible donnée (adresse et clé).
pub struct ProviderDiscovery {
    target: DiscoveryTarget,
    client: Client,
}

impl ProviderDiscovery {
    pub fn new(target: DiscoveryTarget) -> Result<Self, DiscoveryError> {
        let client = provider_http_client(LISTING_TIMEOUT)?;
        Ok(Self { target, client })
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
        let (mut models, truncated) = listing::fetch(self)?;
        models.sort_by(|left, right| left.id.cmp(&right.id));
        models.dedup_by(|left, right| left.id == right.id);
        Ok(ModelListing { truncated, ..ModelListing::new(self.target.kind(), models) })
    }

    /// Sonde un modèle pour une capacité, avec la requête que Nemo enverrait.
    ///
    /// `text_generation` et `decision` partagent le même sondage (génération JSON).
    /// Une capacité que le protocole ne permet pas de sonder rend
    /// [`ProbeOutcome::Unsupported`] sans aucune requête.
    #[must_use]
    pub fn probe(&self, model: &str, capability: AiCapability) -> ProbeReport {
        probe::run(&self.target, model, capability)
    }

    fn get_json(&self, url: &str) -> Result<Value, DiscoveryError> {
        let builder = authorize(
            self.client.get(url),
            self.target.kind(),
            self.target.credential(),
            self.target.owner(),
        )?;
        let response = builder.send().map_err(map_transport_error)?;
        json_body(RawExchange::read(response)?)
    }

    fn post_json(&self, url: &str, body: &Value) -> Result<Value, DiscoveryError> {
        let builder = authorize(
            self.client.post(url),
            self.target.kind(),
            self.target.credential(),
            self.target.owner(),
        )?;
        let response = builder.json(body).send().map_err(map_transport_error)?;
        json_body(RawExchange::read(response)?)
    }
}

fn json_body(exchange: RawExchange) -> Result<Value, DiscoveryError> {
    match exchange.status {
        200..=299 => serde_json::from_str(&exchange.body)
            .map_err(|_| DiscoveryError::InvalidResponse("corps non JSON".to_owned())),
        status @ (401 | 403) => Err(DiscoveryError::Unauthorized(status)),
        status => Err(DiscoveryError::Http {
            status,
            message: crate::adapters::http::http_provider_status_message(status),
        }),
    }
}

#[cfg(test)]
mod tests;
