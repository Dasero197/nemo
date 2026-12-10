//! Erreurs propres aux opérations de stockage de `nemo-ai`.

use thiserror::Error;

/// Erreur normalisée des magasins d'opérations, de checkpoints et d'usage IA.
///
/// Cette erreur appartient à `nemo-ai` afin que la crate reste indépendante des
/// crates applicatives et métier. Les consommateurs peuvent la traduire à leur
/// propre frontière d'application.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum AiStorageError {
    #[error("{entity} IA introuvable : {reference}")]
    NotFound { entity: &'static str, reference: String },
    #[error("conflit IA : {0}")]
    Conflict(String),
    #[error("erreur de persistance IA : {0}")]
    Persistence(String),
}
