//! Lecture des brouillons Digest renvoyés par un modèle.
//!
//! Les types et la validation métier vivent dans `nemo_domain::digest` ;
//! ce module ne fait que retirer l'enveloppe de résultat modèle.

use nemo_domain::digest::{DigestDraft, DigestEvidenceSource, DigestValidationError};

use super::LlmError;
use nemo_ai::unwrap_model_outcome;

/// Traduit une violation métier Digest en résultat modèle invalide.
pub(crate) fn invalid_digest(error: DigestValidationError) -> LlmError {
    LlmError::InvalidResult(error.message().to_owned())
}

/// Retire l'enveloppe de résultat modèle puis valide le brouillon Digest.
pub fn parse_digest_draft(
    raw_json: &str,
    sources: &[DigestEvidenceSource],
) -> Result<DigestDraft, LlmError> {
    let allowed_input_refs =
        sources.iter().map(|source| source.resource_id.clone()).collect::<Vec<_>>();
    let unwrapped = unwrap_model_outcome(raw_json, &allowed_input_refs)?;
    let raw_json = unwrapped.as_deref().unwrap_or(raw_json);
    DigestDraft::parse_and_validate(raw_json, sources).map_err(invalid_digest)
}
