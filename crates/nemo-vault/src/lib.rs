//! Gestion du vault portable : configuration, chemins et intégrité.
#![forbid(unsafe_code)]

mod config;
mod error;
mod inspection;
mod vault;

pub use config::VaultConfig;
pub use error::VaultError;
pub use inspection::{FileInspection, FileKind};
pub use vault::{FileFingerprint, Vault};
