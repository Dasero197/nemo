//! Résultat applicatif stable, échec public et suggestions de commande.

use serde::{Deserialize, Serialize};

/// Résultat applicatif stable, indépendant du terminal et des adaptateurs graphiques.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApplicationResult<T>
where
    T: Serialize,
{
    pub data: T,
    pub warnings: Vec<String>,
    pub suggestions: Vec<CommandSuggestion>,
    pub partial_errors: Vec<String>,
}

impl<T> ApplicationResult<T>
where
    T: Serialize,
{
    #[must_use]
    pub fn ok(data: T) -> Self {
        Self { data, warnings: Vec::new(), suggestions: Vec::new(), partial_errors: Vec::new() }
    }

    pub fn with_warning(mut self, warning: impl Into<String>) -> Self {
        self.warnings.push(warning.into());
        self
    }

    pub fn with_suggestion(mut self, suggestion: CommandSuggestion) -> Self {
        self.suggestions.push(suggestion);
        self
    }

    /// Ajoute une erreur non bloquante sans transformer le résultat en échec total.
    pub fn with_partial_error(mut self, error: impl Into<String>) -> Self {
        self.partial_errors.push(error.into());
        self
    }

    /// Indique qu'au moins une partie du traitement n'a pas pu être terminée.
    #[must_use]
    pub fn is_partial(&self) -> bool {
        !self.partial_errors.is_empty()
    }
}

/// Échec applicatif normalisé pour les adaptateurs qui ne consomment pas `AppError`.
///
/// `message` est volontairement générique : les détails internes peuvent contenir des
/// chemins locaux ou des informations de configuration et restent dans l'erreur native.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{message}")]
#[serde(deny_unknown_fields)]
pub struct ApplicationFailure {
    pub code: String,
    pub message: String,
    /// `None` signifie que la possibilité d'une reprise n'a pas été déterminée.
    pub retryable: Option<bool>,
}

impl ApplicationFailure {
    #[must_use]
    pub fn new(
        code: impl Into<String>,
        message: impl Into<String>,
        retryable: Option<bool>,
    ) -> Self {
        Self { code: code.into(), message: message.into(), retryable }
    }
}

/// Suggestion de commande suivante : elle doit être présentée, jamais exécutée automatiquement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandSuggestion {
    pub command: String,
    pub description: String,
}
