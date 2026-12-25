//! Chargement unique des valeurs par défaut livrées avec Nemo.
//!
//! Le fichier `config/defaults.json` est la source de vérité versionnée. Il est
//! installé à côté du binaire dans le répertoire de données Nemo ; en mode
//! développement, ou si le fichier installé est absent, sa copie embarquée est
//! utilisée. La structure validée est conservée dans un `OnceLock` pour toute
//! la durée du processus.
#![forbid(unsafe_code)]

mod keys;
mod leftovers;
mod legacy;
mod load;
mod model;
mod paths;
#[cfg(test)]
mod schema_tests;
#[cfg(test)]
mod tests;
mod toml_error;
mod user_defaults;
mod user_defaults_file;
mod validate;

pub use keys::{
    ASR_MODELS, AUDIO_DEEP_FILTER_ATTENUATION_KEY, AUDIO_DEEP_FILTER_POST_FILTER_KEY,
    AUDIO_PROFILE_KEY, AUDIO_PROFILES, AUDIO_RNNOISE_MIX_PERCENT_KEY, AUDIO_RNNOISE_MODEL_KEY,
    AUDIO_VOICE_ENHANCEMENT_KEY, DIGEST_COMPACTIONS, KEY_SPECS, KeyOwner, KeySpec,
    MAX_WORD_LIST_WORD_CHARS, MAX_WORD_LIST_WORDS, NOTIFICATION_EVENTS, RNNOISE_MODELS,
    TRANSCRIPT_HESITATIONS_KEY, VOICE_ENHANCEMENT_METHODS, ValueRule, key_spec, list_items,
    normalize_decimal, parse_decimal, parse_word_list,
};
pub use leftovers::{
    StoreWorkdirInventory, sweep_user_leftovers, swept_user_leftovers, user_leftover_inventory,
    user_store_workdirs_inventory,
};
pub use legacy::RetiredAudioProfile;
pub use load::{defaults, initialize, load_from_path, load_user_default_overrides};
pub use model::{
    AiDefaults, AppDefaults, AudioDefaults, AudioNormalizationDefaults, CliDefaults, DefaultsError,
    DefaultsFile, DiscoveryDefaults, DocumentExtractionDefaults, OllamaDefaults, PdfColorDefaults,
    PdfDefaults, PdfElementDefaults, PdfPageDefaults, PdfThemeDefaults, PdfTypographyDefaults,
    ProcessingDefaults, ProviderBaseUrlsDefaults, ProviderGenerationDefaults,
    ProviderModelContractDefaults, ProviderOutputEstimationDefaults, ProviderPages,
    ProviderPagesDefaults, ProviderRequestAccountingDefaults, ProviderRuntimeDefaults,
    ProviderTokenBudgetDefaults, ProviderTokenizerDefaults, QuizDefaults, RegistryDefaults,
    RetryDefaults, TranscriptionDefaults, WebQuizDefaults,
};
pub use paths::{
    user_cache_directory, user_config_directory, user_data_directory, user_home_directory,
    user_resources_directory, user_work_directory,
};
pub use toml_error::{TomlIssue, describe_toml_error};
pub use user_defaults::{DefaultsRegistry, MAX_QUESTION_GENERATION_COUNT, UserDefaultsError};
pub use user_defaults_file::{
    MAX_USER_DEFAULTS_BYTES, UserDefaultsFileError, check_user_defaults_syntax, load_user_defaults,
    read_user_defaults,
};
