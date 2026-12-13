use clap::{Args, Subcommand};

#[derive(Debug, Subcommand)]
pub(crate) enum CompactCommand {
    /// Compacte par l'IA les extraits d'une séance (nettoyage ou condensation) ; les
    /// extraits déjà compactés dans ce mode sont gardés (`--recompute` pour les refaire).
    Run(CompactRunArgs),
    /// Affiche, extrait par extrait, les compactions disponibles d'une séance, sans appel IA (les PDF peuvent être extraits).
    Show(CompactShowArgs),
}

/// Extraits visés : mêmes options que `nemo digest prepare`, pour que les
/// compactions correspondent aux extraits que la préparation utilisera.
#[derive(Debug, Args)]
pub(crate) struct CompactSourceArgs {
    /// Référence de séance ; sinon contexte courant ou séance unique du contexte.
    pub(crate) session: Option<String>,
    /// Active l'OCR complémentaire, comme `nemo digest prepare --ocr`.
    #[arg(long, conflicts_with = "no_ocr")]
    pub(crate) ocr: bool,
    /// Désactive l'OCR même si un default l'active.
    #[arg(long)]
    pub(crate) no_ocr: bool,
    /// Langues Tesseract ; à défaut, surcharge utilisateur puis valeur livrée dans defaults.json.
    #[arg(long)]
    pub(crate) ocr_languages: Option<String>,
    /// Exclut une ressource liée à la séance ; option répétable.
    #[arg(long = "exclude", value_name = "RESSOURCE")]
    pub(crate) excluded_materials: Vec<String>,
}

#[derive(Debug, Args)]
pub(crate) struct CompactRunArgs {
    #[command(flatten)]
    pub(crate) source: CompactSourceArgs,
    /// nettoyage : retire le bruit, garde tout le contenu ; condensation : retire aussi
    /// la redondance, garde tous les faits.
    #[arg(long, value_parser = ["nettoyage", "condensation"])]
    pub(crate) mode: String,
    /// Profil fournisseur ; défaut : préférence `compaction.<mode>.provider`, puis
    /// `compaction.provider`, puis fournisseur `text_generation` sélectionné.
    #[arg(long)]
    pub(crate) provider: Option<String>,
    /// Modèle attendu ; doit correspondre à celui du profil.
    #[arg(long)]
    pub(crate) model: Option<String>,
    /// Recompacte aussi les extraits qui ont déjà une compaction dans ce mode.
    #[arg(long)]
    pub(crate) recompute: bool,
}

#[derive(Debug, Args)]
pub(crate) struct CompactShowArgs {
    #[command(flatten)]
    pub(crate) source: CompactSourceArgs,
}
