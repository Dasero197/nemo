use nemo_fs::ReadablePath;
use std::path::PathBuf;

use nemo_fs::sqlite::{Kind, Role, explain};
use thiserror::Error;

/// Erreurs propres à l'adaptateur SQLite.
///
/// Aucun message ne reprend le texte brut de SQLite : la cause est dite en
/// français, avec la commande qui la résout.
#[derive(Debug, Error)]
pub enum StoreError {
    /// Erreur SQLite sans fichier connu : la cause et la commande, en français.
    #[error("{}", explain(.0, None, Role::VaultDatabase).message)]
    Sqlite(#[from] rusqlite::Error),
    /// Erreur SQLite survenue à l'ouverture d'une base dont le chemin est connu.
    #[error("{message}")]
    Database {
        /// Base concernée.
        path: PathBuf,
        /// Nature de l'erreur.
        kind: Kind,
        /// Message français complet.
        message: String,
    },
    // Le champ ne s'appelle pas `source` : la cause est déjà dans le message, la
    // chaîne d'erreurs ne la répéterait pas.
    #[error("chemin de base de données `{}` : {cause}", path.readable())]
    Io { path: PathBuf, cause: std::io::Error },
    #[error("migration SQLite : {0}")]
    Migration(String),
    /// La base d'un vault qui contient des données manque ou est vide.
    #[error(
        "{}",
        missing_database_message(path, *empty)
    )]
    MissingDatabase {
        /// Base attendue.
        path: PathBuf,
        /// `true` si le fichier existe mais ne contient rien.
        empty: bool,
    },
    /// La base vient d'une version de Nemo plus récente.
    #[error(
        "la base utilise la migration SQLite {found}, mais cette version de Nemo ne prend en \
         charge que jusqu'à {supported} ; mets Nemo à jour avec `nemo upgrade` avant d'ouvrir \
         ce vault"
    )]
    SchemaTooNew {
        /// Version trouvée dans la base.
        found: i64,
        /// Dernière version connue de cette version de Nemo.
        supported: i64,
    },
}

fn missing_database_message(path: &std::path::Path, empty: bool) -> String {
    let state = if empty { "est vide" } else { "est introuvable" };
    format!(
        "la base `{}` {state} alors que le vault contient des données : Nemo ne la recrée pas \
         pour ne pas faire croire que le vault est vide ; `nemo backup list` montre les \
         sauvegardes et `nemo restore <sauvegarde> --to <dossier>` restaure la dernière dans \
         un nouveau dossier",
        path.readable()
    )
}

impl StoreError {
    /// Rattache à un fichier une erreur SQLite qui l'ignorait.
    #[must_use]
    pub fn at(self, path: &std::path::Path) -> Self {
        match self {
            Self::Sqlite(error) => {
                let explained = explain(&error, Some(path), Role::VaultDatabase);
                Self::Database {
                    path: path.to_path_buf(),
                    kind: explained.kind,
                    message: explained.message,
                }
            }
            other => other,
        }
    }

    /// Nature de l'erreur quand elle vient de SQLite.
    #[must_use]
    pub fn sqlite_kind(&self) -> Option<Kind> {
        match self {
            Self::Sqlite(error) => Some(nemo_fs::sqlite::kind_of(error)),
            Self::Database { kind, .. } => Some(*kind),
            _ => None,
        }
    }
}
