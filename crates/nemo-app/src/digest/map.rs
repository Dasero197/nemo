//! Exécution isolée d'une unité Map du pipeline de digest.
//!
//! Ce module construit une requête à partir des seules plages référencées par
//! une unité de travail, appelle un fournisseur structuré et valide le fragment
//! retourné. La persistance et la reprise seront ajoutées dans une étape dédiée.

use std::collections::HashMap;

use nemo_llm::{
    BudgetEngine, DIGEST_FRAGMENT_PROMPT_VERSION, DigestFragment, DigestFragmentArtifact,
    DigestFragmentProcessingMetadata, LlmError, LlmProvider, ProviderProfile, StructuredRequest,
    StructuredResponse, digest_fragment_schema,
};
use serde::{Deserialize, Serialize};

use crate::service::{DigestContextChunk, DigestPreparedPacket};

use super::{DigestDetailLevel, DigestWorkUnit};

/// Requête, réponse fournisseur et fragment validé d'une unité Map.
#[derive(Debug, Clone, PartialEq)]
pub struct DigestMapExecution {
    pub request: StructuredRequest,
    /// Réponse brute du fournisseur, conservée sans modification pour l'audit.
    pub response: StructuredResponse,
    /// JSON après normalisation des preuves optionnelles, utilisé pour valider
    /// le fragment persisté sans réinterpréter la réponse brute du fournisseur.
    pub normalized_output: String,
    pub artifact: DigestFragmentArtifact,
}

#[derive(Debug, Serialize)]
struct MapPromptPayload<'a> {
    session_title: &'a str,
    detail_level: DigestDetailLevel,
    #[serde(skip_serializing_if = "Option::is_none")]
    user_instructions: Option<&'a str>,
    lexicon_terms: &'a [String],
    work_unit: MapPromptWorkUnit<'a>,
    input_chunks: Vec<MapPromptChunk>,
}

#[derive(Debug, Serialize)]
struct MapPromptWorkUnit<'a> {
    work_unit_id: &'a str,
    sequence: u32,
    estimated_content_tokens: u64,
    estimated_new_content_tokens: u64,
    estimated_overlap_tokens: u64,
    expected_fragment_id: String,
    expected_input_chunk_ids: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize)]
struct MapPromptChunk {
    chunk_id: String,
    source_id: String,
    source_kind: String,
    source_title: String,
    source_media_kind: String,
    source_format: String,
    source_revision_id: Option<String>,
    page_number: Option<u32>,
    start_ms: Option<u64>,
    end_ms: Option<u64>,
    segments: Vec<MapPromptSegment>,
}

#[derive(Debug, Deserialize, Serialize)]
struct MapPromptSegment {
    start_byte: u64,
    end_byte: u64,
    estimated_tokens: u64,
    overlap: bool,
    boundary_before: String,
    text: String,
}

#[derive(Debug, Deserialize)]
struct PersistedMapPromptPayload {
    session_title: String,
    #[serde(default)]
    user_instructions: Option<String>,
    lexicon_terms: Vec<String>,
    work_unit: PersistedMapPromptWorkUnit,
    input_chunks: Vec<MapPromptChunk>,
}

#[derive(Debug, Deserialize)]
struct PersistedMapPromptWorkUnit {
    work_unit_id: String,
    expected_fragment_id: String,
    expected_input_chunk_ids: Vec<String>,
}

/// Construit une requête structurée limitée aux extraits d'une unité Map.
///
/// Les offsets du plan sont des bornes UTF-8 en octets dans le chunk d'origine.
/// Une unité peut référencer plusieurs plages d'un même chunk ; elles restent
/// distinctes dans le prompt, tandis que `expected_input_chunk_ids` est dédupliqué
/// dans l'ordre de première apparition.
pub fn build_digest_map_request(
    packet: &DigestPreparedPacket,
    work_unit: &DigestWorkUnit,
    provider_profile: &ProviderProfile,
) -> Result<StructuredRequest, LlmError> {
    build_digest_map_request_with_detail_level(
        packet,
        work_unit,
        provider_profile,
        DigestDetailLevel::Detailed,
    )
}

pub(crate) fn build_digest_map_request_with_detail_level(
    packet: &DigestPreparedPacket,
    work_unit: &DigestWorkUnit,
    provider_profile: &ProviderProfile,
    detail_level: DigestDetailLevel,
) -> Result<StructuredRequest, LlmError> {
    let budgets = provider_profile
        .digest_token_budgets()
        .map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
    build_digest_map_request_with_output_budget_and_detail_level(
        packet,
        work_unit,
        provider_profile,
        budgets.map_output_tokens,
        detail_level,
    )
}

pub(crate) fn build_digest_map_request_with_output_budget_and_detail_level(
    packet: &DigestPreparedPacket,
    work_unit: &DigestWorkUnit,
    provider_profile: &ProviderProfile,
    max_output_tokens: u32,
    detail_level: DigestDetailLevel,
) -> Result<StructuredRequest, LlmError> {
    build_digest_map_request_with_output_budget_detail_and_instructions(
        packet,
        work_unit,
        provider_profile,
        max_output_tokens,
        detail_level,
        None,
    )
}

pub(crate) fn build_digest_map_request_with_output_budget_detail_and_instructions(
    packet: &DigestPreparedPacket,
    work_unit: &DigestWorkUnit,
    provider_profile: &ProviderProfile,
    max_output_tokens: u32,
    detail_level: DigestDetailLevel,
    user_instructions: Option<&str>,
) -> Result<StructuredRequest, LlmError> {
    provider_profile.validate().map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
    let output_capacity = provider_profile.max_supported_output_tokens.ok_or_else(|| {
        LlmError::InvalidRequest(
            "max_supported_output_tokens absent du profil fournisseur".to_owned(),
        )
    })?;
    if max_output_tokens == 0 || max_output_tokens > output_capacity {
        return Err(LlmError::InvalidRequest(format!(
            "budget Map de sortie invalide : {max_output_tokens} tokens pour une capacité fournisseur de {output_capacity}"
        )));
    }
    if packet.packet_id.trim().is_empty()
        || packet.session_title.trim().is_empty()
        || work_unit.work_unit_id.trim().is_empty()
        || work_unit.sequence == 0
        || work_unit.estimated_content_tokens == 0
        || work_unit.inputs.is_empty()
    {
        return Err(LlmError::InvalidRequest("paquet ou unité Map incomplet(e)".to_owned()));
    }

    let mut packet_chunks = HashMap::with_capacity(packet.chunks.len());
    for chunk in &packet.chunks {
        if chunk.chunk_id.trim().is_empty()
            || packet_chunks.insert(chunk.chunk_id.as_str(), chunk).is_some()
        {
            return Err(LlmError::InvalidRequest(
                "le paquet contient un identifiant de chunk vide ou dupliqué".to_owned(),
            ));
        }
    }

    let expected_input_chunk_ids = work_unit.input_chunk_ids();
    if expected_input_chunk_ids.is_empty() {
        return Err(LlmError::InvalidRequest("l'unité Map ne référence aucun chunk".to_owned()));
    }

    let mut prompt_chunks: Vec<MapPromptChunk> = Vec::new();
    for input in &work_unit.inputs {
        if input.estimated_tokens == 0 || input.start_byte >= input.end_byte {
            return Err(LlmError::InvalidRequest(
                "une plage de l'unité Map est vide ou invalide".to_owned(),
            ));
        }
        let chunk = packet_chunks.get(input.chunk_id.as_str()).ok_or_else(|| {
            LlmError::InvalidRequest(format!(
                "l'unité Map référence un chunk absent du paquet : `{}`",
                input.chunk_id
            ))
        })?;
        let start = usize::try_from(input.start_byte).map_err(|_| {
            LlmError::InvalidRequest("offset de début non représentable".to_owned())
        })?;
        let end = usize::try_from(input.end_byte)
            .map_err(|_| LlmError::InvalidRequest("offset de fin non représentable".to_owned()))?;
        let text = chunk.content.get(start..end).ok_or_else(|| {
            LlmError::InvalidRequest(format!(
                "les offsets de l'unité Map ne correspondent pas au texte UTF-8 du chunk `{}`",
                input.chunk_id
            ))
        })?;
        if text.trim().is_empty() {
            // Les anciens plans immuables peuvent contenir des plages composées
            // uniquement d'espaces, notamment après une longue séquence de
            // sauts de ligne extraite d'un PDF. Conserver l'identité du chunk
            // dans le prompt, mais ne transmettre aucun segment vide au modèle.
            if !prompt_chunks.iter().any(|existing| existing.chunk_id == input.chunk_id) {
                prompt_chunks.push(map_prompt_chunk_without_segments(chunk));
            }
            continue;
        }

        let segment = MapPromptSegment {
            start_byte: input.start_byte,
            end_byte: input.end_byte,
            estimated_tokens: input.estimated_tokens,
            overlap: input.overlap,
            boundary_before: input.boundary_before.clone(),
            text: text.to_owned(),
        };
        if let Some(existing) =
            prompt_chunks.iter_mut().find(|existing| existing.chunk_id == input.chunk_id)
        {
            existing.segments.push(segment);
        } else {
            prompt_chunks.push(map_prompt_chunk(chunk, segment));
        }
    }

    let payload = MapPromptPayload {
        session_title: &packet.session_title,
        detail_level,
        user_instructions,
        lexicon_terms: &packet.lexicon_terms,
        work_unit: MapPromptWorkUnit {
            work_unit_id: &work_unit.work_unit_id,
            sequence: work_unit.sequence,
            estimated_content_tokens: work_unit.estimated_content_tokens,
            estimated_new_content_tokens: work_unit.estimated_new_content_tokens,
            estimated_overlap_tokens: work_unit.estimated_overlap_tokens,
            expected_fragment_id: work_unit.fragment_id(),
            expected_input_chunk_ids,
        },
        input_chunks: prompt_chunks,
    };
    let user_prompt = serde_json::to_string_pretty(&payload).map_err(|error| {
        LlmError::InvalidRequest(format!(
            "sérialisation du contexte de l'unité Map impossible : {error}"
        ))
    })?;
    let request = StructuredRequest {
        model: provider_profile.model.clone(),
        prompt_version: DIGEST_FRAGMENT_PROMPT_VERSION.to_owned(),
        system_prompt: include_str!("../../../../prompts/digest-map-fragment-v4.md").to_owned(),
        user_prompt,
        response_schema: digest_fragment_schema()?,
        temperature: provider_profile.temperature,
        max_output_tokens,
    };
    request.validate()?;
    Ok(request)
}

fn map_prompt_chunk(chunk: &DigestContextChunk, segment: MapPromptSegment) -> MapPromptChunk {
    let mut prompt_chunk = map_prompt_chunk_without_segments(chunk);
    prompt_chunk.segments.push(segment);
    prompt_chunk
}

fn map_prompt_chunk_without_segments(chunk: &DigestContextChunk) -> MapPromptChunk {
    MapPromptChunk {
        chunk_id: chunk.chunk_id.clone(),
        source_id: chunk.source_id.clone(),
        source_kind: chunk.source_kind.clone(),
        source_title: chunk.source_title.clone(),
        source_media_kind: chunk.source_media_kind.clone(),
        source_format: chunk.source_format.clone(),
        source_revision_id: chunk.source_revision_id.clone(),
        page_number: chunk.page_number,
        start_ms: chunk.start_ms,
        end_ms: chunk.end_ms,
        segments: Vec::new(),
    }
}

/// Exécute une unité Map et retourne uniquement un artefact dont le fragment
/// respecte l'identité, la couverture d'entrée et les références de chunks.
///
/// `recorded_at` est fourni par l'orchestrateur appelant afin que les tests et
/// la persistance puissent contrôler explicitement l'horodatage.
pub fn execute_digest_map_unit(
    packet: &DigestPreparedPacket,
    work_unit: &DigestWorkUnit,
    provider_profile: &ProviderProfile,
    provider: &dyn LlmProvider,
    attempt: u32,
    recorded_at: &str,
) -> Result<DigestMapExecution, LlmError> {
    let budgets = provider_profile
        .digest_token_budgets()
        .map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
    execute_digest_map_unit_with_output_budget(
        packet,
        work_unit,
        provider_profile,
        provider,
        attempt,
        recorded_at,
        budgets.map_output_tokens,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DigestMapExecutionOptions<'a> {
    pub attempt: u32,
    pub recorded_at: &'a str,
    pub max_output_tokens: u32,
    pub detail_level: DigestDetailLevel,
    pub user_instructions: Option<&'a str>,
}

pub(crate) fn execute_digest_map_unit_with_output_budget(
    packet: &DigestPreparedPacket,
    work_unit: &DigestWorkUnit,
    provider_profile: &ProviderProfile,
    provider: &dyn LlmProvider,
    attempt: u32,
    recorded_at: &str,
    max_output_tokens: u32,
) -> Result<DigestMapExecution, LlmError> {
    execute_digest_map_unit_with_output_budget_and_capture(
        packet,
        work_unit,
        provider_profile,
        provider,
        DigestMapExecutionOptions {
            attempt,
            recorded_at,
            max_output_tokens,
            detail_level: DigestDetailLevel::Detailed,
            user_instructions: None,
        },
        |_| Ok(()),
        |_, _| Ok(()),
    )
}

/// Variante utilisée par l'orchestrateur pour archiver la requête avant l'appel
/// fournisseur, puis la réponse brute dès sa réception et avant validation métier.
/// Une erreur réseau, une preuve invalide ou un JSON tronqué reste ainsi auditable.
pub(crate) fn execute_digest_map_unit_with_output_budget_and_capture<F, G>(
    packet: &DigestPreparedPacket,
    work_unit: &DigestWorkUnit,
    provider_profile: &ProviderProfile,
    provider: &dyn LlmProvider,
    options: DigestMapExecutionOptions<'_>,
    capture_request: F,
    capture_response: G,
) -> Result<DigestMapExecution, LlmError>
where
    F: FnOnce(&StructuredRequest) -> Result<(), String>,
    G: FnOnce(&StructuredRequest, &StructuredResponse) -> Result<(), String>,
{
    let DigestMapExecutionOptions {
        attempt,
        recorded_at,
        max_output_tokens,
        detail_level,
        user_instructions,
    } = options;
    provider_profile.validate().map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
    if provider.id() != provider_profile.kind.as_str() {
        return Err(LlmError::InvalidRequest(
            "l'adaptateur ne correspond pas au type du profil fournisseur".to_owned(),
        ));
    }
    if !provider.capabilities().structured_json {
        return Err(LlmError::Unsupported(
            "le fournisseur ne prend pas en charge les sorties JSON structurées".to_owned(),
        ));
    }

    let request = build_digest_map_request_with_output_budget_detail_and_instructions(
        packet,
        work_unit,
        provider_profile,
        max_output_tokens,
        detail_level,
        user_instructions,
    )?;
    let (safe, accounting, budgets) =
        BudgetEngine::safe_structured_request(provider_profile, &request)
            .map_err(LlmError::InvalidRequest)?;
    if !safe {
        return Err(LlmError::InvalidRequest(format!(
            "requête Map `{}` estimée à {} tokens (borne haute), hors du budget sûr d'entrée/sortie ({}/{})",
            work_unit.work_unit_id,
            accounting.upper_bound_total_tokens,
            budgets.safe_input_tokens,
            request.max_output_tokens,
        )));
    }
    capture_request(&request).map_err(|error| {
        LlmError::Provider(format!(
            "impossible d'archiver la requête de l'unité Map `{}` : {error}",
            work_unit.work_unit_id
        ))
    })?;
    let response = provider.generate_structured(&request)?;
    capture_response(&request, &response).map_err(|error| {
        LlmError::Provider(format!(
            "impossible d'archiver la réponse brute de l'unité Map `{}` : {error}",
            work_unit.work_unit_id
        ))
    })?;
    provider.validate_response(&response, &request.model)?;

    let normalized_output =
        normalize_optional_map_evidence_excerpts(&response.output_text, packet, work_unit)
            .map_err(|error| classify_map_response_error(error, request.max_output_tokens))?;
    let expected_fragment_id = work_unit.fragment_id();
    let expected_input_chunk_ids = work_unit.input_chunk_ids();
    let fragment = DigestFragment::parse_and_validate(
        &normalized_output,
        &expected_fragment_id,
        &work_unit.work_unit_id,
        &expected_input_chunk_ids,
    )
    .map_err(|error| classify_map_response_error(error, request.max_output_tokens))?;
    validate_map_fragment_evidence(packet, work_unit, &fragment)?;
    let artifact = DigestFragmentArtifact {
        schema_version: nemo_llm::DIGEST_FRAGMENT_ARTIFACT_SCHEMA_VERSION,
        artifact_kind: "digest_fragment".to_owned(),
        fragment,
        processing_metadata: DigestFragmentProcessingMetadata {
            provider_id: response.provider_id.clone(),
            model: response.model.clone(),
            prompt_version: DIGEST_FRAGMENT_PROMPT_VERSION.to_owned(),
            attempt,
            recorded_at: recorded_at.to_owned(),
            usage: response.usage,
        },
    };
    artifact.validate()?;

    Ok(DigestMapExecution { request, response, normalized_output, artifact })
}

fn classify_map_response_error(error: LlmError, max_output_tokens: u32) -> LlmError {
    if error.is_model_outcome_issue() {
        return error;
    }
    let message = error.to_string();
    let normalized = message.to_ascii_lowercase();
    if normalized.contains("eof while parsing")
        || normalized.contains("unexpected end of input")
        || normalized.contains("unexpected end of json input")
    {
        LlmError::InvalidResponse(format!(
            "JSON de fragment Map incomplet ou tronqué (plafond demandé : {max_output_tokens} tokens). Le fournisseur peut avoir atteint max_output_tokens ; augmenter ce plafond dans les limites du modèle ou réduire la taille cible des unités Map. Détail : {message}"
        ))
    } else {
        error
    }
}

/// Retourne les plages non blanches réellement transmises pour un chunk.
/// Les segments adjacents ou chevauchants sont fusionnés ; les intervalles omis
/// restent séparés afin qu'une citation ne puisse pas franchir un trou.
fn selected_map_text_ranges<'a>(
    chunk: &'a DigestContextChunk,
    work_unit: &DigestWorkUnit,
    chunk_id: &str,
) -> Vec<&'a str> {
    let mut selected_offsets = work_unit
        .inputs
        .iter()
        .filter(|input| input.chunk_id.as_str() == chunk_id)
        .filter_map(|input| {
            let start = usize::try_from(input.start_byte).ok()?;
            let end = usize::try_from(input.end_byte).ok()?;
            let text = chunk.content.get(start..end)?;
            (!text.trim().is_empty()).then_some((start, end))
        })
        .collect::<Vec<_>>();
    selected_offsets.sort_unstable_by_key(|(start, end)| (*start, *end));

    let mut merged_offsets: Vec<(usize, usize)> = Vec::new();
    for (start, end) in selected_offsets {
        if let Some((_, previous_end)) = merged_offsets.last_mut() {
            if start <= *previous_end {
                *previous_end = (*previous_end).max(end);
                continue;
            }
        }
        merged_offsets.push((start, end));
    }

    merged_offsets.into_iter().filter_map(|(start, end)| chunk.content.get(start..end)).collect()
}

/// Retire uniquement les citations optionnelles invalides lorsqu'une preuve
/// possède déjà un localisateur source fiable (page PDF ou intervalle audio).
/// Les documents texte ne bénéficient jamais de cette tolérance : leur extrait
/// exact reste obligatoire et sera validé par le parseur puis par Map.
pub(crate) fn normalize_optional_map_evidence_excerpts(
    raw_json: &str,
    packet: &DigestPreparedPacket,
    work_unit: &DigestWorkUnit,
) -> Result<String, LlmError> {
    let allowed_input_refs = work_unit.input_chunk_ids();
    let unwrapped = nemo_llm::unwrap_model_outcome(raw_json, &allowed_input_refs)?
        .unwrap_or_else(|| raw_json.to_owned());
    let mut payload: serde_json::Value = serde_json::from_str(&unwrapped).map_err(|error| {
        LlmError::InvalidResponse(format!("JSON de fragment Map illisible : {error}"))
    })?;
    let Some(items) = payload.get_mut("items").and_then(serde_json::Value::as_array_mut) else {
        return serde_json::to_string(&payload).map_err(|error| {
            LlmError::InvalidResponse(format!("normalisation du fragment Map impossible : {error}"))
        });
    };
    let chunks = packet
        .chunks
        .iter()
        .map(|chunk| (chunk.chunk_id.as_str(), chunk))
        .collect::<HashMap<_, _>>();

    for item in items {
        let Some(evidence_items) =
            item.get_mut("evidence").and_then(serde_json::Value::as_array_mut)
        else {
            continue;
        };
        for evidence in evidence_items {
            let Some(evidence_object) = evidence.as_object_mut() else {
                continue;
            };
            let Some(chunk_id) =
                evidence_object.get("chunk_id").and_then(serde_json::Value::as_str)
            else {
                continue;
            };
            let Some(chunk) = chunks.get(chunk_id) else {
                continue;
            };
            let Some(quote) =
                evidence_object.get("quote_or_excerpt").and_then(serde_json::Value::as_str)
            else {
                continue;
            };
            let quote_is_invalid = quote.trim().is_empty()
                || quote.chars().any(|character| {
                    character.is_control() && !matches!(character, '\n' | '\r' | '\t')
                });
            let quote_is_not_from_selected_ranges =
                !selected_map_text_ranges(chunk, work_unit, chunk_id)
                    .iter()
                    .any(|range| range.contains(quote));
            let has_stable_locator =
                chunk.page_number.is_some() || (chunk.start_ms.is_some() && chunk.end_ms.is_some());
            // Pour un PDF/audio, la page ou la plage temporelle est une preuve
            // de localisation suffisante. Si le modèle paraphrase l'extrait,
            // on retire cette citation optionnelle plutôt que de rejeter toute
            // l'unité ; la référence de page/temps demeure inchangée. Les
            // documents texte restent stricts : leur citation exacte est
            // obligatoire et ne sera jamais supprimée ici.
            if (quote_is_invalid || quote_is_not_from_selected_ranges)
                && chunk.source_format != "text_file"
                && has_stable_locator
            {
                evidence_object.remove("quote_or_excerpt");
            }
        }
    }

    serde_json::to_string(&payload).map_err(|error| {
        LlmError::InvalidResponse(format!("normalisation du fragment Map impossible : {error}"))
    })
}

/// Vérifie les extraits par rapport aux seules plages réellement transmises
/// au modèle. Une preuve de document texte doit contenir une citation exacte ;
/// une page PDF ou un intervalle audio peut servir de localisateur sans citation.
pub(super) fn validate_map_fragment_evidence(
    packet: &DigestPreparedPacket,
    work_unit: &DigestWorkUnit,
    fragment: &DigestFragment,
) -> Result<(), LlmError> {
    let chunks = packet
        .chunks
        .iter()
        .map(|chunk| (chunk.chunk_id.as_str(), chunk))
        .collect::<HashMap<_, _>>();

    for item in &fragment.items {
        for evidence in &item.evidence {
            let chunk = chunks.get(evidence.chunk_id.as_str()).ok_or_else(|| {
                LlmError::InvalidResponse(format!(
                    "la preuve de `{}` référence un chunk absent du paquet : `{}`",
                    item.id, evidence.chunk_id
                ))
            })?;
            let selected_ranges =
                selected_map_text_ranges(chunk, work_unit, evidence.chunk_id.as_str());
            if selected_ranges.is_empty() {
                return Err(LlmError::InvalidResponse(format!(
                    "la preuve de `{}` référence un chunk sans texte exploitable transmis au modèle : `{}`",
                    item.id, evidence.chunk_id
                )));
            }

            match evidence.quote_or_excerpt.as_deref() {
                Some(quote) => {
                    if !selected_ranges.iter().any(|range| range.contains(quote)) {
                        return Err(LlmError::InvalidResponse(format!(
                            "l'extrait de preuve de `{}` n'est pas une citation exacte des plages transmises pour le chunk `{}`",
                            item.id, evidence.chunk_id
                        )));
                    }
                }
                None if chunk.source_format == "text_file" => {
                    return Err(LlmError::InvalidResponse(format!(
                        "la preuve texte de `{}` pour le chunk `{}` exige un extrait exact non vide",
                        item.id, evidence.chunk_id
                    )));
                }
                None if chunk.page_number.is_some()
                    || (chunk.start_ms.is_some() && chunk.end_ms.is_some()) => {}
                None => {
                    return Err(LlmError::InvalidResponse(format!(
                        "la preuve de `{}` pour le chunk `{}` doit fournir un extrait exact ou un localisateur de page/temps",
                        item.id, evidence.chunk_id
                    )));
                }
            }
        }
    }

    Ok(())
}

/// Revalide une preuve historique contre les segments réellement enregistrés
/// dans la requête Map persistée, et non contre une reconstruction du plan
/// courant. Cela permet de relire un ancien checkpoint même si les règles de
/// sélection des plages ont évolué depuis sa création. Les offsets et textes
/// de la requête restent vérifiés contre le paquet source immuable.
pub(crate) fn validate_map_fragment_evidence_against_request(
    packet: &DigestPreparedPacket,
    work_unit: &DigestWorkUnit,
    request: &StructuredRequest,
    fragment: &DigestFragment,
) -> Result<(), LlmError> {
    let payload: PersistedMapPromptPayload =
        serde_json::from_str(&request.user_prompt).map_err(|error| {
            LlmError::InvalidResponse(format!(
                "contexte Map persisté illisible pour `{}` : {error}",
                work_unit.work_unit_id
            ))
        })?;
    let expected_chunk_ids = work_unit.input_chunk_ids();
    if payload.session_title != packet.session_title
        || payload.lexicon_terms != packet.lexicon_terms
        || payload.user_instructions.as_ref().is_some_and(|instructions| {
            instructions.trim().is_empty()
                || instructions.len() > crate::MAX_DIGEST_USER_INSTRUCTIONS_BYTES
                || instructions.chars().any(|character| {
                    character.is_control() && !matches!(character, '\n' | '\r' | '\t')
                })
        })
    {
        return Err(LlmError::InvalidResponse(format!(
            "les métadonnées du paquet dans le contexte Map persisté ne correspondent plus pour `{}`",
            work_unit.work_unit_id
        )));
    }
    if payload.work_unit.work_unit_id != work_unit.work_unit_id
        || payload.work_unit.expected_fragment_id != work_unit.fragment_id()
        || payload.work_unit.expected_input_chunk_ids != expected_chunk_ids
    {
        return Err(LlmError::InvalidResponse(format!(
            "identité du contexte Map persisté incompatible avec `{}`",
            work_unit.work_unit_id
        )));
    }

    let packet_chunks = packet
        .chunks
        .iter()
        .map(|chunk| (chunk.chunk_id.as_str(), chunk))
        .collect::<HashMap<_, _>>();
    let persisted_chunk_ids =
        payload.input_chunks.iter().map(|chunk| chunk.chunk_id.as_str()).collect::<Vec<_>>();
    if persisted_chunk_ids != expected_chunk_ids.iter().map(String::as_str).collect::<Vec<_>>() {
        return Err(LlmError::InvalidResponse(format!(
            "ordre ou couverture des chunks du contexte Map persisté invalide pour `{}`",
            work_unit.work_unit_id
        )));
    }

    let mut ranges_by_chunk = HashMap::<String, Vec<(usize, usize)>>::new();
    for prompt_chunk in &payload.input_chunks {
        let chunk = packet_chunks.get(prompt_chunk.chunk_id.as_str()).ok_or_else(|| {
            LlmError::InvalidResponse(format!(
                "le contexte Map persisté référence un chunk absent : `{}`",
                prompt_chunk.chunk_id
            ))
        })?;
        let metadata_matches = prompt_chunk.source_id == chunk.source_id
            && prompt_chunk.source_kind == chunk.source_kind
            && prompt_chunk.source_title == chunk.source_title
            && prompt_chunk.source_media_kind == chunk.source_media_kind
            && prompt_chunk.source_format == chunk.source_format
            && prompt_chunk.source_revision_id == chunk.source_revision_id
            && prompt_chunk.page_number == chunk.page_number
            && prompt_chunk.start_ms == chunk.start_ms
            && prompt_chunk.end_ms == chunk.end_ms;
        if !metadata_matches {
            return Err(LlmError::InvalidResponse(format!(
                "les métadonnées source du contexte Map persisté ont changé pour `{}`",
                prompt_chunk.chunk_id
            )));
        }

        let mut ranges = Vec::with_capacity(prompt_chunk.segments.len());
        for segment in &prompt_chunk.segments {
            let start = usize::try_from(segment.start_byte).map_err(|_| {
                LlmError::InvalidResponse("offset de segment Map non représentable".to_owned())
            })?;
            let end = usize::try_from(segment.end_byte).map_err(|_| {
                LlmError::InvalidResponse("offset de segment Map non représentable".to_owned())
            })?;
            if start >= end
                || chunk.content.get(start..end) != Some(segment.text.as_str())
                || segment.estimated_tokens == 0
            {
                return Err(LlmError::InvalidResponse(format!(
                    "un segment du contexte Map persisté ne correspond plus au texte source `{}`",
                    prompt_chunk.chunk_id
                )));
            }
            ranges.push((start, end));
        }
        ranges.sort_unstable();
        let mut merged = Vec::<(usize, usize)>::new();
        for (start, end) in ranges {
            if let Some((_, previous_end)) = merged.last_mut() {
                if start <= *previous_end {
                    *previous_end = (*previous_end).max(end);
                    continue;
                }
            }
            merged.push((start, end));
        }
        ranges_by_chunk.insert(prompt_chunk.chunk_id.clone(), merged);
    }

    for item in &fragment.items {
        for evidence in &item.evidence {
            let prompt_chunk = payload
                .input_chunks
                .iter()
                .find(|chunk| chunk.chunk_id == evidence.chunk_id)
                .ok_or_else(|| {
                    LlmError::InvalidResponse(format!(
                        "la preuve de `{}` référence un chunk absent du contexte Map persisté : `{}`",
                        item.id, evidence.chunk_id
                    ))
                })?;
            let source_chunk = packet_chunks.get(evidence.chunk_id.as_str()).ok_or_else(|| {
                LlmError::InvalidResponse(format!(
                    "la preuve de `{}` référence un chunk absent du paquet : `{}`",
                    item.id, evidence.chunk_id
                ))
            })?;
            let mut selected_ranges = Vec::new();
            if let Some(ranges) = ranges_by_chunk.get(evidence.chunk_id.as_str()) {
                for (start, end) in ranges {
                    if let Some(range) = source_chunk.content.get(*start..*end) {
                        selected_ranges.push(range);
                    }
                }
            }
            if selected_ranges.is_empty() {
                return Err(LlmError::InvalidResponse(format!(
                    "la preuve de `{}` référence un chunk sans segment transmis au modèle : `{}`",
                    item.id, evidence.chunk_id
                )));
            }

            match evidence.quote_or_excerpt.as_deref() {
                Some(quote) => {
                    let invalid_quote = quote.trim().is_empty()
                        || quote.chars().any(|character| {
                            character.is_control() && !matches!(character, '\n' | '\r' | '\t')
                        });
                    if invalid_quote || !selected_ranges.iter().any(|range| range.contains(quote)) {
                        return Err(LlmError::InvalidResponse(format!(
                            "l'extrait de preuve de `{}` n'est pas une citation exacte des segments transmis dans la requête Map persistée pour le chunk `{}`",
                            item.id, evidence.chunk_id
                        )));
                    }
                }
                None if source_chunk.source_format == "text_file" => {
                    return Err(LlmError::InvalidResponse(format!(
                        "la preuve texte de `{}` pour le chunk `{}` exige un extrait exact non vide",
                        item.id, evidence.chunk_id
                    )));
                }
                None if prompt_chunk.page_number.is_some()
                    || (prompt_chunk.start_ms.is_some() && prompt_chunk.end_ms.is_some()) => {}
                None => {
                    return Err(LlmError::InvalidResponse(format!(
                        "la preuve de `{}` pour le chunk `{}` doit fournir un extrait exact ou un localisateur de page/temps",
                        item.id, evidence.chunk_id
                    )));
                }
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::{
        build_digest_map_request, build_digest_map_request_with_detail_level,
        classify_map_response_error, execute_digest_map_unit,
        normalize_optional_map_evidence_excerpts, validate_map_fragment_evidence,
        validate_map_fragment_evidence_against_request,
    };
    use crate::digest::DigestDetailLevel;
    use crate::service::{DigestContextChunk, DigestPreparedPacket};
    use crate::{DigestWorkUnit, DigestWorkUnitInput};
    use nemo_llm::{
        DigestFragment, LlmError, LlmProvider, ModelOutcomeIssue, ModelOutcomeIssueKind,
        ProviderCapabilities, ProviderKind, ProviderProfile, StructuredRequest, StructuredResponse,
        TokenUsage,
    };

    struct StaticFragmentProvider {
        output: String,
        structured_json: bool,
    }

    impl LlmProvider for StaticFragmentProvider {
        fn id(&self) -> &'static str {
            "openai-compatible"
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                structured_json: self.structured_json,
                json_schema: false,
                streaming: false,
                max_context_tokens: Some(32_768),
            }
        }

        fn generate_structured(
            &self,
            request: &StructuredRequest,
        ) -> Result<StructuredResponse, LlmError> {
            Ok(StructuredResponse {
                provider_id: self.id().to_owned(),
                provider_profile_id: None,
                model: request.model.clone(),
                output_text: self.output.clone(),
                raw_response: Some("{\"mock\":true}".to_owned()),
                usage: Some(TokenUsage {
                    input_tokens: Some(100),
                    output_tokens: Some(50),
                    total_tokens: Some(150),
                    reasoning_tokens: None,
                }),
                finish_reason: Some("stop".to_owned()),
            })
        }
    }

    fn packet() -> DigestPreparedPacket {
        DigestPreparedPacket {
            schema_version: 2,
            packet_id: "packet-map-test".to_owned(),
            session_id: "session-map-test".to_owned(),
            session_title: "Séance de test".to_owned(),
            created_at: "2026-11-20T00:00:00Z".to_owned(),
            chunks: vec![DigestContextChunk {
                chunk_id: "chunk-1".to_owned(),
                source_id: "source-1".to_owned(),
                source_kind: "course_material".to_owned(),
                source_title: "Document source".to_owned(),
                source_media_kind: "text".to_owned(),
                source_format: "text_file".to_owned(),
                source_revision_id: None,
                page_number: None,
                start_ms: None,
                end_ms: None,
                content: "Début. Texte sélectionné. Fin.".to_owned(),
            }],
            lexicon_terms: vec!["terme autorisé".to_owned()],
            omitted_materials: Vec::new(),
            status: "prepared_for_ai_generation".to_owned(),
        }
    }

    fn unit() -> DigestWorkUnit {
        let content = "Début. Texte sélectionné. Fin.";
        let start = u64::try_from(content.find("Texte sélectionné.").expect("extrait"))
            .expect("offset représentable");
        let end =
            start + u64::try_from("Texte sélectionné.".len()).expect("longueur représentable");
        let split = end - 1;
        DigestWorkUnit {
            work_unit_id: "map-000001".to_owned(),
            sequence: 1,
            estimated_content_tokens: 8,
            estimated_new_content_tokens: 8,
            estimated_overlap_tokens: 0,
            inputs: vec![
                DigestWorkUnitInput {
                    chunk_id: "chunk-1".to_owned(),
                    start_byte: start,
                    end_byte: split,
                    estimated_tokens: 6,
                    overlap: false,
                    boundary_before: "sentence".to_owned(),
                },
                DigestWorkUnitInput {
                    chunk_id: "chunk-1".to_owned(),
                    start_byte: split,
                    end_byte: end,
                    estimated_tokens: 2,
                    overlap: false,
                    boundary_before: "continuation".to_owned(),
                },
            ],
        }
    }

    fn profile() -> ProviderProfile {
        let mut profile = ProviderProfile::new(
            "test-map".to_owned(),
            ProviderKind::OpenAiCompatible,
            "test-model".to_owned(),
        );
        profile.max_context_tokens = Some(32_768);
        profile.max_supported_output_tokens = Some(4_096);
        profile
    }

    fn fragment_json() -> String {
        serde_json::json!({
            "schema_version": 2,
            "fragment_id": "fragment-map-000001",
            "work_unit_id": "map-000001",
            "input_chunk_ids": ["chunk-1"],
            "items": [{
                "id": "definition-1",
                "kind": "definition",
                "subtype": null,
                "content": "Une notion étayée par l'extrait.",
                "topic_ids": [],
                "evidence": [{
                    "chunk_id": "chunk-1",
                    "quote_or_excerpt": "Texte sélectionné."
                }],
                "latex": null,
                "explanation": null,
                "purposes": ["understand"],
                "importance": "important",
                "presentation": {"compact": null, "detailed": null},
                "origin": {
                    "type": "source_extracted",
                    "derived_from_item_ids": [],
                    "instruction_ref": null
                }
            }]
        })
        .to_string()
    }

    #[test]
    fn map_normalization_unwraps_success_and_preserves_a_typed_blocking_issue() {
        let source_packet = packet();
        let work_unit = unit();
        let success = serde_json::json!({
            "schema_version": 1,
            "outcome": "success",
            "result": {
                "schema_version": 2,
                "fragment_id": "fragment-map-000001",
                "work_unit_id": "map-000001",
                "input_chunk_ids": ["chunk-1"],
                "items": []
            },
            "issue": null
        });
        let normalized = normalize_optional_map_evidence_excerpts(
            &success.to_string(),
            &source_packet,
            &work_unit,
        )
        .expect("payload Map déballé");
        let normalized: serde_json::Value =
            serde_json::from_str(&normalized).expect("JSON normalisé");
        assert_eq!(normalized["schema_version"], 2);
        assert!(normalized.get("outcome").is_none());

        let blocked = serde_json::json!({
            "schema_version": 1,
            "outcome": "blocked",
            "result": null,
            "issue": {
                "kind": "unusable_or_incomplete_input",
                "summary": "Le fragment est incomplet.",
                "affected_input_refs": ["chunk-1"],
                "suggested_actions": ["Vérifier puis retranscrire le segment."]
            }
        });
        let error = normalize_optional_map_evidence_excerpts(
            &blocked.to_string(),
            &source_packet,
            &work_unit,
        )
        .expect_err("le blocage doit rester typé");
        assert!(error.is_model_outcome_issue());
        assert!(!error.is_retryable());
    }

    #[test]
    fn model_blocking_summary_cannot_be_reclassified_as_map_truncation() {
        let error = LlmError::ModelOutcomeIssue(ModelOutcomeIssue {
            kind: ModelOutcomeIssueKind::UnusableOrIncompleteInput,
            summary: "EOF while parsing near the useful source content.".to_owned(),
            affected_input_refs: vec!["chunk-1".to_owned()],
            suggested_actions: vec!["Vérifier la source puis réessayer.".to_owned()],
        });
        assert!(matches!(classify_map_response_error(error, 1024), LlmError::ModelOutcomeIssue(_)));
    }

    #[test]
    fn persisted_map_evidence_uses_the_exact_historical_request_segments() {
        let source_packet = packet();
        let work_unit = unit();
        let mut request =
            build_digest_map_request(&source_packet, &work_unit, &profile()).expect("requête Map");

        // Simule un ancien prompt qui transmettait tout le chunk. Le nouveau
        // plan ne sélectionne plus que "Texte sélectionné.", mais l'ancienne
        // requête prouve que le modèle avait réellement reçu aussi "Début.".
        let mut payload: serde_json::Value =
            serde_json::from_str(&request.user_prompt).expect("payload Map");
        payload["input_chunks"][0]["segments"] = serde_json::json!([{
            "start_byte": 0,
            "end_byte": source_packet.chunks[0].content.len(),
            "estimated_tokens": 10,
            "overlap": false,
            "boundary_before": "document_start",
            "text": source_packet.chunks[0].content.clone(),
        }]);
        request.user_prompt = serde_json::to_string(&payload).expect("prompt historique");

        let mut fragment: DigestFragment =
            serde_json::from_str(&fragment_json()).expect("fragment Map");
        fragment.items[0].evidence[0].quote_or_excerpt = Some("Début.".to_owned());

        assert!(validate_map_fragment_evidence(&source_packet, &work_unit, &fragment).is_err());
        assert!(
            validate_map_fragment_evidence_against_request(
                &source_packet,
                &work_unit,
                &request,
                &fragment,
            )
            .is_ok()
        );
    }

    #[test]
    fn persisted_map_evidence_rejects_prompt_segments_tampered_from_source() {
        let source_packet = packet();
        let work_unit = unit();
        let mut request =
            build_digest_map_request(&source_packet, &work_unit, &profile()).expect("requête Map");
        let mut payload: serde_json::Value =
            serde_json::from_str(&request.user_prompt).expect("payload Map");
        payload["input_chunks"][0]["segments"][0]["text"] =
            serde_json::Value::String("texte falsifié".to_owned());
        request.user_prompt = serde_json::to_string(&payload).expect("prompt modifié");
        let fragment: DigestFragment =
            serde_json::from_str(&fragment_json()).expect("fragment Map");

        let error = validate_map_fragment_evidence_against_request(
            &source_packet,
            &work_unit,
            &request,
            &fragment,
        )
        .expect_err("un prompt dont le texte diffère de la source doit être rejeté");
        assert!(error.to_string().contains("ne correspond plus au texte source"));
    }

    #[test]
    fn map_request_uses_the_budget_derived_from_profile_capacity_and_ratios() {
        let configured_profile = profile();
        let expected =
            configured_profile.digest_token_budgets().expect("budgets du profil").map_output_tokens;
        let request =
            build_digest_map_request(&packet(), &unit(), &configured_profile).expect("requête Map");
        assert_eq!(request.max_output_tokens, expected);
    }

    #[test]
    fn map_request_contains_only_selected_ranges_and_preserves_chunk_provenance() {
        let request =
            build_digest_map_request(&packet(), &unit(), &profile()).expect("requête Map");
        assert_eq!(request.prompt_version, "digest-map-fragment-v4");
        assert!(request.system_prompt.contains("expected_input_chunk_ids"));
        let payload: serde_json::Value =
            serde_json::from_str(&request.user_prompt).expect("payload JSON");
        assert_eq!(payload["input_chunks"].as_array().expect("chunks").len(), 1);
        assert_eq!(payload["input_chunks"][0]["source_id"], "source-1");
        let segments = payload["input_chunks"][0]["segments"].as_array().expect("segments");
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0]["text"], "Texte sélectionné");
        assert_eq!(segments[1]["text"], ".");
        assert!(!request.user_prompt.contains("Début."));
        assert!(!request.user_prompt.contains("Fin."));
    }

    #[test]
    fn map_request_carries_the_configured_detail_level() {
        let request = build_digest_map_request_with_detail_level(
            &packet(),
            &unit(),
            &profile(),
            DigestDetailLevel::Concise,
        )
        .expect("requête Map");
        let payload: serde_json::Value =
            serde_json::from_str(&request.user_prompt).expect("payload JSON");
        assert_eq!(payload["detail_level"], "concise");
        assert!(request.system_prompt.contains("detail_level"));
    }

    #[test]
    fn map_request_rejects_missing_chunks_and_invalid_utf8_boundaries() {
        let mut missing = unit();
        missing.inputs[0].chunk_id = "foreign-chunk".to_owned();
        assert!(build_digest_map_request(&packet(), &missing, &profile()).is_err());

        let mut invalid = unit();
        invalid.inputs[0].start_byte = 1;
        invalid.inputs[0].end_byte = 2;
        assert!(build_digest_map_request(&packet(), &invalid, &profile()).is_err());
    }

    #[test]
    fn map_request_keeps_chunk_identity_but_omits_whitespace_only_ranges() {
        let mut source_packet = packet();
        source_packet.chunks[0].content = "Texte utile.\n\n\n\n     Suite utile.".to_owned();
        let whitespace_start = u64::try_from("Texte utile.".len()).expect("offset") + 1;
        let whitespace_end = u64::try_from("Texte utile.\n\n\n\n     ".len()).expect("offset");
        let work_unit = DigestWorkUnit {
            work_unit_id: "map-000017".to_owned(),
            sequence: 17,
            estimated_content_tokens: 3,
            estimated_new_content_tokens: 3,
            estimated_overlap_tokens: 0,
            inputs: vec![DigestWorkUnitInput {
                chunk_id: "chunk-1".to_owned(),
                start_byte: whitespace_start,
                end_byte: whitespace_end,
                estimated_tokens: 1,
                overlap: false,
                boundary_before: "continuation".to_owned(),
            }],
        };

        let request = build_digest_map_request(&source_packet, &work_unit, &profile())
            .expect("les anciennes plages blanches doivent rester reprenables");
        let payload: serde_json::Value =
            serde_json::from_str(&request.user_prompt).expect("payload JSON");
        assert_eq!(
            payload["work_unit"]["expected_input_chunk_ids"],
            serde_json::json!(["chunk-1"])
        );
        assert_eq!(payload["input_chunks"].as_array().expect("chunks").len(), 1);
        assert!(payload["input_chunks"][0]["segments"].as_array().expect("segments").is_empty());
        assert!(!request.user_prompt.contains("Suite utile."));
    }

    #[test]
    fn whitespace_only_map_unit_can_return_a_valid_empty_fragment() {
        let mut source_packet = packet();
        source_packet.chunks[0].content = "Texte utile.\n\n\n\n     Suite utile.".to_owned();
        let whitespace_start = u64::try_from("Texte utile.".len()).expect("offset") + 1;
        let whitespace_end = u64::try_from("Texte utile.\n\n\n\n     ".len()).expect("offset");
        let work_unit = DigestWorkUnit {
            work_unit_id: "map-000017".to_owned(),
            sequence: 17,
            estimated_content_tokens: 3,
            estimated_new_content_tokens: 3,
            estimated_overlap_tokens: 0,
            inputs: vec![DigestWorkUnitInput {
                chunk_id: "chunk-1".to_owned(),
                start_byte: whitespace_start,
                end_byte: whitespace_end,
                estimated_tokens: 1,
                overlap: false,
                boundary_before: "continuation".to_owned(),
            }],
        };
        let provider = StaticFragmentProvider {
            output: serde_json::json!({
                "schema_version": 1,
                "fragment_id": "fragment-map-000017",
                "work_unit_id": "map-000017",
                "input_chunk_ids": ["chunk-1"],
                "items": []
            })
            .to_string(),
            structured_json: true,
        };

        let execution = execute_digest_map_unit(
            &source_packet,
            &work_unit,
            &profile(),
            &provider,
            1,
            "2026-11-20T08:00:00+01:00",
        )
        .expect("une unité blanche doit produire un fragment vide valide");
        assert!(execution.artifact.fragment.items.is_empty());
        assert_eq!(execution.artifact.fragment.input_chunk_ids, vec!["chunk-1"]);
    }

    #[test]
    fn map_execution_accepts_an_exact_multiline_excerpt_from_the_selected_range() {
        let mut source_packet = packet();
        source_packet.chunks[0].content =
            "Début.\nTexte sélectionné sur\ndeux lignes. Fin.".to_owned();
        let content = source_packet.chunks[0].content.as_str();
        let start =
            u64::try_from(content.find("Texte sélectionné sur").expect("début")).expect("offset");
        let excerpt = "Texte sélectionné sur\ndeux lignes.";
        let end = start + u64::try_from(excerpt.len()).expect("longueur");
        let work_unit = DigestWorkUnit {
            work_unit_id: "map-000001".to_owned(),
            sequence: 1,
            estimated_content_tokens: 8,
            estimated_new_content_tokens: 8,
            estimated_overlap_tokens: 0,
            inputs: vec![DigestWorkUnitInput {
                chunk_id: "chunk-1".to_owned(),
                start_byte: start,
                end_byte: end,
                estimated_tokens: 8,
                overlap: false,
                boundary_before: "paragraph".to_owned(),
            }],
        };
        let mut output: serde_json::Value =
            serde_json::from_str(&fragment_json()).expect("JSON fixture");
        output["items"][0]["evidence"][0]["quote_or_excerpt"] =
            serde_json::Value::String(excerpt.to_owned());
        let provider = StaticFragmentProvider { output: output.to_string(), structured_json: true };

        let execution = execute_digest_map_unit(
            &source_packet,
            &work_unit,
            &profile(),
            &provider,
            1,
            "2026-11-20T08:00:00+01:00",
        )
        .expect("un extrait exact avec retours à la ligne doit être accepté");
        assert_eq!(
            execution.artifact.fragment.items[0].evidence[0].quote_or_excerpt.as_deref(),
            Some(excerpt)
        );
    }

    #[test]
    fn map_execution_rejects_quotes_outside_the_ranges_sent_to_the_model() {
        let mut output: serde_json::Value =
            serde_json::from_str(&fragment_json()).expect("JSON fixture");
        output["items"][0]["evidence"][0]["quote_or_excerpt"] =
            serde_json::Value::String("Début.".to_owned());
        let provider = StaticFragmentProvider { output: output.to_string(), structured_json: true };
        let error = execute_digest_map_unit(
            &packet(),
            &unit(),
            &profile(),
            &provider,
            1,
            "2026-11-20T08:00:00+01:00",
        )
        .expect_err("une citation hors des plages transmises doit être refusée");
        assert!(error.to_string().contains("plages transmises"));
    }

    #[test]
    fn map_execution_accepts_page_locator_when_optional_excerpt_is_blank() {
        let mut source_packet = packet();
        source_packet.chunks[0].source_format = "pdf".to_owned();
        source_packet.chunks[0].page_number = Some(4);
        let mut output: serde_json::Value =
            serde_json::from_str(&fragment_json()).expect("JSON fixture");
        output["items"][0]["evidence"][0]["quote_or_excerpt"] =
            serde_json::Value::String("  \n\t ".to_owned());
        let provider = StaticFragmentProvider { output: output.to_string(), structured_json: true };
        let execution = execute_digest_map_unit(
            &source_packet,
            &unit(),
            &profile(),
            &provider,
            1,
            "2026-11-20T08:00:00+01:00",
        )
        .expect("une preuve paginée peut omettre un extrait vide");
        assert_eq!(execution.artifact.fragment.items[0].evidence[0].quote_or_excerpt, None);
    }

    #[test]
    fn map_execution_rejects_excerpts_that_cross_an_omitted_whitespace_gap() {
        let mut source_packet = packet();
        source_packet.chunks[0].content = "Texte utile.\n\nSuite utile.".to_owned();
        let first_end = u64::try_from("Texte utile.".len()).expect("offset");
        let gap_end = first_end + 2;
        let total_end = u64::try_from(source_packet.chunks[0].content.len()).expect("offset");
        let work_unit = DigestWorkUnit {
            work_unit_id: "map-000001".to_owned(),
            sequence: 1,
            estimated_content_tokens: 8,
            estimated_new_content_tokens: 8,
            estimated_overlap_tokens: 0,
            inputs: vec![
                DigestWorkUnitInput {
                    chunk_id: "chunk-1".to_owned(),
                    start_byte: 0,
                    end_byte: first_end,
                    estimated_tokens: 3,
                    overlap: false,
                    boundary_before: "paragraph".to_owned(),
                },
                DigestWorkUnitInput {
                    chunk_id: "chunk-1".to_owned(),
                    start_byte: first_end,
                    end_byte: gap_end,
                    estimated_tokens: 1,
                    overlap: false,
                    boundary_before: "separator".to_owned(),
                },
                DigestWorkUnitInput {
                    chunk_id: "chunk-1".to_owned(),
                    start_byte: gap_end,
                    end_byte: total_end,
                    estimated_tokens: 4,
                    overlap: false,
                    boundary_before: "paragraph".to_owned(),
                },
            ],
        };
        let mut output: serde_json::Value =
            serde_json::from_str(&fragment_json()).expect("JSON fixture");
        output["items"][0]["evidence"][0]["quote_or_excerpt"] =
            serde_json::Value::String("Texte utile.\n\nSuite utile.".to_owned());
        let provider = StaticFragmentProvider { output: output.to_string(), structured_json: true };

        let error = execute_digest_map_unit(
            &source_packet,
            &work_unit,
            &profile(),
            &provider,
            1,
            "2026-11-20T08:00:00+01:00",
        )
        .expect_err("une citation ne doit pas traverser un intervalle blanc omis");
        assert!(error.to_string().contains("plages transmises"));
    }

    #[test]
    fn map_execution_drops_non_exact_optional_pdf_excerpt_when_page_is_known() {
        let mut source_packet = packet();
        source_packet.chunks[0].source_format = "pdf_page".to_owned();
        source_packet.chunks[0].page_number = Some(1);
        let mut output: serde_json::Value =
            serde_json::from_str(&fragment_json()).expect("JSON fixture");
        output["items"][0]["evidence"][0]["quote_or_excerpt"] =
            serde_json::Value::String("Paraphrase produite par le modèle.".to_owned());
        let provider = StaticFragmentProvider { output: output.to_string(), structured_json: true };

        let execution = execute_digest_map_unit(
            &source_packet,
            &unit(),
            &profile(),
            &provider,
            1,
            "2026-11-20T08:00:00+01:00",
        )
        .expect("la page PDF reste une preuve fiable sans citation paraphrasée");
        let evidence = &execution.artifact.fragment.items[0].evidence[0];
        assert_eq!(evidence.quote_or_excerpt, None);
        assert_eq!(source_packet.chunks[0].page_number, Some(1));
        assert!(execution.response.output_text.contains("Paraphrase produite par le modèle."));
        assert!(!execution.normalized_output.contains("Paraphrase produite par le modèle."));
        let normalized_fragment = DigestFragment::parse_and_validate(
            &execution.normalized_output,
            &unit().fragment_id(),
            &unit().work_unit_id,
            &unit().input_chunk_ids(),
        )
        .expect("le JSON normalisé doit correspondre au fragment validé");
        assert_eq!(normalized_fragment, execution.artifact.fragment);
    }

    #[test]
    fn map_execution_rejects_non_exact_text_file_excerpt() {
        let mut output: serde_json::Value =
            serde_json::from_str(&fragment_json()).expect("JSON fixture");
        output["items"][0]["evidence"][0]["quote_or_excerpt"] =
            serde_json::Value::String("Paraphrase produite par le modèle.".to_owned());
        let provider = StaticFragmentProvider { output: output.to_string(), structured_json: true };
        let error = execute_digest_map_unit(
            &packet(),
            &unit(),
            &profile(),
            &provider,
            1,
            "2026-11-20T08:00:00+01:00",
        )
        .expect_err("un document texte exige une citation exacte");
        assert!(error.to_string().contains("pas une citation exacte"));
    }

    #[test]
    fn map_execution_rejects_evidence_for_a_whitespace_only_chunk() {
        let mut source_packet = packet();
        source_packet.chunks[0].source_format = "pdf_page".to_owned();
        source_packet.chunks[0].page_number = Some(1);
        source_packet.chunks[0].content = "   \n\t  ".to_owned();
        let start = 0;
        let end = u64::try_from(source_packet.chunks[0].content.len()).expect("offset");
        let work_unit = DigestWorkUnit {
            work_unit_id: "map-000001".to_owned(),
            sequence: 1,
            estimated_content_tokens: 1,
            estimated_new_content_tokens: 1,
            estimated_overlap_tokens: 0,
            inputs: vec![DigestWorkUnitInput {
                chunk_id: "chunk-1".to_owned(),
                start_byte: start,
                end_byte: end,
                estimated_tokens: 1,
                overlap: false,
                boundary_before: "paragraph".to_owned(),
            }],
        };
        let provider = StaticFragmentProvider { output: fragment_json(), structured_json: true };
        let error = execute_digest_map_unit(
            &source_packet,
            &work_unit,
            &profile(),
            &provider,
            1,
            "2026-11-20T08:00:00+01:00",
        )
        .expect_err("un chunk sans texte ne peut pas soutenir un élément");
        assert!(error.to_string().contains("sans texte exploitable"));
    }

    #[test]
    fn map_execution_drops_non_exact_optional_pdf_text_excerpt_when_page_is_known() {
        let mut source_packet = packet();
        source_packet.chunks[0].source_format = "pdf_text".to_owned();
        source_packet.chunks[0].page_number = Some(4);
        let mut output: serde_json::Value =
            serde_json::from_str(&fragment_json()).expect("JSON fixture");
        output["items"][0]["evidence"][0]["quote_or_excerpt"] = serde_json::Value::String(
            "extrait qui ne figure pas dans les plages transmises".to_owned(),
        );
        let provider = StaticFragmentProvider { output: output.to_string(), structured_json: true };
        let execution = execute_digest_map_unit(
            &source_packet,
            &unit(),
            &profile(),
            &provider,
            1,
            "2026-11-20T08:00:00+01:00",
        )
        .expect("la page PDF fournit un localisateur suffisant sans extrait optionnel");
        assert_eq!(execution.artifact.fragment.items[0].evidence[0].quote_or_excerpt, None);
    }

    #[test]
    fn map_execution_rejects_non_exact_text_file_excerpt_even_when_long() {
        let mut output: serde_json::Value =
            serde_json::from_str(&fragment_json()).expect("JSON fixture");
        output["items"][0]["evidence"][0]["quote_or_excerpt"] =
            serde_json::Value::String("x".repeat(512));
        let provider = StaticFragmentProvider { output: output.to_string(), structured_json: true };
        let error = execute_digest_map_unit(
            &packet(),
            &unit(),
            &profile(),
            &provider,
            1,
            "2026-11-20T08:00:00+01:00",
        )
        .expect_err("un extrait texte trop long doit rester refusé");
        assert!(error.to_string().contains("n'est pas une citation exacte"));
        assert!(error.to_string().contains("chunk-1"));
    }

    #[test]
    fn map_execution_requires_exact_excerpt_for_text_file_evidence() {
        let mut output: serde_json::Value =
            serde_json::from_str(&fragment_json()).expect("JSON fixture");
        let removed_quote = output["items"][0]["evidence"][0]
            .as_object_mut()
            .expect("objet preuve")
            .remove("quote_or_excerpt");
        assert!(removed_quote.is_some());
        let provider = StaticFragmentProvider { output: output.to_string(), structured_json: true };
        let error = execute_digest_map_unit(
            &packet(),
            &unit(),
            &profile(),
            &provider,
            1,
            "2026-11-20T08:00:00+01:00",
        )
        .expect_err("un document texte exige une citation exacte");
        assert!(error.to_string().contains("exige un extrait exact"));
    }

    #[test]
    fn map_execution_returns_a_validated_fragment_and_local_processing_metadata() {
        let provider = StaticFragmentProvider { output: fragment_json(), structured_json: true };
        let execution = execute_digest_map_unit(
            &packet(),
            &unit(),
            &profile(),
            &provider,
            1,
            "2026-11-20T08:00:00+01:00",
        )
        .expect("exécution Map");
        assert_eq!(execution.artifact.fragment.fragment_id, "fragment-map-000001");
        assert_eq!(execution.artifact.fragment.items.len(), 1);
        assert_eq!(execution.artifact.processing_metadata.provider_id, "openai-compatible");
        assert_eq!(execution.artifact.processing_metadata.attempt, 1);
        assert_eq!(
            execution.artifact.processing_metadata.usage.expect("usage").total_tokens,
            Some(150)
        );
        assert!(execution.artifact.validate().is_ok());
    }

    #[test]
    fn map_execution_rejects_a_fragment_that_claims_a_foreign_chunk() {
        let mut output: serde_json::Value =
            serde_json::from_str(&fragment_json()).expect("fragment JSON");
        output["input_chunk_ids"] = serde_json::json!(["foreign-chunk"]);
        let provider = StaticFragmentProvider { output: output.to_string(), structured_json: true };
        assert!(
            execute_digest_map_unit(
                &packet(),
                &unit(),
                &profile(),
                &provider,
                1,
                "2026-11-20T08:00:00+01:00",
            )
            .is_err()
        );
    }

    #[test]
    fn map_execution_explains_incomplete_json_as_likely_output_truncation() {
        let provider = StaticFragmentProvider {
            output: r#"{"schema_version":1,"fragment_id":"fragment-map-000001","work_unit_id":"map-000001","input_chunk_ids":["chunk-001"],"items":[{"id":"item-1","content":"texte incomplet""#.to_owned(),
            structured_json: true,
        };
        let error = execute_digest_map_unit(
            &packet(),
            &unit(),
            &profile(),
            &provider,
            1,
            "2026-11-20T08:00:00+01:00",
        )
        .expect_err("JSON tronqué");
        let message = error.to_string();
        assert!(message.contains("JSON de fragment Map incomplet ou tronqué"));
        assert!(message.contains("max_output_tokens"));
    }

    #[test]
    fn map_execution_rejects_providers_without_structured_json() {
        let provider = StaticFragmentProvider { output: fragment_json(), structured_json: false };
        assert!(matches!(
            execute_digest_map_unit(
                &packet(),
                &unit(),
                &profile(),
                &provider,
                1,
                "2026-11-20T08:00:00+01:00",
            ),
            Err(LlmError::Unsupported(_))
        ));
    }
}
