//! Modèles et validation des preuves de provenance utilisées par Digest et Topics.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::DigestValidationError;

const MAX_EVIDENCE_QUOTE_CHARS: usize = 4_000;
/// Longueur maximale d'un identifiant fourni par le modèle cité dans un message d'erreur.
const MAX_QUOTED_IDENTIFIER_CHARS: usize = 80;

/// Identifiant coupé à une longueur raisonnable pour un message : un identifiant inventé par un
/// modèle peut être arbitrairement long.
fn shorten_identifier(identifier: &str) -> String {
    match identifier.char_indices().nth(MAX_QUOTED_IDENTIFIER_CHARS) {
        Some((end, _)) => format!("{}…", &identifier[..end]),
        None => identifier.to_owned(),
    }
}

/// Intervalle réel couvert par un extrait de transcription.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DigestTimeRange {
    pub start_ms: u64,
    pub end_ms: u64,
}

/// Bornes de provenance réellement disponibles dans le paquet préparé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestEvidenceSource {
    pub resource_id: String,
    pub session_id: Option<String>,
    pub page_numbers: Vec<u32>,
    pub time_ranges: Vec<DigestTimeRange>,
    /// Extraits autorisés pour vérifier les citations de fichiers texte non paginés.
    pub text_chunks: Vec<String>,
    /// Autorise une citation au niveau de la ressource pour les fichiers texte sans pagination.
    pub allow_resource_only: bool,
}

/// Référence de provenance produite par le modèle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestEvidence {
    pub resource_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_number: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote_or_excerpt: Option<String>,
}

/// Index des sources du paquet préparé, vérifié une fois puis réutilisé
/// pour valider chaque preuve citée par un modèle.
#[derive(Debug, Clone)]
pub struct DigestSourceMap<'a> {
    sources: HashMap<&'a str, &'a DigestEvidenceSource>,
}

impl<'a> DigestSourceMap<'a> {
    /// Vérifie la cohérence des bornes de provenance et indexe les sources.
    pub fn new(sources: &'a [DigestEvidenceSource]) -> Result<Self, DigestValidationError> {
        let mut result = HashMap::with_capacity(sources.len());
        for source in sources {
            if source.resource_id.trim().is_empty() {
                return Err(DigestValidationError::new(
                    "le paquet contient un identifiant de ressource vide".to_owned(),
                ));
            }
            if source.page_numbers.contains(&0)
                || source.time_ranges.iter().any(|range| range.start_ms >= range.end_ms)
                || (source.allow_resource_only != !source.text_chunks.is_empty())
            {
                return Err(DigestValidationError::new(format!(
                    "les bornes de provenance de `{}` sont invalides",
                    source.resource_id
                )));
            }
            if let Some(existing) = result.insert(source.resource_id.as_str(), source)
                && existing != source
            {
                return Err(DigestValidationError::new(format!(
                    "les bornes de provenance de `{}` sont incohérentes",
                    source.resource_id
                )));
            }
        }
        Ok(Self { sources: result })
    }

    /// Vérifie qu'une preuve pointe vers une page, un intervalle ou un extrait réellement présent.
    pub fn validate_evidence(
        &self,
        item_id: &str,
        evidence: &DigestEvidence,
    ) -> Result<(), DigestValidationError> {
        let source = self.sources.get(evidence.resource_id.as_str()).ok_or_else(|| {
            DigestValidationError::new(format!(
                "l'élément `{item_id}` référence une ressource absente : `{}`",
                shorten_identifier(&evidence.resource_id)
            ))
        })?;
        if evidence
            .session_id
            .as_deref()
            .is_some_and(|expected| source.session_id.as_deref() != Some(expected))
        {
            return Err(DigestValidationError::new(format!(
                "la séance de la preuve de `{item_id}` ne correspond pas à la source"
            )));
        }
        if evidence.resource_id.trim().is_empty() {
            return Err(DigestValidationError::new(format!(
                "identifiant de ressource vide dans `{item_id}`"
            )));
        }
        if evidence
            .quote_or_excerpt
            .as_ref()
            .is_some_and(|quote| quote.chars().count() > MAX_EVIDENCE_QUOTE_CHARS)
        {
            return Err(DigestValidationError::new(format!(
                "extrait trop long dans la preuve de `{item_id}`"
            )));
        }

        match (evidence.page_number, evidence.start_ms, evidence.end_ms) {
            (Some(page), None, None) if page > 0 && source.page_numbers.contains(&page) => Ok(()),
            (None, Some(start), Some(end))
                if start < end
                    && source
                        .time_ranges
                        .iter()
                        .any(|range| start >= range.start_ms && end <= range.end_ms) =>
            {
                Ok(())
            }
            (Some(0), None, None) => Err(DigestValidationError::new(format!(
                "numéro de page nul dans la preuve de `{item_id}`"
            ))),
            (Some(page), None, None) => Err(DigestValidationError::new(format!(
                "page {page} absente de la ressource `{}`",
                shorten_identifier(&evidence.resource_id)
            ))),
            (None, Some(start), Some(end)) if start >= end => Err(DigestValidationError::new(
                format!("intervalle temporel invalide dans la preuve de `{item_id}`"),
            )),
            (None, Some(_), Some(_)) => Err(DigestValidationError::new(format!(
                "intervalle temporel hors source dans la preuve de `{item_id}`"
            ))),
            (None, None, None)
                if source.allow_resource_only
                    && evidence.quote_or_excerpt.as_deref().is_some_and(|quote| {
                        !quote.trim().is_empty()
                            && source.text_chunks.iter().any(|chunk| chunk.contains(quote))
                    }) =>
            {
                Ok(())
            }
            (None, None, None) => Err(DigestValidationError::new(
                match evidence.quote_or_excerpt.as_deref().map(str::trim) {
                    None | Some("") => format!(
                        "la preuve de `{item_id}` ne contient ni page, ni intervalle temporel, ni extrait"
                    ),
                    Some(_) if !source.allow_resource_only => format!(
                        "la preuve de `{item_id}` cite un extrait, mais cette source exige une page ou un intervalle temporel"
                    ),
                    Some(_) => format!(
                        "l'extrait cité dans la preuve de `{item_id}` ne figure pas tel quel dans la source (casse, espaces et ponctuation comprises)"
                    ),
                },
            )),
            _ => Err(DigestValidationError::new(format!(
                "la preuve de `{item_id}` mélange une page et un intervalle temporel, ou donne un intervalle incomplet"
            ))),
        }
    }
}
