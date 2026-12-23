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
    #[error(
        "chemin non sûr : `{0}` ; Nemo refuse les chemins absolus et ceux qui sortent du vault"
    )]
    UnsafePath(String),
    #[error(
        "`{0}` est un lien symbolique : Nemo ne suit jamais les liens ; indique le fichier réel \
         vers lequel il pointe"
    )]
    SourceSymlink(PathBuf),
    #[error(
        "`{0}` est un dossier : Nemo importe des fichiers, pas des dossiers ; importe-les un par \
         un avec `nemo ingest add <fichier> --source <type>`"
    )]
    SourceDirectory(PathBuf),
    #[error(
        "`{0}` n'est pas un fichier ordinaire (périphérique, tube ou socket) ; indique un fichier"
    )]
    SourceNotRegular(PathBuf),
    #[error(
        "`{0}` est un lien symbolique dans le vault : Nemo ne suit jamais les liens ; remplace-le \
         par le vrai fichier, ou restaure une sauvegarde saine avec `nemo backup list` puis \
         `nemo restore <sauvegarde> --to <dossier>` ; `nemo doctor` signale les originaux remplacés par un lien"
    )]
    VaultSymlink(String),
    #[error(
        "`{0}` devrait être un fichier ordinaire du vault, et ce n'en est pas un ; remets le \
         fichier en place, ou restaure une sauvegarde saine avec `nemo backup list` puis \
         `nemo restore <sauvegarde> --to <dossier>`"
    )]
    VaultNotRegular(String),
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

impl VaultError {
    /// Refus d'un fichier à importer qui n'est pas un fichier ordinaire : la cause
    /// (lien, dossier, autre) est nommée avec la sortie qui convient.
    pub(crate) fn refused_source(path: &std::path::Path, metadata: &std::fs::Metadata) -> Self {
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            Self::SourceSymlink(path.to_path_buf())
        } else if file_type.is_dir() {
            Self::SourceDirectory(path.to_path_buf())
        } else {
            Self::SourceNotRegular(path.to_path_buf())
        }
    }

    /// Refus d'un fichier du vault qui n'est plus un fichier ordinaire.
    pub(crate) fn refused_vault_file(path: &std::path::Path, metadata: &std::fs::Metadata) -> Self {
        if metadata.file_type().is_symlink() {
            Self::VaultSymlink(path.display().to_string())
        } else {
            Self::VaultNotRegular(path.display().to_string())
        }
    }
}
