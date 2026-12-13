//! Magasin des opérations IA : enregistrements, tentatives, reprises et artefacts d'une
//! exécution, persistés dans le coffre.
use std::path::PathBuf;

mod fs;
mod model;
mod resume;
mod state;
mod store;

pub use model::{
    AiOperationAttempt, AiOperationCorrectionArtifact, AiOperationError, AiOperationEvaluation,
    AiOperationEvaluationInspection, AiOperationIdentity, AiOperationInspection,
    AiOperationIntermediateArtifact, AiOperationRecord, AiResumePoint,
};
pub use state::AiOperationState;

use fs::read_optional_json;

const AI_OPERATION_SCHEMA_VERSION: u32 = 4;
const MAX_RAW_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_OPERATION_ARTIFACT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_INTERMEDIATE_ARTIFACTS_PER_ATTEMPT: usize = 32;
const MAX_INTERMEDIATE_ARTIFACT_BYTES: u64 = 32 * 1024 * 1024;

fn is_valid_intermediate_artifact_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
        })
}

pub struct AiOperationStore {
    vault: PathBuf,
}

#[cfg(test)]
mod tests;
