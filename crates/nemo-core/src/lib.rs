//! Ports et contrats indépendants des adaptateurs d'infrastructure.
#![forbid(unsafe_code)]

mod error;
mod ports;

pub use error::{CoreError, CoreResult};
pub use ports::{
    AcademicRepository, ContextRepository, CurrentContext, MaterialRegistration,
    MaterialRepository, NemoRepository, ProcessingJobRepository, SearchHit, SearchRepository,
    SelectedReference,
};
