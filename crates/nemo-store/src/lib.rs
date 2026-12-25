//! Adaptateur SQLite : migrations, repositories et diagnostics.
#![forbid(unsafe_code)]

mod error;
mod sqlite;

pub use error::StoreError;
pub use sqlite::{AudioNormalizationCleanupRecord, SqliteStore};
