//! Versions et ressources embarquées des contrats de génération.

use serde_json::Value;

use super::{LlmError, model_outcome_schema};

/// Version du contrat des suggestions de topics.
pub const TOPIC_SUGGESTION_SCHEMA_VERSION: u32 = 1;
/// Version immuable du prompt de suggestion de topics.
pub const TOPIC_SUGGESTION_PROMPT_VERSION: &str = "topic-assistant-v2";
/// Version du contrat des questions générées depuis un digest.
pub const QUESTION_DRAFT_GENERATION_SCHEMA_VERSION: u32 = 1;
/// Version immuable du prompt de génération des questions.
pub const QUESTION_DRAFT_GENERATION_PROMPT_VERSION: &str = "question-drafts-v4";
/// Version immuable du prompt système Digest (`digest-v6`) livré avec ce crate.
pub const DIGEST_PROMPT_VERSION: &str = "digest-v6";
/// Version du contrat d'enrichissement pédagogique hors sources.
pub const DIGEST_ENRICHMENT_SCHEMA_VERSION: u32 = 1;
/// Version immuable du prompt d'enrichissement pédagogique.
pub const DIGEST_ENRICHMENT_PROMPT_VERSION: &str = "digest-enrich-v2";
/// Version du contrat d'extraction de questions déjà présentes dans les sources.
pub const SOURCE_QUESTIONS_SCHEMA_VERSION: u32 = 1;
/// Version immuable du prompt d'extraction de questions sources.
pub const SOURCE_QUESTIONS_PROMPT_VERSION: &str = "source-questions-v2";
/// Version du contrat de compaction IA des sources.
pub const SOURCE_COMPACTION_SCHEMA_VERSION: u32 = 1;
/// Version immuable du prompt de compaction IA des sources.
pub const SOURCE_COMPACTION_PROMPT_VERSION: &str = "source-compaction-v1";

/// Schéma JSON versionné Digest v3 complet ; vérifié par les tests du fichier embarqué.
#[cfg(test)]
pub fn digest_schema() -> Result<Value, LlmError> {
    model_outcome_schema(&digest_payload_schema()?)
}

/// Schéma de génération Digest : le modèle cite les chunks fournis par Nemo,
/// qui résout ensuite leurs coordonnées de provenance canoniques.
pub fn digest_generation_schema() -> Result<Value, LlmError> {
    let mut schema = digest_payload_schema()?;
    let evidence =
        schema.pointer_mut("/$defs/evidence").and_then(Value::as_object_mut).ok_or_else(|| {
            LlmError::InvalidResponse(
                "définition des preuves absente du schéma digest embarqué".to_owned(),
            )
        })?;
    evidence.insert("required".to_owned(), serde_json::json!(["chunk_id"]));
    evidence.insert(
        "properties".to_owned(),
        serde_json::json!({
            "chunk_id": {
                "type": "string",
                "minLength": 1
            },
            "quote_or_excerpt": {
                "type": "string",
                "maxLength": 4000
            }
        }),
    );
    evidence.remove("oneOf");
    model_outcome_schema(&schema)
}

fn digest_payload_schema() -> Result<Value, LlmError> {
    serde_json::from_str(include_str!("../../../../schemas/digest-v3.schema.json")).map_err(
        |error| LlmError::InvalidResponse(format!("schéma digest embarqué invalide : {error}")),
    )
}

/// Schéma JSON historique Digest v2, conservé pour vérification/audit.
#[cfg(test)]
pub fn digest_v2_schema() -> Result<Value, LlmError> {
    serde_json::from_str(include_str!("../../../../schemas/digest.schema.json")).map_err(|error| {
        LlmError::InvalidResponse(format!("schéma digest v2 embarqué invalide : {error}"))
    })
}

/// Retire du schéma publié les champs que Nemo écrit seul dans ses artefacts (`dropped`) : le
/// schéma de `schemas/` décrit l'artefact complet, mais le modèle ne doit pas les produire.
pub(super) fn without_artifact_fields(schema: &mut Value) {
    if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        properties.remove("dropped");
    }
}

/// Schéma JSON versionné des propositions de rattachement aux topics.
pub fn topic_suggestion_schema() -> Result<Value, LlmError> {
    let mut schema =
        serde_json::from_str(include_str!("../../../../schemas/topic-suggestions.schema.json"))
            .map_err(|error| {
                LlmError::InvalidResponse(format!(
                    "schéma de suggestions topics embarqué invalide : {error}"
                ))
            })?;
    without_artifact_fields(&mut schema);
    model_outcome_schema(&schema)
}

/// Schéma JSON versionné pour la passe d'enrichissement pédagogique hors sources.
pub fn digest_enrichment_schema() -> Result<Value, LlmError> {
    let schema =
        serde_json::from_str(include_str!("../../../../schemas/digest-enrichment.schema.json"))
            .map_err(|error| {
                LlmError::InvalidResponse(format!(
                    "schéma d'enrichissement digest embarqué invalide : {error}"
                ))
            })?;
    model_outcome_schema(&schema)
}

/// Schéma JSON versionné pour l'extraction des questions déjà présentes dans les sources.
pub fn source_questions_schema() -> Result<Value, LlmError> {
    let mut schema =
        serde_json::from_str(include_str!("../../../../schemas/source-questions.schema.json"))
            .map_err(|error| {
                LlmError::InvalidResponse(format!(
                    "schéma d'extraction des questions sources embarqué invalide : {error}"
                ))
            })?;
    without_artifact_fields(&mut schema);
    model_outcome_schema(&schema)
}

/// Schéma JSON versionné de la compaction IA des sources.
pub fn source_compaction_schema() -> Result<Value, LlmError> {
    let schema =
        serde_json::from_str(include_str!("../../../../schemas/source-compaction.schema.json"))
            .map_err(|error| {
                LlmError::InvalidResponse(format!(
                    "schéma de compaction des sources embarqué invalide : {error}"
                ))
            })?;
    model_outcome_schema(&schema)
}

/// Prompt système versionné pour la compaction IA des sources.
#[must_use]
pub const fn source_compaction_system_prompt() -> &'static str {
    include_str!("../../../../prompts/source-compaction-v1.md")
}

/// Prompt système versionné embarqué dans le binaire pour Digest (`digest-v6`, charge utile `digest-v3.schema.json`).
#[must_use]
pub const fn digest_system_prompt() -> &'static str {
    include_str!("../../../../prompts/digest-v6.md")
}

/// Prompt système versionné pour les propositions de topics.
#[must_use]
pub const fn topic_suggestion_system_prompt() -> &'static str {
    include_str!("../../../../prompts/topic-assistant-v2.md")
}

/// Prompt système versionné pour l'enrichissement pédagogique hors sources.
#[must_use]
pub const fn digest_enrichment_system_prompt() -> &'static str {
    include_str!("../../../../prompts/digest-enrich-v2.md")
}

/// Prompt système versionné pour l'extraction des questions sources.
#[must_use]
pub const fn source_questions_system_prompt() -> &'static str {
    include_str!("../../../../prompts/source-questions-v2.md")
}
