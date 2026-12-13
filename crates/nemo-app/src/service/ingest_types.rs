//! Résultats d'import de ressources et d'extraction PDF.

use super::*;

/// Résultat d'import d'une ressource sans écrasement de l'original.
#[derive(Debug, Clone, Serialize)]
pub struct IngestOutcome {
    pub material: Material,
    pub created: bool,
    pub session_linked: bool,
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
