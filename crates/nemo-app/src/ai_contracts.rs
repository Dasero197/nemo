//! Contrats IA propres aux fonctionnalités de Nemo : prompts, schémas JSON et
//! validation des réponses pour Digest, Questions, Topics et l'extraction des
//! questions sources.
//!
//! L'infrastructure (fournisseurs, quotas, exécution) appartient à `nemo-ai` ;
//! les types de contenu Digest appartiennent à `nemo_domain::digest`. Ce module
//! ne décrit que ce que chaque fonctionnalité demande au modèle et comment elle
//! vérifie la réponse.

mod digest;
mod digest_enrichment;
mod digest_fragment;
mod question_generation;
mod schema;
mod source_questions;
#[cfg(test)]
mod tests;
mod topic_suggestions;

pub(crate) use nemo_ai::{LlmError, model_outcome_schema};
pub(crate) use nemo_domain::digest::{
    DigestEvidence, DigestImportance, DigestItem, DigestItemKind, DigestItemOrigin,
    DigestItemPresentation, DigestOriginType, DigestPurpose, DigestReviewState,
};

/// Taille maximale d'une réponse modèle acceptée par un contrat métier.
pub(crate) const MAX_MODEL_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

/// Longueur maximale, en caractères, d'un motif de question écartée conservé dans les
/// manifestes et affiché à l'écran.
pub(crate) const MAX_DROPPED_CAUSE_CHARS: usize = 300;

/// Motif lisible d'une question écartée : le message de la règle enfreinte, sans le préfixe
/// générique d'erreur de réponse ou de résultat, et borné en longueur (le message peut citer
/// une chaîne fournie par le modèle).
pub(crate) fn dropped_cause(error: &LlmError) -> String {
    let message = match error {
        LlmError::InvalidResponse(message) | LlmError::InvalidResult(message) => message.clone(),
        other => other.to_string(),
    };
    truncate_cause(&message, MAX_DROPPED_CAUSE_CHARS)
}

/// Même borne pour un motif que Nemo formule lui-même (il peut citer un extrait du modèle).
pub(crate) fn bounded_cause(message: &str) -> String {
    truncate_cause(message, MAX_DROPPED_CAUSE_CHARS)
}

/// Coupe `text` à `max_chars` caractères (jamais au milieu d'un caractère) et ajoute « … ».
fn truncate_cause(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

/// Message d'une erreur de lecture JSON d'une réponse du modèle, sans le champ `dropped` que
/// Nemo écrit seul : « expected one of `schema_version`, `questions`, `dropped` » inviterait
/// à fournir un champ que la réponse ne doit pas porter.
pub(crate) fn model_json_error(error: &serde_json::Error) -> String {
    error.to_string().replace(", `dropped`", "").replace(" or `dropped`", "")
}

/// Ramène à une seule ligne le texte d'un choix de réponse : un énoncé de QCM tiré d'un PDF
/// ou écrit par un modèle coupe souvent un choix sur deux lignes, ce qui ne change pas son
/// sens. Les sauts de ligne et tabulations deviennent une espace ; le reste est inchangé.
pub(crate) fn single_line_option_text(text: &str) -> String {
    if !text.contains(['\n', '\r', '\t']) {
        return text.to_owned();
    }
    text.split(['\n', '\r', '\t'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub use digest::parse_digest_draft;
pub use digest_enrichment::DigestEnrichmentBatch;
pub use digest_fragment::{
    DIGEST_FRAGMENT_PROMPT_VERSION, DigestFragment, DigestFragmentEvidence, DigestFragmentItem,
    digest_fragment_schema,
};
pub use question_generation::{
    QuestionDraftBatch, question_draft_generation_prompt, question_draft_generation_schema,
};
pub use schema::{
    DIGEST_ENRICHMENT_PROMPT_VERSION, DIGEST_ENRICHMENT_SCHEMA_VERSION, DIGEST_PROMPT_VERSION,
    QUESTION_DRAFT_GENERATION_PROMPT_VERSION, QUESTION_DRAFT_GENERATION_SCHEMA_VERSION,
    SOURCE_COMPACTION_PROMPT_VERSION, SOURCE_COMPACTION_SCHEMA_VERSION,
    SOURCE_QUESTIONS_PROMPT_VERSION, SOURCE_QUESTIONS_SCHEMA_VERSION,
    TOPIC_SUGGESTION_PROMPT_VERSION, TOPIC_SUGGESTION_SCHEMA_VERSION, digest_enrichment_schema,
    digest_enrichment_system_prompt, digest_generation_schema, digest_system_prompt,
    source_compaction_schema, source_compaction_system_prompt, source_questions_schema,
    source_questions_system_prompt, topic_suggestion_schema, topic_suggestion_system_prompt,
};
pub use source_questions::{ExtractedAnswerStatus, SourceQuestionBatch, SourceQuestionProposal};
pub use topic_suggestions::{
    MAX_TOPIC_SUGGESTION_EVIDENCE, MAX_TOPIC_SUGGESTIONS, TopicSuggestionDraft,
    TopicSuggestionProposal,
};
