use chrono::NaiveDate;
use clap::Subcommand;

#[derive(Debug, Subcommand)]
pub(crate) enum YearCommand {
    /// Crée une année académique.
    New {
        /// Libellé de l'année (par exemple 2025-2026)
        label: String,
        /// Date de début (AAAA-MM-JJ)
        #[arg(long)]
        start: Option<NaiveDate>,
        /// Date de fin (AAAA-MM-JJ), postérieure ou égale au début
        #[arg(long)]
        end: Option<NaiveDate>,
        /// Fuseau horaire IANA (par exemple Europe/Paris) ; sinon fuseau du vault
        #[arg(long)]
        timezone: Option<String>,
    },
    /// Liste les années académiques.
    List,
    /// Active une année.
    Use {
        /// Année : libellé, identifiant complet ou court
        reference: String,
    },
    /// Affiche une année.
    Show {
        /// Année : libellé, identifiant complet ou court
        reference: String,
    },
    /// Renomme une année sans modifier ses dépendances.
    Rename {
        /// Année : libellé, identifiant complet ou court
        reference: String,
        /// Nouveau libellé
        label: String,
    },
    /// Retire une année de la sélection active sans supprimer ses ressources.
    Archive {
        /// Années : libellé, identifiant complet ou court ; plusieurs références archivent chacune.
        #[arg(value_name = "YEAR", required = true, num_args = 1..)]
        references: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum CourseCommand {
    /// Crée un cours dans l'année active ou avec --year.
    New {
        /// Nom du cours
        name: String,
        /// Année : libellé, identifiant complet ou court ; sinon année active
        #[arg(long)]
        year: Option<String>,
    },
    /// Liste les cours.
    List {
        /// Année : libellé, identifiant complet ou court ; sinon toutes les années
        #[arg(long)]
        year: Option<String>,
    },
    /// Affiche un cours.
    Show {
        /// Cours : nom, identifiant complet ou court
        reference: String,
    },
    /// Renomme un cours sans changer son identifiant.
    Rename {
        /// Cours : nom, identifiant complet ou court
        reference: String,
        /// Nouveau nom
        name: String,
    },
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
    /// Archive un ou plusieurs cours sans supprimer leur historique.
    Archive {
        /// Cours : nom, identifiant complet ou court ; plusieurs références archivent chacune.
        #[arg(value_name = "COURSE", required = true, num_args = 1..)]
        references: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum SessionCommand {
    /// Crée une séance pour un cours.
    New {
        /// Cours propriétaire ; à défaut, cours courant ou cours unique de l'année active.
        #[arg(long)]
        course: Option<String>,
        /// Date de la séance (AAAA-MM-JJ) ; sinon date du jour du vault
        #[arg(long)]
        date: Option<NaiveDate>,
        /// Titre ; sinon « Séance du `DATE` »
        #[arg(long)]
        title: Option<String>,
    },
    /// Liste les séances du cours courant ou de --course.
    List {
        /// Cours : nom, identifiant complet ou court ; sinon cours courant, ou toutes les séances
        #[arg(long)]
        course: Option<String>,
    },
    /// Affiche une séance.
    Show {
        /// Séance : titre, identifiant complet ou court
        reference: String,
    },
    /// Renomme une séance.
    Rename {
        /// Séance : titre, identifiant complet ou court
        reference: String,
        /// Nouveau titre
        title: String,
    },
    /// Archive une ou plusieurs séances.
    Archive {
        /// Séances : titre, identifiant complet ou court ; plusieurs références archivent chacune.
        #[arg(value_name = "SESSION", required = true, num_args = 1..)]
        references: Vec<String>,
    },
}
