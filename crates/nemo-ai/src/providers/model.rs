//! Contrats de capacité, de comptage et de budget des modèles LLM.

use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::ProviderConfigError;

mod budget_ratios;
mod model_contract;
mod runtime_config;
mod tokenizer_config;

pub(crate) use budget_ratios::percent_of;
pub use budget_ratios::{ProviderTokenBudgetRatios, ProviderTokenBudgets};
pub use model_contract::{
    ProviderModelContract, ProviderOutputEstimation, ProviderRequestAccounting,
};
pub use runtime_config::ProviderRuntimeConfig;
pub use tokenizer_config::{
    ProviderContextAccounting, ProviderTokenCountingScope, ProviderTokenizerBackend,
    ProviderTokenizerConfig,
};

/// Lit une valeur énumérée des defaults Nemo. `nemo-config` valide déjà ces
/// chaînes au chargement et un test garantit que chacune se lit ici ; le repli
/// documenté n'est donc qu'une défense en profondeur, signalée en erreur.
fn parse_default_enum<T>(value: &str, key: &str, fallback: T) -> T
where
    T: FromStr,
    T::Err: std::fmt::Display,
{
    match value.parse() {
        Ok(parsed) => parsed,
        Err(error) => {
            tracing::error!(key, %error, "valeur par défaut invalide ; repli sur la valeur intégrée");
            fallback
        }
    }
}
