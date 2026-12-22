//! Entrées des cas d'usage du digest : exécution, revue, diagnostic et export.

use serde::{Deserialize, Serialize};

use crate::DigestDetailLevel;

/// Entrée pour la sélection d'un run de digest de référence pour une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectDigestRunInput {
    pub session_reference: String,
    /// Si absent, sélectionne le dernier run valide.
    pub run_reference: Option<String>,
}

/// Entrée de lecture d'une revue Digest identifiée par son run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoadDigestReviewInput {
    pub run_reference: String,
}

/// Entrée de comparaison d'un run Digest au précédent run valide ou à une base antérieure explicite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiffDigestRunsInput {
    /// Run cible dont le résultat doit être comparé.
    pub run_reference: String,
    /// Run de base explicite ; absent, Nemo choisit le précédent run valide de la séance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub against_run_reference: Option<String>,
}

/// Décision humaine sur un élément d'un digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestReviewAction {
    Approve,
    Reject,
}

/// Entrée de décision humaine sur un élément d'un digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewDigestItemInput {
    pub run_reference: String,
    pub item_id: String,
    pub decision: DigestReviewAction,
    pub reason: Option<String>,
}

/// Entrée de correction versionnée d'un élément d'un digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditDigestItemInput {
    pub run_reference: String,
    pub item_id: String,
    pub content: Option<String>,
    pub latex: Option<String>,
    pub explanation: Option<String>,
}

/// Entrée de démarrage d'une itération de revue pour les éléments d'un Digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartDigestReviewIterationInput {
    pub run_reference: String,
}

/// Entrée de génération initiale d'un Digest à partir d'un paquet préparé.
pub const MAX_DIGEST_USER_INSTRUCTIONS_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunDigestInput {
    pub session_reference: String,
    pub packet_reference: Option<String>,
    pub detail_level: DigestDetailLevel,
    #[serde(default)]
    pub user_instructions: Option<String>,
    /// Décision face aux runs existants de la séance ; `auto` par défaut.
    #[serde(default)]
    pub mode: crate::DigestRunMode,
    /// Enrichissement pédagogique hors sources, activé explicitement.
    #[serde(default)]
    pub enrich: bool,
    /// Charge acceptée par l'appelant, consignée dans les options du run pour
    /// qu'une reprise ne redemande pas son accord.
    #[serde(default)]
    pub workload: Option<crate::WorkloadRecord>,
}

/// Entrée de reprise d'un run Digest avec son niveau de détail explicite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResumeDigestRunInput {
    pub run_reference: String,
    pub detail_level: DigestDetailLevel,
    /// Charge acceptée par l'appelant, consignée dans les options du run repris.
    #[serde(default)]
    pub workload: Option<crate::WorkloadRecord>,
}

/// Entrée de préparation déterministe du contexte Digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrepareDigestContextInput {
    pub session_reference: String,
    pub ocr: bool,
    pub ocr_languages: String,
    pub excluded_material_references: Vec<String>,
    /// Compaction des extraits (`auto` : la compaction IA la plus récente
    /// de chaque extrait, sinon la normalisation déterministe).
    #[serde(default)]
    pub compaction: crate::CompactionSelection,
}

/// Entrée de consultation des runs Digest pouvant être repris localement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListResumableDigestRunsInput {
    pub limit: usize,
}

/// Entrée d'inspection locale du plan de génération Digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InspectDigestPlanInput {
    pub session_reference: String,
    pub packet_reference: Option<String>,
    #[serde(default)]
    pub user_instructions: Option<String>,
    /// Niveau de détail planifié ; le plan dépend du prompt réellement rendu.
    #[serde(default)]
    pub detail_level: DigestDetailLevel,
    /// Enrichissement activé : il entre dans l'empreinte métier du run.
    #[serde(default)]
    pub enrich: bool,
    /// Seuils d'avertissement de la charge (`workload.*` de `nemo config defaults`).
    #[serde(default)]
    pub thresholds: crate::WorkloadThresholds,
}

/// Entrée de diagnostic des artefacts et budgets d'un run Digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestRunDiagnosticsInput {
    pub run_reference: String,
}

/// Entrée d'adoption versionnée des notes approuvées d'un run Digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdoptDigestNotesInput {
    pub run_reference: String,
}

/// Entrée de diagnostic de planification d'un export Digest PDF.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildDigestExportDocumentInput {
    pub session_reference: String,
    /// Run explicite ; absent, le dernier run valide de la séance est utilisé.
    #[serde(default)]
    pub run_reference: Option<String>,
    /// Ressources inclusives à conserver dans le document ; vide signifie toutes les sources du run.
    #[serde(default)]
    pub resource_references: Vec<String>,
    pub options: nemo_export::SelectionOptions,
}

/// Entrée de consultation du catalogue exportable d'une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoadDigestExportCatalogInput {
    pub session_reference: String,
    /// Run explicite ; absent, le dernier run valide de la séance est utilisé.
    #[serde(default)]
    pub run_reference: Option<String>,
    /// Ressources inclusives à utiliser pour construire le catalogue ; vide signifie toutes.
    #[serde(default)]
    pub resource_references: Vec<String>,
}
