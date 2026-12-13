//! Transcription audio distante : contrat neutre et exécution gérée par le moteur.
//!
//! Le contrat ne connaît aucun fournisseur : un adaptateur implémente
//! [`AudioTranscriber`] et traduit la requête dans son protocole. Le moteur
//! ([`crate::AiExecutionEngine::transcribe`]) applique ensuite les mêmes règles
//! que pour la génération structurée : quotas, concurrence et cooldowns partagés,
//! retries des seules erreurs transitoires, annulation coopérative et usage par
//! tentative HTTP.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::{
    AiCallObserver, AiCancellation, AiCapability, AiError, AiExecutionEngine, AiUsageEvent,
    AiUsageRecordKind, LlmError, ProviderProfile, TokenUsage,
    runtime::{CooldownMode, RuntimePermit},
};

mod contract;
mod execution;

pub(crate) use contract::valid_language_tag;
pub use contract::{
    AiTranscriptionOutcome, AudioPayload, AudioTranscriber, AudioTranscriptionRequest,
    AudioTranscriptionResponse, TranscribedWord,
};

/// Type d'opération inscrit dans le catalogue d'usage pour chaque tentative.
pub const AUDIO_TRANSCRIPTION_OPERATION_TYPE: &str = "audio_transcription";

#[cfg(test)]
mod tests;
