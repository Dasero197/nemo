use clap::{Args, Subcommand, ValueEnum};
use nemo_core::AudioEnhancementPreset;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum AudioEnhancementArg {
    Passthrough,
    Speech,
    Broadcast,
}

impl From<AudioEnhancementArg> for AudioEnhancementPreset {
    fn from(value: AudioEnhancementArg) -> Self {
        match value {
            AudioEnhancementArg::Passthrough => Self::Passthrough,
            AudioEnhancementArg::Speech => Self::Speech,
            AudioEnhancementArg::Broadcast => Self::Broadcast,
        }
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum AudioCommand {
    /// Liste les périphériques d'entrée audio locaux.
    Devices,
    /// Liste les ressources audio persistées.
    List {
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        course: Option<String>,
        #[arg(long)]
        year: Option<String>,
    },
    /// Affiche les métadonnées et l'état de traitement d'une ressource audio.
    Show {
        audio_id: String,
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        course: Option<String>,
        #[arg(long)]
        year: Option<String>,
    },
    /// Inspecte les flux et métadonnées audio d'une ressource importée.
    Inspect { reference: String },
    /// Ouvre l'original ou la dernière dérivation normalisée dans l'application système.
    Play {
        reference: String,
        /// Ouvre la dernière dérivation WAV normalisée au lieu du fichier original.
        #[arg(long)]
        normalized: bool,
    },
    /// Prépare une dérivation WAV PCM 16 kHz mono pour l'ASR sans modifier l'original.
    Normalize {
        reference: String,
        /// Chaîne déterministe appliquée avant la conversion mono 16 kHz.
        #[arg(long, value_enum, default_value = nemo_config::defaults().cli.audio_enhancement.as_str())]
        enhance: AudioEnhancementArg,
        /// Ouvre la dérivation produite avec l'application système.
        #[arg(long)]
        open: bool,
    },
}

#[derive(Debug, Args)]
pub(crate) struct TranscribeArgs {
    /// Référence de la ressource audio importée.
    pub(crate) reference: String,
    /// Fichier modèle GGML ; à défaut, default `transcription.model` ou NEMO_WHISPER_MODEL.
    #[arg(long)]
    pub(crate) model: Option<PathBuf>,
    /// Langue parlée : auto, fr, en, pt, etc. ; sinon default puis auto.
    #[arg(long)]
    pub(crate) language: Option<String>,
    /// Nombre de threads CPU (1 à 64) ; sinon default puis 4.
    #[arg(long)]
    pub(crate) threads: Option<usize>,
    /// Contexte initial facultatif transmis à Whisper (400 caractères max après composition).
    #[arg(long)]
    pub(crate) prompt: Option<String>,
    /// Fichier UTF-8 contenant un terme du lexique par ligne.
    #[arg(long)]
    pub(crate) lexicon: Option<PathBuf>,
}
