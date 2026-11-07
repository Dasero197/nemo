//! Types métier de Nemo. Ce crate ne dépend d'aucune infrastructure.
#![forbid(unsafe_code)]

mod entities;
mod error;
mod ids;
mod processing;

pub use entities::{
    AcademicYear, Course, CourseStatus, JobState, Material, MediaKind, Session, SessionStatus,
    SourceKind,
};
pub use error::DomainError;
pub use ids::{CourseId, JobId, MaterialId, RunId, SessionId, YearId, short_ref_from_str};
pub use processing::{
    DEFAULT_MAX_JOB_ATTEMPTS, ProcessingFailure, ProcessingJob, ProcessingJobType,
    ProcessingRun, ProcessingRunState, ProcessingStage, ProcessingTarget, RunMetadata,
    RunValidationState,
};
