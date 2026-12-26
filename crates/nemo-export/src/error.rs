use thiserror::Error;

use crate::{MAX_DOCUMENT_ITEMS, MAX_FILTER_CATEGORIES};

/// Erreurs de sélection et de normalisation, sans dépendance au CLI.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ExportError {
    #[error("--include et --exclude sont mutuellement exclusifs")]
    MutuallyExclusiveFilters,
    #[error("la liste de catégories est vide")]
    EmptyCategoryList,
    #[error(
        "la liste de catégories est mal formée : un nom est vide (virgule en trop ou en début, en fin de liste)"
    )]
    MalformedCategoryList,
    #[error("la liste de catégories est trop longue (maximum {MAX_FILTER_CATEGORIES})")]
    TooManyCategories,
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
    #[error("métadonnées du document invalides : {0}")]
    InvalidMetadata(&'static str),
    #[error("identifiant d'élément dupliqué : {0}")]
    DuplicateItemId(String),
    #[error("thème PDF invalide : {0}")]
    InvalidTheme(String),
    #[error("document normalisé invalide : {0}")]
    InvalidDocument(String),
}
