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
    /// Configure Nemo pas à pas (vault, fuseau horaire et fournisseur IA facultatif).
    Setup(SetupArgs),
    /// Découvre récursivement toutes les commandes, options et contraintes.
    Discover(DiscoverArgs),
    /// Initialise un nouveau vault.
    Init(InitArgs),
    /// Vérifie et installe explicitement la dernière version de Nemo.
    #[command(alias = "update")]
    Upgrade,
    /// Gestion des années académiques.
    Year {
        #[command(subcommand)]
        command: YearCommand,
    },
    /// Gestion des cours/matières.
    Course {
        #[command(subcommand)]
        command: CourseCommand,
    },
    /// Gestion des séances (occurrences de cours).
    Session {
        #[command(subcommand)]
        command: SessionCommand,
    },
    /// Consulte et gère le contexte académique courant.
    Context {
        #[command(subcommand)]
        command: ContextCommand,
    },
    /// Import de fichiers sources dans la bibliothèque d'un cours.
    Ingest {
        #[command(subcommand)]
        command: IngestCommand,
    },
    /// Gestion des ressources et de leurs associations aux séances.
    Doc {
        #[command(subcommand)]
        command: DocCommand,
    },
    /// Inspecte et prépare les ressources audio locales.
    Audio {
        #[command(subcommand)]
        command: AudioCommand,
    },
    /// Transcrit une ressource audio importée avec Whisper local.
    Transcribe(TranscribeArgs),
    /// Extrait le texte natif d'un PDF, avec OCR facultatif.
    Extract(ExtractArgs),
    /// Recherche dans les notes et contenus textuels indexés.
    Find(FindArgs),
    /// Maintenance de l'index de recherche local.
    Index {
        #[command(subcommand)]
        command: IndexCommand,
    },
    /// Prépare et génère les digests de cours.
    Digest {
        #[command(subcommand)]
        command: DigestCommand,
    },
    /// Inspecte et reprend les opérations IA persistantes communes.
    Ai {
        #[command(subcommand)]
        command: AiCommand,
    },
    /// Consulte, corrige, approuve ou adopte les éléments d'un digest.
    Review(ReviewArgs),
    /// Compare les runs digest immuables d'une même séance.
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
    /// Démarre, reprend, consulte et exporte les quiz.
    Quiz(QuizArgs),
    /// Affiche les statistiques locales.
    Stats(StatsArgs),
    /// Revue humaine itérative.
    #[command(alias = "iterate")]
    Iter {
        #[command(subcommand)]
        command: Option<IterCommand>,
    },
    /// Consulte, récupère et corrige les transcriptions.
    Transcript {
        #[command(subcommand)]
        command: TranscriptCommand,
    },
    /// Compile un document PDF ou consulte le catalogue de construction.
    #[command(subcommand_precedence_over_arg = true)]
    Build {
        #[command(subcommand)]
        command: Option<PdfBuildCommand>,
        #[command(flatten)]
        args: PdfBuildArgs,
    },
    /// Gère les thèmes PDF Typst.
    Pdf {
        #[command(subcommand)]
        command: PdfCommand,
    },
    /// Consulte et pilote les traitements enregistrés.
    Jobs {
        #[command(subcommand)]
        command: JobsCommand,
    },
    /// Crée, liste et vérifie les sauvegardes.
    Backup(BackupArgs),
    /// Prévalide ou restaure un snapshot.
    Restore(RestoreArgs),
    /// Consulte et gère l'historique Git du vault.
    History(crate::history::HistoryArgs),
    /// Configuration utilisateur et configuration du vault.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// Ouvre une ressource Nemo par identifiant ou un chemin (syntaxe historique).
    Open {
        /// Identifiant court/complet d'une ressource Nemo ou chemin existant.
        target: String,
    },
    /// Diagnostique l'environnement et, s'il existe, le vault.
    Doctor(DoctorArgs),
    /// Vérifie et installe explicitement les dépendances externes.
    Deps(DepsArgs),
    /// Vue locale de la journée.
    Today,
}

// Domain-specific argument and command definitions.
pub(crate) mod academic;
pub(crate) mod audio;
pub(crate) mod configuration;
pub(crate) mod digest;
pub(crate) mod iteration;
pub(crate) mod pdf;
pub(crate) mod questions;
pub(crate) mod quiz;
pub(crate) mod resources;
pub(crate) mod system;
pub(crate) mod topics;
pub(crate) mod transcript;

pub(crate) use academic::*;
pub(crate) use audio::*;
pub(crate) use configuration::*;
pub(crate) use digest::*;
pub(crate) use iteration::*;
pub(crate) use pdf::*;
pub(crate) use questions::*;
pub(crate) use quiz::*;
pub(crate) use resources::*;
pub(crate) use system::*;
pub(crate) use topics::*;
pub(crate) use transcript::*;
