use clap::Subcommand;

#[derive(Debug, Subcommand)]
pub(crate) enum IterCommand {
    /// Démarre une itération de revue depuis un type de propositions.
    Start {
        /// Adaptateur à revoir : topics, digest ou questions.
        kind: String,
        /// Séance dont revoir les suggestions (`kind=topics` uniquement)
        #[arg(long)]
        session: Option<String>,
        /// Cours ciblé (`kind=topics` ou `questions`) ; sinon cours courant ou cours unique de l'année active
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
    Choose {
        /// Élément de l'itération courante : référence complète ou courte
        item: String,
        /// Clé d'option proposée : accept ou approve, reject, defer, respond ; correct pour un digest
        option: String,
    },
    /// Enregistre une réponse ou un avis libre pour un élément.
    Respond {
        /// Élément de l'itération courante : référence complète ou courte
        item: String,
        /// Réponse ou avis libre (8 000 caractères max)
        text: String,
    },
    /// Enregistre une correction structurée d'un élément de digest.
    Correct {
        /// Élément de l'itération courante : référence complète ou courte
        item: String,
        /// Contenu corrigé (20 000 caractères max)
        #[arg(long)]
        content: Option<String>,
        /// LaTeX corrigé (20 000 caractères max)
        #[arg(long)]
        latex: Option<String>,
        /// Explication corrigée (20 000 caractères max)
        #[arg(long)]
        explanation: Option<String>,
    },
    /// Applique le même choix provisoire à tous les éléments.
    All {
        /// Clé d'option appliquée à chaque élément : accept ou approve, reject, defer, respond
        option: String,
    },
    /// Revoit les choix en conservant les dernières options sélectionnées.
    Revise {
        /// Élément à partir duquel reprendre la revue ; absent, le premier élément
        item: Option<String>,
    },
    /// Confirme le récapitulatif et applique les décisions du type de revue.
    Confirm,
    /// Annule l'itération ; aucun élément métier n'est modifié.
    Cancel,
}
