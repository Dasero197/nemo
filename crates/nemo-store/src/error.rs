use std::path::PathBuf;
use thiserror::Error;

/// Erreurs propres à l'adaptateur SQLite.
#[derive(Debug, Error)]
pub enum StoreError {
    #[error("SQLite : {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("chemin de base de données `{path}` : {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("migration SQLite : {0}")]
    Migration(String),
}
