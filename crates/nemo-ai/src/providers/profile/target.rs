//! Cible d'un profil (type, adresse, modèle) et valeurs qui n'appartiennent qu'à elle.
//!
//! Capacités, limites, contrat, tarification, mode de sortie structurée et
//! valeurs rafraîchies décrivent un modèle précis derrière une adresse précise :
//! quand la cible change, elles ne valent plus. Les choix de l'utilisateur
//! (nouvelles tentatives, secours, délai, température, ratios, politique
//! d'exécution et quotas saisis à la main) restent.
use super::*;

/// Ce qu'un profil interroge : protocole, adresse effective et modèle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelTarget {
    pub kind: ProviderKind,
    pub base_url: String,
    pub model: String,
}

/// Valeur propre à une cible, remise à zéro quand la cible change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelBoundValue {
    Capabilities,
    ContextWindow,
    InputLimit,
    OutputLimit,
    ModelContract,
    RefreshedValues,
    RefreshedQuotas,
    Pricing,
    StructuredOutputMode,
}

impl ModelBoundValue {
    /// Libellé lisible, en français.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Capabilities => "capacités",
            Self::ContextWindow => "fenêtre de contexte",
            Self::InputLimit => "entrée maximale",
            Self::OutputLimit => "sortie maximale",
            Self::ModelContract => "contrat du modèle",
            Self::RefreshedValues => "valeurs rafraîchies",
            Self::RefreshedQuotas => "quotas rafraîchis",
            Self::Pricing => "tarification",
            Self::StructuredOutputMode => "mode de sortie structurée",
        }
    }
}

/// Ce qu'un changement de cible a remis à zéro dans un profil.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TargetChangeReport {
    pub profile: String,
    pub previous: ModelTarget,
    pub target: ModelTarget,
    /// Valeurs remises à zéro ; vide si aucune n'était renseignée.
    pub reset: Vec<ModelBoundValue>,
}

impl ProviderProfile {
    /// Cible actuelle du profil.
    #[must_use]
    pub fn model_target(&self) -> ModelTarget {
        ModelTarget {
            kind: self.kind,
            base_url: self.effective_base_url().to_owned(),
            model: self.model.clone(),
        }
    }

    /// Après un changement de type, d'adresse ou de modèle, remet à zéro les
    /// valeurs qui décrivaient l'ancienne cible. Rien ne change, et rien n'est
    /// rendu, si la cible est restée `previous`.
    pub fn reset_after_target_change(
        &mut self,
        previous: &ModelTarget,
    ) -> Option<TargetChangeReport> {
        let target = self.model_target();
        if target == *previous {
            return None;
        }
        let mut reset = Vec::new();
        let mut clear = |changed: bool, value: ModelBoundValue| {
            if changed {
                reset.push(value);
            }
        };
        let capabilities = crate::capability::default_capabilities();
        clear(self.capabilities != capabilities, ModelBoundValue::Capabilities);
        self.capabilities = capabilities;
        clear(self.max_context_tokens.take().is_some(), ModelBoundValue::ContextWindow);
        self.large_context_confirmed = None;
        clear(self.max_input_tokens.take().is_some(), ModelBoundValue::InputLimit);
        clear(self.max_supported_output_tokens.take().is_some(), ModelBoundValue::OutputLimit);
        self.legacy_max_output_tokens = None;
        let contract = ProviderModelContract::default();
        clear(self.model_contract != contract, ModelBoundValue::ModelContract);
        self.model_contract = contract;
        clear(self.forget_refreshed_quotas(), ModelBoundValue::RefreshedQuotas);
        clear(!self.discovered.is_empty(), ModelBoundValue::RefreshedValues);
        self.discovered = ProviderDiscoveredValues::default();
        clear(self.pricing.take().is_some(), ModelBoundValue::Pricing);
        clear(
            self.structured_output_mode != ProviderStructuredOutputMode::ProtocolDefault,
            ModelBoundValue::StructuredOutputMode,
        );
        self.structured_output_mode = ProviderStructuredOutputMode::ProtocolDefault;
        Some(TargetChangeReport {
            profile: self.id.clone(),
            previous: previous.clone(),
            target,
            reset,
        })
    }

    /// Les quotas qu'un rafraîchissement a écrits et que personne n'a changés
    /// depuis reviennent aux valeurs par défaut ; ceux saisis à la main restent.
    fn forget_refreshed_quotas(&mut self) -> bool {
        let defaults = ProviderRuntimeConfig::default();
        let recorded = &self.discovered;
        let runtime = &mut self.runtime;
        let mut changed = false;
        if recorded.max_requests_per_minute.is_some()
            && runtime.max_requests_per_minute == recorded.max_requests_per_minute
        {
            changed |= runtime.max_requests_per_minute != defaults.max_requests_per_minute;
            runtime.max_requests_per_minute = defaults.max_requests_per_minute;
        }
        if recorded.max_tokens_per_minute.is_some()
            && runtime.max_tokens_per_minute == recorded.max_tokens_per_minute
        {
            changed |= runtime.max_tokens_per_minute != defaults.max_tokens_per_minute;
            runtime.max_tokens_per_minute = defaults.max_tokens_per_minute;
        }
        if recorded.max_requests_per_day.is_some()
            && runtime.max_requests_per_day == recorded.max_requests_per_day
        {
            changed |= runtime.max_requests_per_day != defaults.max_requests_per_day;
            runtime.max_requests_per_day = defaults.max_requests_per_day;
        }
        changed
    }
}
