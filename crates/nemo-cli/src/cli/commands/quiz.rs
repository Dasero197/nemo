use clap::{Args, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum QuizMode {
    Deterministic,
}

#[derive(Debug, Args)]
pub(crate) struct QuizArgs {
    /// Sous-commande de consultation ; sans sous-commande, démarre un quiz.
    #[command(subcommand)]
    pub(crate) action: Option<QuizCommand>,
    /// Cours propriétaire ; à défaut, cours courant ou cours unique du contexte.
    #[arg(long)]
    pub(crate) course: Option<String>,
    /// Notion incluse ; l'option peut être répétée.
    #[arg(long = "topic", action = clap::ArgAction::Append)]
    pub(crate) topics: Vec<String>,
    /// Ressource utilisée pour filtrer les questions du quiz ; l'option peut être répétée.
    #[arg(long = "resource", alias = "material", action = clap::ArgAction::Append, global = true)]
    pub(crate) resources: Vec<String>,
    /// Mode du moteur de composition (seul le mode déterministe est disponible ici).
    #[arg(long, value_enum, default_value = nemo_config::defaults().cli.quiz_mode.as_str())]
    pub(crate) mode: QuizMode,
    /// Nombre de questions souhaité (1 à 100) ; défaut global Nemo.
    #[arg(long)]
    pub(crate) count: Option<usize>,
    /// Jours minimum avant de reproposer une question déjà répondue ; défaut global Nemo.
    #[arg(long)]
    pub(crate) repeat_after_days: Option<u32>,
    /// Réponse scriptée par question (clé ou liste de clés séparées par des virgules) ; répétable.
    #[arg(long = "answer", action = clap::ArgAction::Append)]
    pub(crate) answers: Vec<String>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum QuizCommand {
    /// Reprend une session in_progress par référence complète ou courte.
    Resume {
        /// Session de quiz : identifiant complet ou court
        reference: String,
        /// Réponse scriptée par question (clé ou liste de clés séparées par des virgules) ; répétable.
        #[arg(long = "answer", action = clap::ArgAction::Append)]
        answers: Vec<String>,
    },
    /// Abandonne explicitement une ou plusieurs sessions en cours.
    Abandon {
        /// Sessions de quiz : identifiant complet ou court
        #[arg(value_name = "QUIZ_SESSION", required = true, num_args = 1..)]
        references: Vec<String>,
    },
    /// Affiche une session et ses réponses enregistrées sans la modifier.
    Show {
        /// Session de quiz : identifiant complet ou court
        reference: String,
    },
    /// Liste les sessions récentes.
    Sessions {
        /// Limite aux sessions de ce cours ; sinon tous les cours
        #[arg(long)]
        course: Option<String>,
        /// Nombre maximal de sessions affichées
        #[arg(long, default_value_t = nemo_config::defaults().cli.quiz_sessions_limit)]
        limit: usize,
    },
    /// Exporte les questions actives approuvées au format Anki TSV.
    ExportAnki(QuizAnkiArgs),
    /// Démarre un quiz dans le navigateur ou sur un iPhone du réseau local.
    Web {
        /// Autorise explicitement les connexions depuis le réseau local.
        #[arg(long)]
        lan: bool,
        /// Durée de validité du serveur et du jeton (1 à 1440 minutes).
        #[arg(long, default_value_t = nemo_config::defaults().web_quiz.ttl_minutes)]
        ttl: u64,
    },
}

#[derive(Debug, Args)]
pub(crate) struct QuizAnkiArgs {
    /// Fichier TSV de destination ; il doit ne pas exister.
    #[arg(long)]
    pub(crate) output: PathBuf,
    /// Cours cible ; sinon cours courant ou cours unique de l'année active
    #[arg(long)]
    pub(crate) course: Option<String>,
    /// Filtre inclusif par notion ; option répétable.
    #[arg(long = "topic", action = clap::ArgAction::Append)]
    pub(crate) topics: Vec<String>,
}

#[derive(Debug, Args)]
pub(crate) struct StatsArgs {
    /// Cours propriétaire ; à défaut, cours courant ou cours unique du contexte.
    #[arg(long)]
    pub(crate) course: Option<String>,
    /// Filtre inclusif par notion ; option répétable.
    #[arg(long = "topic", action = clap::ArgAction::Append)]
    pub(crate) topics: Vec<String>,
    /// Affiche aussi les sessions individuelles.
    #[arg(long)]
    pub(crate) sessions: bool,
}
