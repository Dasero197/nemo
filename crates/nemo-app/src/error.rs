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
    Llm(#[from] nemo_llm::LlmError),
    #[error(transparent)]
    Export(#[from] nemo_export::ExportError),
}


impl AppError {
    /// Produit une erreur stable destinée aux interfaces externes.
    ///
    /// Le message ne reprend jamais directement le contenu de l'erreur interne :
    /// celui-ci peut contenir un chemin local, une URL ou une donnée de configuration.
    #[must_use]
    pub fn application_failure(&self) -> ApplicationFailure {
        let (code, message) = match self {
            Self::Config(_) => (
                "configuration_error",
                "La configuration de Nemo est invalide ou incompatible.",
            ),
            Self::Backup(_) => (
                "backup_error",
                "L'opération de sauvegarde ou de restauration a échoué.",
            ),
            Self::Domain(_) => (
                "domain_error",
                "Les données ne respectent pas les règles métier de Nemo.",
            ),
            Self::Core(_) => (
                "core_error",
                "Une opération du noyau Nemo n'a pas pu aboutir.",
            ),
            Self::Store(_) => (
                "persistence_error",
                "La lecture ou l'écriture des données n'a pas pu aboutir.",
            ),
            Self::Vault(_) => (
                "vault_error",
                "L'accès au vault Nemo n'a pas pu aboutir.",
            ),
            Self::Document(_) => (
                "document_error",
                "Le traitement du document n'a pas pu aboutir.",
            ),
            Self::Llm(_) => (
                "provider_error",
                "Le traitement par le fournisseur IA n'a pas pu aboutir.",
            ),
            Self::Export(_) => (
                "export_error",
                "La génération de l'export n'a pas pu aboutir.",
            ),
        };

        ApplicationFailure::new(code, message, None)
    }
}
