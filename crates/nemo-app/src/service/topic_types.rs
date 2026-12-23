//! Résultats des suggestions et du cumul de notions.

use super::*;

/// Résultat immuable d'une passe d'assistance qui propose des rattachements de topics.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TopicSuggestionRunOutcome {
    pub run_id: String,
    pub session_id: String,
    pub session_title: String,
    pub provider_profile_id: String,
    pub provider_kind: String,
    pub model: String,
    pub suggestion_count: usize,
    pub validation_state: String,
    pub suggestions: Vec<TopicSuggestion>,
    pub input_manifest_path: String,
    pub output_path: String,
    /// Opération nemo-ai : requêtes, réponses et usage vivent dans ses checkpoints.
    pub ai_operation_id: String,
    pub manifest_path: String,
    /// Vrai lorsque des entrées identiques ont renvoyé le run précédent, sans appel IA.
    pub reused_existing: bool,
    /// Motif de chaque suggestion que l'IA a proposée mais que Nemo a écartée car invalide.
    pub dropped_reasons: Vec<String>,
}

/// Topic validé issu d'un run d'une séance, avec provenance et indicateur de doublon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccumulatedTopicEntry {
    pub topic_id: String,
    pub topic_name: String,
    pub source_run_id: String,
    pub is_duplicate: bool,
}

/// Résultat d'accumulation multi-runs des topics validés d'une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccumulatedTopicsOutcome {
    pub session_id: String,
    pub total_accumulated: usize,
    pub deduplicated_count: usize,
    pub runs_used: Vec<String>,
    pub topics: Vec<AccumulatedTopicEntry>,
}
