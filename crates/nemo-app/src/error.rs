use thiserror::Error;

/// Erreur remontée par un cas d'usage Nemo.
#[derive(Debug, Error)]
pub enum AppError {
    #[error(transparent)]
    Domain(#[from] nemo_domain::DomainError),
    #[error(transparent)]
    Core(#[from] nemo_core::CoreError),
    #[error(transparent)]
    Store(#[from] nemo_store::StoreError),
    #[error(transparent)]
    Vault(#[from] nemo_vault::VaultError),
}
