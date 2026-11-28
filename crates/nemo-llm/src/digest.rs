//! Modèles et validation métier des éléments et brouillons Digest.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::contracts::MAX_DIGEST_RESPONSE_BYTES;
use crate::provenance::{
    DigestEvidence, DigestEvidenceSource, SourceMap, build_source_map, validate_evidence,
};
use crate::{
    DIGEST_SCHEMA_VERSION, LEGACY_DIGEST_SCHEMA_VERSION, LlmError, supports_digest_schema_version,
};

const MAX_DIGEST_ITEMS: usize = 500;
const MAX_ITEM_ID_CHARS: usize = 128;
const MAX_ITEM_CONTENT_CHARS: usize = 20_000;
const MAX_TOPIC_IDS: usize = 32;
const MAX_EVIDENCE_PER_ITEM: usize = 32;

/// Types de contenu prévus par le contrat Nemo Digest v2.
/// Les valeurs historiques de v1 restent désérialisables.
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
                "schema_version {} non prise en charge (versions prises en charge : {}, {})",
                self.schema_version, LEGACY_DIGEST_SCHEMA_VERSION, DIGEST_SCHEMA_VERSION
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
            if self.schema_version == DIGEST_SCHEMA_VERSION {
                validate_v2_pedagogy(item)?;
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
