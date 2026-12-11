//! Stratégie Digest exécutée par `nemo_ai::AiExecutionEngine`.
//!
//! Le Digest ne décide plus de son mode d'exécution ni de ses budgets : il
//! décrit sa sémantique (prompts One-Shot, Map et Reduce, unités de travail,
//! validation des preuves, assemblage final) et `nemo-ai` choisit entre
//! One-Shot et Map/Reduce, regroupe ou subdivise les unités, checkpointe chaque
//! étape validée et reprend une opération interrompue.

use super::*;
use crate::ai_contracts::{
    DIGEST_FRAGMENT_PROMPT_VERSION, DigestFragment, DigestFragmentItem, digest_fragment_schema,
};
use crate::digest::{DIGEST_REDUCE_PROMPT_VERSION, DigestDetailLevel, segmentation};
use nemo_ai::{
    AiCapability, AiError, AiOperationStrategy, AiPromptTemplate, AiStageContext, AiStageInput,
    AiStageResult, AiWorkItem, LlmError,
};
use nemo_domain::digest::DigestEvidence;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;

/// Type d'opération IA du Digest dans le registre `nemo-ai`.
pub(crate) const DIGEST_OPERATION_TYPE: &str = "digest";
/// Version sémantique : prompts, schémas et règles de la stratégie. La changer
/// rend les checkpoints et résultats antérieurs incompatibles.
pub(crate) const DIGEST_SEMANTIC_VERSION: &str =
    "digest-v6+map-fragment-v4+reduce-fragment-v4+strategy-1";
const MAP_PROMPT: &str = include_str!("../../../../prompts/digest-map-fragment-v4.md");
const REDUCE_PROMPT: &str = include_str!("../../../../prompts/digest-reduce-fragment-v4.md");
/// Part maximale (en octets) de la première moitié reprise comme contexte de
/// continuité au début de la seconde lors d'une subdivision.
const OVERLAP_DIVISOR: usize = 4;

/// Entrées sémantiques du Digest : tout ce qui influence les prompts. Les
/// identifiants techniques du paquet (identifiant, date) n'en font pas partie,
/// pour qu'un paquet reconstruit à l'identique désigne la même opération.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DigestOperationInput {
    pub(crate) session_id: String,
    pub(crate) session_title: String,
    pub(crate) detail_level: DigestDetailLevel,
    pub(crate) user_instructions: Option<String>,
    pub(crate) lexicon_terms: Vec<String>,
    pub(crate) chunks: Vec<DigestContextChunk>,
}

impl DigestOperationInput {
    pub(crate) fn from_packet(
        packet: &DigestPreparedPacket,
        detail_level: DigestDetailLevel,
        user_instructions: Option<&str>,
    ) -> Self {
        Self {
            session_id: packet.session_id.clone(),
            session_title: packet.session_title.clone(),
            detail_level,
            user_instructions: user_instructions.map(str::to_owned),
            lexicon_terms: packet.lexicon_terms.clone(),
            chunks: packet.chunks.clone(),
        }
    }

    pub(crate) fn to_value(&self) -> Result<serde_json::Value, AppError> {
        serde_json::to_value(self).map_err(|error| {
            CoreError::Persistence(format!("sérialisation de l'entrée Digest : {error}")).into()
        })
    }

    fn packet(&self) -> DigestPreparedPacket {
        DigestPreparedPacket {
            schema_version: 2,
            packet_id: String::new(),
            session_id: self.session_id.clone(),
            session_title: self.session_title.clone(),
            created_at: String::new(),
            chunks: self.chunks.clone(),
            lexicon_terms: self.lexicon_terms.clone(),
            omitted_materials: Vec::new(),
            status: "prepared_for_ai_generation".to_owned(),
            input_fingerprint: None,
        }
    }
}

/// Résultat checkpointé d'une étape : un digest complet (One-Shot) ou un
/// fragment intermédiaire (Map/Reduce).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum DigestStageValue {
    Draft { draft: DigestDraft },
    Fragment { fragment: DigestFragment },
}

/// Plage d'un chunk transmise au modèle. `text` est la tranche exacte
/// `content[start_byte..end_byte]` du chunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DigestItemSegment {
    start_byte: usize,
    end_byte: usize,
    overlap: bool,
    boundary_before: String,
    text: String,
}

/// Charge utile d'une unité Map : une plage (ou un chunk entier) d'un chunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DigestItemPayload {
    chunk_id: String,
    segments: Vec<DigestItemSegment>,
}

#[derive(Debug, Serialize)]
struct MapPromptPayload<'a> {
    session_title: &'a str,
    detail_level: DigestDetailLevel,
    #[serde(skip_serializing_if = "Option::is_none")]
    user_instructions: Option<&'a str>,
    lexicon_terms: &'a [String],
    work_unit: MapPromptWorkUnit,
    input_chunks: Vec<MapPromptChunk<'a>>,
}

#[derive(Debug, Serialize)]
struct MapPromptWorkUnit {
    work_unit_id: String,
    expected_fragment_id: String,
    expected_input_chunk_ids: Vec<String>,
}

#[derive(Debug, Serialize)]
struct MapPromptChunk<'a> {
    chunk_id: &'a str,
    source_id: &'a str,
    source_kind: &'a str,
    source_title: &'a str,
    source_media_kind: &'a str,
    source_format: &'a str,
    source_revision_id: Option<&'a str>,
    page_number: Option<u32>,
    start_ms: Option<u64>,
    end_ms: Option<u64>,
    segments: Vec<MapPromptSegment<'a>>,
}

#[derive(Debug, Serialize)]
struct MapPromptSegment<'a> {
    start_byte: usize,
    end_byte: usize,
    overlap: bool,
    boundary_before: &'a str,
    text: &'a str,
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
    fragment_id: &'a str,
    expected_input_chunk_ids: &'a [String],
}

#[derive(Debug, Serialize)]
struct ReducePromptFragment<'a> {
    fragment_id: &'a str,
    work_unit_id: &'a str,
    input_chunk_ids: &'a [String],
    items: &'a [DigestFragmentItem],
}

/// Identité attendue d'un fragment Map ou Reduce, dérivée de ses entrées.
struct FragmentIdentity {
    work_unit_id: String,
    fragment_id: String,
    input_chunk_ids: Vec<String>,
}

pub(crate) struct DigestStrategy {
    input: DigestOperationInput,
    packet: DigestPreparedPacket,
    chunks: HashMap<String, DigestContextChunk>,
    evidence_sources: Vec<DigestEvidenceSource>,
    temperature: f32,
}

impl DigestStrategy {
    pub(crate) fn new(input: DigestOperationInput, temperature: f32) -> Result<Self, AppError> {
        let packet = input.packet();
        let evidence_sources = digest_evidence_sources(&packet)?;
        let mut chunks = HashMap::with_capacity(input.chunks.len());
        for chunk in &input.chunks {
            if chunk.chunk_id.trim().is_empty()
                || chunks.insert(chunk.chunk_id.clone(), chunk.clone()).is_some()
            {
                return Err(CoreError::Conflict(
                    "le paquet contient un identifiant de chunk vide ou dupliqué".to_owned(),
                )
                .into());
            }
        }
        Ok(Self { input, packet, chunks, evidence_sources, temperature })
    }

    fn chunk(&self, chunk_id: &str) -> Result<&DigestContextChunk, AiError> {
        self.chunks.get(chunk_id).ok_or_else(|| {
            AiError::Strategy(format!("unité Digest sur un chunk absent du paquet : `{chunk_id}`"))
        })
    }

    fn user_instructions(&self) -> Option<&str> {
        self.input.user_instructions.as_deref()
    }

    fn map_identity(items: &[AiWorkItem]) -> Result<FragmentIdentity, AiError> {
        let payloads = items.iter().map(item_payload).collect::<Result<Vec<_>, _>>()?;
        let mut input_chunk_ids = Vec::new();
        for payload in &payloads {
            if !input_chunk_ids.contains(&payload.chunk_id) {
                input_chunk_ids.push(payload.chunk_id.clone());
            }
        }
        let hash = short_hash(items.iter().map(|item| item.id.as_str()));
        Ok(FragmentIdentity {
            work_unit_id: format!("map-{hash}"),
            fragment_id: format!("fragment-map-{hash}"),
            input_chunk_ids,
        })
    }

    fn reduce_identity(fragments: &[DigestFragment]) -> FragmentIdentity {
        let mut input_chunk_ids = Vec::new();
        for fragment in fragments {
            for chunk_id in &fragment.input_chunk_ids {
                if !input_chunk_ids.contains(chunk_id) {
                    input_chunk_ids.push(chunk_id.clone());
                }
            }
        }
        let hash = short_hash(fragments.iter().map(|fragment| fragment.fragment_id.as_str()));
        FragmentIdentity {
            work_unit_id: format!("reduce-{hash}"),
            fragment_id: format!("fragment-reduce-{hash}"),
            input_chunk_ids,
        }
    }

    /// Accepte le digest One-Shot : les preuves citent un `chunk_id`, résolu
    /// ici en ressource, page ou intervalle temporel.
    fn accept_draft(&self, value: &serde_json::Value) -> Result<DigestStageValue, AiError> {
        let raw = serde_json::to_string(value).map_err(|error| {
            AiError::InvalidResult(format!("réponse Digest illisible : {error}"))
        })?;
        let resolved = resolve_digest_chunk_evidence(&raw, &self.packet).map_err(ai_error)?;
        let draft = crate::ai_contracts::parse_digest_draft(&resolved, &self.evidence_sources)
            .map_err(ai_error)?;
        validate_digest_topics(&draft).map_err(ai_error)?;
        Ok(DigestStageValue::Draft { draft })
    }

    fn accept_map(
        &self,
        items: &[AiWorkItem],
        value: &serde_json::Value,
    ) -> Result<DigestStageValue, AiError> {
        let identity = Self::map_identity(items)?;
        let segments = segments_by_chunk(items)?;
        let raw = serde_json::to_string(value)
            .map_err(|error| AiError::InvalidResult(format!("fragment Map illisible : {error}")))?;
        let unwrapped = nemo_ai::unwrap_model_outcome(&raw, &identity.input_chunk_ids)
            .map_err(ai_error)?
            .unwrap_or(raw);
        let normalized = self.normalize_optional_excerpts(&unwrapped, &segments)?;
        let fragment = DigestFragment::parse_and_validate(
            &normalized,
            &identity.fragment_id,
            &identity.work_unit_id,
            &identity.input_chunk_ids,
        )
        .map_err(ai_error)?;
        self.validate_map_evidence(&fragment, &segments)?;
        Ok(DigestStageValue::Fragment { fragment })
    }

    fn accept_reduce(
        &self,
        children: &[AiStageResult],
        value: &serde_json::Value,
    ) -> Result<DigestStageValue, AiError> {
        let children = child_fragments(children)?;
        let identity = Self::reduce_identity(&children);
        let raw = serde_json::to_string(value).map_err(|error| {
            AiError::InvalidResult(format!("fragment Reduce illisible : {error}"))
        })?;
        let fragment = DigestFragment::parse_and_validate(
            &raw,
            &identity.fragment_id,
            &identity.work_unit_id,
            &identity.input_chunk_ids,
        )
        .map_err(ai_error)?;
        validate_reduced_fragment(&fragment, &children)?;
        Ok(DigestStageValue::Fragment { fragment })
    }

    /// Une citation optionnelle invalide est retirée lorsque la preuve possède
    /// déjà un localisateur fiable (page PDF ou intervalle audio). Un fichier
    /// texte n'a pas cette tolérance : sa citation exacte reste obligatoire.
    fn normalize_optional_excerpts(
        &self,
        raw: &str,
        segments: &HashMap<String, Vec<String>>,
    ) -> Result<String, AiError> {
        let mut payload: serde_json::Value = serde_json::from_str(raw).map_err(|error| {
            AiError::Provider(LlmError::InvalidResponse(format!(
                "JSON de fragment Map illisible : {error}"
            )))
        })?;
        if let Some(items) = payload.get_mut("items").and_then(serde_json::Value::as_array_mut) {
            for evidence in items
                .iter_mut()
                .filter_map(|item| item.get_mut("evidence"))
                .filter_map(serde_json::Value::as_array_mut)
                .flatten()
            {
                let Some(proof) = evidence.as_object_mut() else { continue };
                let Some(chunk_id) = proof.get("chunk_id").and_then(serde_json::Value::as_str)
                else {
                    continue;
                };
                let Some(chunk) = self.chunks.get(chunk_id) else { continue };
                let Some(quote) = proof.get("quote_or_excerpt").and_then(serde_json::Value::as_str)
                else {
                    continue;
                };
                let quote_is_unusable = quote.trim().is_empty()
                    || quote.chars().any(|character| {
                        character.is_control() && !matches!(character, '\n' | '\r' | '\t')
                    })
                    || !segments
                        .get(chunk_id)
                        .is_some_and(|texts| texts.iter().any(|text| text.contains(quote)));
                if quote_is_unusable
                    && chunk.source_format != "text_file"
                    && has_stable_locator(chunk)
                {
                    proof.remove("quote_or_excerpt");
                }
            }
        }
        serde_json::to_string(&payload).map_err(|error| {
            AiError::InvalidResult(format!("normalisation du fragment Map impossible : {error}"))
        })
    }

    /// Chaque preuve Map cite un chunk réellement transmis ; une citation est
    /// exacte dans les segments transmis ; un fichier texte exige une citation.
    fn validate_map_evidence(
        &self,
        fragment: &DigestFragment,
        segments: &HashMap<String, Vec<String>>,
    ) -> Result<(), AiError> {
        for item in &fragment.items {
            for evidence in &item.evidence {
                let chunk = self.chunk(&evidence.chunk_id)?;
                let texts = segments.get(&evidence.chunk_id).ok_or_else(|| {
                    AiError::InvalidResult(format!(
                        "la preuve de `{}` cite un chunk non transmis : `{}`",
                        item.id, evidence.chunk_id
                    ))
                })?;
                match evidence.quote_or_excerpt.as_deref() {
                    Some(quote) if texts.iter().any(|text| text.contains(quote)) => {}
                    Some(_) => {
                        return Err(AiError::InvalidResult(format!(
                            "l'extrait de preuve de `{}` n'est pas une citation exacte du chunk `{}`",
                            item.id, evidence.chunk_id
                        )));
                    }
                    None if chunk.source_format == "text_file" => {
                        return Err(AiError::InvalidResult(format!(
                            "la preuve texte de `{}` pour le chunk `{}` exige un extrait exact",
                            item.id, evidence.chunk_id
                        )));
                    }
                    None if has_stable_locator(chunk) => {}
                    None => {
                        return Err(AiError::InvalidResult(format!(
                            "la preuve de `{}` pour le chunk `{}` doit fournir un extrait exact ou un localisateur",
                            item.id, evidence.chunk_id
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    /// Convertit le fragment racine en digest : les preuves par chunk sont
    /// résolues en ressource, page ou intervalle temporel.
    fn draft_from_fragment(&self, fragment: &DigestFragment) -> Result<DigestDraft, AiError> {
        if fragment.items.is_empty() {
            return Err(AiError::InvalidResult(
                "aucun élément pédagogique n'a été extrait des sources".to_owned(),
            ));
        }
        let mut items = Vec::with_capacity(fragment.items.len());
        for source_item in &fragment.items {
            let mut evidence = Vec::with_capacity(source_item.evidence.len());
            for source_evidence in &source_item.evidence {
                let chunk = self.chunk(&source_evidence.chunk_id)?;
                let quote = source_evidence.quote_or_excerpt.as_deref();
                if quote.is_some_and(|value| !chunk.content.contains(value)) {
                    return Err(AiError::InvalidResult(format!(
                        "l'extrait de preuve de `{}` n'existe pas dans le chunk `{}`",
                        source_item.id, chunk.chunk_id
                    )));
                }
                let resolved = DigestEvidence {
                    resource_id: chunk.source_id.clone(),
                    session_id: Some(self.input.session_id.clone()),
                    page_number: chunk.page_number,
                    start_ms: chunk.start_ms,
                    end_ms: chunk.end_ms,
                    quote_or_excerpt: source_evidence.quote_or_excerpt.clone(),
                };
                if !evidence.contains(&resolved) {
                    evidence.push(resolved);
                }
            }
            let sequence = items.len().saturating_add(1);
            items.push(DigestItem {
                id: format!("digest-item-{sequence:06}"),
                kind: source_item.kind,
                subtype: source_item.subtype.clone(),
                content: source_item.content.clone(),
                review_state: nemo_domain::digest::DigestReviewState::NeedsReview,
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
        let draft = DigestDraft { schema_version: DIGEST_SCHEMA_VERSION, items };
        draft.validate(&self.evidence_sources).map_err(|error| {
            AiError::InvalidResult(format!("digest final invalide : {}", error.message()))
        })?;
        Ok(draft)
    }
}

impl AiOperationStrategy for DigestStrategy {
    fn operation_type(&self) -> &'static str {
        DIGEST_OPERATION_TYPE
    }

    fn capability(&self) -> AiCapability {
        AiCapability::TextGeneration
    }

    fn semantic_version(&self) -> &'static str {
        DIGEST_SEMANTIC_VERSION
    }

    fn build_one_shot(&self, _input: &serde_json::Value) -> Result<AiPromptTemplate, AiError> {
        let user_prompt = build_digest_user_prompt_with_instructions(
            &self.packet,
            self.input.detail_level,
            self.user_instructions(),
        )
        .map_err(|error| AiError::Strategy(error.to_string()))?;
        Ok(AiPromptTemplate {
            prompt_version: DIGEST_PROMPT_VERSION.to_owned(),
            system_prompt: digest_system_prompt().to_owned(),
            user_prompt,
            response_schema: digest_generation_schema().map_err(ai_error)?,
            output_estimation_input: Some(source_text(self.input.chunks.iter())),
            temperature: self.temperature,
        })
    }

    fn map_items(&self, _input: &serde_json::Value) -> Result<Vec<AiWorkItem>, AiError> {
        self.input
            .chunks
            .iter()
            .filter(|chunk| !chunk.content.trim().is_empty())
            .map(|chunk| {
                work_item(
                    chunk.chunk_id.clone(),
                    DigestItemPayload {
                        chunk_id: chunk.chunk_id.clone(),
                        segments: vec![DigestItemSegment {
                            start_byte: 0,
                            end_byte: chunk.content.len(),
                            overlap: false,
                            boundary_before: segmentation::SemanticBoundary::Source
                                .as_str()
                                .to_owned(),
                            text: chunk.content.clone(),
                        }],
                    },
                )
            })
            .collect()
    }

    fn build_map(&self, items: &[AiWorkItem]) -> Result<AiPromptTemplate, AiError> {
        let identity = Self::map_identity(items)?;
        let payloads = items.iter().map(item_payload).collect::<Result<Vec<_>, _>>()?;
        let mut input_chunks: Vec<MapPromptChunk<'_>> = Vec::new();
        for payload in &payloads {
            let chunk = self.chunk(&payload.chunk_id)?;
            let segments = payload.segments.iter().map(|segment| MapPromptSegment {
                start_byte: segment.start_byte,
                end_byte: segment.end_byte,
                overlap: segment.overlap,
                boundary_before: &segment.boundary_before,
                text: &segment.text,
            });
            if let Some(existing) =
                input_chunks.iter_mut().find(|existing| existing.chunk_id == chunk.chunk_id)
            {
                existing.segments.extend(segments);
            } else {
                input_chunks.push(MapPromptChunk {
                    chunk_id: &chunk.chunk_id,
                    source_id: &chunk.source_id,
                    source_kind: &chunk.source_kind,
                    source_title: &chunk.source_title,
                    source_media_kind: &chunk.source_media_kind,
                    source_format: &chunk.source_format,
                    source_revision_id: chunk.source_revision_id.as_deref(),
                    page_number: chunk.page_number,
                    start_ms: chunk.start_ms,
                    end_ms: chunk.end_ms,
                    segments: segments.collect(),
                });
            }
        }
        let payload = MapPromptPayload {
            session_title: &self.input.session_title,
            detail_level: self.input.detail_level,
            user_instructions: self.user_instructions(),
            lexicon_terms: &self.input.lexicon_terms,
            work_unit: MapPromptWorkUnit {
                work_unit_id: identity.work_unit_id,
                expected_fragment_id: identity.fragment_id,
                expected_input_chunk_ids: identity.input_chunk_ids,
            },
            input_chunks,
        };
        let user_prompt = serde_json::to_string_pretty(&payload).map_err(|error| {
            AiError::Strategy(format!("sérialisation du contexte Map impossible : {error}"))
        })?;
        Ok(AiPromptTemplate {
            prompt_version: DIGEST_FRAGMENT_PROMPT_VERSION.to_owned(),
            system_prompt: MAP_PROMPT.to_owned(),
            user_prompt,
            response_schema: digest_fragment_schema().map_err(ai_error)?,
            output_estimation_input: Some(
                payloads
                    .iter()
                    .flat_map(|payload| payload.segments.iter())
                    .map(|segment| segment.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            temperature: self.temperature,
        })
    }

    fn build_reduce(&self, children: &[AiStageResult]) -> Result<AiPromptTemplate, AiError> {
        let fragments = child_fragments(children)?;
        let identity = Self::reduce_identity(&fragments);
        let payload = ReducePromptPayload {
            session_title: &self.input.session_title,
            detail_level: self.input.detail_level,
            user_instructions: self.user_instructions(),
            reduce_unit: ReducePromptUnit {
                work_unit_id: &identity.work_unit_id,
                fragment_id: &identity.fragment_id,
                expected_input_chunk_ids: &identity.input_chunk_ids,
            },
            fragments: fragments
                .iter()
                .map(|fragment| ReducePromptFragment {
                    fragment_id: &fragment.fragment_id,
                    work_unit_id: &fragment.work_unit_id,
                    input_chunk_ids: &fragment.input_chunk_ids,
                    items: &fragment.items,
                })
                .collect(),
        };
        let user_prompt = serde_json::to_string_pretty(&payload).map_err(|error| {
            AiError::Strategy(format!("sérialisation du contexte Reduce impossible : {error}"))
        })?;
        Ok(AiPromptTemplate {
            prompt_version: DIGEST_REDUCE_PROMPT_VERSION.to_owned(),
            system_prompt: REDUCE_PROMPT.to_owned(),
            user_prompt,
            response_schema: digest_fragment_schema().map_err(ai_error)?,
            output_estimation_input: None,
            temperature: self.temperature,
        })
    }

    fn finalize(&self, root: AiStageResult) -> Result<serde_json::Value, AiError> {
        let draft = match stage_value(&root.value)? {
            DigestStageValue::Draft { draft } => draft,
            DigestStageValue::Fragment { fragment } => self.draft_from_fragment(&fragment)?,
        };
        validate_digest_topics(&draft).map_err(ai_error)?;
        serde_json::to_value(&draft)
            .map_err(|error| AiError::Strategy(format!("sérialisation du digest final : {error}")))
    }

    /// Subdivise une plage trop volumineuse en deux moitiés aux frontières
    /// sémantiques les plus proches du milieu ; la seconde reprend la fin de
    /// la première comme contexte de continuité (`overlap`), borné à un quart.
    fn split_oversized_item(&self, item: &AiWorkItem) -> Result<Option<Vec<AiWorkItem>>, AiError> {
        let payload = item_payload(item)?;
        let chunk = self.chunk(&payload.chunk_id)?;
        let Some(own) = payload.segments.iter().find(|segment| !segment.overlap) else {
            return Ok(None);
        };
        let inherited_overlap =
            payload.segments.iter().filter(|segment| segment.overlap).cloned().collect::<Vec<_>>();
        let Some((split, boundary)) = split_point(&own.text) else {
            return Ok(None);
        };
        let first_end = own.start_byte + split;
        let first = segment_of(chunk, own.start_byte, first_end, false, &own.boundary_before)?;
        let second = segment_of(chunk, first_end, own.end_byte, false, boundary.as_str())?;
        let mut second_segments = Vec::with_capacity(2);
        if let Some(overlap_start) = overlap_start(&first.text, first.text.len() / OVERLAP_DIVISOR)
        {
            second_segments.push(segment_of(
                chunk,
                own.start_byte + overlap_start,
                first_end,
                true,
                segmentation::SemanticBoundary::Continuation.as_str(),
            )?);
        }
        second_segments.push(second);
        // Le contexte hérité est réduit au quart de la nouvelle première moitié :
        // calibré sur une plage plus grande, il empêcherait sinon la subdivision
        // de converger sous le budget Map.
        let mut first_segments = Vec::with_capacity(2);
        let first_overlap_limit = first.text.len() / OVERLAP_DIVISOR;
        for overlap in inherited_overlap {
            if let Some(start) = overlap_start(&overlap.text, first_overlap_limit) {
                first_segments.push(segment_of(
                    chunk,
                    overlap.start_byte + start,
                    overlap.end_byte,
                    true,
                    segmentation::SemanticBoundary::Continuation.as_str(),
                )?);
            }
        }
        first_segments.push(first);
        let pieces = [first_segments, second_segments]
            .into_iter()
            .map(|segments| {
                let own = segments.iter().find(|segment| !segment.overlap).ok_or_else(|| {
                    AiError::Strategy("subdivision Digest sans contenu propre".to_owned())
                })?;
                let id = format!("{}@{}-{}", payload.chunk_id, own.start_byte, own.end_byte);
                work_item(id, DigestItemPayload { chunk_id: payload.chunk_id.clone(), segments })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some(pieces))
    }

    fn accept_stage_result(
        &self,
        context: &AiStageContext<'_>,
        value: serde_json::Value,
    ) -> Result<serde_json::Value, AiError> {
        let accepted = match context.input {
            AiStageInput::OneShot(_) => self.accept_draft(&value)?,
            AiStageInput::Map(items) => self.accept_map(items, &value)?,
            AiStageInput::Reduce(children) => self.accept_reduce(children, &value)?,
        };
        serde_json::to_value(&accepted).map_err(|error| {
            AiError::Strategy(format!("sérialisation de l'étape Digest : {error}"))
        })
    }

    /// Un fragment seul passe au niveau suivant sans appel : `build_reduce`
    /// accepte indifféremment des fragments Map et Reduce.
    fn passthrough_single_reduce_child(&self) -> bool {
        true
    }
}

fn ai_error(error: LlmError) -> AiError {
    match error {
        LlmError::ModelOutcomeIssue(issue) => AiError::ModelOutcome(issue),
        other => AiError::InvalidResult(other.to_string()),
    }
}

fn short_hash<'a>(ids: impl Iterator<Item = &'a str>) -> String {
    let mut hasher = Sha256::new();
    for id in ids {
        hasher.update(id.as_bytes());
        hasher.update([0]);
    }
    hex::encode(hasher.finalize()).chars().take(16).collect()
}

fn source_text<'a>(chunks: impl Iterator<Item = &'a DigestContextChunk>) -> String {
    chunks.map(|chunk| chunk.content.as_str()).collect::<Vec<_>>().join("\n")
}

fn has_stable_locator(chunk: &DigestContextChunk) -> bool {
    chunk.page_number.is_some() || (chunk.start_ms.is_some() && chunk.end_ms.is_some())
}

fn work_item(id: String, payload: DigestItemPayload) -> Result<AiWorkItem, AiError> {
    let payload = serde_json::to_value(&payload).map_err(|error| {
        AiError::Strategy(format!("sérialisation d'une unité Digest : {error}"))
    })?;
    Ok(AiWorkItem { id, payload, provenance: serde_json::Value::Null })
}

fn item_payload(item: &AiWorkItem) -> Result<DigestItemPayload, AiError> {
    serde_json::from_value(item.payload.clone()).map_err(|error| {
        AiError::Strategy(format!("unité Digest `{}` illisible : {error}", item.id))
    })
}

fn stage_value(value: &serde_json::Value) -> Result<DigestStageValue, AiError> {
    serde_json::from_value(value.clone()).map_err(|error| {
        AiError::Strategy(format!("étape Digest checkpointée illisible : {error}"))
    })
}

fn child_fragments(children: &[AiStageResult]) -> Result<Vec<DigestFragment>, AiError> {
    children
        .iter()
        .map(|child| match stage_value(&child.value)? {
            DigestStageValue::Fragment { fragment } => Ok(fragment),
            DigestStageValue::Draft { .. } => Err(AiError::Strategy(
                "un digest complet ne peut pas être consolidé par Reduce".to_owned(),
            )),
        })
        .collect()
}

/// Textes transmis au modèle, par chunk, pour vérifier les citations.
fn segments_by_chunk(items: &[AiWorkItem]) -> Result<HashMap<String, Vec<String>>, AiError> {
    let mut segments = HashMap::<String, Vec<String>>::new();
    for item in items {
        let payload = item_payload(item)?;
        segments
            .entry(payload.chunk_id)
            .or_default()
            .extend(payload.segments.into_iter().map(|segment| segment.text));
    }
    Ok(segments)
}

/// Reduce ne peut citer que des preuves et des topics déjà présents dans ses
/// fragments enfants.
fn validate_reduced_fragment(
    fragment: &DigestFragment,
    children: &[DigestFragment],
) -> Result<(), AiError> {
    let mut allowed_evidence = HashSet::new();
    let mut allowed_topics = HashSet::new();
    for item in children.iter().flat_map(|child| child.items.iter()) {
        allowed_topics.extend(item.topic_ids.iter().map(String::as_str));
        for evidence in &item.evidence {
            allowed_evidence
                .insert((evidence.chunk_id.as_str(), evidence.quote_or_excerpt.as_deref()));
        }
    }
    for item in &fragment.items {
        if item.topic_ids.iter().any(|topic_id| !allowed_topics.contains(topic_id.as_str())) {
            return Err(AiError::InvalidResult(format!(
                "Reduce a introduit un topic absent des fragments enfants pour `{}`",
                item.id
            )));
        }
        if item.evidence.iter().any(|evidence| {
            !allowed_evidence
                .contains(&(evidence.chunk_id.as_str(), evidence.quote_or_excerpt.as_deref()))
        }) {
            return Err(AiError::InvalidResult(format!(
                "Reduce a introduit ou modifié une preuve pour `{}`",
                item.id
            )));
        }
    }
    Ok(())
}

fn segment_of(
    chunk: &DigestContextChunk,
    start_byte: usize,
    end_byte: usize,
    overlap: bool,
    boundary_before: &str,
) -> Result<DigestItemSegment, AiError> {
    let text = chunk.content.get(start_byte..end_byte).ok_or_else(|| {
        AiError::Strategy(format!(
            "plage {start_byte}..{end_byte} hors du texte UTF-8 du chunk `{}`",
            chunk.chunk_id
        ))
    })?;
    Ok(DigestItemSegment {
        start_byte,
        end_byte,
        overlap,
        boundary_before: boundary_before.to_owned(),
        text: text.to_owned(),
    })
}

/// Point de coupe (relatif) le plus proche du milieu : frontière sémantique
/// d'abord, puis espace, puis caractère. `None` si le texte est indivisible.
pub(super) fn split_point(text: &str) -> Option<(usize, segmentation::SemanticBoundary)> {
    let middle = text.len() / 2;
    let distance = |offset: usize| offset.abs_diff(middle);
    let semantic = segmentation::semantic_ranges(text)
        .into_iter()
        .filter(|range| range.start_byte > 0)
        .min_by_key(|range| distance(range.start_byte))
        .map(|range| (range.start_byte, range.boundary_before));
    if semantic.is_some() {
        return semantic;
    }
    let word = text
        .char_indices()
        .filter(|(offset, character)| *offset > 0 && character.is_whitespace())
        .map(|(offset, _)| offset)
        .min_by_key(|offset| distance(*offset));
    if let Some(offset) = word {
        return Some((offset, segmentation::SemanticBoundary::Continuation));
    }
    text.char_indices()
        .map(|(offset, _)| offset)
        .filter(|offset| *offset > 0)
        .min_by_key(|offset| distance(*offset))
        .map(|offset| (offset, segmentation::SemanticBoundary::Continuation))
}

/// Début (relatif) du contexte de continuité repris de la fin de `text` :
/// la première frontière sémantique, ou à défaut d'espace, qui laisse au plus
/// `max_len` octets. `None` si aucune frontière ne convient.
pub(super) fn overlap_start(text: &str, max_len: usize) -> Option<usize> {
    if max_len == 0 {
        return None;
    }
    let minimum_start = text.len().saturating_sub(max_len);
    let semantic = segmentation::semantic_ranges(text)
        .into_iter()
        .map(|range| range.start_byte)
        .filter(|start| *start >= minimum_start && *start < text.len())
        .min();
    semantic.or_else(|| {
        text.char_indices()
            .filter(|(offset, character)| {
                *offset >= minimum_start && *offset > 0 && character.is_whitespace()
            })
            .map(|(offset, _)| offset)
            .min()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nemo_ai::{
        AiExecutionEngine, AiExecutionMode, AiExecutionRequest, AiRunOptions, NoopAiEventSink,
        ProviderCapabilities, ProviderKind, StructuredRequest, StructuredResponse,
    };
    use std::sync::Mutex;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const SESSION_ID: &str = "0193a8f2-0000-7000-8000-000000000001";
    const PDF_ID: &str = "0193a8f2-0000-7000-8000-0000000000a1";
    const TEXT_ID: &str = "0193a8f2-0000-7000-8000-0000000000b2";

    fn chunk(chunk_id: &str, source_id: &str, format: &str, content: String) -> DigestContextChunk {
        DigestContextChunk {
            chunk_id: chunk_id.to_owned(),
            source_id: source_id.to_owned(),
            source_kind: "professor_material".to_owned(),
            source_title: "Support".to_owned(),
            source_media_kind: if format == "pdf_page" { "pdf" } else { "text" }.to_owned(),
            source_format: format.to_owned(),
            source_revision_id: None,
            page_number: (format == "pdf_page").then_some(1),
            start_ms: None,
            end_ms: None,
            content,
        }
    }

    fn input(chunks: Vec<DigestContextChunk>) -> DigestOperationInput {
        DigestOperationInput {
            session_id: SESSION_ID.to_owned(),
            session_title: "Analyse".to_owned(),
            detail_level: DigestDetailLevel::Standard,
            user_instructions: None,
            lexicon_terms: Vec::new(),
            chunks,
        }
    }

    fn paragraph(index: usize) -> String {
        format!(
            "Paragraphe {index}. La dérivée mesure la variation instantanée d'une fonction. {}\n\n",
            "Le cours détaille les limites et les exemples associés. ".repeat(40)
        )
    }

    fn profile(context_tokens: u32) -> Result<ProviderProfile, Box<dyn std::error::Error>> {
        let mut profile = ProviderProfile::new(
            "digest-test".to_owned(),
            ProviderKind::Ollama,
            "model".to_owned(),
        );
        profile.max_context_tokens = Some(context_tokens);
        profile.max_input_tokens = Some(context_tokens);
        profile.max_supported_output_tokens = Some(4_096);
        profile.structured_output_mode = nemo_ai::ProviderStructuredOutputMode::JsonObject;
        let ratios = &mut profile.token_budget_ratios;
        ratios.context_overhead_divisor = u32::MAX;
        ratios.single_shot_input_context_divisor = 1;
        ratios.single_shot_output_capacity_divisor = 1;
        ratios.map_input_context_divisor = 1;
        ratios.map_output_capacity_divisor = 1;
        ratios.reduce_input_context_divisor = 1;
        ratios.reduce_output_capacity_divisor = 1;
        ratios.reduce_fan_in_multiplier = u32::MAX;
        ratios.reduce_fan_in_divisor = 1;
        profile.model_contract.output_estimation.expected_output_percent_of_input = 0;
        profile.validate()?;
        Ok(profile)
    }

    /// Fournisseur déterministe : un élément par chunk au Map (citation exacte
    /// du premier segment), concaténation des éléments au Reduce.
    #[derive(Default)]
    struct DigestProvider {
        prompt_versions: Mutex<Vec<String>>,
    }

    impl DigestProvider {
        fn calls(&self) -> Vec<String> {
            self.prompt_versions.lock().map(|calls| calls.clone()).unwrap_or_default()
        }

        fn respond(&self, request: &StructuredRequest) -> Result<serde_json::Value, LlmError> {
            let invalid = |message: &str| LlmError::InvalidRequest(message.to_owned());
            if request.prompt_version == DIGEST_PROMPT_VERSION {
                let context = request
                    .user_prompt
                    .split("CONTEXTE_JSON\n")
                    .nth(1)
                    .and_then(|rest| rest.split("\nFIN_CONTEXTE_JSON").next())
                    .ok_or_else(|| invalid("contexte One-Shot absent"))?;
                let context: serde_json::Value = serde_json::from_str(context)
                    .map_err(|_| invalid("contexte One-Shot illisible"))?;
                let chunk = &context["chunks"][0];
                return Ok(serde_json::json!({
                    "schema_version": 3,
                    "items": [{
                        "id": "item-1", "kind": "definition", "subtype": null,
                        "content": "La dérivée mesure une variation instantanée.",
                        "review_state": "needs_review", "topic_ids": [],
                        "evidence": [{"chunk_id": chunk["chunk_id"], "quote_or_excerpt": null}],
                        "latex": null, "explanation": null, "purposes": ["understand"],
                        "importance": "important",
                        "presentation": {"compact": null, "detailed": null},
                        "origin": {"type": "source_extracted", "derived_from_item_ids": [], "instruction_ref": null}
                    }]
                }));
            }
            let payload: serde_json::Value = serde_json::from_str(&request.user_prompt)
                .map_err(|_| invalid("prompt illisible"))?;
            if request.prompt_version == DIGEST_FRAGMENT_PROMPT_VERSION {
                let unit = &payload["work_unit"];
                let items = payload["input_chunks"]
                    .as_array()
                    .ok_or_else(|| invalid("chunks absents"))?
                    .iter()
                    .enumerate()
                    .map(|(index, chunk)| {
                        let quote = chunk["segments"][0]["text"]
                            .as_str()
                            .map(|text| text.chars().take(40).collect::<String>());
                        serde_json::json!({
                            "id": format!("map-{index}"), "kind": "summary", "subtype": null,
                            "content": "Synthèse partielle.", "topic_ids": [],
                            "evidence": [{"chunk_id": chunk["chunk_id"], "quote_or_excerpt": quote}],
                            "latex": null, "explanation": null, "purposes": ["understand"],
                            "importance": "important",
                            "presentation": {"compact": null, "detailed": null},
                            "origin": {"type": "source_extracted", "derived_from_item_ids": [], "instruction_ref": null}
                        })
                    })
                    .collect::<Vec<_>>();
                return Ok(serde_json::json!({
                    "schema_version": 2,
                    "fragment_id": unit["expected_fragment_id"],
                    "work_unit_id": unit["work_unit_id"],
                    "input_chunk_ids": unit["expected_input_chunk_ids"],
                    "items": items
                }));
            }
            let unit = &payload["reduce_unit"];
            let items = payload["fragments"]
                .as_array()
                .ok_or_else(|| invalid("fragments absents"))?
                .iter()
                .filter_map(|fragment| fragment["items"].as_array())
                .flatten()
                .enumerate()
                .map(|(index, item)| {
                    let mut item = item.clone();
                    item["id"] = serde_json::json!(format!("reduced-{index}"));
                    item
                })
                .collect::<Vec<_>>();
            Ok(serde_json::json!({
                "schema_version": 2,
                "fragment_id": unit["fragment_id"],
                "work_unit_id": unit["work_unit_id"],
                "input_chunk_ids": unit["expected_input_chunk_ids"],
                "items": items
            }))
        }
    }

    impl nemo_ai::LlmProvider for DigestProvider {
        fn id(&self) -> &'static str {
            "ollama"
        }

        fn manages_retry_policy(&self) -> bool {
            true
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                structured_json: true,
                json_schema: false,
                streaming: false,
                max_context_tokens: None,
            }
        }

        fn generate_structured(
            &self,
            request: &StructuredRequest,
        ) -> Result<StructuredResponse, LlmError> {
            if let Ok(mut calls) = self.prompt_versions.lock() {
                calls.push(request.prompt_version.clone());
            }
            let output = self.respond(request)?;
            Ok(StructuredResponse {
                provider_id: self.id().to_owned(),
                provider_profile_id: None,
                model: request.model.clone(),
                output_text: output.to_string(),
                raw_response: None,
                usage: None,
                finish_reason: Some("stop".to_owned()),
            })
        }
    }

    fn execute(
        vault: &Vault,
        profile: &ProviderProfile,
        provider: &DigestProvider,
        input: &DigestOperationInput,
    ) -> Result<(DigestDraft, nemo_ai::AiExecutionReport), Box<dyn std::error::Error>> {
        let strategy = DigestStrategy::new(input.clone(), 0.0)?;
        let value = input.to_value()?;
        let engine = AiExecutionEngine::in_memory();
        let (result, report) = engine.execute(AiExecutionRequest {
            vault,
            operation_id: None,
            profile,
            provider,
            strategy: &strategy,
            input: &value,
            events: &NoopAiEventSink,
            cancellation: None,
            run: AiRunOptions::default(),
        })?;
        Ok((serde_json::from_value(result)?, report))
    }

    #[test]
    fn digest_map_reduce_runs_on_the_engine_and_a_completed_result_is_reused() -> TestResult {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "Europe/Paris")?;
        let chunks = (1..=12)
            .map(|page| chunk(&format!("{PDF_ID}:p{page}"), PDF_ID, "pdf_page", paragraph(page)))
            .chain(std::iter::once(chunk(
                &format!("{TEXT_ID}:text"),
                TEXT_ID,
                "text_file",
                paragraph(99),
            )))
            .collect::<Vec<_>>();
        let input = input(chunks);
        let profile = profile(16_384)?;
        let provider = DigestProvider::default();

        let (draft, report) = execute(&vault, &profile, &provider, &input)?;
        assert_eq!(report.mode, AiExecutionMode::MapReduce);
        assert!(report.map_units > 1);
        assert!(report.reduce_levels >= 1);
        assert_eq!(draft.items.len(), 13);
        let resources = draft
            .items
            .iter()
            .flat_map(|item| item.evidence.iter())
            .map(|evidence| evidence.resource_id.as_str())
            .collect::<HashSet<_>>();
        assert_eq!(resources, HashSet::from([PDF_ID, TEXT_ID]));
        assert!(draft.items.iter().all(|item| item.id.starts_with("digest-item-")));
        let calls = provider.calls().len();

        // Mêmes entrées : le résultat terminé est servi sans aucun appel.
        let (again, reused) = execute(&vault, &profile, &provider, &input)?;
        assert!(reused.reused_result);
        assert_eq!(again, draft);
        assert_eq!(provider.calls().len(), calls);
        Ok(())
    }

    #[test]
    fn digest_one_shot_resolves_chunk_evidence() -> TestResult {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path().join("vault"), "Europe/Paris")?;
        let input = input(vec![chunk(&format!("{PDF_ID}:p1"), PDF_ID, "pdf_page", paragraph(1))]);
        let provider = DigestProvider::default();
        let (draft, report) = execute(&vault, &profile(128_000)?, &provider, &input)?;
        assert_eq!(report.mode, AiExecutionMode::OneShot);
        assert_eq!(provider.calls(), vec![DIGEST_PROMPT_VERSION.to_owned()]);
        assert_eq!(draft.items[0].evidence[0].resource_id, PDF_ID);
        assert_eq!(draft.items[0].evidence[0].page_number, Some(1));
        Ok(())
    }

    fn map_items(strategy: &DigestStrategy) -> Result<Vec<AiWorkItem>, AiError> {
        strategy.map_items(&serde_json::Value::Null)
    }

    fn fragment_value(
        identity: &FragmentIdentity,
        chunk_id: &str,
        quote: Option<&str>,
    ) -> serde_json::Value {
        serde_json::json!({
            "schema_version": 2,
            "fragment_id": identity.fragment_id,
            "work_unit_id": identity.work_unit_id,
            "input_chunk_ids": identity.input_chunk_ids,
            "items": [{
                "id": "a", "kind": "summary", "subtype": null, "content": "Synthèse.",
                "topic_ids": [], "evidence": [{"chunk_id": chunk_id, "quote_or_excerpt": quote}],
                "latex": null, "explanation": null, "purposes": ["understand"],
                "importance": "important", "presentation": {"compact": null, "detailed": null},
                "origin": {"type": "source_extracted", "derived_from_item_ids": [], "instruction_ref": null}
            }]
        })
    }

    #[test]
    fn map_results_must_cite_exactly_the_transmitted_text() -> TestResult {
        let text_chunk = format!("{TEXT_ID}:text");
        let strategy = DigestStrategy::new(
            input(vec![chunk(&text_chunk, TEXT_ID, "text_file", paragraph(1))]),
            0.0,
        )?;
        let items = map_items(&strategy)?;
        let identity = DigestStrategy::map_identity(&items)?;
        let context = AiStageContext { unit_id: "map-test", input: AiStageInput::Map(&items) };

        let exact = fragment_value(&identity, &text_chunk, Some("La dérivée mesure"));
        assert!(strategy.accept_stage_result(&context, exact).is_ok());
        let invented = fragment_value(&identity, &text_chunk, Some("Une citation inventée"));
        assert!(strategy.accept_stage_result(&context, invented).is_err());
        let missing_quote = fragment_value(&identity, &text_chunk, None);
        assert!(strategy.accept_stage_result(&context, missing_quote).is_err());
        Ok(())
    }

    #[test]
    fn reduce_cannot_introduce_evidence_absent_from_its_children() -> TestResult {
        let pdf_chunk = format!("{PDF_ID}:p1");
        let strategy = DigestStrategy::new(
            input(vec![chunk(&pdf_chunk, PDF_ID, "pdf_page", paragraph(1))]),
            0.0,
        )?;
        let items = map_items(&strategy)?;
        let map_identity = DigestStrategy::map_identity(&items)?;
        let map_context = AiStageContext { unit_id: "map", input: AiStageInput::Map(&items) };
        let child = strategy.accept_stage_result(
            &map_context,
            fragment_value(&map_identity, &pdf_chunk, Some("La dérivée")),
        )?;
        let children = vec![
            AiStageResult { id: "c1".to_owned(), value: child.clone() },
            AiStageResult { id: "c2".to_owned(), value: child },
        ];
        let fragments = child_fragments(&children)?;
        let identity = DigestStrategy::reduce_identity(&fragments);
        let context = AiStageContext { unit_id: "reduce", input: AiStageInput::Reduce(&children) };

        let kept = fragment_value(&identity, &pdf_chunk, Some("La dérivée"));
        assert!(strategy.accept_stage_result(&context, kept).is_ok());
        let changed = fragment_value(&identity, &pdf_chunk, Some("La dérivée mesure"));
        assert!(strategy.accept_stage_result(&context, changed).is_err());
        Ok(())
    }

    #[test]
    fn oversized_items_split_at_semantic_boundaries_with_bounded_overlap() -> TestResult {
        let pdf_chunk = format!("{PDF_ID}:p1");
        let content = (1..=4).map(paragraph).collect::<String>();
        let strategy = DigestStrategy::new(
            input(vec![chunk(&pdf_chunk, PDF_ID, "pdf_page", content.clone())]),
            0.0,
        )?;
        let item = map_items(&strategy)?.remove(0);
        let pieces = strategy.split_oversized_item(&item)?.ok_or("subdivision attendue")?;
        assert_eq!(pieces.len(), 2);
        let first = item_payload(&pieces[0])?;
        let second = item_payload(&pieces[1])?;
        let first_own = &first.segments[0];
        let second_own =
            second.segments.iter().find(|segment| !segment.overlap).ok_or("contenu")?;
        assert_eq!(first_own.start_byte, 0);
        assert_eq!(first_own.end_byte, second_own.start_byte);
        assert_eq!(second_own.end_byte, content.len());
        assert_eq!(format!("{}{}", first_own.text, second_own.text), content);
        let overlap = second.segments.iter().find(|segment| segment.overlap).ok_or("overlap")?;
        assert_eq!(overlap.end_byte, first_own.end_byte);
        assert!(overlap.text.len() <= first_own.text.len() / OVERLAP_DIVISOR);
        // Les identifiants restent stables et distincts du chunk entier.
        assert_ne!(pieces[0].id, pieces[1].id);
        assert!(pieces.iter().all(|piece| piece.id.starts_with(&pdf_chunk)));

        // Subdivisions successives : le contexte hérité reste borné au quart du
        // contenu propre de chaque morceau, sinon la subdivision ne converge pas.
        let mut current = pieces[1].clone();
        for _ in 0..4 {
            let Some(mut pieces) = strategy.split_oversized_item(&current)? else {
                break;
            };
            for piece in &pieces {
                let payload = item_payload(piece)?;
                let own = payload.segments.iter().find(|segment| !segment.overlap).ok_or("own")?;
                let overlap_len = payload
                    .segments
                    .iter()
                    .filter(|segment| segment.overlap)
                    .map(|segment| segment.text.len())
                    .sum::<usize>();
                assert!(overlap_len <= own.text.len() / OVERLAP_DIVISOR);
            }
            current = pieces.remove(0);
        }
        Ok(())
    }
}
