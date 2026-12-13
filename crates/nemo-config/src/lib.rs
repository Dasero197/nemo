//! Chargement unique des valeurs par défaut livrées avec Nemo.
//!
//! Le fichier `config/defaults.json` est la source de vérité versionnée. Il est
//! installé à côté du binaire dans le répertoire de données Nemo ; en mode
//! développement, ou si le fichier installé est absent, sa copie embarquée est
//! utilisée. La structure validée est conservée dans un `OnceLock` pour toute
//! la durée du processus.
#![forbid(unsafe_code)]

mod legacy;
mod load;
mod model;
mod paths;
#[cfg(test)]
mod tests;
mod user_defaults;
mod validate;

pub use load::{defaults, initialize, load_from_path, load_user_default_overrides};
pub use model::{
    AiDefaults, AppDefaults, AudioDefaults, AudioNormalizationDefaults, CliDefaults, DefaultsError,
    DefaultsFile, DocumentExtractionDefaults, LlmDefaults, PdfColorDefaults, PdfDefaults,
    PdfElementDefaults, PdfPageDefaults, PdfThemeDefaults, PdfTypographyDefaults,
    ProcessingDefaults, ProviderBaseUrlsDefaults, ProviderDigestBudgetDefaults,
    ProviderGenerationDefaults, ProviderModelContractDefaults, ProviderOutputEstimationDefaults,
    ProviderRequestAccountingDefaults, ProviderRuntimeDefaults, ProviderTokenBudgetDefaults,
    ProviderTokenizerDefaults, QuizDefaults, RetryDefaults, TranscriptionDefaults, WebQuizDefaults,
};
pub use paths::{
    user_cache_directory, user_config_directory, user_data_directory, user_resources_directory,
};
pub use user_defaults::{
    DefaultSource, DefaultsRegistry, MAX_QUESTION_GENERATION_COUNT, ResolvedDefault,
    UserDefaultsError,
};
