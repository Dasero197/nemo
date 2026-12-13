//! Reçu d'installation et types de résultat publiés par le magasin.

use super::*;

/// Origine d'une installation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptSource {
    /// `github_release`, `download`, `build`…
    pub kind: String,
    /// URL, dépôt et tag, ou commit.
    pub location: String,
    pub digest: Option<String>,
}

/// Fichier installé et son empreinte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

/// Reçu d'installation, écrit avant publication.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub schema_version: u32,
    pub key: ResourceKey,
    pub version: String,
    pub target: String,
    pub source: ReceiptSource,
    /// Secondes depuis l'époque Unix.
    pub installed_at: u64,
    /// Exécutable principal, relatif au dossier de version.
    pub entry_point: Option<String>,
    pub files: Vec<ReceiptFile>,
    /// Liens symboliques internes (chemin, cible).
    #[serde(default)]
    pub links: Vec<(String, String)>,
}

/// Ressource publiée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub key: ResourceKey,
    pub version: String,
    pub directory: PathBuf,
    pub entry_point: Option<PathBuf>,
    pub receipt: Receipt,
}

/// Ressource retirée du magasin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    pub key: ResourceKey,
    /// Version courante au moment du retrait, si son pointeur était lisible.
    pub version: Option<String>,
    pub directory: PathBuf,
}

/// Résultat d'une revérification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VerifyReport {
    pub key: ResourceKey,
    pub version: String,
    pub checked_files: usize,
    pub problems: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct CurrentPointer {
    pub(super) version: String,
}
