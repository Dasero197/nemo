use std::path::PathBuf;
use thiserror::Error;

/// Erreurs de configuration et de manipulation du vault.
#[derive(Debug, Error)]
pub enum VaultError {
    #[error("système de fichiers (`{path}`)")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("un vault Nemo existe déjà dans `{0}`")]
    AlreadyInitialized(PathBuf),
    #[error("configuration du vault invalide : {0}")]
    InvalidConfig(String),
    #[error(
        "fuseau horaire IANA inconnu : `{0}` ; écris-le avec ses majuscules, par exemple \
         Europe/Paris, America/St_Johns ou UTC"
    )]
    UnknownTimezone(String),
    #[error("le fichier `{0}` existe déjà ; il n'est jamais remplacé")]
    FileExists(PathBuf),
    #[error("chemin relatif non sûr : {0}")]
    UnsafePath(String),
    #[error("configuration TOML : {0}")]
    Toml(String),
    #[error(
        "restauration Nemo incomplète détectée dans `{0}` ; termine ou supprime ce dossier avant de l'ouvrir"
    )]
    RestoreInProgress(PathBuf),
    #[error(
        "espace disque insuffisant sur `{path}` : {available_bytes} octets disponibles, {required_bytes} estimés nécessaires"
    )]
    InsufficientSpace { path: PathBuf, required_bytes: u64, available_bytes: u64 },
}
