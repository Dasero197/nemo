//! Vues de présentation spécialisées, réparties par domaine.

use super::*;

mod academic;
mod audio;
mod compaction;
mod digest;
mod documents;
mod questions;
mod system;
mod topics;
mod workload;

pub(crate) use academic::*;
pub(crate) use audio::*;
pub(crate) use compaction::*;
pub(crate) use digest::*;
pub(crate) use documents::*;
pub(crate) use questions::*;
pub(crate) use system::*;
pub(crate) use topics::*;
pub(crate) use workload::*;
