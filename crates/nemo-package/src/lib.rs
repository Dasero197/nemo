//! Format de package portable Nemo (`.nemo-pack`).
//!
//! Un package transporte un sous-ensemble d'un vault (année, cours, séance ou document)
//! d'un utilisateur à un autre. Cette crate primitive ne connaît aucune entité de Nemo :
//! l'appelant lui confie des [`PackageRecord`] (enregistrements JSON typés, reliés entre
//! eux par des références package-locales) et des fichiers, stockés une seule fois sous
//! leur SHA-256. La crate garantit le format, la compression et la sûreté de la lecture.
//!
//! # Format
//!
//! Une archive tar compressée Zstandard. Ses chemins sont entièrement prévisibles :
//!
//! ```text
//! manifest.json                       toujours la première entrée
//! records/<entity_type>.json          un tableau d'enregistrements par type
//! blobs/sha256/<2 hex>/<64 hex>       chaque contenu une seule fois
//! ```
//!
//! Aucun autre chemin n'est accepté, ce qui écarte par construction les traversées de
//! répertoire, les noms ambigus selon la casse ou l'Unicode et les liens.
//!
//! # Compression
//!
//! Le profil [`CompressionProfile::Maximum`] (par défaut) vise le plus petit fichier sans
//! perte : Zstandard niveau 19, correspondances longues sur une fenêtre de 128 Mio et
//! compression multi-cœurs. Les contenus textuels sont regroupés par nature pour que la
//! compression exploite leurs ressemblances ; les médias déjà compressés (MP3, PDF
//! image, ZIP…) sont placés à la fin, dans une trame à faible niveau qui ne ralentit pas
//! l'export pour un gain nul.
//!
//! # Lecture
//!
//! [`PackageReader`] traite tout package comme une entrée non fiable : manifeste borné,
//! types d'entrées réguliers uniquement, chemins exacts attendus, tailles et SHA-256
//! vérifiés pendant la lecture, limites de volume, graphe des références validé. Rien
//! n'est jamais exécuté.
//!
//! # Chiffrement et code de contrôle
//!
//! Un package peut être chiffré par phrase secrète au format age standard
//! ([`PackageEncryption`]) : sans la phrase, il ne peut être ni lu ni modifié sans que la
//! lecture échoue. Le [`check_code`] du fichier transmis, communiqué par un autre canal,
//! permet de vérifier qu'il n'a pas été remplacé.
#![forbid(unsafe_code)]

mod compression;
mod crypto;
mod hash;
mod manifest;
mod reader;
mod record;
mod writer;

#[cfg(test)]
mod tests;

pub use compression::{CompressionProfile, is_precompressed_name};
pub use crypto::{
    DEFAULT_WORK_FACTOR, MAX_WORK_FACTOR, PackageEncryption, SecretString, check_code,
    check_code_matches, displayable_code, is_encrypted,
};
pub use hash::{is_sha256_hex, sha256_file};
pub use manifest::{
    BlobEntry, CompressionInfo, FORMAT_MAJOR, FORMAT_MINOR, FORMAT_NAME, FormatVersion,
    KNOWN_FEATURES, PACKAGE_EXTENSION, PackageManifest, PackageScope, Producer, RecordSetEntry,
    WithheldSummary,
};
pub use reader::{BlobSelector, ExtractedPackage, PackageReader, ReadLimits, VerifiedPackage};
pub use record::{PackageRecord, RecordFile, record_id};
pub use writer::{PackageBuilder, PackageHeader, PackageSummary, WriteOptions};

/// Étape d'une opération longue sur un package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackagePhase {
    /// Calcul des empreintes des fichiers à inclure.
    Hashing,
    /// Compression et écriture de l'archive.
    Writing,
    /// Lecture et vérification de l'archive.
    Verifying,
    /// Extraction vérifiée dans un répertoire de travail.
    Extracting,
}

/// Avancement transmis à l'appelant ; `done_bytes`/`total_bytes` portent sur les contenus
/// non compressés.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackageProgress {
    pub phase: PackagePhase,
    pub done_bytes: u64,
    pub total_bytes: u64,
}

/// Rappel d'avancement : retourner `false` demande l'arrêt ([`PackageError::Cancelled`]).
pub type ProgressFn<'a> = &'a mut dyn FnMut(PackageProgress) -> bool;

/// Erreur de package. Les messages ne contiennent ni contenu ni chemin du vault source.
#[derive(Debug, thiserror::Error)]
pub enum PackageError {
    #[error("entrée/sortie du package : {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON du package invalide : {0}")]
    Json(#[from] serde_json::Error),
    /// Un fichier source à empaqueter n'a pas pu être ouvert : c'est le document
    /// d'origine qui manque ou est illisible, pas le dossier de destination.
    #[error(
        "fichier à empaqueter illisible `{}` : {error}",
        nemo_fs::ReadablePath::readable(path.as_path())
    )]
    Source { path: std::path::PathBuf, error: std::io::Error },
    #[error("package invalide : {0}")]
    Invalid(String),
    #[error(
        "format de package {major}.{minor} non pris en charge (cette version de Nemo lit le format {FORMAT_MAJOR}.x)"
    )]
    UnsupportedVersion { major: u32, minor: u32 },
    #[error("le package exige une fonctionnalité inconnue de cette version de Nemo : {0}")]
    UnknownRequiredFeature(String),
    #[error("intégrité du package compromise : {0}")]
    Integrity(String),
    #[error("limite de sûreté dépassée : {0}")]
    Limit(String),
    #[error("opération sur le package annulée")]
    Cancelled,
    #[error("ce package est chiffré : indique sa phrase secrète")]
    PassphraseRequired,
    #[error("phrase secrète incorrecte pour ce package, ou en-tête du package altéré")]
    WrongPassphrase,
}

impl PackageError {
    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }

    pub(crate) fn integrity(message: impl Into<String>) -> Self {
        Self::Integrity(message.into())
    }
}

/// Raccourci de résultat de la crate.
pub type PackageResult<T> = Result<T, PackageError>;
