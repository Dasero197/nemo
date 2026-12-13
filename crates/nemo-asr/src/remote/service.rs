//! Contrat du service de transcription distante et son implémentation `nemo-ai`.

use std::sync::{Arc, Mutex};

use nemo_ai::{AiCancellation, AiCapability, AiEngine, AiProfileSelection, TranscribedWord};
use nemo_core::{CoreResult, RemoteModelIdentity};
use serde::{Deserialize, Serialize};

use super::remote_error;

/// Demande de transcription d'un morceau d'audio.
pub struct RemotePieceRequest<'a> {
    /// Morceau au format WAV (PCM 16 bits, 16 kHz, mono).
    pub wav: Vec<u8>,
    pub duration_ms: u64,
    /// Langues attendues (codes ISO 639) ; vide pour la détection automatique.
    pub language_codes: &'a [String],
    /// Termes à favoriser (lexique du cours).
    pub vocabulary: &'a [String],
    pub cancellation: &'a AiCancellation,
}

/// Transcription d'un morceau : mots horodatés depuis le début du morceau.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemotePieceTranscript {
    pub text: String,
    pub words: Vec<TranscribedWord>,
    pub detected_language: Option<String>,
    /// Opération `nemo-ai` qui a produit le morceau (catalogue d'usage).
    pub operation_id: Option<String>,
}

/// Service de transcription distante utilisé par [`RemoteAsrEngine`](super::RemoteAsrEngine).
pub trait RemoteTranscriptionService: Send + Sync {
    /// Profil et modèle qui seront utilisés, sans appel réseau.
    fn identity(&self) -> CoreResult<RemoteModelIdentity>;

    /// Transcrit un morceau, avec horodatage par mot.
    fn transcribe_piece(
        &self,
        request: RemotePieceRequest<'_>,
    ) -> CoreResult<RemotePieceTranscript>;
}

/// Service réel : moteur `nemo-ai` chargé depuis la configuration utilisateur
/// à la première utilisation (quotas, retries, usage, identifiants).
pub struct NemoAiTranscriptionService {
    profile: Option<String>,
    engine: Mutex<Option<Arc<AiEngine>>>,
}

impl NemoAiTranscriptionService {
    #[must_use]
    pub fn new(profile: Option<String>) -> Self {
        Self { profile, engine: Mutex::new(None) }
    }

    fn engine(&self) -> CoreResult<Arc<AiEngine>> {
        let mut slot = self.engine.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(engine) = slot.as_ref() {
            return Ok(Arc::clone(engine));
        }
        let engine = Arc::new(
            AiEngine::load_user_default()
                .map_err(|error| remote_error("load_ai_engine", error.to_string()))?,
        );
        *slot = Some(Arc::clone(&engine));
        Ok(engine)
    }
}

impl RemoteTranscriptionService for NemoAiTranscriptionService {
    fn identity(&self) -> CoreResult<RemoteModelIdentity> {
        let engine = self.engine()?;
        let resolved = engine
            .resolve_profile(AiCapability::Transcription, self.profile.as_deref())
            .map_err(|error| remote_error("resolve_profile", error.to_string()))?;
        let profile = resolved.profile;
        if !profile.kind.supports_audio_transcription() {
            return Err(remote_error(
                "resolve_profile",
                format!(
                    "le profil `{}` utilise le protocole `{}`, qui ne propose pas de transcription audio dans Nemo",
                    profile.id,
                    profile.kind.as_str()
                ),
            ));
        }
        Ok(RemoteModelIdentity {
            profile_id: profile.id.clone(),
            provider_kind: profile.kind.as_str().to_owned(),
            model: profile.model.clone(),
        })
    }

    fn transcribe_piece(
        &self,
        request: RemotePieceRequest<'_>,
    ) -> CoreResult<RemotePieceTranscript> {
        let engine = self.engine()?;
        let selection = match &self.profile {
            Some(id) => AiProfileSelection::Named(id.clone()),
            None => AiProfileSelection::Default,
        };
        let outcome = engine
            .transcribe(nemo_ai::AiTranscriptionInput {
                profile: selection,
                audio: nemo_ai::AudioPayload {
                    bytes: request.wav,
                    mime_type: "audio/wav".to_owned(),
                    duration_ms: Some(request.duration_ms),
                },
                language_codes: request.language_codes.to_vec(),
                vocabulary: request.vocabulary.to_vec(),
                word_timestamps: true,
                cancellation: Some(request.cancellation),
            })
            .map_err(|error| remote_error("transcribe", error.to_string()))?;
        Ok(RemotePieceTranscript {
            text: outcome.response.text,
            words: outcome.response.words,
            detected_language: outcome.response.detected_language,
            operation_id: Some(outcome.operation_id),
        })
    }
}
