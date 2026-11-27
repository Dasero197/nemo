use super::*;

#[derive(Debug, Parser)]
#[command(name = "nemo", version, about = "Assistant académique local-first", long_about = None)]
pub(crate) struct Cli {
    /// Chemin du vault Nemo (défaut : répertoire de données utilisateur).
    #[arg(long, global = true, env = "NEMO_VAULT")]
    pub(crate) vault: Option<PathBuf>,
    /// Produit une sortie JSON destinée aux scripts.
    #[arg(long, global = true)]
    pub(crate) json: bool,
    /// Réduit les messages du terminal aux avertissements et erreurs ; les logs restent archivés.
    #[arg(long, global = true, conflicts_with_all = ["info", "debug"])]
    pub(crate) quiet: bool,
    /// Affiche aussi les journaux INFO sur stderr (ils sont toujours archivés).
    #[arg(long, global = true, conflicts_with = "debug")]
    pub(crate) info: bool,
    /// Affiche les journaux DEBUG et active le niveau DEBUG dans le fichier journal.
    #[arg(long, global = true, conflicts_with = "quiet")]
    pub(crate) debug: bool,
    /// Interdit les questions interactives ; les paramètres requis doivent être fournis.
    #[arg(long, global = true)]
    pub(crate) no_interactive: bool,
    /// Confirme les opérations qui affichent un aperçu et demandent normalement un accord.
    #[arg(long, global = true)]
    pub(crate) yes: bool,
    #[command(subcommand)]
    pub(crate) command: Command,
}

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Configure Nemo pas à pas (vault, fuseau horaire et fournisseur IA facultatif).
    Setup(SetupArgs),
    /// Découvre récursivement toutes les commandes, options et contraintes.
    Discover(DiscoverArgs),
    /// Initialise un nouveau vault.
    Init(InitArgs),
    /// Gestion des années académiques.
    Year {
        #[command(subcommand)]
        command: YearCommand,
    },
    /// Gestion des cours/matières.
    Course {
        #[command(subcommand)]
        command: CourseCommand,
    },
    /// Gestion des séances (occurrences de cours).
    Session {
        #[command(subcommand)]
        command: SessionCommand,
    },
    /// Consulte et gère le contexte académique courant.
    Context {
        #[command(subcommand)]
        command: ContextCommand,
    },
    /// Import de fichiers sources dans la bibliothèque d'un cours.
    Ingest {
        #[command(subcommand)]
        command: IngestCommand,
    },
    /// Gestion des ressources et de leurs associations aux séances.
    Doc {
        #[command(subcommand)]
        command: DocCommand,
    },
    /// Inspecte et prépare les ressources audio locales.
    Audio {
        #[command(subcommand)]
        command: AudioCommand,
    },
    /// Transcrit une ressource audio importée avec Whisper local.
    Transcribe(TranscribeArgs),
    /// Extrait le texte natif d'un PDF, avec OCR facultatif.
    Extract(ExtractArgs),
    /// Recherche dans les notes et contenus textuels indexés.
    Find(FindArgs),
    /// Maintenance de l'index de recherche local.
    Index {
        #[command(subcommand)]
        command: IndexCommand,
    },
    /// Prépare et génère les digests de cours.
    Digest {
        #[command(subcommand)]
        command: DigestCommand,
    },
    /// Inspecte et reprend les opérations IA persistantes communes.
    Ai {
        #[command(subcommand)]
        command: AiCommand,
    },
    /// Consulte, corrige, approuve ou adopte les éléments d'un digest.
    Review(ReviewArgs),
    /// Compare les runs digest immuables d'une même séance.
    Runs {
        #[command(subcommand)]
        command: RunsCommand,
    },
    /// Gère la taxonomie des notions et leurs associations.
    Topics {
        #[command(subcommand)]
        command: TopicsCommand,
    },
    /// Gère la banque de questions et ses versions immuables.
    Questions {
        #[command(subcommand)]
        command: QuestionsCommand,
    },
    /// Démarre, reprend, consulte et exporte les quiz.
    Quiz(QuizArgs),
    /// Affiche les statistiques locales.
    Stats(StatsArgs),
    /// Revue humaine itérative.
    #[command(alias = "iterate")]
    Iter {
        #[command(subcommand)]
        command: Option<IterCommand>,
    },
    /// Consulte et corrige les transcriptions approuvées.
    Transcript {
        #[command(subcommand)]
        command: TranscriptCommand,
    },
    /// Compile un document PDF ou consulte le catalogue de construction.
    #[command(subcommand_precedence_over_arg = true)]
    Build {
        #[command(subcommand)]
        command: Option<PdfBuildCommand>,
        #[command(flatten)]
        args: PdfBuildArgs,
    },
    /// Gère les thèmes PDF Typst.
    Pdf {
        #[command(subcommand)]
        command: PdfCommand,
    },
    /// Consulte et pilote les traitements enregistrés.
    Jobs {
        #[command(subcommand)]
        command: JobsCommand,
    },
    /// Crée, liste et vérifie les sauvegardes.
    Backup(BackupArgs),
    /// Prévalide ou restaure un snapshot.
    Restore(RestoreArgs),
    /// Consulte et gère l'historique Git du vault.
    History(history::HistoryArgs),
    /// Configuration utilisateur et configuration du vault.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// Ouvre une ressource Nemo par identifiant ou un chemin (syntaxe historique).
    Open {
        /// Identifiant court/complet d'une ressource Nemo ou chemin existant.
        target: String,
    },
    /// Diagnostique l'environnement et le vault.
    Doctor(DoctorArgs),
    /// Vue locale de la journée.
    Today,
}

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
    /// Ajoute les diagnostics non bloquants des outils spécialisés.
    #[arg(long)]
    pub(crate) full: bool,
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
    Verify { reference: String },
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

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum AudioEnhancementArg {
    Passthrough,
    Speech,
    Broadcast,
}

impl From<AudioEnhancementArg> for AudioEnhancementPreset {
    fn from(value: AudioEnhancementArg) -> Self {
        match value {
            AudioEnhancementArg::Passthrough => Self::Passthrough,
            AudioEnhancementArg::Speech => Self::Speech,
            AudioEnhancementArg::Broadcast => Self::Broadcast,
        }
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum AudioCommand {
    /// Liste les périphériques d'entrée audio locaux.
    Devices,
    /// Liste les ressources audio persistées.
    List {
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        course: Option<String>,
        #[arg(long)]
        year: Option<String>,
    },
    /// Affiche les métadonnées et l'état de traitement d'une ressource audio.
    Show {
        audio_id: String,
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        course: Option<String>,
        #[arg(long)]
        year: Option<String>,
    },
    /// Inspecte les flux et métadonnées audio d'une ressource importée.
    Inspect { reference: String },
    /// Ouvre l'original ou la dernière dérivation normalisée dans l'application système.
    Play {
        reference: String,
        /// Ouvre la dernière dérivation WAV normalisée au lieu du fichier original.
        #[arg(long)]
        normalized: bool,
    },
    /// Prépare une dérivation WAV PCM 16 kHz mono pour l'ASR sans modifier l'original.
    Normalize {
        reference: String,
        /// Chaîne déterministe appliquée avant la conversion mono 16 kHz.
        #[arg(long, value_enum, default_value = nemo_config::defaults().cli.audio_enhancement.as_str())]
        enhance: AudioEnhancementArg,
        /// Ouvre la dérivation produite avec l'application système.
        #[arg(long)]
        open: bool,
    },
}

#[derive(Debug, Args)]
pub(crate) struct TranscribeArgs {
    /// Référence de la ressource audio importée.
    pub(crate) reference: String,
    /// Fichier modèle GGML ; à défaut, default `transcription.model` ou NEMO_WHISPER_MODEL.
    #[arg(long)]
    pub(crate) model: Option<PathBuf>,
    /// Langue parlée : auto, fr, en, pt, etc. ; sinon default puis auto.
    #[arg(long)]
    pub(crate) language: Option<String>,
    /// Nombre de threads CPU (1 à 64) ; sinon default puis 4.
    #[arg(long)]
    pub(crate) threads: Option<usize>,
    /// Contexte initial facultatif transmis à Whisper (400 caractères max après composition).
    #[arg(long)]
    pub(crate) prompt: Option<String>,
    /// Fichier UTF-8 contenant un terme du lexique par ligne.
    #[arg(long)]
    pub(crate) lexicon: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub(crate) struct ExtractArgs {
    /// Référence d'une ressource PDF importée.
    pub(crate) reference: String,
    /// Active l'OCR complémentaire des images intégrées et des pages à texte natif très faible.
    #[arg(long, conflicts_with = "no_ocr")]
    pub(crate) ocr: bool,
    /// Désactive l'OCR même si un default l'active.
    #[arg(long)]
    pub(crate) no_ocr: bool,
    /// Langues Tesseract ; à défaut, surcharge utilisateur puis valeur livrée dans defaults.json.
    #[arg(long)]
    pub(crate) ocr_languages: Option<String>,
    /// Exporte vers un nouveau fichier ; un fichier existant n'est jamais écrasé.
    #[arg(long)]
    pub(crate) output: Option<PathBuf>,
    /// Ouvre l'extraction dans l'application système.
    #[arg(long)]
    pub(crate) open: bool,
}

#[derive(Debug, Args)]
pub(crate) struct PdfBuildArgs {
    /// Référence d'une séance ; sinon contexte courant ou séance unique du contexte.
    pub(crate) session: Option<String>,
    /// Run Digest précis ; absent, le dernier run valide de la séance est utilisé.
    #[arg(long)]
    pub(crate) run: Option<String>,
    /// Format demandé : pdf pour compiler, typst pour écrire la source.
    #[arg(long, value_enum, default_value = nemo_config::defaults().cli.pdf_build_format.as_str())]
    pub(crate) format: PdfBuildFormat,
    /// Profil pédagogique ; défaut : understanding.
    #[arg(long, value_enum, default_value = nemo_config::defaults().cli.pdf_build_profile.as_str())]
    pub(crate) profile: PdfBuildProfile,
    /// Catégories à inclure à la place du profil.
    #[arg(long, conflicts_with = "exclude")]
    pub(crate) include: Option<String>,
    /// Ressource source à conserver dans le document ; l'option peut être répétée.
    #[arg(long = "resource", alias = "material", action = clap::ArgAction::Append)]
    pub(crate) resources: Vec<String>,
    /// Catégories à retirer du profil.
    #[arg(long, conflicts_with = "include")]
    pub(crate) exclude: Option<String>,
    /// Variante de contenu à sélectionner sans modifier le contenu canonique.
    #[arg(long, value_enum, default_value = nemo_config::defaults().cli.pdf_detail_level.as_str())]
    pub(crate) detail_level: PdfBuildDetailLevel,
    /// Ouvre le fichier produit avec l'application système associée.
    #[arg(long)]
    pub(crate) open: bool,
    /// Écrit un nouveau fichier de sortie ; sans cette option, un nom Nemo unique est choisi.
    #[arg(long, requires = "format")]
    pub(crate) output: Option<PathBuf>,
    /// Thème personnalisé installé via `nemo pdf theme init`.
    #[arg(long, conflicts_with = "theme_file")]
    pub(crate) theme: Option<String>,
    /// Charge un thème TOML local sans template personnalisé.
    #[arg(long, requires = "format", conflicts_with = "theme")]
    pub(crate) theme_file: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum PdfBuildCommand {
    /// Liste les fichiers déjà construits et enregistrés pour un cours.
    ListBuilds {
        /// Référence du cours à inspecter.
        #[arg(long)]
        course: String,
    },
    /// Affiche le catalogue PDF d'une séance sans lancer de rendu.
    ListElements {
        /// Référence d'une séance ; sinon contexte courant ou séance unique du contexte.
        session: Option<String>,
        /// Run Digest précis ; absent, le dernier run valide de la séance est utilisé.
        #[arg(long)]
        run: Option<String>,
        /// Profil pédagogique utilisé pour présenter la sélection.
        #[arg(long, value_enum)]
        profile: Option<PdfBuildProfile>,
        /// Catégories à inclure à la place du profil.
        #[arg(long, conflicts_with = "exclude")]
        include: Option<String>,
        /// Catégories à retirer du profil.
        #[arg(long, conflicts_with = "include")]
        exclude: Option<String>,
        /// Ressource source à conserver dans le catalogue ; l'option peut être répétée.
        #[arg(long = "resource", alias = "material", action = clap::ArgAction::Append)]
        resources: Vec<String>,
        /// Variante de contenu à sélectionner sans modifier le contenu canonique.
        #[arg(long, value_enum)]
        detail_level: Option<PdfBuildDetailLevel>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PdfBuildCatalogRecord {
    pub(crate) schema_version: u32,
    pub(crate) artifact_kind: String,
    pub(crate) course_id: String,
    pub(crate) course_title: String,
    pub(crate) session_id: String,
    pub(crate) session_title: String,
    pub(crate) format: String,
    pub(crate) output_path: String,
    pub(crate) manifest_path: Option<String>,
    pub(crate) digest_run_reference: String,
    pub(crate) review_revision: u64,
    pub(crate) profile: String,
    pub(crate) detail_level: String,
    pub(crate) generated_at: String,
}

pub(crate) const PDF_BUILD_CATALOG_DIRECTORY: &str = ".nemo/exports/builds";
pub(crate) const MAX_PDF_BUILD_RECORD_BYTES: u64 = 64 * 1024;

#[derive(Debug, Subcommand)]
pub(crate) enum PdfCommand {
    /// Gère les thèmes Typst stockés dans la configuration utilisateur.
    Theme {
        #[command(subcommand)]
        command: PdfThemeCommand,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum PdfThemeCommand {
    /// Liste les thèmes installés.
    List,
    /// Crée un nouveau thème de départ sans écraser un thème existant.
    Init { name: String },
    /// Valide le thème et compile un document de fixture.
    Validate { name: String },
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub(crate) enum PdfBuildFormat {
    Pdf,
    Typst,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub(crate) enum PdfBuildProfile {
    Essential,
    Understanding,
    Practice,
    Exam,
    Complete,
}

impl From<PdfBuildProfile> for PdfProfile {
    fn from(value: PdfBuildProfile) -> Self {
        match value {
            PdfBuildProfile::Essential => Self::Essential,
            PdfBuildProfile::Understanding => Self::Understanding,
            PdfBuildProfile::Practice => Self::Practice,
            PdfBuildProfile::Exam => Self::Exam,
            PdfBuildProfile::Complete => Self::Complete,
        }
    }
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub(crate) enum PdfBuildDetailLevel {
    Compact,
    Standard,
    Detailed,
}

impl From<PdfBuildDetailLevel> for DetailLevel {
    fn from(value: PdfBuildDetailLevel) -> Self {
        match value {
            PdfBuildDetailLevel::Compact => Self::Compact,
            PdfBuildDetailLevel::Standard => Self::Standard,
            PdfBuildDetailLevel::Detailed => Self::Detailed,
        }
    }
}

#[derive(Debug, Args)]
pub(crate) struct TranscriptEditArgs {
    /// Référence du matériau audio ; pour compatibilité, le job peut précéder le run.
    pub(crate) reference: String,
    /// Référence courte ou complète du run Whisper (ancienne syntaxe job run).
    pub(crate) legacy_run_reference: Option<String>,
    /// Exécutable de l'éditeur ; sinon VISUAL puis EDITOR sont consultés.
    #[arg(long)]
    pub(crate) editor: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub(crate) enum TranscriptFormat {
    /// Texte lisible avec horodatages.
    Text,
    /// Sous-titres SubRip.
    Srt,
    /// Sous-titres WebVTT.
    Vtt,
    /// Objet JSON complet (brouillon courant et métadonnées de provenance).
    Json,
}

impl TranscriptFormat {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Srt => "srt",
            Self::Vtt => "vtt",
            Self::Json => "json",
        }
    }
}

#[derive(Debug, Args)]
pub(crate) struct TranscriptShowArgs {
    /// Référence du matériau audio ; pour compatibilité, le job peut précéder le run.
    pub(crate) reference: String,
    /// Référence courte ou complète du run Whisper (ancienne syntaxe job run).
    pub(crate) legacy_run_reference: Option<String>,
    /// Format d'affichage ou d'export.
    #[arg(long, value_enum, default_value = nemo_config::defaults().cli.transcript_format.as_str())]
    pub(crate) format: TranscriptFormat,
    /// Exporte vers un nouveau fichier ; un fichier existant n'est jamais écrasé.
    #[arg(long)]
    pub(crate) output: Option<PathBuf>,
    /// Ouvre le fichier exporté avec l'application système associée.
    #[arg(long)]
    pub(crate) open: bool,
}

#[derive(Debug, Subcommand)]
pub(crate) enum DigestCommand {
    /// Prépare les documents et transcriptions approuvées ; aucun LLM n'est appelé.
    Prepare(DigestPrepareArgs),
    /// Génère un digest avec le fournisseur configuré et conserve un run à relire.
    Run(DigestRunArgs),
    /// Liste les runs Map-Reduce disposant de checkpoints de reprise.
    Runs {
        #[command(subcommand)]
        command: DigestRunsCommand,
    },
    /// Reprend un run Map-Reduce interrompu dans une nouvelle tentative immuable.
    Resume(DigestResumeArgs),
    /// Explique le plan adaptatif avant génération.
    Plan(DigestPlanArgs),
    /// Estime les composants du prompt avant génération.
    Estimate(DigestEstimateArgs),
    /// Affiche l'usage enregistré d'un run.
    Usage(DigestUsageArgs),
    /// Inspecte une opération IA persistante et ses fichiers conservés.
    Inspect { operation_id: String },
    /// Rejoue les étapes locales de parsing/validation sans nouvel appel IA.
    Retry { operation_id: String },
    /// Applique une correction JSON puis rejoue la validation locale.
    Repair(DigestRepairArgs),
}

#[derive(Debug, Args)]
pub(crate) struct DigestRepairArgs {
    pub(crate) operation_id: String,
    /// Fichier JSON contenant les champs corrigés.
    #[arg(long)]
    pub(crate) file: PathBuf,
}

#[derive(Debug, Args)]
pub(crate) struct DigestUsageArgs {
    pub(crate) run_ref: String,
}

#[derive(Debug, Subcommand)]
pub(crate) enum AiCommand {
    /// Liste les opérations IA persistantes.
    List,
    /// Inspecte une opération, ses tentatives et ses fichiers conservés.
    Show { operation_id: String },
    /// Rejoue localement parsing et validation sans nouvel appel fournisseur.
    Retry { operation_id: String },
    /// Applique une correction JSON puis rejoue la validation locale.
    Repair {
        operation_id: String,
        #[arg(long)]
        file: PathBuf,
    },
}

#[derive(Debug, Args)]
pub(crate) struct DigestPlanArgs {
    /// Référence de séance ou du paquet préparé.
    pub(crate) reference: String,
    /// Affiche les marges, compteurs et raisons de décision.
    #[arg(long)]
    pub(crate) explain: bool,
    /// Profil fournisseur à inspecter ; défaut : fournisseur digest sélectionné.
    #[arg(long)]
    pub(crate) provider: Option<String>,
    /// Paquet préparé facultatif ; défaut : dernier paquet de la séance.
    #[arg(long)]
    pub(crate) packet: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct DigestEstimateArgs {
    /// Référence de séance ou du paquet préparé.
    pub(crate) reference: String,
    #[arg(long)]
    pub(crate) provider: Option<String>,
    #[arg(long)]
    pub(crate) packet: Option<String>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum DigestRunsCommand {
    /// Liste les derniers runs Map-Reduce reprenables ou nécessitant une vérification.
    List {
        #[arg(long, default_value_t = nemo_config::defaults().cli.digest_runs_limit)]
        limit: usize,
    },
    /// Affiche les budgets d'un run existant.
    Show {
        run_ref: String,
        #[arg(long)]
        budget: bool,
    },
    /// Sélectionne un run digest précis ou le dernier run valide d'une séance.
    Select {
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        run: Option<String>,
    },
}

#[derive(Debug, Args)]
pub(crate) struct DigestResumeArgs {
    /// Référence courte ou complète du run Map-Reduce interrompu.
    pub(crate) run_reference: String,
    /// Autorise une tentative supplémentaire si le plafond du job est atteint (dans la limite absolue de Nemo).
    #[arg(long)]
    pub(crate) force: bool,
}

#[derive(Debug, Args)]
pub(crate) struct DigestPrepareArgs {
    /// Référence de séance ; sinon contexte courant ou séance unique du contexte.
    pub(crate) session: Option<String>,
    /// Active l'OCR complémentaire des images intégrées et des pages PDF à texte natif très faible.
    #[arg(long, conflicts_with = "no_ocr")]
    pub(crate) ocr: bool,
    /// Désactive l'OCR même si un default l'active.
    #[arg(long)]
    pub(crate) no_ocr: bool,
    /// Langues Tesseract ; à défaut, surcharge utilisateur puis valeur livrée dans defaults.json.
    #[arg(long)]
    pub(crate) ocr_languages: Option<String>,
    /// Exclut une ressource liée à la séance ; option répétable.
    #[arg(long = "exclude", value_name = "RESSOURCE")]
    pub(crate) excluded_materials: Vec<String>,
}

#[derive(Debug, Args)]
pub(crate) struct DigestRunArgs {
    /// Référence de séance ; sinon contexte courant ou séance unique du contexte.
    pub(crate) session: Option<String>,
    /// Identifiant du profil dans `nemo config providers`; défaut : profil sélectionné.
    #[arg(long)]
    pub(crate) provider: Option<String>,
    /// Remplace le modèle du profil pour ce run uniquement.
    #[arg(long)]
    pub(crate) model: Option<String>,
    /// Niveau de détail : concise, standard ou detailed ; défaut global Nemo.
    #[arg(long, value_parser = ["concise", "standard", "detailed"])]
    pub(crate) detail_level: Option<String>,
    /// Référence complète ou courte du paquet préparé ; défaut : dernier paquet préparé.
    #[arg(long = "packet")]
    pub(crate) packet_reference: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct ReviewArgs {
    /// Référence courte ou complète du run digest.
    pub(crate) run_reference: String,
    #[command(subcommand)]
    pub(crate) action: Option<ReviewAction>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum ReviewAction {
    /// Approuve un élément après vérification humaine.
    Approve { item_id: String },
    /// Rejette un élément avec un motif conservé dans l'historique.
    Reject {
        item_id: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Corrige le contenu, le LaTeX et/ou l'explication ; l'élément repasse en attente.
    Edit {
        item_id: String,
        #[arg(long)]
        content: Option<String>,
        #[arg(long)]
        latex: Option<String>,
        #[arg(long)]
        explanation: Option<String>,
    },
    /// Adopte uniquement les éléments approuvés en notes Markdown versionnées.
    Adopt,
}

#[derive(Debug, Subcommand)]
pub(crate) enum RunsCommand {
    /// Compare le run indiqué au précédent run réussi de sa séance ou à une base explicite.
    Diff {
        /// Run cible à comparer.
        reference: String,
        /// Run de base antérieur ; sans cette option, le précédent run valide est choisi.
        #[arg(long = "against", alias = "previous", value_name = "RUN")]
        against: Option<String>,
    },
}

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

#[derive(Debug, Subcommand)]
pub(crate) enum QuestionsCommand {
    /// Génère des questions brouillon depuis les éléments approuvés d'un digest.
    Generate(QuestionGenerateArgs),
    /// Crée une question en brouillon depuis un fichier JSON validé ou affiche un exemple.
    New(QuestionCreateArgs),
    /// Liste les questions du cours courant ou de --course.
    List(QuestionListArgs),
    /// Signale les doublons exacts ou formulations similaires sans suppression.
    Compare {
        #[arg(long)]
        course: Option<String>,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// Accumule les questions validées sur plusieurs runs d'une séance en conservant la provenance.
    Accumulate {
        #[arg(long)]
        session: Option<String>,
        #[arg(long = "run")]
        runs: Vec<String>,
    },
    /// Affiche une question et toutes ses versions.
    Show {
        reference: String,
        #[arg(long)]
        course: Option<String>,
    },
    /// Liste les versions immuables d'une question.
    Versions {
        reference: String,
        #[arg(long)]
        course: Option<String>,
    },
    /// Crée une nouvelle version brouillon ou affiche un exemple de fichier.
    Revise(QuestionReviseArgs),
    /// Archive une question et toutes ses versions sans les supprimer.
    Archive {
        reference: String,
        #[arg(long)]
        course: Option<String>,
    },
}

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
    #[arg(long = "answer", action = clap::ArgAction::Append, global = true)]
    pub(crate) answers: Vec<String>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum QuizCommand {
    /// Reprend une session in_progress par référence complète ou courte.
    Resume { reference: String },
    /// Abandonne explicitement une session en cours.
    Abandon { reference: String },
    /// Affiche une session et ses réponses enregistrées sans la modifier.
    Show { reference: String },
    /// Liste les sessions récentes.
    Sessions {
        #[arg(long)]
        course: Option<String>,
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

#[derive(Debug, Args)]
pub(crate) struct QuestionCreateArgs {
    /// Fichier JSON UTF-8 décrivant le contenu de la question (requis sauf avec --example).
    #[arg(long, required_unless_present = "example")]
    pub(crate) input: Option<PathBuf>,
    /// Affiche des exemples valides pour chaque type de question.
    #[arg(long)]
    pub(crate) example: bool,
    /// Cours propriétaire ; à défaut, cours courant ou cours unique du contexte.
    #[arg(long)]
    pub(crate) course: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct QuestionGenerateArgs {
    /// Run digest dont les éléments approuvés serviront de base.
    #[arg(long)]
    pub(crate) run: String,
    /// Topics acceptés à utiliser ; sinon ceux acceptés pour la séance du run.
    #[arg(long = "topic", action = clap::ArgAction::Append)]
    pub(crate) topics: Vec<String>,
    /// Profil fournisseur ; défaut : fournisseur sélectionné pour les digests.
    #[arg(long)]
    pub(crate) provider: Option<String>,
    /// Modèle du profil pour cette génération uniquement.
    #[arg(long)]
    pub(crate) model: Option<String>,
    /// Nombre maximal de questions candidates ; défaut global Nemo.
    #[arg(long)]
    pub(crate) max_questions: Option<usize>,
}

#[derive(Debug, Args)]
pub(crate) struct QuestionReviseArgs {
    /// Référence de la question (requise sauf avec --example).
    #[arg(required_unless_present = "example")]
    pub(crate) reference: Option<String>,
    /// Fichier JSON UTF-8 contenant le nouveau contenu complet (requis sauf avec --example).
    #[arg(long, required_unless_present = "example")]
    pub(crate) input: Option<PathBuf>,
    /// Affiche des exemples valides pour chaque type de question.
    #[arg(long)]
    pub(crate) example: bool,
    /// Cours propriétaire ; à défaut, cours courant ou cours unique du contexte.
    #[arg(long)]
    pub(crate) course: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct QuestionListArgs {
    #[arg(long)]
    pub(crate) course: Option<String>,
    /// draft, active, disabled ou archived.
    #[arg(long)]
    pub(crate) state: Option<String>,
    /// Nombre maximal de questions (1 à 500).
    #[arg(long, default_value_t = nemo_config::defaults().cli.question_list_limit)]
    pub(crate) limit: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QuestionInputFile {
    pub(crate) question_type: QuestionType,
    pub(crate) prompt: String,
    pub(crate) options: Vec<QuestionOption>,
    pub(crate) explanation: String,
    pub(crate) topic_ids: Vec<TopicId>,
    pub(crate) evidence: Vec<QuestionEvidence>,
}

impl QuestionInputFile {
    pub(crate) fn into_payload(self) -> Result<QuestionPayload> {
        Ok(QuestionPayload::new(
            self.question_type,
            self.prompt,
            self.options,
            self.explanation,
            self.topic_ids,
            self.evidence,
        )?)
    }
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

#[derive(Debug, Subcommand)]
pub(crate) enum TranscriptCommand {
    /// Affiche ou exporte la dernière version approuvée (ou le brut si aucune révision n'existe).
    Show(TranscriptShowArgs),
    /// Ouvre les textes des segments dans un éditeur et crée une révision approuvée.
    Edit(TranscriptEditArgs),
}

#[derive(Debug, Subcommand)]
pub(crate) enum JobsCommand {
    /// Liste les jobs récents.
    List(JobsListArgs),
    /// Affiche un job et son historique de tentatives.
    Show { reference: String },
    /// Remet en file un job échoué ou interrompu.
    Retry { reference: String },
    /// Annule un job en attente ou en cours.
    Cancel { reference: String },
}

#[derive(Debug, Subcommand)]
pub(crate) enum ConfigCommand {
    Show,
    /// Consulte et modifie les choix par défaut, séparés du contexte courant.
    Defaults {
        #[command(subcommand)]
        command: DefaultsCommand,
    },
    /// Gère les profils LLM dans la configuration utilisateur, hors du vault.
    Providers {
        #[command(subcommand)]
        command: ProviderConfigCommand,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum DefaultsCommand {
    /// Affiche les valeurs configurées et le fournisseur effectif (ou l'ambiguïté).
    Show,
    /// Liste les clés prises en charge, leurs types et leurs contraintes.
    List,
    /// Définit un default ; pour digest.provider, VALUE est un identifiant de profil.
    Set { key: String, value: String },
    /// Efface un default ; sans clé, efface toute la table.
    Reset { key: Option<String> },
}

#[derive(Debug, Subcommand)]
pub(crate) enum ContextCommand {
    /// Affiche le contexte courant et l'état de la journée.
    Show(StatusArgs),
    /// Sélectionne un cours ou une séance par référence.
    Use { reference: String },
    /// Configure une ou plusieurs dimensions du contexte actif.
    Set(ContextSetArgs),
    /// Efface le contexte actif sans supprimer l'historique des sélections récentes.
    Clear,
}

#[derive(Debug, Args)]
pub(crate) struct ContextSetArgs {
    /// Année académique à sélectionner.
    #[arg(long)]
    pub(crate) year: Option<String>,
    /// Cours à sélectionner.
    #[arg(long)]
    pub(crate) course: Option<String>,
    /// Séance à sélectionner.
    #[arg(long)]
    pub(crate) session: Option<String>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum ProviderConfigCommand {
    /// Liste les profils sans tester leur connectivité.
    List,
    /// Inspecte le contrat de capacités complet d'un profil.
    Inspect { provider: String },
    /// Ajoute ou met à jour un profil fournisseur.
    Add {
        /// Identifiant local stable (par exemple openai-main ou ollama-local).
        id: String,
        /// Type : anthropic, gemini, openai, openai-compatible, ollama ou llama-cpp.
        #[arg(long)]
        kind: String,
        /// Identifiant exact du modèle sur le fournisseur choisi.
        #[arg(long)]
        model: String,
        /// URL racine facultative ; utile pour les API compatibles OpenAI et les serveurs locaux.
        #[arg(long)]
        base_url: Option<String>,
        /// Nom de variable d'environnement contenant la clé API, jamais la clé elle-même.
        #[arg(long)]
        api_key_env: Option<String>,
        /// Délai maximal en secondes (1 à 600).
        #[arg(long, default_value_t = nemo_config::defaults().llm.generation.timeout_seconds)]
        timeout_seconds: u64,
        /// Taille de contexte maximale déclarée pour ce modèle.
        #[arg(long)]
        max_context_tokens: Option<u32>,
        /// Capacité maximale de sortie déclarée par le fournisseur pour ce modèle.
        #[arg(long)]
        max_supported_output_tokens: Option<u32>,
        /// Température (0 à 2).
        #[arg(long, default_value_t = nemo_config::defaults().llm.generation.temperature)]
        temperature: f32,
        /// Définit ce profil comme fournisseur par défaut.
        #[arg(long)]
        default: bool,
    },
    /// Supprime un profil ; les identifiants conservés dans le trousseau ne sont pas supprimés.
    Remove { id: String },
    /// Sélectionne le fournisseur utilisé par défaut.
    Use { id: String },
    /// Définit les profils alternatifs dans l'ordre ; sans --fallback, efface la chaîne.
    SetFallbacks {
        id: String,
        #[arg(long = "fallback", action = clap::ArgAction::Append)]
        fallback_profiles: Vec<String>,
    },
    /// Modifie la limite de contexte déclarée sans remplacer les autres réglages du profil.
    SetContextLimit {
        id: String,
        #[arg(long)]
        tokens: Option<u32>,
    },
    /// Déclare les capacités techniques du modèle associé au profil.
    SetModelLimits {
        id: String,
        #[arg(long)]
        max_context_tokens: Option<u32>,
        #[arg(long)]
        max_input_tokens: Option<u32>,
        #[arg(long)]
        max_output_capacity_tokens: Option<u32>,
        /// shared-window ou separate-input-output.
        #[arg(long)]
        context_accounting: Option<String>,
        /// Pourcentage maximal de contexte utilisable (1 à 100).
        #[arg(long)]
        context_utilization_percent: Option<u8>,
        /// Pourcentage maximal de sortie utilisable (1 à 100).
        #[arg(long)]
        output_utilization_percent: Option<u8>,
        /// Incertitude maximale autorisée pour un estimateur non exact.
        #[arg(long)]
        max_estimation_error_percent: Option<u8>,
        /// Réserve fixe non allouable côté contexte/entrée.
        #[arg(long)]
        context_safety_reserve_tokens: Option<u32>,
        /// Réserve fixe non allouable côté sortie.
        #[arg(long)]
        output_safety_reserve_tokens: Option<u32>,
    },
    /// Configure le backend tokenizer et ses métadonnées locales pour un provider.
    SetTokenizer {
        id: String,
        #[arg(long)]
        backend: Option<String>,
        #[arg(long)]
        encoding: Option<String>,
        #[arg(long)]
        tokenizer_file: Option<String>,
        #[arg(long)]
        revision: Option<String>,
        #[arg(long)]
        sha256: Option<String>,
        #[arg(long)]
        counting_scope: Option<String>,
        #[arg(long, action = clap::ArgAction::Set)]
        allow_estimator_fallback: Option<bool>,
        #[arg(long)]
        uncertainty_percent: Option<u8>,
    },
    /// Configure les surcoûts du format de requête et le comptage multimodal.
    SetRequestAccounting {
        id: String,
        #[arg(long)]
        fixed_overhead_tokens: Option<u32>,
        #[arg(long)]
        per_message_overhead_tokens: Option<u32>,
        #[arg(long)]
        per_tool_overhead_tokens: Option<u32>,
        #[arg(long)]
        multimodal_accounting: Option<String>,
    },
    /// Modifie les ratios de calcul one-shot/Map-Reduce propres à un profil.
    SetDigestRatios {
        id: String,
        #[arg(long)]
        context_overhead_divisor: Option<u32>,
        #[arg(long)]
        single_shot_input_context_divisor: Option<u32>,
        #[arg(long)]
        single_shot_output_capacity_divisor: Option<u32>,
        #[arg(long)]
        single_shot_output_compression_divisor: Option<u32>,
        #[arg(long)]
        map_input_context_divisor: Option<u32>,
        #[arg(long)]
        map_overlap_divisor: Option<u32>,
        #[arg(long)]
        map_output_capacity_divisor: Option<u32>,
        #[arg(long)]
        reduce_input_context_divisor: Option<u32>,
        #[arg(long)]
        reduce_output_capacity_divisor: Option<u32>,
        #[arg(long)]
        reduce_output_group_balance_divisor: Option<u32>,
        #[arg(long)]
        reduce_fan_in_divisor: Option<u32>,
        #[arg(long)]
        output_escalation_multiplier: Option<u32>,
        #[arg(long)]
        tokens_per_byte_numerator: Option<u32>,
        #[arg(long)]
        tokens_per_byte_denominator: Option<u32>,
    },
    /// Configure les limites RPM/TPM, la concurrence et le cooldown d'un profil.
    SetRuntime {
        id: String,
        #[arg(long)]
        rpm: Option<u32>,
        #[arg(long)]
        tpm: Option<u64>,
        #[arg(long)]
        concurrency: Option<u32>,
        #[arg(long)]
        cooldown_base_seconds: Option<u64>,
        #[arg(long)]
        cooldown_max_seconds: Option<u64>,
        /// Retire la limite RPM.
        #[arg(long)]
        clear_rpm: bool,
        /// Retire la limite TPM.
        #[arg(long)]
        clear_tpm: bool,
    },
    /// Enregistre un identifiant dans le trousseau système via une saisie masquée.
    SetCredential { id: String },
    /// Vérifie la disponibilité de l'identifiant sans afficher sa valeur.
    CredentialStatus { id: String },
    /// Supprime l'identifiant d'un profil du trousseau système.
    RemoveCredential { id: String },
}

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

#[derive(Debug, Args)]
pub(crate) struct IngestAddArgs {
    /// Fichier source local à importer ; l'original n'est jamais modifié.
    #[arg(required_unless_present = "upload", conflicts_with = "upload")]
    pub(crate) path: Option<PathBuf>,
    /// Reçoit un seul fichier depuis un appareil du réseau local au lieu d'un chemin local.
    #[arg(long, conflicts_with = "path")]
    pub(crate) upload: bool,
    /// Expose l'import LAN via un Cloudflare Quick Tunnel HTTPS temporaire.
    #[arg(long, requires = "upload", conflicts_with = "path")]
    pub(crate) upload_tunnel: bool,
    /// Provenance intellectuelle : professor_lecture, professor_material, exercise, lab_report, personal_note, external_reference, other.
    #[arg(long)]
    pub(crate) source: String,
    /// Cours propriétaire ; facultatif si --session est fourni.
    #[arg(long)]
    pub(crate) course: Option<String>,
    /// Séance cible ; permet de déduire le cours propriétaire.
    #[arg(long, value_name = "SESSION")]
    pub(crate) session: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct IngestRecordArgs {
    /// Séance cible ; défaut : séance active ou séance unique du contexte.
    #[arg(long, value_name = "SESSION")]
    pub(crate) session: Option<String>,
    /// Provenance intellectuelle ; demandée interactivement si elle est absente.
    #[arg(long)]
    pub(crate) source: Option<String>,
    /// Identifiant exact d'un périphérique listé par `nemo audio devices`.
    #[arg(long)]
    pub(crate) device: Option<String>,
    /// Arrête automatiquement la capture après cette durée (1 à 86 400 secondes).
    /// Obligatoire avec --json, --no-interactive ou sans terminal.
    #[arg(
        long = "duration",
        alias = "duration-seconds",
        value_name = "SECONDS",
        value_parser = parse_capture_duration_seconds
    )]
    pub(crate) duration_seconds: Option<u64>,
}

fn parse_capture_duration_seconds(value: &str) -> std::result::Result<u64, String> {
    let seconds = value
        .parse::<u64>()
        .map_err(|_| "la durée doit être un nombre entier de secondes".to_owned())?;
    if !(1..=86_400).contains(&seconds) {
        return Err("la durée doit être comprise entre 1 et 86 400 secondes".to_owned());
    }
    Ok(seconds)
}

#[derive(Debug, Args)]
pub(crate) struct IngestRecordCommandArgs {
    #[command(subcommand)]
    pub(crate) command: Option<IngestRecordCommand>,
    #[command(flatten)]
    pub(crate) args: IngestRecordArgs,
}

#[derive(Debug, Subcommand)]
pub(crate) enum IngestRecordCommand {
    /// Liste les périphériques d'entrée audio locaux.
    Devices,
}

#[derive(Debug, Args)]
pub(crate) struct IngestRecoverArgs {
    /// Filtre les captures sur une séance.
    #[arg(long, value_name = "SESSION")]
    pub(crate) session: Option<String>,
    /// Importe explicitement une capture par son identifiant exact.
    #[arg(long, value_name = "CAPTURE_ID")]
    pub(crate) import: Option<String>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum IngestCommand {
    /// Importe un fichier et calcule signature, SHA-256 et taille.
    Add(IngestAddArgs),
    /// Enregistre le microphone dans une séance avec contrôles interactifs p/r/s.
    Record(IngestRecordCommandArgs),
    /// Liste les captures récupérables ; l'import nécessite une sélection explicite.
    Recover(IngestRecoverArgs),
    /// Supprime une capture récupérable encore présente en staging.
    Discard { capture_id: String },
}

#[derive(Debug, Args)]
pub(crate) struct DocListArgs {
    /// Affiche toutes les ressources actives du vault, même celles qui ne sont liées à aucune séance.
    #[arg(long, conflicts_with_all = ["course", "session", "archived"])]
    pub(crate) all: bool,
    /// Affiche uniquement les ressources archivées ; peut être combiné avec --course ou --session.
    #[arg(long, conflicts_with = "all")]
    pub(crate) archived: bool,
    /// Limite à un cours ; sans valeur, utilise le cours courant.
    #[arg(long, num_args = 0..=1, default_missing_value = "")]
    pub(crate) course: Option<String>,
    /// Limite à une séance ; sans valeur, utilise la séance courante.
    #[arg(long, num_args = 0..=1, default_missing_value = "")]
    pub(crate) session: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct DocListEntry {
    pub(crate) id: String,
    pub(crate) original_name: String,
    pub(crate) course_id: String,
    pub(crate) course_name: String,
    pub(crate) source_kind: String,
    pub(crate) media_kind: String,
    pub(crate) stored_path: String,
    pub(crate) sha256: String,
    pub(crate) size_bytes: u64,
    pub(crate) metadata: serde_json::Value,
    pub(crate) created_at: String,
    pub(crate) sessions: Vec<DocListSession>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) archived_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) open_command: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct DocListSession {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) session_date: String,
    pub(crate) status: String,
}

#[derive(Debug, Subcommand)]
pub(crate) enum DocCommand {
    /// Ajoute un support (alias de ingest add).
    Add(IngestAddArgs),
    /// Liste les ressources.
    List(DocListArgs),
    /// Affiche les métadonnées d'une ressource.
    Show { reference: String },
    /// Ouvre le fichier original d'une ressource dans l'application système.
    Open { reference: String },
    /// Lie une ressource à une ou plusieurs séances du même cours.
    Link {
        resource: String,
        /// Séances cibles ; défaut : séance active.
        #[arg(value_name = "SESSION", num_args = 0..)]
        sessions: Vec<String>,
    },
    /// Retire une association sans supprimer le fichier.
    Unlink {
        resource: String,
        /// Séance cible ; défaut : séance active.
        #[arg(long)]
        session: Option<String>,
    },
    /// Retire une ressource du catalogue actif en conservant ses preuves et runs.
    Remove { reference: String },
}
