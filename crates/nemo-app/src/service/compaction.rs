//! Compaction des sources du paquet Digest.
//!
//! Trois modes nommés : `normalisation` (déterministe, sans IA, appliquée par
//! défaut à la préparation), `nettoyage` et `condensation` (IA, explicites,
//! persistées par extrait et adressées par l'empreinte du texte source). La
//! préparation choisit pour chaque extrait la compaction à utiliser et trace
//! son mode, sa version et l'empreinte de la source.

use super::*;

mod checks;
mod mode;
mod normalisation;
mod record;
mod run;
mod select;
mod strategy;

pub use checks::CompactionChecks;
pub use mode::{CompactionMode, CompactionSelection};
pub use record::{ChunkCompaction, CompactionRecord};
pub use run::{
    CompactionRejection, SourceCompactionEntry, SourceCompactionOutcome, SourceCompactionStatus,
};
pub use select::UnusableCompaction;
pub(crate) use select::apply_compaction;
