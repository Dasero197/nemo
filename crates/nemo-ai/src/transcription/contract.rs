//! Contrat neutre de transcription : requête, réponse, validation et trait d'adaptateur.
use super::*;

pub(super) const MAX_MODEL_ID_CHARS: usize = 256;

pub(super) const MAX_MIME_TYPE_CHARS: usize = 64;

/// Longueur maximale d'une étiquette BCP 47 (RFC 5646, section 4.4.1).
pub(super) const MAX_LANGUAGE_TAG_CHARS: usize = 35;

/// Audio à transcrire, transmis tel quel au fournisseur.
///
/// `Debug` n'affiche jamais le contenu audio, seulement sa taille.
#[derive(Clone, PartialEq, Eq)]
pub struct AudioPayload {
    pub bytes: Vec<u8>,
    /// Type MIME de l'audio (ex. `audio/ogg`).
    pub mime_type: String,
    /// Durée connue de l'appelant. Elle n'est pas envoyée au fournisseur ; elle
    /// sert uniquement au catalogue d'usage.
    pub duration_ms: Option<u64>,
}

impl std::fmt::Debug for AudioPayload {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AudioPayload")
            .field("bytes_len", &self.bytes.len())
            .field("mime_type", &self.mime_type)
            .field("duration_ms", &self.duration_ms)
            .finish()
    }
}

/// Requête de transcription sans secret ni paramètre de transport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioTranscriptionRequest {
    pub model: String,
    pub audio: AudioPayload,
    /// Langues attendues (BCP 47). Vide : détection automatique par le fournisseur.
    pub language_codes: Vec<String>,
    /// Termes à favoriser (noms propres, jargon du cours).
    pub vocabulary: Vec<String>,
    /// Demande les instants de début et de fin de chaque mot.
    pub word_timestamps: bool,
}

impl AudioTranscriptionRequest {
    /// Vérifie les bornes communes à tous les fournisseurs, avant tout appel.
    /// Les limites propres à un fournisseur sont contrôlées par son adaptateur.
    pub fn validate(&self) -> Result<(), LlmError> {
        if self.model.trim().is_empty()
            || self.model.chars().count() > MAX_MODEL_ID_CHARS
            || self.model.chars().any(char::is_control)
        {
            return Err(LlmError::InvalidRequest(
                "identifiant de modèle vide, trop long ou invalide".to_owned(),
            ));
        }
        if self.audio.bytes.is_empty() {
            return Err(LlmError::InvalidRequest("audio à transcrire vide".to_owned()));
        }
        if !valid_audio_mime_type(&self.audio.mime_type) {
            return Err(LlmError::InvalidRequest(
                "type MIME audio invalide : attendu `audio/<format>` (ex. audio/ogg)".to_owned(),
            ));
        }
        if let Some(code) = self.language_codes.iter().find(|code| !valid_language_tag(code)) {
            return Err(LlmError::InvalidRequest(format!(
                "code de langue `{}` invalide : attendu une étiquette BCP 47 (ex. fr, fr-FR)",
                code.escape_default()
            )));
        }
        if self
            .vocabulary
            .iter()
            .any(|term| term.trim().is_empty() || term.contains(char::is_control))
        {
            return Err(LlmError::InvalidRequest(
                "le vocabulaire contient un terme vide ou des caractères de contrôle".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Mot transcrit et sa position dans l'audio, en millisecondes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscribedWord {
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

/// Transcription renvoyée par un fournisseur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioTranscriptionResponse {
    /// Type de fournisseur (ex. `gemini`).
    pub provider_id: String,
    /// Profil local qui a répondu.
    pub provider_profile_id: String,
    pub model: String,
    pub text: String,
    /// Mots horodatés ; vide si `word_timestamps` n'était pas demandé.
    pub words: Vec<TranscribedWord>,
    /// Langue détectée (BCP 47), si le fournisseur la communique.
    pub detected_language: Option<String>,
    pub usage: Option<TokenUsage>,
}

/// Port synchrone des adaptateurs de transcription audio.
///
/// Comme pour [`crate::LlmProvider`], les implémentations réseau appliquent leurs
/// propres timeouts et plafonds, et ne divulguent ni secret ni corps d'erreur.
/// Un fournisseur sans transcription renvoie [`LlmError::Unsupported`].
pub trait AudioTranscriber: Send + Sync {
    /// Identifiant stable du type de fournisseur, par exemple `gemini`.
    fn id(&self) -> &'static str;

    /// Transcrit l'audio en une seule requête, sans retry ni quota.
    fn transcribe(
        &self,
        request: &AudioTranscriptionRequest,
    ) -> Result<AudioTranscriptionResponse, LlmError>;
}

/// Résultat d'une transcription exécutée par le moteur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiTranscriptionOutcome {
    /// Identifiant reporté sur chaque ligne d'usage de cette transcription.
    pub operation_id: String,
    pub response: AudioTranscriptionResponse,
    /// Tentatives HTTP envoyées, retries compris.
    pub attempts: u32,
    /// Temps total passé à attendre les limites locales.
    pub quota_wait_ms: u64,
}

pub(super) fn valid_audio_mime_type(value: &str) -> bool {
    value.len() <= MAX_MIME_TYPE_CHARS
        && value.strip_prefix("audio/").is_some_and(|subtype| {
            !subtype.is_empty()
                && subtype.bytes().all(|byte| {
                    byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || matches!(byte, b'.' | b'+' | b'-')
                })
        })
}

/// Contrôle syntaxique d'une étiquette BCP 47 : sous-étiquettes ASCII
/// alphanumériques de 1 à 8 caractères, la première alphabétique de 2 à 8.
pub(crate) fn valid_language_tag(value: &str) -> bool {
    if value.is_empty() || value.len() > MAX_LANGUAGE_TAG_CHARS {
        return false;
    }
    let mut subtags = value.split('-');
    let primary_valid = subtags.next().is_some_and(|primary| {
        (2..=8).contains(&primary.len()) && primary.bytes().all(|byte| byte.is_ascii_alphabetic())
    });
    primary_valid
        && subtags.all(|subtag| {
            (1..=8).contains(&subtag.len())
                && subtag.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
}
