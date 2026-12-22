//! Primitives de fichiers partagées par tous les crates Nemo.
//!
//! - [`write_atomic`] publie un fichier complet ou rien : fichier temporaire au nom
//!   unique dans le même dossier, synchronisation, renommage, puis synchronisation
//!   du dossier. Une destination symbolique ou non régulière est refusée.
//! - [`read_bounded`] lit un fichier régulier sans dépasser une taille donnée.
//! - [`rename_no_replace`] déplace un fichier sans jamais écraser la destination.
//! - [`lock`] pose un verrou consultatif sur un fichier dédié ; le système le
//!   libère si le processus meurt.
//! - [`scratch`] range le travail d'une exécution dans un dossier verrouillé et
//!   retire ceux dont le propriétaire est mort.
//! - [`without_verbatim_prefix`] retire le préfixe `\\?\` que `canonicalize` produit sous Windows.
//! - [`available_space`] mesure l'espace libre du volume qui contient un chemin.
//!
//! Les erreurs restent des [`std::io::Error`] au message en français : chaque crate
//! appelant les enveloppe dans son propre type, avec son contexte.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod atomic;
pub mod lock;
mod read;
mod rename;
pub mod scratch;
mod space;
mod verbatim;

pub use atomic::{Mode, write_atomic};
pub use read::{read_bounded, read_bounded_required, read_bounded_to_string};
pub use rename::rename_no_replace;
pub use space::{available_space, available_space_near};
pub use verbatim::without_verbatim_prefix;

#[cfg(test)]
mod tests;
