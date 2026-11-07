//! Types métier de Nemo. Ce crate ne dépend d'aucune infrastructure.
#![forbid(unsafe_code)]

mod entities;
mod error;
mod ids;

pub use entities::{
    AcademicYear, Course, CourseStatus, JobState, Material, MediaKind, Session, SessionStatus,
    SourceKind,
};
pub use error::DomainError;
pub use ids::{CourseId, JobId, MaterialId, SessionId, YearId, short_ref_from_str};
