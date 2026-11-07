use thiserror::Error;

/// Erreurs résultant d'une violation des invariants du domaine.
#[derive(Debug, Error, Clone, PartialEq)]
pub enum DomainError {
    /// Un champ ne respecte pas les règles métier.
    #[error("champ invalide `{field}` : {message}")]
    InvalidField { field: &'static str, message: String },
    /// Les dates d'une année académique sont incohérentes.
    #[error("la date de début doit être antérieure ou égale à la date de fin")]
    InvalidDateRange,
    /// Une transition d'état métier n'est pas autorisée.
    #[error("transition impossible pour {entity} : {from} -> {to}")]
    InvalidTransition { entity: &'static str, from: String, to: String },
    /// Une progression est hors de l'intervalle [0, 1] ou non finie.
    #[error("progression invalide : {0}; une valeur finie entre 0 et 1 est attendue")]
    InvalidProgress(f64),
    /// La progression ne peut pas diminuer au cours d'une même tentative.
    #[error("régression de progression interdite : {previous} -> {next}")]
    ProgressRegression { previous: f64, next: f64 },
    /// La limite de tentatives du traitement est atteinte.
    #[error("limite de tentatives atteinte ({attempts}/{maximum})")]
    AttemptsExhausted { attempts: u32, maximum: u32 },
}

impl DomainError {
    /// Construit une erreur de validation pour un champ donné.
    pub fn invalid_field(field: &'static str, message: impl Into<String>) -> Self {
        Self::InvalidField { field, message: message.into() }
    }
}
