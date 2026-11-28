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
