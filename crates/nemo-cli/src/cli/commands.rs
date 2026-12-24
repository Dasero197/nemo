use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(name = "nemo", version, about = "Assistant académique local-first", long_about = None)]
pub(crate) struct Cli {
    /// Chemin du vault Nemo (défaut : répertoire de données utilisateur).
    #[arg(long, global = true, env = "NEMO_VAULT")]
    pub(crate) vault: Option<PathBuf>,
    /// Produit une sortie JSON destinée aux scripts.
    #[arg(long, global = true)]
    pub(crate) json: bool,
    /// Demande au renderer de masquer les progressions et notifications ; les débuts/fins de tâche et événements importants restent visibles.
    #[arg(long, global = true)]
    pub(crate) quiet: bool,
    /// Enregistre les événements techniques INFO et supérieurs dans les fichiers journaux.
    #[arg(long, global = true, conflicts_with = "debug")]
    pub(crate) info: bool,
    /// Enregistre les événements techniques DEBUG et supérieurs dans les fichiers journaux.
    #[arg(long, global = true, conflicts_with = "info")]
    pub(crate) debug: bool,
    /// Interdit les questions interactives ; les paramètres requis doivent être fournis.
    #[arg(long, global = true)]
    pub(crate) no_interactive: bool,
    /// Confirme les opérations qui affichent un aperçu et demandent normalement un accord.
    #[arg(long, global = true)]
    pub(crate) yes: bool,
    #[command(subcommand)]
    pub(crate) command: Command,
}

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    // ─── Démarrage et configuration ───
    /// Accueil pas à pas : le guide, la configuration de chaque fonction, puis les téléchargements.
    Onboarding(OnboardingArgs),
    /// Guide court de Nemo : le vault, l'organisation, chaque fonction et les commandes du quotidien.
    Guide(GuideArgs),
    /// Configure Nemo pas à pas : vault, IA, transcription, audio, documents et premier cours.
    Setup(SetupArgs),
    /// Initialise un nouveau vault.
    Init(InitArgs),
    /// Diagnostique l'environnement et, s'il existe, le vault.
    Doctor(DoctorArgs),
    /// Affiche l’occupation locale de Nemo sans modifier les données inspectées.
    Storage(StorageArgs),
    /// Télécharge et entretient les ressources de Nemo : outils, modèles ASR, débruiteurs vocaux.
    Deps(DepsArgs),
    /// Configure Nemo : ASR, audio, PDF, fournisseurs IA, defaults et vault.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// Vérifie et installe explicitement la dernière version de Nemo.
    #[command(alias = "update")]
    Upgrade,
    // ─── Organisation académique ───
    /// Gère les années académiques.
    Year {
        #[command(subcommand)]
        command: YearCommand,
    },
    /// Gère les cours (matières) d'une année.
    Course {
        #[command(subcommand)]
        command: CourseCommand,
    },
    /// Gère les séances, occurrences datées d'un cours.
    Session {
        #[command(subcommand)]
        command: SessionCommand,
    },
    /// Consulte et gère le contexte académique courant.
    Context {
        #[command(subcommand)]
        command: ContextCommand,
    },
    /// Affiche la vue locale de la journée.
    Today,
    // ─── Sources : import, audio, transcription, extraction ───
    /// Importe des fichiers sources (PDF, texte, audio) dans la bibliothèque d'un cours.
    Ingest {
        #[command(subcommand)]
        command: IngestCommand,
    },
    /// Gère les ressources importées et leurs associations aux séances.
    Doc {
        #[command(subcommand)]
        command: DocCommand,
    },
    /// Inspecte et prépare les ressources audio locales.
    Audio {
        #[command(subcommand)]
        command: AudioCommand,
    },
    /// Transcrit une ou plusieurs ressources audio importées avec le moteur ASR configuré (local ou distant).
    Transcribe(TranscribeArgs),
    /// Consulte, récupère et corrige les transcriptions.
    Transcript {
        #[command(subcommand)]
        command: TranscriptCommand,
    },
    /// Extrait le texte natif d'un PDF, avec OCR facultatif.
    Extract(ExtractArgs),
    // ─── Étude assistée par IA et revue humaine ───
    /// Compacte les extraits d'une séance par l'IA avant le Digest (nettoyage, condensation).
    Compact {
        #[command(subcommand)]
        command: CompactCommand,
    },
    /// Prépare, planifie et génère les digests de séance avec le moteur nemo-ai.
    Digest {
        #[command(subcommand)]
        command: DigestCommand,
    },
    /// Consulte, corrige, approuve ou adopte les éléments d'un digest.
    Review(ReviewArgs),
    /// Compare les runs Digest immuables d'une même séance.
    Runs {
        #[command(subcommand)]
        command: RunsCommand,
    },
    /// Gère la taxonomie des notions et leurs associations.
    Topics {
        #[command(subcommand)]
        command: TopicsCommand,
    },
    /// Gère la banque de questions et ses versions immuables.
    Questions {
        #[command(subcommand)]
        command: QuestionsCommand,
    },
    /// Revue humaine itérative, élément par élément, des propositions de digest, topics ou questions.
    #[command(alias = "iterate")]
    Iter {
        #[command(subcommand)]
        command: Option<IterCommand>,
    },
    /// Démarre, reprend, consulte et exporte les quiz.
    Quiz(QuizArgs),
    /// Affiche les statistiques locales.
    Stats(StatsArgs),
    /// Consulte les opérations du moteur nemo-ai et la consommation IA enregistrée.
    Ai {
        #[command(subcommand)]
        command: AiCommand,
    },
    // ─── Recherche ───
    /// Recherche années, cours, séances, documents et audios, ainsi que le texte indexé.
    Search(SearchArgs),
    /// Reconstruit l'index de recherche local.
    Index {
        #[command(subcommand)]
        command: IndexCommand,
    },
    /// Ouvre une ressource Nemo par identifiant, ou un chemin existant.
    Open {
        /// Identifiant court/complet d'une ressource Nemo ou chemin existant.
        target: String,
    },
    // ─── Documents PDF ───
    /// Compile un document PDF ou consulte le catalogue de construction.
    #[command(subcommand_precedence_over_arg = true)]
    Build {
        #[command(subcommand)]
        command: Option<PdfBuildCommand>,
        #[command(flatten)]
        args: PdfBuildArgs,
    },
    #[command(hide = true)]
    Pdf(MovedArgs),
    // ─── Traitements, sauvegardes et historique ───
    /// Consulte et pilote les traitements enregistrés.
    Jobs {
        #[command(subcommand)]
        command: JobsCommand,
    },
    /// Crée, liste et vérifie les sauvegardes du vault.
    Backup(BackupArgs),
    /// Prévalide ou restaure une sauvegarde du vault.
    Restore(RestoreArgs),
    // ─── Échange de contenus entre vaults ───
    /// Exporte une année, un cours, une séance ou un document : package Nemo portable, ou ses seuls documents (ZIP, dossier).
    Export(ExportArgs),
    /// Inspecte, vérifie, planifie et applique l'import d'un package Nemo.
    Import(ImportArgs),
    /// Consulte et gère l'historique Git du vault.
    History(crate::history::HistoryArgs),
    // ─── Découverte de la CLI ───
    /// Découvre récursivement toutes les commandes, options et contraintes.
    Discover(DiscoverArgs),
}

#[derive(Debug, clap::Args)]
pub(crate) struct StorageArgs {
    /// Ajoute une racine à la recherche des vaults Nemo (répétable).
    #[arg(long = "root", value_name = "DOSSIER")]
    pub(crate) roots: Vec<PathBuf>,
    /// Masque tous les chemins dans le rapport.
    #[arg(long)]
    pub(crate) redact_paths: bool,
    /// Recalcule les mesures au lieu de réutiliser le rapport récent en cache.
    #[arg(long)]
    pub(crate) refresh: bool,
}

// Domain-specific argument and command definitions.
pub(crate) mod academic;
pub(crate) mod audio;
pub(crate) mod compaction;
pub(crate) mod configuration;
pub(crate) mod digest;
pub(crate) mod exchange;
pub(crate) mod iteration;
pub(crate) mod pdf;
pub(crate) mod questions;
pub(crate) mod quiz;
pub(crate) mod resources;
pub(crate) mod system;
pub(crate) mod topics;
pub(crate) mod transcript;
pub(crate) mod values;

pub(crate) use academic::*;
pub(crate) use audio::*;
pub(crate) use compaction::*;
pub(crate) use configuration::*;
pub(crate) use digest::*;
pub(crate) use exchange::*;
pub(crate) use iteration::*;
pub(crate) use pdf::*;
pub(crate) use questions::*;
pub(crate) use quiz::*;
pub(crate) use resources::*;
pub(crate) use system::*;
pub(crate) use topics::*;
pub(crate) use transcript::*;
