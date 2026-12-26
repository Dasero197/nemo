//! Modèle documentaire déterministe construit à partir d'un digest approuvé.
//!
//! Ce crate ne lit ni le vault ni SQLite et n'appelle aucun fournisseur IA.
//! `nemo-app` lui transmet les éléments et leurs états de revue ; ce crate
//! construit un catalogue, résout les filtres, normalise le document et rend
//! une source Typst déterministe sans compiler ni exécuter de templates.
#![forbid(unsafe_code)]

mod catalog;
mod coverage;
mod document;
mod error;
mod fonts;
mod selection;
mod theme;
mod typst;

#[cfg(test)]
mod tests;

pub use catalog::{
    CatalogEntry, DetailLevel, ElementCatalog, ElementCategory, PdfProfile, ReviewState,
    ReviewedDigestItem,
};
pub use coverage::{FontCoverage, TextLocation, UncoveredText, uncovered_text};
pub use document::{
    ApprovedDigestDocument, DocumentEvidence, DocumentItem, DocumentMetadata, DocumentSection,
};
pub use error::ExportError;
pub use fonts::{
    BODY_FONT_FAMILY, BUNDLED_FONT_FAMILIES, BUNDLED_FONTS, BundledFont,
    GLYPH_COMPLEMENT_FONT_FAMILY, MONOSPACE_FONT_FAMILY,
};
pub use selection::SelectionOptions;
pub use theme::{
    ElementLayout, ElementTheme, MAX_THEME_TOML_BYTES, PageOrientation, PageTheme, PaperSize,
    PdfTheme, ThemeColors, ThemeIdentity, TypographyTheme,
};
pub use typst::{
    TypstTemplateModules, render_typst_source, render_typst_template_modules,
    typst_template_entry_point,
};

pub use catalog::ALL_CATEGORIES;
pub(crate) use document::validate_metadata;

pub(crate) const MAX_FILTER_CATEGORIES: usize = 64;
pub(crate) const MAX_DOCUMENT_ITEMS: usize = 500;
