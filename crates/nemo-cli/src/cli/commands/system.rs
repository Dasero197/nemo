use clap::{Args, Subcommand};
use nemo_app::JobState;
use std::path::PathBuf;

#[derive(Debug, Args)]
pub(crate) struct SetupArgs {
    /// Fuseau horaire IANA du nouveau vault ; les vaults existants conservent le leur.
    #[arg(long)]
    pub(crate) timezone: Option<String>,
    /// Type de fournisseur IA à configurer (anthropic, gemini, openai, openai-compatible, ollama, llama-cpp).
    #[arg(
        long,
        requires = "model",
        conflicts_with = "skip_provider",
        value_parser = super::values::provider_kind()
    )]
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
    /// Fait du profil configuré le défaut de chacune de ses capacités.
    #[arg(long, requires = "provider")]
    pub(crate) default_provider: bool,
    /// Ignore l'étape facultative de configuration d'un fournisseur IA.
    #[arg(long, conflicts_with_all = ["provider", "model", "provider_id", "base_url", "api_key_env", "default_provider"])]
    pub(crate) skip_provider: bool,
    /// Section à configurer, option répétable ; sans elle, toutes les sections.
    /// Hors terminal, seules vault et ai s'appliquent, avec les options ci-dessus.
    #[arg(long = "section", value_enum, action = clap::ArgAction::Append)]
    pub(crate) sections: Vec<SetupSectionArg>,
}

/// Section de `nemo setup`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum SetupSectionArg {
    /// Emplacement du vault et fuseau horaire.
    Vault,
    /// Fournisseur IA : connexion, clé, modèles et profil par défaut.
    Ai,
    /// Transcription : moteur, langue et modèle.
    Transcription,
    /// Préparation audio : débruitage vocal.
    Audio,
    /// Documents : OCR des PDF scannés et création de PDF.
    Documents,
    /// Première année et premier cours.
    FirstCourse,
}

impl SetupSectionArg {
    pub(crate) const ALL: [Self; 6] = [
        Self::Vault,
        Self::Ai,
        Self::Transcription,
        Self::Audio,
        Self::Documents,
        Self::FirstCourse,
    ];
}

#[derive(Debug, Args)]
pub(crate) struct GuideArgs {
    /// Page à afficher seule : bienvenue, vault, organisation, fonctions, quotidien ou aide.
    pub(crate) page: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct OnboardingArgs {
    /// Recommence l'accueil depuis le guide, même s'il a déjà été suivi ou interrompu.
    #[arg(long)]
    pub(crate) restart: bool,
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
    /// Contrôle en plus l'empreinte de chaque original et les dossiers inconnus de la base (lecture complète des fichiers).
    #[arg(long)]
    pub(crate) full: bool,
}

#[derive(Debug, Args)]
pub(crate) struct DepsArgs {
    #[command(subcommand)]
    pub(crate) command: DepsCommand,
}

/// `nemo deps` télécharge et entretient tout ce que Nemo installe, rangé par
/// domaine ; les réglages qui s'en servent vivent dans `nemo config`.
#[derive(Debug, Subcommand)]
#[command(rename_all = "kebab-case")]
pub(crate) enum DepsCommand {
    /// Vue d'ensemble : outils, modèles ASR et débruiteurs vocaux, avec leur état.
    List,
    /// Vérifie hors ligne l'intégrité de ce que Nemo a installé : outils, modèles, débruiteurs.
    Verify,
    /// Retire les anciennes versions et préparations des ressources gérées par Nemo.
    Prune,
    /// Outils externes : FFmpeg, moteurs ASR, Typst, Tesseract, Node…
    Tools {
        #[command(subcommand)]
        command: DepsToolsCommand,
    },
    /// Modèles de transcription des moteurs locaux (faster-whisper, whisper.cpp).
    AsrModels {
        #[command(subcommand)]
        command: super::AsrModelCommand,
    },
    /// Débruiteurs vocaux : modèles RNNoise et exécutable DeepFilterNet.
    VoiceEnhancement {
        #[command(subcommand)]
        command: DepsVoiceEnhancementCommand,
    },
    #[command(hide = true)]
    Install(MovedArgs),
    #[command(hide = true)]
    Remove(MovedArgs),
    #[command(hide = true)]
    Upgrade(MovedArgs),
}

#[derive(Debug, Subcommand)]
pub(crate) enum DepsToolsCommand {
    /// Liste les outils, leur statut et les méthodes de résolution connues.
    List,
    /// Installe les outils manquants après affichage du plan.
    Install {
        /// Outils à installer, avec leurs prérequis (identifiants de `nemo deps tools list --json`,
        /// par exemple typst ou tesseract).
        #[arg(
            value_name = "OUTIL",
            conflicts_with_all = ["needed", "all"],
            value_parser = super::values::tool()
        )]
        resources: Vec<String>,
        /// Installe les outils requis par les fonctionnalités disponibles.
        #[arg(long, required_unless_present_any = ["all", "resources"], conflicts_with = "all")]
        needed: bool,
        /// Installe aussi les outils optionnels.
        #[arg(long)]
        all: bool,
    },
    /// Met à jour les outils installés par Nemo vers la version du catalogue.
    Upgrade {
        /// Outils à mettre à jour ; tous ceux installés par Nemo si omis.
        #[arg(value_parser = super::values::tool())]
        resources: Vec<String>,
    },
    /// Supprime un outil installé par Nemo, ou tous (jamais un paquet système).
    Remove {
        /// Identifiant de l'outil, tel qu'affiché par `nemo deps tools list --json`.
        #[arg(
            required_unless_present = "all",
            conflicts_with = "all",
            value_parser = super::values::tool()
        )]
        resource: Option<String>,
        /// Supprime tous les outils installés par Nemo (modèles et débruiteurs restent).
        #[arg(long)]
        all: bool,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum DepsVoiceEnhancementCommand {
    /// Affiche l'état des débruiteurs vocaux et de leurs ressources.
    List,
    /// Installe ou met à jour les ressources d'un débruiteur (téléchargements épinglés et vérifiés).
    Install {
        /// Débruiteur : rnnoise ou deep-filter
        #[arg(value_enum)]
        method: super::VoiceEnhancementArg,
        /// Installe la copie épinglée de Nemo même si un deep-filter du système est déjà présent (deep-filter seulement)
        #[arg(long)]
        managed: bool,
    },
    /// Supprime les ressources d'un débruiteur installées par Nemo.
    Remove {
        /// Débruiteur : rnnoise ou deep-filter
        #[arg(value_enum)]
        method: super::VoiceEnhancementArg,
    },
}

// Arguments d'une commande déplacée, capturés tels quels pour nommer la
// nouvelle commande équivalente. Le texte ci-dessous sert d'aide à l'ancienne forme.
/// Commande déplacée : lance-la avec ses arguments pour obtenir la commande qui la remplace.
#[derive(Debug, Args)]
pub(crate) struct MovedArgs {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true, hide = true)]
    pub(crate) args: Vec<String>,
}

#[derive(Debug, Args)]
pub(crate) struct BackupArgs {
    #[command(subcommand)]
    pub(crate) command: Option<BackupCommand>,
    /// Exclut explicitement les fichiers médias d'origine et les dérivations audio.
    #[arg(long)]
    pub(crate) exclude_media: bool,
    /// Exclut les originaux confidentiels et leurs dérivations audio.
    #[arg(long)]
    pub(crate) exclude_sensitive: bool,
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
        /// Sauvegarde du vault : référence courte (celle de `nemo backup list`), UUID complet ou préfixe d'au moins 8 caractères
        reference: String,
    },
    /// Prévisualise ou applique une rétention de sauvegardes vérifiées.
    Prune {
        /// Nombre de sauvegardes vérifiées à garder (au moins une est toujours protégée).
        #[arg(long, value_parser = clap::value_parser!(u8).range(1..=100), default_value_t = 5)]
        keep: u8,
    },
    /// Retire une sauvegarde locale en protégeant la plus récente vérifiée.
    Remove {
        /// Référence affichée par `nemo backup list`.
        reference: String,
    },
}

#[derive(Debug, Args)]
pub(crate) struct RestoreArgs {
    /// Chemin du dossier de sauvegarde (contenant manifest.json et payload/) ou référence affichée par `nemo backup list`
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
pub(crate) struct SearchArgs {
    /// Termes à rechercher ; tous doivent correspondre. Casse, accents et fautes légères sont ignorés.
    #[arg(required = true, num_args = 1..)]
    pub(crate) terms: Vec<String>,
    /// Types cherchés, séparés par des virgules ; défaut : tous les types.
    #[arg(long = "type", value_enum, value_delimiter = ',')]
    pub(crate) kinds: Vec<SearchKindArg>,
    /// Page à afficher, à partir de 1.
    #[arg(long, default_value_t = 1, value_parser = parse_search_page)]
    pub(crate) page: usize,
    /// Nombre de résultats par page (1 à 100).
    #[arg(
        long,
        default_value_t = nemo_config::defaults().cli.search_limit,
        value_parser = parse_search_limit
    )]
    pub(crate) limit: usize,
    /// Fait du résultat numéro N le contexte de travail ; sans N, choix interactif dans la page.
    // `Some(None)` : l'option est donnée sans numéro.
    #[arg(long = "use", value_name = "N", num_args = 0..=1, value_parser = parse_search_rank)]
    pub(crate) use_result: Option<Option<usize>>,
}

/// Plafond de `--limit`, identique à celui de la recherche.
const MAX_SEARCH_LIMIT: usize = 100;

fn parse_positive(value: &str) -> Option<usize> {
    value.trim().parse::<usize>().ok().filter(|number| *number >= 1)
}

fn parse_search_page(value: &str) -> Result<usize, String> {
    parse_positive(value).ok_or_else(|| {
        "--page doit être un entier à partir de 1 (les pages sont numérotées dès 1)".to_owned()
    })
}

fn parse_search_limit(value: &str) -> Result<usize, String> {
    parse_positive(value)
        .filter(|number| *number <= MAX_SEARCH_LIMIT)
        .ok_or_else(|| format!("--limit doit être un entier compris entre 1 et {MAX_SEARCH_LIMIT}"))
}

fn parse_search_rank(value: &str) -> Result<usize, String> {
    parse_positive(value).ok_or_else(|| {
        "--use attend le numéro d'un résultat, numérotés à partir de 1 ; sans numéro, il propose le choix dans un terminal"
            .to_owned()
    })
}

/// Type d'élément cherché par `nemo search`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum SearchKindArg {
    /// Années académiques.
    Year,
    /// Cours.
    Course,
    /// Séances.
    Session,
    /// Documents (PDF, images, textes…).
    Document,
    /// Ressources audio.
    Audio,
    /// Texte indexé des documents, transcriptions et notes.
    Content,
}

impl From<SearchKindArg> for nemo_app::SearchKind {
    fn from(kind: SearchKindArg) -> Self {
        match kind {
            SearchKindArg::Year => Self::Year,
            SearchKindArg::Course => Self::Course,
            SearchKindArg::Session => Self::Session,
            SearchKindArg::Document => Self::Document,
            SearchKindArg::Audio => Self::Audio,
            SearchKindArg::Content => Self::Content,
        }
    }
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
    /// Indique la commande qui relance un job échoué ou interrompu (aucun job n'est remis en file).
    Retry {
        /// Jobs : identifiant complet ou préfixe
        #[arg(value_name = "JOB", required = true, num_args = 1..)]
        references: Vec<String>,
    },
    /// Annule un ou plusieurs jobs en attente ou en cours
    ///
    /// Une extraction PDF s'arrête à la fin de la page en cours. Une normalisation audio ou
    /// une transcription arrête FFmpeg et Whisper ; une transcription distante s'arrête après
    /// le morceau en cours d'envoi, sans en demander d'autre. Aucun résultat partiel n'est
    /// enregistré ; les morceaux déjà reçus d'une transcription distante sont conservés. Un
    /// digest s'arrête aussitôt ; le fournisseur peut quand même facturer l'appel déjà parti.
    Cancel {
        /// Jobs : identifiant complet ou préfixe
        #[arg(value_name = "JOB", required = true, num_args = 1..)]
        references: Vec<String>,
    },
}
