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

use std::collections::HashSet;
use std::time::Instant;

use reqwest::Url;
use serde_json::Value;

use super::{
    DiscoveredModel, DiscoveryError, Evidence, LISTING_TIMEOUT, ProviderDiscovery, TruncationReason,
};
use crate::{AiCapability, ProviderKind};

/// Pages lues au plus : une liste plus longue est tronquée plutôt que de boucler.
const MAX_PAGES: usize = 20;
/// Requêtes de détails au plus (`/api/show`, une par modèle) : les noms au-delà
/// restent listés, sans détails.
const MAX_DETAIL_REQUESTS: usize = 500;

// Plafonds de sécurité : la liste vient d'un service tiers et finit affichée,
// écrite dans un profil ou envoyée en JSON.
/// Modèles gardés au plus dans une liste.
pub(super) const MAX_LISTED_MODELS: usize = 10_000;
/// Identifiant de modèle, comme pour un profil.
const MAX_MODEL_ID_CHARS: usize = 256;
/// Nom affiché d'un modèle.
const MAX_DISPLAY_NAME_CHARS: usize = 128;
/// Entrées gardées d'une liste de textes (modalités…).
const MAX_STORED_STRINGS: usize = 32;
/// Entrées lues d'une liste de textes pour y chercher un nom (paramètres…).
const MAX_SCANNED_STRINGS: usize = 256;
/// Longueur d'une entrée de liste de textes.
const MAX_LIST_ITEM_CHARS: usize = 64;

/// Modèles listés, pourquoi la liste est incomplète quand elle l'est, et
/// combien d'entrées ont été écartées faute d'identifiant valable.
#[derive(Debug, Default)]
pub(super) struct Fetched {
    pub(super) models: Vec<DiscoveredModel>,
    pub(super) truncation: Option<TruncationReason>,
    pub(super) ignored: usize,
    pub(super) details_skipped: usize,
    pub(super) details_budget_reached: bool,
}

impl Fetched {
    /// Garde au plus [`MAX_LISTED_MODELS`] modèles ; au-delà, la liste est incomplète.
    pub(super) fn bounded(mut self) -> Self {
        if self.models.len() > MAX_LISTED_MODELS {
            self.models.truncate(MAX_LISTED_MODELS);
            self.truncation.get_or_insert(TruncationReason::EntryLimit);
        }
        self
    }
}

/// Modèles listés, et pourquoi la liste est incomplète quand elle l'est.
pub(super) fn fetch(discovery: &ProviderDiscovery) -> Result<Fetched, DiscoveryError> {
    let target = &discovery.target;
    match target.kind() {
        ProviderKind::Gemini => paginated(|token| {
            let mut params = vec![("pageSize", "1000")];
            if let Some(token) = token {
                params.push(("pageToken", token));
            }
            let url = with_params(&format!("{}/models", target.base_url()), &params)?;
            parse_gemini_page(&discovery.get_json(&url)?)
        }),
        ProviderKind::Anthropic => paginated(|after| {
            let mut params = vec![("limit", "1000")];
            if let Some(after) = after {
                params.push(("after_id", after));
            }
            let url = with_params(&format!("{}/v1/models", target.base_url()), &params)?;
            parse_anthropic_page(&discovery.get_json(&url)?)
        }),
        kind @ (ProviderKind::OpenAi | ProviderKind::OpenAiCompatible) => {
            let value = discovery.get_json(&format!("{}/models", target.base_url()))?;
            parse_openai_list(kind, &value)
        }
        ProviderKind::Ollama => fetch_ollama(discovery),
        ProviderKind::LlamaCpp => fetch_llama_cpp(discovery),
    }
}

/// Ce qui suit une page.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum NextPage {
    End,
    Cursor(String),
    /// Le fournisseur annonce une suite sans dire où la lire.
    MoreWithoutCursor,
}

pub(super) struct Page {
    pub(super) models: Vec<DiscoveredModel>,
    pub(super) next: NextPage,
    /// Entrées écartées faute d'identifiant valable.
    pub(super) ignored: usize,
}

/// Lit les pages jusqu'à la dernière. Une page en erreur fait échouer toute la
/// liste : une liste partielle ne se fait jamais passer pour complète.
pub(super) fn paginated(
    mut fetch_page: impl FnMut(Option<&str>) -> Result<Page, DiscoveryError>,
) -> Result<Fetched, DiscoveryError> {
    let mut fetched = Fetched::default();
    let mut seen = HashSet::new();
    let mut next: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let page = fetch_page(next.as_deref())?;
        fetched.models.extend(page.models);
        fetched.ignored += page.ignored;
        let stop = match page.next {
            // Assez de modèles : les pages suivantes ne seraient pas gardées.
            _ if fetched.models.len() > MAX_LISTED_MODELS => Some(TruncationReason::EntryLimit),
            NextPage::End => return Ok(fetched),
            NextPage::MoreWithoutCursor => Some(TruncationReason::MissingCursor),
            // Un curseur déjà lu ferait relire les mêmes pages (A, B, A…).
            NextPage::Cursor(cursor) if !seen.insert(cursor.clone()) => {
                Some(TruncationReason::RepeatedCursor)
            }
            NextPage::Cursor(cursor) => {
                next = Some(cursor);
                None
            }
        };
        if let Some(reason) = stop {
            fetched.truncation = Some(reason);
            return Ok(fetched.bounded());
        }
    }
    fetched.truncation = Some(TruncationReason::PageLimit);
    Ok(fetched.bounded())
}

fn with_params(base: &str, params: &[(&str, &str)]) -> Result<String, DiscoveryError> {
    Url::parse_with_params(base, params)
        .map(String::from)
        .map_err(|_| DiscoveryError::Invalid("adresse du fournisseur invalide".to_owned()))
}

/// Page Gemini. Une page sans `models` est une page vide : Gemini omet les
/// listes vides.
pub(super) fn parse_gemini_page(value: &Value) -> Result<Page, DiscoveryError> {
    let mut ignored = 0;
    let models = optional_array(value, "models")?
        .iter()
        .filter_map(|item| {
            let name = non_empty(item.get("name"))
                .map(|name| name.strip_prefix("models/").unwrap_or(name));
            let Some(id) = name.filter(|id| usable_model_id(ProviderKind::Gemini, id)) else {
                ignored += 1;
                return None;
            };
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
    let next = match optional_text(value, "nextPageToken")? {
        Some(token) => NextPage::Cursor(token.to_owned()),
        None => NextPage::End,
    };
    Ok(Page { models, next, ignored })
}

/// Page Anthropic : `data` est toujours présent.
pub(super) fn parse_anthropic_page(value: &Value) -> Result<Page, DiscoveryError> {
    let items = required_array(value, "data")?;
    let mut ignored = 0;
    let models: Vec<DiscoveredModel> = items
        .iter()
        .filter_map(|item| {
            let Some(id) = listed_id(ProviderKind::Anthropic, item.get("id")) else {
                ignored += 1;
                return None;
            };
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
    let next = if optional_bool(value, "has_more")?.unwrap_or(false) {
        // Sans `last_id`, la page suivante part du dernier modèle reçu.
        let last_item =
            items.last().and_then(|item| listed_id(ProviderKind::Anthropic, item.get("id")));
        match optional_text(value, "last_id")?.or(last_item) {
            Some(cursor) => NextPage::Cursor(cursor.to_owned()),
            None => NextPage::MoreWithoutCursor,
        }
    } else {
        NextPage::End
    };
    Ok(Page { models, next, ignored })
}

/// `/models` d'OpenAI ou d'un service compatible, en une seule page : un
/// `has_more` vrai signale une suite que cette route ne sait pas demander.
pub(super) fn parse_openai_list(
    kind: ProviderKind,
    value: &Value,
) -> Result<Fetched, DiscoveryError> {
    let items = required_array(value, "data")?;
    let truncation = optional_bool(value, "has_more")?
        .unwrap_or(false)
        .then_some(TruncationReason::MissingCursor);
    let mut fetched = Fetched { truncation, ..Fetched::default() };
    // Les entrées au-delà du plafond ne seraient pas gardées : inutile de les lire.
    for item in items.iter().take(MAX_LISTED_MODELS + 1) {
        match parse_openai_model(kind, item) {
            Some(model) => fetched.models.push(model),
            None => fetched.ignored += 1,
        }
    }
    Ok(fetched.bounded())
}

fn parse_openai_model(kind: ProviderKind, item: &Value) -> Option<DiscoveredModel> {
    let id = listed_id(kind, item.get("id"))?;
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
    if let Some(inputs) =
        stored_strings(architecture.and_then(|value| value.get("input_modalities")))
    {
        model.input_modalities = inputs;
    }
    if let Some(outputs) =
        scanned_strings(architecture.and_then(|value| value.get("output_modalities")))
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
    if let Some(parameters) = scanned_strings(item.get("supported_parameters")) {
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

/// Tous les noms de `/api/tags`, qui font foi, puis les détails de chacun tant
/// que le temps accordé le permet : au-delà, un modèle reste listé sans détails.
fn fetch_ollama(discovery: &ProviderDiscovery) -> Result<Fetched, DiscoveryError> {
    let base = discovery.target.base_url();
    let tags = discovery.get_json(&format!("{base}/api/tags"))?;
    let (names, ignored) = parse_ollama_tags(&tags)?;
    let deadline = Instant::now() + discovery.details_budget;
    let mut fetched = Fetched { ignored, ..Fetched::default() };
    for (index, name) in names.into_iter().enumerate() {
        let mut model = DiscoveredModel::new(name.as_str(), ProviderKind::Ollama);
        let remaining = deadline.saturating_duration_since(Instant::now());
        if fetched.details_budget_reached || remaining.is_zero() {
            fetched.details_budget_reached = true;
            fetched.details_skipped += 1;
        } else if index >= MAX_DETAIL_REQUESTS {
            fetched.details_skipped += 1;
        } else {
            // Une requête bornée par le temps restant qui l'épuise n'accuse pas le
            // serveur : le modèle reste listé sans détails.
            let timeout = remaining.min(LISTING_TIMEOUT);
            let started = Instant::now();
            let body = serde_json::json!({ "model": name });
            match discovery.post_json_within(&format!("{base}/api/show"), &body, timeout) {
                Ok(details) => enrich_from_ollama_show(&mut model, &details),
                Err(_) if timeout < LISTING_TIMEOUT && started.elapsed() >= timeout => {
                    fetched.details_budget_reached = true;
                    fetched.details_skipped += 1;
                }
                // Un modèle illisible reste listé, sans détails ; une clé refusée ou
                // un serveur injoignable arrête la liste.
                Err(
                    error @ (DiscoveryError::Unauthorized(_)
                    | DiscoveryError::Transport(_)
                    | DiscoveryError::Timeout),
                ) => {
                    return Err(error);
                }
                Err(_) => {}
            }
        }
        fetched.models.push(model);
    }
    Ok(fetched.bounded())
}

/// Noms des modèles d'Ollama, et nombre d'entrées sans nom valable.
pub(super) fn parse_ollama_tags(value: &Value) -> Result<(Vec<String>, usize), DiscoveryError> {
    let items = required_array(value, "models")?;
    let mut names = Vec::new();
    let mut ignored = 0;
    for item in items.iter().take(MAX_LISTED_MODELS + 1) {
        let name = listed_id(ProviderKind::Ollama, item.get("name"))
            .or_else(|| listed_id(ProviderKind::Ollama, item.get("model")));
        match name {
            Some(name) => names.push(name.to_owned()),
            None => ignored += 1,
        }
    }
    Ok((names, ignored))
}

pub(super) fn enrich_from_ollama_show(model: &mut DiscoveredModel, details: &Value) {
    if let Some(capabilities) = scanned_strings(details.get("capabilities")) {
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

fn fetch_llama_cpp(discovery: &ProviderDiscovery) -> Result<Fetched, DiscoveryError> {
    let target = &discovery.target;
    let value = discovery.get_json(&format!("{}/models", target.openai_v1_base()))?;
    let mut fetched = parse_openai_list(ProviderKind::LlamaCpp, &value)?;
    // `/props` décrit le seul modèle servi : en mode routeur, il exige un modèle.
    if let [model] = fetched.models.as_mut_slice()
        && let Ok(props) = discovery.get_json(&format!("{}/props", target.server_root()))
    {
        enrich_from_llama_props(model, &props);
    }
    Ok(fetched)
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

fn wrong_type(key: &str, expected: &str) -> DiscoveryError {
    DiscoveryError::InvalidResponse(format!("champ `{key}` : {expected} attendu"))
}

/// Liste obligatoire de la réponse.
fn required_array<'a>(value: &'a Value, key: &str) -> Result<&'a [Value], DiscoveryError> {
    match value.get(key) {
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err(wrong_type(key, "une liste")),
        None => Err(DiscoveryError::InvalidResponse(format!(
            "liste de modèles absente (champ `{key}`)"
        ))),
    }
}

/// Liste facultative : absente ou nulle, elle est vide.
fn optional_array<'a>(value: &'a Value, key: &str) -> Result<&'a [Value], DiscoveryError> {
    match value.get(key) {
        Some(Value::Array(items)) => Ok(items),
        None | Some(Value::Null) => Ok(&[]),
        Some(_) => Err(wrong_type(key, "une liste")),
    }
}

/// Texte facultatif : absent, nul ou vide, il ne dit rien.
fn optional_text<'a>(value: &'a Value, key: &str) -> Result<Option<&'a str>, DiscoveryError> {
    match value.get(key) {
        Some(Value::String(text)) => Ok(Some(text.trim()).filter(|text| !text.is_empty())),
        None | Some(Value::Null) => Ok(None),
        Some(_) => Err(wrong_type(key, "un texte")),
    }
}

fn optional_bool(value: &Value, key: &str) -> Result<Option<bool>, DiscoveryError> {
    match value.get(key) {
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        None | Some(Value::Null) => Ok(None),
        Some(_) => Err(wrong_type(key, "un booléen")),
    }
}

fn non_empty(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty())
}

/// Identifiant qu'un profil accepterait et qu'un sondage peut envoyer : ni vide,
/// ni trop long, sans espace ni caractère de contrôle ; pour Gemini, qui le place
/// dans l'URL, seulement des lettres, chiffres, `-`, `_`, `.` et `:`.
fn usable_model_id(kind: ProviderKind, id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= MAX_MODEL_ID_CHARS
        && !id.chars().any(|character| character.is_control() || character.is_whitespace())
        && (kind != ProviderKind::Gemini
            || id.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':')
            }))
}

fn listed_id(kind: ProviderKind, value: Option<&Value>) -> Option<&str> {
    non_empty(value).filter(|id| usable_model_id(kind, id))
}

fn display_name(value: Option<&Value>, id: &str) -> Option<String> {
    let name = printable(non_empty(value)?, MAX_DISPLAY_NAME_CHARS);
    (!name.is_empty() && name != id).then_some(name)
}

/// Texte sûr à afficher : sans séquence d'échappement de terminal, sans caractère
/// de contrôle ni d'inversion du sens d'écriture, coupé à `max_chars`.
fn printable(text: &str, max_chars: usize) -> String {
    let mut characters = text.chars();
    let mut output = String::new();
    while let Some(character) = characters.next() {
        if character == '\u{1b}' {
            match characters.next() {
                // CSI : jusqu'à l'octet final.
                Some('[') => {
                    characters.by_ref().find(|code| ('@'..='~').contains(code));
                }
                // OSC : jusqu'à BEL ou ESC \.
                Some(']') => {
                    let mut escaped = false;
                    for code in characters.by_ref() {
                        if code == '\u{7}' || (escaped && code == '\\') {
                            break;
                        }
                        escaped = code == '\u{1b}';
                    }
                }
                _ => {}
            }
        } else if !character.is_control() && !reorders_text(character) {
            output.push(character);
        }
    }
    output.trim().chars().take(max_chars).collect::<String>().trim_end().to_owned()
}

/// Caractères invisibles qui changent l'ordre ou la jonction du texte affiché : la table
/// unique de Nemo, plus les liants, qu'un nom de modèle n'a pas à porter.
fn reorders_text(character: char) -> bool {
    nemo_redact::is_without_glyph(character)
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

/// Textes d'une liste, bornés : les entrées trop longues sont écartées plutôt
/// que coupées, pour qu'un nom tronqué ne passe jamais pour un autre.
fn bounded_strings(value: Option<&Value>, max_items: usize) -> Option<Vec<String>> {
    let items = value?.as_array()?;
    Some(
        items
            .iter()
            .take(max_items)
            .filter_map(Value::as_str)
            .filter(|text| text.chars().count() <= MAX_LIST_ITEM_CHARS)
            .map(|text| printable(text, MAX_LIST_ITEM_CHARS))
            .filter(|text| !text.is_empty())
            .collect(),
    )
}

/// Liste gardée dans le modèle (modalités).
fn stored_strings(value: Option<&Value>) -> Option<Vec<String>> {
    bounded_strings(value, MAX_STORED_STRINGS)
}

/// Liste lue seulement pour y chercher un nom (paramètres, capacités).
fn scanned_strings(value: Option<&Value>) -> Option<Vec<String>> {
    bounded_strings(value, MAX_SCANNED_STRINGS)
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

#[cfg(test)]
mod invisible_tests {
    use super::reorders_text;

    #[test]
    fn model_names_use_the_shared_invisible_table() {
        for character in [
            '\u{00ad}',
            '\u{034f}',
            '\u{115f}',
            '\u{17b4}',
            '\u{180e}',
            '\u{206a}',
            '\u{2800}',
            '\u{3164}',
            '\u{ffa0}',
            '\u{fff9}',
            '\u{e0041}',
            '\u{200e}',
            '\u{202e}',
        ] {
            assert!(reorders_text(character), "U+{:04X}", u32::from(character));
        }
        assert!(!reorders_text('a'));
    }
}
