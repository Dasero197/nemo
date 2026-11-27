use thiserror::Error;

use crate::MAX_DOCUMENT_ITEMS;

/// Erreurs de sélection et de normalisation, sans dépendance au CLI.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ExportError {
    #[error("--include et --exclude sont mutuellement exclusifs")]
    MutuallyExclusiveFilters,
    #[error("liste de catégories vide, mal formée ou trop longue")]
    InvalidCategoryList,
    #[error("catégorie inconnue : {0}")]
    UnknownCategory(String),
    #[error("catégorie dupliquée : {0}")]
    DuplicateCategory(String),
    #[error("catégorie du digest absente ou non approuvée : {0}")]
    CategoryUnavailable(String),
    #[error("la sélection ne contient aucun élément exportable")]
    EmptySelection,
    #[error("trop d'éléments pour un document (maximum {MAX_DOCUMENT_ITEMS})")]
    TooManyItems,
    #[error("métadonnées du document invalides")]
    InvalidMetadata,
    #[error("identifiant d'élément dupliqué : {0}")]
    DuplicateItemId(String),
    #[error("thème PDF invalide : {0}")]
    InvalidTheme(String),
    #[error("document normalisé invalide : {0}")]
    InvalidDocument(String),
}
