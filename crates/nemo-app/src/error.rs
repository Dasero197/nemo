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
