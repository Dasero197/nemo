use clap::{Args, Subcommand};

#[derive(Debug, Subcommand)]
pub(crate) enum TopicAliasCommand {
    /// Ajoute un alias à une notion (32 au plus ; au-delà, retire-en un d'abord).
    Add {
        /// Notion : nom, slug, alias, identifiant complet ou court
        reference: String,
        /// Alias à ajouter
        alias: String,
        /// Cours cible ; sinon cours courant ou cours unique de l'année active
        #[arg(long)]
        course: Option<String>,
    },
    /// Retire un alias d'une notion (le nom et le slug ne se retirent pas).
    Remove {
        /// Notion : nom, slug, alias, identifiant complet ou court
        reference: String,
        /// Alias à retirer
        alias: String,
        /// Cours cible ; sinon cours courant ou cours unique de l'année active
        #[arg(long)]
        course: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum TopicsCommand {
    /// Liste les notions du cours courant ou de --course.
    List {
        /// Cours cible ; sinon cours courant ou cours unique de l'année active
        #[arg(long)]
        course: Option<String>,
    },
    /// Signale les doublons exacts ou formulations similaires sans les supprimer.
    Compare {
        /// Cours cible ; sinon cours courant ou cours unique de l'année active
        #[arg(long)]
        course: Option<String>,
    },
    /// Accumule les notions validées sur plusieurs runs d'une séance en conservant la provenance.
    Accumulate {
        /// Référence de séance ; sinon contexte courant ou séance unique du contexte
        #[arg(long)]
        session: Option<String>,
        /// Run à inclure (préfixe d'identifiant) ; option répétable ; absent, tous les runs de la séance
        #[arg(long = "run")]
        runs: Vec<String>,
    },
    /// Crée une notion canonique manuelle.
    New(TopicNewArgs),
    /// Renomme une notion et conserve l'ancien nom comme alias.
    Rename {
        /// Notion : nom, slug, alias, identifiant complet ou court
        reference: String,
        /// Nouveau nom ; l'ancien est conservé comme alias
        name: String,
        /// Cours cible ; sinon cours courant ou cours unique de l'année active
        #[arg(long)]
        course: Option<String>,
    },
    /// Fusionne une notion source dans une notion cible du même cours.
    Merge {
        /// Notion absorbée : nom, slug, alias, identifiant complet ou court
        source: String,
        /// Notion conservée : nom, slug, alias, identifiant complet ou court
        target: String,
        /// Cours cible ; sinon cours courant ou cours unique de l'année active
        #[arg(long)]
        course: Option<String>,
    },
    /// Ajoute une relation orientée entre deux notions du même cours.
    Relate {
        /// Notion d'origine de la relation : nom, slug, alias, identifiant complet ou court
        source: String,
        /// Notion de destination de la relation : nom, slug, alias, identifiant complet ou court
        target: String,
        /// related_to, prerequisite_of, part_of ou contrasts_with.
        #[arg(long, value_parser = super::values::topic_relation_kind())]
        kind: String,
        /// Cours cible ; sinon cours courant ou cours unique de l'année active
        #[arg(long)]
        course: Option<String>,
    },
    /// Retire une relation orientée entre deux notions du même cours.
    Unrelate {
        /// Notion d'origine de la relation : nom, slug, alias, identifiant complet ou court
        source: String,
        /// Notion de destination de la relation : nom, slug, alias, identifiant complet ou court
        target: String,
        /// related_to, prerequisite_of, part_of ou contrasts_with.
        #[arg(long, value_parser = super::values::topic_relation_kind())]
        kind: String,
        /// Cours cible ; sinon cours courant ou cours unique de l'année active
        #[arg(long)]
        course: Option<String>,
    },
    /// Gère les alias d'une notion.
    Alias {
        #[command(subcommand)]
        command: TopicAliasCommand,
    },
    /// Liste les relations entrantes et sortantes d'une notion.
    Relations {
        /// Notion : nom, slug, alias, identifiant complet ou court
        reference: String,
        /// Cours cible ; sinon cours courant ou cours unique de l'année active
        #[arg(long)]
        course: Option<String>,
    },
    /// Associe une notion à une séance ou à une ressource.
    Attach(TopicTargetArgs),
    /// Retire une association sans supprimer la notion.
    Detach(TopicTargetArgs),
    /// Propose des rattachements de topics pour une séance ; sur des entrées identiques,
    /// renvoie les suggestions précédentes sans appel IA (`--recompute` pour recalculer).
    Suggest {
        /// Séance cible ; sinon séance active ou séance unique du contexte.
        session: Option<String>,
        /// Profil fournisseur ; défaut : fournisseur `text_generation` sélectionné.
        #[arg(long)]
        provider: Option<String>,
        /// Modèle attendu ; doit correspondre à celui du profil.
        #[arg(long)]
        model: Option<String>,
        /// Recalcule même si les entrées sont identiques ; une proposition de même cible
        /// remplace la suggestion encore en attente.
        #[arg(long)]
        recompute: bool,
    },
    /// Liste les suggestions en attente ou déjà décidées.
    Suggestions {
        /// Cours cible ; sinon cours courant ou cours unique de l'année active
        #[arg(long)]
        course: Option<String>,
        /// pending, accepted ou rejected.
        #[arg(long, value_parser = super::values::topic_suggestion_state())]
        state: Option<String>,
    },
    /// Accepte une ou plusieurs suggestions et crée/associe le topic si nécessaire.
    Accept {
        /// Suggestions : identifiant complet ou court
        #[arg(value_name = "SUGGESTION", required = true, num_args = 1..)]
        references: Vec<String>,
    },
    /// Rejette une ou plusieurs suggestions sans modifier la taxonomie.
    Reject {
        /// Suggestions : identifiant complet ou court
        #[arg(value_name = "SUGGESTION", required = true, num_args = 1..)]
        references: Vec<String>,
    },
}

#[derive(Debug, Args)]
pub(crate) struct TopicNewArgs {
    /// Nom de la notion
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
    /// Notion : nom, slug, alias, identifiant complet ou court
    pub(crate) topic: String,
    /// Séance cible ; défaut : séance active ; exclusif avec --material.
    #[arg(long, conflicts_with = "material")]
    pub(crate) session: Option<String>,
    /// Ressource cible ; exclusif avec --session.
    #[arg(long, conflicts_with = "session")]
    pub(crate) material: Option<String>,
}
