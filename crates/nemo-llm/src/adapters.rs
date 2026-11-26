//! Adaptateurs HTTP natifs et compatibles pour les fournisseurs LLM.
//!
//! Les adaptateurs partagent le contrat Nemo, mais traduisent chaque protocole
//! sans exposer les types ou paramètres fournisseur au cœur métier.
#![forbid(unsafe_code)]

use std::{io::Read, time::Duration};

use chrono::{DateTime, Utc};

use reqwest::{
    blocking::{Client, Response},
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue, RETRY_AFTER},
    redirect::Policy,
};
use serde_json::{Map, Value, json};

use crate::{
    CredentialResolver, LlmError, LlmProvider, ProviderCapabilities, ProviderKind, ProviderProfile,
    StructuredRequest, StructuredResponse, TokenUsage,
};

const MAX_HTTP_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_ERROR_RESPONSE_BYTES: u64 = 8 * 1024;
const ANTHROPIC_VERSION: &str = "2023-06-01";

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

    fn endpoint(&self) -> String {
        let base = self.profile.effective_base_url();
        match self.profile.kind {
            ProviderKind::Anthropic => format!("{base}/v1/messages"),
            ProviderKind::Gemini => format!("{base}/models/{}:generateContent", self.profile.model),
            ProviderKind::OpenAi | ProviderKind::OpenAiCompatible => {
                format!("{base}/chat/completions")
            }
            ProviderKind::Ollama => format!("{base}/api/chat"),
            ProviderKind::LlamaCpp if base.ends_with("/v1") => {
                format!("{base}/chat/completions")
            }
            ProviderKind::LlamaCpp => format!("{base}/v1/chat/completions"),
        }
    }

    fn request_payload(&self, request: &StructuredRequest, schema: &Value) -> Value {
        match self.profile.kind {
            ProviderKind::Anthropic => json!({
                "model": request.model,
                "max_tokens": request.max_output_tokens,
                "temperature": request.temperature,
                "system": request.system_prompt,
                "messages": [{"role": "user", "content": request.user_prompt}],
                "output_config": {
                    "format": {
                        "type": "json_schema",
                        "schema": schema
                    }
                }
            }),
            ProviderKind::Gemini => json!({
                "systemInstruction": {"parts": [{"text": request.system_prompt}]},
                "contents": [{"role": "user", "parts": [{"text": request.user_prompt}]}],
                "generationConfig": {
                    "temperature": request.temperature,
                    "maxOutputTokens": request.max_output_tokens,
                    "responseFormat": {
                        "text": {
                            "mimeType": "APPLICATION_JSON",
                            "schema": schema
                        }
                    }
                }
            }),
            ProviderKind::OpenAi => json!({
                "model": request.model,
                "messages": [
                    {"role": "system", "content": request.system_prompt},
                    {"role": "user", "content": request.user_prompt}
                ],
                "temperature": request.temperature,
                "max_completion_tokens": request.max_output_tokens,
                "stream": false,
                "response_format": {
                    "type": "json_schema",
                    "json_schema": {
                        "name": "nemo_digest",
                        "strict": true,
                        "schema": schema
                    }
                }
            }),
            ProviderKind::LlamaCpp => json!({
                "model": request.model,
                "messages": [
                    {"role": "system", "content": request.system_prompt},
                    {"role": "user", "content": request.user_prompt}
                ],
                "temperature": request.temperature,
                "max_tokens": request.max_output_tokens,
                "stream": false,
                "response_format": {
                    "type": "json_schema",
                    "json_schema": {
                        "name": "nemo_digest",
                        "strict": true,
                        "schema": schema
                    }
                }
            }),
            ProviderKind::OpenAiCompatible => {
                let system = format!(
                    "{}\n\nLe JSON doit respecter ce schéma JSON. Nemo validera aussi localement chaque champ et chaque provenance :\n{}",
                    request.system_prompt, request.response_schema
                );
                json!({
                    "model": request.model,
                    "messages": [
                        {"role": "system", "content": system},
                        {"role": "user", "content": request.user_prompt}
                    ],
                    "temperature": request.temperature,
                    "max_tokens": request.max_output_tokens,
                    "stream": false,
                    "response_format": {"type": "json_object"}
                })
            }
            ProviderKind::Ollama => json!({
                "model": request.model,
                "messages": [
                    {"role": "system", "content": request.system_prompt},
                    {"role": "user", "content": request.user_prompt}
                ],
                "format": schema,
                "stream": false,
                "options": {
                    "temperature": request.temperature,
                    "num_predict": request.max_output_tokens
                }
            }),
        }
    }

    fn send(&self, request: &StructuredRequest) -> Result<(String, Value), LlmError> {
        let url = self.endpoint();
        let gemini_schema = self.profile.kind == ProviderKind::Gemini;
        let schema = normalized_provider_schema(&request.response_schema, gemini_schema)?;
        let payload = self.request_payload(request, &schema);
        let mut builder = self.client.post(&url).header(CONTENT_TYPE, "application/json");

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

        let response = builder.json(&payload).send().map_err(map_transport_error)?;
        let status = response.status();
        if !status.is_success() {
            // Ne jamais reprendre le corps d'erreur : certains gateways y recopient
            // des paramètres sensibles ou des en-têtes reçus.
            let retry_after = response.headers().get(RETRY_AFTER).and_then(parse_retry_after);
            let status_code = status.as_u16();
            let _ = read_limited(response, MAX_ERROR_RESPONSE_BYTES);
            return Err(LlmError::ProviderHttpStatus {
                status: status_code,
                retry_after,
                message: http_provider_status_message(status_code),
            });
        }
        let raw = read_limited(response, MAX_HTTP_RESPONSE_BYTES)?;
        let parsed: Value = serde_json::from_str(&raw)
            .map_err(|_| LlmError::InvalidResponse("réponse HTTP non JSON".to_owned()))?;
        Ok((raw, parsed))
    }

    fn required_credential(&self) -> Result<&str, LlmError> {
        self.credential.as_deref().ok_or_else(|| {
            let variable = self.profile.credential_env.as_deref().unwrap_or("non configurée");
            LlmError::InvalidRequest(format!(
                "le fournisseur `{}` exige une clé API ; utiliser `nemo config providers set-credential {}` ou configurer --api-key-env (variable {variable})",
                self.profile.id,
                self.profile.id,
            ))
        })
    }

    fn parse_response(
        &self,
        raw: String,
        value: &Value,
        requested_max_output_tokens: u32,
    ) -> Result<StructuredResponse, LlmError> {
        if let Some(reason) = output_limit_finish_reason(self.profile.kind, value) {
            return Err(LlmError::InvalidResponse(format!(
                "réponse tronquée par le fournisseur (finish reason `{reason}` ; max_output_tokens demandé : {requested_max_output_tokens}). Augmenter max_output_tokens dans les limites du modèle ou réduire la taille des unités Map/Reduce"
            )));
        }
        let (output_text, usage) = match self.profile.kind {
            ProviderKind::Anthropic => (
                collect_text(value["content"].as_array().map(Vec::as_slice))?,
                usage_from_fields(
                    value["usage"]["input_tokens"].as_u64(),
                    value["usage"]["output_tokens"].as_u64(),
                    value["usage"]["thinking_tokens"].as_u64(),
                ),
            ),
            ProviderKind::Gemini => (
                collect_gemini_text(&value["candidates"][0]["content"]["parts"])?,
                usage_from_fields(
                    value["usageMetadata"]["promptTokenCount"].as_u64(),
                    value["usageMetadata"]["candidatesTokenCount"].as_u64(),
                    value["usageMetadata"]["thoughtsTokenCount"].as_u64(),
                ),
            ),
            ProviderKind::OpenAi | ProviderKind::OpenAiCompatible | ProviderKind::LlamaCpp => (
                collect_content_value(&value["choices"][0]["message"]["content"])?,
                usage_from_fields(
                    value["usage"]["prompt_tokens"].as_u64(),
                    value["usage"]["completion_tokens"].as_u64(),
                    value["usage"]["completion_tokens_details"]["reasoning_tokens"].as_u64(),
                ),
            ),
            ProviderKind::Ollama => (
                value["message"]["content"]
                    .as_str()
                    .filter(|text| !text.trim().is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        LlmError::InvalidResponse("contenu de réponse Ollama absent".to_owned())
                    })?,
                usage_from_fields(
                    value["prompt_eval_count"].as_u64(),
                    value["eval_count"].as_u64(),
                    None,
                ),
            ),
        };

        let response = StructuredResponse {
            provider_id: self.profile.kind.as_str().to_owned(),
            provider_profile_id: Some(self.profile.id.clone()),
            // Conserver l'alias explicitement demandé ; le modèle effectif retourné
            // par le service reste disponible dans raw_response pour l'audit.
            model: self.profile.model.clone(),
            output_text,
            raw_response: Some(raw),
            usage,
            finish_reason: response_finish_reason(self.profile.kind, value).map(str::to_owned),
        };
        response.validate_for_profile(
            self.profile.kind.as_str(),
            &self.profile.id,
            &self.profile.model,
        )?;
        Ok(response)
    }
}

impl LlmProvider for ProviderAdapter {
    fn id(&self) -> &'static str {
        self.profile.kind.as_str()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        let json_schema = !matches!(self.profile.kind, ProviderKind::OpenAiCompatible);
        ProviderCapabilities {
            structured_json: true,
            json_schema,
            streaming: false,
            max_context_tokens: self.profile.max_context_tokens,
        }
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
        let result = self
            .send(request)
            .and_then(|(raw, value)| self.parse_response(raw, &value, request.max_output_tokens));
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

/// Repère les terminaisons indiquant que le fournisseur a atteint son plafond
/// de sortie. Ces réponses ne doivent pas être présentées comme de simples JSON
/// malformés : elles nécessitent un budget supérieur ou une unité plus petite.
fn output_limit_finish_reason(kind: ProviderKind, value: &Value) -> Option<&str> {
    let reason = response_finish_reason(kind, value)?;
    matches!(
        reason.to_ascii_lowercase().as_str(),
        "max_tokens" | "maxtokens" | "max_output_tokens" | "length"
    )
    .then_some(reason)
}

fn response_finish_reason(kind: ProviderKind, value: &Value) -> Option<&str> {
    match kind {
        ProviderKind::Gemini => value["candidates"][0]["finishReason"].as_str(),
        ProviderKind::Anthropic => value["stop_reason"].as_str(),
        ProviderKind::OpenAi | ProviderKind::OpenAiCompatible | ProviderKind::LlamaCpp => {
            value["choices"][0]["finish_reason"].as_str()
        }
        ProviderKind::Ollama => value["done_reason"].as_str(),
    }
}

/// Produit le sous-ensemble de schéma accepté par le protocole du fournisseur.
///
/// Les contraintes non portables (conditions, bornes textuelles ou exclusivités
/// complexes) sont contrôlées par `DigestDraft` après la réponse. Les propriétés
/// optionnelles deviennent obligatoires et nullables pour satisfaire les modes stricts
/// OpenAI/Anthropic ; Gemini utilise un tableau JSON Schema `type` incluant `null`.
fn normalized_provider_schema(schema: &Value, gemini: bool) -> Result<Value, LlmError> {
    normalize_schema_node(schema, schema, gemini, 0)
}

fn normalize_schema_node(
    node: &Value,
    root: &Value,
    gemini: bool,
    depth: usize,
) -> Result<Value, LlmError> {
    if depth > 24 {
        return Err(LlmError::InvalidRequest(
            "le schéma fournisseur dépasse la profondeur maximale de références".to_owned(),
        ));
    }
    let object = node.as_object().ok_or_else(|| {
        LlmError::InvalidRequest("chaque nœud du schéma fournisseur doit être un objet".to_owned())
    })?;

    if let Some(reference) = object.get("$ref").and_then(Value::as_str) {
        let pointer = reference.strip_prefix('#').ok_or_else(|| {
            LlmError::InvalidRequest("référence de schéma externe non prise en charge".to_owned())
        })?;
        let target = root.pointer(pointer).ok_or_else(|| {
            LlmError::InvalidRequest(format!("référence de schéma introuvable : {reference}"))
        })?;
        return normalize_schema_node(target, root, gemini, depth + 1);
    }

    let mut output = Map::new();
    match object.get("type") {
        Some(Value::String(schema_type)) => {
            output.insert("type".to_owned(), Value::String(schema_type.clone()));
        }
        Some(Value::Array(types)) => {
            if types.is_empty()
                || types.iter().any(|value| {
                    !value.as_str().is_some_and(|schema_type| {
                        matches!(
                            schema_type,
                            "array"
                                | "boolean"
                                | "integer"
                                | "null"
                                | "number"
                                | "object"
                                | "string"
                        )
                    })
                })
            {
                return Err(LlmError::InvalidRequest(
                    "tableau de types JSON Schema invalide".to_owned(),
                ));
            }
            if gemini {
                // Gemini attend explicitement le tableau de types pour les unions
                // nullables ; ne pas le perdre lors de la normalisation.
                output.insert("type".to_owned(), Value::Array(types.clone()));
            } else {
                // Les sorties strictes OpenAI/Anthropic expriment les unions via
                // anyOf plutôt qu'avec un tableau JSON Schema `type`.
                output.insert(
                    "anyOf".to_owned(),
                    Value::Array(
                        types.iter().map(|schema_type| json!({"type": schema_type})).collect(),
                    ),
                );
            }
        }
        _ => {
            if let Some(inferred_type) = object.get("const").map(json_scalar_type) {
                output.insert("type".to_owned(), Value::String(inferred_type.to_owned()));
            }
        }
    }

    if let Some(constant) = object.get("const") {
        output.insert("enum".to_owned(), Value::Array(vec![constant.clone()]));
    } else if let Some(enumeration) = object.get("enum") {
        output.insert("enum".to_owned(), enumeration.clone());
    }

    for key in ["title", "description", "format"] {
        if let Some(value) = object.get(key) {
            output.insert(key.to_owned(), value.clone());
        }
    }

    if let Some(properties) = object.get("properties").and_then(Value::as_object) {
        let source_required =
            object.get("required").and_then(Value::as_array).cloned().unwrap_or_default();
        let mut normalized_properties = Map::new();
        let mut required = Vec::with_capacity(properties.len());
        for (name, property) in properties {
            let normalized = normalize_schema_node(property, root, gemini, depth + 1)?;
            let originally_required =
                source_required.iter().any(|value| value.as_str() == Some(name.as_str()));
            let property_schema =
                if originally_required { normalized } else { make_nullable(normalized, gemini)? };
            normalized_properties.insert(name.clone(), property_schema);
            required.push(Value::String(name.clone()));
        }
        output.insert("properties".to_owned(), Value::Object(normalized_properties));
        output.insert("required".to_owned(), Value::Array(required));
        // Les modes structurés stricts exigent explicitement l'absence de clés libres.
        output.insert("additionalProperties".to_owned(), Value::Bool(false));
    } else if let Some(required) = object.get("required") {
        output.insert("required".to_owned(), required.clone());
    }

    if let Some(items) = object.get("items") {
        output.insert("items".to_owned(), normalize_schema_node(items, root, gemini, depth + 1)?);
    }

    if let Some(additional) = object.get("additionalProperties") {
        if additional == &Value::Bool(false) {
            output.insert("additionalProperties".to_owned(), Value::Bool(false));
        }
    }

    // oneOf/allOf/not/if/then et les contraintes de longueur/min-max sont omis :
    // la validation métier Nemo reste l'autorité et les API ne partagent pas leur support.
    // L'enum, les types, les objets, les tableaux et les références fournissent le
    // squelette portable de la sortie structurée.
    Ok(Value::Object(output))
}

fn parse_retry_after(value: &HeaderValue) -> Option<Duration> {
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

fn http_provider_status_message(status: u16) -> String {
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

fn json_scalar_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.is_i64() || number.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn make_nullable(schema: Value, gemini: bool) -> Result<Value, LlmError> {
    let mut object = schema.as_object().cloned().ok_or_else(|| {
        LlmError::InvalidRequest("une propriété optionnelle doit avoir un schéma objet".to_owned())
    })?;
    if gemini {
        let nullable_type = match object.remove("type") {
            Some(Value::String(schema_type)) => json!([schema_type, "null"]),
            Some(Value::Array(mut types)) => {
                if !types.iter().any(|item| item.as_str() == Some("null")) {
                    types.push(Value::String("null".to_owned()));
                }
                Value::Array(types)
            }
            _ => {
                return Err(LlmError::InvalidRequest(
                    "une propriété Gemini optionnelle doit déclarer son type".to_owned(),
                ));
            }
        };
        object.insert("type".to_owned(), nullable_type);
        return Ok(Value::Object(object));
    }
    let already_nullable = object.get("anyOf").and_then(Value::as_array).is_some_and(|branches| {
        branches.iter().any(|branch| branch.get("type").and_then(Value::as_str) == Some("null"))
    }) || object
        .get("type")
        .and_then(Value::as_array)
        .is_some_and(|types| types.iter().any(|value| value.as_str() == Some("null")));
    if already_nullable {
        return Ok(Value::Object(object));
    }
    Ok(json!({
        "anyOf": [
            Value::Object(object),
            {"type": "null"}
        ]
    }))
}

fn checked_header_value(value: &str) -> Result<HeaderValue, LlmError> {
    let mut header = HeaderValue::from_bytes(value.as_bytes()).map_err(|_| {
        LlmError::InvalidRequest(
            "identifiant fournisseur incompatible avec un en-tête HTTP".to_owned(),
        )
    })?;
    header.set_sensitive(true);
    Ok(header)
}

fn map_transport_error(error: reqwest::Error) -> LlmError {
    if error.is_timeout() {
        LlmError::Timeout
    } else {
        // Ne pas formatter reqwest::Error : son URL pourrait contenir une clé Gemini.
        LlmError::Transport(
            "requête HTTP fournisseur échouée (détails sensibles masqués)".to_owned(),
        )
    }
}

fn read_limited(response: Response, limit: u64) -> Result<String, LlmError> {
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

fn collect_text(blocks: Option<&[Value]>) -> Result<String, LlmError> {
    let blocks =
        blocks.ok_or_else(|| LlmError::InvalidResponse("blocs de contenu absents".to_owned()))?;
    let mut output = String::new();
    for block in blocks {
        if block["type"].as_str() == Some("text") {
            if let Some(text) = block["text"].as_str() {
                output.push_str(text);
            }
        }
    }
    non_empty_output(output)
}

fn collect_gemini_text(parts: &Value) -> Result<String, LlmError> {
    let values = parts
        .as_array()
        .ok_or_else(|| LlmError::InvalidResponse("parties Gemini absentes".to_owned()))?;
    let mut output = String::new();
    for part in values {
        if let Some(text) = part["text"].as_str() {
            output.push_str(text);
        }
    }
    non_empty_output(output)
}

fn collect_content_value(content: &Value) -> Result<String, LlmError> {
    if let Some(text) = content.as_str() {
        return non_empty_output(text.to_owned());
    }
    let blocks = content.as_array().ok_or_else(|| {
        LlmError::InvalidResponse("contenu OpenAI absent ou non textuel".to_owned())
    })?;
    let mut output = String::new();
    for block in blocks {
        if let Some(text) = block["text"].as_str() {
            output.push_str(text);
        }
    }
    non_empty_output(output)
}

fn non_empty_output(output: String) -> Result<String, LlmError> {
    if output.trim().is_empty() {
        Err(LlmError::InvalidResponse("texte généré vide".to_owned()))
    } else {
        Ok(output)
    }
}

fn usage_from_fields(
    input: Option<u64>,
    output: Option<u64>,
    reasoning: Option<u64>,
) -> Option<TokenUsage> {
    if input.is_none() && output.is_none() {
        return None;
    }
    Some(TokenUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: input.zip(output).map(|(input, output)| input.saturating_add(output)),
        reasoning_tokens: reasoning,
    })
}

#[cfg(test)]
mod tests {
    use std::{
        error::Error,
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        sync::mpsc::{self, Receiver},
        thread::{self, JoinHandle},
        time::Duration,
    };

    use super::*;
    use crate::{CredentialResolver, ProviderConfigError};

    struct StaticResolver;

    impl CredentialResolver for StaticResolver {
        fn resolve(
            &self,
            profile: &ProviderProfile,
        ) -> Result<Option<String>, ProviderConfigError> {
            if profile.credential_env.is_some() {
                Ok(Some("test-secret".to_owned()))
            } else {
                Ok(None)
            }
        }
    }

    fn request(model: &str) -> StructuredRequest {
        StructuredRequest {
            model: model.to_owned(),
            prompt_version: crate::DIGEST_PROMPT_VERSION.to_owned(),
            system_prompt: "Réponds avec du JSON conforme au schéma.".to_owned(),
            user_prompt: "Prépare un digest.".to_owned(),
            response_schema: json!({"type":"object","properties":{"ok":{"type":"boolean"}}}),
            temperature: 0.2,
            max_output_tokens: 1_024,
        }
    }

    #[test]
    fn retry_after_parser_accepts_delta_seconds_and_rejects_unbounded_values() {
        let two_seconds = HeaderValue::from_static("2");
        assert_eq!(parse_retry_after(&two_seconds), Some(Duration::from_secs(2)));
        let oversized = HeaderValue::from_static("86401");
        assert_eq!(parse_retry_after(&oversized), None);
        let invalid = HeaderValue::from_static("later");
        assert_eq!(parse_retry_after(&invalid), None);
        let future_date = (Utc::now() + chrono::TimeDelta::seconds(15)).to_rfc2822();
        let date_header = HeaderValue::from_bytes(future_date.as_bytes())
            .unwrap_or_else(|error| panic!("date HTTP valide : {error}"));
        assert!(parse_retry_after(&date_header).is_some());
    }

    fn profile(kind: ProviderKind, base_url: String, needs_key: bool) -> ProviderProfile {
        let mut profile =
            ProviderProfile::new("test-provider".to_owned(), kind, "test-model".to_owned());
        profile.base_url = Some(base_url);
        if needs_key {
            profile.credential_env = Some("TEST_PROVIDER_KEY".to_owned());
        }
        profile
    }

    struct TestServer {
        base_url: String,
        receiver: Receiver<String>,
        handle: JoinHandle<()>,
    }

    fn spawn_server(
        body: &'static str,
        status: &'static str,
    ) -> Result<TestServer, Box<dyn Error>> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let (sender, receiver) = mpsc::channel();
        let response_body = body.to_owned();
        let handle = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let request = read_request(&mut stream);
                let _ = sender.send(request);
                let response = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    response_body.len(),
                    response_body
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        Ok(TestServer { base_url: format!("http://{address}"), receiver, handle })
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
                    if let Some(header_end) = find_header_end(&bytes) {
                        let content_length = String::from_utf8_lossy(&bytes[..header_end])
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        if bytes.len()
                            >= header_end.saturating_add(4).saturating_add(content_length)
                        {
                            break;
                        }
                    }
                }
            }
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn find_header_end(bytes: &[u8]) -> Option<usize> {
        bytes.windows(4).position(|window| window == b"\r\n\r\n")
    }

    fn finish_server(
        receiver: Receiver<String>,
        handle: JoinHandle<()>,
    ) -> Result<String, Box<dyn Error>> {
        let captured = receiver.recv_timeout(Duration::from_secs(5))?;
        handle.join().map_err(|_| std::io::Error::other("thread HTTP de test paniqué"))?;
        Ok(captured)
    }

    fn assert_success(adapter: &ProviderAdapter) -> Result<(), Box<dyn Error>> {
        let response = adapter.generate_structured(&request("test-model"))?;
        assert_eq!(response.output_text, "{\"ok\":true}");
        assert_eq!(response.provider_id, adapter.id());
        assert_eq!(response.model, "test-model");
        assert!(response.raw_response.is_some());
        Ok(())
    }

    #[test]
    fn normalized_openai_schema_inlines_refs_and_makes_every_property_required()
    -> Result<(), Box<dyn Error>> {
        let schema = crate::digest_schema()?;
        let normalized = normalized_provider_schema(&schema, false)?;
        let item = &normalized["properties"]["items"]["items"];
        let evidence = &item["properties"]["evidence"]["items"];
        assert_eq!(normalized["properties"]["schema_version"]["type"], "integer");
        assert!(item["required"].as_array().is_some_and(|required| {
            required.iter().any(|value| value.as_str() == Some("latex"))
                && required.iter().any(|value| value.as_str() == Some("explanation"))
                && item["properties"]
                    .as_object()
                    .is_some_and(|properties| required.len() == properties.len())
        }));
        assert!(item["properties"]["latex"]["anyOf"].is_array());
        assert!(item["properties"]["presentation"]["properties"]["compact"]["anyOf"].is_array());
        assert!(item["properties"]["presentation"]["properties"]["detailed"]["anyOf"].is_array());
        assert!(evidence["properties"]["page_number"]["anyOf"].is_array());
        assert_eq!(evidence["additionalProperties"], Value::Bool(false));
        assert!(normalized.to_string().contains("\"anyOf\""));
        assert!(!normalized.to_string().contains("$ref"));
        assert!(!normalized.to_string().contains("allOf"));
        assert!(!normalized.to_string().contains("oneOf"));
        Ok(())
    }

    #[test]
    fn normalized_gemini_schema_uses_json_schema_types_and_nullable_type_arrays()
    -> Result<(), Box<dyn Error>> {
        let schema = crate::digest_schema()?;
        let normalized = normalized_provider_schema(&schema, true)?;
        let item = &normalized["properties"]["items"]["items"];
        let evidence = &item["properties"]["evidence"]["items"];
        assert_eq!(normalized["type"], "object");
        assert_eq!(normalized["properties"]["schema_version"]["type"], "integer");
        assert_eq!(item["properties"]["content"]["type"], "string");
        assert_eq!(item["properties"]["latex"]["type"], json!(["string", "null"]));
        assert_eq!(
            item["properties"]["presentation"]["properties"]["compact"]["type"],
            json!(["string", "null"])
        );
        assert_eq!(
            item["properties"]["presentation"]["properties"]["detailed"]["type"],
            json!(["string", "null"])
        );
        assert_eq!(evidence["properties"]["page_number"]["type"], json!(["integer", "null"]));
        assert_eq!(evidence["additionalProperties"], Value::Bool(false));
        assert!(item["required"].as_array().is_some_and(|required| {
            item["properties"]
                .as_object()
                .is_some_and(|properties| required.len() == properties.len())
        }));
        assert!(!normalized.to_string().contains("nullable"));
        Ok(())
    }

    #[test]
    fn anthropic_messages_adapter_sends_native_headers_schema_and_parses_content()
    -> Result<(), Box<dyn Error>> {
        let body = r#"{"content":[{"type":"text","text":"{\"ok\":true}"}],"usage":{"input_tokens":10,"output_tokens":5}}"#;
        let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
        let profile = profile(ProviderKind::Anthropic, base_url, true);
        let adapter = ProviderAdapter::from_profile(profile, &StaticResolver)?;
        assert_success(&adapter)?;
        let captured = finish_server(receiver, handle)?;
        assert!(captured.starts_with("POST /v1/messages HTTP/1.1"));
        assert!(captured.to_ascii_lowercase().contains("x-api-key: test-secret"));
        assert!(captured.to_ascii_lowercase().contains("anthropic-version: 2023-06-01"));
        assert!(captured.contains("\"output_config\""));
        Ok(())
    }

    #[test]
    fn gemini_adapter_uses_api_key_header_and_parses_candidate() -> Result<(), Box<dyn Error>> {
        let body = r#"{"candidates":[{"content":{"parts":[{"text":"{\"ok\":true}"}]}}],"usageMetadata":{"promptTokenCount":10,"candidatesTokenCount":5}}"#;
        let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
        let profile = profile(ProviderKind::Gemini, format!("{base_url}/v1beta"), true);
        let adapter = ProviderAdapter::from_profile(profile, &StaticResolver)?;
        assert_success(&adapter)?;
        let captured = finish_server(receiver, handle)?;
        assert!(captured.starts_with("POST /v1beta/models/test-model:generateContent HTTP/1.1"));
        assert!(captured.to_ascii_lowercase().contains("x-goog-api-key: test-secret"));
        assert!(captured.contains("\"responseFormat\""));
        assert!(captured.contains("\"mimeType\":\"APPLICATION_JSON\""));
        assert!(!captured.contains("?key="));
        Ok(())
    }

    #[test]
    fn openai_adapter_uses_json_schema_chat_completions() -> Result<(), Box<dyn Error>> {
        let body = r#"{"choices":[{"message":{"content":"{\"ok\":true}"},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":5}}"#;
        let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
        let profile = profile(ProviderKind::OpenAi, format!("{base_url}/v1"), true);
        let adapter = ProviderAdapter::from_profile(profile, &StaticResolver)?;
        assert_success(&adapter)?;
        let captured = finish_server(receiver, handle)?;
        assert!(captured.starts_with("POST /v1/chat/completions HTTP/1.1"));
        assert!(captured.to_ascii_lowercase().contains("authorization: bearer test-secret"));
        assert!(captured.contains("\"json_schema\""));
        Ok(())
    }

    #[test]
    fn openai_compatible_adapter_uses_portable_json_mode_and_local_schema_validation()
    -> Result<(), Box<dyn Error>> {
        let body =
            r#"{"choices":[{"message":{"content":"{\"ok\":true}"},"finish_reason":"stop"}]}"#;
        let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
        let profile = profile(ProviderKind::OpenAiCompatible, format!("{base_url}/v1"), false);
        let adapter = ProviderAdapter::from_profile(profile, &StaticResolver)?;
        assert_success(&adapter)?;
        let captured = finish_server(receiver, handle)?;
        assert!(captured.starts_with("POST /v1/chat/completions HTTP/1.1"));
        assert!(captured.contains("\"json_object\""));
        assert!(captured.contains("Le JSON doit respecter ce schéma JSON"));
        assert!(!captured.to_ascii_lowercase().contains("authorization:"));
        assert!(!adapter.capabilities().json_schema);
        Ok(())
    }

    #[test]
    fn ollama_adapter_uses_native_schema_format_and_non_streaming_chat()
    -> Result<(), Box<dyn Error>> {
        let body =
            r#"{"message":{"content":"{\"ok\":true}"},"prompt_eval_count":10,"eval_count":5}"#;
        let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
        let profile = profile(ProviderKind::Ollama, base_url, false);
        let adapter = ProviderAdapter::from_profile(profile, &StaticResolver)?;
        assert_success(&adapter)?;
        let captured = finish_server(receiver, handle)?;
        assert!(captured.starts_with("POST /api/chat HTTP/1.1"));
        assert!(captured.contains("\"format\""));
        assert!(captured.contains("\"stream\":false"));
        Ok(())
    }

    #[test]
    fn llama_cpp_adapter_uses_openai_compatible_server_route() -> Result<(), Box<dyn Error>> {
        let body = r#"{"choices":[{"message":{"content":"{\"ok\":true}"}}]}"#;
        let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
        let profile = profile(ProviderKind::LlamaCpp, base_url, false);
        let adapter = ProviderAdapter::from_profile(profile, &StaticResolver)?;
        assert_success(&adapter)?;
        let captured = finish_server(receiver, handle)?;
        assert!(captured.starts_with("POST /v1/chat/completions HTTP/1.1"));
        assert!(captured.contains("\"json_schema\""));
        Ok(())
    }

    #[test]
    fn missing_native_api_credentials_fail_before_network_access() {
        for kind in [ProviderKind::Anthropic, ProviderKind::Gemini, ProviderKind::OpenAi] {
            let profile = profile(kind, kind.default_base_url().to_owned(), false);
            let adapter = ProviderAdapter::new(profile, None);
            assert!(adapter.is_ok());
            let result =
                adapter.and_then(|adapter| adapter.generate_structured(&request("test-model")));
            assert!(matches!(result, Err(LlmError::InvalidRequest(_))));
        }
    }

    #[test]
    fn provider_error_does_not_expose_server_body_or_credentials() -> Result<(), Box<dyn Error>> {
        let TestServer { base_url, receiver, handle } =
            spawn_server("{\"error\":\"test-secret leaked\"}", "401 Unauthorized")?;
        let profile = profile(ProviderKind::OpenAi, format!("{base_url}/v1"), true);
        let adapter = ProviderAdapter::from_profile(profile, &StaticResolver)?;
        let result = adapter.generate_structured(&request("test-model"));
        let captured = finish_server(receiver, handle)?;
        assert!(captured.to_ascii_lowercase().contains("authorization: bearer test-secret"));
        let message = result.err().map(|error| error.to_string()).unwrap_or_default();
        assert!(message.contains("401"));
        assert!(!message.contains("test-secret"));
        assert!(!message.contains("leaked"));
        Ok(())
    }

    #[test]
    fn output_limit_finish_reasons_are_detected_for_native_and_compatible_protocols() {
        let gemini = json!({"candidates": [{"finishReason": "MAX_TOKENS"}]});
        let anthropic = json!({"stop_reason": "max_tokens"});
        let openai = json!({"choices": [{"finish_reason": "length"}]});
        let ollama = json!({"done_reason": "length"});
        let stopped = json!({"candidates": [{"finishReason": "STOP"}]});

        assert_eq!(output_limit_finish_reason(ProviderKind::Gemini, &gemini), Some("MAX_TOKENS"));
        assert_eq!(
            output_limit_finish_reason(ProviderKind::Anthropic, &anthropic),
            Some("max_tokens")
        );
        assert_eq!(output_limit_finish_reason(ProviderKind::OpenAi, &openai), Some("length"));
        assert_eq!(
            output_limit_finish_reason(ProviderKind::OpenAiCompatible, &openai),
            Some("length")
        );
        assert_eq!(output_limit_finish_reason(ProviderKind::LlamaCpp, &openai), Some("length"));
        assert_eq!(output_limit_finish_reason(ProviderKind::Ollama, &ollama), Some("length"));
        assert_eq!(output_limit_finish_reason(ProviderKind::Gemini, &stopped), None);
    }

    #[test]
    fn gemini_max_tokens_returns_an_actionable_truncation_error() -> Result<(), Box<dyn Error>> {
        let body = r#"{"candidates":[{"content":{"parts":[{"text":"{\"schema_version\":1,\"items\":[{\"content\":\"partiel"}]},"finishReason":"MAX_TOKENS"}],"usageMetadata":{"promptTokenCount":100,"candidatesTokenCount":1024}}"#;
        let TestServer { base_url, receiver, handle } = spawn_server(body, "200 OK")?;
        let profile = profile(ProviderKind::Gemini, base_url, true);
        let adapter = ProviderAdapter::from_profile(profile, &StaticResolver)?;
        let result = adapter.generate_structured(&request("test-model"));
        let _captured = finish_server(receiver, handle)?;
        let message = result.err().map(|error| error.to_string()).unwrap_or_default();
        assert!(message.contains("réponse tronquée par le fournisseur"));
        assert!(message.contains("MAX_TOKENS"));
        assert!(message.contains("1024"));
        assert!(!message.contains("partiel"));
        Ok(())
    }

    #[test]
    fn http_status_messages_are_actionable_without_error_bodies() {
        assert!(http_provider_status_message(503).contains("temporairement indisponible"));
        assert!(http_provider_status_message(429).contains("quota"));
        assert!(http_provider_status_message(404).contains("modèle"));
        assert!(http_provider_status_message(401).contains("authentification"));
    }

    #[test]
    fn model_mismatch_and_invalid_credential_are_rejected_before_request() {
        let profile = profile(ProviderKind::Ollama, "http://127.0.0.1:11434".to_owned(), false);
        let adapter = ProviderAdapter::new(profile.clone(), Some("bad\nsecret".to_owned()));
        assert!(adapter.is_err());
        let adapter = ProviderAdapter::new(profile, None);
        assert!(adapter.is_ok());
        if let Ok(adapter) = adapter {
            assert!(matches!(
                adapter.generate_structured(&request("other-model")),
                Err(LlmError::InvalidRequest(_))
            ));
        }
    }
}
