//! Liste des modèles, une stratégie par type de fournisseur.
//!
//! Chaque stratégie lit uniquement les champs que le fournisseur publie :
//! - Gemini : `GET {base}/models` (`inputTokenLimit`, `outputTokenLimit`,
//!   `supportedGenerationMethods`, `thinking`), pagination `pageToken` ;
//! - Anthropic : `GET {base}/v1/models` (`max_input_tokens`, `max_tokens`,
//!   `capabilities`, `created_at`), pagination `after_id` / `has_more` ;
//! - OpenAI : `GET {base}/models` (`id`, `created` seulement) ;
//! - compatibles OpenAI : même route ; quelques champs répandus sont lus quand le
//!   service les ajoute (`context_length`, `context_window`, `max_context_length`,
//!   `max_model_len`, `top_provider`, `architecture`, `supported_parameters`,
//!   `pricing`, `capabilities.completion_chat`, `type`) ;
//! - Ollama : `GET /api/tags`, puis `POST /api/show` par modèle (`capabilities`,
//!   `model_info.<architecture>.context_length`) ;
//! - llama.cpp : `GET /v1/models` (`meta.n_ctx_train`), puis `GET /props`
//!   (`default_generation_settings.n_ctx`, `modalities`) quand un seul modèle est servi.

use reqwest::Url;
use serde_json::Value;

use super::{DiscoveredModel, DiscoveryError, Evidence, ProviderDiscovery};
use crate::{AiCapability, ProviderKind};

/// Pages lues au plus : une liste plus longue est tronquée plutôt que de boucler.
const MAX_PAGES: usize = 20;
/// Modèles locaux détaillés au plus (une requête `/api/show` par modèle).
const MAX_LOCAL_MODELS: usize = 500;

/// Modèles listés, et `true` quand la liste a été coupée par une limite.
pub(super) fn fetch(
    discovery: &ProviderDiscovery,
) -> Result<(Vec<DiscoveredModel>, bool), DiscoveryError> {
    let target = &discovery.target;
    match target.kind() {
        ProviderKind::Gemini => paginated(|token| {
            let mut params = vec![("pageSize", "1000")];
            if let Some(token) = token {
                params.push(("pageToken", token));
            }
            let url = with_params(&format!("{}/models", target.base_url()), &params)?;
            Ok(parse_gemini_page(&discovery.get_json(&url)?))
        }),
        ProviderKind::Anthropic => paginated(|after| {
            let mut params = vec![("limit", "1000")];
            if let Some(after) = after {
                params.push(("after_id", after));
            }
            let url = with_params(&format!("{}/v1/models", target.base_url()), &params)?;
            Ok(parse_anthropic_page(&discovery.get_json(&url)?))
        }),
        kind @ (ProviderKind::OpenAi | ProviderKind::OpenAiCompatible) => {
            let value = discovery.get_json(&format!("{}/models", target.base_url()))?;
            parse_openai_list(kind, &value).map(|models| (models, false))
        }
        ProviderKind::Ollama => fetch_ollama(discovery),
        ProviderKind::LlamaCpp => fetch_llama_cpp(discovery),
    }
}

pub(super) struct Page {
    pub(super) models: Vec<DiscoveredModel>,
    pub(super) next: Option<String>,
}

fn paginated(
    mut fetch_page: impl FnMut(Option<&str>) -> Result<Page, DiscoveryError>,
) -> Result<(Vec<DiscoveredModel>, bool), DiscoveryError> {
    let mut models = Vec::new();
    let mut next: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let page = fetch_page(next.as_deref())?;
        models.extend(page.models);
        match page.next {
            Some(token) if next.as_deref() != Some(token.as_str()) => next = Some(token),
            _ => return Ok((models, false)),
        }
    }
    // Une page suivante restait annoncée : la liste est incomplète.
    Ok((models, true))
}

fn with_params(base: &str, params: &[(&str, &str)]) -> Result<String, DiscoveryError> {
    Url::parse_with_params(base, params)
        .map(String::from)
        .map_err(|_| DiscoveryError::Invalid("adresse du fournisseur invalide".to_owned()))
}

pub(super) fn parse_gemini_page(value: &Value) -> Page {
    let models = array(value, "models")
        .iter()
        .filter_map(|item| {
            let name = non_empty(item.get("name"))?;
            let id = name.strip_prefix("models/").unwrap_or(name);
            let mut model = DiscoveredModel::new(id, ProviderKind::Gemini);
            model.display_name = display_name(item.get("displayName"), id);
            model.context_tokens = positive_u32(item.get("inputTokenLimit"));
            model.output_tokens = positive_u32(item.get("outputTokenLimit"));
            model.thinking = item.get("thinking").and_then(Value::as_bool);
            if let Some(methods) = item.get("supportedGenerationMethods").and_then(Value::as_array)
            {
                let has = |method: &str| methods.iter().any(|entry| entry.as_str() == Some(method));
                let generates = has("generateContent");
                model.set_generation(if generates { Evidence::Stated } else { Evidence::Denied });
                model.set(
                    AiCapability::Embeddings,
                    if has("embedContent") { Evidence::Stated } else { Evidence::Denied },
                );
                // L'API Interactions transcrit avec les modèles de génération ; la liste
                // ne dit pas lesquels acceptent l'audio : seul un sondage le confirme.
                model.set(
                    AiCapability::Transcription,
                    if generates { Evidence::Unknown } else { Evidence::Denied },
                );
            }
            Some(model)
        })
        .collect();
    Page { models, next: non_empty(value.get("nextPageToken")).map(str::to_owned) }
}

pub(super) fn parse_anthropic_page(value: &Value) -> Page {
    let models: Vec<DiscoveredModel> = array(value, "data")
        .iter()
        .filter_map(|item| {
            let id = non_empty(item.get("id"))?;
            let mut model = DiscoveredModel::new(id, ProviderKind::Anthropic);
            model.display_name = display_name(item.get("display_name"), id);
            model.created_at = item
                .get("created_at")
                .and_then(Value::as_str)
                .and_then(|date| chrono::DateTime::parse_from_rfc3339(date).ok())
                .map(|date| date.timestamp());
            model.context_tokens = positive_u32(item.get("max_input_tokens"));
            model.output_tokens = positive_u32(item.get("max_tokens"));
            // L'API Messages ne sert que la génération : tout modèle listé génère du texte.
            model.set_generation(Evidence::Stated);
            model.set(AiCapability::Embeddings, Evidence::Denied);
            let capabilities = item.get("capabilities");
            let supported = |name: &str| {
                capabilities.and_then(|capabilities| capabilities.get(name)).and_then(
                    |capability| {
                        capability.get("supported").or(Some(capability)).and_then(Value::as_bool)
                    },
                )
            };
            model.thinking = supported("thinking");
            model.structured_output = supported("structured_outputs");
            if let Some(image) = supported("image_input") {
                model.input_modalities = if image {
                    vec!["text".to_owned(), "image".to_owned()]
                } else {
                    vec!["text".to_owned()]
                };
            }
            model.lifecycle = lifecycle(item.get("lifecycle"));
            Some(model)
        })
        .collect();
    let has_more = value.get("has_more").and_then(Value::as_bool).unwrap_or(false);
    let next = if has_more {
        non_empty(value.get("last_id"))
            .or_else(|| models.last().map(|model| model.id.as_str()))
            .map(str::to_owned)
    } else {
        None
    };
    Page { models, next }
}

/// `/models` d'OpenAI ou d'un service compatible.
pub(super) fn parse_openai_list(
    kind: ProviderKind,
    value: &Value,
) -> Result<Vec<DiscoveredModel>, DiscoveryError> {
    let Some(items) = value.get("data").and_then(Value::as_array) else {
        return Err(DiscoveryError::InvalidResponse(
            "liste de modèles absente (champ `data`)".to_owned(),
        ));
    };
    Ok(items.iter().filter_map(|item| parse_openai_model(kind, item)).collect())
}

fn parse_openai_model(kind: ProviderKind, item: &Value) -> Option<DiscoveredModel> {
    let id = non_empty(item.get("id"))?;
    let mut model = DiscoveredModel::new(id, kind);
    model.display_name = display_name(item.get("name").or_else(|| item.get("display_name")), id);
    model.created_at = item.get("created").and_then(Value::as_i64).filter(|seconds| *seconds > 0);
    model.context_tokens = first_positive(
        item,
        &[
            &["context_length"],
            &["context_window"],
            &["max_context_length"],
            &["max_model_len"],
            &["top_provider", "context_length"],
        ],
    );
    // llama.cpp : la fenêtre d'entraînement n'est qu'un maximum, pas la fenêtre servie.
    if model.context_tokens.is_none() {
        model.context_tokens = first_positive(item, &[&["meta", "n_ctx_train"]]);
        model.context_is_maximum = model.context_tokens.is_some();
    }
    model.output_tokens = first_positive(
        item,
        &[
            &["top_provider", "max_completion_tokens"],
            &["max_completion_tokens"],
            &["max_output_tokens"],
        ],
    );
    let architecture = item.get("architecture");
    if let Some(inputs) = string_list(architecture.and_then(|value| value.get("input_modalities")))
    {
        model.input_modalities = inputs;
    }
    if let Some(outputs) =
        string_list(architecture.and_then(|value| value.get("output_modalities")))
    {
        let text = outputs.iter().any(|output| output == "text");
        model.set_generation(if text { Evidence::Stated } else { Evidence::Denied });
    }
    // Mistral : `capabilities.completion_chat`, `capabilities.vision`.
    let capabilities = item.get("capabilities");
    if let Some(chat) =
        capabilities.and_then(|value| value.get("completion_chat")).and_then(Value::as_bool)
    {
        model.set_generation(if chat { Evidence::Stated } else { Evidence::Denied });
    }
    if model.input_modalities.is_empty()
        && let Some(vision) =
            capabilities.and_then(|value| value.get("vision")).and_then(Value::as_bool)
    {
        model.input_modalities = if vision {
            vec!["text".to_owned(), "image".to_owned()]
        } else {
            vec!["text".to_owned()]
        };
    }
    match item.get("type").and_then(Value::as_str) {
        Some("chat") => model.set_generation(Evidence::Stated),
        Some("embedding" | "embeddings") => {
            model.set(AiCapability::Embeddings, Evidence::Stated);
            model.set_generation(Evidence::Denied);
        }
        _ => {}
    }
    if let Some(parameters) = string_list(item.get("supported_parameters")) {
        model.structured_output =
            Some(parameters.iter().any(|parameter| {
                parameter == "structured_outputs" || parameter == "response_format"
            }));
    }
    model.free = item.get("pricing").and_then(free_pricing);
    // Date d'arrêt annoncée (OpenRouter `expiration_date`, Mistral `deprecation`).
    if ["expiration_date", "deprecation"].iter().any(|key| non_empty(item.get(*key)).is_some()) {
        model.lifecycle = Some("deprecated".to_owned());
    }
    Some(model)
}

/// Tarif nul en entrée et en sortie : modèle gratuit ; une valeur négative
/// (tarif variable d'un routeur) laisse la question ouverte.
fn free_pricing(pricing: &Value) -> Option<bool> {
    let price = |key: &str| -> Option<f64> {
        match pricing.get(key)? {
            Value::String(text) => text.trim().parse().ok(),
            Value::Number(number) => number.as_f64(),
            _ => None,
        }
    };
    let prompt = price("prompt")?;
    let completion = price("completion")?;
    if !prompt.is_finite() || !completion.is_finite() || prompt < 0.0 || completion < 0.0 {
        return None;
    }
    Some(prompt == 0.0 && completion == 0.0)
}

fn fetch_ollama(
    discovery: &ProviderDiscovery,
) -> Result<(Vec<DiscoveredModel>, bool), DiscoveryError> {
    let base = discovery.target.base_url();
    let tags = discovery.get_json(&format!("{base}/api/tags"))?;
    let names = parse_ollama_tags(&tags)?;
    let truncated = names.len() > MAX_LOCAL_MODELS;
    let mut models = Vec::with_capacity(names.len().min(MAX_LOCAL_MODELS));
    for name in names.into_iter().take(MAX_LOCAL_MODELS) {
        let mut model = DiscoveredModel::new(name.as_str(), ProviderKind::Ollama);
        match discovery
            .post_json(&format!("{base}/api/show"), &serde_json::json!({ "model": name }))
        {
            Ok(details) => enrich_from_ollama_show(&mut model, &details),
            // Un modèle illisible reste listé, sans détails ; une clé refusée ou un
            // serveur injoignable arrête la liste.
            Err(error @ (DiscoveryError::Unauthorized(_) | DiscoveryError::Transport(_))) => {
                return Err(error);
            }
            Err(_) => {}
        }
        models.push(model);
    }
    Ok((models, truncated))
}

pub(super) fn parse_ollama_tags(value: &Value) -> Result<Vec<String>, DiscoveryError> {
    let Some(items) = value.get("models").and_then(Value::as_array) else {
        return Err(DiscoveryError::InvalidResponse(
            "liste de modèles absente (champ `models`)".to_owned(),
        ));
    };
    Ok(items
        .iter()
        .filter_map(|item| non_empty(item.get("name")).or_else(|| non_empty(item.get("model"))))
        .map(str::to_owned)
        .collect())
}

pub(super) fn enrich_from_ollama_show(model: &mut DiscoveredModel, details: &Value) {
    if let Some(capabilities) = string_list(details.get("capabilities")) {
        let has = |name: &str| capabilities.iter().any(|capability| capability == name);
        model.set_generation(if has("completion") { Evidence::Stated } else { Evidence::Denied });
        model.set(
            AiCapability::Embeddings,
            if has("embedding") { Evidence::Stated } else { Evidence::Denied },
        );
        model.thinking = Some(has("thinking"));
        model.input_modalities = if has("vision") {
            vec!["text".to_owned(), "image".to_owned()]
        } else {
            vec!["text".to_owned()]
        };
    }
    let info = details.get("model_info");
    let architecture =
        info.and_then(|info| info.get("general.architecture")).and_then(Value::as_str);
    if let (Some(info), Some(architecture)) = (info, architecture) {
        // Fenêtre maximale du modèle : Ollama sert celle que Nemo demande (`num_ctx`).
        model.context_tokens = positive_u32(info.get(format!("{architecture}.context_length")));
        model.context_is_maximum = model.context_tokens.is_some();
    }
}

fn fetch_llama_cpp(
    discovery: &ProviderDiscovery,
) -> Result<(Vec<DiscoveredModel>, bool), DiscoveryError> {
    let target = &discovery.target;
    let value = discovery.get_json(&format!("{}/models", target.openai_v1_base()))?;
    let mut models = parse_openai_list(ProviderKind::LlamaCpp, &value)?;
    // `/props` décrit le seul modèle servi : en mode routeur, il exige un modèle.
    if let [model] = models.as_mut_slice()
        && let Ok(props) = discovery.get_json(&format!("{}/props", target.server_root()))
    {
        enrich_from_llama_props(model, &props);
    }
    Ok((models, false))
}

pub(super) fn enrich_from_llama_props(model: &mut DiscoveredModel, props: &Value) {
    // Fenêtre réellement servie (option `-c` du serveur), plus juste que celle
    // de l'entraînement pour régler un profil.
    if let Some(context) = positive_u32(
        props.get("default_generation_settings").and_then(|settings| settings.get("n_ctx")),
    ) {
        model.context_tokens = Some(context);
        model.context_is_maximum = false;
        // Un serveur local génère jusqu'à remplir sa fenêtre : c'est sa sortie maximale.
        model.output_tokens = Some(context);
    }
    if let Some(modalities) = props.get("modalities").and_then(Value::as_object) {
        let mut inputs = vec!["text".to_owned()];
        for (name, label) in [("vision", "image"), ("audio", "audio")] {
            if modalities.get(name).and_then(Value::as_bool) == Some(true) {
                inputs.push(label.to_owned());
            }
        }
        model.input_modalities = inputs;
    }
}

fn array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

fn non_empty(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty())
}

fn display_name(value: Option<&Value>, id: &str) -> Option<String> {
    non_empty(value).filter(|name| *name != id).map(str::to_owned)
}

fn positive_u32(value: Option<&Value>) -> Option<u32> {
    let number = match value? {
        Value::Number(number) => number.as_u64()?,
        Value::String(text) => text.trim().parse().ok()?,
        _ => return None,
    };
    u32::try_from(number).ok().filter(|number| *number > 0)
}

fn first_positive(item: &Value, paths: &[&[&str]]) -> Option<u32> {
    paths.iter().find_map(|path| {
        let value = path.iter().try_fold(item, |value, key| value.get(*key))?;
        positive_u32(Some(value))
    })
}

fn string_list(value: Option<&Value>) -> Option<Vec<String>> {
    let items = value?.as_array()?;
    Some(items.iter().filter_map(Value::as_str).map(str::to_owned).collect())
}

/// Cycle de vie publié en texte, ou dans un objet `{ "status": … }`.
fn lifecycle(value: Option<&Value>) -> Option<String> {
    let value = value?;
    let text = value.as_str().or_else(|| {
        ["status", "state", "stage"].iter().find_map(|key| value.get(*key)?.as_str())
    })?;
    let text = text.trim().to_ascii_lowercase();
    (!text.is_empty()
        && text.len() <= 32
        && text.bytes().all(|byte| byte.is_ascii_alphabetic() || byte == b'_'))
    .then_some(text)
}
