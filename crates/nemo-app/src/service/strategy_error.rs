//! Conversion commune des erreurs de validation des stratégies IA.

use nemo_ai::{AiError, LlmError};

/// Convertit une erreur de contrat en erreur de stratégie. Le message d'un résultat métier
/// invalide est repris tel quel : `LlmError::InvalidResult` et `AiError::InvalidResult` portent
/// chacun le préfixe « résultat métier invalide », le recopier le dirait deux fois.
pub(super) fn ai_error(error: LlmError) -> AiError {
    match error {
        LlmError::ModelOutcomeIssue(issue) => AiError::ModelOutcome(issue),
        LlmError::InvalidResult(message) => AiError::InvalidResult(message),
        other => AiError::InvalidResult(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppError;

    #[test]
    fn invalid_result_prefix_is_said_once() {
        let error = ai_error(LlmError::InvalidResult("la formule `e1` exige latex".to_owned()));
        let shown = AppError::from(error).to_string();
        assert_eq!(shown.matches("résultat métier invalide").count(), 1, "{shown}");
        assert!(shown.contains("la formule `e1` exige latex"), "{shown}");
    }
}
