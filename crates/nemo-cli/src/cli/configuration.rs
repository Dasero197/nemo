//! Configuration CLI : defaults utilisateur, fournisseurs, setup et thèmes PDF.
//!
//! Les fonctions restent réexportées depuis ce module afin de préserver les
//! points d'entrée internes utilisés par le dispatch et les tests CLI.
use super::*;

pub(crate) const MAX_PROVIDER_CONFIG_BYTES: u64 = 1024 * 1024;

mod asr;
mod audio;
mod defaults;
mod paths;
mod pdf_themes;
mod provider_commands;
mod providers;
mod setup;

pub(crate) use asr::*;
pub(crate) use audio::*;
pub(crate) use defaults::*;
pub(crate) use paths::*;
pub(crate) use pdf_themes::*;
pub(crate) use provider_commands::*;
pub(crate) use providers::*;
pub(crate) use setup::*;
