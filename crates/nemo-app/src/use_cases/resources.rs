//! Entrées des cas d'usage sur les ressources : supports, ingestion, recherche, PDF et compaction.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Entrée de consultation des ressources globales, d'un cours ou d'une séance.
/// Les deux filtres ne peuvent pas être fournis simultanément.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListMaterialsInput {
    pub course_reference: Option<String>,
    pub session_reference: Option<String>,
}

/// Entrée de consultation des ressources archivées, filtrées par cours ou séance.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListArchivedMaterialsInput {
    pub course_reference: Option<String>,
    pub session_reference: Option<String>,
}

/// Entrée de consultation d'une ressource par référence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowMaterialInput {
    pub material_reference: String,
}

/// Entrée de liaison d'une ressource existante à une ou plusieurs séances.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkMaterialInput {
    pub material_reference: String,
    pub session_references: Vec<String>,
    /// Portion du document retenue pour ces séances ; `None` : document entier pour
    /// un nouveau lien, portion inchangée pour un lien existant.
    #[serde(default)]
    pub pages: Option<nemo_domain::PageSelection>,
}

/// Entrée de retrait d'une association ressource ↔ séance (sans suppression de la ressource).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnlinkMaterialInput {
    pub material_reference: String,
    pub session_reference: String,
}

/// Entrée de retrait d'une ressource du catalogue actif, sans destruction de son historique.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveMaterialInput {
    pub material_reference: String,
}

/// Entrée d'acceptation d'un original modifié à la main (nouvelle empreinte).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefreshMaterialInput {
    pub material_reference: String,
}

/// Entrée d'import d'une ressource dans le vault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IngestAddInput {
    pub source_path: PathBuf,
    pub source_kind: String,
    pub course_reference: Option<String>,
    pub session_reference: Option<String>,
    /// Préambule de bruit ambiant au début d'un fichier audio importé, conservé dans l'audio.
    #[serde(default)]
    pub noise_sample_duration_ms: Option<u64>,
    /// Portion d'un document paginé retenue pour la séance cible ; exige une séance.
    #[serde(default)]
    pub pages: Option<nemo_domain::PageSelection>,
}

/// Entrée de recherche : métadonnées des éléments du vault et texte des documents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchInput {
    /// Termes libres ; tous doivent correspondre.
    pub query: String,
    /// Types cherchés ; vide = tous les types.
    #[serde(default)]
    pub kinds: Vec<crate::SearchKind>,
    /// Page demandée, à partir de 1.
    pub page: usize,
    /// Nombre de résultats par page (1 à 100).
    pub limit: usize,
}

/// Entrée vide de reconstruction de l'index de recherche.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RebuildSearchIndexInput {}

/// Entrée d'extraction PDF avec paramètres OCR explicites.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtractPdfInput {
    pub material_reference: String,
    pub ocr: bool,
    pub ocr_languages: String,
}

/// Entrée de la compaction IA des extraits d'une séance (`nemo compact run`).
/// OCR et exclusions doivent être ceux de la préparation qui utilisera les
/// compactions : un extrait différent n'a pas la même empreinte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompactSourcesInput {
    pub session_reference: String,
    pub mode: crate::CompactionMode,
    pub ocr: bool,
    pub ocr_languages: String,
    pub excluded_material_references: Vec<String>,
    /// Recompacte aussi les extraits qui ont déjà une compaction dans ce mode.
    #[serde(default)]
    pub recompute: bool,
}

/// Entrée de l'état de compaction des extraits d'une séance (`nemo compact show`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowSourceCompactionsInput {
    pub session_reference: String,
    pub ocr: bool,
    pub ocr_languages: String,
    pub excluded_material_references: Vec<String>,
}
