use clap::{Args, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Args)]
pub(crate) struct TranscriptEditArgs {
    /// Référence du matériau audio ; pour compatibilité, le job peut précéder le run.
    pub(crate) reference: String,
    /// Référence courte ou complète du run Whisper (ancienne syntaxe job run).
    pub(crate) legacy_run_reference: Option<String>,
    /// Exécutable de l'éditeur ; sinon VISUAL puis EDITOR sont consultés.
    #[arg(long)]
    pub(crate) editor: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub(crate) enum TranscriptFormat {
    /// Texte lisible avec horodatages.
    Text,
    /// Sous-titres SubRip.
    Srt,
    /// Sous-titres WebVTT.
    Vtt,
    /// Objet JSON complet (brouillon courant et métadonnées de provenance).
    Json,
}

impl TranscriptFormat {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Srt => "srt",
            Self::Vtt => "vtt",
            Self::Json => "json",
        }
    }
}

#[derive(Debug, Args)]
pub(crate) struct TranscriptShowArgs {
    /// Référence du matériau audio ; pour compatibilité, le job peut précéder le run.
    pub(crate) reference: String,
    /// Référence courte ou complète du run Whisper (ancienne syntaxe job run).
    pub(crate) legacy_run_reference: Option<String>,
    /// Format d'affichage ou d'export.
    #[arg(long, value_enum, default_value = nemo_config::defaults().cli.transcript_format.as_str())]
    pub(crate) format: TranscriptFormat,
    /// Exporte vers un nouveau fichier ; un fichier existant n'est jamais écrasé.
    #[arg(long)]
    pub(crate) output: Option<PathBuf>,
    /// Ouvre le fichier exporté avec l'application système associée.
    #[arg(long)]
    pub(crate) open: bool,
}

#[derive(Debug, Args)]
pub(crate) struct TranscriptRecoverArgs {
    /// Référence courte ou complète du job de transcription échoué/interrompu.
    pub(crate) job_reference: String,
}

#[derive(Debug, Subcommand)]
pub(crate) enum TranscriptCommand {
    /// Récupère le JSON Whisper brut d'un job échoué sans relancer l'inférence.
    Recover(TranscriptRecoverArgs),
    /// Affiche ou exporte la dernière version approuvée (ou le brut si aucune révision n'existe).
    Show(TranscriptShowArgs),
    /// Corrige le texte, les horodatages et les métadonnées ; permet ajout, suppression,
    /// fusion, division et réordonnancement avant d'approuver une nouvelle révision.
    Edit(TranscriptEditArgs),
}
