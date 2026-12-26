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
    /// Motif de chaque suggestion écartée car invalide, dans l'ordre de la réponse : le lot
    /// reste utilisable, mais l'utilisateur doit savoir pourquoi il est plus court (ou vide).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dropped: Vec<String>,
}

impl TopicSuggestionDraft {
    /// Parse une réponse stricte, écarte les suggestions invalides une à une (une seule
    /// suggestion mal formée ne fait plus échouer, ni perdre, tout le lot) et contrôle ce qui
    /// reste : topics autorisés et preuves présentes dans le paquet.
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
            LlmError::InvalidResponse(format!(
                "JSON de suggestions non conforme : {}",
                super::model_json_error(&error)
            ))
        })?;
        // `dropped` est produit par Nemo seul : ce que le modèle y met est ignoré.
        draft.dropped.clear();
        draft.strip_invisible_text();
        draft.retain_valid_suggestions(sources, allowed_topic_ids)?;
        draft.validate(sources, allowed_topic_ids)?;
        Ok(draft)
    }

    /// Retire du label et de la raison les caractères invisibles (trait d'union conditionnel,
    /// largeur nulle...) : une réponse déjà payée n'est pas refusée pour si peu.
    fn strip_invisible_text(&mut self) {
        for suggestion in &mut self.suggestions {
            suggestion.new_topic_label =
                suggestion.new_topic_label.as_deref().map(nemo_domain::strip_invisible_format);
            suggestion.reason = nemo_domain::strip_invisible_format(&suggestion.reason);
        }
    }

    /// Écarte chaque suggestion qui ne respecte pas le contrat, avec une trace du motif : les
    /// preuves que la source ne confirme pas (horodatage ou page inventés par le modèle)
    /// d'abord, puis les suggestions restées sans preuve ou invalides (topic hors du cours,
    /// cible déjà proposée, label, confiance, raison). La première suggestion d'une cible est
    /// gardée. Les contrôles du lot entier (version, nombre) restent bloquants ; rien de ce
    /// qui est conservé n'échappe à la vérification de `validate`.
    fn retain_valid_suggestions(
        &mut self,
        sources: &[DigestEvidenceSource],
        allowed_topic_ids: &[String],
    ) -> Result<(), LlmError> {
        self.validate_batch_header()?;
        let source_map = nemo_domain::digest::DigestSourceMap::new(sources)
            .map_err(super::digest::invalid_digest)?;
        let allowed = allowed_topic_ids.iter().map(String::as_str).collect::<HashSet<_>>();
        let mut targets = HashSet::with_capacity(self.suggestions.len());
        let mut causes = Vec::new();
        let mut dropped_evidence = 0_usize;
        let mut kept = Vec::with_capacity(self.suggestions.len());
        for (index, mut suggestion) in std::mem::take(&mut self.suggestions).into_iter().enumerate()
        {
            let number = index + 1;
            let item_id = format!("topic-suggestion-{number}");
            let before = suggestion.evidence.len();
            suggestion
                .evidence
                .retain(|evidence| source_map.validate_evidence(&item_id, evidence).is_ok());
            dropped_evidence += before - suggestion.evidence.len();
            if before > 0 && suggestion.evidence.is_empty() {
                causes.push(format!(
                    "la suggestion {number} n'a aucune preuve confirmée par la source"
                ));
                continue;
            }
            match validate_suggestion(number, &suggestion, &source_map, &allowed, &targets) {
                Ok(target) => {
                    targets.insert(target);
                    kept.push(suggestion);
                }
                Err(error) => {
                    tracing::warn!(%error, "suggestion de topic invalide écartée");
                    causes.push(super::dropped_cause(&error));
                }
            }
        }
        self.suggestions = kept;
        if dropped_evidence > 0 || !causes.is_empty() {
            tracing::warn!(
                dropped_evidence,
                dropped_suggestions = causes.len(),
                "suggestions de topics : preuves ou suggestions invalides écartées"
            );
        }
        self.dropped.extend(causes);
        Ok(())
    }

    fn validate_batch_header(&self) -> Result<(), LlmError> {
        if self.schema_version != TOPIC_SUGGESTION_SCHEMA_VERSION {
            return Err(LlmError::InvalidResponse(format!(
                "schema_version topics {} non pris en charge (attendu {})",
                self.schema_version, TOPIC_SUGGESTION_SCHEMA_VERSION
            )));
        }
        // Une liste vide est un résultat valide : le prompt l'autorise quand aucun
        // rattachement n'est assez pertinent, et `retain_valid_suggestions` peut aussi la
        // produire en écartant toutes les suggestions.
        if self.suggestions.len() > MAX_TOPIC_SUGGESTIONS {
            return Err(LlmError::InvalidResponse(format!(
                "le modèle propose {} suggestions de notions, au-delà de la limite de \
                 {MAX_TOPIC_SUGGESTIONS}",
                self.suggestions.len()
            )));
        }
        Ok(())
    }

    pub fn validate(
        &self,
        sources: &[DigestEvidenceSource],
        allowed_topic_ids: &[String],
    ) -> Result<(), LlmError> {
        self.validate_batch_header()?;
        let source_map = nemo_domain::digest::DigestSourceMap::new(sources)
            .map_err(super::digest::invalid_digest)?;
        let allowed = allowed_topic_ids.iter().map(String::as_str).collect::<HashSet<_>>();
        let mut targets = HashSet::with_capacity(self.suggestions.len());
        for (index, suggestion) in self.suggestions.iter().enumerate() {
            let target =
                validate_suggestion(index + 1, suggestion, &source_map, &allowed, &targets)?;
            targets.insert(target);
        }
        Ok(())
    }
}

/// Contrôle une suggestion (`number` à partir de 1 sert aux messages) et renvoie sa cible,
/// qui ne doit pas figurer déjà dans `targets`.
fn validate_suggestion(
    number: usize,
    suggestion: &TopicSuggestionProposal,
    source_map: &nemo_domain::digest::DigestSourceMap<'_>,
    allowed: &HashSet<&str>,
    targets: &HashSet<String>,
) -> Result<String, LlmError> {
    let invalid = |message: String| Err(LlmError::InvalidResponse(message));
    let target = match (suggestion.topic_id.as_deref(), suggestion.new_topic_label.as_deref()) {
        (Some(topic_id), None) => {
            if !allowed.contains(topic_id) {
                return invalid(format!(
                    "la suggestion {number} référence un topic hors du cours autorisé"
                ));
            }
            format!("id:{topic_id}")
        }
        (None, Some(label)) => {
            if label.trim().is_empty() || label.chars().count() > MAX_TOPIC_SUGGESTION_LABEL_CHARS {
                return invalid(format!(
                    "label vide ou trop long dans la suggestion {number} (maximum \
                     {MAX_TOPIC_SUGGESTION_LABEL_CHARS} caractères)"
                ));
            }
            if nemo_domain::has_disallowed_text_char(label, false) {
                return invalid(format!(
                    "label de la suggestion {number} : caractère de contrôle interdit"
                ));
            }
            format!("label:{}", label.trim().to_lowercase())
        }
        _ => {
            return invalid(format!(
                "la suggestion {number} doit désigner un topic existant ou un nouveau label"
            ));
        }
    };
    if targets.contains(&target) {
        return invalid(format!("la suggestion {number} répète une cible déjà proposée"));
    }
    if !suggestion.confidence.is_finite() || !(0.0..=1.0).contains(&suggestion.confidence) {
        return invalid(format!("confiance invalide dans la suggestion {number}"));
    }
    if suggestion.reason.trim().is_empty()
        || suggestion.reason.chars().count() > MAX_TOPIC_SUGGESTION_REASON_CHARS
    {
        return invalid(format!(
            "raison vide ou trop longue dans la suggestion {number} (maximum \
             {MAX_TOPIC_SUGGESTION_REASON_CHARS} caractères)"
        ));
    }
    if nemo_domain::has_disallowed_text_char(&suggestion.reason, true) {
        return invalid(format!(
            "raison de la suggestion {number} : caractère de contrôle interdit"
        ));
    }
    if suggestion.evidence.is_empty() || suggestion.evidence.len() > MAX_TOPIC_SUGGESTION_EVIDENCE {
        return invalid(format!(
            "la suggestion {number} doit avoir entre 1 et {MAX_TOPIC_SUGGESTION_EVIDENCE} preuves"
        ));
    }
    for evidence in &suggestion.evidence {
        source_map
            .validate_evidence(&format!("topic-suggestion-{number}"), evidence)
            .map_err(super::digest::invalid_digest)?;
    }
    Ok(target)
}
