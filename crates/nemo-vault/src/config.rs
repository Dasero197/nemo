use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Configuration non secrète versionnée du vault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultConfig {
    pub schema_version: u32,
    pub vault_id: String,
    pub timezone: String,
    pub initialized_at: DateTime<Utc>,
}
impl VaultConfig {
    /// Version courante du contrat de configuration.
    pub const CURRENT_SCHEMA_VERSION: u32 = 1;
}
