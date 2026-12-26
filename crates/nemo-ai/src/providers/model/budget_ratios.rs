//! Ratios de budget de tokens d'un profil et budgets calculés.
use super::*;

/// Ratios génériques de calcul des budgets de tokens propres à un profil fournisseur.
///
/// Les valeurs par défaut proviennent d'un fichier de configuration embarqué ;
/// elles sont sérialisées dans chaque profil puis peuvent être modifiées par CLI.
/// Aucune capacité de modèle ni budget absolu n'est défini ici.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProviderTokenBudgetRatios {
    /// Fraction du contexte réservée aux instructions, schémas et métadonnées.
    pub context_overhead_divisor: u32,
    /// Seuil de bascule one-shot : contexte divisé par ce ratio.
    pub single_shot_input_context_divisor: u32,
    /// Fraction de la capacité de sortie réservée au résultat one-shot.
    pub single_shot_output_capacity_divisor: u32,
    /// Estimation de la sortie attendue : contenu d'entrée divisé par ce ratio.
    pub single_shot_output_compression_divisor: u32,
    /// Fraction du contexte allouée au contenu d'une unité Map.
    pub map_input_context_divisor: u32,
    /// Fraction de la capacité de sortie allouée à une réponse Map.
    pub map_output_capacity_divisor: u32,
    /// Fraction du contexte allouée à l'entrée d'un groupe Reduce.
    pub reduce_input_context_divisor: u32,
    /// Fraction de la capacité de sortie allouée à une réponse Reduce initiale.
    pub reduce_output_capacity_divisor: u32,
    /// Multiplie le fan-in Reduce théorique (profondeur Map rapportée à la profondeur
    /// Reduce) avant application de `reduce_fan_in_divisor`.
    pub reduce_fan_in_multiplier: u32,
    /// Diviseur du fan-in théorique pour limiter dynamiquement la taille des groupes Reduce.
    pub reduce_fan_in_divisor: u32,
    /// Numérateur du ratio tokens estimés par octet UTF-8.
    pub tokens_per_byte_numerator: u32,
    /// Dénominateur du ratio tokens estimés par octet UTF-8.
    pub tokens_per_byte_denominator: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderTokenBudgetRatiosOverrides {
    #[serde(default)]
    context_overhead_divisor: Option<u32>,
    #[serde(default)]
    single_shot_input_context_divisor: Option<u32>,
    #[serde(default)]
    single_shot_output_capacity_divisor: Option<u32>,
    #[serde(default)]
    single_shot_output_compression_divisor: Option<u32>,
    #[serde(default)]
    map_input_context_divisor: Option<u32>,
    #[serde(default)]
    map_output_capacity_divisor: Option<u32>,
    #[serde(default)]
    reduce_input_context_divisor: Option<u32>,
    #[serde(default)]
    reduce_output_capacity_divisor: Option<u32>,
    #[serde(default, alias = "reduce_output_group_balance_divisor")]
    reduce_fan_in_multiplier: Option<u32>,
    #[serde(default)]
    reduce_fan_in_divisor: Option<u32>,
    #[serde(default)]
    tokens_per_byte_numerator: Option<u32>,
    #[serde(default)]
    tokens_per_byte_denominator: Option<u32>,
}

impl Default for ProviderTokenBudgetRatios {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().ai.token_budget;
        Self {
            context_overhead_divisor: defaults.context_overhead_divisor,
            single_shot_input_context_divisor: defaults.single_shot_input_context_divisor,
            single_shot_output_capacity_divisor: defaults.single_shot_output_capacity_divisor,
            single_shot_output_compression_divisor: defaults.single_shot_output_compression_divisor,
            map_input_context_divisor: defaults.map_input_context_divisor,
            map_output_capacity_divisor: defaults.map_output_capacity_divisor,
            reduce_input_context_divisor: defaults.reduce_input_context_divisor,
            reduce_output_capacity_divisor: defaults.reduce_output_capacity_divisor,
            reduce_fan_in_multiplier: defaults.reduce_fan_in_multiplier,
            reduce_fan_in_divisor: defaults.reduce_fan_in_divisor,
            tokens_per_byte_numerator: defaults.tokens_per_byte_numerator,
            tokens_per_byte_denominator: defaults.tokens_per_byte_denominator,
        }
    }
}

impl<'de> Deserialize<'de> for ProviderTokenBudgetRatios {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let overrides = ProviderTokenBudgetRatiosOverrides::deserialize(deserializer)?;
        let mut ratios = Self::default();
        if let Some(value) = overrides.context_overhead_divisor {
            ratios.context_overhead_divisor = value;
        }
        if let Some(value) = overrides.single_shot_input_context_divisor {
            ratios.single_shot_input_context_divisor = value;
        }
        if let Some(value) = overrides.single_shot_output_capacity_divisor {
            ratios.single_shot_output_capacity_divisor = value;
        }
        if let Some(value) = overrides.single_shot_output_compression_divisor {
            ratios.single_shot_output_compression_divisor = value;
        }
        if let Some(value) = overrides.map_input_context_divisor {
            ratios.map_input_context_divisor = value;
        }
        if let Some(value) = overrides.map_output_capacity_divisor {
            ratios.map_output_capacity_divisor = value;
        }
        if let Some(value) = overrides.reduce_input_context_divisor {
            ratios.reduce_input_context_divisor = value;
        }
        if let Some(value) = overrides.reduce_output_capacity_divisor {
            ratios.reduce_output_capacity_divisor = value;
        }
        if let Some(value) = overrides.reduce_fan_in_multiplier {
            ratios.reduce_fan_in_multiplier = value;
        }
        if let Some(value) = overrides.reduce_fan_in_divisor {
            ratios.reduce_fan_in_divisor = value;
        }
        if let Some(value) = overrides.tokens_per_byte_numerator {
            ratios.tokens_per_byte_numerator = value;
        }
        if let Some(value) = overrides.tokens_per_byte_denominator {
            ratios.tokens_per_byte_denominator = value;
        }
        Ok(ratios)
    }
}

impl ProviderTokenBudgetRatios {
    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        for (field, value) in [
            ("context_overhead_divisor", self.context_overhead_divisor),
            ("single_shot_input_context_divisor", self.single_shot_input_context_divisor),
            ("single_shot_output_capacity_divisor", self.single_shot_output_capacity_divisor),
            ("single_shot_output_compression_divisor", self.single_shot_output_compression_divisor),
            ("map_input_context_divisor", self.map_input_context_divisor),
            ("map_output_capacity_divisor", self.map_output_capacity_divisor),
            ("reduce_input_context_divisor", self.reduce_input_context_divisor),
            ("reduce_output_capacity_divisor", self.reduce_output_capacity_divisor),
            ("reduce_fan_in_multiplier", self.reduce_fan_in_multiplier),
            ("reduce_fan_in_divisor", self.reduce_fan_in_divisor),
            ("tokens_per_byte_numerator", self.tokens_per_byte_numerator),
            ("tokens_per_byte_denominator", self.tokens_per_byte_denominator),
        ] {
            if value == 0 {
                return Err(ProviderConfigError::Invalid(format!(
                    "--{} (token_budget_ratios.{field}) doit être strictement positif, reçu 0",
                    field.replace('_', "-")
                )));
            }
        }
        Ok(())
    }

    /// Identifiant immuable de l'estimateur, incluant son ratio exact.
    #[must_use]
    pub fn token_estimator_id(&self) -> String {
        format!(
            "utf8_ratio_v1:{}:{}",
            self.tokens_per_byte_numerator, self.tokens_per_byte_denominator
        )
    }

    /// Estimation déterministe partagée par les modes one-shot, Map et Reduce.
    /// Ce ratio est une approximation déclarée par le profil, pas un tokenizer BPE.
    pub fn estimate_tokens_for_bytes(&self, bytes: usize) -> Result<u64, ProviderConfigError> {
        self.validate()?;
        let scaled = u64::try_from(bytes)
            .unwrap_or(u64::MAX)
            .saturating_mul(u64::from(self.tokens_per_byte_numerator));
        Ok(scaled.saturating_add(u64::from(self.tokens_per_byte_denominator) - 1)
            / u64::from(self.tokens_per_byte_denominator))
    }
}

/// Budgets dérivés exclusivement des capacités, garde-fous d'utilisation et ratios du profil actif.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderTokenBudgets {
    pub single_shot_input_tokens: u32,
    pub single_shot_output_tokens: u32,
    pub single_shot_output_retry_cap: u32,
    pub map_input_tokens: u32,
    pub map_output_tokens: u32,
    pub reduce_input_tokens: u32,
    pub reduce_output_tokens: u32,
    pub max_supported_output_tokens: u32,
    pub map_output_retry_cap: u32,
    pub reduce_output_retry_cap: u32,
    /// Fan-in initial théorique Reduce, toujours supérieur ou égal à deux.
    pub reduce_max_children: u32,
    pub output_escalation_multiplier: u32,
}

pub(crate) fn percent_of(value: u32, percent: u8) -> u32 {
    (u64::from(value) * u64::from(percent) / 100) as u32
}
