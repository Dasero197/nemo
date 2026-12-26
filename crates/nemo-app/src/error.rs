use nemo_core::ApplicationFailure;
use thiserror::Error;

/// Erreur remontée par un cas d'usage Nemo.
#[derive(Debug, Error)]
pub enum AppError {
    #[error(transparent)]
    Config(#[from] nemo_config::DefaultsError),
    #[error(transparent)]
    Backup(#[from] crate::backup::BackupError),
    #[error(transparent)]
    Domain(#[from] nemo_domain::DomainError),
    #[error(transparent)]
    Core(#[from] nemo_core::CoreError),
    #[error(transparent)]
    Store(#[from] nemo_store::StoreError),
    #[error(transparent)]
    Vault(#[from] nemo_vault::VaultError),
    #[error(transparent)]
    Document(#[from] nemo_docs::DocumentError),
    #[error(transparent)]
    Llm(#[from] nemo_ai::LlmError),
    #[error(transparent)]
    Export(#[from] nemo_export::ExportError),
    #[error(transparent)]
    Search(#[from] nemo_search::SearchError),
    #[error("digest invalide : {0}")]
    Digest(#[from] nemo_domain::digest::DigestValidationError),
    /// Refus déjà formulé pour l'utilisateur, avec la commande qui le résout.
    #[error("{0}")]
    Refused(String),
}

impl From<nemo_ai::AiStorageError> for AppError {
    fn from(error: nemo_ai::AiStorageError) -> Self {
        let core_error = match error {
            nemo_ai::AiStorageError::NotFound { entity, reference } => {
                nemo_core::CoreError::NotFound { entity, reference }
            }
            nemo_ai::AiStorageError::Conflict(message) => nemo_core::CoreError::Conflict(message),
            nemo_ai::AiStorageError::Persistence(message) => {
                nemo_core::CoreError::Persistence(message)
            }
        };
        Self::Core(core_error)
    }
}

impl From<nemo_ai::AiError> for AppError {
    fn from(error: nemo_ai::AiError) -> Self {
        match error {
            nemo_ai::AiError::Storage(error) => error.into(),
            nemo_ai::AiError::Provider(error) => Self::Llm(error),
            nemo_ai::AiError::ModelOutcome(issue) => {
                Self::Llm(nemo_ai::LlmError::ModelOutcomeIssue(issue))
            }
            nemo_ai::AiError::InvalidResult(message) => {
                Self::Llm(nemo_ai::LlmError::InvalidResult(message))
            }
            nemo_ai::AiError::Cancelled => Self::Llm(nemo_ai::LlmError::Cancelled),
            error @ (nemo_ai::AiError::Configuration(_)
            | nemo_ai::AiError::UnknownProfile(_)
            | nemo_ai::AiError::Strategy(_)
            | nemo_ai::AiError::CannotReduce(_)
            | nemo_ai::AiError::OperationInProgress(_)) => {
                Self::Core(nemo_core::CoreError::Conflict(error.to_string()))
            }
        }
    }
}

impl AppError {
    /// Indique que l'erreur vient de la demande elle-même (donnée invalide, élément
    /// introuvable ou en conflit) et non d'un défaut de stockage, de verrou ou de
    /// composant externe.
    #[must_use]
    pub const fn is_rejected_request(&self) -> bool {
        matches!(
            self,
            Self::Domain(_)
                | Self::Digest(_)
                | Self::Refused(_)
                | Self::Core(
                    nemo_core::CoreError::Domain(_)
                        | nemo_core::CoreError::NotFound { .. }
                        | nemo_core::CoreError::AmbiguousReference { .. }
                        | nemo_core::CoreError::Conflict(_)
                        | nemo_core::CoreError::InvalidArgument(_)
                )
        )
    }

    /// Indique que l'initialisation a trouvé un vault Nemo déjà présent.
    #[must_use]
    pub fn is_vault_already_initialized(&self) -> bool {
        matches!(self, Self::Vault(nemo_vault::VaultError::AlreadyInitialized(_)))
    }

    /// Produit une erreur stable destinée aux interfaces externes.
    ///
    /// Le message ne reprend jamais directement le contenu de l'erreur interne :
    /// celui-ci peut contenir un chemin local, une URL ou une donnée de configuration.
    /// Une issue métier structurée est toutefois déjà bornée et validée avant exposition.
    #[must_use]
    pub fn application_failure(&self) -> ApplicationFailure {
        if let Self::Llm(nemo_ai::LlmError::ModelOutcomeIssue(issue)) = self {
            return ApplicationFailure::new(
                "model_outcome_blocked",
                nemo_core::redact_secrets(&format!("Le modèle a bloqué la génération : {issue}")),
                Some(false),
            );
        }

        // Un digest sans aucun élément est un résultat valide mais vide, pas une violation du
        // contrat : il a son code, que `digest runs list` affiche aussi.
        if crate::service::digest_strategy::is_empty_digest_error(self) {
            let unconfirmed = matches!(
                self,
                AppError::Llm(nemo_ai::LlmError::InvalidResult(message))
                    if message.starts_with(crate::service::digest_strategy::UNCONFIRMED_DIGEST_PREFIX)
            );
            return ApplicationFailure::new(
                crate::service::digest_strategy::EMPTY_DIGEST_FAILURE_CODE,
                if unconfirmed {
                    "Le modèle a extrait des éléments, mais la source n'en confirme aucun."
                } else {
                    "Le modèle n'a extrait aucun élément pédagogique des sources."
                },
                Some(false),
            );
        }

        if let Self::Search(error) = self {
            // Messages bornés produits par nemo-search : aucun chemin ni donnée de configuration.
            return ApplicationFailure::new("search_error", error.to_string(), Some(false));
        }

        let (code, message) = match self {
            Self::Config(_) => {
                ("configuration_error", "La configuration de Nemo est invalide ou incompatible.")
            }
            Self::Backup(_) => {
                ("backup_error", "L'opération de sauvegarde ou de restauration a échoué.")
            }
            Self::Domain(_) => {
                ("domain_error", "Les données ne respectent pas les règles métier de Nemo.")
            }
            Self::Core(_) | Self::Refused(_) => {
                ("core_error", "Une opération du noyau Nemo n'a pas pu aboutir.")
            }
            Self::Store(_) => {
                ("persistence_error", "La lecture ou l'écriture des données n'a pas pu aboutir.")
            }
            Self::Vault(_) => ("vault_error", "L'accès au vault Nemo n'a pas pu aboutir."),
            Self::Document(_) => {
                ("document_error", "Le traitement du document n'a pas pu aboutir.")
            }
            Self::Llm(nemo_ai::LlmError::InvalidResult(_)) | Self::Digest(_) => (
                "digest_validation_error",
                "Le résultat renvoyé par le modèle ne respecte pas le contrat attendu ou les références aux sources.",
            ),
            Self::Llm(nemo_ai::LlmError::Cancelled) => (
                "operation_cancelled",
                "L'opération a été interrompue ; les étapes déjà validées sont conservées.",
            ),
            Self::Llm(_) => {
                ("provider_error", "Le traitement par le fournisseur IA n'a pas pu aboutir.")
            }
            Self::Export(_) => ("export_error", "La génération de l'export n'a pas pu aboutir."),
            Self::Search(_) => ("search_error", "La recherche n'a pas pu aboutir."),
        };

        ApplicationFailure::new(code, message, None)
    }
}

#[cfg(test)]
mod tests {
    use super::AppError;
    use nemo_ai::{LlmError, ModelOutcomeIssue, ModelOutcomeIssueKind};

    #[test]
    fn model_blocking_issue_is_exposed_as_actionable_non_retryable_failure() {
        let error = AppError::Llm(LlmError::ModelOutcomeIssue(ModelOutcomeIssue {
            kind: ModelOutcomeIssueKind::ContradictorySources,
            summary: "Deux passages essentiels sont incompatibles.".to_owned(),
            affected_input_refs: vec!["resource-1".to_owned()],
            suggested_actions: vec!["Vérifier la source puis relancer.".to_owned()],
        }));

        let failure = error.application_failure();
        assert_eq!(failure.code, "model_outcome_blocked");
        assert_eq!(failure.retryable, Some(false));
        assert!(failure.message.contains("Deux passages essentiels"));
        assert!(failure.message.contains("Vérifier la source"));
    }

    #[test]
    fn ai_storage_errors_keep_the_historical_app_error_boundary() {
        let conflict = AppError::from(nemo_ai::AiStorageError::Conflict("collision".to_owned()));
        assert!(
            matches!(conflict, AppError::Core(nemo_core::CoreError::Conflict(message)) if message == "collision")
        );

        let persistence = AppError::from(nemo_ai::AiStorageError::Persistence("disk".to_owned()));
        assert!(
            matches!(persistence, AppError::Core(nemo_core::CoreError::Persistence(message)) if message == "disk")
        );

        let not_found = AppError::from(nemo_ai::AiStorageError::NotFound {
            entity: "opération IA",
            reference: "operation-1".to_owned(),
        });
        assert!(
            matches!(not_found, AppError::Core(nemo_core::CoreError::NotFound { entity: "opération IA", reference }) if reference == "operation-1")
        );
    }

    #[test]
    fn invalid_digest_is_not_reported_as_a_provider_failure() {
        let error =
            AppError::Llm(LlmError::InvalidResult("intervalle temporel hors source".to_owned()));

        let failure = error.application_failure();
        assert_eq!(failure.code, "digest_validation_error");
        assert!(failure.message.contains("références aux sources"));
    }

    #[test]
    fn an_empty_digest_is_reported_as_empty_not_as_a_contract_violation() {
        let error = AppError::from(nemo_ai::AiError::InvalidResult(
            crate::service::digest_strategy::EMPTY_DIGEST_MESSAGE.to_owned(),
        ));
        let failure = error.application_failure();
        assert_eq!(failure.code, "digest_empty");
        assert!(failure.message.contains("aucun élément"), "{}", failure.message);
        assert!(!failure.message.contains("contrat"), "{}", failure.message);
    }

    #[test]
    fn a_cancelled_operation_is_not_reported_as_a_provider_failure() {
        let failure = AppError::from(nemo_ai::AiError::Cancelled).application_failure();
        assert_eq!(failure.code, "operation_cancelled");
        assert!(!failure.message.contains("fournisseur"), "{}", failure.message);
    }

    #[test]
    fn domain_digest_violations_share_the_digest_validation_code() {
        let error = AppError::from(nemo_domain::digest::DigestValidationError::new(
            "page 9 absente de la ressource `r`",
        ));

        assert_eq!(error.application_failure().code, "digest_validation_error");
    }

    #[test]
    fn a_storage_failure_is_not_a_rejected_request() {
        let storage = AppError::Core(nemo_core::CoreError::Persistence("disque".to_owned()));
        let conflict = AppError::Core(nemo_core::CoreError::Conflict("déjà".to_owned()));
        assert!(!storage.is_rejected_request());
        assert!(conflict.is_rejected_request());
        assert!(
            AppError::Core(nemo_core::CoreError::InvalidArgument("hors plan".to_owned()))
                .is_rejected_request()
        );
        assert!(AppError::Refused("non".to_owned()).is_rejected_request());
    }
}
