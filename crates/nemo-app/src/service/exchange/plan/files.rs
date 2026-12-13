//! Actions sur les fichiers d'un plan d'import : création, identique ou conflit.

use super::*;

/// Action sur un fichier du package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in super::super) enum FileActionKind {
    /// Absent du vault : il sera écrit.
    Create,
    /// Déjà présent avec le même contenu : rien à faire.
    Identical,
    /// Présent avec un autre contenu : la version locale est gardée.
    Conflict,
}

/// Provenance du contenu à écrire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub(in super::super) enum FileSource {
    /// Contenu tel qu'il figure dans le package.
    Package,
    /// Contenu réécrit pour le réancrage, rangé dans `.nemo/imports/<plan>/rewritten/`.
    Rewritten,
    /// Lien physique vers un fichier local identique (même SHA-256), copie à défaut.
    Link { from: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(in super::super) struct FileAction {
    /// SHA-256 du contenu final.
    pub(in super::super) sha256: String,
    /// SHA-256 du contenu dans le package (identique sauf réécriture).
    pub(in super::super) package_sha256: String,
    pub(in super::super) size: u64,
    pub(in super::super) path: String,
    pub(in super::super) kind: FileActionKind,
    pub(in super::super) source: FileSource,
}
