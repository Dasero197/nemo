use clap::{Args, Subcommand, ValueEnum};
use nemo_core::AudioEnhancementPreset;
use std::path::PathBuf;

fn parse_audio_noise_sample_seconds(value: &str) -> Result<u64, String> {
    let seconds = value
        .parse::<u64>()
        .map_err(|_| "la durée du préambule doit être un nombre entier de secondes".to_owned())?;
    if !matches!(seconds, 5 | 10 | 15 | 20) {
        return Err("la durée du préambule doit être 5, 10, 15 ou 20 secondes".to_owned());
    }
    Ok(seconds)
}

/// Moteur ASR demandé pour une seule commande.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum AsrEngineArg {
    // Moteur local préféré (`nemo config asr local set-engine`).
    Local,
    // Moteur distant : profil par défaut de la capacité `transcription`.
    Remote,
    #[value(name = "faster-whisper")]
    FasterWhisper,
    #[value(name = "whisper.cpp")]
    WhisperCpp,
}

impl From<AsrEngineArg> for nemo_core::AsrEngineRequest {
    fn from(value: AsrEngineArg) -> Self {
        match value {
            AsrEngineArg::Local => Self::Local,
            AsrEngineArg::Remote => Self::Remote,
            AsrEngineArg::FasterWhisper => Self::Engine(nemo_core::AsrEngineId::FasterWhisper),
            AsrEngineArg::WhisperCpp => Self::Engine(nemo_core::AsrEngineId::WhisperCpp),
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum AudioEnhancementArg {
    #[value(name = "minimal", alias = "passthrough")]
    Minimal,
    Speech,
    #[value(name = "lecture-room", alias = "lecture_room", alias = "broadcast")]
    LectureRoom,
}

impl From<AudioEnhancementArg> for AudioEnhancementPreset {
    fn from(value: AudioEnhancementArg) -> Self {
        match value {
            AudioEnhancementArg::Minimal => Self::Minimal,
            AudioEnhancementArg::Speech => Self::Speech,
            AudioEnhancementArg::LectureRoom => Self::LectureRoom,
        }
    }
}

/// Débruiteur vocal neuronal : ressources à installer dans `nemo deps`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum VoiceEnhancementArg {
    /// RNNoise, par le filtre arnndn de FFmpeg.
    Rnnoise,
    /// DeepFilterNet3, par l'exécutable deep-filter.
    DeepFilter,
}

impl From<VoiceEnhancementArg> for nemo_core::VoiceEnhancementMethod {
    fn from(value: VoiceEnhancementArg) -> Self {
        match value {
            VoiceEnhancementArg::Rnnoise => Self::Rnnoise,
            VoiceEnhancementArg::DeepFilter => Self::DeepFilter,
        }
    }
}

/// Débruitage vocal d'une normalisation : `none` l'écarte, même s'il est
/// configuré par défaut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum VoiceEnhancementChoice {
    /// Aucun débruiteur neuronal : réduction de bruit du profil audio.
    None,
    /// RNNoise, par le filtre arnndn de FFmpeg.
    Rnnoise,
    /// DeepFilterNet3, par l'exécutable deep-filter.
    DeepFilter,
}

impl From<VoiceEnhancementChoice> for Option<nemo_core::VoiceEnhancementMethod> {
    fn from(value: VoiceEnhancementChoice) -> Self {
        match value {
            VoiceEnhancementChoice::None => None,
            VoiceEnhancementChoice::Rnnoise => Some(nemo_core::VoiceEnhancementMethod::Rnnoise),
            VoiceEnhancementChoice::DeepFilter => {
                Some(nemo_core::VoiceEnhancementMethod::DeepFilter)
            }
        }
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum AudioCommand {
    /// Liste les périphériques d'entrée audio locaux.
    Devices,
    /// Liste les ressources audio persistées.
    List {
        /// Limite aux ressources liées à cette séance ; combinable avec --course et --year, qui doivent la contenir
        #[arg(long)]
        session: Option<String>,
        /// Limite aux ressources de ce cours ; combinable avec --year, qui doit le contenir
        #[arg(long)]
        course: Option<String>,
        /// Limite aux ressources des cours de cette année
        #[arg(long)]
        year: Option<String>,
    },
    /// Affiche les métadonnées et l'état de traitement d'une ressource audio.
    Show {
        /// Identifiant complet ou court exact de la ressource audio
        audio_id: String,
        /// Exige que la ressource soit liée à cette séance ; combinable avec --course et --year, qui doivent la contenir
        #[arg(long)]
        session: Option<String>,
        /// Exige que la ressource appartienne à ce cours ; combinable avec --year, qui doit le contenir
        #[arg(long)]
        course: Option<String>,
        /// Exige que la ressource appartienne à un cours de cette année
        #[arg(long)]
        year: Option<String>,
    },
    /// Inspecte les flux et métadonnées audio d'une ou plusieurs ressources importées.
    Inspect {
        /// Ressources audio : nom de fichier original, identifiant complet ou court (préfixe material: accepté).
        #[arg(value_name = "RESOURCE", required = true, num_args = 1..)]
        references: Vec<String>,
    },
    /// Ouvre l'original ou la dernière dérivation normalisée dans l'application système.
    Play {
        /// Ressource audio : nom de fichier original, identifiant complet ou court (préfixe material: accepté)
        reference: String,
        /// Ouvre la dernière dérivation WAV normalisée au lieu du fichier original.
        #[arg(long)]
        normalized: bool,
    },
    /// Prépare une dérivation WAV PCM 16 kHz mono pour l'ASR (une ou plusieurs ressources) sans modifier l'original.
    Normalize {
        /// Ressources audio : nom de fichier original, identifiant complet ou court (préfixe material: accepté).
        #[arg(value_name = "RESOURCE", required = true, num_args = 1..)]
        references: Vec<String>,
        /// Chaîne déterministe appliquée avant la conversion mono 16 kHz ;
        /// à défaut, profil de `nemo config audio`.
        #[arg(long, value_enum)]
        enhance: Option<AudioEnhancementArg>,
        /// Ouvre la dérivation produite avec l'application système.
        #[arg(long)]
        open: bool,
        /// Remplace la durée de préambule de bruit associée à la ressource (5, 10, 15 ou 20 secondes).
        #[arg(long, value_name = "SECONDS", value_parser = parse_audio_noise_sample_seconds)]
        noise_sample_seconds: Option<u64>,
        /// Débruitage vocal neuronal, à la place de la réduction de bruit du profil :
        /// none, rnnoise ou deep-filter ; à défaut, celui de `nemo config audio`.
        #[arg(long, value_enum, value_name = "METHOD")]
        voice_enhancement: Option<VoiceEnhancementChoice>,
    },
}

#[derive(Debug, Args)]
pub(crate) struct TranscribeArgs {
    /// Ressources audio importées ; plusieurs références sont transcrites l'une après l'autre.
    #[arg(value_name = "RESOURCE", required = true, num_args = 1..)]
    pub(crate) references: Vec<String>,
    /// Autorise ponctuellement l'envoi au moteur distant d'un original confidentiel.
    #[arg(long)]
    pub(crate) allow_sensitive_remote: bool,
    /// Moteur ASR pour cette commande seulement, sans changer la configuration :
    /// local (moteur local préféré), remote, faster-whisper ou whisper.cpp.
    #[arg(long, value_enum, value_name = "ENGINE")]
    pub(crate) engine: Option<AsrEngineArg>,
    /// ID logique d'un modèle du catalogue pour cette exécution ; à défaut, modèle configuré.
    #[arg(long, value_name = "MODEL_ID")]
    pub(crate) model: Option<String>,
    /// Override ponctuel des threads CPU (1 à 64), non persistant ; sinon valeur du profil technique.
    #[arg(long)]
    pub(crate) threads: Option<usize>,
    /// Langue prioritaire de cette exécution ; remplace celle du cours.
    #[arg(long)]
    pub(crate) language: Option<String>,
    /// Contexte additionnel du prompt Whisper (400 caractères max après
    /// composition). Avec le set `standard`, faster-whisper ne l'applique
    /// qu'aux 30 premières secondes de parole et whisper.cpp ne le reçoit pas ;
    /// le résultat indique ce qu'il en a été.
    #[arg(long)]
    pub(crate) prompt: Option<String>,
    /// Fichier UTF-8 contenant un terme du lexique par ligne.
    #[arg(long)]
    pub(crate) lexicon: Option<PathBuf>,
    /// Profil audio préparé avant l'ASR ; à défaut, profil de `nemo config audio`.
    #[arg(long, value_enum)]
    pub(crate) enhance: Option<AudioEnhancementArg>,
    /// Remplace le préambule de bruit associé à la ressource (5, 10, 15 ou 20 secondes).
    #[arg(long, value_name = "SECONDS", value_parser = parse_audio_noise_sample_seconds)]
    pub(crate) noise_sample_seconds: Option<u64>,
    /// Débruitage vocal neuronal, à la place de la réduction de bruit du profil :
    /// none, rnnoise ou deep-filter ; à défaut, celui de `nemo config audio`.
    #[arg(long, value_enum, value_name = "METHOD")]
    pub(crate) voice_enhancement: Option<VoiceEnhancementChoice>,
    /// Remplace le prompt permanent du cours au lieu de le compléter.
    #[arg(long)]
    pub(crate) replace_prompt: bool,
    /// Remplace le lexique permanent du cours au lieu de le compléter.
    #[arg(long)]
    pub(crate) replace_lexicon: bool,
    /// Retranscrit même si une transcription réussie existe déjà (en attente de
    /// validation ou approuvée) ; sans cette option, Nemo demande confirmation
    /// en terminal et refuse sinon.
    #[arg(long)]
    pub(crate) recompute: bool,
}
