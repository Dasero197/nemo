//! Modes de compaction (`normalisation`, `nettoyage`, `condensation`) et leur sélection.

use serde::{Deserialize, Serialize};

/// Mode de compaction d'un extrait.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactionMode {
    /// Déterministe : espaces, lignes, césures prouvées par le texte, hésitations.
    Normalisation,
    /// IA : retire disfluences et bruit, garde tout le contenu.
    Nettoyage,
    /// IA : supprime la redondance, garde tous les faits.
    Condensation,
}

impl CompactionMode {
    pub const AI_MODES: [Self; 2] = [Self::Nettoyage, Self::Condensation];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normalisation => "normalisation",
            Self::Nettoyage => "nettoyage",
            Self::Condensation => "condensation",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "normalisation" => Some(Self::Normalisation),
            "nettoyage" => Some(Self::Nettoyage),
            "condensation" => Some(Self::Condensation),
            _ => None,
        }
    }

    #[must_use]
    pub const fn uses_ai(self) -> bool {
        !matches!(self, Self::Normalisation)
    }

    /// Bornes du ratio caractères sortie/entrée accepté (en pour cent).
    pub(super) const fn ratio_bounds_percent(self) -> (u64, u64) {
        match self {
            Self::Normalisation => (0, 100),
            Self::Nettoyage => (50, 110),
            Self::Condensation => (10, 90),
        }
    }

    /// Part minimale des termes clés de la source retrouvés dans la sortie.
    pub(super) const fn minimum_term_coverage_percent(self) -> u64 {
        match self {
            Self::Normalisation => 100,
            Self::Nettoyage => 90,
            Self::Condensation => 60,
        }
    }

    /// Part maximale de mots absents de la source dans la sortie.
    pub(super) const fn maximum_novel_word_percent(self) -> u64 {
        match self {
            Self::Normalisation => 0,
            Self::Nettoyage => 15,
            Self::Condensation => 35,
        }
    }
}

/// Compaction retenue pour les extraits d'une préparation. Sérialisée par
/// son nom (`auto`, `normalisation`, `nettoyage`, `condensation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompactionSelection {
    /// La compaction IA la plus récente de l'extrait, sinon la normalisation.
    #[default]
    Auto,
    /// Ce mode s'il existe pour l'extrait, sinon la normalisation.
    Only(CompactionMode),
}

impl Serialize for CompactionSelection {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for CompactionSelection {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "compaction inconnue `{value}` (auto, normalisation, nettoyage ou condensation)"
            ))
        })
    }
}

impl CompactionSelection {
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "auto" => Some(Self::Auto),
            other => CompactionMode::parse(other).map(Self::Only),
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Only(mode) => mode.as_str(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_and_modes_parse_their_names() {
        assert_eq!(CompactionSelection::parse("auto"), Some(CompactionSelection::Auto));
        assert_eq!(
            CompactionSelection::parse("condensation"),
            Some(CompactionSelection::Only(CompactionMode::Condensation))
        );
        assert_eq!(CompactionSelection::parse("2"), None);
        assert!(!CompactionMode::Normalisation.uses_ai());
    }
}
