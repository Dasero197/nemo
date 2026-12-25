//! Contrat d'un modèle : comptage des requêtes, fenêtres et estimation de sortie.
use super::*;

/// Overheads de requête non textuels et politique de comptage multimodal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderRequestAccounting {
    pub fixed_overhead_tokens: u32,
    pub per_message_overhead_tokens: u32,
    pub per_tool_overhead_tokens: u32,
}

impl Default for ProviderRequestAccounting {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().ai.request_accounting;
        Self {
            fixed_overhead_tokens: defaults.fixed_overhead_tokens,
            per_message_overhead_tokens: defaults.per_message_overhead_tokens,
            per_tool_overhead_tokens: defaults.per_tool_overhead_tokens,
        }
    }
}

/// Contrat de calcul et de comptage du modèle, stocké dans chaque profil.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderModelContract {
    pub schema_version: u32,
    pub context_accounting: ProviderContextAccounting,
    /// Pourcentage maximal de la capacité d'entrée utilisable par le planificateur.
    pub context_utilization_percent: u8,
    /// Pourcentage maximal de la capacité de sortie utilisable par le planificateur.
    pub output_utilization_percent: u8,
    /// Incertitude maximale acceptée pour les estimations non exactes.
    pub max_estimation_error_percent: u8,
    /// Réserve fixe non allouable dans la fenêtre partagée ou l'entrée.
    pub context_safety_reserve_tokens: u32,
    /// Réserve fixe non allouable dans la capacité de sortie.
    pub output_safety_reserve_tokens: u32,
    pub tokenizer: ProviderTokenizerConfig,
    pub request_accounting: ProviderRequestAccounting,
    pub output_estimation: ProviderOutputEstimation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderOutputEstimation {
    pub single_shot_output_percent: u8,
    pub map_output_percent: u8,
    pub reduce_output_percent: u8,
    pub expected_output_percent_of_input: u8,
    pub output_escalation_multiplier: u32,
    pub reduce_group_shrink_percent: u8,
}

impl Default for ProviderOutputEstimation {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().ai.output_estimation;
        Self {
            single_shot_output_percent: defaults.single_shot_output_percent,
            map_output_percent: defaults.map_output_percent,
            reduce_output_percent: defaults.reduce_output_percent,
            expected_output_percent_of_input: defaults.expected_output_percent_of_input,
            output_escalation_multiplier: defaults.output_escalation_multiplier,
            reduce_group_shrink_percent: defaults.reduce_group_shrink_percent,
        }
    }
}

impl Default for ProviderModelContract {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().ai.model_contract;
        Self {
            schema_version: defaults.schema_version,
            context_accounting: parse_default_enum(
                &defaults.context_accounting,
                "ai.model_contract.context_accounting",
                ProviderContextAccounting::SharedWindow,
            ),
            context_utilization_percent: defaults.context_utilization_percent,
            output_utilization_percent: defaults.output_utilization_percent,
            max_estimation_error_percent: defaults.max_estimation_error_percent,
            context_safety_reserve_tokens: defaults.context_safety_reserve_tokens,
            output_safety_reserve_tokens: defaults.output_safety_reserve_tokens,
            tokenizer: ProviderTokenizerConfig::default(),
            request_accounting: ProviderRequestAccounting::default(),
            output_estimation: ProviderOutputEstimation::default(),
        }
    }
}

impl ProviderModelContract {
    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        if self.schema_version != 1 {
            return Err(ProviderConfigError::Invalid(format!(
                "version du contrat de modèle {} non prise en charge",
                self.schema_version
            )));
        }
        for (option, field, value, minimum) in [
            (
                "--context-utilization-percent",
                "context_utilization_percent",
                self.context_utilization_percent,
                1,
            ),
            (
                "--output-utilization-percent",
                "output_utilization_percent",
                self.output_utilization_percent,
                1,
            ),
            (
                "--max-estimation-error-percent",
                "max_estimation_error_percent",
                self.max_estimation_error_percent,
                0,
            ),
        ] {
            if !(minimum..=100).contains(&value) {
                return Err(ProviderConfigError::Invalid(format!(
                    "{option} (model_contract.{field}) doit être compris entre {minimum} et 100, reçu {value}"
                )));
            }
        }
        self.tokenizer.validate()?;
        let estimation = &self.output_estimation;
        for (field, value) in [
            ("single_shot_output_percent", estimation.single_shot_output_percent),
            ("map_output_percent", estimation.map_output_percent),
            ("reduce_output_percent", estimation.reduce_output_percent),
            ("expected_output_percent_of_input", estimation.expected_output_percent_of_input),
            ("reduce_group_shrink_percent", estimation.reduce_group_shrink_percent),
        ] {
            if value > 100 {
                return Err(ProviderConfigError::Invalid(format!(
                    "model_contract.output_estimation.{field} doit être compris entre 0 et 100, reçu {value}"
                )));
            }
        }
        if estimation.output_escalation_multiplier <= 1 {
            return Err(ProviderConfigError::Invalid(format!(
                "--output-escalation-multiplier (model_contract.output_estimation.output_escalation_multiplier) doit être supérieur à 1, reçu {}",
                estimation.output_escalation_multiplier
            )));
        }
        if (self.tokenizer.backend == ProviderTokenizerBackend::ProviderEstimate
            || self.tokenizer.allow_estimator_fallback)
            && self.tokenizer.uncertainty_percent > self.max_estimation_error_percent
        {
            return Err(ProviderConfigError::Invalid(format!(
                "--uncertainty-percent (tokenizer.uncertainty_percent) ne peut pas dépasser --max-estimation-error-percent (model_contract.max_estimation_error_percent) : reçu {} % et {} %",
                self.tokenizer.uncertainty_percent, self.max_estimation_error_percent
            )));
        }
        Ok(())
    }
}
