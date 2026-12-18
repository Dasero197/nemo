//! Adaptateur ASR local pour `whisper-cli`.
//!
//! Le crate ne télécharge ni modèle ni binaire. Il exécute un `whisper-cli`
//! explicitement installé, sur un WAV PCM préparé par `nemo-media`.
#![forbid(unsafe_code)]

mod engine_factory;
mod faster_whisper;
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
mod remote;
pub mod resources;
mod transcribe_set;
mod whisper_cpp;
mod whisper_json;
mod worker_protocol;

pub use engine_factory::AsrEngineFactory;
pub use faster_whisper::{FasterWhisperEngine, discover_faster_whisper_worker};
pub use migration::{AsrMigrationError, AsrMigrationReport, migrate_legacy_configuration};
pub use model_catalog::{
    ArtifactQualification, MODEL_ARTIFACTS, ModelArtifactDescriptor, artifact_for, logical_models,
};
pub use model_download::{
    ModelDownloadReport, download_model, download_model_with_progress, remove_model, verify_model,
};
pub use model_lock::AsrModelLock;
pub use model_state::{InstalledModelState, inspect_installed_model};
pub use remote::{
    NemoAiTranscriptionService, RemoteAsrEngine, RemotePieceRequest, RemotePieceTranscript,
    RemoteTranscriptionService,
};
pub use resources::{LegacyModels, legacy_models_directory, migrate_legacy_models, models_root};
pub use transcribe_set::{
    BUILTIN_STANDARD_ID, MAX_TRANSCRIBE_SET_BYTES, TRANSCRIBE_SET_SCHEMA_VERSION, TranscribeSet,
    TranscribeSetError, TranscribeSetStore, TranscribeSetSummary,
};

pub(crate) use process::{is_text_file_busy, run_command};
pub use whisper_cpp::WhisperCliEngine;
pub use whisper_json::parse_whisper_json_for_recovery;
