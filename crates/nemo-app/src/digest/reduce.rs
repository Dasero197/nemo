//! Consolidation hiérarchique des fragments Map.
//!
//! Chaque passe reçoit un groupe borné de fragments, conserve uniquement les
//! références de preuves héritées et produit un nouveau `DigestFragment` qui
//! peut alimenter le niveau suivant. La conversion vers le digest final reste
//! déterministe et réattache les preuves aux chunks immuables du paquet.

use std::collections::{HashMap, HashSet};

use nemo_llm::{
    BudgetEngine, DIGEST_FRAGMENT_ARTIFACT_SCHEMA_VERSION, DigestDraft, DigestEvidence,
    DigestEvidenceSource, DigestFragment, DigestFragmentArtifact, DigestFragmentProcessingMetadata,
    DigestItem, DigestReviewState, LlmError, LlmProvider, ProviderProfile, StructuredRequest,
    StructuredResponse, digest_fragment_schema,
};
use serde::{Deserialize, Serialize};

use super::DigestDetailLevel;
use crate::service::DigestPreparedPacket;

pub const DIGEST_REDUCE_PLAN_SCHEMA_VERSION: u32 = 1;
pub const DIGEST_REDUCE_LEGACY_PROMPT_VERSION: &str = "digest-reduce-fragment-v1";
pub const DIGEST_REDUCE_V2_PROMPT_VERSION: &str = "digest-reduce-fragment-v2";
pub const DIGEST_REDUCE_V3_PROMPT_VERSION: &str = "digest-reduce-fragment-v3";
pub const DIGEST_REDUCE_PROMPT_VERSION: &str = "digest-reduce-fragment-v4";
pub const DIGEST_REDUCE_TOKEN_ESTIMATOR: &str = "utf8_bytes_div_3_v1";
const MAX_REDUCE_FRAGMENTS: usize = 100_000;
const MAX_REDUCE_INPUT_CHUNKS: usize = 4_096;
const MAX_REDUCE_ITEMS: usize = 500;

#[must_use]
pub(crate) fn supports_digest_reduce_prompt_version(version: &str) -> bool {
    matches!(
        version,
        DIGEST_REDUCE_LEGACY_PROMPT_VERSION
            | DIGEST_REDUCE_V2_PROMPT_VERSION
            | DIGEST_REDUCE_V3_PROMPT_VERSION
            | DIGEST_REDUCE_PROMPT_VERSION
    )
}

/// Paramètres déterministes d'une passe Reduce.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestReduceConfiguration {
    /// Budget estimé du JSON des fragments enfants, métadonnées comprises.
    pub target_input_tokens: u32,
    /// Nombre maximal de fragments enfants transmis à une même unité Reduce.
    pub max_children: u32,
    /// Estimateur déterministe ; il s'agit d'une heuristique, pas d'un comptage BPE.
    pub token_estimator: String,
}

#[cfg(test)]
impl Default for DigestReduceConfiguration {
    fn default() -> Self {
        Self {
            target_input_tokens: 12_000,
            max_children: 4,
            token_estimator: "utf8_ratio_v1:1:3".to_owned(),
        }
    }
}

/// Référence compacte d'un fragment enfant dans une unité Reduce.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestReduceChild {
    pub fragment_id: String,
    pub work_unit_id: String,
    pub estimated_tokens: u64,
}

/// Unité de consolidation contenant plusieurs fragments d'un même niveau.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestReduceWorkUnit {
    pub work_unit_id: String,
    pub sequence: u32,
    pub level: u32,
    pub estimated_input_tokens: u64,
    pub target_input_tokens: u32,
    pub max_children: u32,
    pub children: Vec<DigestReduceChild>,
    /// Union ordonnée des chunks d'origine déclarés par les fragments enfants.
    pub input_chunk_ids: Vec<String>,
}

impl DigestReduceWorkUnit {
    #[must_use]
    pub fn fragment_id(&self) -> String {
        format!("fragment-{}", self.work_unit_id)
    }
}

/// Plan d'un niveau Reduce. Les fragments non regroupés sont transmis tels
/// quels au niveau suivant ; ils ne sont ni supprimés ni régénérés.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestReducePlan {
    pub schema_version: u32,
    pub artifact_kind: String,
    pub level: u32,
    pub configuration: DigestReduceConfiguration,
    pub input_fragment_ids: Vec<String>,
    pub units: Vec<DigestReduceWorkUnit>,
    pub passthrough_fragment_ids: Vec<String>,
}

/// Requête, réponse fournisseur et fragment validé d'une unité Reduce.
#[derive(Debug, Clone, PartialEq)]
pub struct DigestReduceExecution {
    pub request: StructuredRequest,
    /// Réponse brute du fournisseur, conservée sans modification pour l'audit.
    pub response: StructuredResponse,
    /// Sortie JSON retenue après éventuelle correction humaine locale.
    pub normalized_output: String,
    pub artifact: DigestFragmentArtifact,
}

#[derive(Debug, Serialize)]
struct ReducePromptPayload<'a> {
    session_title: &'a str,
    detail_level: DigestDetailLevel,
    #[serde(skip_serializing_if = "Option::is_none")]
    user_instructions: Option<&'a str>,
    reduce_unit: ReducePromptUnit<'a>,
    fragments: Vec<ReducePromptFragment<'a>>,
}

#[derive(Debug, Serialize)]
struct ReducePromptUnit<'a> {
    work_unit_id: &'a str,
    fragment_id: String,
    sequence: u32,
    level: u32,
    expected_input_chunk_ids: &'a [String],
}

#[derive(Debug, Serialize)]
struct ReducePromptFragment<'a> {
    fragment_id: &'a str,
    work_unit_id: &'a str,
    input_chunk_ids: &'a [String],
    items: &'a [nemo_llm::DigestFragmentItem],
}

/// Vérifie qu'une requête Reduce persistée correspond exactement au plan et
/// aux fragments enfants immuables utilisés pour sa revalidation locale.
pub(crate) fn validate_reduce_request_against_context(
    request: &StructuredRequest,
    session_title: &str,
    unit: &DigestReduceWorkUnit,
    children: &[DigestFragmentArtifact],
) -> Result<(), LlmError> {
    request.validate()?;
    let expected_response_schema = nemo_llm::digest_fragment_schema()?;
    if request.prompt_version != DIGEST_REDUCE_PROMPT_VERSION
        || request.system_prompt != include_str!("../../../../prompts/digest-reduce-fragment-v4.md")
        || request.response_schema != expected_response_schema
    {
        return Err(LlmError::InvalidRequest(
            "version ou instructions système de la requête Reduce non prise en charge".to_owned(),
        ));
    }
    validate_reduce_inputs(unit, children).map_err(LlmError::InvalidRequest)?;
    let persisted: serde_json::Value =
        serde_json::from_str(&request.user_prompt).map_err(|error| {
            LlmError::InvalidRequest(format!("contexte de requête Reduce illisible : {error}"))
        })?;
    let detail_level = persisted
        .get("detail_level")
        .and_then(serde_json::Value::as_str)
        .and_then(DigestDetailLevel::parse)
        .ok_or_else(|| {
            LlmError::InvalidRequest(
                "niveau de détail absent ou invalide dans la requête Reduce".to_owned(),
            )
        })?;
    let user_instructions = match persisted.get("user_instructions") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(value)) => Some(value.as_str()),
        Some(_) => {
            return Err(LlmError::InvalidRequest(
                "consigne persistée invalide dans la requête Reduce".to_owned(),
            ));
        }
    };
    if user_instructions.is_some_and(|instructions| {
        instructions.trim().is_empty()
            || instructions.len() > crate::MAX_DIGEST_USER_INSTRUCTIONS_BYTES
            || instructions
                .chars()
                .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    }) {
        return Err(LlmError::InvalidRequest(
            "consigne hors limites dans la requête Reduce persistée".to_owned(),
        ));
    }
    let expected = ReducePromptPayload {
        session_title,
        detail_level,
        user_instructions,
        reduce_unit: ReducePromptUnit {
            work_unit_id: &unit.work_unit_id,
            fragment_id: unit.fragment_id(),
            sequence: unit.sequence,
            level: unit.level,
            expected_input_chunk_ids: &unit.input_chunk_ids,
        },
        fragments: children
            .iter()
            .map(|artifact| ReducePromptFragment {
                fragment_id: &artifact.fragment.fragment_id,
                work_unit_id: &artifact.fragment.work_unit_id,
                input_chunk_ids: &artifact.fragment.input_chunk_ids,
                items: &artifact.fragment.items,
            })
            .collect(),
    };
    let expected = serde_json::to_value(expected).map_err(|error| {
        LlmError::InvalidRequest(format!("reconstruction du contexte Reduce impossible : {error}"))
    })?;
    if persisted != expected {
        return Err(LlmError::InvalidRequest(
            "la requête Reduce persistée ne correspond plus au plan et aux fragments enfants"
                .to_owned(),
        ));
    }
    Ok(())
}

/// Construit un niveau Reduce déterministe et borné.
///
/// Les fragments sont regroupés dans leur ordre d'entrée. Un dernier fragment
/// isolé est marqué `passthrough` pour qu'il soit conservé lors de la passe
/// suivante sans appel LLM inutile.
pub fn build_digest_reduce_plan(
    fragments: &[DigestFragmentArtifact],
    level: u32,
    configuration: DigestReduceConfiguration,
) -> Result<DigestReducePlan, String> {
    validate_reduce_configuration(&configuration)?;
    if fragments.len() > MAX_REDUCE_FRAGMENTS {
        return Err(format!("le niveau Reduce dépasse {MAX_REDUCE_FRAGMENTS} fragments"));
    }
    if level == 0 {
        return Err("le niveau Reduce doit commencer à 1".to_owned());
    }

    let mut fragment_ids = HashSet::with_capacity(fragments.len());
    let mut inputs = Vec::with_capacity(fragments.len());
    for artifact in fragments {
        artifact.validate().map_err(|error| format!("fragment enfant invalide : {error}"))?;
        let fragment = &artifact.fragment;
        if !fragment_ids.insert(fragment.fragment_id.as_str()) {
            return Err(format!(
                "identifiant de fragment enfant dupliqué : `{}`",
                fragment.fragment_id
            ));
        }
        let serialized = serde_json::to_vec(artifact)
            .map_err(|error| format!("estimation du fragment impossible : {error}"))?;
        let estimated_tokens =
            estimate_reduce_tokens(serialized.len(), &configuration.token_estimator)?;
        if estimated_tokens > u64::from(configuration.target_input_tokens) {
            return Err(format!(
                "le fragment `{}` dépasse à lui seul le budget Reduce ({estimated_tokens} tokens estimés)",
                fragment.fragment_id
            ));
        }
        inputs.push((artifact, estimated_tokens));
    }

    let mut units = Vec::new();
    let mut passthrough_fragment_ids = Vec::new();
    let mut cursor = 0_usize;
    while cursor < inputs.len() {
        let mut group = Vec::new();
        let mut estimated_input_tokens = 0_u64;
        while cursor < inputs.len()
            && group.len() < usize::try_from(configuration.max_children).unwrap_or(usize::MAX)
        {
            let (artifact, estimated_tokens) = inputs[cursor];
            let proposed = estimated_input_tokens
                .checked_add(estimated_tokens)
                .ok_or_else(|| "budget Reduce cumulé débordé".to_owned())?;
            if proposed > u64::from(configuration.target_input_tokens) && !group.is_empty() {
                break;
            }
            if proposed > u64::from(configuration.target_input_tokens) {
                return Err("un fragment ne tient pas dans le budget Reduce".to_owned());
            }
            group.push(artifact);
            estimated_input_tokens = proposed;
            cursor = cursor.saturating_add(1);
        }

        if group.len() < 2 {
            if let Some(artifact) = group.first() {
                passthrough_fragment_ids.push(artifact.fragment.fragment_id.clone());
            }
            continue;
        }

        let sequence = u32::try_from(units.len().saturating_add(1))
            .map_err(|_| "trop d'unités Reduce".to_owned())?;
        let mut children = Vec::with_capacity(group.len());
        let mut input_chunk_ids = Vec::new();
        let mut seen_chunks = HashSet::new();
        for artifact in group {
            children.push(DigestReduceChild {
                fragment_id: artifact.fragment.fragment_id.clone(),
                work_unit_id: artifact.fragment.work_unit_id.clone(),
                estimated_tokens: estimate_reduce_tokens(
                    serde_json::to_vec(artifact)
                        .map_err(|error| format!("estimation du fragment impossible : {error}"))?
                        .len(),
                    &configuration.token_estimator,
                )?,
            });
            for chunk_id in &artifact.fragment.input_chunk_ids {
                if seen_chunks.insert(chunk_id.as_str()) {
                    input_chunk_ids.push(chunk_id.clone());
                }
            }
        }
        if input_chunk_ids.is_empty() || input_chunk_ids.len() > MAX_REDUCE_INPUT_CHUNKS {
            return Err("union des chunks d'entrée Reduce vide ou trop volumineuse".to_owned());
        }
        units.push(DigestReduceWorkUnit {
            work_unit_id: format!("reduce-l{level:03}-{sequence:06}"),
            sequence,
            level,
            estimated_input_tokens,
            target_input_tokens: configuration.target_input_tokens,
            max_children: configuration.max_children,
            children,
            input_chunk_ids,
        });
    }

    Ok(DigestReducePlan {
        schema_version: DIGEST_REDUCE_PLAN_SCHEMA_VERSION,
        artifact_kind: "digest_reduce_plan".to_owned(),
        level,
        configuration,
        input_fragment_ids: fragments
            .iter()
            .map(|artifact| artifact.fragment.fragment_id.clone())
            .collect(),
        units,
        passthrough_fragment_ids,
    })
}

/// Construit un prompt Reduce à partir des seuls fragments affectés à l'unité.
pub fn build_digest_reduce_request(
    session_title: &str,
    unit: &DigestReduceWorkUnit,
    children: &[DigestFragmentArtifact],
    provider_profile: &ProviderProfile,
) -> Result<StructuredRequest, LlmError> {
    build_digest_reduce_request_with_detail_level(
        session_title,
        unit,
        children,
        provider_profile,
        DigestDetailLevel::Detailed,
    )
}

pub(crate) fn build_digest_reduce_request_with_detail_level(
    session_title: &str,
    unit: &DigestReduceWorkUnit,
    children: &[DigestFragmentArtifact],
    provider_profile: &ProviderProfile,
    detail_level: DigestDetailLevel,
) -> Result<StructuredRequest, LlmError> {
    let budgets = provider_profile
        .digest_token_budgets()
        .map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
    build_digest_reduce_request_with_output_budget_and_detail_level(
        session_title,
        unit,
        children,
        provider_profile,
        budgets.reduce_output_tokens,
        detail_level,
    )
}

pub(crate) fn build_digest_reduce_request_with_output_budget_and_detail_level(
    session_title: &str,
    unit: &DigestReduceWorkUnit,
    children: &[DigestFragmentArtifact],
    provider_profile: &ProviderProfile,
    max_output_tokens: u32,
    detail_level: DigestDetailLevel,
) -> Result<StructuredRequest, LlmError> {
    build_digest_reduce_request_with_output_budget_detail_and_instructions(
        session_title,
        unit,
        children,
        provider_profile,
        max_output_tokens,
        detail_level,
        None,
    )
}

pub(crate) fn build_digest_reduce_request_with_output_budget_detail_and_instructions(
    session_title: &str,
    unit: &DigestReduceWorkUnit,
    children: &[DigestFragmentArtifact],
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
            "budget Reduce de sortie invalide : {max_output_tokens} tokens pour une capacité fournisseur de {output_capacity}"
        )));
    }
    validate_reduce_inputs(unit, children).map_err(LlmError::InvalidRequest)?;
    if session_title.trim().is_empty()
        || session_title.chars().count() > 512
        || session_title.chars().any(char::is_control)
    {
        return Err(LlmError::InvalidRequest("titre de séance absent pour le Reduce".to_owned()));
    }

    let fragments = children
        .iter()
        .map(|artifact| ReducePromptFragment {
            fragment_id: &artifact.fragment.fragment_id,
            work_unit_id: &artifact.fragment.work_unit_id,
            input_chunk_ids: &artifact.fragment.input_chunk_ids,
            items: &artifact.fragment.items,
        })
        .collect();
    let payload = ReducePromptPayload {
        session_title,
        detail_level,
        user_instructions,
        reduce_unit: ReducePromptUnit {
            work_unit_id: &unit.work_unit_id,
            fragment_id: unit.fragment_id(),
            sequence: unit.sequence,
            level: unit.level,
            expected_input_chunk_ids: &unit.input_chunk_ids,
        },
        fragments,
    };
    let user_prompt = serde_json::to_string_pretty(&payload).map_err(|error| {
        LlmError::InvalidRequest(format!("sérialisation du contexte Reduce impossible : {error}"))
    })?;
    let request = StructuredRequest {
        model: provider_profile.model.clone(),
        prompt_version: DIGEST_REDUCE_PROMPT_VERSION.to_owned(),
        system_prompt: include_str!("../../../../prompts/digest-reduce-fragment-v4.md").to_owned(),
        user_prompt,
        response_schema: digest_fragment_schema()?,
        temperature: provider_profile.temperature,
        max_output_tokens,
    };
    request.validate()?;
    Ok(request)
}

/// Métadonnées variables d'une tentative Reduce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DigestReduceExecutionOptions<'a> {
    pub attempt: u32,
    pub recorded_at: &'a str,
    pub max_output_tokens: u32,
    pub detail_level: DigestDetailLevel,
    pub user_instructions: Option<&'a str>,
}

/// Exécute et valide une consolidation Reduce.
pub fn execute_digest_reduce_unit(
    session_title: &str,
    unit: &DigestReduceWorkUnit,
    children: &[DigestFragmentArtifact],
    provider_profile: &ProviderProfile,
    provider: &dyn LlmProvider,
    attempt: u32,
    recorded_at: &str,
) -> Result<DigestReduceExecution, LlmError> {
    let budgets = provider_profile
        .digest_token_budgets()
        .map_err(|error| LlmError::InvalidRequest(error.to_string()))?;
    execute_digest_reduce_unit_with_output_budget(
        session_title,
        unit,
        children,
        provider_profile,
        provider,
        DigestReduceExecutionOptions {
            attempt,
            recorded_at,
            max_output_tokens: budgets.reduce_output_tokens,
            detail_level: DigestDetailLevel::Detailed,
            user_instructions: None,
        },
    )
}

pub(crate) fn execute_digest_reduce_unit_with_output_budget(
    session_title: &str,
    unit: &DigestReduceWorkUnit,
    children: &[DigestFragmentArtifact],
    provider_profile: &ProviderProfile,
    provider: &dyn LlmProvider,
    options: DigestReduceExecutionOptions<'_>,
) -> Result<DigestReduceExecution, LlmError> {
    execute_digest_reduce_unit_with_output_budget_and_capture(
        session_title,
        unit,
        children,
        provider_profile,
        provider,
        options,
        (|_| Ok(()), |_, _| Ok(())),
    )
}

/// Variante orchestrateur qui archive la requête avant l'appel fournisseur,
/// puis la réponse brute avant validation du fragment.
pub(crate) fn execute_digest_reduce_unit_with_output_budget_and_capture<F, G>(
    session_title: &str,
    unit: &DigestReduceWorkUnit,
    children: &[DigestFragmentArtifact],
    provider_profile: &ProviderProfile,
    provider: &dyn LlmProvider,
    options: DigestReduceExecutionOptions<'_>,
    capture: (F, G),
) -> Result<DigestReduceExecution, LlmError>
where
    F: FnOnce(&StructuredRequest) -> Result<(), String>,
    G: FnOnce(&StructuredRequest, &StructuredResponse) -> Result<(), String>,
{
    let (capture_request, capture_response) = capture;
    let DigestReduceExecutionOptions {
        attempt,
        recorded_at,
        max_output_tokens,
        detail_level,
        user_instructions,
    } = options;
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
    let request = build_digest_reduce_request_with_output_budget_detail_and_instructions(
        session_title,
        unit,
        children,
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
            "requête Reduce `{}` estimée à {} tokens (borne haute), hors du budget sûr d'entrée/sortie ({}/{})",
            unit.work_unit_id,
            accounting.upper_bound_total_tokens,
            budgets.safe_input_tokens,
            request.max_output_tokens,
        )));
    }
    capture_request(&request).map_err(|error| {
        LlmError::Provider(format!(
            "impossible d'archiver la requête de l'unité Reduce `{}` : {error}",
            unit.work_unit_id
        ))
    })?;
    let response = provider.generate_structured(&request)?;
    capture_response(&request, &response).map_err(|error| {
        LlmError::Provider(format!(
            "impossible d'archiver la réponse brute de l'unité Reduce `{}` : {error}",
            unit.work_unit_id
        ))
    })?;
    provider.validate_response(&response, &request.model)?;

    let fragment = DigestFragment::parse_and_validate(
        &response.output_text,
        &unit.fragment_id(),
        &unit.work_unit_id,
        &unit.input_chunk_ids,
    )
    .map_err(|error| classify_reduce_response_error(error, request.max_output_tokens))?;
    validate_reduced_fragment(&fragment, children)?;
    let artifact = DigestFragmentArtifact {
        schema_version: DIGEST_FRAGMENT_ARTIFACT_SCHEMA_VERSION,
        artifact_kind: "digest_fragment".to_owned(),
        fragment,
        processing_metadata: DigestFragmentProcessingMetadata {
            provider_id: response.provider_id.clone(),
            model: response.model.clone(),
            prompt_version: DIGEST_REDUCE_PROMPT_VERSION.to_owned(),
            attempt,
            recorded_at: recorded_at.to_owned(),
            usage: response.usage,
        },
    };
    artifact.validate()?;
    let normalized_output = response.output_text.clone();
    Ok(DigestReduceExecution { request, response, normalized_output, artifact })
}

/// Identifie les réponses Reduce probablement tronquées par le plafond de sortie.
fn classify_reduce_response_error(error: LlmError, max_output_tokens: u32) -> LlmError {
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
            "JSON de fragment Reduce incomplet ou tronqué (plafond demandé : {max_output_tokens} tokens). Le fournisseur peut avoir atteint max_output_tokens ; augmenter ce plafond dans les limites du modèle, ou réduire la taille des groupes Reduce. Détail : {message}"
        ))
    } else {
        error
    }
}

/// Convertit la frontière de fragments finale vers le contrat Digest v2.
///
/// Les identifiants globaux sont attribués localement, les éléments restent en
/// attente de revue et les preuves sont résolues exclusivement depuis le paquet.
pub fn finalize_digest_fragments(
    packet: &DigestPreparedPacket,
    fragments: &[DigestFragmentArtifact],
    evidence_sources: &[DigestEvidenceSource],
) -> Result<DigestDraft, String> {
    let mut packet_chunks = HashMap::with_capacity(packet.chunks.len());
    for chunk in &packet.chunks {
        if chunk.chunk_id.trim().is_empty()
            || packet_chunks.insert(chunk.chunk_id.as_str(), chunk).is_some()
        {
            return Err(
                "le paquet contient des identifiants de chunks vides ou dupliqués".to_owned()
            );
        }
    }

    let mut fragment_ids = HashSet::with_capacity(fragments.len());
    let mut item_count = 0_usize;
    for artifact in fragments {
        artifact.validate().map_err(|error| format!("fragment final invalide : {error}"))?;
        if !fragment_ids.insert(artifact.fragment.fragment_id.as_str()) {
            return Err(format!("fragment final dupliqué : `{}`", artifact.fragment.fragment_id));
        }
        item_count = item_count
            .checked_add(artifact.fragment.items.len())
            .ok_or_else(|| "nombre d'éléments final débordé".to_owned())?;
        if item_count > MAX_REDUCE_ITEMS {
            return Err(format!(
                "le digest final dépasse la limite de {MAX_REDUCE_ITEMS} éléments"
            ));
        }
        for chunk_id in &artifact.fragment.input_chunk_ids {
            if !packet_chunks.contains_key(chunk_id.as_str()) {
                return Err(format!(
                    "le fragment final référence un chunk absent du paquet : `{chunk_id}`"
                ));
            }
        }
    }
    if item_count == 0 {
        return Err("aucun élément pédagogique n'a été extrait des fragments".to_owned());
    }

    let mut items = Vec::with_capacity(item_count);
    for artifact in fragments {
        for source_item in &artifact.fragment.items {
            let mut evidence = Vec::with_capacity(source_item.evidence.len());
            let mut seen_evidence = HashSet::with_capacity(source_item.evidence.len());
            for source_evidence in &source_item.evidence {
                if !artifact
                    .fragment
                    .input_chunk_ids
                    .iter()
                    .any(|chunk_id| chunk_id == &source_evidence.chunk_id)
                {
                    return Err(format!(
                        "preuve hors fragment `{}` dans l'élément `{}`",
                        artifact.fragment.fragment_id, source_item.id
                    ));
                }
                let chunk =
                    packet_chunks.get(source_evidence.chunk_id.as_str()).ok_or_else(|| {
                        format!("chunk de preuve absent du paquet : `{}`", source_evidence.chunk_id)
                    })?;
                let quote = source_evidence.quote_or_excerpt.as_deref();
                if quote.is_some_and(|value| !chunk.content.contains(value)) {
                    return Err(format!(
                        "l'extrait de preuve de `{}` n'existe pas dans le chunk `{}`",
                        source_item.id, chunk.chunk_id
                    ));
                }
                if chunk.source_format == "text_file"
                    && quote.is_none_or(|value| value.trim().is_empty())
                {
                    return Err(format!(
                        "la preuve texte de `{}` doit conserver un extrait exact",
                        source_item.id
                    ));
                }
                let resolved = DigestEvidence {
                    resource_id: chunk.source_id.clone(),
                    session_id: Some(packet.session_id.clone()),
                    page_number: chunk.page_number,
                    start_ms: chunk.start_ms,
                    end_ms: chunk.end_ms,
                    quote_or_excerpt: source_evidence.quote_or_excerpt.clone(),
                };
                let key = (
                    resolved.resource_id.clone(),
                    resolved.session_id.clone(),
                    resolved.page_number,
                    resolved.start_ms,
                    resolved.end_ms,
                    resolved.quote_or_excerpt.clone(),
                );
                if seen_evidence.insert(key) {
                    evidence.push(resolved);
                }
            }
            if evidence.is_empty() {
                return Err(format!(
                    "l'élément `{}` ne possède aucune preuve finale",
                    source_item.id
                ));
            }
            let item_sequence = items.len().saturating_add(1);
            items.push(DigestItem {
                id: format!("digest-item-{item_sequence:06}"),
                kind: source_item.kind,
                subtype: source_item.subtype.clone(),
                content: source_item.content.clone(),
                review_state: DigestReviewState::NeedsReview,
                topic_ids: source_item.topic_ids.clone(),
                evidence,
                latex: source_item.latex.clone(),
                explanation: source_item.explanation.clone(),
                purposes: source_item.purposes.clone(),
                importance: source_item.importance,
                presentation: source_item.presentation.clone(),
                origin: source_item.origin.clone(),
            });
        }
    }

    let draft = DigestDraft { schema_version: nemo_llm::DIGEST_SCHEMA_VERSION, items };
    draft.validate(evidence_sources).map_err(|error| format!("digest final invalide : {error}"))?;
    Ok(draft)
}

/// Schéma JSON versionné d'un plan Reduce inspectable et persistable.
pub fn digest_reduce_plan_schema() -> Result<serde_json::Value, String> {
    serde_json::from_str(include_str!("../../../../schemas/digest-reduce-plan.schema.json"))
        .map_err(|error| format!("schéma de plan Reduce embarqué invalide : {error}"))
}

fn validate_reduce_configuration(configuration: &DigestReduceConfiguration) -> Result<(), String> {
    if configuration.target_input_tokens == 0
        || configuration.max_children < 2
        || super::planner::token_estimator_ratio(&configuration.token_estimator).is_none()
    {
        return Err("configuration Reduce invalide".to_owned());
    }
    Ok(())
}

fn estimate_reduce_tokens(serialized_bytes: usize, estimator: &str) -> Result<u64, String> {
    Ok(super::planner::estimate_tokens_for_bytes(serialized_bytes, estimator)?.max(1))
}

fn validate_reduce_inputs(
    unit: &DigestReduceWorkUnit,
    children: &[DigestFragmentArtifact],
) -> Result<(), String> {
    if unit.work_unit_id.trim().is_empty()
        || unit.work_unit_id.chars().count() > 128
        || unit.sequence == 0
        || unit.level == 0
        || unit.children.len() < 2
        || unit.max_children < 2
        || children.len() != unit.children.len()
        || unit.input_chunk_ids.is_empty()
        || unit.input_chunk_ids.len() > MAX_REDUCE_INPUT_CHUNKS
        || unit.target_input_tokens == 0
        || unit.estimated_input_tokens > u64::from(unit.target_input_tokens)
    {
        return Err("unité Reduce incomplète ou hors limites".to_owned());
    }
    let mut expected_chunks = Vec::new();
    let mut seen_chunks = HashSet::new();
    let mut seen_fragments = HashSet::new();
    let mut estimated_tokens = 0_u64;
    for (reference, artifact) in unit.children.iter().zip(children) {
        artifact.validate().map_err(|error| format!("fragment enfant invalide : {error}"))?;
        if reference.fragment_id != artifact.fragment.fragment_id
            || reference.work_unit_id != artifact.fragment.work_unit_id
            || reference.fragment_id.trim().is_empty()
            || reference.estimated_tokens == 0
            || !seen_fragments.insert(reference.fragment_id.as_str())
        {
            return Err(
                "les fragments fournis ne correspondent pas aux enfants planifiés".to_owned()
            );
        }
        estimated_tokens = estimated_tokens
            .checked_add(reference.estimated_tokens)
            .ok_or_else(|| "budget Reduce débordé".to_owned())?;
        for chunk_id in &artifact.fragment.input_chunk_ids {
            if seen_chunks.insert(chunk_id.as_str()) {
                expected_chunks.push(chunk_id.clone());
            }
        }
    }
    if unit.work_unit_id != format!("reduce-l{:03}-{:06}", unit.level, unit.sequence)
        || expected_chunks != unit.input_chunk_ids
        || estimated_tokens != unit.estimated_input_tokens
    {
        return Err("identité, union des preuves ou budget différent du plan Reduce".to_owned());
    }
    Ok(())
}

pub(crate) fn validate_reduced_fragment(
    fragment: &DigestFragment,
    children: &[DigestFragmentArtifact],
) -> Result<(), LlmError> {
    let mut allowed_evidence = HashSet::new();
    let mut allowed_topics = HashSet::new();
    for artifact in children {
        for item in &artifact.fragment.items {
            allowed_topics.extend(item.topic_ids.iter().map(String::as_str));
            for evidence in &item.evidence {
                allowed_evidence
                    .insert((evidence.chunk_id.as_str(), evidence.quote_or_excerpt.as_deref()));
            }
        }
    }
    for item in &fragment.items {
        if item.topic_ids.iter().any(|topic_id| !allowed_topics.contains(topic_id.as_str())) {
            return Err(LlmError::InvalidDigest(format!(
                "Reduce a introduit un topic non présent dans les fragments enfants pour `{}`",
                item.id
            )));
        }
        if item.evidence.iter().any(|evidence| {
            !allowed_evidence
                .contains(&(evidence.chunk_id.as_str(), evidence.quote_or_excerpt.as_deref()))
        }) {
            return Err(LlmError::InvalidDigest(format!(
                "Reduce a introduit ou modifié une preuve pour `{}`",
                item.id
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::{
        DigestReduceConfiguration, build_digest_reduce_plan, build_digest_reduce_request,
        build_digest_reduce_request_with_detail_level, classify_reduce_response_error,
        digest_reduce_plan_schema, execute_digest_reduce_unit, finalize_digest_fragments,
    };
    use crate::digest::DigestDetailLevel;
    use crate::service::{DigestContextChunk, DigestPreparedPacket};
    use nemo_llm::{
        DigestEvidenceSource, DigestFragment, DigestFragmentArtifact, DigestFragmentEvidence,
        DigestFragmentItem, DigestFragmentProcessingMetadata, DigestImportance, DigestItemKind,
        DigestItemPresentation, DigestPurpose, DigestTimeRange, LlmError, LlmProvider,
        ModelOutcomeIssue, ModelOutcomeIssueKind, ProviderCapabilities, ProviderKind,
        ProviderProfile, StructuredRequest, StructuredResponse, TokenUsage,
    };

    struct StaticReduceProvider {
        output: String,
    }

    impl LlmProvider for StaticReduceProvider {
        fn id(&self) -> &'static str {
            "openai-compatible"
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                structured_json: true,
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
                raw_response: None,
                usage: Some(TokenUsage {
                    input_tokens: Some(100),
                    output_tokens: Some(40),
                    total_tokens: Some(140),
                    reasoning_tokens: None,
                }),
                finish_reason: Some("stop".to_owned()),
            })
        }
    }

    fn item(id: &str, chunk_id: &str, quote: &str) -> DigestFragmentItem {
        DigestFragmentItem {
            id: id.to_owned(),
            kind: DigestItemKind::Definition,
            subtype: None,
            content: "Une définition du concept partagé".to_owned(),
            topic_ids: Vec::new(),
            evidence: vec![DigestFragmentEvidence {
                chunk_id: chunk_id.to_owned(),
                quote_or_excerpt: Some(quote.to_owned()),
            }],
            latex: None,
            explanation: None,
            purposes: vec![DigestPurpose::Understand],
            importance: Some(DigestImportance::Important),
            presentation: Some(DigestItemPresentation {
                compact: Some("Définition".to_owned()),
                detailed: None,
            }),
            origin: Some(nemo_llm::DigestItemOrigin {
                origin_type: nemo_llm::DigestOriginType::SourceExtracted,
                derived_from_item_ids: Vec::new(),
                instruction_ref: None,
            }),
        }
    }

    fn artifact(
        id: &str,
        work_unit_id: &str,
        chunk_id: &str,
        content: &str,
    ) -> DigestFragmentArtifact {
        DigestFragmentArtifact {
            schema_version: 1,
            artifact_kind: "digest_fragment".to_owned(),
            fragment: DigestFragment {
                schema_version: 1,
                fragment_id: id.to_owned(),
                work_unit_id: work_unit_id.to_owned(),
                input_chunk_ids: vec![chunk_id.to_owned()],
                items: vec![item(&format!("{work_unit_id}-item"), chunk_id, content)],
            },
            processing_metadata: DigestFragmentProcessingMetadata {
                provider_id: "openai-compatible".to_owned(),
                model: "test-model".to_owned(),
                prompt_version: "digest-map-fragment-v2".to_owned(),
                attempt: 1,
                recorded_at: "2026-11-20T08:00:00Z".to_owned(),
                usage: None,
            },
        }
    }

    fn profile() -> ProviderProfile {
        let mut profile = ProviderProfile::new(
            "reduce-test".to_owned(),
            ProviderKind::OpenAiCompatible,
            "test-model".to_owned(),
        );
        profile.max_context_tokens = Some(32_768);
        profile.max_supported_output_tokens = Some(4_096);
        profile
    }

    fn packet() -> DigestPreparedPacket {
        DigestPreparedPacket {
            schema_version: 2,
            packet_id: "packet-reduce-test".to_owned(),
            session_id: "session-reduce-test".to_owned(),
            session_title: "Séance de consolidation".to_owned(),
            created_at: "2026-11-20T08:00:00Z".to_owned(),
            chunks: vec![
                DigestContextChunk {
                    chunk_id: "chunk-a".to_owned(),
                    source_id: "source-text".to_owned(),
                    source_kind: "course_material".to_owned(),
                    source_title: "Notes".to_owned(),
                    source_media_kind: "text".to_owned(),
                    source_format: "text_file".to_owned(),
                    source_revision_id: None,
                    page_number: None,
                    start_ms: None,
                    end_ms: None,
                    content: "Un extrait exact de définition.".to_owned(),
                },
                DigestContextChunk {
                    chunk_id: "chunk-b".to_owned(),
                    source_id: "source-pdf".to_owned(),
                    source_kind: "course_material".to_owned(),
                    source_title: "Cours PDF".to_owned(),
                    source_media_kind: "pdf".to_owned(),
                    source_format: "pdf_page".to_owned(),
                    source_revision_id: None,
                    page_number: Some(4),
                    start_ms: None,
                    end_ms: None,
                    content: "Le même concept est développé dans le cours.".to_owned(),
                },
                DigestContextChunk {
                    chunk_id: "chunk-c".to_owned(),
                    source_id: "source-audio".to_owned(),
                    source_kind: "course_material".to_owned(),
                    source_title: "Transcription approuvée".to_owned(),
                    source_media_kind: "audio".to_owned(),
                    source_format: "approved_transcript".to_owned(),
                    source_revision_id: Some("revision-1".to_owned()),
                    page_number: None,
                    start_ms: Some(4_000),
                    end_ms: Some(7_000),
                    content: "Segment audio exact.".to_owned(),
                },
            ],
            lexicon_terms: Vec::new(),
            omitted_materials: Vec::new(),
            status: "prepared_for_ai_generation".to_owned(),
        }
    }

    fn output_json(
        unit: &super::DigestReduceWorkUnit,
        evidence_chunk: &str,
        quote: &str,
        topic: Option<&str>,
    ) -> String {
        serde_json::json!({
            "schema_version": 2,
            "fragment_id": unit.fragment_id(),
            "work_unit_id": unit.work_unit_id,
            "input_chunk_ids": unit.input_chunk_ids,
            "items": [{
                "id": "canonical-definition",
                "kind": "definition",
                "subtype": null,
                "content": "Définition consolidée sans perte de sens.",
                "topic_ids": topic.map_or_else(Vec::<String>::new, |value| vec![value.to_owned()]),
                "evidence": [{"chunk_id": evidence_chunk, "quote_or_excerpt": quote}],
                "latex": null,
                "explanation": null,
                "purposes": ["understand"],
                "importance": "important",
                "presentation": {"compact": "Définition", "detailed": null},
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
    fn reduce_plan_schema_is_a_valid_json_object() {
        assert!(digest_reduce_plan_schema().is_ok_and(|schema| schema.is_object()));
    }

    #[test]
    fn reduce_plan_is_deterministic_and_preserves_unmerged_fragments() {
        let fragments = vec![
            artifact("fragment-map-1", "map-1", "chunk-a", "Un extrait exact de définition."),
            artifact(
                "fragment-map-2",
                "map-2",
                "chunk-b",
                "Le même concept est développé dans le cours.",
            ),
            artifact("fragment-map-3", "map-3", "chunk-a", "Un extrait exact de définition."),
        ];
        let first = build_digest_reduce_plan(
            &fragments,
            1,
            DigestReduceConfiguration {
                target_input_tokens: 100_000,
                max_children: 2,
                ..DigestReduceConfiguration::default()
            },
        )
        .expect("plan Reduce");
        let second = build_digest_reduce_plan(
            &fragments,
            1,
            DigestReduceConfiguration {
                target_input_tokens: 100_000,
                max_children: 2,
                ..DigestReduceConfiguration::default()
            },
        )
        .expect("plan Reduce identique");
        assert_eq!(first, second);
        assert_eq!(first.units.len(), 1);
        assert_eq!(first.units[0].children.len(), 2);
        assert_eq!(first.units[0].input_chunk_ids, vec!["chunk-a", "chunk-b"]);
        assert_eq!(first.passthrough_fragment_ids, vec!["fragment-map-3"]);
    }

    #[test]
    fn reduce_plan_rejects_duplicate_fragment_ids_and_invalid_configuration() {
        let duplicated = vec![
            artifact("fragment-same", "map-1", "chunk-a", "Un extrait exact de définition."),
            artifact(
                "fragment-same",
                "map-2",
                "chunk-b",
                "Le même concept est développé dans le cours.",
            ),
        ];
        assert!(
            build_digest_reduce_plan(&duplicated, 1, DigestReduceConfiguration::default()).is_err()
        );
        let invalid =
            DigestReduceConfiguration { max_children: 1, ..DigestReduceConfiguration::default() };
        assert!(build_digest_reduce_plan(&[], 1, invalid).is_err());
    }

    #[test]
    fn reduce_request_rejects_a_tampered_child_token_budget() {
        let children = vec![
            artifact("fragment-map-1", "map-1", "chunk-a", "Un extrait exact de définition."),
            artifact(
                "fragment-map-2",
                "map-2",
                "chunk-b",
                "Le même concept est développé dans le cours.",
            ),
        ];
        let plan = build_digest_reduce_plan(
            &children,
            1,
            DigestReduceConfiguration {
                target_input_tokens: 100_000,
                ..DigestReduceConfiguration::default()
            },
        )
        .expect("plan Reduce");
        let mut unit = plan.units[0].clone();
        unit.children[0].estimated_tokens = 1;
        assert!(
            build_digest_reduce_request("Séance de consolidation", &unit, &children, &profile())
                .is_err()
        );
    }

    #[test]
    fn reduce_request_contains_only_children_selected_by_the_plan() {
        let children = vec![
            artifact("fragment-map-1", "map-1", "chunk-a", "Un extrait exact de définition."),
            artifact(
                "fragment-map-2",
                "map-2",
                "chunk-b",
                "Le même concept est développé dans le cours.",
            ),
        ];
        let plan = build_digest_reduce_plan(
            &children,
            1,
            DigestReduceConfiguration {
                target_input_tokens: 100_000,
                ..DigestReduceConfiguration::default()
            },
        )
        .expect("plan Reduce");
        let request = build_digest_reduce_request(
            "Séance de consolidation",
            &plan.units[0],
            &children,
            &profile(),
        )
        .expect("requête Reduce");
        assert_eq!(request.prompt_version, "digest-reduce-fragment-v4");
        assert!(request.user_prompt.contains("fragment-map-1"));
        assert!(request.user_prompt.contains("fragment-map-2"));
        assert!(request.user_prompt.contains("chunk-a"));
        assert!(request.user_prompt.contains("chunk-b"));
    }

    #[test]
    fn reduce_request_carries_the_configured_detail_level() {
        let children = vec![
            artifact("fragment-map-1", "map-1", "chunk-a", "Une définition documentée."),
            artifact("fragment-map-2", "map-2", "chunk-b", "Un exemple documenté."),
        ];
        let plan = build_digest_reduce_plan(
            &children,
            1,
            DigestReduceConfiguration {
                target_input_tokens: 100_000,
                ..DigestReduceConfiguration::default()
            },
        )
        .expect("plan Reduce");
        let request = build_digest_reduce_request_with_detail_level(
            "Séance de consolidation",
            &plan.units[0],
            &children,
            &profile(),
            DigestDetailLevel::Standard,
        )
        .expect("requête Reduce");
        let payload: serde_json::Value =
            serde_json::from_str(&request.user_prompt).expect("payload JSON");
        assert_eq!(payload["detail_level"], "standard");
        assert!(request.system_prompt.contains("detail_level"));
    }

    #[test]
    fn reduce_execution_returns_a_validated_fragment_with_inherited_evidence() {
        let children = vec![
            artifact("fragment-map-1", "map-1", "chunk-a", "Un extrait exact de définition."),
            artifact(
                "fragment-map-2",
                "map-2",
                "chunk-b",
                "Le même concept est développé dans le cours.",
            ),
        ];
        let plan = build_digest_reduce_plan(
            &children,
            1,
            DigestReduceConfiguration {
                target_input_tokens: 100_000,
                ..DigestReduceConfiguration::default()
            },
        )
        .expect("plan Reduce");
        let unit = &plan.units[0];
        let provider = StaticReduceProvider {
            output: output_json(unit, "chunk-a", "Un extrait exact de définition.", None),
        };
        let execution = execute_digest_reduce_unit(
            "Séance de consolidation",
            unit,
            &children,
            &profile(),
            &provider,
            1,
            "2026-11-20T08:30:00Z",
        )
        .expect("exécution Reduce");
        assert_eq!(execution.artifact.fragment.input_chunk_ids, vec!["chunk-a", "chunk-b"]);
        assert_eq!(execution.artifact.fragment.items.len(), 1);
        assert_eq!(
            execution.artifact.processing_metadata.prompt_version,
            "digest-reduce-fragment-v4"
        );
    }

    #[test]
    fn reduce_execution_explains_incomplete_json_as_likely_output_truncation() {
        let children = vec![
            artifact("fragment-map-1", "map-1", "chunk-a", "Un extrait exact de définition."),
            artifact(
                "fragment-map-2",
                "map-2",
                "chunk-b",
                "Le même concept est développé dans le cours.",
            ),
        ];
        let plan = build_digest_reduce_plan(
            &children,
            1,
            DigestReduceConfiguration {
                target_input_tokens: 100_000,
                ..DigestReduceConfiguration::default()
            },
        )
        .expect("plan Reduce");
        let unit = &plan.units[0];
        let provider = StaticReduceProvider {
            output: r#"{"schema_version":1,"fragment_id":"fragment-reduce-l001-000001","work_unit_id":"reduce-l001-000001","items":[{"content":"texte incomplet""#.to_owned(),
        };
        let error = execute_digest_reduce_unit(
            "Séance de consolidation",
            unit,
            &children,
            &profile(),
            &provider,
            1,
            "2026-11-20T08:30:00Z",
        )
        .expect_err("JSON Reduce tronqué");
        let message = error.to_string();
        assert!(message.contains("JSON de fragment Reduce incomplet ou tronqué"));
        assert!(message.contains("max_output_tokens"));
    }

    #[test]
    fn model_blocking_summary_cannot_be_reclassified_as_reduce_truncation() {
        let error = LlmError::ModelOutcomeIssue(ModelOutcomeIssue {
            kind: ModelOutcomeIssueKind::UnusableOrIncompleteInput,
            summary: "EOF while parsing near the useful source content.".to_owned(),
            affected_input_refs: vec!["chunk-a".to_owned()],
            suggested_actions: vec!["Vérifier la source puis réessayer.".to_owned()],
        });
        assert!(matches!(
            classify_reduce_response_error(error, 1024),
            LlmError::ModelOutcomeIssue(_)
        ));
    }

    #[test]
    fn reduce_execution_rejects_invented_or_modified_evidence() {
        let children = vec![
            artifact("fragment-map-1", "map-1", "chunk-a", "Un extrait exact de définition."),
            artifact(
                "fragment-map-2",
                "map-2",
                "chunk-b",
                "Le même concept est développé dans le cours.",
            ),
        ];
        let plan = build_digest_reduce_plan(
            &children,
            1,
            DigestReduceConfiguration {
                target_input_tokens: 100_000,
                ..DigestReduceConfiguration::default()
            },
        )
        .expect("plan Reduce");
        let unit = &plan.units[0];
        let provider = StaticReduceProvider {
            output: output_json(unit, "chunk-a", "citation inventée", None),
        };
        assert!(
            execute_digest_reduce_unit(
                "Séance de consolidation",
                unit,
                &children,
                &profile(),
                &provider,
                1,
                "2026-11-20T08:30:00Z",
            )
            .is_err()
        );
    }

    #[test]
    fn reduce_execution_rejects_topics_not_present_in_child_fragments() {
        let children = vec![
            artifact("fragment-map-1", "map-1", "chunk-a", "Un extrait exact de définition."),
            artifact(
                "fragment-map-2",
                "map-2",
                "chunk-b",
                "Le même concept est développé dans le cours.",
            ),
        ];
        let plan = build_digest_reduce_plan(
            &children,
            1,
            DigestReduceConfiguration {
                target_input_tokens: 100_000,
                ..DigestReduceConfiguration::default()
            },
        )
        .expect("plan Reduce");
        let unit = &plan.units[0];
        let provider = StaticReduceProvider {
            output: output_json(
                unit,
                "chunk-a",
                "Un extrait exact de définition.",
                Some("invented-topic"),
            ),
        };
        assert!(
            execute_digest_reduce_unit(
                "Séance de consolidation",
                unit,
                &children,
                &profile(),
                &provider,
                1,
                "2026-11-20T08:30:00Z",
            )
            .is_err()
        );
    }

    #[test]
    fn finalization_resolves_text_pdf_and_transcript_evidence_and_keeps_items_unapproved() {
        let packet = packet();
        let mut final_artifact = artifact(
            "fragment-final",
            "reduce-l001-000001",
            "chunk-a",
            "Un extrait exact de définition.",
        );
        final_artifact.fragment.items[0].evidence.push(DigestFragmentEvidence {
            chunk_id: "chunk-b".to_owned(),
            quote_or_excerpt: None,
        });
        final_artifact.fragment.items[0].evidence.push(DigestFragmentEvidence {
            chunk_id: "chunk-c".to_owned(),
            quote_or_excerpt: None,
        });
        final_artifact.fragment.input_chunk_ids.push("chunk-b".to_owned());
        final_artifact.fragment.input_chunk_ids.push("chunk-c".to_owned());
        let fragments = vec![final_artifact];
        let sources = vec![
            DigestEvidenceSource {
                resource_id: "source-text".to_owned(),
                session_id: Some(packet.session_id.clone()),
                page_numbers: Vec::new(),
                time_ranges: Vec::new(),
                text_chunks: vec!["Un extrait exact de définition.".to_owned()],
                allow_resource_only: true,
            },
            DigestEvidenceSource {
                resource_id: "source-pdf".to_owned(),
                session_id: Some(packet.session_id.clone()),
                page_numbers: vec![4],
                time_ranges: Vec::<DigestTimeRange>::new(),
                text_chunks: Vec::new(),
                allow_resource_only: false,
            },
            DigestEvidenceSource {
                resource_id: "source-audio".to_owned(),
                session_id: Some(packet.session_id.clone()),
                page_numbers: Vec::new(),
                time_ranges: vec![DigestTimeRange { start_ms: 4_000, end_ms: 7_000 }],
                text_chunks: Vec::new(),
                allow_resource_only: false,
            },
        ];
        let draft = finalize_digest_fragments(&packet, &fragments, &sources).expect("digest final");
        assert_eq!(draft.schema_version, nemo_llm::DIGEST_SCHEMA_VERSION);
        assert_eq!(draft.items.len(), 1);
        assert_eq!(draft.items[0].review_state, nemo_llm::DigestReviewState::NeedsReview);
        assert_eq!(draft.items[0].evidence.len(), 3);
        assert!(draft.items[0].evidence.iter().any(|evidence| {
            evidence.resource_id == "source-text"
                && evidence.quote_or_excerpt.as_deref() == Some("Un extrait exact de définition.")
        }));
        assert!(draft.items[0].evidence.iter().any(|evidence| {
            evidence.resource_id == "source-pdf" && evidence.page_number == Some(4)
        }));
        assert!(draft.items[0].evidence.iter().any(|evidence| {
            evidence.resource_id == "source-audio"
                && evidence.start_ms == Some(4_000)
                && evidence.end_ms == Some(7_000)
        }));
    }

    #[test]
    fn finalization_rejects_quotes_not_found_in_original_chunks() {
        let packet = packet();
        let invalid = artifact("fragment-final", "reduce-1", "chunk-a", "citation inventée");
        let sources = vec![DigestEvidenceSource {
            resource_id: "source-text".to_owned(),
            session_id: Some(packet.session_id.clone()),
            page_numbers: Vec::new(),
            time_ranges: Vec::new(),
            text_chunks: vec!["Un extrait exact de définition.".to_owned()],
            allow_resource_only: true,
        }];
        assert!(finalize_digest_fragments(&packet, &[invalid], &sources).is_err());
    }

    #[test]
    fn finalization_rejects_fragments_that_reference_foreign_packet_chunks() {
        let packet = packet();
        let invalid = artifact("fragment-final", "reduce-1", "foreign-chunk", "citation");
        assert!(finalize_digest_fragments(&packet, &[invalid], &[]).is_err());
    }
}
