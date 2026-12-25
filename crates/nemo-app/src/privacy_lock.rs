//! Sérialise les mutations sensibles avec les traitements qui lisent ou publient les originaux.

use nemo_fs::lock::LockGuard;
use nemo_vault::Vault;
use std::{io, path::PathBuf};

use crate::AppError;

pub(crate) fn path(vault: &Vault) -> PathBuf {
    vault.root().join(".nemo/privacy.lock")
}

fn acquire(vault: &Vault, exclusive: bool) -> io::Result<Option<LockGuard>> {
    let path = path(vault);
    let guard = if exclusive {
        nemo_fs::lock::try_exclusive(&path)
    } else {
        nemo_fs::lock::try_shared(&path)
    }?;
    Ok(guard)
}

/// Empêche un changement de confidentialité pendant une lecture ou une publication de contenu.
pub(crate) fn shared(vault: &Vault) -> io::Result<Option<LockGuard>> {
    acquire(vault, false)
}

/// Empêche les lectures et publications pendant une mutation de confidentialité.
pub(crate) fn exclusive(vault: &Vault) -> io::Result<Option<LockGuard>> {
    acquire(vault, true)
}

/// Prend un verrou partagé ou explique qu'une opération incompatible est en cours.
pub(crate) fn shared_or_refuse(vault: &Vault) -> Result<LockGuard, AppError> {
    shared(vault)
        .map_err(|source| nemo_vault::VaultError::Io { path: path(vault), source })?
        .ok_or_else(busy)
}

/// Prend un verrou exclusif ou explique qu'une opération incompatible est en cours.
pub(crate) fn exclusive_or_refuse(vault: &Vault) -> Result<LockGuard, AppError> {
    exclusive(vault)
        .map_err(|source| nemo_vault::VaultError::Io { path: path(vault), source })?
        .ok_or_else(busy)
}

fn busy() -> AppError {
    AppError::Refused(
        "une opération sur le contenu du vault est déjà en cours ; réessaie après sa fin"
            .to_owned(),
    )
}
