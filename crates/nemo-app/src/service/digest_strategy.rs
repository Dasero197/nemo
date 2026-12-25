//! Stratégie Digest exécutée par `nemo_ai::AiExecutionEngine`.
//!
//! Le Digest ne décide plus de son mode d'exécution ni de ses budgets : il
//! décrit sa sémantique (prompts One-Shot, Map et Reduce, unités de travail,
//! validation des preuves, assemblage final) et `nemo-ai` choisit entre
//! One-Shot et Map/Reduce, regroupe ou subdivise les unités, checkpointe chaque
//! étape validée et reprend une opération interrompue.

use super::strategy_error::ai_error;
use super::*;
use crate::ai_contracts::{
    DIGEST_FRAGMENT_PROMPT_VERSION, DigestFragment, DigestFragmentEvidence, DigestFragmentItem,
    digest_fragment_schema,
};
use crate::digest::segmentation::{self, overlap_start, split_point};
use crate::digest::{DIGEST_REDUCE_PROMPT_VERSION, DigestDetailLevel};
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
    "digest-v6+map-fragment-v4+reduce-fragment-v5+strategy-2";
const MAP_PROMPT: &str = include_str!("../../../../prompts/digest-map-fragment-v4.md");
const REDUCE_PROMPT: &str = include_str!("../../../../prompts/digest-reduce-fragment-v5.md");
/// Code d'échec d'un digest dont le résultat final ne contient aucun élément : reprendre
/// rejouerait les mêmes unités validées et échouerait à l'identique.
pub(crate) const EMPTY_DIGEST_FAILURE_CODE: &str = "digest_empty";
/// Raison affichée pour un run dont le résultat était vide : le reprendre ne changerait rien.
pub(crate) const EMPTY_DIGEST_UNRESUMABLE_REASON: &str = "le résultat était vide : le reprendre rejouerait le même résultat ; vérifie les sources avec `nemo doc list`, puis relance avec `nemo digest run <séance> --abandon`";
/// Message de cet échec ; il nomme la sortie.
pub(crate) const EMPTY_DIGEST_MESSAGE: &str = "le modèle n'a extrait aucun élément pédagogique des sources ; vérifie-les avec `nemo doc list`, précise au besoin `--instructions`, puis relance avec `nemo digest run <séance> --abandon` (reprendre le run rejouerait le même résultat vide)";
/// Début du message d'un digest vide parce que la source n'a confirmé aucun des éléments
/// extraits : les motifs suivent.
pub(crate) const UNCONFIRMED_DIGEST_PREFIX: &str =
    "le modèle a extrait des éléments, mais la source n'en confirme aucun : ";
/// Fin de ce message ; elle nomme la sortie.
const UNCONFIRMED_DIGEST_TAIL: &str = " ; vérifie les sources avec `nemo doc list`, précise au besoin `--instructions`, puis relance avec `nemo digest run <séance> --abandon` (reprendre le run rejouerait le même résultat vide)";
/// Nombre de motifs d'écart cités dans le message d'un digest vide.
const UNCONFIRMED_CAUSES_SHOWN: usize = 3;
/// Clé du résultat final qui porte les motifs des éléments écartés par les unités Map.
pub(crate) const FINAL_DROPPED_KEY: &str = "dropped";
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
        let allowed_refs = self
            .evidence_sources
            .iter()
            .map(|source| source.resource_id.clone())
            .collect::<Vec<_>>();
        let unwrapped =
            nemo_ai::unwrap_model_outcome(&resolved, &allowed_refs).map_err(ai_error)?;
        let has_no_item =
            serde_json::from_str::<serde_json::Value>(unwrapped.as_deref().unwrap_or(&resolved))
                .ok()
                .and_then(|body| {
                    body.get("items").and_then(serde_json::Value::as_array).map(Vec::is_empty)
                })
                == Some(true);
        if has_no_item {
            return Err(AiError::InvalidResult(EMPTY_DIGEST_MESSAGE.to_owned()));
        }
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
        let mut fragment = fragment;
        self.retain_confirmed_evidence(&mut fragment, &segments);
        validate_fragment_topics(&fragment).map_err(ai_error)?;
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
        // Reduce ne réécrit pas ce que les unités Map ont écarté : il le transmet.
        let mut fragment = fragment;
        fragment.dropped =
            children.iter().flat_map(|child| child.dropped.iter().cloned()).collect();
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
                self.check_map_evidence(&item.id, evidence, segments)?;
            }
        }
        Ok(())
    }

    fn check_map_evidence(
        &self,
        item_id: &str,
        evidence: &DigestFragmentEvidence,
        segments: &HashMap<String, Vec<String>>,
    ) -> Result<(), AiError> {
        let chunk_id = &evidence.chunk_id;
        match self.evidence_fault(evidence, segments) {
            None => Ok(()),
            Some(EvidenceFault::UnknownChunk) => self.chunk(chunk_id).map(|_| ()),
            Some(EvidenceFault::NotTransmitted) => Err(AiError::InvalidResult(format!(
                "la preuve de `{item_id}` cite un chunk non transmis : `{chunk_id}`"
            ))),
            Some(EvidenceFault::InexactQuote) => Err(AiError::InvalidResult(format!(
                "l'extrait de preuve de `{item_id}` n'est pas une citation exacte du chunk `{chunk_id}`"
            ))),
            Some(EvidenceFault::QuoteRequired) => Err(AiError::InvalidResult(format!(
                "la preuve texte de `{item_id}` pour le chunk `{chunk_id}` exige un extrait exact"
            ))),
            Some(EvidenceFault::NoLocator) => Err(AiError::InvalidResult(format!(
                "la preuve de `{item_id}` pour le chunk `{chunk_id}` doit fournir un extrait exact ou un localisateur"
            ))),
        }
    }

    /// Ce que la source ne confirme pas dans une preuve Map, `None` si elle est confirmée.
    fn evidence_fault(
        &self,
        evidence: &DigestFragmentEvidence,
        segments: &HashMap<String, Vec<String>>,
    ) -> Option<EvidenceFault> {
        let Ok(chunk) = self.chunk(&evidence.chunk_id) else {
            return Some(EvidenceFault::UnknownChunk);
        };
        let Some(texts) = segments.get(&evidence.chunk_id) else {
            return Some(EvidenceFault::NotTransmitted);
        };
        match evidence.quote_or_excerpt.as_deref() {
            Some(quote) if texts.iter().any(|text| text.contains(quote)) => None,
            Some(_) => Some(EvidenceFault::InexactQuote),
            None if chunk.source_format == "text_file" => Some(EvidenceFault::QuoteRequired),
            None if has_stable_locator(chunk) => None,
            None => Some(EvidenceFault::NoLocator),
        }
    }

    /// Écarte les preuves que la source ne confirme pas (citation inexacte ou absente d'un
    /// fichier texte, qui n'a pas d'autre localisateur), puis les éléments restés sans preuve
    /// (un fragment Map ne lie pas ses éléments entre eux) : une seule citation approximative
    /// ne fait plus échouer toute l'unité Map, donc tout le digest. Chaque écart laisse un motif
    /// dans `fragment.dropped`, pour que l'utilisateur sache ce qui manque. Ce qui est conservé
    /// passe ensuite `validate_map_evidence`, sans exception.
    fn retain_confirmed_evidence(
        &self,
        fragment: &mut DigestFragment,
        segments: &HashMap<String, Vec<String>>,
    ) {
        let mut dropped = Vec::new();
        for item in &mut fragment.items {
            let mut faults = Vec::new();
            item.evidence.retain(|evidence| match self.evidence_fault(evidence, segments) {
                None => true,
                Some(fault) => {
                    faults.push(fault.reason());
                    false
                }
            });
            if faults.is_empty() {
                continue;
            }
            let subject = content_excerpt(&item.content);
            let reasons = distinct(&faults);
            dropped.push(crate::ai_contracts::bounded_cause(&if item.evidence.is_empty() {
                format!("élément « {subject} » écarté : {reasons}")
            } else {
                format!("preuve écartée de l'élément « {subject} » : {reasons}")
            }));
        }
        fragment.items.retain(|item| !item.evidence.is_empty());
        if !dropped.is_empty() {
            tracing::warn!(dropped = dropped.len(), "unité Map : preuves non confirmées écartées");
        }
        fragment.dropped = dropped;
    }

    /// Convertit le fragment racine en digest : les preuves par chunk sont
    /// résolues en ressource, page ou intervalle temporel.
    fn draft_from_fragment(&self, fragment: &DigestFragment) -> Result<DigestDraft, AiError> {
        if fragment.items.is_empty() {
            return Err(AiError::InvalidResult(empty_fragment_message(&fragment.dropped)));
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
        let (draft, dropped) = match stage_value(&root.value)? {
            DigestStageValue::Draft { draft } => (draft, Vec::new()),
            DigestStageValue::Fragment { fragment } => {
                (self.draft_from_fragment(&fragment)?, fragment.dropped)
            }
        };
        validate_digest_topics(&draft).map_err(ai_error)?;
        let mut value = serde_json::to_value(&draft).map_err(|error| {
            AiError::Strategy(format!("sérialisation du digest final : {error}"))
        })?;
        // Le résultat final garde ce que les unités Map ont écarté : un run repris ou réutilisé
        // le retrouve sans rejouer les unités.
        if !dropped.is_empty()
            && let Some(object) = value.as_object_mut()
        {
            object.insert(FINAL_DROPPED_KEY.to_owned(), serde_json::json!(dropped));
        }
        Ok(value)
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
        let first_end = own
            .start_byte
            .checked_add(split)
            .ok_or_else(|| AiError::Strategy("décalage de découpe hors limites".to_owned()))?;
        let first = segment_of(chunk, own.start_byte, first_end, false, &own.boundary_before)?;
        let second = segment_of(chunk, first_end, own.end_byte, false, boundary.as_str())?;
        let mut second_segments = Vec::with_capacity(2);
        if let Some(overlap_start) = overlap_start(&first.text, first.text.len() / OVERLAP_DIVISOR)
        {
            second_segments.push(segment_of(
                chunk,
                own.start_byte.checked_add(overlap_start).ok_or_else(|| {
                    AiError::Strategy("décalage de découpe hors limites".to_owned())
                })?,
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
                    overlap.start_byte.checked_add(start).ok_or_else(|| {
                        AiError::Strategy("décalage de découpe hors limites".to_owned())
                    })?,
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

/// Ce qu'une source ne confirme pas dans une preuve citée par le modèle.
enum EvidenceFault {
    UnknownChunk,
    NotTransmitted,
    InexactQuote,
    QuoteRequired,
    NoLocator,
}

impl EvidenceFault {
    fn reason(&self) -> &'static str {
        match self {
            Self::UnknownChunk | Self::NotTransmitted => {
                "la preuve cite un passage que le modèle n'a pas reçu"
            }
            Self::InexactQuote => "la citation ne se retrouve pas exactement dans la source",
            Self::QuoteRequired => "un fichier texte exige une citation exacte, absente ici",
            Self::NoLocator => "ni citation exacte ni page ni repère de temps",
        }
    }
}

/// Début du texte d'un élément, sur une ligne, pour le nommer à l'utilisateur.
fn content_excerpt(content: &str) -> String {
    const MAX_CHARS: usize = 60;
    let line = content.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(MAX_CHARS) {
        Some((end, _)) => format!("{}…", line[..end].trim_end()),
        None => line,
    }
}

/// Motifs sans doublon, dans l'ordre, séparés par « ; ».
fn distinct(reasons: &[&str]) -> String {
    let mut seen: Vec<&str> = Vec::new();
    for reason in reasons {
        if !seen.contains(reason) {
            seen.push(reason);
        }
    }
    seen.join(" ; ")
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

/// Message d'un digest sans élément : si les unités Map avaient extrait des éléments que la
/// source ne confirme pas, il en donne les premiers motifs au lieu de dire que le modèle n'a
/// rien extrait.
fn empty_fragment_message(dropped: &[String]) -> String {
    if dropped.is_empty() {
        return EMPTY_DIGEST_MESSAGE.to_owned();
    }
    let mut shown = dropped
        .iter()
        .take(UNCONFIRMED_CAUSES_SHOWN)
        .map(|cause| cause.trim_end_matches('.').to_owned())
        .collect::<Vec<_>>()
        .join(" ; ");
    if dropped.len() > UNCONFIRMED_CAUSES_SHOWN {
        let rest = dropped.len() - UNCONFIRMED_CAUSES_SHOWN;
        shown.push_str(&format!(" ; et {rest} autre{}", if rest > 1 { "s" } else { "" }));
    }
    format!("{UNCONFIRMED_DIGEST_PREFIX}{shown}{UNCONFIRMED_DIGEST_TAIL}")
}

/// Vrai si l'erreur finale de la génération est le refus « digest vide ». Le
/// code d'échec du run se déduit de l'erreur elle-même, jamais d'un état
/// partagé : une erreur de transport survenue après une tentative vide ne
/// rend pas le run non reprenable.
pub(crate) fn is_empty_digest_error(error: &AppError) -> bool {
    matches!(
        error,
        AppError::Llm(nemo_ai::LlmError::InvalidResult(message))
            if message == EMPTY_DIGEST_MESSAGE
                || message.starts_with(UNCONFIRMED_DIGEST_PREFIX)
    )
}

#[cfg(test)]
#[path = "digest_strategy_tests.rs"]
mod tests;
