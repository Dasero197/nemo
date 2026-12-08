//! Capacités fonctionnelles indépendantes du protocole fournisseur.
use serde::{Deserialize, Serialize};

/// Fonction qu'un modèle configuré est autorisé à remplir dans Nemo.
///
/// Cette taxonomie ne décrit pas l'API HTTP (voir [`crate::ProviderKind`]). Un même
/// profil peut annoncer plusieurs capacités lorsque le modèle les prend réellement
/// en charge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiCapability {
    TextGeneration,
    Decision,
    Transcription,
    Embeddings,
}

impl AiCapability {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TextGeneration => "text_generation",
            Self::Decision => "decision",
            Self::Transcription => "transcription",
            Self::Embeddings => "embeddings",
        }
    }
}

impl std::fmt::Display for AiCapability {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Valeur de compatibilité pour les profils historiques qui n'avaient pas de capacité.
pub fn default_capabilities() -> Vec<AiCapability> {
    vec![AiCapability::TextGeneration]
}
