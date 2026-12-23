//! Recherche locale tolérante, classement contextuel et pagination.
//!
//! Cette crate primitive ne connaît aucune entité de Nemo. L'appelant lui fournit des
//! [`Candidate`] : une charge utile opaque, des champs pondérés, une proximité avec le
//! contexte de travail et une date de récence. La crate décide seulement si un candidat
//! correspond à la requête, dans quel ordre le présenter et quelle page renvoyer.
//!
//! La correspondance est tolérante :
//!
//! - la casse et les accents sont ignorés (« Séance » trouve « seance ») ;
//! - un terme peut être un préfixe (« aud » trouve « audit ») ;
//! - une faute de frappe légère est acceptée sur les termes longs (« audti » trouve « audit ») ;
//! - un nombre court désigne la fin d'une année (« 27 » trouve « 2027 ») ;
//! - tous les termes doivent correspondre, mais chacun peut porter sur un champ différent,
//!   par exemple le nom d'un cours et le libellé de son année.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod matching;
mod normalize;
mod page;

pub use matching::{Candidate, Field, FieldWeight, Proximity, Ranked, SearchQuery, rank};
pub use nemo_redact::{is_invisible_format, is_joiner_or_selector, is_without_glyph};
pub use normalize::{FOLD_VERSION, fold_supplement, normalize, same_term, tokens};
pub use page::{Page, interleave, paginate};

/// Erreur de recherche, sans contenu sensible.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SearchError {
    /// La requête ne contient aucun terme exploitable.
    #[error("la requête de recherche ne contient aucun terme")]
    EmptyQuery,
    /// La requête dépasse la taille acceptée.
    #[error("la requête de recherche dépasse {max} termes")]
    TooManyTerms {
        /// Nombre maximal de termes.
        max: usize,
    },
    /// Un terme de la requête est trop long.
    #[error("un terme de recherche ne peut pas dépasser {max} caractères")]
    TermTooLong {
        /// Nombre maximal de caractères d'un terme.
        max: usize,
    },
    /// Le numéro de page ou la taille de page est invalide.
    #[error("{0}")]
    InvalidPage(String),
}

#[cfg(test)]
mod tests;
