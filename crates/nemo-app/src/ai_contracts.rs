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

pub use digest::parse_digest_draft;
pub use digest_enrichment::DigestEnrichmentBatch;
pub use digest_fragment::{
    DIGEST_FRAGMENT_PROMPT_VERSION, DigestFragment, DigestFragmentItem, digest_fragment_schema,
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
