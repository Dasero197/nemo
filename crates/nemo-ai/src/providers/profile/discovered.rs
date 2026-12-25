//! Valeurs qu'un rafraîchissement a écrites dans un profil.
use super::*;

/// Valeurs qu'un rafraîchissement (`nemo config providers refresh`) a écrites
/// dans le profil, telles qu'il les a écrites.
///
/// Elles servent à reconnaître un réglage modifié à la main : un réglage dont la
/// valeur actuelle diffère de celle notée ici appartient à l'utilisateur, et aucun
/// rafraîchissement ne le remplace plus.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderDiscoveredValues {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_context_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_supported_output_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_requests_per_minute: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens_per_minute: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_requests_per_day: Option<u32>,
    /// Date du dernier rafraîchissement qui a écrit une valeur (RFC 3339).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refreshed_at: Option<String>,
}

impl ProviderDiscoveredValues {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Plus aucune valeur notée : la date du rafraîchissement ne dit plus rien.
    pub(crate) fn drop_date_when_empty(&mut self) {
        let values = Self { refreshed_at: None, ..self.clone() };
        if values.is_empty() {
            self.refreshed_at = None;
        }
    }

    pub(super) fn validate(&self) -> Result<(), ProviderConfigError> {
        if let Some(date) = &self.refreshed_at
            && chrono::DateTime::parse_from_rfc3339(date).is_err()
        {
            return Err(ProviderConfigError::Invalid(
                "discovered.refreshed_at doit être une date RFC 3339".to_owned(),
            ));
        }
        Ok(())
    }
}
