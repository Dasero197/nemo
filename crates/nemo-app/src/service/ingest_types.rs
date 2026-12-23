//! Résultats d'import de ressources et d'extraction PDF.

use super::*;

/// Résultat d'import d'une ressource sans écrasement de l'original.
#[derive(Debug, Clone, Serialize)]
pub struct IngestOutcome {
    pub material: Material,
    pub created: bool,
    pub session_linked: bool,
    /// `true` si un lien existant avec la séance a reçu une nouvelle portion de pages.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub session_pages_updated: bool,
    /// Portion du document retenue pour la séance ; absente : document entier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_pages: Option<PageRanges>,
    /// Pourquoi le contenu d'un texte n'est pas indexé pour la recherche, le cas échéant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_index_warning: Option<String>,
}

/// Résultat de l'acceptation d'un original modifié à la main.
#[derive(Debug, Clone, Serialize)]
pub struct MaterialRefresh {
    /// Ressource avec l'empreinte et la taille actuelles.
    pub material: Material,
    pub previous_sha256: String,
    pub previous_size_bytes: u64,
    /// `false` : l'original n'avait pas changé, rien n'a été modifié.
    pub changed: bool,
    /// Pourquoi le texte du fichier n'est pas indexé pour la recherche, le cas échéant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_not_indexed: Option<String>,
}

/// Résultat d'une extraction PDF reliée à son job, son run et à la ressource source.
#[derive(Debug, Clone, Serialize)]
pub struct PdfExtractionOutcome {
    pub material_id: MaterialId,
    pub job: ProcessingJob,
    pub run: ProcessingRun,
    pub output_path: String,
    pub output_sha256: String,
    pub output_size_bytes: u64,
    pub extraction: nemo_docs::ExtractionOutput,
}
