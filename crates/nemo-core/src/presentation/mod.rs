//! Modèles de présentation structurés et renderers Pretty / JSON.
//!
//! Ce module sépare strictement les données à présenter de leur rendu textuel ou sérialisé.
//! Les résultats métier restent rigoureusement identiques quel que soit le renderer utilisé.

mod json;
mod models;
mod pretty;
#[cfg(test)]
mod tests;
mod units;
mod width;

pub use json::JsonRenderer;
pub use models::{
    BadgeTone, KeyValueGroup, KeyValuePair, PresentationBadge, PresentationList, PresentationModel,
    PresentationPanel, PresentationSection, PresentationTable, PresentationTree, TreeNode,
};
pub use pretty::PrettyRenderer;
pub use units::{count_noun, format_count, format_instant, format_size_bytes};

/// Trait unifié de rendu pour les interfaces utilisateur (CLI, Web, GUI, etc.).
pub trait PresentationRenderer {
    type Error;

    /// Rend un modèle de présentation complet sous forme de chaîne de caractères.
    fn render(&self, model: &PresentationModel) -> Result<String, Self::Error>;
}
