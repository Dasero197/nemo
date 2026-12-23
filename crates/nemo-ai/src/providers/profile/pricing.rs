//! Tarification déclarée d'un profil de fournisseur.
use super::*;

/// Tarif déclaré par l'utilisateur pour un modèle. Nemo ne connaît aucun tarif
/// fournisseur par défaut : un coût n'est calculé que si ce bloc existe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderPricing {
    /// Version libre du barème (ex. `2026-12`), conservée avec chaque coût calculé.
    pub version: String,
    /// Devise ISO 4217 (ex. `EUR`, `USD`).
    pub currency: String,
    /// Prix d'un million de tokens d'entrée.
    pub input_per_million: f64,
    /// Prix d'un million de tokens de sortie.
    pub output_per_million: f64,
}

impl ProviderPricing {
    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        self.check().map_err(|reason| {
            ProviderConfigError::Invalid(format!(
                "la tarification déclarée est invalide : {reason}"
            ))
        })
    }

    /// Ce qui rend le tarif invalide, en une phrase, ou `Ok` s'il est utilisable.
    pub fn check(&self) -> Result<(), String> {
        let valid_price = |value: f64| value.is_finite() && value >= 0.0;
        if self.version.trim().is_empty() || self.version.len() > 64 {
            return Err("la version du barème est vide ou dépasse 64 caractères".to_owned());
        }
        if self.currency.len() != 3 || !self.currency.bytes().all(|byte| byte.is_ascii_uppercase())
        {
            return Err(format!(
                "la devise `{}` n'est pas un code ISO à trois lettres majuscules (par exemple EUR)",
                self.currency
            ));
        }
        if !valid_price(self.input_per_million) || !valid_price(self.output_per_million) {
            return Err("les prix doivent être des nombres positifs ou nuls".to_owned());
        }
        Ok(())
    }

    /// Coût d'une tentative à partir des tokens communiqués par le fournisseur.
    /// `None` si le fournisseur n'a communiqué aucun décompte exploitable.
    #[must_use]
    pub fn cost(&self, usage: Option<crate::TokenUsage>) -> Option<f64> {
        let usage = usage?;
        let input = usage.input_tokens?;
        let output = usage
            .output_tokens
            .or_else(|| usage.total_tokens.map(|total| total.saturating_sub(input)))?;
        let cost = (input as f64 * self.input_per_million
            + output as f64 * self.output_per_million)
            / 1_000_000.0;
        Some(cost)
    }
}
