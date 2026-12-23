//! Erreur du moteur d'exécution et codes d'échec sûrs à journaliser.
use super::*;

#[derive(Debug, thiserror::Error)]
pub enum AiError {
    #[error(transparent)]
    Storage(#[from] AiStorageError),
    #[error(transparent)]
    Provider(#[from] LlmError),
    #[error("configuration IA invalide : {0}")]
    Configuration(String),
    #[error("stratégie IA invalide : {0}")]
    Strategy(String),
    #[error("le traitement Map/Reduce ne peut pas réduire davantage : {0}")]
    CannotReduce(String),
    /// Le résultat du modèle viole une règle métier ; il n'est pas checkpointé.
    #[error("résultat IA refusé par la validation métier : {0}")]
    InvalidResult(String),
    /// Le modèle signale explicitement qu'il ne peut pas produire un résultat fiable.
    #[error("{0}")]
    ModelOutcome(crate::ModelOutcomeIssue),
    /// L'opération a été annulée par l'appelant ; elle reste reprenable.
    #[error("opération IA annulée")]
    Cancelled,
    /// Une autre exécution (processus ou thread) traite déjà cette opération.
    #[error("l'opération IA `{0}` est déjà en cours d'exécution")]
    OperationInProgress(String),
}

impl AiError {
    /// Code stable et sans contenu potentiellement sensible pour les événements.
    pub(super) fn safe_failure_code(&self) -> &'static str {
        match self {
            Self::Storage(AiStorageError::NotFound { .. }) => "storage_not_found",
            Self::Storage(AiStorageError::Conflict(_)) => "storage_conflict",
            Self::Storage(AiStorageError::Persistence(_)) => "storage_failure",
            Self::Provider(error) => error.safe_failure_code(),
            Self::Configuration(_) => "invalid_configuration",
            Self::Strategy(_) => "invalid_strategy",
            Self::CannotReduce(_) => "cannot_reduce",
            Self::InvalidResult(_) => "invalid_result",
            Self::ModelOutcome(_) => "model_outcome_issue",
            Self::Cancelled => "cancelled",
            Self::OperationInProgress(_) => "operation_in_progress",
        }
    }
}

/// Explication française d'un code d'échec stable de [`AiError`] (celui que les manifestes
/// d'opération et les événements conservent) ou d'un code court de fournisseur
/// ([`crate::LlmError::safe_failure_code`]) ; `None` pour tout autre texte, déjà lisible.
#[must_use]
pub fn failure_code_label(code: &str) -> Option<&'static str> {
    Some(match code {
        "storage_not_found" => "donnée IA introuvable",
        "storage_conflict" => "conflit dans le stockage IA",
        "storage_failure" => "échec du stockage IA",
        "invalid_configuration" => "configuration IA invalide",
        "invalid_strategy" => "stratégie IA invalide",
        "cannot_reduce" => "synthèse impossible",
        "invalid_result" => "le résultat du modèle ne respecte pas le contrat attendu",
        "model_outcome_issue" => "le modèle a bloqué la génération",
        "cancelled" => "opération annulée",
        "operation_in_progress" => "opération déjà en cours",
        "timeout" => "délai de réponse dépassé",
        "transport" => "connexion au fournisseur impossible",
        "cooldown actif" => "profil en pause après des erreurs répétées",
        "chaîne fallback épuisée" => "profils de secours épuisés",
        _ => return None,
    })
}
