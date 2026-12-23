//! Enregistrement persistant d'une compaction IA : provenance, empreinte et lecture/écriture dans le vault.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::*;

const COMPACTION_RECORD_SCHEMA_VERSION: u32 = 1;
const COMPACTION_RECORD_KIND: &str = "source_compaction";
const MAX_COMPACTION_RECORD_BYTES: u64 = 16 * 1024 * 1024;

/// Provenance de la compaction d'un extrait préparé.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkCompaction {
    pub mode: CompactionMode,
    pub mode_version: String,
    /// Empreinte SHA-256 du texte brut de l'extrait, avant toute compaction.
    pub source_sha256: String,
}

/// Provenance d'un extrait compacté par l'IA.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompactionRecordSource {
    pub material_id: String,
    pub chunk_id: String,
    pub source_format: String,
    pub source_revision_id: Option<String>,
    pub page_number: Option<u32>,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub source_sha256: String,
    pub normalized_sha256: String,
}

/// Exécution IA qui a produit la compaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompactionRecordAi {
    pub operation_id: Option<String>,
    pub provider_kind: String,
    pub model: String,
}

/// Compaction IA persistée d'un extrait.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompactionRecord {
    pub schema_version: u32,
    pub artifact_kind: String,
    pub mode: CompactionMode,
    pub mode_version: String,
    pub source: CompactionRecordSource,
    /// Texte compacté (sans le préfixe temporel d'une transcription).
    pub text: String,
    pub checks: CompactionChecks,
    pub ai: CompactionRecordAi,
    pub created_at: String,
}

#[must_use]
pub(super) fn sha256_text(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

fn record_path(mode: CompactionMode, source_sha256: &str) -> String {
    format!(".nemo/compactions/{}/{source_sha256}.json", mode.as_str())
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Résultat de la recherche d'une compaction IA pour un extrait.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum CompactionLookup {
    /// Aucun fichier de compaction pour cet extrait et ce mode.
    Absent,
    /// Un fichier existe mais ne peut pas être servi (illisible, provenance
    /// incohérente, date invalide, contrôles de fidélité non respectés).
    Unusable(String),
    /// Compaction à servir, avec sa date de création.
    Usable(Box<(chrono::DateTime<chrono::Utc>, CompactionRecord)>),
}

/// Cherche la compaction IA d'un extrait dans ce mode et dit si elle reste
/// utilisable. Prédicat unique de `compact run`, `compact show` et de la
/// préparation du Digest : un enregistrement édité, importé ou produit avec
/// d'autres seuils est traité de la même façon partout (voir `normalized_source`,
/// le texte normalisé de l'extrait, contre lequel la fidélité est vérifiée).
pub(super) fn lookup_compaction(
    vault: &Vault,
    mode: CompactionMode,
    source_sha256: &str,
    normalized_source: &str,
) -> Result<CompactionLookup, AppError> {
    let record = match read_compaction_record(vault, mode, source_sha256)? {
        RecordRead::Absent => return Ok(CompactionLookup::Absent),
        RecordRead::Invalid(reason) => return Ok(CompactionLookup::Unusable(reason)),
        RecordRead::Found(record) => record,
    };
    let Ok(created_at) = chrono::DateTime::parse_from_rfc3339(&record.created_at) else {
        return Ok(CompactionLookup::Unusable("date de création invalide".to_owned()));
    };
    if let Err(reason) = super::checks::check_compaction(mode, normalized_source, &record.text) {
        return Ok(CompactionLookup::Unusable(format!("contrôle de fidélité : {reason}")));
    }
    Ok(CompactionLookup::Usable(Box::new((created_at.with_timezone(&chrono::Utc), *record))))
}

enum RecordRead {
    Absent,
    Invalid(String),
    Found(Box<CompactionRecord>),
}

fn read_compaction_record(
    vault: &Vault,
    mode: CompactionMode,
    source_sha256: &str,
) -> Result<RecordRead, AppError> {
    if !mode.uses_ai() || !is_sha256_hex(source_sha256) {
        return Ok(RecordRead::Absent);
    }
    let relative = record_path(mode, source_sha256);
    let path = vault.resolve_relative(&relative)?;
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(RecordRead::Absent);
        }
        Err(error) => {
            return Err(CoreError::Persistence(format!(
                "lecture de la compaction {relative} : {error}"
            ))
            .into());
        }
    };
    if !metadata.is_file() || metadata.len() > MAX_COMPACTION_RECORD_BYTES {
        tracing::warn!(path = %relative, "compaction ignorée : fichier irrégulier ou trop grand");
        return Ok(RecordRead::Invalid("fichier irrégulier ou trop grand".to_owned()));
    }
    let bytes =
        nemo_fs::read_bounded_required(&path, MAX_COMPACTION_RECORD_BYTES).map_err(|error| {
            CoreError::Persistence(format!("lecture de la compaction {relative} : {error}"))
        })?;
    let Ok(record) = serde_json::from_slice::<CompactionRecord>(&bytes) else {
        tracing::warn!(path = %relative, "compaction ignorée : contenu illisible");
        return Ok(RecordRead::Invalid("contenu illisible".to_owned()));
    };
    let valid = record.schema_version == COMPACTION_RECORD_SCHEMA_VERSION
        && record.artifact_kind == COMPACTION_RECORD_KIND
        && record.mode == mode
        && record.source.source_sha256 == source_sha256
        && !record.text.trim().is_empty();
    if !valid {
        tracing::warn!(path = %relative, "compaction ignorée : provenance incohérente");
        return Ok(RecordRead::Invalid("provenance incohérente".to_owned()));
    }
    Ok(RecordRead::Found(Box::new(record)))
}

/// Enregistre (ou remplace) la compaction IA d'un extrait.
pub(super) fn write_compaction_record(
    vault: &Vault,
    record: &CompactionRecord,
) -> Result<(), AppError> {
    let bytes = serde_json::to_vec_pretty(record).map_err(|error| {
        CoreError::Persistence(format!("sérialisation d'une compaction : {error}"))
    })?;
    vault.write_atomic(record_path(record.mode, &record.source.source_sha256), &bytes)?;
    Ok(())
}

#[must_use]
pub(super) fn new_compaction_record(
    mode: CompactionMode,
    mode_version: &str,
    source: CompactionRecordSource,
    text: String,
    checks: CompactionChecks,
    ai: CompactionRecordAi,
) -> CompactionRecord {
    CompactionRecord {
        schema_version: COMPACTION_RECORD_SCHEMA_VERSION,
        artifact_kind: COMPACTION_RECORD_KIND.to_owned(),
        mode,
        mode_version: mode_version.to_owned(),
        source,
        text,
        checks,
        ai,
        created_at: chrono::Utc::now().to_rfc3339(),
    }
}
