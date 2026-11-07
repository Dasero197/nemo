use nemo_domain::DomainError;
use thiserror::Error;

/// Erreur normalisée exposée par les ports applicatifs.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error(transparent)]
    Domain(#[from] DomainError),
    #[error("{entity} introuvable : {reference}")]
    NotFound { entity: &'static str, reference: String },
    #[error("référence ambiguë `{reference}` : {matches:?}")]
    AmbiguousReference { reference: String, matches: Vec<String> },
    #[error("conflit : {0}")]
    Conflict(String),
    #[error("erreur de persistance : {0}")]
    Persistence(String),
    #[error("composant externe `{component}` pendant `{operation}` : {message}")]
    External {
        component: &'static str,
        operation: &'static str,
        message: String,
    },
}

/// Résultat normalisé des ports.
pub type CoreResult<T> = Result<T, CoreError>;
