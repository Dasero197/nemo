//! Entrées des cas d'usage sur les topics : taxonomie, suggestions et cumul.

use nemo_domain::{TopicRelationKind, TopicSuggestionState};
use serde::{Deserialize, Serialize};

/// Entrée de consultation des notions canoniques d'un cours.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListTopicsInput {
    pub course_reference: Option<String>,
}

/// Entrée de consultation des relations d'un topic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListTopicRelationsInput {
    pub topic_reference: String,
    pub course_reference: Option<String>,
}

/// Entrée de consultation des suggestions de rattachement d'un cours.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListTopicSuggestionsInput {
    pub course_reference: Option<String>,
    pub state: Option<TopicSuggestionState>,
}

/// Entrée pour accumuler les topics validés depuis plusieurs runs d'une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccumulateTopicsInput {
    pub session_reference: String,
    /// Si vide, utilise tous les runs de la séance.
    pub run_references: Vec<String>,
}

/// Décision explicite à appliquer à une suggestion de rattachement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicSuggestionDecision {
    Accept,
    Reject,
}

/// Entrée de décision humaine sur une suggestion de topic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecideTopicSuggestionInput {
    pub suggestion_reference: String,
    pub decision: TopicSuggestionDecision,
}

/// Entrée de démarrage d'une itération de revue pour les suggestions de topics.
///
/// Sans `session_reference`, l'itération couvre toutes les suggestions en attente du cours.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartTopicSuggestionReviewInput {
    pub session_reference: Option<String>,
    pub course_reference: Option<String>,
}

/// Entrée de création d'une notion canonique dans la taxonomie d'un cours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateTopicInput {
    pub name: String,
    pub course_reference: Option<String>,
    pub parent_reference: Option<String>,
    pub aliases: Vec<String>,
    pub description: Option<String>,
}

/// Entrée de renommage d'une notion (l'ancien nom est conservé comme alias).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameTopicInput {
    pub topic_reference: String,
    pub name: String,
    pub course_reference: Option<String>,
}

/// Entrée de fusion de deux notions (le topic source est absorbé par le target).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeTopicsInput {
    pub source_reference: String,
    pub target_reference: String,
    pub course_reference: Option<String>,
}

/// Entrée de création d'une relation entre deux notions du même cours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelateTopicsInput {
    pub source_reference: String,
    pub target_reference: String,
    pub relation_kind: TopicRelationKind,
    pub course_reference: Option<String>,
}

/// Entrée de retrait d'une relation entre deux notions du même cours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnrelateTopicsInput {
    pub source_reference: String,
    pub target_reference: String,
    pub relation_kind: TopicRelationKind,
    pub course_reference: Option<String>,
}

/// Entrée d'ajout d'un alias à une notion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddTopicAliasInput {
    pub topic_reference: String,
    pub alias: String,
    pub course_reference: Option<String>,
}

/// Entrée de retrait d'un alias d'une notion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveTopicAliasInput {
    pub topic_reference: String,
    pub alias: String,
    pub course_reference: Option<String>,
}

/// Entrée d'association manuelle d'une notion à une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachTopicToSessionInput {
    pub topic_reference: String,
    pub session_reference: String,
}

/// Entrée de retrait de l'association d'une notion à une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetachTopicFromSessionInput {
    pub topic_reference: String,
    pub session_reference: String,
}

/// Entrée d'association manuelle d'une notion à une ressource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachTopicToMaterialInput {
    pub topic_reference: String,
    pub material_reference: String,
}

/// Entrée de retrait de l'association d'une notion à une ressource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetachTopicFromMaterialInput {
    pub topic_reference: String,
    pub material_reference: String,
}

/// Entrée de génération de suggestions de topics pour une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuggestTopicsForSessionInput {
    pub session_reference: String,
    /// Recalcule même si les entrées sont identiques, puis fusionne avec les
    /// suggestions en attente ; sinon le résultat précédent est renvoyé.
    #[serde(default)]
    pub recompute: bool,
}

/// Entrée de comparaison locale des formulations de topics.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompareTopicFormulationsInput {
    pub course_reference: Option<String>,
}
