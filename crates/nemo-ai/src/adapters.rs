//! Adaptateurs HTTP natifs et compatibles pour les fournisseurs LLM.
//!
//! Les adaptateurs partagent le contrat Nemo, mais traduisent chaque protocole
//! sans exposer les types ou paramètres fournisseur au cœur métier.
#![forbid(unsafe_code)]

use std::time::Duration;

use reqwest::{
    blocking::{Client, RequestBuilder},
    header::{AUTHORIZATION, CONTENT_TYPE, RETRY_AFTER},
    redirect::Policy,
};
use serde_json::Value;

use crate::{
    CredentialResolver, LlmError, LlmProvider, ProviderCapabilities, ProviderKind, ProviderProfile,
    StructuredRequest, StructuredResponse,
};

const MAX_HTTP_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_ERROR_RESPONSE_BYTES: u64 = 8 * 1024;
const ANTHROPIC_VERSION: &str = "2023-06-01";

mod base64;
mod http;
mod payload;
mod response;
mod schema;
mod transcription;

use http::{
    checked_header_value, http_provider_status_message, map_transport_error, parse_retry_after,
    read_limited,
};
use response::parse_response;
use schema::normalized_provider_schema;

/// Adaptateur HTTP construit à partir d'un profil et d'un résolveur de secrets.
///
/// Le secret est uniquement conservé en mémoire. Cette structure n'implémente
/// volontairement ni `Debug`, ni `Serialize`.
pub struct ProviderAdapter {
    profile: ProviderProfile,
    credential: Option<String>,
    client: Client,
}

impl ProviderAdapter {
    /// Construit l'adaptateur en résolvant le secret depuis le coffre/env configuré.
    pub fn from_profile(
        profile: ProviderProfile,
        resolver: &dyn CredentialResolver,
    ) -> Result<Self, LlmError> {
        profile.validate().map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
        let credential = resolver
            .resolve(&profile)
            .map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
        Self::new(profile, credential)
    }

    /// Construit un adaptateur avec un secret déjà résolu par l'appelant.
    ///
    /// Cette entrée permet aussi aux intégrateurs de fournir un coffre de secrets
    /// différent de Secret Service ou des variables d'environnement.
    pub fn new(profile: ProviderProfile, credential: Option<String>) -> Result<Self, LlmError> {
        profile.validate().map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
        if credential.as_ref().is_some_and(|value| {
            value.trim().is_empty() || value.len() > 8_192 || value.chars().any(char::is_control)
        }) {
            return Err(LlmError::InvalidRequest(
                "identifiant fournisseur vide, trop long ou contenant des caractères de contrôle"
                    .to_owned(),
            ));
        }
        let timeout = Duration::from_secs(profile.timeout_seconds);
        let client = Client::builder()
            .timeout(timeout)
            .connect_timeout(timeout.min(Duration::from_secs(30)))
            // Ne jamais transférer une clé API à un hôte de redirection.
            .redirect(Policy::none())
            .build()
            .map_err(|_| {
                LlmError::Transport("impossible de construire le client HTTP LLM".to_owned())
            })?;
        Ok(Self { profile, credential, client })
    }

    /// Identifiant de profil non secret utilisé par les sorties de configuration.
    #[must_use]
    pub fn profile_id(&self) -> &str {
        &self.profile.id
    }

    fn send(&self, request: &StructuredRequest) -> Result<(String, Value), LlmError> {
        let url = payload::endpoint(&self.profile);
        let output_mode = self.profile.effective_structured_output_mode();
        let schema = if output_mode == crate::ProviderStructuredOutputMode::JsonSchema {
            let gemini_schema = self.profile.kind == ProviderKind::Gemini;
            normalized_provider_schema(&request.response_schema, gemini_schema)?
        } else {
            // En JSON mode, le fournisseur ne reçoit pas le schéma natif : Nemo
            // le conserve dans le prompt ; la validation sémantique reste métier.
            request.response_schema.clone()
        };
        let payload = payload::request_payload(&self.profile, request, &schema, output_mode);
        let builder = self.authorized_post(&url)?.header(CONTENT_TYPE, "application/json");
        Self::execute(builder.json(&payload))
    }

    /// Prépare un POST vers le fournisseur avec ses en-têtes d'authentification.
    /// La clé n'est jamais placée dans l'URL.
    fn authorized_post(&self, url: &str) -> Result<RequestBuilder, LlmError> {
        let mut builder = self.client.post(url);
        match self.profile.kind {
            ProviderKind::Anthropic => {
                let credential = self.required_credential()?;
                builder = builder
                    .header("anthropic-version", ANTHROPIC_VERSION)
                    .header("x-api-key", checked_header_value(credential)?);
            }
            ProviderKind::Gemini => {
                let credential = self.required_credential()?;
                builder = builder.header("x-goog-api-key", checked_header_value(credential)?);
            }
            ProviderKind::OpenAi => {
                let credential = self.required_credential()?;
                let value = format!("Bearer {credential}");
                builder = builder.header(AUTHORIZATION, checked_header_value(&value)?);
            }
            ProviderKind::OpenAiCompatible | ProviderKind::LlamaCpp | ProviderKind::Ollama => {
                if let Some(credential) = self.credential.as_deref() {
                    let value = format!("Bearer {credential}");
                    builder = builder.header(AUTHORIZATION, checked_header_value(&value)?);
                }
            }
        }
        Ok(builder)
    }

    /// Envoie la requête et renvoie le corps JSON borné, sans jamais reprendre
    /// un corps d'erreur fournisseur.
    fn execute(builder: RequestBuilder) -> Result<(String, Value), LlmError> {
        let response = builder.send().map_err(map_transport_error)?;
        let status = response.status();
        if !status.is_success() {
            // Ne jamais reprendre le corps d'erreur : certains gateways y recopient
            // des paramètres sensibles ou des en-têtes reçus.
            let header_retry_after =
                response.headers().get(RETRY_AFTER).and_then(parse_retry_after);
            let status_code = status.as_u16();
            // Le corps n'est lu que pour en extraire des signaux structurés (quota
            // journalier, délai conseillé, identifiants d'erreur filtrés) ; son texte
            // libre n'est jamais conservé.
            let body = http::read_error_prefix(response, MAX_ERROR_RESPONSE_BYTES);
            let signals = http::rate_limit_signals(status_code, &body);
            let retry_after = http::effective_retry_after(header_retry_after, signals);
            let mut message = http_provider_status_message(status_code);
            if let Some(identifiers) = http::provider_error_identifiers(status_code, &body) {
                message = format!("{message} (code fournisseur : {identifiers})");
            }
            return Err(LlmError::ProviderHttpStatus { status: status_code, retry_after, message });
        }
        let raw = read_limited(response, MAX_HTTP_RESPONSE_BYTES)?;
        let parsed: Value = serde_json::from_str(&raw)
            .map_err(|_| LlmError::InvalidResponse("réponse HTTP non JSON".to_owned()))?;
        Ok((raw, parsed))
    }

    fn required_credential(&self) -> Result<&str, LlmError> {
        self.credential
            .as_deref()
            .ok_or_else(|| LlmError::MissingCredential { profile_id: self.profile.id.clone() })
    }
}

impl LlmProvider for ProviderAdapter {
    fn id(&self) -> &'static str {
        self.profile.kind.as_str()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        let json_schema = self.profile.effective_structured_output_mode()
            == crate::ProviderStructuredOutputMode::JsonSchema;
        ProviderCapabilities {
            structured_json: true,
            json_schema,
            streaming: false,
            max_context_tokens: self.profile.max_context_tokens,
        }
    }

    fn structured_output_mode(&self) -> Option<crate::ProviderStructuredOutputMode> {
        Some(self.profile.effective_structured_output_mode())
    }

    fn validate_response(
        &self,
        response: &StructuredResponse,
        requested_model: &str,
    ) -> Result<(), LlmError> {
        response.validate_for_profile(self.profile.kind.as_str(), &self.profile.id, requested_model)
    }

    fn generate_structured(
        &self,
        request: &StructuredRequest,
    ) -> Result<StructuredResponse, LlmError> {
        request.validate()?;
        if request.model != self.profile.model {
            return Err(LlmError::InvalidRequest(
                "le modèle de la requête ne correspond pas au profil sélectionné".to_owned(),
            ));
        }
        let span = tracing::info_span!(
            "llm_provider_request",
            provider = self.profile.kind.as_str(),
            profile_id = %self.profile.id,
            model = %request.model,
            prompt_version = %request.prompt_version,
            max_output_tokens = request.max_output_tokens,
        );
        let _entered = span.enter();
        tracing::info!("requête structurée fournisseur démarrée");

        let request_started = std::time::Instant::now();
        let result =
            self.send(request).and_then(|(raw, value)| parse_response(&self.profile, raw, &value));
        let duration_ms = u64::try_from(request_started.elapsed().as_millis()).unwrap_or(u64::MAX);
        match &result {
            Ok(response) => tracing::info!(
                input_tokens = ?response.usage.and_then(|usage| usage.input_tokens),
                output_tokens = ?response.usage.and_then(|usage| usage.output_tokens),
                total_tokens = ?response.usage.and_then(|usage| usage.total_tokens),
                output_bytes = u64::try_from(response.output_text.len()).unwrap_or(u64::MAX),
                duration_ms,
                finish_reason = response.finish_reason.as_deref().unwrap_or("none"),
                "réponse structurée fournisseur reçue"
            ),
            Err(_) => tracing::warn!(duration_ms, "échec d'une requête structurée fournisseur"),
        }
        result
    }
}

#[cfg(test)]
mod tests;
