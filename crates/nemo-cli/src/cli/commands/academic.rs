use chrono::NaiveDate;
use clap::Subcommand;

#[derive(Debug, Subcommand)]
pub(crate) enum YearCommand {
    /// Crée une année académique.
    New {
        label: String,
        #[arg(long)]
        start: Option<NaiveDate>,
        #[arg(long)]
        end: Option<NaiveDate>,
        #[arg(long)]
        timezone: Option<String>,
    },
    /// Liste les années académiques.
    List,
    /// Active une année.
    Use { reference: String },
    /// Affiche une année.
    Show { reference: String },
    /// Renomme une année sans modifier ses dépendances.
    Rename { reference: String, label: String },
    /// Retire une année de la sélection active sans supprimer ses ressources.
    Archive { reference: String },
}

#[derive(Debug, Subcommand)]
pub(crate) enum CourseCommand {
    /// Crée un cours dans l'année active ou avec --year.
    New {
        name: String,
        #[arg(long)]
        year: Option<String>,
    },
    /// Liste les cours.
    List {
        #[arg(long)]
        year: Option<String>,
    },
    /// Affiche un cours.
    Show { reference: String },
    /// Renomme un cours sans changer son identifiant.
    Rename { reference: String, name: String },
    /// Modifie les champs fournis du profil ASR persistant d'un cours.
    TranscriptionProfileSet {
        /// Cours cible ; à défaut, cours courant ou cours unique de l'année active.
        reference: Option<String>,
        /// Langue prioritaire unique du cours : auto, fr, en, pt, etc.
        #[arg(long)]
        language: Option<String>,
        /// Efface la langue du cours et rétablit l'héritage global.
        #[arg(long, conflicts_with = "language")]
        clear_language: bool,
        /// Contexte permanent envoyé au prompt initial de Whisper.
        #[arg(long)]
        prompt: Option<String>,
        /// Efface le prompt permanent.
        #[arg(long, conflicts_with = "prompt")]
        clear_prompt: bool,
        /// Fichier UTF-8 contenant un terme du lexique par ligne.
        #[arg(long)]
        lexicon: Option<std::path::PathBuf>,
        /// Efface le lexique permanent.
        #[arg(long, conflicts_with = "lexicon")]
        clear_lexicon: bool,
    },
    /// Efface le profil ASR du cours explicite ou du cours courant.
    TranscriptionProfileReset {
        /// Cours cible ; à défaut, cours courant ou cours unique de l'année active.
        reference: Option<String>,
    },
    /// Archive un cours sans supprimer son historique.
    Archive { reference: String },
}

#[derive(Debug, Subcommand)]
pub(crate) enum SessionCommand {
    /// Crée une séance pour un cours.
    New {
        /// Cours propriétaire ; à défaut, cours courant ou cours unique de l'année active.
        #[arg(long)]
        course: Option<String>,
        #[arg(long)]
        date: Option<NaiveDate>,
        #[arg(long)]
        title: Option<String>,
    },
    /// Liste les séances du cours courant ou de --course.
    List {
        #[arg(long)]
        course: Option<String>,
    },
    /// Affiche une séance.
    Show { reference: String },
    /// Renomme une séance.
    Rename { reference: String, title: String },
    /// Archive une séance.
    Archive { reference: String },
}
