use clap::{Args, Subcommand};
use nemo_app::JobState;
use std::path::PathBuf;

#[derive(Debug, Args)]
pub(crate) struct SetupArgs {
    /// Fuseau horaire IANA du nouveau vault ; les vaults existants conservent le leur.
    #[arg(long)]
    pub(crate) timezone: Option<String>,
    /// Type de fournisseur IA à configurer (anthropic, gemini, openai, openai-compatible, ollama, llama-cpp).
    #[arg(long, requires = "model", conflicts_with = "skip_provider")]
    pub(crate) provider: Option<String>,
    /// Identifiant exact du modèle à utiliser.
    #[arg(long, requires = "provider")]
    pub(crate) model: Option<String>,
    /// Identifiant local du profil ; défaut : `<provider>-main`.
    #[arg(long, requires = "provider")]
    pub(crate) provider_id: Option<String>,
    /// URL racine personnalisée ; sinon l'URL recommandée du type choisi.
    #[arg(long, requires = "provider")]
    pub(crate) base_url: Option<String>,
    /// Nom de la variable d'environnement contenant la clé API, jamais la clé elle-même.
    #[arg(long, requires = "provider")]
    pub(crate) api_key_env: Option<String>,
    /// Sélectionne le profil configuré comme défaut pour les digests.
    #[arg(long, requires = "provider")]
    pub(crate) default_provider: bool,
    /// Ignore l'étape facultative de configuration d'un fournisseur IA.
    #[arg(long, conflicts_with_all = ["provider", "model", "provider_id", "base_url", "api_key_env", "default_provider"])]
    pub(crate) skip_provider: bool,
}

#[derive(Debug, Args)]
pub(crate) struct DiscoverArgs {
    /// Limite l'arbre à une commande ou un chemin imbriqué (ex. `digest.runs.list`).
    /// Les segments peuvent aussi être séparés par des espaces ou `/`.
    #[arg(long)]
    pub(crate) command: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct InitArgs {
    /// Fuseau horaire IANA (défaut : Africa/Porto-Novo).
    #[arg(long)]
    pub(crate) timezone: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct DoctorArgs {
    /// Ajoute une entrée informative sans lancer de benchmark ni de traitement lourd.
    #[arg(long)]
    pub(crate) full: bool,
}

#[derive(Debug, Args)]
pub(crate) struct DepsArgs {
    #[command(subcommand)]
    pub(crate) command: DepsCommand,
}

#[derive(Debug, Subcommand)]
pub(crate) enum DepsCommand {
    /// Liste les dépendances, leur statut et les méthodes de résolution connues.
    List,
    /// Installe les dépendances manquantes après affichage du plan.
    Install {
        /// Installe les dépendances requises par les fonctionnalités disponibles.
        #[arg(long, required_unless_present = "all", conflicts_with = "all")]
        needed: bool,
        /// Installe aussi les dépendances optionnelles.
        #[arg(long)]
        all: bool,
    },
}

#[derive(Debug, Args)]
pub(crate) struct BackupArgs {
    #[command(subcommand)]
    pub(crate) command: Option<BackupCommand>,
    /// Exclut explicitement les fichiers médias d'origine et les dérivations audio.
    #[arg(long)]
    pub(crate) exclude_media: bool,
    /// Relit indépendamment le manifest et vérifie les empreintes après la copie.
    #[arg(long)]
    pub(crate) verify: bool,
}

#[derive(Debug, Subcommand)]
pub(crate) enum BackupCommand {
    /// Liste les sauvegardes du vault sans recalculer leurs empreintes.
    List,
    /// Vérifie le manifest, les SHA-256 et l'inventaire d'une sauvegarde.
    Verify {
        /// Sauvegarde du vault : UUID complet ou préfixe d'au moins 8 caractères
        reference: String,
    },
}

#[derive(Debug, Args)]
pub(crate) struct RestoreArgs {
    /// Chemin du dossier de sauvegarde (contenant manifest.json et payload/).
    pub(crate) backup_path: PathBuf,
    /// Nouveau dossier de destination ; il doit ne pas exister.
    #[arg(long = "to")]
    pub(crate) destination: PathBuf,
    /// Vérifie manifest, empreintes, configuration, migrations et index sans créer la destination.
    #[arg(long)]
    pub(crate) dry_run: bool,
}

#[derive(Debug, Args)]
pub(crate) struct StatusArgs {
    /// Filtre les informations sur un cours.
    #[arg(long)]
    pub(crate) course: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct FindArgs {
    /// Termes à rechercher (tous les termes doivent correspondre).
    pub(crate) query: String,
    /// Nombre maximal de résultats (1 à 100).
    #[arg(long, default_value_t = nemo_config::defaults().cli.find_limit)]
    pub(crate) limit: usize,
}

#[derive(Debug, Subcommand)]
pub(crate) enum IndexCommand {
    /// Reconstruit l'index FTS5 depuis ses documents canoniques.
    Rebuild,
}

#[derive(Debug, Args)]
pub(crate) struct JobsListArgs {
    /// Filtre les jobs par état.
    #[arg(long)]
    pub(crate) state: Option<JobState>,
    /// Nombre maximal de jobs (1 à 100).
    #[arg(long, default_value_t = nemo_config::defaults().cli.jobs_list_limit)]
    pub(crate) limit: usize,
}
#[derive(Debug, Subcommand)]
pub(crate) enum JobsCommand {
    /// Liste les jobs récents.
    List(JobsListArgs),
    /// Affiche un job et son historique de tentatives.
    Show {
        /// Job : identifiant complet ou préfixe
        reference: String,
    },
    /// Remet en file un job échoué ou interrompu.
    Retry {
        /// Job : identifiant complet ou préfixe
        reference: String,
    },
    /// Annule un job en attente ou en cours.
    Cancel {
        /// Job : identifiant complet ou préfixe
        reference: String,
    },
}
