//! Versions et ressources embarquées des contrats de génération.

use serde_json::Value;

use crate::LlmError;

/// Version du schéma de digest et du contrat de validation.
pub const DIGEST_SCHEMA_VERSION: u32 = 2;
/// Versions de digest encore lisibles ; v1 reste supportée pour les runs historiques.
pub const LEGACY_DIGEST_SCHEMA_VERSION: u32 = 1;

/// Indique si Nemo sait lire une version de digest persistée.
#[must_use]
pub const fn supports_digest_schema_version(version: u32) -> bool {
    matches!(version, LEGACY_DIGEST_SCHEMA_VERSION | DIGEST_SCHEMA_VERSION)
}
/// Version du contrat des suggestions de topics.
pub const TOPIC_SUGGESTION_SCHEMA_VERSION: u32 = 1;
/// Version immuable du prompt de suggestion de topics.
pub const TOPIC_SUGGESTION_PROMPT_VERSION: &str = "topic-assistant-v1";
/// Version du contrat des questions générées depuis un digest.
pub const QUESTION_DRAFT_GENERATION_SCHEMA_VERSION: u32 = 1;
/// Version immuable du prompt de génération des questions.
pub const QUESTION_DRAFT_GENERATION_PROMPT_VERSION: &str = "question-drafts-v2";
/// Version immuable du prompt système livré avec ce crate.
pub const DIGEST_PROMPT_VERSION: &str = "digest-v3";

/// Schéma JSON versionné utilisé pour les requêtes à sortie contrainte.
pub fn digest_schema() -> Result<Value, LlmError> {
    serde_json::from_str(include_str!("../../../schemas/digest.schema.json")).map_err(|error| {
        LlmError::InvalidResponse(format!("schéma digest embarqué invalide : {error}"))
    })
}

/// Schéma JSON versionné des propositions de rattachement aux topics.
pub fn topic_suggestion_schema() -> Result<Value, LlmError> {
    serde_json::from_str(include_str!("../../../schemas/topic-suggestions.schema.json")).map_err(
        |error| {
            LlmError::InvalidResponse(format!(
                "schéma de suggestions topics embarqué invalide : {error}"
            ))
        },
    )
}

/// Prompt système versionné embarqué dans le binaire.
#[must_use]
pub const fn digest_system_prompt() -> &'static str {
    include_str!("../../../prompts/digest-v3.md")
}

/// Prompt système versionné pour les propositions de topics.
#[must_use]
pub const fn topic_suggestion_system_prompt() -> &'static str {
    include_str!("../../../prompts/topic-assistant-v1.md")
}
