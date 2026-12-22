use clap::{Args, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Args)]
pub(crate) struct TranscriptEditArgs {
    /// Référence du matériau audio ; pour compatibilité, le job peut précéder le run.
    pub(crate) reference: String,
    /// Référence courte ou complète du run Whisper (ancienne syntaxe job run).
    pub(crate) legacy_run_reference: Option<String>,
    /// Exécutable de l'éditeur ; sinon NEMO_EDITOR, VISUAL, EDITOR puis l'application système sont consultés.
    #[arg(long)]
    pub(crate) editor: Option<PathBuf>,
    /// Argument répété transmis à l'éditeur (par exemple --editor-arg=--wait pour VS Code/Zed).
    #[arg(long = "editor-arg", action = clap::ArgAction::Append, allow_hyphen_values = true)]
    pub(crate) editor_args: Vec<String>,
    /// Ouvre le document de quarantaine au lieu du brouillon principal.
    #[arg(long)]
    pub(crate) quarantine: bool,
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
    /// Format du fichier exporté (avec --output).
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

#[derive(Debug, Args)]
pub(crate) struct TranscriptPathArgs {
    /// Référence du matériau audio ; pour compatibilité, le job peut précéder le run.
    pub(crate) reference: String,
    /// Référence courte ou complète du run Whisper (ancienne syntaxe job run).
    pub(crate) legacy_run_reference: Option<String>,
    /// Retourne le chemin du fichier de quarantaine plutôt que celui du brouillon principal.
    #[arg(long)]
    pub(crate) quarantine: bool,
}

#[derive(Debug, Args)]
pub(crate) struct TranscriptValidateArgs {
    /// Ressources audio dont la transcription est validée, l'une après l'autre ;
    /// pour compatibilité, `<job> <run>` reste accepté.
    #[arg(value_name = "RESOURCE", required = true, num_args = 1..)]
    pub(crate) references: Vec<String>,
    /// Document édité ; par défaut, le brouillon Nemo associé au run (une seule ressource).
    #[arg(long)]
    pub(crate) document: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub(crate) struct TranscriptReconcileArgs {
    /// Référence du matériau audio ; pour compatibilité, le job peut précéder le run.
    pub(crate) reference: String,
    /// Référence courte ou complète du run Whisper (ancienne syntaxe job run).
    pub(crate) legacy_run_reference: Option<String>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum TranscriptCommand {
    /// Récupère le JSON Whisper brut d'un job échoué sans relancer l'inférence.
    Recover(TranscriptRecoverArgs),
    /// Affiche ou exporte la révision approuvée du run le plus récent (ou son brut s'il n'en a pas).
    Show(TranscriptShowArgs),
    /// Prépare ou ouvre le document de travail du run le plus récent ; enregistrer/fermer ne valide jamais.
    Edit(TranscriptEditArgs),
    /// Affiche le chemin absolu d'un document de travail, sans ouvrir d'éditeur.
    Path(TranscriptPathArgs),
    /// Valide explicitement le brouillon du run le plus récent et crée une nouvelle révision approuvée.
    Validate(TranscriptValidateArgs),
    /// Réévalue la quarantaine du run le plus récent et ajoute les blocs valides au brouillon principal sans l'approuver.
    Reconcile(TranscriptReconcileArgs),
}
