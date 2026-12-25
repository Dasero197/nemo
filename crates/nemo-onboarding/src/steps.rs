//! Étapes de l'accueil, dans l'ordre.

use serde::{Deserialize, Serialize};

/// Étape de l'accueil. Chaque étape de configuration correspond à une section de
/// `nemo setup`, qui reste utilisable seule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnboardingStep {
    /// Lecture du guide (`nemo guide`).
    Guide,
    /// Vault et fuseau horaire.
    Vault,
    /// Fournisseurs IA : connexion, clé, modèles.
    Ai,
    /// Transcription : moteur, langue, modèle local.
    Transcription,
    /// Préparation audio : débruitage vocal.
    Audio,
    /// Documents : OCR des PDF scannés et supports PDF.
    Documents,
    /// Première année et premier cours, facultatifs.
    FirstCourse,
    /// Commande finale de téléchargements, puis `nemo doctor`.
    Downloads,
}

impl OnboardingStep {
    pub const ALL: [Self; 8] = [
        Self::Guide,
        Self::Vault,
        Self::Ai,
        Self::Transcription,
        Self::Audio,
        Self::Documents,
        Self::FirstCourse,
        Self::Downloads,
    ];

    /// Étapes de configuration, celles de `nemo setup`.
    pub const SETUP: [Self; 6] = [
        Self::Vault,
        Self::Ai,
        Self::Transcription,
        Self::Audio,
        Self::Documents,
        Self::FirstCourse,
    ];

    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Guide => "Le guide",
            Self::Vault => "Le vault",
            Self::Ai => "L'IA",
            Self::Transcription => "La transcription",
            Self::Audio => "L'audio",
            Self::Documents => "Les documents",
            Self::FirstCourse => "Ton premier cours",
            Self::Downloads => "Les téléchargements",
        }
    }

    /// Étape suivante ; `None` après la dernière.
    #[must_use]
    pub fn next(self) -> Option<Self> {
        let index = Self::ALL.iter().position(|step| *step == self)?;
        Self::ALL.get(index + 1).copied()
    }

    /// Rang dans le parcours, à partir de 1.
    #[must_use]
    pub fn number(self) -> usize {
        Self::ALL.iter().position(|step| *step == self).map_or(0, |index| index + 1)
    }
}
