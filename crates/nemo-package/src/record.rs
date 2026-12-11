//! Enregistrements portables et validation du graphe de références.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{PackageError, PackageManifest, PackageResult, hash::is_sha256_hex};

/// Un fichier attaché à un enregistrement, désigné par son contenu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordFile {
    /// Rôle du fichier pour l'entité (`original`, `transcript`, `extraction`…).
    pub role: String,
    pub sha256: String,
    pub size: u64,
    /// Chemin relatif ou nom d'origine, indicatif (jamais utilisé comme chemin d'écriture
    /// sans validation par l'importeur).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Enregistrement d'une entité : données JSON, références vers d'autres enregistrements
/// du package et fichiers attachés. Les champs inconnus d'une version mineure future
/// sont ignorés.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackageRecord {
    /// Identifiant package-local stable : `<entity_type>/<origin_id>` (voir [`record_id`]).
    pub id: String,
    pub entity_type: String,
    /// Identifiant de l'entité dans le vault d'origine.
    pub origin_id: String,
    /// Champs métier de l'entité, sans clé locale à remapper.
    #[serde(default)]
    pub data: serde_json::Value,
    /// Références nommées vers d'autres enregistrements du package.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub refs: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<RecordFile>,
}

impl PackageRecord {
    /// Nouvel enregistrement sans référence ni fichier.
    #[must_use]
    pub fn new(entity_type: &str, origin_id: &str, data: serde_json::Value) -> Self {
        Self {
            id: record_id(entity_type, origin_id),
            entity_type: entity_type.to_owned(),
            origin_id: origin_id.to_owned(),
            data,
            refs: BTreeMap::new(),
            files: Vec::new(),
        }
    }

    /// Ajoute une référence vers un autre enregistrement.
    #[must_use]
    pub fn with_ref(mut self, name: &str, entity_type: &str, origin_id: &str) -> Self {
        self.refs.insert(name.to_owned(), record_id(entity_type, origin_id));
        self
    }

    /// Premier fichier du rôle donné.
    #[must_use]
    pub fn file(&self, role: &str) -> Option<&RecordFile> {
        self.files.iter().find(|file| file.role == role)
    }
}

/// Identifiant package-local d'une entité.
#[must_use]
pub fn record_id(entity_type: &str, origin_id: &str) -> String {
    format!("{entity_type}/{origin_id}")
}

pub(crate) fn is_entity_type(value: &str) -> bool {
    let mut bytes = value.bytes();
    matches!(bytes.next(), Some(b'a'..=b'z'))
        && value.len() <= 64
        && bytes.all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_'))
}

pub(crate) fn is_record_id(value: &str) -> bool {
    value.len() <= 256
        && value
            .split_once('/')
            .is_some_and(|(kind, origin)| is_entity_type(kind) && is_origin_id(origin))
}

fn is_origin_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 190
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'))
}

/// Valide les enregistrements contre le manifeste : identifiants uniques et bien formés,
/// comptes exacts, références toutes résolues dans le package, fichiers tous déclarés,
/// aucun contenu orphelin, racine présente et du type annoncé.
pub(crate) fn validate_records(
    manifest: &PackageManifest,
    records: &[PackageRecord],
) -> PackageResult<()> {
    let mut ids = BTreeSet::new();
    let mut counts: BTreeMap<&str, u64> = BTreeMap::new();
    for record in records {
        if !is_entity_type(&record.entity_type)
            || !is_origin_id(&record.origin_id)
            || record.id != record_id(&record.entity_type, &record.origin_id)
        {
            return Err(PackageError::invalid(format!(
                "identifiant d'enregistrement invalide : `{}`",
                truncate(&record.id)
            )));
        }
        if !record.data.is_object() && !record.data.is_null() {
            return Err(PackageError::invalid(format!(
                "données de `{}` : un objet JSON est attendu",
                record.id
            )));
        }
        if !ids.insert(record.id.as_str()) {
            return Err(PackageError::invalid(format!("enregistrement `{}` en double", record.id)));
        }
        *counts.entry(record.entity_type.as_str()).or_default() += 1;
    }
    for set in &manifest.record_sets {
        if counts.remove(set.entity_type.as_str()).unwrap_or(0) != set.count {
            return Err(PackageError::integrity(format!(
                "nombre d'enregistrements `{}` différent du manifeste",
                set.entity_type
            )));
        }
    }
    if let Some(kind) = counts.keys().next() {
        return Err(PackageError::integrity(format!(
            "enregistrements `{kind}` absents du manifeste"
        )));
    }
    let blobs: BTreeMap<&str, u64> =
        manifest.blobs.iter().map(|blob| (blob.sha256.as_str(), blob.size)).collect();
    let mut used = BTreeSet::new();
    for record in records {
        for (name, target) in &record.refs {
            if !ids.contains(target.as_str()) {
                return Err(PackageError::integrity(format!(
                    "`{}` référence `{}` ({name}), absent du package",
                    record.id,
                    truncate(target)
                )));
            }
        }
        for file in &record.files {
            if !is_sha256_hex(&file.sha256) || file.role.is_empty() || file.role.len() > 64 {
                return Err(PackageError::invalid(format!(
                    "fichier mal décrit dans `{}`",
                    record.id
                )));
            }
            match blobs.get(file.sha256.as_str()) {
                Some(size) if *size == file.size => {
                    used.insert(file.sha256.as_str());
                }
                _ => {
                    return Err(PackageError::integrity(format!(
                        "`{}` désigne un contenu absent ou de taille différente",
                        record.id
                    )));
                }
            }
        }
    }
    if used.len() != blobs.len() {
        return Err(PackageError::integrity("contenu non rattaché à un enregistrement"));
    }
    let root = records
        .iter()
        .find(|record| record.id == manifest.scope.root)
        .ok_or_else(|| PackageError::integrity("enregistrement racine absent"))?;
    if root.entity_type != manifest.scope.kind {
        return Err(PackageError::integrity("type de l'enregistrement racine incohérent"));
    }
    Ok(())
}

fn truncate(value: &str) -> String {
    value.chars().take(80).collect()
}
