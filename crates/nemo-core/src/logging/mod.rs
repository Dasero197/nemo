//! Sous-système de journalisation, corrélation et masquage des secrets.
//!
//! Ce module garantit que :
//! - Toutes les opérations longues et les appels IA disposent de traces structurées et de spans de corrélation.
//! - Les secrets (clés d'API, tokens Bearer, identifiants) ne sont jamais divulgués dans les logs.

mod mask;

pub use mask::{Redacted, mask_credential, redact_secrets};

/// Identifiant de corrélation pour l'instrumentation des flux métier.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CorrelationContext {
    pub correlation_id: String,
    pub operation: String,
    pub target: Option<String>,
}

impl CorrelationContext {
    pub fn new(operation: impl Into<String>) -> Self {
        Self {
            correlation_id: uuid::Uuid::now_v7().to_string(),
            operation: operation.into(),
            target: None,
        }
    }

    pub fn with_target(mut self, target: impl Into<String>) -> Self {
        self.target = Some(target.into());
        self
    }
}
