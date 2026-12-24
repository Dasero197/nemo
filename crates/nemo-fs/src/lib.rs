//! Primitives de fichiers partagées par tous les crates Nemo.
//!
//! - [`write_atomic`] publie un fichier complet ou rien : fichier temporaire au nom
//!   unique dans le même dossier, synchronisation, renommage, puis synchronisation
//!   du dossier. Une destination symbolique ou non régulière est refusée.
//! - [`create_dir_all_private`], [`private_create_new`] et [`find_exposed`] posent et
//!   vérifient la politique de droits privés (dossiers 0700, fichiers 0600 sous Unix).
//! - [`read_bounded`] lit un fichier régulier sans dépasser une taille donnée.
//! - [`rename_no_replace`] déplace un fichier sans jamais écraser la destination ;
//!   [`rename_dir_no_replace`] publie de même un dossier construit à côté.
//! - [`lock`] pose un verrou consultatif sur un fichier dédié ; le système le
//!   libère si le processus meurt.
//! - [`scratch`] range le travail d'une exécution dans un dossier verrouillé et
//!   retire ceux dont le propriétaire est mort ; [`scratch::partial`] fait de même
//!   pour un fichier volumineux écrit à côté de sa destination (`.nemo-*.partial`).
//! - [`without_verbatim_prefix`] retire le préfixe `\\?\` que `canonicalize` produit sous Windows ;
//!   [`ReadablePath::readable`] en fait le point d'entrée de tout affichage de chemin.
//! - [`sqlite`] traduit une erreur SQLite en une phrase française qui nomme la cause
//!   et la commande qui la résout.
//! - [`available_space`] mesure l'espace libre du volume qui contient un chemin.
//!
//! Les erreurs restent des [`std::io::Error`] au message en français : chaque crate
//! appelant les enveloppe dans son propre type, avec son contexte.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod atomic;
mod cause;
pub mod lock;
mod private;
mod read;
mod rename;
pub mod scratch;
mod space;
pub mod sqlite;
pub mod usage;
mod verbatim;

pub use atomic::{Mode, is_transient_rename_error, rename_retrying, replace_file, write_atomic};
pub use cause::{io_cause, localize_os_errors};
pub use private::{
    ExposedEntry, Exposure, create_dir_all_private, create_dir_private, ensure_private_file,
    find_exposed, private_append, private_create_new, private_lock_file, private_tempdir,
    restrict_existing_file,
};
pub use read::{read_bounded, read_bounded_required, read_bounded_to_string};
pub use rename::{rename_dir_no_replace, rename_no_replace};
pub use space::{available_space, available_space_near};
pub use verbatim::{ReadablePath, without_verbatim_prefix};

#[cfg(test)]
mod tests;
