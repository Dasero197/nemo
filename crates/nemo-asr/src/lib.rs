//! Adaptateur ASR local pour `whisper-cli`.
//!
//! Le crate ne télécharge ni modèle ni binaire. Il exécute un `whisper-cli`
//! explicitement installé, sur un WAV PCM préparé par `nemo-media`.
#![forbid(unsafe_code)]

mod auxiliary;
mod engine_factory;
mod faster_whisper;
mod legacy_sets;
mod migration;
mod model_catalog;
mod model_download;
mod model_fs;
mod model_lock;
mod model_manifest;
mod model_state;
mod paths;
mod process;
mod progress_supervisor;
mod prompt;
mod remote;
pub mod resources;
mod transcribe_set;
pub mod transcript_cleanup;
mod whisper_cpp;
mod whisper_json;
mod worker_protocol;

pub use auxiliary::{
    AuxiliaryReport, AuxiliaryState, inspect_auxiliary, install_auxiliary_with_progress,
    remove_auxiliary, verify_auxiliary,
};
pub use engine_factory::AsrEngineFactory;
pub use faster_whisper::{FasterWhisperEngine, discover_faster_whisper_worker};
pub use legacy_sets::{LegacySetUpgradeReport, SkippedLegacySet, UpgradedLegacySet};
pub use migration::{AsrMigrationError, AsrMigrationReport, migrate_legacy_configuration};
pub use model_catalog::{
    AUXILIARY_ARTIFACTS, ArtifactQualification, AuxiliaryArtifact, AuxiliaryPurpose,
    MODEL_ARTIFACTS, ModelArtifactDescriptor, SILERO_VAD, artifact_for, auxiliary_artifact,
    auxiliary_for, logical_models,
};
pub use model_download::{
    ModelDownloadReport, download_model, download_model_with_progress, model_is_managed,
    remove_model, verify_model,
};
pub use model_lock::AsrModelLock;
pub use model_state::{InstalledModelState, inspect_installed_model};
pub use prompt::{PromptNote, legacy_submitted_prompt_v1, prompt_delivery, prompt_delivery_note};
pub use remote::{
    NemoAiTranscriptionService, RemoteAsrEngine, RemotePieceRequest, RemotePieceTranscript,
    RemoteTranscriptionService, purge_stale_remote_work,
};
pub use resources::{
    LegacyModels, legacy_models_directory, migrate_legacy_models, models_root, models_root_refusal,
    models_root_refusal_message,
};
pub use transcribe_set::{
    BUILTIN_STANDARD_ID, MAX_TRANSCRIBE_SET_BYTES, TRANSCRIBE_SET_SCHEMA_VERSION, TranscribeSet,
    TranscribeSetError, TranscribeSetStore, TranscribeSetSummary, VadParameters,
};

pub(crate) use process::{is_text_file_busy, run_command};
pub use whisper_cpp::WhisperCliEngine;
pub use whisper_json::{ParsedTranscription, parse_whisper_json, sanitize_whisper_json_bytes};
