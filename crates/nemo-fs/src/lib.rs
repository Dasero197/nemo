//! Primitives de fichiers partagées par tous les crates Nemo.
//!
//! - [`write_atomic`] publie un fichier complet ou rien : fichier temporaire au nom
//!   unique dans le même dossier, synchronisation, renommage, puis synchronisation
//!   du dossier. Une destination symbolique ou non régulière est refusée.
//! - [`read_bounded`] lit un fichier régulier sans dépasser une taille donnée.
//! - [`lock`] pose un verrou consultatif sur un fichier dédié ; le système le
//!   libère si le processus meurt.
//!
//! Les erreurs restent des [`std::io::Error`] au message en français : chaque crate
//! appelant les enveloppe dans son propre type, avec son contexte.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod atomic;
pub mod lock;
mod read;

pub use atomic::{Mode, write_atomic};
pub use read::{read_bounded, read_bounded_to_string};

#[cfg(test)]
mod tests;
