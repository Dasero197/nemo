use clap::Subcommand;

#[derive(Debug, Subcommand)]
pub(crate) enum IterCommand {
    /// Démarre une itération de revue depuis un type de propositions.
    Start {
        /// Adaptateur à revoir : topics, digest ou questions.
        kind: String,
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        course: Option<String>,
        /// Run de digest pour `kind=digest`.
        #[arg(long)]
        run: Option<String>,
    },
    /// Affiche l'itération courante et ses derniers choix.
    Show,
    /// Consulte les dernières itérations, réponses et corrections humaines.
    History {
        /// Nombre maximal d'itérations à afficher (1 à 100).
        #[arg(long, default_value_t = nemo_config::defaults().cli.review_history_limit)]
        limit: usize,
    },
    /// Reprend l'itération suspendue à sa position sauvegardée.
    Resume,
    /// Suspend l'itération courante pour la reprendre plus tard.
    Pause,
    /// Enregistre ou remplace le choix d'un élément sans l'appliquer.
    Choose { item: String, option: String },
    /// Enregistre une réponse ou un avis libre pour un élément.
    Respond { item: String, text: String },
    /// Enregistre une correction structurée d'un élément de digest.
    Correct {
        item: String,
        #[arg(long)]
        content: Option<String>,
        #[arg(long)]
        latex: Option<String>,
        #[arg(long)]
        explanation: Option<String>,
    },
    /// Applique le même choix provisoire à tous les éléments.
    All { option: String },
    /// Revoit les choix en conservant les dernières options sélectionnées.
    Revise { item: Option<String> },
    /// Confirme le récapitulatif et applique les décisions du type de revue.
    Confirm,
    /// Annule l'itération ; aucun élément métier n'est modifié.
    Cancel,
}
