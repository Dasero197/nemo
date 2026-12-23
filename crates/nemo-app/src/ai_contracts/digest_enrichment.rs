//! Contrats de validation de la passe séparée d'enrichissement pédagogique hors sources.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::MAX_MODEL_RESPONSE_BYTES;
use super::{
    DIGEST_ENRICHMENT_SCHEMA_VERSION, DigestImportance, DigestItem, DigestItemKind,
    DigestItemOrigin, DigestItemPresentation, DigestOriginType, DigestPurpose, DigestReviewState,
    LlmError,
};
use nemo_ai::unwrap_model_outcome;
use nemo_domain::digest::{has_forbidden_control_char, validate_short_label};

const MAX_ENRICHMENT_ITEMS: usize = 100;
const MAX_ENRICHMENT_CONTENT_CHARS: usize = 20_000;
const MAX_ENRICHMENT_ID_CHARS: usize = 128;

/// Proposition d'élément complémentaire généré hors des sources.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestEnrichmentItem {
    pub id: String,
    pub kind: DigestItemKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtype: Option<String>,
    pub content: String,
    pub topic_ids: Vec<String>,
    pub derived_from_item_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instruction_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explanation: Option<String>,
    pub purposes: Vec<DigestPurpose>,
    pub importance: DigestImportance,
    pub presentation: DigestItemPresentation,
}

/// Lot retourné par la passe séparée d'enrichissement pédagogique.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestEnrichmentBatch {
    pub schema_version: u32,
    pub items: Vec<DigestEnrichmentItem>,
}

impl DigestEnrichmentBatch {
    /// Parse et valide strictement les compléments en les rattachant aux items sources.
    pub fn parse_and_validate(
        raw_json: &str,
        source_items: &[DigestItem],
        allowed_topic_ids: &[String],
    ) -> Result<Self, LlmError> {
        if raw_json.len() > MAX_MODEL_RESPONSE_BYTES {
            return Err(LlmError::InvalidResult(format!(
                "la réponse d'enrichissement dépasse la limite de {MAX_MODEL_RESPONSE_BYTES} octets"
            )));
        }
        let allowed_input_refs =
            source_items.iter().map(|item| item.id.clone()).collect::<Vec<_>>();
        let unwrapped = unwrap_model_outcome(raw_json, &allowed_input_refs)?;
        let raw_json = unwrapped.as_deref().unwrap_or(raw_json);
        let mut value: serde_json::Value = serde_json::from_str(raw_json).map_err(|error| {
            LlmError::InvalidResult(format!("JSON d'enrichissement non conforme : {error}"))
        })?;
        nemo_domain::digest::strip_invisible_format_from_display_text(&mut value);
        let batch: Self = serde_json::from_value(value).map_err(|error| {
            LlmError::InvalidResult(format!("JSON d'enrichissement non conforme : {error}"))
        })?;
        batch.validate(source_items, allowed_topic_ids)?;
        Ok(batch)
    }

    pub fn validate(
        &self,
        source_items: &[DigestItem],
        allowed_topic_ids: &[String],
    ) -> Result<(), LlmError> {
        if self.schema_version != DIGEST_ENRICHMENT_SCHEMA_VERSION {
            return Err(LlmError::InvalidResult(format!(
                "schema_version d'enrichissement {} non prise en charge (attendu {})",
                self.schema_version, DIGEST_ENRICHMENT_SCHEMA_VERSION
            )));
        }
        if self.items.len() > MAX_ENRICHMENT_ITEMS {
            return Err(LlmError::InvalidResult(format!(
                "l'enrichissement ne peut pas dépasser {MAX_ENRICHMENT_ITEMS} éléments"
            )));
        }
        let source_ids = source_items
            .iter()
            .filter(|item| item.effective_origin_type() != DigestOriginType::AiEnriched)
            .map(|item| item.id.as_str())
            .collect::<HashSet<_>>();
        let allowed_topics = allowed_topic_ids.iter().map(String::as_str).collect::<HashSet<_>>();
        let mut seen_ids = HashSet::with_capacity(self.items.len());

        for item in &self.items {
            if item.id.trim().is_empty()
                || item.id.chars().count() > MAX_ENRICHMENT_ID_CHARS
                || !seen_ids.insert(item.id.as_str())
                || source_ids.contains(item.id.as_str())
            {
                return Err(LlmError::InvalidResult(format!(
                    "identifiant d'enrichissement vide, dupliqué ou en collision : `{}`",
                    item.id
                )));
            }
            if let Some(subtype) = item.subtype.as_deref() {
                validate_short_label(subtype, 64, "subtype", &item.id)
                    .map_err(super::digest::invalid_digest)?;
            }
            if let Some(instruction_ref) = item.instruction_ref.as_deref() {
                validate_short_label(
                    instruction_ref,
                    MAX_ENRICHMENT_ID_CHARS,
                    "instruction_ref",
                    &item.id,
                )
                .map_err(super::digest::invalid_digest)?;
            }
            if item.content.trim().is_empty()
                || item.content.chars().count() > MAX_ENRICHMENT_CONTENT_CHARS
                || has_forbidden_control_char(&item.content)
            {
                return Err(LlmError::InvalidResult(format!(
                    "contenu d'enrichissement vide, trop long ou contenant un caractère de \
                     contrôle pour `{}`",
                    item.id
                )));
            }
            for (field, value) in [("latex", &item.latex), ("explanation", &item.explanation)] {
                if value.as_deref().is_some_and(has_forbidden_control_char) {
                    return Err(LlmError::InvalidResult(format!(
                        "le champ {field} de l'enrichissement `{}` contient un caractère de \
                         contrôle interdit",
                        item.id
                    )));
                }
            }
            if item.derived_from_item_ids.is_empty() || item.derived_from_item_ids.len() > 32 {
                return Err(LlmError::InvalidResult(format!(
                    "l'enrichissement `{}` doit référencer entre 1 et 32 éléments source",
                    item.id
                )));
            }
            let mut seen_derived = HashSet::with_capacity(item.derived_from_item_ids.len());
            for derived_id in &item.derived_from_item_ids {
                if !seen_derived.insert(derived_id.as_str())
                    || !source_ids.contains(derived_id.as_str())
                {
                    return Err(LlmError::InvalidResult(format!(
                        "l'enrichissement `{}` référence un élément source absent ou dupliqué : `{derived_id}`",
                        item.id
                    )));
                }
            }
            if item.topic_ids.len() > 32 {
                return Err(LlmError::InvalidResult(format!(
                    "trop de topics pour l'enrichissement `{}`",
                    item.id
                )));
            }
            let mut seen_topics = HashSet::with_capacity(item.topic_ids.len());
            for topic_id in &item.topic_ids {
                if !seen_topics.insert(topic_id.as_str())
                    || !allowed_topics.contains(topic_id.as_str())
                {
                    return Err(LlmError::InvalidResult(format!(
                        "topic absent ou dupliqué dans l'enrichissement `{}` : `{topic_id}`",
                        item.id
                    )));
                }
            }
            if item.kind == DigestItemKind::Formula
                && (item.latex.as_deref().is_none_or(|value| value.trim().is_empty())
                    || item.explanation.as_deref().is_none_or(|value| value.trim().is_empty()))
            {
                return Err(LlmError::InvalidResult(format!(
                    "la formule enrichie `{}` exige latex et explanation",
                    item.id
                )));
            }
            if item.purposes.is_empty() || item.purposes.len() > 5 {
                return Err(LlmError::InvalidResult(format!(
                    "l'enrichissement `{}` doit déclarer entre 1 et 5 finalités",
                    item.id
                )));
            }
            let mut purposes = HashSet::with_capacity(item.purposes.len());
            if item.purposes.iter().any(|purpose| !purposes.insert(*purpose)) {
                return Err(LlmError::InvalidResult(format!(
                    "finalité dupliquée dans l'enrichissement `{}`",
                    item.id
                )));
            }
            for (field, value, max_chars) in [
                ("compact", item.presentation.compact.as_deref(), 4_000_usize),
                ("detailed", item.presentation.detailed.as_deref(), MAX_ENRICHMENT_CONTENT_CHARS),
            ] {
                if let Some(value) = value
                    && (value.trim().is_empty()
                        || value.chars().count() > max_chars
                        || has_forbidden_control_char(value))
                {
                    return Err(LlmError::InvalidResult(format!(
                        "représentation {field} invalide pour l'enrichissement `{}`",
                        item.id
                    )));
                }
            }
        }
        Ok(())
    }

    /// Convertit les enrichissements validés en `DigestItem` marqués `ai_enriched`,
    /// sans aucune preuve documentaire et en attente de revue.
    #[must_use]
    pub fn into_digest_items(self, default_instruction_ref: Option<&str>) -> Vec<DigestItem> {
        self.items
            .into_iter()
            .enumerate()
            .map(|(index, item)| DigestItem {
                id: format!("digest-enrich-{:06}", index.saturating_add(1)),
                kind: item.kind,
                subtype: item.subtype,
                content: item.content,
                review_state: DigestReviewState::NeedsReview,
                topic_ids: item.topic_ids,
                evidence: Vec::new(),
                latex: item.latex,
                explanation: item.explanation,
                purposes: item.purposes,
                importance: Some(item.importance),
                presentation: Some(item.presentation),
                origin: Some(DigestItemOrigin {
                    origin_type: DigestOriginType::AiEnriched,
                    derived_from_item_ids: item.derived_from_item_ids,
                    instruction_ref: item
                        .instruction_ref
                        .or_else(|| default_instruction_ref.map(str::to_owned)),
                }),
            })
            .collect()
    }
}
