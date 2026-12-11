//! Fondations déterministes du Digest : niveau de détail et segmentation
//! sémantique des extraits. La planification et l'exécution appartiennent au
//! moteur `nemo-ai` (voir `service::digest_strategy`).

pub(crate) mod segmentation;

use serde::{Deserialize, Serialize};

/// Niveau pédagogique demandé au générateur ; la couverture reste bornée par les sources.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestDetailLevel {
    Concise,
    Standard,
    #[default]
    Detailed,
}

impl DigestDetailLevel {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Concise => "concise",
            Self::Standard => "standard",
            Self::Detailed => "detailed",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "concise" => Some(Self::Concise),
            "standard" => Some(Self::Standard),
            "detailed" => Some(Self::Detailed),
            _ => None,
        }
    }
}

/// Version du prompt Reduce Digest (fragments consolidés).
pub const DIGEST_REDUCE_PROMPT_VERSION: &str = "digest-reduce-fragment-v4";
#[cfg(test)]
pub(crate) use segmentation::split_semantic_text_by_chars;
