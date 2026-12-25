//! Manifeste du package : identité, portée, provenance et inventaire vérifiable.
use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{PackageError, PackageResult, hash::is_sha256_hex, record::is_entity_type};

/// Nom de format inscrit dans chaque manifeste.
pub const FORMAT_NAME: &str = "nemo-package";
/// Version majeure : une rupture de compatibilité l'augmente.
pub const FORMAT_MAJOR: u32 = 1;
/// Version mineure : des champs optionnels compatibles l'augmentent.
pub const FORMAT_MINOR: u32 = 0;
/// Extension de fichier recommandée.
pub const PACKAGE_EXTENSION: &str = "nemo-pack";
/// Fonctionnalités obligatoires que ce lecteur sait honorer.
pub const KNOWN_FEATURES: &[&str] = &["withheld-files"];

/// Chemin de l'entrée manifeste.
pub(crate) const MANIFEST_PATH: &str = "manifest.json";

/// Version du format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormatVersion {
    pub major: u32,
    pub minor: u32,
}

/// Portée du package : le type de l'entité racine et son enregistrement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageScope {
    /// Type de l'entité racine (`academic_year`, `course`, `session`, `document`…).
    pub kind: String,
    /// Identifiant package-local de l'enregistrement racine.
    pub root: String,
    /// Libellé lisible (nom du cours, titre du document…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Application qui a produit le package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Producer {
    pub application: String,
    pub version: String,
}

/// Réglages de compression, à titre informatif : le lecteur ne s'en sert pas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompressionInfo {
    pub algorithm: String,
    pub profile: String,
    pub level: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long_window_log: Option<u32>,
}

/// Résumé des fichiers volontairement absents du package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WithheldSummary {
    pub mode: String,
    pub count: u64,
}

/// Un fichier d'enregistrements (`records/<entity_type>.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordSetEntry {
    pub entity_type: String,
    pub count: u64,
    pub size: u64,
    pub sha256: String,
}

impl RecordSetEntry {
    /// Chemin de l'entrée dans l'archive.
    #[must_use]
    pub fn path(&self) -> String {
        format!("records/{}.json", self.entity_type)
    }
}

/// Un contenu stocké une seule fois sous son SHA-256.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobEntry {
    pub sha256: String,
    pub size: u64,
    /// Contenu déjà compressé (média, ZIP…), stocké en fin d'archive.
    #[serde(default)]
    pub precompressed: bool,
}

impl BlobEntry {
    /// Chemin de l'entrée dans l'archive.
    #[must_use]
    pub fn path(&self) -> String {
        blob_path(&self.sha256)
    }
}

pub(crate) fn blob_path(sha256: &str) -> String {
    format!("blobs/sha256/{}/{sha256}", &sha256[..2])
}

/// Manifeste complet. Les champs inconnus d'une version mineure future sont ignorés.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackageManifest {
    pub format_name: String,
    pub format_version: FormatVersion,
    pub package_id: String,
    pub scope: PackageScope,
    pub created_at: DateTime<Utc>,
    pub created_by: Producer,
    /// Identifiant stable du vault d'origine (jamais un chemin).
    pub source_vault_id: String,
    /// Fonctionnalités que le lecteur doit connaître pour importer correctement.
    #[serde(default)]
    pub required_features: Vec<String>,
    /// Présent lorsque le package décrit des fichiers retirés sans les embarquer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withheld: Option<WithheldSummary>,
    /// Familles de données volontairement exclues (identifiants, tentatives de quiz…).
    #[serde(default)]
    pub exclusions: Vec<String>,
    /// Contexte d'origine purement informatif ; jamais une destination par défaut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_context: Option<serde_json::Value>,
    pub compression: CompressionInfo,
    pub record_sets: Vec<RecordSetEntry>,
    pub blobs: Vec<BlobEntry>,
}

impl PackageManifest {
    /// Volume non compressé total des enregistrements et contenus.
    #[must_use]
    pub fn uncompressed_bytes(&self) -> u64 {
        self.record_sets
            .iter()
            .map(|set| set.size)
            .chain(self.blobs.iter().map(|blob| blob.size))
            .fold(0_u64, u64::saturating_add)
    }

    /// Nombre total d'enregistrements.
    #[must_use]
    pub fn record_count(&self) -> u64 {
        self.record_sets.iter().map(|set| set.count).fold(0_u64, u64::saturating_add)
    }

    /// Vérifie le format, la version, les fonctionnalités et la cohérence de l'inventaire.
    pub fn validate(&self) -> PackageResult<()> {
        if self.format_name != FORMAT_NAME {
            return Err(PackageError::invalid("ce fichier n'est pas un package Nemo"));
        }
        if self.format_version.major != FORMAT_MAJOR {
            return Err(PackageError::UnsupportedVersion {
                major: self.format_version.major,
                minor: self.format_version.minor,
            });
        }
        if let Some(feature) = self
            .required_features
            .iter()
            .find(|feature| !KNOWN_FEATURES.contains(&feature.as_str()))
        {
            return Err(PackageError::UnknownRequiredFeature(feature.clone()));
        }
        if self.required_features.iter().any(|feature| feature == "withheld-files")
            && self.format_version.minor < 1
        {
            return Err(PackageError::invalid(
                "la fonctionnalité `withheld-files` exige le format 1.1",
            ));
        }
        if uuid::Uuid::parse_str(&self.package_id).is_err() {
            return Err(PackageError::invalid("identifiant de package invalide"));
        }
        if !is_entity_type(&self.scope.kind) || !crate::record::is_record_id(&self.scope.root) {
            return Err(PackageError::invalid("portée du package invalide"));
        }
        if self.source_vault_id.trim().is_empty() || self.source_vault_id.len() > 128 {
            return Err(PackageError::invalid("identifiant du vault d'origine invalide"));
        }
        let mut types = BTreeSet::new();
        for set in &self.record_sets {
            if !is_entity_type(&set.entity_type) || !is_sha256_hex(&set.sha256) {
                return Err(PackageError::invalid("ensemble d'enregistrements mal décrit"));
            }
            if !types.insert(set.entity_type.as_str()) {
                return Err(PackageError::invalid(format!(
                    "type d'enregistrement `{}` déclaré deux fois",
                    set.entity_type
                )));
            }
        }
        let mut blobs = BTreeSet::new();
        for blob in &self.blobs {
            if !is_sha256_hex(&blob.sha256) {
                return Err(PackageError::invalid("empreinte de contenu invalide"));
            }
            if !blobs.insert(blob.sha256.as_str()) {
                return Err(PackageError::invalid("contenu déclaré deux fois"));
            }
        }
        Ok(())
    }
}
