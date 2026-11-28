use clap::{Args, Subcommand};

#[derive(Debug, Subcommand)]
pub(crate) enum TopicsCommand {
    /// Liste les notions du cours courant ou de --course.
    List {
        #[arg(long)]
        course: Option<String>,
    },
    /// Signale les doublons exacts ou formulations similaires sans les supprimer.
    Compare {
        #[arg(long)]
        course: Option<String>,
    },
    /// Accumule les notions validées sur plusieurs runs d'une séance en conservant la provenance.
    Accumulate {
        #[arg(long)]
        session: Option<String>,
        #[arg(long = "run")]
        runs: Vec<String>,
    },
    /// Crée une notion canonique manuelle.
    New(TopicNewArgs),
    /// Renomme une notion et conserve l'ancien nom comme alias.
    Rename {
        reference: String,
        name: String,
        #[arg(long)]
        course: Option<String>,
    },
    /// Fusionne une notion source dans une notion cible du même cours.
    Merge {
        source: String,
        target: String,
        #[arg(long)]
        course: Option<String>,
    },
    /// Ajoute une relation orientée entre deux notions du même cours.
    Relate {
        source: String,
        target: String,
        /// related_to, prerequisite_of, part_of ou contrasts_with.
        #[arg(long)]
        kind: String,
        #[arg(long)]
        course: Option<String>,
    },
    /// Liste les relations entrantes et sortantes d'une notion.
    Relations {
        reference: String,
        #[arg(long)]
        course: Option<String>,
    },
    /// Associe une notion à une séance ou à une ressource.
    Attach(TopicTargetArgs),
    /// Retire une association sans supprimer la notion.
    Detach(TopicTargetArgs),
    /// Propose des rattachements de topics pour une séance avec le fournisseur IA configuré.
    Suggest {
        /// Séance cible ; sinon séance active ou séance unique du contexte.
        session: Option<String>,
        #[arg(long)]
        provider: Option<String>,
        #[arg(long)]
        model: Option<String>,
    },
    /// Liste les suggestions en attente ou déjà décidées.
    Suggestions {
        #[arg(long)]
        course: Option<String>,
        /// pending, accepted ou rejected.
        #[arg(long)]
        state: Option<String>,
    },
    /// Accepte une suggestion et crée/associe le topic si nécessaire.
    Accept { reference: String },
    /// Rejette une suggestion sans modifier la taxonomie.
    Reject { reference: String },
}

#[derive(Debug, Args)]
pub(crate) struct TopicNewArgs {
    pub(crate) name: String,
    /// Cours propriétaire ; à défaut, cours courant ou cours unique de l'année active.
    #[arg(long)]
    pub(crate) course: Option<String>,
    /// Topic parent facultatif, obligatoirement du même cours.
    #[arg(long)]
    pub(crate) parent: Option<String>,
    /// Alias de recherche ; l'option peut être répétée.
    #[arg(long = "alias", action = clap::ArgAction::Append)]
    pub(crate) aliases: Vec<String>,
    /// Description courte de la notion.
    #[arg(long)]
    pub(crate) description: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct TopicTargetArgs {
    pub(crate) topic: String,
    /// Séance cible ; défaut : séance active ; exclusif avec --material.
    #[arg(long, conflicts_with = "material")]
    pub(crate) session: Option<String>,
    /// Ressource cible ; exclusif avec --session.
    #[arg(long, conflicts_with = "session")]
    pub(crate) material: Option<String>,
}
