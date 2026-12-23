//! Contrat et validation des suggestions de rattachement aux topics.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::MAX_MODEL_RESPONSE_BYTES;
use super::{LlmError, TOPIC_SUGGESTION_SCHEMA_VERSION};
use nemo_ai::unwrap_model_outcome;
use nemo_domain::digest::{DigestEvidence, DigestEvidenceSource};

pub const MAX_TOPIC_SUGGESTIONS: usize = 100;
const MAX_TOPIC_SUGGESTION_REASON_CHARS: usize = 1_000;
const MAX_TOPIC_SUGGESTION_LABEL_CHARS: usize = 120;
pub const MAX_TOPIC_SUGGESTION_EVIDENCE: usize = 16;

/// Proposition de rattachement ou de création d'un topic, jamais appliquée automatiquement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopicSuggestionProposal {
    /// Identifiant UUID d'un topic existant autorisé dans le contexte, ou `None`.
    #[serde(default)]
    pub topic_id: Option<String>,
    /// Nouveau label proposé, ou `None` lorsque `topic_id` est renseigné.
    #[serde(default)]
    pub new_topic_label: Option<String>,
    pub confidence: f64,
    pub reason: String,
    pub evidence: Vec<DigestEvidence>,
}

/// Ensemble de propositions renvoyé par le modèle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopicSuggestionDraft {
    pub schema_version: u32,
    pub suggestions: Vec<TopicSuggestionProposal>,
}

impl TopicSuggestionDraft {
    /// Parse une réponse stricte et vérifie topics autorisés et preuves présentes dans le paquet.
    pub fn parse_and_validate(
        raw_json: &str,
        sources: &[DigestEvidenceSource],
        allowed_topic_ids: &[String],
    ) -> Result<Self, LlmError> {
        if raw_json.len() > MAX_MODEL_RESPONSE_BYTES {
            return Err(LlmError::InvalidResponse(
                "réponse de suggestions supérieure à la limite autorisée".to_owned(),
            ));
        }
        let allowed_input_refs =
            sources.iter().map(|source| source.resource_id.clone()).collect::<Vec<_>>();
        let unwrapped = unwrap_model_outcome(raw_json, &allowed_input_refs)?;
        let raw_json = unwrapped.as_deref().unwrap_or(raw_json);
        let mut draft: Self = serde_json::from_str(raw_json).map_err(|error| {
            LlmError::InvalidResponse(format!("JSON de suggestions non conforme : {error}"))
        })?;
        draft.retain_verified_evidence(sources)?;
        draft.validate(sources, allowed_topic_ids)?;
        Ok(draft)
    }

    /// Écarte les preuves que la source ne confirme pas (horodatage ou page
    /// inventés par le modèle), puis les suggestions restées sans preuve. Une
    /// seule preuve erronée ne fait plus échouer toute l'opération ; rien de ce
    /// qui est conservé n'échappe à la vérification.
    fn retain_verified_evidence(
        &mut self,
        sources: &[DigestEvidenceSource],
    ) -> Result<(), LlmError> {
        let source_map = nemo_domain::digest::DigestSourceMap::new(sources)
            .map_err(super::digest::invalid_digest)?;
        let mut dropped_evidence = 0_usize;
        for (index, suggestion) in self.suggestions.iter_mut().enumerate() {
            let item_id = format!("topic-suggestion-{}", index + 1);
            let before = suggestion.evidence.len();
            suggestion
                .evidence
                .retain(|evidence| source_map.validate_evidence(&item_id, evidence).is_ok());
            dropped_evidence += before - suggestion.evidence.len();
        }
        let before = self.suggestions.len();
        self.suggestions.retain(|suggestion| !suggestion.evidence.is_empty());
        let dropped_suggestions = before - self.suggestions.len();
        if dropped_evidence > 0 {
            tracing::warn!(
                dropped_evidence,
                dropped_suggestions,
                "suggestions de topics : preuves non confirmées par la source écartées"
            );
        }
        Ok(())
    }

    pub fn validate(
        &self,
        sources: &[DigestEvidenceSource],
        allowed_topic_ids: &[String],
    ) -> Result<(), LlmError> {
        if self.schema_version != TOPIC_SUGGESTION_SCHEMA_VERSION {
            return Err(LlmError::InvalidResponse(format!(
                "schema_version topics {} non pris en charge (attendu {})",
                self.schema_version, TOPIC_SUGGESTION_SCHEMA_VERSION
            )));
        }
        // Une liste vide est un résultat valide : le prompt l'autorise quand aucun
        // rattachement n'est assez pertinent, et `retain_verified_evidence` peut
        // aussi la produire en écartant toutes les preuves non confirmées.
        if self.suggestions.len() > MAX_TOPIC_SUGGESTIONS {
            return Err(LlmError::InvalidResponse(format!(
                "le modèle propose {} suggestions de notions, au-delà de la limite de \
                 {MAX_TOPIC_SUGGESTIONS}",
                self.suggestions.len()
            )));
        }
        let source_map = nemo_domain::digest::DigestSourceMap::new(sources)
            .map_err(super::digest::invalid_digest)?;
        let allowed = allowed_topic_ids.iter().map(String::as_str).collect::<HashSet<_>>();
        let mut unique_targets = HashSet::with_capacity(self.suggestions.len());
        for (index, suggestion) in self.suggestions.iter().enumerate() {
            if suggestion.topic_id.is_some() == suggestion.new_topic_label.is_some() {
                return Err(LlmError::InvalidResponse(format!(
                    "la suggestion {} doit désigner un topic existant ou un nouveau label",
                    index + 1
                )));
            }
            if let Some(topic_id) = suggestion.topic_id.as_deref() {
                if !allowed.contains(topic_id) {
                    return Err(LlmError::InvalidResponse(format!(
                        "la suggestion {} référence un topic hors du cours autorisé",
                        index + 1
                    )));
                }
                if !unique_targets.insert(format!("id:{topic_id}")) {
                    return Err(LlmError::InvalidResponse(format!(
                        "topic proposé plusieurs fois : `{topic_id}`"
                    )));
                }
            }
            if let Some(label) = suggestion.new_topic_label.as_deref() {
                if label.trim().is_empty()
                    || label.chars().count() > MAX_TOPIC_SUGGESTION_LABEL_CHARS
                    || nemo_domain::has_disallowed_text_char(label, false)
                {
                    return Err(LlmError::InvalidResponse(format!(
                        "label invalide dans la suggestion {}",
                        index + 1
                    )));
                }
                if !unique_targets.insert(format!("label:{}", label.trim().to_lowercase())) {
                    return Err(LlmError::InvalidResponse(format!(
                        "nouveau label proposé plusieurs fois : `{label}`"
                    )));
                }
            }
            if !suggestion.confidence.is_finite() || !(0.0..=1.0).contains(&suggestion.confidence) {
                return Err(LlmError::InvalidResponse(format!(
                    "confiance invalide dans la suggestion {}",
                    index + 1
                )));
            }
            if suggestion.reason.trim().is_empty()
                || suggestion.reason.chars().count() > MAX_TOPIC_SUGGESTION_REASON_CHARS
                || nemo_domain::has_disallowed_text_char(&suggestion.reason, true)
            {
                return Err(LlmError::InvalidResponse(format!(
                    "raison vide ou trop longue dans la suggestion {}",
                    index + 1
                )));
            }
            if suggestion.evidence.is_empty()
                || suggestion.evidence.len() > MAX_TOPIC_SUGGESTION_EVIDENCE
            {
                return Err(LlmError::InvalidResponse(format!(
                    "la suggestion {} doit avoir entre 1 et {MAX_TOPIC_SUGGESTION_EVIDENCE} preuves",
                    index + 1
                )));
            }
            for evidence in &suggestion.evidence {
                source_map
                    .validate_evidence(&format!("topic-suggestion-{}", index + 1), evidence)
                    .map_err(super::digest::invalid_digest)?;
            }
        }
        Ok(())
    }
}
