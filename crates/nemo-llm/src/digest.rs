//! Modèles et validation métier des éléments et brouillons Digest.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::contracts::MAX_DIGEST_RESPONSE_BYTES;
use crate::outcome::unwrap_model_outcome;
use crate::provenance::{
    DigestEvidence, DigestEvidenceSource, SourceMap, build_source_map, validate_evidence,
};
use crate::{
    DIGEST_SCHEMA_VERSION, LEGACY_DIGEST_SCHEMA_VERSION, LEGACY_DIGEST_V2_SCHEMA_VERSION, LlmError,
    supports_digest_schema_version,
};

const MAX_DIGEST_ITEMS: usize = 500;
const MAX_ITEM_ID_CHARS: usize = 128;
const MAX_ITEM_SUBTYPE_CHARS: usize = 64;
const MAX_ITEM_CONTENT_CHARS: usize = 20_000;
const MAX_TOPIC_IDS: usize = 32;
const MAX_DERIVED_FROM_IDS: usize = 32;
const MAX_EVIDENCE_PER_ITEM: usize = 32;

/// Types de contenu prévus par le contrat Nemo Digest v3.
/// Les valeurs historiques de v1 et v2 restent désérialisables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestItemKind {
    CourseOutline,
    Section,
    Summary,
    Definition,
    Formula,
    Example,
    Exercise,
    ProfessorEmphasis,
    Uncertainty,
    GlossaryEntry,
    FlashcardDraft,
    QuestionDraft,
    EssentialPoint,
    ComprehensionQuestion,
    Application,
    KeyCommand,
    Comparison,
    ExamGuidance,
    RevisionChecklist,
    Principle,
    Prerequisite,
    TheoremOrLaw,
    Assumption,
    ProofOutline,
    Algorithm,
    Procedure,
    WorkflowStep,
    CaseStudy,
    Counterexample,
    Analogy,
    Limitation,
    TradeOff,
    CommonPitfall,
}

/// Provenance épistémique d'un élément du Digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestOriginType {
    SourceExtracted,
    SourceSynthesized,
    AiEnriched,
    LegacyUnknown,
}

/// Bloc de provenance obligatoire à partir du schéma Digest v3.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestItemOrigin {
    #[serde(rename = "type")]
    pub origin_type: DigestOriginType,
    #[serde(default)]
    pub derived_from_item_ids: Vec<String>,
    #[serde(default)]
    pub instruction_ref: Option<String>,
}

/// Finalité pédagogique d'un élément du digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestPurpose {
    Memorize,
    Understand,
    Apply,
    Revise,
    PrepareExam,
}

/// Importance pédagogique, distincte du niveau de détail à l'export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestImportance {
    Essential,
    Important,
    Supplementary,
}

/// Reformulations facultatives d'un contenu canonique.
/// Elles ne remplacent jamais `DigestItem::content` et doivent rester fidèles aux preuves.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestItemPresentation {
    #[serde(default)]
    pub compact: Option<String>,
    #[serde(default)]
    pub detailed: Option<String>,
}

/// Un élément généré reste obligatoirement en attente de revue humaine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestReviewState {
    NeedsReview,
    Unsupported,
}

/// Élément de digest non approuvé.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestItem {
    pub id: String,
    pub kind: DigestItemKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtype: Option<String>,
    pub content: String,
    pub review_state: DigestReviewState,
    pub topic_ids: Vec<String>,
    pub evidence: Vec<DigestEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explanation: Option<String>,
    /// Intentions pédagogiques ; absent dans les digests historiques v1.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub purposes: Vec<DigestPurpose>,
    /// Importance documentée ; absente dans les digests historiques v1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub importance: Option<DigestImportance>,
    /// Variantes de détail facultatives ; absentes dans les digests historiques v1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<DigestItemPresentation>,
    /// Provenance v3 ; absente dans les digests historiques v1 et v2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<DigestItemOrigin>,
}

impl DigestItem {
    /// Retourne le type de provenance effectif (ou `LegacyUnknown` pour v1/v2).
    #[must_use]
    pub fn effective_origin_type(&self) -> DigestOriginType {
        self.origin.as_ref().map_or(DigestOriginType::LegacyUnknown, |origin| origin.origin_type)
    }
}

/// Sortie sémantique proposée par le LLM, jamais adoptée directement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestDraft {
    pub schema_version: u32,
    pub items: Vec<DigestItem>,
}

impl DigestDraft {
    /// Parse le JSON strict et refuse toute preuve absente du paquet de contexte.
    pub fn parse_and_validate(
        raw_json: &str,
        sources: &[DigestEvidenceSource],
    ) -> Result<Self, LlmError> {
        if raw_json.len() > MAX_DIGEST_RESPONSE_BYTES {
            return Err(LlmError::InvalidDigest(format!(
                "la réponse dépasse la limite de {MAX_DIGEST_RESPONSE_BYTES} octets"
            )));
        }
        let allowed_input_refs =
            sources.iter().map(|source| source.resource_id.clone()).collect::<Vec<_>>();
        let unwrapped = unwrap_model_outcome(raw_json, &allowed_input_refs)?;
        let raw_json = unwrapped.as_deref().unwrap_or(raw_json);
        let draft: Self = serde_json::from_str(raw_json).map_err(|error| {
            LlmError::InvalidDigest(format!("JSON non conforme au contrat : {error}"))
        })?;
        draft.validate(sources)?;
        Ok(draft)
    }

    /// Valide les limites, les états de revue et la provenance des éléments.
    pub fn validate(&self, sources: &[DigestEvidenceSource]) -> Result<(), LlmError> {
        if !supports_digest_schema_version(self.schema_version) {
            return Err(LlmError::InvalidDigest(format!(
                "schema_version {} non prise en charge (versions prises en charge : {}, {}, {})",
                self.schema_version,
                LEGACY_DIGEST_SCHEMA_VERSION,
                LEGACY_DIGEST_V2_SCHEMA_VERSION,
                DIGEST_SCHEMA_VERSION
            )));
        }
        if self.items.is_empty() || self.items.len() > MAX_DIGEST_ITEMS {
            return Err(LlmError::InvalidDigest(format!(
                "le nombre d'éléments doit être compris entre 1 et {MAX_DIGEST_ITEMS}"
            )));
        }

        let source_map = build_source_map(sources)?;
        let mut item_ids = HashSet::with_capacity(self.items.len());
        for item in &self.items {
            validate_item(item, &source_map, &mut item_ids)?;
            if self.schema_version >= LEGACY_DIGEST_V2_SCHEMA_VERSION {
                validate_v2_pedagogy(item)?;
            }
        }
        if self.schema_version == DIGEST_SCHEMA_VERSION {
            let item_origins = self
                .items
                .iter()
                .map(|item| (item.id.as_str(), item.effective_origin_type()))
                .collect::<HashMap<_, _>>();
            for item in &self.items {
                validate_v3_provenance(item, &item_origins)?;
            }
        }
        Ok(())
    }
}

fn validate_item(
    item: &DigestItem,
    sources: &SourceMap<'_>,
    item_ids: &mut HashSet<String>,
) -> Result<(), LlmError> {
    if item.id.trim().is_empty()
        || item.id.chars().count() > MAX_ITEM_ID_CHARS
        || !item_ids.insert(item.id.clone())
    {
        return Err(LlmError::InvalidDigest(format!(
            "identifiant d'élément vide, trop long ou dupliqué : `{}`",
            item.id
        )));
    }
    if let Some(subtype) = item.subtype.as_deref() {
        validate_optional_short_label(subtype, MAX_ITEM_SUBTYPE_CHARS, "subtype", &item.id)?;
    }
    if item.content.trim().is_empty() || item.content.chars().count() > MAX_ITEM_CONTENT_CHARS {
        return Err(LlmError::InvalidDigest(format!(
            "contenu vide ou trop long pour l'élément `{}`",
            item.id
        )));
    }
    if item.topic_ids.len() > MAX_TOPIC_IDS {
        return Err(LlmError::InvalidDigest(format!(
            "trop de topics pour l'élément `{}`",
            item.id
        )));
    }
    let mut topics = HashSet::with_capacity(item.topic_ids.len());
    for topic in &item.topic_ids {
        if topic.trim().is_empty()
            || topic.chars().count() > MAX_ITEM_ID_CHARS
            || !topics.insert(topic)
        {
            return Err(LlmError::InvalidDigest(format!(
                "topic vide ou dupliqué pour l'élément `{}`",
                item.id
            )));
        }
    }
    if item.evidence.len() > MAX_EVIDENCE_PER_ITEM {
        return Err(LlmError::InvalidDigest(format!(
            "trop de preuves pour l'élément `{}`",
            item.id
        )));
    }
    if item.kind == DigestItemKind::Formula
        && (item.latex.as_deref().is_none_or(|value| value.trim().is_empty())
            || item.explanation.as_deref().is_none_or(|value| value.trim().is_empty()))
    {
        return Err(LlmError::InvalidDigest(format!(
            "la formule `{}` exige latex et explanation",
            item.id
        )));
    }

    for evidence in &item.evidence {
        validate_evidence(&item.id, evidence, sources)?;
    }
    Ok(())
}

fn validate_v2_pedagogy(item: &DigestItem) -> Result<(), LlmError> {
    if item.purposes.is_empty() || item.purposes.len() > 5 {
        return Err(LlmError::InvalidDigest(format!(
            "l'élément `{}` doit déclarer entre 1 et 5 finalités pédagogiques",
            item.id
        )));
    }
    let mut purposes = HashSet::with_capacity(item.purposes.len());
    if item.purposes.iter().any(|purpose| !purposes.insert(*purpose)) {
        return Err(LlmError::InvalidDigest(format!(
            "finalité pédagogique dupliquée pour l'élément `{}`",
            item.id
        )));
    }
    if item.importance.is_none() {
        return Err(LlmError::InvalidDigest(format!(
            "importance pédagogique absente pour l'élément `{}`",
            item.id
        )));
    }
    let presentation = item.presentation.as_ref().ok_or_else(|| {
        LlmError::InvalidDigest(format!("objet presentation absent pour l'élément `{}`", item.id))
    })?;
    for (field, value, max_chars) in [
        ("compact", presentation.compact.as_deref(), 4_000_usize),
        ("detailed", presentation.detailed.as_deref(), MAX_ITEM_CONTENT_CHARS),
    ] {
        if let Some(value) = value {
            if value.trim().is_empty()
                || value.chars().count() > max_chars
                || value.chars().any(|character| {
                    character.is_control() && !matches!(character, '\n' | '\r' | '\t')
                })
            {
                return Err(LlmError::InvalidDigest(format!(
                    "représentation {field} vide, trop longue ou contenant des caractères de contrôle pour `{}`",
                    item.id
                )));
            }
        }
    }
    Ok(())
}

fn validate_v3_provenance(
    item: &DigestItem,
    item_origins: &HashMap<&str, DigestOriginType>,
) -> Result<(), LlmError> {
    let origin = item.origin.as_ref().ok_or_else(|| {
        LlmError::InvalidDigest(format!("objet origin absent pour l'élément `{}`", item.id))
    })?;
    if origin.origin_type == DigestOriginType::LegacyUnknown {
        return Err(LlmError::InvalidDigest(format!(
            "provenance legacy_unknown interdite en Digest v3 pour `{}`",
            item.id
        )));
    }
    if let Some(instruction_ref) = origin.instruction_ref.as_deref() {
        validate_optional_short_label(
            instruction_ref,
            MAX_ITEM_ID_CHARS,
            "instruction_ref",
            &item.id,
        )?;
    }
    validate_derived_ids(&item.id, &origin.derived_from_item_ids, item_origins)?;

    match origin.origin_type {
        DigestOriginType::SourceExtracted => {
            if item.evidence.is_empty() {
                return Err(LlmError::InvalidDigest(format!(
                    "l'élément source_extracted `{}` exige au moins une preuve documentaire valide",
                    item.id
                )));
            }
            if !origin.derived_from_item_ids.is_empty() {
                return Err(LlmError::InvalidDigest(format!(
                    "l'élément source_extracted `{}` ne doit pas déclarer de derived_from_item_ids",
                    item.id
                )));
            }
        }
        DigestOriginType::SourceSynthesized => {
            if item.evidence.is_empty() {
                return Err(LlmError::InvalidDigest(format!(
                    "l'élément source_synthesized `{}` exige au moins une preuve documentaire valide",
                    item.id
                )));
            }
        }
        DigestOriginType::AiEnriched => {
            if !item.evidence.is_empty() {
                return Err(LlmError::InvalidDigest(format!(
                    "l'élément ai_enriched `{}` ne doit pas contenir de preuve documentaire",
                    item.id
                )));
            }
            if item.review_state != DigestReviewState::NeedsReview {
                return Err(LlmError::InvalidDigest(format!(
                    "l'élément ai_enriched `{}` doit rester en état needs_review",
                    item.id
                )));
            }
            if origin.derived_from_item_ids.is_empty() && item.topic_ids.is_empty() {
                return Err(LlmError::InvalidDigest(format!(
                    "l'élément ai_enriched `{}` doit référencer au moins un item source ou un topic",
                    item.id
                )));
            }
        }
        DigestOriginType::LegacyUnknown => {}
    }
    Ok(())
}

pub(crate) fn validate_optional_short_label(
    value: &str,
    max_chars: usize,
    field: &str,
    item_id: &str,
) -> Result<(), LlmError> {
    if value.trim().is_empty()
        || value.chars().count() > max_chars
        || value.chars().any(char::is_control)
    {
        return Err(LlmError::InvalidDigest(format!(
            "champ {field} vide, trop long ou contenant des caractères de contrôle pour `{item_id}`"
        )));
    }
    Ok(())
}

fn validate_derived_ids(
    item_id: &str,
    derived_ids: &[String],
    item_origins: &HashMap<&str, DigestOriginType>,
) -> Result<(), LlmError> {
    if derived_ids.len() > MAX_DERIVED_FROM_IDS {
        return Err(LlmError::InvalidDigest(format!(
            "trop d'identifiants dérivés pour l'élément `{item_id}`"
        )));
    }
    let mut seen = HashSet::with_capacity(derived_ids.len());
    for derived_id in derived_ids {
        if derived_id.trim().is_empty()
            || derived_id.chars().count() > MAX_ITEM_ID_CHARS
            || derived_id == item_id
            || !seen.insert(derived_id.as_str())
        {
            return Err(LlmError::InvalidDigest(format!(
                "identifiant dérivé invalide, auto-référent ou dupliqué pour `{item_id}` : `{derived_id}`"
            )));
        }
        let Some(target_origin) = item_origins.get(derived_id.as_str()) else {
            return Err(LlmError::InvalidDigest(format!(
                "identifiant dérivé absent du digest pour `{item_id}` : `{derived_id}`"
            )));
        };
        if *target_origin == DigestOriginType::AiEnriched {
            return Err(LlmError::InvalidDigest(format!(
                "l'élément `{item_id}` ne peut pas dériver d'un autre complément ai_enriched `{derived_id}`"
            )));
        }
    }
    Ok(())
}
