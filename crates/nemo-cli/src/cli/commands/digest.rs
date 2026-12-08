use clap::{Args, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
pub(crate) enum DigestCommand {
    /// Prépare les documents et transcriptions approuvées ; aucun LLM n'est appelé.
    Prepare(DigestPrepareArgs),
    /// Génère un digest avec le fournisseur configuré et conserve un run à relire.
    Run(DigestRunArgs),
    /// Liste les runs Map-Reduce disposant de checkpoints de reprise.
    Runs {
        #[command(subcommand)]
        command: DigestRunsCommand,
    },
    /// Reprend un run Map-Reduce interrompu dans une nouvelle tentative immuable.
    Resume(DigestResumeArgs),
    /// Explique le plan adaptatif avant génération.
    Plan(DigestPlanArgs),
    /// Estime les composants du prompt avant génération.
    Estimate(DigestEstimateArgs),
    /// Affiche l'usage enregistré d'un run.
    Usage(DigestUsageArgs),
    /// Inspecte une opération IA persistante et ses fichiers conservés.
    Inspect { operation_id: String },
    /// Rejoue les étapes locales de parsing/validation sans nouvel appel IA.
    Retry { operation_id: String },
    /// Applique une correction JSON puis rejoue la validation locale.
    Repair(DigestRepairArgs),
}

#[derive(Debug, Args)]
pub(crate) struct DigestRepairArgs {
    pub(crate) operation_id: String,
    /// Fichier JSON contenant les champs corrigés.
    #[arg(long)]
    pub(crate) file: PathBuf,
}

#[derive(Debug, Args)]
pub(crate) struct DigestUsageArgs {
    pub(crate) run_ref: String,
}

#[derive(Debug, Subcommand)]
pub(crate) enum AiCommand {
    /// Liste les opérations IA persistantes.
    List,
    /// Inspecte une opération, ses tentatives et ses fichiers conservés.
    Show { operation_id: String },
    /// Rejoue localement parsing et validation sans nouvel appel fournisseur.
    Retry { operation_id: String },
    /// Applique une correction JSON puis rejoue la validation locale.
    Repair {
        operation_id: String,
        #[arg(long)]
        file: PathBuf,
    },
}

#[derive(Debug, Args)]
pub(crate) struct DigestPlanArgs {
    /// Référence de séance ou du paquet préparé.
    pub(crate) reference: String,
    /// Affiche les marges, compteurs et raisons de décision.
    #[arg(long)]
    pub(crate) explain: bool,
    /// Profil fournisseur à inspecter ; défaut : fournisseur digest sélectionné.
    #[arg(long)]
    pub(crate) provider: Option<String>,
    /// Paquet préparé facultatif ; défaut : dernier paquet de la séance.
    #[arg(long)]
    pub(crate) packet: Option<String>,
    /// Consigne ponctuelle qui complète le prompt Nemo.
    #[arg(long, conflicts_with = "instructions_file")]
    pub(crate) instructions: Option<String>,
    /// Fichier UTF-8 contenant la consigne ponctuelle (maximum 16 KiB).
    #[arg(long, value_name = "FILE", conflicts_with = "instructions")]
    pub(crate) instructions_file: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub(crate) struct DigestEstimateArgs {
    /// Référence de séance ou du paquet préparé.
    pub(crate) reference: String,
    #[arg(long)]
    pub(crate) provider: Option<String>,
    #[arg(long)]
    pub(crate) packet: Option<String>,
    /// Consigne ponctuelle qui complète le prompt Nemo.
    #[arg(long, conflicts_with = "instructions_file")]
    pub(crate) instructions: Option<String>,
    /// Fichier UTF-8 contenant la consigne ponctuelle (maximum 16 KiB).
    #[arg(long, value_name = "FILE", conflicts_with = "instructions")]
    pub(crate) instructions_file: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum DigestRunsCommand {
    /// Liste les derniers runs Map-Reduce reprenables ou nécessitant une vérification.
    List {
        #[arg(long, default_value_t = nemo_config::defaults().cli.digest_runs_limit)]
        limit: usize,
    },
    /// Affiche les budgets d'un run existant.
    Show {
        run_ref: String,
        #[arg(long)]
        budget: bool,
    },
    /// Sélectionne un run digest précis ou le dernier run valide d'une séance.
    Select {
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        run: Option<String>,
    },
}

#[derive(Debug, Args)]
pub(crate) struct DigestResumeArgs {
    /// Référence courte ou complète du run Map-Reduce interrompu.
    pub(crate) run_reference: String,
    /// Autorise une tentative supplémentaire si le plafond du job est atteint (dans la limite absolue de Nemo).
    #[arg(long)]
    pub(crate) force: bool,
    /// Désactive les fournisseurs alternatifs ; les tentatives du profil principal restent actives.
    #[arg(long = "no-fallback", visible_alias = "primary-only")]
    pub(crate) no_fallback: bool,
}

#[derive(Debug, Args)]
pub(crate) struct DigestPrepareArgs {
    /// Référence de séance ; sinon contexte courant ou séance unique du contexte.
    pub(crate) session: Option<String>,
    /// Active l'OCR complémentaire des images intégrées et des pages PDF à texte natif très faible.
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
pub(crate) struct DigestRunArgs {
    /// Référence de séance ; sinon contexte courant ou séance unique du contexte.
    pub(crate) session: Option<String>,
    /// Identifiant du profil dans `nemo config providers`; défaut : profil sélectionné.
    #[arg(long)]
    pub(crate) provider: Option<String>,
    /// Remplace le modèle du profil pour ce run uniquement.
    #[arg(long)]
    pub(crate) model: Option<String>,
    /// Niveau de détail : concise, standard ou detailed ; défaut global Nemo.
    #[arg(long, value_parser = ["concise", "standard", "detailed"])]
    pub(crate) detail_level: Option<String>,
    /// Référence complète ou courte du paquet préparé ; défaut : dernier paquet préparé.
    #[arg(long = "packet")]
    pub(crate) packet_reference: Option<String>,
    /// Consigne ponctuelle qui complète le prompt Nemo.
    #[arg(long, conflicts_with = "instructions_file")]
    pub(crate) instructions: Option<String>,
    /// Fichier UTF-8 contenant la consigne ponctuelle (maximum 16 KiB).
    #[arg(long, value_name = "FILE", conflicts_with = "instructions")]
    pub(crate) instructions_file: Option<PathBuf>,
    /// Désactive les fournisseurs alternatifs ; les tentatives du profil principal restent actives.
    #[arg(long = "no-fallback", visible_alias = "primary-only")]
    pub(crate) no_fallback: bool,
}

#[derive(Debug, Args)]
pub(crate) struct ReviewArgs {
    /// Référence courte ou complète du run digest.
    pub(crate) run_reference: String,
    #[command(subcommand)]
    pub(crate) action: Option<ReviewAction>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum ReviewAction {
    /// Approuve un élément après vérification humaine.
    Approve { item_id: String },
    /// Rejette un élément avec un motif conservé dans l'historique.
    Reject {
        item_id: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Corrige le contenu, le LaTeX et/ou l'explication ; l'élément repasse en attente.
    Edit {
        item_id: String,
        #[arg(long)]
        content: Option<String>,
        #[arg(long)]
        latex: Option<String>,
        #[arg(long)]
        explanation: Option<String>,
    },
    /// Adopte uniquement les éléments approuvés en notes Markdown versionnées.
    Adopt,
}

#[derive(Debug, Subcommand)]
pub(crate) enum RunsCommand {
    /// Compare le run indiqué au précédent run réussi de sa séance ou à une base explicite.
    Diff {
        /// Run cible à comparer.
        reference: String,
        /// Run de base antérieur ; sans cette option, le précédent run valide est choisi.
        #[arg(long = "against", alias = "previous", value_name = "RUN")]
        against: Option<String>,
    },
}
