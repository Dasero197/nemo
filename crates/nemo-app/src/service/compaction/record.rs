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

/// Compaction IA d'un extrait dans ce mode, si elle existe et reste valide.
pub(super) fn load_compaction_record(
    vault: &Vault,
    mode: CompactionMode,
    source_sha256: &str,
) -> Result<Option<CompactionRecord>, AppError> {
    if !mode.uses_ai() || !is_sha256_hex(source_sha256) {
        return Ok(None);
    }
    let relative = record_path(mode, source_sha256);
    let path = vault.resolve_relative(&relative)?;
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(CoreError::Persistence(format!(
                "lecture de la compaction {relative} : {error}"
            ))
            .into());
        }
    };
    if !metadata.is_file() || metadata.len() > MAX_COMPACTION_RECORD_BYTES {
        tracing::warn!(path = %relative, "compaction ignorée : fichier irrégulier ou trop grand");
        return Ok(None);
    }
    let bytes =
        nemo_fs::read_bounded_required(&path, MAX_COMPACTION_RECORD_BYTES).map_err(|error| {
            CoreError::Persistence(format!("lecture de la compaction {relative} : {error}"))
        })?;
    let Ok(record) = serde_json::from_slice::<CompactionRecord>(&bytes) else {
        tracing::warn!(path = %relative, "compaction ignorée : contenu illisible");
        return Ok(None);
    };
    let valid = record.schema_version == COMPACTION_RECORD_SCHEMA_VERSION
        && record.artifact_kind == COMPACTION_RECORD_KIND
        && record.mode == mode
        && record.source.source_sha256 == source_sha256
        && !record.text.trim().is_empty();
    if !valid {
        tracing::warn!(path = %relative, "compaction ignorée : provenance incohérente");
        return Ok(None);
    }
    Ok(Some(record))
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
