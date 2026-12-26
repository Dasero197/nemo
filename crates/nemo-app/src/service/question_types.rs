//! Résultats et entrées de liste des questions, du quiz et de l'export Anki.

use super::*;

/// Ligne de consultation de la banque de questions, avec l'état de la version la plus récente.
#[derive(Debug, Clone, Serialize)]
pub struct QuestionListEntry {
    pub question: QuizQuestion,
    pub latest_version_no: Option<u32>,
    pub latest_version_state: Option<QuestionVersionState>,
    pub latest_prompt: Option<String>,
}

/// Résultat de génération de questions candidates depuis un digest revu.
#[derive(Debug, Clone, Serialize)]
pub struct QuestionDraftGenerationOutcome {
    pub generation_id: String,
    pub digest_run_reference: String,
    pub session_id: String,
    pub session_title: String,
    pub course_reference: String,
    pub provider_profile_id: String,
    pub provider_kind: String,
    pub model: String,
    pub max_questions: usize,
    pub generated_count: usize,
    pub duplicate_count: usize,
    /// Motif de chaque question de la réponse écartée car invalide (liste vide si aucune).
    pub dropped_reasons: Vec<String>,
    pub questions: Vec<GeneratedQuestionDraftSummary>,
    pub manifest_path: String,
    /// Vrai lorsque des entrées identiques ont renvoyé la génération précédente, sans appel IA.
    pub reused_existing: bool,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct GeneratedQuestionDraftSummary {
    pub question_reference: String,
    pub version_reference: String,
    pub question_type: String,
    pub prompt: String,
}

/// Détail d'une question et de l'intégralité de ses versions immuables (plus récente en premier).
#[derive(Debug, Clone, Serialize)]
pub struct QuestionDetails {
    pub question: QuizQuestion,
    pub versions: Vec<QuestionVersion>,
}

/// Carte dérivée d'une question active approuvée, destinée à l'import TSV Anki.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AnkiExportCard {
    pub front: String,
    pub back: String,
    pub tags: Vec<String>,
}

/// Statistiques déterministes calculées uniquement depuis les sessions terminées.
#[derive(Debug, Clone, Serialize)]
pub struct QuizStatistics {
    pub course_id: CourseId,
    pub course_name: String,
    pub topics: Vec<Topic>,
    pub history: QuizHistorySnapshot,
    pub sessions: Vec<QuizSession>,
}

/// Question validée issue d'un run d'une séance, avec provenance et indicateur de doublon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccumulatedQuestionEntry {
    pub question_id: String,
    /// Identifiant immuable de la version réellement référencée par le run source.
    pub version_id: String,
    /// Référence courte de cette version, utilisable dans la CLI.
    pub version_reference: String,
    pub question_type: String,
    pub prompt_preview: String,
    pub source_run_id: String,
    pub is_duplicate: bool,
}

/// Résultat d'accumulation multi-runs des questions validées d'une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccumulatedQuestionsOutcome {
    pub session_id: String,
    pub total_accumulated: usize,
    pub deduplicated_count: usize,
    pub runs_used: Vec<String>,
    pub questions: Vec<AccumulatedQuestionEntry>,
}
