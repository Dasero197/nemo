use thiserror::Error;

/// Erreurs résultant d'une violation des invariants du domaine.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DomainError {
    /// Un champ ne respecte pas les règles métier.
    #[error("champ invalide `{field}` : {message}")]
    InvalidField { field: &'static str, message: String },
    /// Les dates d'une année académique sont incohérentes.
    #[error("la date de début doit être antérieure ou égale à la date de fin")]
    InvalidDateRange,
}

impl DomainError {
    /// Construit une erreur de validation pour un champ donné.
    pub fn invalid_field(field: &'static str, message: impl Into<String>) -> Self {
        Self::InvalidField { field, message: message.into() }
    }
}
