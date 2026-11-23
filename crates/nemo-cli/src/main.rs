use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::{OsStr, OsString},
    fmt::Write as FmtWrite,
    fs::{self, OpenOptions},
    io::{self, BufRead, IsTerminal, Write},
    path::{Path, PathBuf},
    process::{Command as ProcessCommand, ExitCode, Stdio},
    str::FromStr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use chrono::{NaiveDate, Utc};
use clap::{Args, Parser, Subcommand, ValueEnum};
use nemo_app::{
    BackupOptions, DigestDetailLevel, DigestReviewDecision, JobState,
    MAX_FORCED_DIGEST_JOB_ATTEMPTS, NemoApp, QuestionEvidence, QuestionOption, QuestionPayload,
    QuestionState, QuestionType, QuizAnswer, TopicSuggestionState, TranscriptionOutcome,
    short_ref_from_str,
};
use nemo_core::{
    AudioEnhancementPreset, AudioNormalizationOptions, ExecutionProgress, SelectedReference,
    TranscriptionOptions,
};
use nemo_domain::{MediaKind, TopicId};
use nemo_export::{
    DetailLevel, ElementCategory, MAX_THEME_TOML_BYTES, PdfProfile, PdfTheme, SelectionOptions,
    render_typst_source,
};
use nemo_llm::{
    BudgetEngine, DefaultsRegistry, FallbackProvider, KeyringCredentialResolver, LlmProvider,
    ProviderAdapter, ProviderContextAccounting, ProviderKind, ProviderMultimodalAccounting,
    ProviderProfile, ProviderRegistry, ProviderRoute, ProviderRuntimeManager,
    ProviderTokenCountingScope, ProviderTokenizerBackend, delete_provider_credential,
    inspect_provider_credential, store_provider_credential,
};
use serde::{Deserialize, Serialize};
use tracing_subscriber::EnvFilter;

mod history;
mod pdf_export;
mod pretty;

#[derive(Debug, Parser)]
#[command(name = "nemo", version, about = "Assistant académique local-first", long_about = None)]
struct Cli {
    /// Chemin du vault Nemo (défaut : répertoire de données utilisateur).
    #[arg(long, global = true, env = "NEMO_VAULT")]
    vault: Option<PathBuf>,
    /// Produit une sortie JSON destinée aux scripts.
    #[arg(long, global = true)]
    json: bool,
    /// Réduit les messages non essentiels.
    #[arg(long, global = true)]
    quiet: bool,
    /// Interdit les questions interactives ; les paramètres requis doivent être fournis.
    #[arg(long, global = true)]
    no_interactive: bool,
    /// Confirme les opérations qui affichent un aperçu et demandent normalement un accord.
    #[arg(long, global = true)]
    yes: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Configure Nemo pas à pas (vault, fuseau horaire et fournisseur IA facultatif).
    Setup(SetupArgs),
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
    /// Sélectionne le cours ou la séance courante.
    Use { reference: String },
    /// Affiche ou efface le contexte académique courant.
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
    /// Affiche le catalogue PDF ou compile un document.
    Build(PdfBuildArgs),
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
    /// Ouvre un fichier avec l'application système associée.
    Open { path: PathBuf },
    /// Diagnostique l'environnement et le vault.
    Doctor(DoctorArgs),
    /// Vue locale de la journée.
    Today,
    /// Affiche le contexte courant et son état.
    Status(StatusArgs),
}

#[derive(Debug, Args)]
struct SetupArgs {
    /// Fuseau horaire IANA du nouveau vault ; les vaults existants conservent le leur.
    #[arg(long)]
    timezone: Option<String>,
    /// Type de fournisseur IA à configurer (anthropic, gemini, openai, openai-compatible, ollama, llama-cpp).
    #[arg(long, requires = "model", conflicts_with = "skip_provider")]
    provider: Option<String>,
    /// Identifiant exact du modèle à utiliser.
    #[arg(long, requires = "provider")]
    model: Option<String>,
    /// Identifiant local du profil ; défaut : `<provider>-main`.
    #[arg(long, requires = "provider")]
    provider_id: Option<String>,
    /// URL racine personnalisée ; sinon l'URL recommandée du type choisi.
    #[arg(long, requires = "provider")]
    base_url: Option<String>,
    /// Nom de la variable d'environnement contenant la clé API, jamais la clé elle-même.
    #[arg(long, requires = "provider")]
    api_key_env: Option<String>,
    /// Sélectionne le profil configuré comme défaut pour les digests.
    #[arg(long, requires = "provider")]
    default_provider: bool,
    /// Ignore l'étape facultative de configuration d'un fournisseur IA.
    #[arg(long, conflicts_with_all = ["provider", "model", "provider_id", "base_url", "api_key_env", "default_provider"])]
    skip_provider: bool,
}

#[derive(Debug, Args)]
struct InitArgs {
    /// Fuseau horaire IANA (défaut : Africa/Porto-Novo).
    #[arg(long)]
    timezone: Option<String>,
}

#[derive(Debug, Args)]
struct DoctorArgs {
    /// Ajoute les diagnostics non bloquants des outils spécialisés.
    #[arg(long)]
    full: bool,
}

#[derive(Debug, Args)]
struct BackupArgs {
    #[command(subcommand)]
    command: Option<BackupCommand>,
    /// Exclut explicitement les fichiers médias d'origine et les dérivations audio.
    #[arg(long)]
    exclude_media: bool,
    /// Relit indépendamment le manifest et vérifie les empreintes après la copie.
    #[arg(long)]
    verify: bool,
}

#[derive(Debug, Subcommand)]
enum BackupCommand {
    /// Liste les sauvegardes du vault sans recalculer leurs empreintes.
    List,
    /// Vérifie le manifest, les SHA-256 et l'inventaire d'une sauvegarde.
    Verify { reference: String },
}

#[derive(Debug, Args)]
struct RestoreArgs {
    /// Chemin du dossier de sauvegarde (contenant manifest.json et payload/).
    backup_path: PathBuf,
    /// Nouveau dossier de destination ; il doit ne pas exister.
    #[arg(long = "to")]
    destination: PathBuf,
    /// Vérifie manifest, empreintes, configuration, migrations et index sans créer la destination.
    #[arg(long)]
    dry_run: bool,
}

#[derive(Debug, Args)]
struct StatusArgs {
    /// Filtre les informations sur un cours.
    #[arg(long)]
    course: Option<String>,
}

#[derive(Debug, Args)]
struct FindArgs {
    /// Termes à rechercher (tous les termes doivent correspondre).
    query: String,
    /// Nombre maximal de résultats (1 à 100).
    #[arg(long, default_value_t = nemo_config::defaults().cli.find_limit)]
    limit: usize,
}

#[derive(Debug, Subcommand)]
enum IndexCommand {
    /// Reconstruit l'index FTS5 depuis ses documents canoniques.
    Rebuild,
}

#[derive(Debug, Args)]
struct JobsListArgs {
    /// Filtre les jobs par état.
    #[arg(long)]
    state: Option<JobState>,
    /// Nombre maximal de jobs (1 à 100).
    #[arg(long, default_value_t = nemo_config::defaults().cli.jobs_list_limit)]
    limit: usize,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum AudioEnhancementArg {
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
enum AudioCommand {
    /// Liste les périphériques d'entrée audio locaux.
    Devices,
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
struct TranscribeArgs {
    /// Référence de la ressource audio importée.
    reference: String,
    /// Fichier modèle GGML ; à défaut, default `transcription.model` ou NEMO_WHISPER_MODEL.
    #[arg(long)]
    model: Option<PathBuf>,
    /// Langue parlée : auto, fr, en, pt, etc. ; sinon default puis auto.
    #[arg(long)]
    language: Option<String>,
    /// Nombre de threads CPU (1 à 64) ; sinon default puis 4.
    #[arg(long)]
    threads: Option<usize>,
    /// Contexte initial facultatif transmis à Whisper (400 caractères max après composition).
    #[arg(long)]
    prompt: Option<String>,
    /// Fichier UTF-8 contenant un terme du lexique par ligne.
    #[arg(long)]
    lexicon: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct ExtractArgs {
    /// Référence d'une ressource PDF importée.
    reference: String,
    /// Active l'OCR complémentaire des images intégrées et des pages à texte natif très faible.
    #[arg(long, conflicts_with = "no_ocr")]
    ocr: bool,
    /// Désactive l'OCR même si un default l'active.
    #[arg(long)]
    no_ocr: bool,
    /// Langues Tesseract ; à défaut, surcharge utilisateur puis valeur livrée dans defaults.json.
    #[arg(long)]
    ocr_languages: Option<String>,
    /// Exporte vers un nouveau fichier ; un fichier existant n'est jamais écrasé.
    #[arg(long)]
    output: Option<PathBuf>,
    /// Ouvre l'extraction dans l'application système.
    #[arg(long)]
    open: bool,
}

#[derive(Debug, Args)]
struct PdfBuildArgs {
    /// Référence d'une séance ; sinon contexte courant ou séance unique du contexte.
    session: Option<String>,
    /// Référence d'un cours, requise avec --list-builds.
    #[arg(long, requires = "list_builds")]
    course: Option<String>,
    /// Format demandé : pdf pour compiler, typst pour écrire la source.
    #[arg(long, value_enum, default_value = nemo_config::defaults().cli.pdf_build_format.as_str())]
    format: PdfBuildFormat,
    /// Profil pédagogique ; défaut : understanding.
    #[arg(long, value_enum, default_value = nemo_config::defaults().cli.pdf_build_profile.as_str())]
    profile: PdfBuildProfile,
    /// Catégories à inclure à la place du profil.
    #[arg(long, conflicts_with = "exclude")]
    include: Option<String>,
    /// Catégories à retirer du profil.
    #[arg(long, conflicts_with = "include")]
    exclude: Option<String>,
    /// Variante de contenu à sélectionner sans modifier le contenu canonique.
    #[arg(long, value_enum, default_value = nemo_config::defaults().cli.pdf_detail_level.as_str())]
    detail_level: PdfBuildDetailLevel,
    /// Affiche le catalogue dynamique sans lancer de rendu.
    #[arg(long)]
    list_elements: bool,
    /// Liste les fichiers déjà construits et enregistrés pour un cours.
    #[arg(long)]
    list_builds: bool,
    /// Ouvre le fichier produit avec l'application système associée.
    #[arg(long)]
    open: bool,
    /// Écrit un nouveau fichier de sortie ; sans cette option, un nom Nemo unique est choisi.
    #[arg(long, requires = "format")]
    output: Option<PathBuf>,
    /// Thème personnalisé installé via `nemo pdf theme init`.
    #[arg(long, conflicts_with = "theme_file")]
    theme: Option<String>,
    /// Charge un thème TOML local sans template personnalisé.
    #[arg(long, requires = "format", conflicts_with = "theme")]
    theme_file: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PdfBuildCatalogRecord {
    schema_version: u32,
    artifact_kind: String,
    course_id: String,
    course_title: String,
    session_id: String,
    session_title: String,
    format: String,
    output_path: String,
    manifest_path: Option<String>,
    digest_run_reference: String,
    review_revision: u64,
    profile: String,
    detail_level: String,
    generated_at: String,
}

const PDF_BUILD_CATALOG_DIRECTORY: &str = ".nemo/exports/builds";
const MAX_PDF_BUILD_RECORD_BYTES: u64 = 64 * 1024;

#[derive(Debug, Subcommand)]
enum PdfCommand {
    /// Gère les thèmes Typst stockés dans la configuration utilisateur.
    Theme {
        #[command(subcommand)]
        command: PdfThemeCommand,
    },
}

#[derive(Debug, Subcommand)]
enum PdfThemeCommand {
    /// Liste les thèmes installés.
    List,
    /// Crée un nouveau thème de départ sans écraser un thème existant.
    Init { name: String },
    /// Valide le thème et compile un document de fixture.
    Validate { name: String },
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum PdfBuildFormat {
    Pdf,
    Typst,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum PdfBuildProfile {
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
enum PdfBuildDetailLevel {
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
struct TranscriptEditArgs {
    /// Référence du matériau audio ; pour compatibilité, le job peut précéder le run.
    reference: String,
    /// Référence courte ou complète du run Whisper (ancienne syntaxe job run).
    legacy_run_reference: Option<String>,
    /// Exécutable de l'éditeur ; sinon VISUAL puis EDITOR sont consultés.
    #[arg(long)]
    editor: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum TranscriptFormat {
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
    const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Srt => "srt",
            Self::Vtt => "vtt",
            Self::Json => "json",
        }
    }
}

#[derive(Debug, Args)]
struct TranscriptShowArgs {
    /// Référence du matériau audio ; pour compatibilité, le job peut précéder le run.
    reference: String,
    /// Référence courte ou complète du run Whisper (ancienne syntaxe job run).
    legacy_run_reference: Option<String>,
    /// Format d'affichage ou d'export.
    #[arg(long, value_enum, default_value = nemo_config::defaults().cli.transcript_format.as_str())]
    format: TranscriptFormat,
    /// Exporte vers un nouveau fichier ; un fichier existant n'est jamais écrasé.
    #[arg(long)]
    output: Option<PathBuf>,
    /// Ouvre le fichier exporté avec l'application système associée.
    #[arg(long)]
    open: bool,
}

#[derive(Debug, Subcommand)]
enum DigestCommand {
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
}

#[derive(Debug, Args)]
struct DigestUsageArgs {
    run_ref: String,
}

#[derive(Debug, Args)]
struct DigestPlanArgs {
    /// Référence de séance ou du paquet préparé.
    reference: String,
    /// Affiche les marges, compteurs et raisons de décision.
    #[arg(long)]
    explain: bool,
    /// Profil fournisseur à inspecter ; défaut : fournisseur digest sélectionné.
    #[arg(long)]
    provider: Option<String>,
    /// Paquet préparé facultatif ; défaut : dernier paquet de la séance.
    #[arg(long)]
    packet: Option<String>,
}

#[derive(Debug, Args)]
struct DigestEstimateArgs {
    /// Référence de séance ou du paquet préparé.
    reference: String,
    #[arg(long)]
    provider: Option<String>,
    #[arg(long)]
    packet: Option<String>,
}

#[derive(Debug, Subcommand)]
enum DigestRunsCommand {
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
}

#[derive(Debug, Args)]
struct DigestResumeArgs {
    /// Référence courte ou complète du run Map-Reduce interrompu.
    run_reference: String,
    /// Autorise une tentative supplémentaire si le plafond du job est atteint (dans la limite absolue de Nemo).
    #[arg(long)]
    force: bool,
}

#[derive(Debug, Args)]
struct DigestPrepareArgs {
    /// Référence de séance ; sinon contexte courant ou séance unique du contexte.
    session: Option<String>,
    /// Active l'OCR complémentaire des images intégrées et des pages PDF à texte natif très faible.
    #[arg(long, conflicts_with = "no_ocr")]
    ocr: bool,
    /// Désactive l'OCR même si un default l'active.
    #[arg(long)]
    no_ocr: bool,
    /// Langues Tesseract ; à défaut, surcharge utilisateur puis valeur livrée dans defaults.json.
    #[arg(long)]
    ocr_languages: Option<String>,
    /// Exclut une ressource liée à la séance ; option répétable.
    #[arg(long = "exclude", value_name = "RESSOURCE")]
    excluded_materials: Vec<String>,
}

#[derive(Debug, Args)]
struct DigestRunArgs {
    /// Référence de séance ; sinon contexte courant ou séance unique du contexte.
    session: Option<String>,
    /// Identifiant du profil dans `nemo config providers`; défaut : profil sélectionné.
    #[arg(long)]
    provider: Option<String>,
    /// Remplace le modèle du profil pour ce run uniquement.
    #[arg(long)]
    model: Option<String>,
    /// Niveau de détail : concise, standard ou detailed ; défaut global Nemo.
    #[arg(long, value_parser = ["concise", "standard", "detailed"])]
    detail_level: Option<String>,
    /// Référence complète ou courte du paquet préparé ; défaut : dernier paquet préparé.
    #[arg(long = "packet")]
    packet_reference: Option<String>,
}

#[derive(Debug, Args)]
struct ReviewArgs {
    /// Référence courte ou complète du run digest.
    run_reference: String,
    #[command(subcommand)]
    action: Option<ReviewAction>,
}

#[derive(Debug, Subcommand)]
enum ReviewAction {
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
enum RunsCommand {
    /// Compare le run indiqué au précédent run réussi de sa séance.
    Diff { reference: String },
}

#[derive(Debug, Subcommand)]
enum TopicsCommand {
    /// Liste les notions du cours courant ou de --course.
    List {
        #[arg(long)]
        course: Option<String>,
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
enum QuestionsCommand {
    /// Génère des questions brouillon depuis les éléments approuvés d'un digest.
    Generate(QuestionGenerateArgs),
    /// Crée une question en brouillon depuis un fichier JSON validé.
    New(QuestionCreateArgs),
    /// Liste les questions du cours courant ou de --course.
    List(QuestionListArgs),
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
    /// Crée une nouvelle version brouillon sans modifier l'historique.
    Revise(QuestionReviseArgs),
    /// Archive une question et toutes ses versions sans les supprimer.
    Archive {
        reference: String,
        #[arg(long)]
        course: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum QuizMode {
    Deterministic,
}

#[derive(Debug, Args)]
struct QuizArgs {
    /// Sous-commande de consultation ; sans sous-commande, démarre un quiz.
    #[command(subcommand)]
    action: Option<QuizCommand>,
    /// Cours propriétaire ; à défaut, cours courant ou cours unique du contexte.
    #[arg(long)]
    course: Option<String>,
    /// Notion incluse ; l'option peut être répétée.
    #[arg(long = "topic", action = clap::ArgAction::Append)]
    topics: Vec<String>,
    /// Mode du moteur de composition (seul le mode déterministe est disponible ici).
    #[arg(long, value_enum, default_value = nemo_config::defaults().cli.quiz_mode.as_str())]
    mode: QuizMode,
    /// Nombre de questions souhaité (1 à 100) ; défaut global Nemo.
    #[arg(long)]
    count: Option<usize>,
    /// Jours minimum avant de reproposer une question déjà répondue ; défaut global Nemo.
    #[arg(long)]
    repeat_after_days: Option<u32>,
    /// Réponse scriptée par question (clé ou liste de clés séparées par des virgules) ; répétable.
    #[arg(long = "answer", action = clap::ArgAction::Append, global = true)]
    answers: Vec<String>,
}

#[derive(Debug, Subcommand)]
enum QuizCommand {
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
struct QuizAnkiArgs {
    /// Fichier TSV de destination ; il doit ne pas exister.
    #[arg(long)]
    output: PathBuf,
    #[arg(long)]
    course: Option<String>,
    /// Filtre inclusif par notion ; option répétable.
    #[arg(long = "topic", action = clap::ArgAction::Append)]
    topics: Vec<String>,
}

#[derive(Debug, Args)]
struct StatsArgs {
    /// Cours propriétaire ; à défaut, cours courant ou cours unique du contexte.
    #[arg(long)]
    course: Option<String>,
    /// Filtre inclusif par notion ; option répétable.
    #[arg(long = "topic", action = clap::ArgAction::Append)]
    topics: Vec<String>,
    /// Affiche aussi les sessions individuelles.
    #[arg(long)]
    sessions: bool,
}

#[derive(Debug, Args)]
struct QuestionCreateArgs {
    /// Fichier JSON UTF-8 décrivant le contenu de la question.
    #[arg(long)]
    input: PathBuf,
    /// Cours propriétaire ; à défaut, cours courant ou cours unique du contexte.
    #[arg(long)]
    course: Option<String>,
}

#[derive(Debug, Args)]
struct QuestionGenerateArgs {
    /// Run digest dont les éléments approuvés serviront de base.
    #[arg(long)]
    run: String,
    /// Topics acceptés à utiliser ; sinon ceux acceptés pour la séance du run.
    #[arg(long = "topic", action = clap::ArgAction::Append)]
    topics: Vec<String>,
    /// Profil fournisseur ; défaut : fournisseur sélectionné pour les digests.
    #[arg(long)]
    provider: Option<String>,
    /// Modèle du profil pour cette génération uniquement.
    #[arg(long)]
    model: Option<String>,
    /// Nombre maximal de questions candidates ; défaut global Nemo.
    #[arg(long)]
    max_questions: Option<usize>,
}

#[derive(Debug, Args)]
struct QuestionReviseArgs {
    /// Référence de la question dont une nouvelle version doit être créée.
    reference: String,
    /// Fichier JSON UTF-8 contenant le nouveau contenu complet.
    #[arg(long)]
    input: PathBuf,
    /// Cours propriétaire ; à défaut, cours courant ou cours unique du contexte.
    #[arg(long)]
    course: Option<String>,
}

#[derive(Debug, Args)]
struct QuestionListArgs {
    #[arg(long)]
    course: Option<String>,
    /// draft, active, disabled ou archived.
    #[arg(long)]
    state: Option<String>,
    /// Nombre maximal de questions (1 à 500).
    #[arg(long, default_value_t = nemo_config::defaults().cli.question_list_limit)]
    limit: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct QuestionInputFile {
    question_type: QuestionType,
    prompt: String,
    options: Vec<QuestionOption>,
    explanation: String,
    topic_ids: Vec<TopicId>,
    evidence: Vec<QuestionEvidence>,
}

impl QuestionInputFile {
    fn into_payload(self) -> Result<QuestionPayload> {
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
struct TopicNewArgs {
    name: String,
    /// Cours propriétaire ; à défaut, cours courant ou cours unique de l'année active.
    #[arg(long)]
    course: Option<String>,
    /// Topic parent facultatif, obligatoirement du même cours.
    #[arg(long)]
    parent: Option<String>,
    /// Alias de recherche ; l'option peut être répétée.
    #[arg(long = "alias", action = clap::ArgAction::Append)]
    aliases: Vec<String>,
    /// Description courte de la notion.
    #[arg(long)]
    description: Option<String>,
}

#[derive(Debug, Args)]
struct TopicTargetArgs {
    topic: String,
    /// Séance cible ; défaut : séance active ; exclusif avec --material.
    #[arg(long, conflicts_with = "material")]
    session: Option<String>,
    /// Ressource cible ; exclusif avec --session.
    #[arg(long, conflicts_with = "session")]
    material: Option<String>,
}

#[derive(Debug, Subcommand)]
enum IterCommand {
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
enum TranscriptCommand {
    /// Affiche ou exporte la dernière version approuvée (ou le brut si aucune révision n'existe).
    Show(TranscriptShowArgs),
    /// Ouvre les textes des segments dans un éditeur et crée une révision approuvée.
    Edit(TranscriptEditArgs),
}

#[derive(Debug, Subcommand)]
enum JobsCommand {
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
enum ConfigCommand {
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
enum DefaultsCommand {
    /// Affiche les valeurs configurées et le fournisseur effectif (ou l'ambiguïté).
    Show,
    /// Définit un default ; pour digest.provider, VALUE est un identifiant de profil.
    Set { key: String, value: String },
    /// Efface un default ; sans clé, efface toute la table.
    Reset { key: Option<String> },
}

#[derive(Debug, Subcommand)]
enum ContextCommand {
    /// Affiche l'année, le cours et la séance actuellement sélectionnés.
    Show,
    /// Efface le contexte actif sans supprimer l'historique des sélections récentes.
    Clear,
}

#[derive(Debug, Subcommand)]
enum ProviderConfigCommand {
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
enum YearCommand {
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
}

#[derive(Debug, Subcommand)]
enum CourseCommand {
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
enum SessionCommand {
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
struct IngestAddArgs {
    /// Fichier source local à importer ; l'original n'est jamais modifié.
    #[arg(required_unless_present = "upload", conflicts_with = "upload")]
    path: Option<PathBuf>,
    /// Reçoit un seul fichier depuis un appareil du réseau local au lieu d'un chemin local.
    #[arg(long, conflicts_with = "path")]
    upload: bool,
    /// Expose l'import LAN via un Cloudflare Quick Tunnel HTTPS temporaire.
    #[arg(long, requires = "upload", conflicts_with = "path")]
    upload_tunnel: bool,
    /// Provenance intellectuelle : professor_lecture, professor_material, exercise, lab_report, personal_note, external_reference, other.
    #[arg(long)]
    source: String,
    /// Cours propriétaire ; facultatif si --session est fourni.
    #[arg(long)]
    course: Option<String>,
    /// Séance cible ; permet de déduire le cours propriétaire.
    #[arg(long, value_name = "SESSION")]
    session: Option<String>,
}

#[derive(Debug, Args)]
struct IngestRecordArgs {
    /// Séance cible ; défaut : séance active ou séance unique du contexte.
    #[arg(long, value_name = "SESSION")]
    session: Option<String>,
    /// Provenance intellectuelle ; demandée interactivement si elle est absente.
    #[arg(long)]
    source: Option<String>,
    /// Identifiant exact d'un périphérique listé par `nemo audio devices`.
    #[arg(long)]
    device: Option<String>,
}

#[derive(Debug, Args)]
struct IngestRecoverArgs {
    /// Filtre les captures sur une séance.
    #[arg(long, value_name = "SESSION")]
    session: Option<String>,
    /// Importe explicitement une capture par son identifiant exact.
    #[arg(long, value_name = "CAPTURE_ID")]
    import: Option<String>,
}

#[derive(Debug, Subcommand)]
enum IngestCommand {
    /// Importe un fichier et calcule signature, SHA-256 et taille.
    Add(IngestAddArgs),
    /// Enregistre le microphone dans une séance avec contrôles interactifs p/r/s.
    Record(IngestRecordArgs),
    /// Liste les captures récupérables ; l'import nécessite une sélection explicite.
    Recover(IngestRecoverArgs),
    /// Supprime une capture récupérable encore présente en staging.
    Discard { capture_id: String },
}

#[derive(Debug, Args)]
struct DocListArgs {
    /// Affiche toutes les ressources du vault, même celles qui ne sont liées à aucune séance.
    #[arg(long, conflicts_with_all = ["course", "session"])]
    all: bool,
    /// Limite à un cours ; sans valeur, utilise le cours courant.
    #[arg(long, num_args = 0..=1, default_missing_value = "")]
    course: Option<String>,
    /// Limite à une séance ; sans valeur, utilise la séance courante.
    #[arg(long, num_args = 0..=1, default_missing_value = "")]
    session: Option<String>,
}

#[derive(Debug, Serialize)]
struct DocListEntry {
    id: String,
    original_name: String,
    course_id: String,
    course_name: String,
    source_kind: String,
    media_kind: String,
    stored_path: String,
    sha256: String,
    size_bytes: u64,
    metadata: serde_json::Value,
    created_at: String,
    sessions: Vec<DocListSession>,
    open_command: String,
}

#[derive(Debug, Serialize)]
struct DocListSession {
    id: String,
    title: String,
    session_date: String,
    status: String,
}

#[derive(Debug, Subcommand)]
enum DocCommand {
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
    /// Supprime définitivement une ressource, ses dérivées et ses liens.
    Remove { reference: String },
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("erreur: {error:#}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<ExitCode> {
    nemo_config::initialize().context("chargement des valeurs par défaut de Nemo")?;
    let cli = Cli::parse();
    let filter = if cli.quiet { "warn" } else { "info" };
    let _subscriber_result = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(filter)),
        )
        .with_target(false)
        .try_init();

    let vault_path = resolve_vault_path(cli.vault.clone())?;

    match cli.command {
        Command::Setup(args) => {
            run_setup(args, cli.no_interactive, cli.json, vault_path)?;
        }
        Command::Open { path } => {
            let opened_path = open_in_system_app(&path)?;
            emit(
                cli.json,
                &serde_json::json!({
                    "status": "opened",
                    "path": opened_path.display().to_string(),
                }),
            )?;
        }
        Command::Restore(args) => {
            let report = NemoApp::restore_backup_from_path(
                &args.backup_path,
                &args.destination,
                args.dry_run,
            )?;
            if cli.json {
                emit(true, &report)?;
            } else if report.dry_run {
                print!("{}", pretty::heading("Prévalidation de restauration réussie"));
                print!("{}", pretty::label_value("Sauvegarde", &report.backup_id));
                print!(
                    "{}",
                    pretty::label_value(
                        "Destination disponible",
                        &report.destination.display().to_string()
                    )
                );
                print!(
                    "{}",
                    pretty::label_value(
                        "Fichiers",
                        &format!("{} · {} octets", report.files_count, report.total_bytes),
                    )
                );
                print!(
                    "{}",
                    pretty::label_value(
                        "Médias",
                        if report.media_included { "inclus" } else { "exclus" },
                    )
                );
                print!(
                    "{}",
                    pretty::label_value(
                        "SQLite",
                        &format!(
                            "migrations jusqu'à {} · {} document(s) FTS5 reconstruisible(s)",
                            report.database_migration_version, report.search_documents_reindexed
                        ),
                    )
                );
                println!("Aucun fichier n'a été restauré ; la destination n'a pas été créée.");
            } else {
                print!("{}", pretty::heading("Restauration terminée"));
                print!(
                    "{}",
                    pretty::label_value("Destination", &report.destination.display().to_string())
                );
                print!(
                    "{}",
                    pretty::label_value(
                        "Sauvegarde",
                        &format!(
                            "{} · {} fichier(s) vérifié(s)",
                            report.backup_id, report.files_count
                        ),
                    )
                );
                print!(
                    "{}",
                    pretty::label_value(
                        "SQLite",
                        &format!(
                            "migrations jusqu'à {} · {} document(s) FTS5 reconstruits",
                            report.database_migration_version, report.search_documents_reindexed
                        ),
                    )
                );
            }
        }
        Command::History(args) => {
            let vault_path = vault_path.context(
                "impossible de déterminer le répertoire utilisateur ; passe --vault PATH",
            )?;
            let app = NemoApp::open(&vault_path).with_context(|| {
                format!(
                    "ouverture du vault {}; exécute `nemo init --vault {}`",
                    vault_path.display(),
                    vault_path.display()
                )
            })?;
            if let Some(command) = args.command {
                return history::run(
                    app.vault().root(),
                    command,
                    cli.json,
                    cli.no_interactive,
                    cli.yes,
                );
            }
            if args.git_args.is_empty() {
                bail!(
                    "utilise `nemo history status|log|diff|checkpoint|sync|restore` ou `nemo history -- <arguments Git>`"
                );
            }
            if cli.json {
                bail!(
                    "--json n'est pas compatible avec `nemo history --` : la sortie de Git est relayée sans modification"
                );
            }
            return run_git_history(app.vault().root(), &args.git_args);
        }
        Command::Init(args) => {
            let path = vault_path.clone().context(
                "impossible de déterminer le répertoire utilisateur ; passe --vault PATH",
            )?;
            let app = NemoApp::initialize(&path, args.timezone.as_deref())
                .with_context(|| format!("initialisation de {}", path.display()))?;
            let absolute_path = path
                .canonicalize()
                .with_context(|| format!("résolution du chemin du vault {}", path.display()))?;
            let defaults_path = defaults_config_path()?;
            let mut defaults = load_defaults(&defaults_path)?;
            defaults.set("vault.path", &absolute_path.to_string_lossy())?;
            save_defaults(&defaults_path, &defaults)?;
            emit(
                cli.json,
                &serde_json::json!({
                    "status": "initialized",
                    "vault": app.vault().root().display().to_string(),
                    "timezone": app.config().timezone,
                    "database": app.vault().database_path().display().to_string(),
                }),
            )?;
        }
        Command::Doctor(args) => {
            let vault_path = vault_path.clone().context(
                "impossible de déterminer le répertoire utilisateur ; passe --vault PATH",
            )?;
            let app = NemoApp::open(&vault_path).with_context(|| {
                format!(
                    "ouverture du vault {}; exécute `nemo init` si nécessaire",
                    vault_path.display()
                )
            })?;
            let report = app.doctor(args.full);
            if cli.json {
                emit(cli.json, &report)?;
            } else {
                print!(
                    "{}",
                    pretty::heading(&format!(
                        "Nemo {} — doctor {}",
                        report.version,
                        if report.full { "--full" } else { "" }
                    ))
                );
                for check in &report.checks {
                    let marker = match check.status {
                        nemo_app::CheckStatus::Ok => "OK",
                        nemo_app::CheckStatus::OptionalMissing => "OPTIONNEL",
                        nemo_app::CheckStatus::Warning => "ATTENTION",
                        nemo_app::CheckStatus::Error => "ERREUR",
                    };
                    println!(
                        "{} {}",
                        pretty::status_label(marker),
                        pretty::label_value(&check.name, &check.detail).trim_end()
                    );
                }
            }
            if report.has_errors() {
                anyhow::bail!("doctor a détecté au moins une erreur bloquante");
            }
        }
        Command::Config { command: ConfigCommand::Providers { command } } => {
            run_provider_config(command, cli.json)?;
        }
        Command::Config { command: ConfigCommand::Defaults { command } } => {
            run_defaults_config(command, cli.json)?;
        }
        Command::Pdf { command } => run_pdf_theme_command(command, cli.json)?,
        command => {
            let vault_path = vault_path.context(
                "impossible de déterminer le répertoire utilisateur ; passe --vault PATH",
            )?;
            let app = NemoApp::open(&vault_path).with_context(|| {
                format!(
                    "ouverture du vault {}; exécute `nemo init --vault {}`",
                    vault_path.display(),
                    vault_path.display()
                )
            })?;
            match command {
                Command::Config { command: ConfigCommand::Show } => emit(cli.json, app.config())?,
                Command::Config { command: ConfigCommand::Providers { .. } }
                | Command::Config { command: ConfigCommand::Defaults { .. } } => {
                    anyhow::bail!("la configuration utilisateur ne doit pas ouvrir le vault")
                }
                Command::Year { command } => match command {
                    YearCommand::New { label, start, end, timezone } => {
                        let year = app.create_year(&label, start, end, timezone.as_deref())?;
                        app.use_year(&year.id.to_string())?;
                        emit(cli.json, &year)?;
                    }
                    YearCommand::List => emit(cli.json, &app.list_years()?)?,
                    YearCommand::Use { reference } => emit(cli.json, &app.use_year(&reference)?)?,
                    YearCommand::Show { reference } => emit(cli.json, &app.show_year(&reference)?)?,
                },
                Command::Course { command } => match command {
                    CourseCommand::New { name, year } => {
                        let course = app.create_course(&name, year.as_deref())?;
                        app.use_reference(&course.id.to_string())?;
                        emit(cli.json, &course)?;
                    }
                    CourseCommand::List { year } => {
                        emit(cli.json, &app.list_courses(year.as_deref())?)?
                    }
                    CourseCommand::Show { reference } => {
                        emit(cli.json, &app.show_course(&reference)?)?
                    }
                    CourseCommand::Rename { reference, name } => {
                        emit(cli.json, &app.rename_course(&reference, &name)?)?
                    }
                    CourseCommand::Archive { reference } => {
                        emit(cli.json, &app.archive_course(&reference)?)?
                    }
                },
                Command::Session { command } => match command {
                    SessionCommand::New { course, date, title } => {
                        let session =
                            app.create_session_in_context(course.as_deref(), date, title)?;
                        app.use_reference(&session.id.to_string())?;
                        emit(cli.json, &session)?;
                    }
                    SessionCommand::List { course } => {
                        emit(cli.json, &app.list_sessions(course.as_deref())?)?
                    }
                    SessionCommand::Show { reference } => {
                        emit(cli.json, &app.show_session(&reference)?)?
                    }
                    SessionCommand::Rename { reference, title } => {
                        emit(cli.json, &app.rename_session(&reference, &title)?)?
                    }
                    SessionCommand::Archive { reference } => {
                        emit(cli.json, &app.archive_session(&reference)?)?
                    }
                },
                Command::Ingest { command: IngestCommand::Add(args) } => {
                    let result = run_ingest_add(&app, &args, cli.json)?;
                    if let Some(reference) = args.session.as_deref().or(args.course.as_deref()) {
                        app.use_reference(reference)?;
                    }
                    emit(cli.json, &result)?;
                    if !cli.json {
                        print_ingest_next_actions(&app, &result.material);
                    }
                }
                Command::Ingest { command: IngestCommand::Record(args) } => {
                    if cli.json
                        || cli.no_interactive
                        || !io::stdin().is_terminal()
                        || !io::stdout().is_terminal()
                    {
                        anyhow::bail!(
                            "`nemo ingest record` exige un terminal interactif ; --json et --no-interactive sont refusés car aucune durée bornée n'est fournie"
                        );
                    }
                    let source_kind = match args.source.as_deref() {
                        Some(source) => validate_ingest_source(source)?,
                        None => prompt_ingest_source()?,
                    };
                    let session = app.resolve_session_for_context(args.session.as_deref())?;
                    let course = app.show_course(&session.course_id.short_ref())?;
                    let devices = app.list_audio_input_devices()?;
                    if devices.is_empty() {
                        anyhow::bail!(
                            "aucun périphérique d'entrée audio détecté ; vérifie `nemo audio devices`"
                        );
                    }
                    let selected_device = match args.device.as_deref() {
                        Some(device_id) => devices.iter().find(|device| device.id.as_deref() == Some(device_id))
                            .ok_or_else(|| anyhow::anyhow!("périphérique d'entrée `{device_id}` introuvable ; exécute `nemo audio devices`"))?,
                        None => match devices.iter().find(|device| device.is_default) {
                            Some(device) => device,
                            None => {
                                println!("{}", pretty::status_label("Aucun périphérique par défaut."));
                                let rows = devices.iter().enumerate().map(|(index, device)| vec![
                                    (index + 1).to_string(),
                                    device.name.clone(),
                                    device.id.as_deref().unwrap_or("identifiant indisponible").to_owned(),
                                ]).collect::<Vec<_>>();
                                print!("{}", pretty::render_table(&["#", "Périphérique", "ID"], &rows, &[]));
                                print!("Numéro du périphérique > ");
                                io::stdout().flush()?;
                                let mut selection = String::new();
                                if io::stdin().read_line(&mut selection)? == 0 {
                                    anyhow::bail!("sélection du périphérique annulée");
                                }
                                let index = selection.trim().parse::<usize>()
                                    .ok().and_then(|value| value.checked_sub(1))
                                    .filter(|index| *index < devices.len())
                                    .ok_or_else(|| anyhow::anyhow!("numéro de périphérique invalide"))?;
                                let device = &devices[index];
                                if device.id.is_none() {
                                    anyhow::bail!("le périphérique choisi ne fournit pas d'identifiant stable ; sélectionne-le via un backend qui expose un ID ou indique --device");
                                }
                                device
                            }
                        },
                    };
                    if selected_device.default_config.is_none() {
                        anyhow::bail!(
                            "configuration d'entrée indisponible pour `{}` : {}",
                            selected_device.name,
                            selected_device
                                .configuration_error
                                .as_deref()
                                .unwrap_or("raison inconnue")
                        );
                    }
                    println!("Préparation de la capture NEMO");
                    println!("  Cours       : {}", course.name);
                    println!("  Séance      : {} ({})", session.title, session.id.short_ref());
                    println!("  Périphérique: {}", selected_device.name);
                    if let Some(config) = &selected_device.default_config {
                        println!(
                            "  Audio       : {} Hz · {} canal(aux) · {}",
                            config.sample_rate_hz, config.channels, config.sample_format
                        );
                    } else {
                        println!(
                            "  Configuration indisponible : {}",
                            selected_device
                                .configuration_error
                                .as_deref()
                                .unwrap_or("raison inconnue")
                        );
                    }
                    println!("  Source      : {source_kind}");
                    println!(
                        "Rappel : assure-toi d'avoir l'autorisation nécessaire avant d'enregistrer les participants."
                    );
                    print!("Appuie sur Entrée pour démarrer la capture ; Ctrl+C pour annuler > ");
                    io::stdout().flush()?;
                    let mut confirmation = String::new();
                    if io::stdin().read_line(&mut confirmation)? == 0 {
                        anyhow::bail!("démarrage annulé avant l'ouverture du microphone");
                    }
                    let selected_device_id =
                        args.device.as_deref().or(selected_device.id.as_deref());
                    let (started, mut capture) = app.begin_audio_capture(
                        &session.id.to_string(),
                        &source_kind,
                        selected_device_id,
                    )?;
                    println!("Capture NEMO prête");
                    println!("  Cours       : {}", started.course_name);
                    println!(
                        "  Séance      : {} ({})",
                        started.session_title, started.session_reference
                    );
                    println!("  Source      : {}", started.source_kind);
                    println!("  Périphérique: {}", started.device.name);
                    println!("  Job / run   : {} / {}", started.job_reference, started.run_id);
                    println!("  Manifeste   : {}", started.manifest_path);
                    println!(
                        "Contrôles : p + Entrée = pause ; r + Entrée = reprise ; s + Entrée = arrêt."
                    );

                    let mut paused = false;
                    let mut active_elapsed = Duration::ZERO;
                    let mut active_since = Some(Instant::now());
                    let timer_paused = Arc::new(AtomicBool::new(false));
                    let timer_stop = Arc::new(AtomicBool::new(false));
                    let timer_paused_thread = Arc::clone(&timer_paused);
                    let timer_stop_thread = Arc::clone(&timer_stop);
                    let timer_thread = thread::spawn(move || {
                        let spinner = ["|", "/", "-", "\\"];
                        let started = Instant::now();
                        let mut accumulated = Duration::ZERO;
                        let mut active_since = Some(started);
                        let mut was_paused = false;
                        let mut tick = 0_usize;
                        while !timer_stop_thread.load(Ordering::Relaxed) {
                            thread::sleep(Duration::from_millis(250));
                            let is_paused = timer_paused_thread.load(Ordering::Relaxed);
                            if is_paused && !was_paused {
                                if let Some(since) = active_since.take() {
                                    accumulated += since.elapsed();
                                }
                                was_paused = true;
                            } else if !is_paused && was_paused {
                                active_since = Some(Instant::now());
                                was_paused = false;
                            }
                            let elapsed = accumulated
                                + active_since.map(|since| since.elapsed()).unwrap_or_default();
                            let seconds = elapsed.as_secs();
                            let symbol = spinner[tick % spinner.len()];
                            tick = tick.wrapping_add(1);
                            let state = if is_paused { "pause" } else { "capture" };
                            let _ = writeln!(
                                io::stderr(),
                                "\r\x1b[2K{symbol} {state} · {:02}:{:02}",
                                seconds / 60,
                                seconds % 60,
                            );
                            let _ = io::stderr().flush();
                        }
                    });
                    loop {
                        let elapsed = active_elapsed
                            + active_since.map(|started| started.elapsed()).unwrap_or_default();
                        let seconds = elapsed.as_secs();
                        print!(
                            "[{} · {:02}:{:02}] Commande (p/r/s) > ",
                            if paused { "pause" } else { "capture" },
                            seconds / 60,
                            seconds % 60,
                        );
                        io::stdout().flush()?;
                        let mut line = String::new();
                        let bytes_read = io::stdin().read_line(&mut line)?;
                        if bytes_read == 0 {
                            println!("Fin de l'entrée standard : arrêt normal de la capture.");
                            break;
                        }
                        match line.trim().to_ascii_lowercase().as_str() {
                            "p" if !paused => {
                                app.pause_audio_capture(&mut capture)?;
                                if let Some(started) = active_since.take() {
                                    active_elapsed += started.elapsed();
                                }
                                paused = true;
                                timer_paused.store(true, Ordering::Relaxed);
                                println!("Capture en pause.");
                            }
                            "p" => println!("La capture est déjà en pause."),
                            "r" if paused => {
                                app.resume_audio_capture(&mut capture)?;
                                active_since = Some(Instant::now());
                                paused = false;
                                timer_paused.store(false, Ordering::Relaxed);
                                println!("Capture reprise.");
                            }
                            "r" => println!("La capture est déjà active."),
                            "s" => break,
                            "" => continue,
                            _ => println!("Commande inconnue. Utilise p, r ou s."),
                        }
                        let frames = app.audio_capture_frames_written(&capture)?;
                        let elapsed = active_elapsed
                            + active_since.map(|started| started.elapsed()).unwrap_or_default();
                        println!(
                            "Temps actif : {} s · frames PCM écrites : {frames}",
                            elapsed.as_secs()
                        );
                    }
                    timer_stop.store(true, Ordering::Relaxed);
                    let _ = timer_thread.join();
                    let outcome = app.stop_audio_capture(capture)?;
                    app.use_reference(&session.id.to_string())?;
                    println!("Capture importée avec succès.");
                    println!("  Ressource : {}", outcome.ingest.material.id.short_ref());
                    println!("  Durée     : {} ms", outcome.audio.duration_ms);
                    println!("  SHA-256   : {}", outcome.ingest.material.sha256);
                    println!("  Stockage  : {}", outcome.ingest.material.stored_path);
                }
                Command::Ingest { command: IngestCommand::Discard { capture_id } } => {
                    if !cli.yes {
                        if cli.no_interactive || !io::stdin().is_terminal() {
                            bail!("la suppression de capture exige --yes en mode non interactif");
                        }
                        if !prompt_yes_no(&format!(
                            "Supprimer définitivement le staging de capture `{capture_id}` ?"
                        ))? {
                            bail!("suppression de capture annulée");
                        }
                    }
                    let discarded = app.discard_audio_capture(&capture_id)?;
                    emit(
                        cli.json,
                        &serde_json::json!({
                            "status": if discarded { "discarded" } else { "not_found" },
                            "capture_id": capture_id,
                        }),
                    )?;
                }
                Command::Ingest { command: IngestCommand::Recover(args) } => {
                    if let Some(capture_id) = args.import.as_deref() {
                        let recoveries =
                            app.list_audio_capture_recoveries(args.session.as_deref())?;
                        let selected_session = recoveries
                            .candidates
                            .iter()
                            .find(|candidate| candidate.capture_id == capture_id)
                            .map(|candidate| candidate.session_id.clone());
                        if let Some(session_reference) = args.session.as_deref() {
                            if selected_session.is_none() {
                                anyhow::bail!(
                                    "la capture `{capture_id}` n'appartient pas à la séance `{session_reference}` ou n'est pas récupérable"
                                );
                            }
                        }
                        let outcome = app.recover_audio_capture(capture_id)?;
                        if let Some(session_reference) = selected_session.as_deref() {
                            app.use_reference(session_reference)?;
                        }
                        if cli.json {
                            emit(true, &outcome)?;
                        } else {
                            print_recovery_outcome(&outcome);
                        }
                    } else {
                        let report = app.list_audio_capture_recoveries(args.session.as_deref())?;
                        if cli.json {
                            emit(true, &report)?;
                        } else {
                            print_recovery_report(&report);
                            if !cli.no_interactive
                                && io::stdin().is_terminal()
                                && io::stdout().is_terminal()
                                && report.candidates.iter().any(|candidate| candidate.recoverable)
                            {
                                println!(
                                    "Pour importer une capture, saisis son identifiant exact ; Entrée seule conserve les artefacts."
                                );
                                print!("Identifiant de capture > ");
                                io::stdout().flush()?;
                                let mut selected = String::new();
                                io::stdin().read_line(&mut selected)?;
                                let selected = selected.trim();
                                if !selected.is_empty() {
                                    if let Some(session_reference) = args.session.as_deref() {
                                        let scoped = app.list_audio_capture_recoveries(Some(
                                            session_reference,
                                        ))?;
                                        if !scoped.candidates.iter().any(|candidate| {
                                            candidate.capture_id == selected
                                                && candidate.recoverable
                                        }) {
                                            anyhow::bail!(
                                                "la capture `{selected}` n'est pas récupérable dans la séance `{session_reference}`"
                                            );
                                        }
                                    }
                                    let selected_session = report
                                        .candidates
                                        .iter()
                                        .find(|candidate| candidate.capture_id == selected)
                                        .map(|candidate| candidate.session_id.clone());
                                    let outcome = app.recover_audio_capture(selected)?;
                                    if let Some(session_reference) = selected_session.as_deref() {
                                        app.use_reference(session_reference)?;
                                    }
                                    print_recovery_outcome(&outcome);
                                }
                            }
                        }
                    }
                }
                Command::Doc { command } => match command {
                    DocCommand::Add(args) => {
                        let result = run_ingest_add(&app, &args, cli.json)?;
                        if let Some(reference) = args.session.as_deref().or(args.course.as_deref())
                        {
                            app.use_reference(reference)?;
                        }
                        emit(cli.json, &result)?;
                        if !cli.json {
                            print_ingest_next_actions(&app, &result.material);
                        }
                    }
                    DocCommand::List(args) => {
                        let entries = list_doc_entries(&app, &args)?;
                        if cli.json {
                            emit(true, &entries)?;
                        } else {
                            print_doc_list(&app, &entries);
                        }
                    }
                    DocCommand::Show { reference } => {
                        emit(cli.json, &app.show_material(&reference)?)?
                    }
                    DocCommand::Open { reference } => {
                        let material = app.show_material(&reference)?;
                        let path = app.vault().resolve_relative(&material.stored_path)?;
                        let opened_path = open_in_system_app(&path)?;
                        emit(
                            cli.json,
                            &serde_json::json!({
                                "status": "opened",
                                "resource": material.id,
                                "path": opened_path,
                            }),
                        )?;
                    }
                    DocCommand::Link { resource, sessions } => {
                        let sessions = if sessions.is_empty() {
                            vec![app.resolve_session_for_context(None)?.id.to_string()]
                        } else {
                            sessions
                        };
                        let linked = app.link_material(&resource, &sessions)?;
                        if sessions.len() == 1 {
                            if let Some(session_reference) = sessions.first() {
                                app.use_reference(session_reference)?;
                            }
                        }
                        emit(
                            cli.json,
                            &serde_json::json!({"new_links": linked, "requested_sessions": sessions.len()}),
                        )?;
                    }
                    DocCommand::Unlink { resource, session } => {
                        let session = app.resolve_session_for_context(session.as_deref())?;
                        app.unlink_material(&resource, &session.id.to_string())?;
                        emit(
                            cli.json,
                            &serde_json::json!({"status":"unlinked", "resource":resource, "session":session.id}),
                        )?;
                    }
                    DocCommand::Remove { reference } => {
                        if !cli.yes {
                            if cli.no_interactive || !io::stdin().is_terminal() {
                                bail!(
                                    "la suppression de ressource exige --yes en mode non interactif"
                                );
                            }
                            if !prompt_yes_no(&format!(
                                "Supprimer définitivement la ressource `{reference}` et ses dérivées ?"
                            ))? {
                                bail!("suppression de ressource annulée");
                            }
                        }
                        let material = app.remove_material(&reference)?;
                        emit(
                            cli.json,
                            &serde_json::json!({
                                "status": "removed",
                                "resource": material.id,
                                "original_name": material.original_name,
                                "stored_path": material.stored_path,
                            }),
                        )?;
                    }
                },
                Command::Use { reference } => {
                    let selected = app.use_reference(&reference)?;
                    let result = match selected {
                        SelectedReference::Course(id) => {
                            serde_json::json!({"type":"course", "id":id})
                        }
                        SelectedReference::Session(id) => {
                            serde_json::json!({"type":"session", "id":id})
                        }
                    };
                    emit(cli.json, &result)?;
                }
                Command::Find(args) => emit(cli.json, &app.find(&args.query, args.limit)?)?,
                Command::Index { command: IndexCommand::Rebuild } => {
                    let indexed = app.rebuild_search_index()?;
                    emit(cli.json, &serde_json::json!({"status":"rebuilt", "documents":indexed}))?;
                }
                Command::Audio { command } => match command {
                    AudioCommand::Devices => {
                        let devices = app.list_audio_input_devices()?;
                        if cli.json {
                            emit(true, &devices)?;
                        } else if devices.is_empty() {
                            println!(
                                "{}",
                                pretty::status_label("Aucun périphérique d'entrée audio détecté.")
                            );
                        } else {
                            let rows = devices
                                .iter()
                                .enumerate()
                                .map(|(index, device)| {
                                    let configuration = device.default_config.as_ref().map_or_else(
                                        || {
                                            device
                                                .configuration_error
                                                .clone()
                                                .unwrap_or_else(|| "indisponible".to_owned())
                                        },
                                        |config| {
                                            format!(
                                                "{} Hz · {} canal(aux) · {}",
                                                config.sample_rate_hz,
                                                config.channels,
                                                config.sample_format
                                            )
                                        },
                                    );
                                    vec![
                                        (index + 1).to_string(),
                                        device.name.clone(),
                                        if device.is_default { "Oui" } else { "Non" }.to_owned(),
                                        device
                                            .id
                                            .clone()
                                            .unwrap_or_else(|| "indisponible".to_owned()),
                                        configuration,
                                    ]
                                })
                                .collect::<Vec<_>>();
                            print!(
                                "{}",
                                pretty::render_table(
                                    &["#", "Périphérique", "Défaut", "ID", "Configuration"],
                                    &rows,
                                    &[],
                                )
                            );
                        }
                    }
                    AudioCommand::Inspect { reference } => {
                        let started_at = Instant::now();
                        let stderr_is_terminal = io::stderr().is_terminal();
                        let mut tick = 0_usize;
                        let mut report = |event: ExecutionProgress| {
                            render_progress_event(
                                event,
                                started_at,
                                &mut tick,
                                cli.json,
                                stderr_is_terminal,
                            );
                        };
                        let result = app.inspect_audio_with_progress(&reference, &mut report);
                        finish_progress_line(stderr_is_terminal, cli.json);
                        emit(cli.json, &result?)?;
                    }
                    AudioCommand::Play { reference, normalized } => {
                        let path = app.resolve_audio_playback_path(&reference, normalized)?;
                        let opened = open_in_system_app(&path)?;
                        emit(
                            cli.json,
                            &serde_json::json!({
                                "status": "opened",
                                "kind": if normalized { "normalized" } else { "original" },
                                "path": opened.display().to_string(),
                            }),
                        )?;
                    }
                    AudioCommand::Normalize { reference, enhance, open } => {
                        let started_at = Instant::now();
                        let stderr_is_terminal = io::stderr().is_terminal();
                        let mut tick = 0_usize;
                        let mut report = |event: ExecutionProgress| {
                            render_progress_event(
                                event,
                                started_at,
                                &mut tick,
                                cli.json,
                                stderr_is_terminal,
                            );
                        };
                        let options = AudioNormalizationOptions {
                            enhancement: enhance.into(),
                            ..AudioNormalizationOptions::default()
                        };
                        let result = app.normalize_audio_with_options_and_progress(
                            &reference,
                            options,
                            &mut report,
                        );
                        finish_progress_line(stderr_is_terminal, cli.json);
                        let outcome = result?;
                        if open {
                            let path = app.vault().resolve_relative(&outcome.output_path)?;
                            open_in_system_app(&path)?;
                        }
                        emit(cli.json, &outcome)?;
                    }
                },
                Command::Extract(args) => {
                    let defaults = load_defaults(&defaults_config_path()?)?;
                    let ocr = resolve_boolean_option(
                        args.ocr,
                        args.no_ocr,
                        defaults.values.get("extract.ocr").map(String::as_str),
                        nemo_config::defaults().document_extraction.ocr,
                    )?;
                    let requested_languages = args
                        .ocr_languages
                        .or_else(|| defaults.values.get("extract.ocr_languages").cloned())
                        .unwrap_or_else(|| nemo_config::defaults().document_extraction.ocr_languages.clone());
                    let languages = validate_ocr_languages(&requested_languages)?;
                    let result = app.extract_pdf(&args.reference, ocr, languages)?;
                    let extraction = &result.extraction;
                    let rendered = extraction
                        .pages
                        .iter()
                        .map(|page| {
                            let blocks = page
                                .blocks
                                .iter()
                                .map(|block| {
                                    let origin = match block.origin {
                                        nemo_docs::ExtractionOrigin::Native => "NATIF",
                                        nemo_docs::ExtractionOrigin::Ocr => "OCR",
                                    };
                                    let image = block
                                        .image_index
                                        .map(|index| format!(" · image {index}"))
                                        .unwrap_or_default();
                                    let overlap = if block.possible_overlap_with_native {
                                        " · chevauchement possible avec le natif"
                                    } else {
                                        ""
                                    };
                                    format!("[{origin}{image}{overlap}]\n{}", block.text)
                                })
                                .collect::<Vec<_>>()
                                .join("\n\n");
                            let content = if page.blocks.is_empty() { &page.text } else { &blocks };
                            format!(
                                "--- Page {} ({:?}) ---\n{}\n",
                                page.page_number, page.extraction_method, content
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    if let Some(path) = args.output.as_deref() {
                        let bytes = if cli.json {
                            serde_json::to_vec_pretty(extraction)?
                        } else {
                            rendered.into_bytes()
                        };
                        write_new_export(path, &bytes)?;
                        if cli.json {
                            emit(
                                true,
                                &serde_json::json!({
                                    "status": "exported",
                                    "path": path.display().to_string(),
                                    "pages": extraction.pages.len(),
                                    "job_reference": result.job.id.short_ref(),
                                    "run_reference": result.run.id.short_ref(),
                                    "artifact_path": result.output_path,
                                }),
                            )?;
                        } else {
                            println!("Extraction exportée : {}", path.display());
                            println!(
                                "Pages : {} · avec natif : {} · avec OCR : {} · mixtes : {} · OCR tentées : {} · images détectées : {} · vides : {}",
                                extraction.pages.len(),
                                extraction.native_pages,
                                extraction.ocr_pages,
                                extraction.mixed_pages,
                                extraction.ocr_attempted_pages,
                                extraction.embedded_images_detected,
                                extraction.empty_pages
                            );
                            println!(
                                "Job / run : {} / {}",
                                result.job.id.short_ref(),
                                result.run.id.short_ref()
                            );
                            println!("Artefact Nemo : {}", result.output_path);
                            if args.open {
                                open_in_system_app(path)?;
                            }
                        }
                    } else if cli.json {
                        emit(true, &result)?;
                        if args.open {
                            let artifact = app.vault().resolve_relative(&result.output_path)?;
                            open_in_system_app(&artifact)?;
                        }
                    } else {
                        println!(
                            "Pages : {} · avec natif : {} · avec OCR : {} · mixtes : {} · OCR tentées : {} · images détectées : {} · vides : {}",
                            extraction.pages.len(),
                            extraction.native_pages,
                            extraction.ocr_pages,
                            extraction.mixed_pages,
                            extraction.ocr_attempted_pages,
                            extraction.embedded_images_detected,
                            extraction.empty_pages
                        );
                        println!(
                            "Job / run : {} / {}",
                            result.job.id.short_ref(),
                            result.run.id.short_ref()
                        );
                        println!("Artefact Nemo : {}", result.output_path);
                        if args.open {
                            let artifact = app.vault().resolve_relative(&result.output_path)?;
                            open_in_system_app(&artifact)?;
                        } else {
                            println!(
                                "Le texte complet est conservé dans l’artefact JSON et n’est pas réaffiché dans le terminal."
                            );
                            println!(
                                "Utilise --output FICHIER pour exporter du texte ou --open pour l’ouvrir."
                            );
                        }
                    }
                }
                Command::Build(args) => {
                    if args.list_builds {
                        if args.session.is_some()
                            || args.open
                            || args.list_elements
                            || args.output.is_some()
                            || args.theme.is_some()
                            || args.theme_file.is_some()
                            || args.include.is_some()
                            || args.exclude.is_some()
                        {
                            bail!(
                                "--list-builds s'utilise seul, avec --course et éventuellement --json"
                            );
                        }
                        let course_reference = args
                            .course
                            .as_deref()
                            .context("--course est requis avec --list-builds")?;
                        let course = app.show_course(course_reference)?;
                        let records = list_pdf_builds(&app, &course.id.to_string())?;
                        if cli.json {
                            let builds = records
                                .iter()
                                .map(|record| {
                                    let mut value = serde_json::to_value(record)?;
                                    value["available"] = serde_json::Value::Bool(
                                        build_file_exists(&record.output_path)?,
                                    );
                                    value["open_command"] = serde_json::Value::String(
                                        open_command(Path::new(&record.output_path)),
                                    );
                                    Ok(value)
                                })
                                .collect::<Result<Vec<_>>>()?;
                            emit(
                                true,
                                &serde_json::json!({
                                    "status": "builds_listed",
                                    "course_id": course.id.to_string(),
                                    "course_title": course.name,
                                    "count": builds.len(),
                                    "builds": builds,
                                }),
                            )?;
                        } else {
                            print_pdf_builds(&course.name, &records)?;
                        }
                        return Ok(ExitCode::SUCCESS);
                    }
                    if args.open && args.list_elements {
                        bail!("--open ne s'utilise pas avec --list-elements");
                    }
                    let options = SelectionOptions::parse(
                        args.profile.into(),
                        args.include.as_deref(),
                        args.exclude.as_deref(),
                        args.detail_level.into(),
                    )?;
                    let session = app.resolve_session_for_context(args.session.as_deref())?;
                    if args.session.is_some() {
                        app.use_reference(&session.id.to_string())?;
                    }
                    let detail_level = match args.detail_level {
                        PdfBuildDetailLevel::Compact => "compact",
                        PdfBuildDetailLevel::Standard => "standard",
                        PdfBuildDetailLevel::Detailed => "detailed",
                    };
                    match args.format {
                        PdfBuildFormat::Pdf => {
                            if args.list_elements {
                                if args.output.is_some()
                                    || args.open
                                    || args.theme.is_some()
                                    || args.theme_file.is_some()
                                {
                                    bail!(
                                        "--output et les options de thème ne s'utilisent pas avec --list-elements"
                                    );
                                }
                                let catalog =
                                    app.load_digest_export_catalog(&session.id.to_string())?;
                                let selected_categories = match options.resolve(&catalog.catalog) {
                                    Ok(categories) => categories,
                                    Err(nemo_export::ExportError::EmptySelection)
                                        if args.include.is_none() && args.exclude.is_none() =>
                                    {
                                        Vec::new()
                                    }
                                    Err(error) => return Err(error.into()),
                                };
                                let output = serde_json::json!({
                                    "status": "catalog",
                                    "format": "pdf",
                                    "run_reference": catalog.run_reference,
                                    "session_id": catalog.session_id,
                                    "session_title": catalog.session_title,
                                    "review_revision": catalog.review_revision,
                                    "catalog": catalog.catalog,
                                    "profile": options.profile.as_str(),
                                    "detail_level": detail_level,
                                    "selected_categories": selected_categories.iter().map(|category| category.as_str()).collect::<Vec<_>>(),
                                });
                                if cli.json {
                                    emit(true, &output)?;
                                } else {
                                    print_pdf_export_catalog(
                                        &catalog,
                                        options.profile,
                                        detail_level,
                                        &selected_categories,
                                    );
                                }
                            } else {
                                let theme_bundle = args
                                    .theme
                                    .as_deref()
                                    .map(|name| {
                                        pdf_export::load_theme(&pdf_themes_directory()?, name)
                                    })
                                    .transpose()?;
                                let theme = match (
                                    theme_bundle.as_ref(),
                                    args.theme_file.as_deref(),
                                ) {
                                    (Some(bundle), None) => bundle.theme.clone(),
                                    (None, Some(path)) => read_pdf_theme_file(path)?,
                                    (None, None) => PdfTheme::default(),
                                    (Some(_), Some(_)) => {
                                        bail!(
                                            "--theme et --theme-file sont mutuellement exclusifs"
                                        );
                                    }
                                };
                                let document = app.build_digest_export_document(
                                    &session.id.to_string(),
                                    &options,
                                )?;
                                let output_path = match args.output.clone() {
                                    Some(path) => path,
                                    None => {
                                        let timestamp = SystemTime::now()
                                            .duration_since(UNIX_EPOCH)
                                            .context("horloge système antérieure à l'époque Unix")?
                                            .as_nanos();
                                        PathBuf::from(format!(
                                            "nemo-{}-r{}-{timestamp}.pdf",
                                            session.id.short_ref(),
                                            document.metadata.review_revision
                                        ))
                                    }
                                };
                                let manifest_path = pdf_export::compile_pdf_document(
                                    &document,
                                    &theme,
                                    theme_bundle.as_ref(),
                                    &output_path,
                                )?;
                                let output_path =
                                    fs::canonicalize(&output_path).with_context(|| {
                                        format!(
                                            "résolution du PDF construit {}",
                                            output_path.display()
                                        )
                                    })?;
                                let manifest_path =
                                    fs::canonicalize(&manifest_path).with_context(|| {
                                        format!(
                                            "résolution du manifeste PDF {}",
                                            manifest_path.display()
                                        )
                                    })?;
                                let build_record_path = record_pdf_build(
                                    &app,
                                    &session,
                                    &document,
                                    "pdf",
                                    &output_path,
                                    Some(&manifest_path),
                                )?;
                                let open_command = open_command(&output_path);
                                if args.open {
                                    open_in_system_app(&output_path)?;
                                }
                                let mut output = serde_json::json!({
                                    "status": "pdf_created",
                                    "format": "pdf",
                                    "path": output_path.display().to_string(),
                                    "manifest_path": manifest_path.display().to_string(),
                                    "run_reference": document.metadata.digest_run_ref,
                                    "session_id": session.id.to_string(),
                                    "review_revision": document.metadata.review_revision,
                                    "profile": document.profile.as_str(),
                                    "detail_level": detail_level,
                                    "selected_categories": document.selected_categories.iter().map(|category| category.as_str()).collect::<Vec<_>>(),
                                    "theme": theme.theme.name,
                                    "open_command": open_command,
                                    "catalog_record": build_record_path.display().to_string(),
                                });
                                if args.open {
                                    output["opened"] = serde_json::Value::Bool(true);
                                }
                                if cli.json {
                                    emit(true, &output)?;
                                } else {
                                    println!("PDF créé : {}", output_path.display());
                                    println!("Manifeste : {}", manifest_path.display());
                                    println!("Ouvrir : {open_command}");
                                    println!("Catalogue : {}", build_record_path.display());
                                    if args.open {
                                        println!("Ouvert dans l'application système.");
                                    }
                                    println!(
                                        "Run {} · révision de revue {} · thème {}",
                                        document.metadata.digest_run_ref,
                                        document.metadata.review_revision,
                                        theme.theme.name
                                    );
                                }
                            }
                        }
                        PdfBuildFormat::Typst => {
                            if args.list_elements {
                                bail!("--list-elements est réservé au format pdf");
                            }
                            if args.theme.is_some() {
                                bail!(
                                    "--theme sélectionne un thème installé pour la compilation PDF ; utilisez --theme-file pour un rendu Typst seul"
                                );
                            }
                            let output_path = args
                                .output
                                .as_deref()
                                .context("--output PATH est requis avec `--format typst`")?;
                            if output_path.extension().and_then(|extension| extension.to_str())
                                != Some("typ")
                            {
                                bail!("le fichier source Typst doit porter l'extension .typ");
                            }
                            let theme = match args.theme_file.as_deref() {
                                Some(path) => read_pdf_theme_file(path)?,
                                None => PdfTheme::default(),
                            };
                            let document = app
                                .build_digest_export_document(&session.id.to_string(), &options)?;
                            let source = render_typst_source(&document, &theme)?;
                            write_new_export(output_path, source.as_bytes())?;
                            let output_path = fs::canonicalize(output_path).with_context(|| {
                                format!(
                                    "résolution de la source Typst construite {}",
                                    output_path.display()
                                )
                            })?;
                            let build_record_path = record_pdf_build(
                                &app,
                                &session,
                                &document,
                                "typst",
                                &output_path,
                                None,
                            )?;
                            let open_command = open_command(&output_path);
                            if args.open {
                                open_in_system_app(&output_path)?;
                            }
                            let mut output = serde_json::json!({
                                "status": "typst_source_created",
                                "format": "typst",
                                "path": output_path.display().to_string(),
                                "run_reference": document.metadata.digest_run_ref,
                                "session_id": session.id.to_string(),
                                "review_revision": document.metadata.review_revision,
                                "profile": document.profile.as_str(),
                                "detail_level": detail_level,
                                "selected_categories": document.selected_categories.iter().map(|category| category.as_str()).collect::<Vec<_>>(),
                                "theme": theme.theme.name,
                                "open_command": open_command,
                                "catalog_record": build_record_path.display().to_string(),
                            });
                            if args.open {
                                output["opened"] = serde_json::Value::Bool(true);
                            }
                            if cli.json {
                                emit(true, &output)?;
                            } else {
                                println!("Source Typst créé : {}", output_path.display());
                                println!("Ouvrir : {open_command}");
                                println!("Catalogue : {}", build_record_path.display());
                                if args.open {
                                    println!("Ouverte dans l'application système.");
                                }
                                println!(
                                    "Run {} · révision de revue {} · thème {}",
                                    document.metadata.digest_run_ref,
                                    document.metadata.review_revision,
                                    theme.theme.name
                                );
                            }
                        }
                    }
                }
                Command::Transcribe(args) => {
                    let defaults = load_defaults(&defaults_config_path()?)?;
                    let model = args.model
                        .or_else(|| defaults.values.get("transcription.model").map(PathBuf::from))
                        .or_else(|| std::env::var_os("NEMO_WHISPER_MODEL").map(PathBuf::from))
                        .context("modèle Whisper absent ; passe --model PATH ou configure `nemo config defaults set transcription.model PATH`")?;
                    let language = args
                        .language
                        .or_else(|| defaults.values.get("transcription.language").cloned())
                        .unwrap_or_else(|| nemo_config::defaults().transcription.language.clone());
                    let threads = args
                        .threads
                        .or_else(|| {
                            defaults
                                .values
                                .get("transcription.threads")
                                .and_then(|value| value.parse::<usize>().ok())
                        })
                        .unwrap_or(nemo_config::defaults().transcription.threads);
                    if !(1..=64).contains(&threads) {
                        anyhow::bail!("le nombre de threads doit être compris entre 1 et 64");
                    }
                    let lexicon_terms = match args.lexicon.as_deref() {
                        Some(path) => read_lexicon_file(path)?,
                        None => Vec::new(),
                    };
                    let options = TranscriptionOptions {
                        language,
                        threads,
                        initial_prompt: args.prompt,
                        lexicon_terms,
                    };
                    let started_at = Instant::now();
                    let stderr_is_terminal = io::stderr().is_terminal();
                    let mut tick = 0_usize;
                    let mut report = |event: ExecutionProgress| {
                        render_progress_event(
                            event,
                            started_at,
                            &mut tick,
                            cli.json,
                            stderr_is_terminal,
                        );
                    };
                    let result = app.transcribe_audio_with_progress(
                        &args.reference,
                        &model,
                        options,
                        &mut report,
                    );
                    finish_progress_line(stderr_is_terminal, cli.json);
                    let outcome = result?;
                    if cli.json {
                        emit(true, &outcome)?;
                    } else {
                        print_transcription_summary(&outcome);
                        print_transcription_next_actions(&app, &outcome.material_id);
                    }
                }
                Command::Digest { command: DigestCommand::Prepare(args) } => {
                    let defaults = load_defaults(&defaults_config_path()?)?;
                    let session = app.resolve_session_for_context(args.session.as_deref())?;
                    let ocr = resolve_boolean_option(
                        args.ocr,
                        args.no_ocr,
                        defaults.values.get("extract.ocr").map(String::as_str),
                        nemo_config::defaults().document_extraction.ocr,
                    )?;
                    let requested_languages = args
                        .ocr_languages
                        .or_else(|| defaults.values.get("extract.ocr_languages").cloned())
                        .unwrap_or_else(|| nemo_config::defaults().document_extraction.ocr_languages.clone());
                    let languages = validate_ocr_languages(&requested_languages)?;
                    let session_reference = session.id.to_string();
                    let packet = app.prepare_digest_context(
                        &session_reference,
                        ocr,
                        languages,
                        &args.excluded_materials,
                    )?;
                    if args.session.is_some() {
                        app.use_reference(&session_reference)?;
                    }
                    let path = format!(
                        ".nemo/digests/prepared/{}/{}.json",
                        packet.session_id, packet.packet_id
                    );
                    let plan_path = format!(
                        ".nemo/digests/plans/{}/{}.json",
                        packet.session_id, packet.packet_id
                    );
                    if cli.json {
                        emit(
                            true,
                            &serde_json::json!({
                                "status": packet.status,
                                "packet_id": packet.packet_id,
                                "session_id": packet.session_id,
                                "session_title": packet.session_title,
                                "chunk_count": packet.chunks.len(),
                                "lexicon_term_count": packet.lexicon_terms.len(),
                                "omitted_material_count": packet.omitted_materials.len(),
                                "omitted_materials": packet.omitted_materials,
                                "path": path,
                                "generation_plan_path": plan_path,
                            }),
                        )?;
                    } else {
                        print!(
                            "{}",
                            pretty::heading("Paquet de contexte préparé — aucun digest IA généré")
                        );
                        print!(
                            "{}",
                            pretty::label_value(
                                "Séance",
                                &format!("{} · {}", packet.session_title, packet.session_id)
                            )
                        );
                        print!(
                            "{}",
                            pretty::label_value(
                                "Contenu",
                                &format!(
                                    "{} extrait(s) · {} terme(s) de lexique · {} ressource(s) ignorée(s)",
                                    packet.chunks.len(),
                                    packet.lexicon_terms.len(),
                                    packet.omitted_materials.len()
                                ),
                            )
                        );
                        print!("{}", pretty::label_value("Fichier", &path));
                        print!("{}", pretty::label_value("Plan de génération", &plan_path));
                        for omitted in packet.omitted_materials {
                            println!(
                                "{}",
                                pretty::status_label(&format!(
                                    "Ignoré : {} [{}] — {}",
                                    omitted.title, omitted.media_kind, omitted.reason
                                ))
                            );
                        }
                    }
                }
                Command::Digest { command: DigestCommand::Run(args) } => {
                    let registry = load_provider_registry(&provider_config_path()?)?;
                    let defaults = load_defaults(&defaults_config_path()?)?;
                    let detail_level =
                        resolve_digest_detail_level(args.detail_level.as_deref(), &defaults)?;
                    let available = registry
                        .providers
                        .iter()
                        .map(|profile| profile.id.clone())
                        .collect::<Vec<_>>();
                    let resolved_provider = defaults
                        .resolve(
                            "digest.provider",
                            args.provider.as_deref(),
                            registry.default_provider.as_deref(),
                            &available,
                        )
                        .context("impossible de choisir le fournisseur LLM")?;
                    let stored_profile =
                        registry.get(&resolved_provider.value).cloned().with_context(|| {
                            format!("profil fournisseur `{}` introuvable", resolved_provider.value)
                        })?;
                    let mut profile = stored_profile.clone();
                    apply_digest_profile_defaults(&mut profile, args.model.as_deref(), &defaults)?;
                    if !stored_profile.fallback_profiles.is_empty()
                        && profile.model != stored_profile.model
                    {
                        bail!(
                            "le modèle a été remplacé pour ce run, mais la chaîne fallback est liée aux limites de contexte du modèle enregistré ; modifie le profil avec `nemo config providers add` avant d'utiliser un autre modèle"
                        );
                    }
                    let session = app.resolve_session_for_context(args.session.as_deref())?;
                    let session_reference = session.id.to_string();
                    let route_profiles = registry.fallback_chain(&profile.id).context(
                        "impossible de résoudre la chaîne fallback du fournisseur digest",
                    )?;
                    let provider_owner: Box<dyn LlmProvider> = if route_profiles.len() == 1 {
                        Box::new(ProviderAdapter::from_profile(
                            profile.clone(),
                            &KeyringCredentialResolver,
                        )?)
                    } else {
                        let mut routes = Vec::with_capacity(route_profiles.len());
                        for route_profile in route_profiles {
                            let mut route_profile = if route_profile.id == profile.id {
                                profile.clone()
                            } else {
                                route_profile
                            };
                            if route_profile.id != profile.id {
                                apply_digest_non_model_defaults(&mut route_profile, &defaults)
                                    .context(
                                        "application des paramètres digest au profil fallback",
                                    )?;
                            }
                            match ProviderAdapter::from_profile(
                                route_profile.clone(),
                                &KeyringCredentialResolver,
                            ) {
                                Ok(adapter) => routes.push(ProviderRoute::available(
                                    route_profile,
                                    Box::new(adapter),
                                )?),
                                Err(_) => routes.push(ProviderRoute::unavailable(route_profile)?),
                            }
                        }
                        Box::new(FallbackProvider::new_with_runtime_manager(
                            routes,
                            ProviderRuntimeManager::global(),
                        )?)
                    };
                    let mut progress = DigestProgressReporter::new(cli.json)?;
                    progress.report(ExecutionProgress::activity(format!(
                        "Digest — {} · profil {} · modèle {}",
                        session.title, profile.id, profile.model
                    )));
                    let generation = app.run_digest_with_detail_level_and_progress(
                        &session_reference,
                        args.packet_reference.as_deref(),
                        &profile,
                        provider_owner.as_ref(),
                        detail_level,
                        &mut |event| progress.report(event),
                    );
                    progress.finish()?;
                    let outcome = match generation {
                        Ok(outcome) => outcome,
                        Err(error) => {
                            let detail = format!("{error:#}");
                            if !cli.json
                                && (detail.contains("503")
                                    || detail.contains("502")
                                    || detail.contains("504"))
                            {
                                eprintln!(
                                    "\nLe fournisseur est temporairement indisponible. La préparation et le dernier paquet sont conservés."
                                );
                                eprintln!(
                                    "Attends quelques instants, puis relance : nemo digest run"
                                );
                            } else if !cli.json && detail.contains("429") {
                                eprintln!("\nLe quota ou le débit du fournisseur est atteint.");
                                eprintln!(
                                    "Vérifie le compte Gemini puis relance : nemo digest run"
                                );
                            }
                            return Err(error.into());
                        }
                    };
                    if args.session.is_some() {
                        app.use_reference(&session_reference)?;
                    }
                    if cli.json {
                        emit(true, &outcome)?;
                    } else {
                        print!(
                            "{}",
                            pretty::heading("Digest généré et validé — revue humaine requise")
                        );
                        print!(
                            "{}",
                            pretty::label_value(
                                "Séance",
                                &format!("{} · {}", outcome.session_title, outcome.session_id)
                            )
                        );
                        print!(
                            "{}",
                            pretty::label_value(
                                "Fournisseur demandé",
                                &format!(
                                    "{} / {} / {}",
                                    outcome.provider_profile_id,
                                    outcome.provider_kind,
                                    outcome.model
                                ),
                            )
                        );
                        print!(
                            "{}",
                            pretty::label_value(
                                "Profils utilisés",
                                &if outcome.provider_profiles_used.is_empty() {
                                    "aucun".to_owned()
                                } else {
                                    outcome.provider_profiles_used.join(", ")
                                },
                            )
                        );
                        print!(
                            "{}",
                            pretty::label_value(
                                "Éléments / état",
                                &format!("{} · {}", outcome.item_count, outcome.review_state),
                            )
                        );
                        print!(
                            "{}",
                            pretty::label_value(
                                "Job / run",
                                &format!("{} · {}", outcome.job_reference, outcome.run_reference),
                            )
                        );
                        print!("{}", pretty::label_value("Digest", &outcome.digest_path));
                        print!(
                            "{}",
                            pretty::label_value("Réponse brute", &outcome.raw_response_path)
                        );
                    }
                }
                Command::Digest {
                    command: DigestCommand::Runs { command: DigestRunsCommand::List { limit } },
                } => {
                    let runs = app.list_resumable_digest_runs(limit)?;
                    if cli.json {
                        emit(true, &runs)?;
                    } else if runs.is_empty() {
                        println!(
                            "Aucun run Map-Reduce avec checkpoints de reprise n'a été trouvé parmi les 100 derniers jobs."
                        );
                    } else {
                        let rows = runs
                            .iter()
                            .map(|run| {
                                vec![
                                    run.run_reference.clone(),
                                    format!("{} / {}", run.job_state, run.run_state),
                                    format!("{} / {}", run.attempt_count, run.max_attempts),
                                    format!("{} / {}", run.map_succeeded_count, run.map_unit_count),
                                    run.map_checkpoint_state.clone(),
                                    run.provider_profile_id.clone(),
                                    if run.can_resume {
                                        "oui".to_owned()
                                    } else {
                                        "non".to_owned()
                                    },
                                ]
                            })
                            .collect::<Vec<_>>();
                        print!(
                            "{}",
                            pretty::render_table(
                                &[
                                    "Run",
                                    "Job / tentative",
                                    "Essais",
                                    "Map validé",
                                    "Checkpoint Map",
                                    "Profil",
                                    "Reprise"
                                ],
                                &rows,
                                &[1, 2, 3, 6],
                            )
                        );
                        for run in runs.iter().filter(|run| {
                            run.failure_message.is_some() || run.map_unit_error.is_some()
                        }) {
                            println!("\nDiagnostic du run {} :", run.run_reference);
                            if let Some(code) = run.failure_code.as_deref() {
                                println!("  Code : {code}");
                            }
                            if let Some(message) = run.failure_message.as_deref() {
                                println!("  Échec du traitement : {message}");
                            }
                            if let Some(unit_id) = run.failed_map_unit.as_deref() {
                                println!("  Unité Map : {unit_id}");
                            }
                            if let Some(message) = run.map_unit_error.as_deref() {
                                println!("  Détail Map : {message}");
                            }
                            println!("  Détails complets : nemo jobs show {}", run.job_reference);
                        }
                        for run in runs.iter().filter(|run| !run.can_resume) {
                            if let Some(reason) = run.unavailable_reason.as_deref() {
                                println!("{} : {}", run.run_reference, reason);
                                if reason.starts_with("nombre maximal de tentatives atteint")
                                    && run.max_attempts < MAX_FORCED_DIGEST_JOB_ATTEMPTS
                                {
                                    println!(
                                        "  Tentative supplémentaire explicite : nemo digest resume {} --force",
                                        run.run_reference,
                                    );
                                }
                            }
                        }
                        println!("Reprendre : nemo digest resume <run-ref> [--force]");
                    }
                }
                Command::Digest { command: DigestCommand::Plan(args) } => {
                    let registry = load_provider_registry(&provider_config_path()?)?;
                    let defaults = load_defaults(&defaults_config_path()?)?;
                    let available = registry
                        .providers
                        .iter()
                        .map(|profile| profile.id.clone())
                        .collect::<Vec<_>>();
                    let selected = defaults
                        .resolve(
                            "digest.provider",
                            args.provider.as_deref(),
                            registry.default_provider.as_deref(),
                            &available,
                        )
                        .context("impossible de choisir le fournisseur LLM")?;
                    let profile = registry.get(&selected.value).ok_or_else(|| {
                        anyhow::anyhow!("profil fournisseur `{}` introuvable", selected.value)
                    })?;
                    let report =
                        app.inspect_digest_plan(&args.reference, args.packet.as_deref(), profile)?;
                    if cli.json {
                        emit(true, &report)?;
                    } else {
                        println!("{}", serde_json::to_string_pretty(&report)?);
                    }
                }
                Command::Digest { command: DigestCommand::Estimate(args) } => {
                    let registry = load_provider_registry(&provider_config_path()?)?;
                    let defaults = load_defaults(&defaults_config_path()?)?;
                    let available = registry
                        .providers
                        .iter()
                        .map(|profile| profile.id.clone())
                        .collect::<Vec<_>>();
                    let selected = defaults
                        .resolve(
                            "digest.provider",
                            args.provider.as_deref(),
                            registry.default_provider.as_deref(),
                            &available,
                        )
                        .context("impossible de choisir le fournisseur LLM")?;
                    let profile = registry.get(&selected.value).ok_or_else(|| {
                        anyhow::anyhow!("profil fournisseur `{}` introuvable", selected.value)
                    })?;
                    let report =
                        app.inspect_digest_plan(&args.reference, args.packet.as_deref(), profile)?;
                    if cli.json {
                        emit(true, &report)?;
                    } else {
                        println!("{}", serde_json::to_string_pretty(&report)?);
                    }
                }
                Command::Digest { command: DigestCommand::Usage(args) } => {
                    let report = app.digest_run_diagnostics(&args.run_ref)?;
                    if cli.json {
                        emit(true, &report)?;
                    } else {
                        println!("{}", serde_json::to_string_pretty(&report)?);
                    }
                }
                Command::Digest {
                    command:
                        DigestCommand::Runs { command: DigestRunsCommand::Show { run_ref, budget } },
                } => {
                    let diagnostics = app.digest_run_diagnostics(&run_ref)?;
                    let report = if budget {
                        serde_json::json!({
                            "run_reference": diagnostics["run_reference"],
                            "provider_profile_id": diagnostics["provider_profile_id"],
                            "model": diagnostics["model"],
                            "budgets": diagnostics["budgets"],
                            "request_index": diagnostics["request_index"],
                        })
                    } else {
                        diagnostics
                    };
                    if cli.json {
                        emit(true, &report)?;
                    } else {
                        println!("{}", serde_json::to_string_pretty(&report)?);
                    }
                }
                Command::Digest { command: DigestCommand::Resume(args) } => {
                    let candidates = app.list_resumable_digest_runs(100)?;
                    let matching = candidates
                        .iter()
                        .filter(|candidate| {
                            candidate.run_reference.eq_ignore_ascii_case(&args.run_reference)
                                || candidate.run_id.eq_ignore_ascii_case(&args.run_reference)
                        })
                        .collect::<Vec<_>>();
                    let candidate = match matching.as_slice() {
                        [candidate] => *candidate,
                        [] => bail!(
                            "run digest reprenable `{}` introuvable dans les 100 derniers jobs ; utilise `nemo digest runs list`",
                            args.run_reference
                        ),
                        _ => bail!(
                            "référence de run ambiguë `{}` ; utilise une référence plus longue",
                            args.run_reference
                        ),
                    };
                    let exhausted_attempts =
                        candidate.unavailable_reason.as_deref().is_some_and(|reason| {
                            reason.starts_with("nombre maximal de tentatives atteint")
                        });
                    if !candidate.can_resume && !(args.force && exhausted_attempts) {
                        bail!(
                            "le run {} n'est pas reprenable : {}",
                            candidate.run_reference,
                            candidate.unavailable_reason.as_deref().unwrap_or("état incompatible")
                        );
                    }
                    let registry = load_provider_registry(&provider_config_path()?)?;
                    let mut profile = registry
                        .get(&candidate.provider_profile_id)
                        .cloned()
                        .with_context(|| {
                            format!(
                                "le profil fournisseur d'origine `{}` n'existe plus",
                                candidate.provider_profile_id
                            )
                        })?;
                    // `digest run` applique les defaults transversaux au profil avant
                    // d'enregistrer les options du run. La reprise doit reconstruire
                    // le même profil effectif ; capacités et ratios peuvent évoluer,
                    // mais l'identité du modèle et de son endpoint reste vérifiée.
                    let defaults = load_defaults(&defaults_config_path()?)?;
                    let detail_level = resolve_digest_detail_level(None, &defaults)?;
                    apply_digest_profile_defaults(
                        &mut profile,
                        Some(candidate.model.as_str()),
                        &defaults,
                    )
                    .context("restauration des paramètres digest du run source")?;
                    let route_profiles = registry.fallback_chain(&profile.id).context(
                        "impossible de résoudre la chaîne fallback du fournisseur d'origine",
                    )?;
                    let provider_owner: Box<dyn LlmProvider> = if route_profiles.len() == 1 {
                        Box::new(ProviderAdapter::from_profile(
                            profile.clone(),
                            &KeyringCredentialResolver,
                        )?)
                    } else {
                        let mut routes = Vec::with_capacity(route_profiles.len());
                        for route_profile in route_profiles {
                            let mut route_profile = if route_profile.id == profile.id {
                                profile.clone()
                            } else {
                                route_profile
                            };
                            if route_profile.id != profile.id {
                                apply_digest_non_model_defaults(&mut route_profile, &defaults)
                                    .context(
                                        "application des paramètres digest au profil fallback",
                                    )?;
                            }
                            match ProviderAdapter::from_profile(
                                route_profile.clone(),
                                &KeyringCredentialResolver,
                            ) {
                                Ok(adapter) => routes.push(ProviderRoute::available(
                                    route_profile,
                                    Box::new(adapter),
                                )?),
                                Err(_) => routes.push(ProviderRoute::unavailable(route_profile)?),
                            }
                        }
                        Box::new(FallbackProvider::new_with_runtime_manager(
                            routes,
                            ProviderRuntimeManager::global(),
                        )?)
                    };
                    let mut progress = DigestProgressReporter::new(cli.json)?;
                    progress.report(ExecutionProgress::activity(format!(
                        "Reprise de {} avec {} / {}",
                        candidate.run_reference, profile.id, profile.model
                    )));
                    let resumed = app.resume_digest_run_with_force_and_detail_level_and_progress(
                        &candidate.run_reference,
                        &profile,
                        provider_owner.as_ref(),
                        args.force,
                        detail_level,
                        &mut |event| progress.report(event),
                    );
                    progress.finish()?;
                    let outcome = resumed?;
                    if args.force
                        && candidate.attempt_count >= candidate.max_attempts
                        && !cli.json
                        && !cli.quiet
                    {
                        eprintln!(
                            "Option --force appliquée : plafond porté de {} à {} tentatives (maximum absolu : {}).",
                            candidate.max_attempts,
                            candidate.max_attempts.saturating_add(1),
                            MAX_FORCED_DIGEST_JOB_ATTEMPTS,
                        );
                    }
                    if cli.json {
                        emit(true, &outcome)?;
                    } else {
                        print!(
                            "{}",
                            pretty::heading("Digest repris et validé — revue humaine requise")
                        );
                        print!("{}", pretty::label_value("Nouveau run", &outcome.run_reference));
                        print!("{}", pretty::label_value("Job", &outcome.job_reference));
                        print!("{}", pretty::label_value("Profil", &outcome.provider_profile_id));
                        print!(
                            "{}",
                            pretty::label_value("Éléments", &outcome.item_count.to_string())
                        );
                        print!("{}", pretty::label_value("Digest", &outcome.digest_path));
                    }
                }
                Command::Review(args) => match args.action {
                    None => {
                        let review = app.load_digest_review(&args.run_reference)?;
                        app.use_reference(&review.session_id)?;
                        if cli.json {
                            emit(true, &review)?;
                        } else {
                            print_digest_review(&review);
                        }
                    }
                    Some(ReviewAction::Approve { item_id }) => {
                        let outcome = app.review_digest_item(
                            &args.run_reference,
                            &item_id,
                            DigestReviewDecision::Approve,
                            None,
                        )?;
                        app.use_reference(&outcome.session_id)?;
                        emit(cli.json, &outcome)?;
                    }
                    Some(ReviewAction::Reject { item_id, reason }) => {
                        let outcome = app.review_digest_item(
                            &args.run_reference,
                            &item_id,
                            DigestReviewDecision::Reject,
                            reason.as_deref(),
                        )?;
                        app.use_reference(&outcome.session_id)?;
                        emit(cli.json, &outcome)?;
                    }
                    Some(ReviewAction::Edit { item_id, content, latex, explanation }) => {
                        let outcome = app.edit_digest_item_fields(
                            &args.run_reference,
                            &item_id,
                            content.as_deref(),
                            latex.as_deref(),
                            explanation.as_deref(),
                        )?;
                        app.use_reference(&outcome.session_id)?;
                        emit(cli.json, &outcome)?;
                    }
                    Some(ReviewAction::Adopt) => {
                        let outcome = app.adopt_digest_notes(&args.run_reference)?;
                        app.use_reference(&outcome.session_id)?;
                        if cli.json {
                            emit(true, &outcome)?;
                        } else {
                            println!("Notes approuvées adoptées.");
                            println!(
                                "Run : {} · révision de revue : {}",
                                outcome.run_reference, outcome.review_revision
                            );
                            println!("Éléments adoptés : {}", outcome.approved_items);
                            println!("Fichier : {}", outcome.path);
                            println!("SHA-256 : {}", outcome.sha256);
                        }
                    }
                },
                Command::Runs { command: RunsCommand::Diff { reference } } => {
                    let diff = app.diff_digest_runs(&reference)?;
                    if cli.json {
                        emit(true, &diff)?;
                    } else {
                        print_digest_run_diff(&diff);
                    }
                }
                Command::Topics { command } => match command {
                    TopicsCommand::List { course } => {
                        emit(cli.json, &app.list_topics(course.as_deref())?)?
                    }
                    TopicsCommand::New(args) => {
                        let topic = app.create_topic(
                            &args.name,
                            args.course.as_deref(),
                            args.parent.as_deref(),
                            args.aliases,
                            args.description.as_deref(),
                        )?;
                        emit(cli.json, &topic)?;
                    }
                    TopicsCommand::Rename { reference, name, course } => {
                        emit(cli.json, &app.rename_topic(&reference, &name, course.as_deref())?)?;
                    }
                    TopicsCommand::Merge { source, target, course } => {
                        emit(cli.json, &app.merge_topics(&source, &target, course.as_deref())?)?;
                    }
                    TopicsCommand::Relate { source, target, kind, course } => {
                        emit(
                            cli.json,
                            &app.relate_topics(&source, &target, &kind, course.as_deref())?,
                        )?;
                    }
                    TopicsCommand::Relations { reference, course } => {
                        emit(cli.json, &app.list_topic_relations(&reference, course.as_deref())?)?;
                    }
                    TopicsCommand::Attach(args) => {
                        let topic = match (args.session.as_deref(), args.material.as_deref()) {
                            (Some(session), None) => {
                                app.attach_topic_to_session(&args.topic, session)?
                            }
                            (None, Some(material)) => {
                                app.attach_topic_to_material(&args.topic, material)?
                            }
                            (None, None) => {
                                let session = app.resolve_session_for_context(None)?;
                                app.attach_topic_to_session(&args.topic, &session.id.to_string())?
                            }
                            (Some(_), Some(_)) => anyhow::bail!(
                                "indique exactement une cible : --session ou --material"
                            ),
                        };
                        emit(cli.json, &topic)?;
                    }
                    TopicsCommand::Detach(args) => {
                        let topic = match (args.session.as_deref(), args.material.as_deref()) {
                            (Some(session), None) => {
                                app.detach_topic_from_session(&args.topic, session)?
                            }
                            (None, Some(material)) => {
                                app.detach_topic_from_material(&args.topic, material)?
                            }
                            (None, None) => {
                                let session = app.resolve_session_for_context(None)?;
                                app.detach_topic_from_session(&args.topic, &session.id.to_string())?
                            }
                            (Some(_), Some(_)) => anyhow::bail!(
                                "indique exactement une cible : --session ou --material"
                            ),
                        };
                        emit(cli.json, &topic)?;
                    }
                    TopicsCommand::Suggest { session, provider, model } => {
                        let session = app.resolve_session_for_context(session.as_deref())?;
                        let session_reference = session.id.to_string();
                        let registry = load_provider_registry(&provider_config_path()?)?;
                        let defaults = load_defaults(&defaults_config_path()?)?;
                        let available = registry
                            .providers
                            .iter()
                            .map(|profile| profile.id.clone())
                            .collect::<Vec<_>>();
                        let resolved_provider = defaults.resolve(
                            "digest.provider",
                            provider.as_deref(),
                            registry.default_provider.as_deref(),
                            &available,
                        ).context("impossible de choisir le fournisseur LLM pour les suggestions topics")?;
                        let mut profile =
                            registry.get(&resolved_provider.value).cloned().with_context(|| {
                                format!(
                                    "profil fournisseur `{}` introuvable",
                                    resolved_provider.value
                                )
                            })?;
                        apply_digest_profile_defaults(&mut profile, model.as_deref(), &defaults)?;
                        let adapter = ProviderAdapter::from_profile(
                            profile.clone(),
                            &KeyringCredentialResolver,
                        )?;
                        let outcome =
                            app.suggest_topics_for_session(&session_reference, &profile, &adapter)?;
                        if cli.json {
                            emit(true, &outcome)?;
                        } else {
                            print!(
                                "{}",
                                pretty::heading(
                                    "Suggestions de notions générées — revue humaine requise"
                                )
                            );
                            print!(
                                "{}",
                                pretty::label_value(
                                    "Séance",
                                    &format!("{} · {}", outcome.session_title, outcome.session_id)
                                )
                            );
                            print!(
                                "{}",
                                pretty::label_value(
                                    "Fournisseur",
                                    &format!(
                                        "{} / {} / {}",
                                        outcome.provider_profile_id,
                                        outcome.provider_kind,
                                        outcome.model
                                    ),
                                )
                            );
                            print!(
                                "{}",
                                pretty::label_value(
                                    "Suggestions / run",
                                    &format!("{} · {}", outcome.suggestion_count, outcome.run_id),
                                )
                            );
                            print!("{}", pretty::label_value("Artefact", &outcome.output_path));
                            let rows = outcome
                                .suggestions
                                .iter()
                                .map(|suggestion| {
                                    vec![
                                        suggestion.id.short_ref(),
                                        suggestion
                                            .suggested_label
                                            .clone()
                                            .unwrap_or_else(|| "notion existante".to_owned()),
                                        format!("{:.0} %", suggestion.confidence * 100.0),
                                        "À relire".to_owned(),
                                    ]
                                })
                                .collect::<Vec<_>>();
                            if !rows.is_empty() {
                                print!(
                                    "{}",
                                    pretty::render_table(
                                        &["Réf.", "Notion proposée", "Confiance", "État"],
                                        &rows,
                                        &[3],
                                    )
                                );
                            }
                        }
                    }
                    TopicsCommand::Suggestions { course, state } => {
                        let state = state.map(|value| value.parse::<TopicSuggestionState>()).transpose()
                            .context("état de suggestion invalide ; valeurs : pending, accepted, rejected")?;
                        let suggestions = app.list_topic_suggestions(course.as_deref(), state)?;
                        emit(cli.json, &suggestions)?;
                    }
                    TopicsCommand::Accept { reference } => {
                        let suggestion = app.accept_topic_suggestion(&reference)?;
                        emit(cli.json, &suggestion)?;
                    }
                    TopicsCommand::Reject { reference } => {
                        let suggestion = app.reject_topic_suggestion(&reference)?;
                        emit(cli.json, &suggestion)?;
                    }
                },
                Command::Quiz(args) => match args.action {
                    None => {
                        let defaults = load_defaults(&defaults_config_path()?)?;
                        let (count, repeat_after_days) = resolve_quiz_settings(&args, &defaults)?;
                        let _mode = args.mode;
                        let interactive = !cli.json
                            && !cli.no_interactive
                            && io::stdin().is_terminal()
                            && io::stdout().is_terminal();
                        if !interactive && args.answers.is_empty() && cli.no_interactive {
                            bail!(
                                "`nemo quiz --no-interactive` exige au moins un --answer ; sinon lance la commande dans un terminal"
                            );
                        }
                        let details = app.start_quiz(
                            args.course.as_deref(),
                            &args.topics,
                            count,
                            repeat_after_days,
                        )?;
                        run_quiz_flow(&app, details, &args.answers, interactive, cli.json)?;
                    }
                    Some(QuizCommand::Web { lan, ttl }) => {
                        let defaults = load_defaults(&defaults_config_path()?)?;
                        let (count, repeat_after_days) = resolve_quiz_settings(&args, &defaults)?;
                        if !(1..=nemo_web::MAX_WEB_TTL_MINUTES).contains(&ttl) {
                            bail!(
                                "--ttl doit être compris entre 1 et {} minutes",
                                nemo_web::MAX_WEB_TTL_MINUTES
                            );
                        }
                        let details = app.start_quiz(
                            args.course.as_deref(),
                            &args.topics,
                            count,
                            repeat_after_days,
                        )?;
                        let session_reference = details.session.id.short_ref();
                        nemo_web::run_quiz_web(
                            app,
                            &session_reference,
                            nemo_web::WebQuizOptions { lan, ttl_minutes: ttl },
                            cli.json,
                        )?;
                    }
                    Some(QuizCommand::Resume { reference }) => {
                        let details = app.show_quiz_session(&reference)?;
                        let interactive = !cli.json
                            && !cli.no_interactive
                            && io::stdin().is_terminal()
                            && io::stdout().is_terminal();
                        if !interactive
                            && args.answers.is_empty()
                            && details.session.state == nemo_app::QuizSessionState::InProgress
                        {
                            if cli.json {
                                emit(true, &details)?;
                            } else {
                                println!(
                                    "{}",
                                    pretty::status_label(&format!(
                                        "Session {} toujours en cours ; utilise --answer ou reprends-la dans un terminal.",
                                        details.session.id.short_ref()
                                    ))
                                );
                            }
                        } else {
                            run_quiz_flow(&app, details, &args.answers, interactive, cli.json)?;
                        }
                    }
                    Some(QuizCommand::Abandon { reference }) => {
                        let details = app.show_quiz_session(&reference)?;
                        let session = app.abandon_quiz(details.session.id)?;
                        if cli.json {
                            emit(true, &session)?;
                        } else {
                            println!(
                                "{}",
                                pretty::status_label(&format!(
                                    "Session {} abandonnée ; ses réponses ne seront pas comptées dans les statistiques.",
                                    session.id.short_ref()
                                ))
                            );
                        }
                    }
                    Some(QuizCommand::Show { reference }) => {
                        let details = app.show_quiz_session(&reference)?;
                        if cli.json {
                            emit(true, &details)?;
                        } else {
                            print_quiz_session(&details);
                        }
                    }
                    Some(QuizCommand::Sessions { course, limit }) => {
                        if !(1..=500).contains(&limit) {
                            bail!("--limit doit être compris entre 1 et 500");
                        }
                        let sessions = app.list_quiz_sessions(course.as_deref(), limit)?;
                        if cli.json {
                            emit(true, &sessions)?;
                        } else if sessions.is_empty() {
                            println!(
                                "{}",
                                pretty::status_label("Aucune session de quiz enregistrée.")
                            );
                        } else {
                            let rows = sessions
                                .iter()
                                .map(|session| {
                                    let summary = session.grade.as_ref().map_or_else(
                                        || "pas encore terminée".to_owned(),
                                        |grade| {
                                            format!(
                                                "{} / {} · {:.2}%",
                                                grade.correct_count,
                                                grade.total_count,
                                                grade.percentage()
                                            )
                                        },
                                    );
                                    vec![
                                        session.id.short_ref(),
                                        session.state.as_str().to_owned(),
                                        summary,
                                        session.started_at.to_string(),
                                    ]
                                })
                                .collect::<Vec<_>>();
                            print!(
                                "{}",
                                pretty::render_table(
                                    &["Réf.", "État", "Résultat", "Démarrée le"],
                                    &rows,
                                    &[1],
                                )
                            );
                        }
                    }
                    Some(QuizCommand::ExportAnki(args)) => {
                        if args.output.extension().and_then(|value| value.to_str()) != Some("tsv") {
                            bail!("le fichier d'export Anki doit porter l'extension .tsv");
                        }
                        let cards = app.anki_export_cards(args.course.as_deref(), &args.topics)?;
                        if cards.is_empty() {
                            bail!(
                                "aucune question active approuvée ne correspond au périmètre demandé"
                            );
                        }
                        write_anki_export(&args.output, &cards)?;
                        if cli.json {
                            emit(
                                true,
                                &serde_json::json!({
                                    "status": "exported",
                                    "format": "anki_tsv",
                                    "cards": cards.len(),
                                    "path": args.output,
                                }),
                            )?;
                        } else {
                            print!("{}", pretty::heading("Export Anki créé"));
                            print!("{}", pretty::label_value("Cartes", &cards.len().to_string()));
                            print!(
                                "{}",
                                pretty::label_value("Fichier", &args.output.display().to_string())
                            );
                            println!(
                                "Importe le fichier dans Anki avec le séparateur tabulation et les champs recto, verso, tags."
                            );
                        }
                    }
                },
                Command::Stats(args) => {
                    let statistics = app.quiz_statistics(args.course.as_deref(), &args.topics)?;
                    if cli.json {
                        emit(true, &statistics)?;
                    } else {
                        print_quiz_statistics(&statistics, args.sessions);
                    }
                }
                Command::Questions { command } => match command {
                    QuestionsCommand::Generate(args) => {
                        let registry = load_provider_registry(&provider_config_path()?)?;
                        let defaults = load_defaults(&defaults_config_path()?)?;
                        let max_questions = args.max_questions.unwrap_or(
                            effective_default_value(
                                &defaults,
                                "question_generation.max_questions",
                            )?
                            .parse::<usize>()
                            .context("question_generation.max_questions invalide")?,
                        );
                        let available = registry
                            .providers
                            .iter()
                            .map(|profile| profile.id.clone())
                            .collect::<Vec<_>>();
                        let selected = defaults
                            .resolve(
                                "digest.provider",
                                args.provider.as_deref(),
                                registry.default_provider.as_deref(),
                                &available,
                            )
                            .context("impossible de choisir le fournisseur pour les questions")?;
                        let stored_profile =
                            registry.get(&selected.value).cloned().with_context(|| {
                                format!("profil fournisseur `{}` introuvable", selected.value)
                            })?;
                        let mut profile = stored_profile.clone();
                        apply_digest_profile_defaults(
                            &mut profile,
                            args.model.as_deref(),
                            &defaults,
                        )?;
                        if !stored_profile.fallback_profiles.is_empty()
                            && profile.model != stored_profile.model
                        {
                            bail!(
                                "le modèle a été remplacé pour cette génération, mais la chaîne fallback est liée aux limites de contexte du modèle enregistré ; modifie le profil avec `nemo config providers add` avant d'utiliser un autre modèle"
                            );
                        }
                        let route_profiles = registry.fallback_chain(&profile.id).context(
                            "impossible de résoudre la chaîne fallback pour les questions",
                        )?;
                        let provider_owner: Box<dyn LlmProvider> = if route_profiles.len() == 1 {
                            Box::new(ProviderAdapter::from_profile(
                                profile.clone(),
                                &KeyringCredentialResolver,
                            )?)
                        } else {
                            let mut routes = Vec::with_capacity(route_profiles.len());
                            for route_profile in route_profiles {
                                let mut route_profile = if route_profile.id == profile.id {
                                    profile.clone()
                                } else {
                                    route_profile
                                };
                                if route_profile.id != profile.id {
                                    apply_digest_non_model_defaults(&mut route_profile, &defaults)
                                        .context(
                                            "application des paramètres digest au profil fallback",
                                        )?;
                                }
                                match ProviderAdapter::from_profile(
                                    route_profile.clone(),
                                    &KeyringCredentialResolver,
                                ) {
                                    Ok(adapter) => routes.push(ProviderRoute::available(
                                        route_profile,
                                        Box::new(adapter),
                                    )?),
                                    Err(_) => {
                                        routes.push(ProviderRoute::unavailable(route_profile)?);
                                    }
                                }
                            }
                            Box::new(FallbackProvider::new_with_runtime_manager(
                                routes,
                                ProviderRuntimeManager::global(),
                            )?)
                        };
                        let outcome = app.generate_question_drafts_for_digest(
                            &args.run,
                            &args.topics,
                            max_questions,
                            &profile,
                            provider_owner.as_ref(),
                        )?;
                        if cli.json {
                            emit(true, &outcome)?;
                        } else {
                            print!(
                                "{}",
                                pretty::heading("Questions générées — brouillons à relire")
                            );
                            print!(
                                "{}",
                                pretty::label_value(
                                    "Digest",
                                    &format!(
                                        "{} · {}",
                                        outcome.session_title, outcome.digest_run_reference
                                    ),
                                )
                            );
                            print!(
                                "{}",
                                pretty::label_value(
                                    "Questions / doublons ignorés",
                                    &format!(
                                        "{} / {}",
                                        outcome.generated_count, outcome.duplicate_count
                                    ),
                                )
                            );
                            print!(
                                "{}",
                                pretty::label_value(
                                    "Maximum configuré",
                                    &outcome.max_questions.to_string(),
                                )
                            );
                            print!(
                                "{}",
                                pretty::label_value(
                                    "Fournisseur",
                                    &format!(
                                        "{} / {} / {}",
                                        outcome.provider_profile_id,
                                        outcome.provider_kind,
                                        outcome.model,
                                    ),
                                )
                            );
                            if outcome.questions.is_empty() {
                                println!(
                                    "{}",
                                    pretty::status_label(
                                        "Aucune nouvelle question distincte et exploitable n'a été créée."
                                    )
                                );
                            } else {
                                let rows = outcome
                                    .questions
                                    .iter()
                                    .map(|question| {
                                        vec![
                                            question.question_reference.clone(),
                                            question.question_type.clone(),
                                            question.prompt.clone(),
                                        ]
                                    })
                                    .collect::<Vec<_>>();
                                print!(
                                    "{}",
                                    pretty::render_table(
                                        &["Réf.", "Type", "Question brouillon"],
                                        &rows,
                                        &[1],
                                    )
                                );
                                println!(
                                    "Revue : `nemo iter start questions --course {}`",
                                    outcome.course_reference
                                );
                            }
                            print!("{}", pretty::label_value("Manifeste", &outcome.manifest_path));
                        }
                    }
                    QuestionsCommand::New(args) => {
                        let payload = read_question_payload(&args.input)?;
                        let (question, version) =
                            app.create_question_draft(payload, args.course.as_deref())?;
                        if cli.json {
                            emit(
                                true,
                                &serde_json::json!({"question": question, "version": version}),
                            )?;
                        } else {
                            print!("{}", pretty::heading("Question créée"));
                            print!(
                                "{}",
                                pretty::label_value("Référence", &question.id.short_ref())
                            );
                            print!(
                                "{}",
                                pretty::label_value(
                                    "Type / cours",
                                    &format!(
                                        "{} · {}",
                                        question.question_type,
                                        question.course_id.short_ref()
                                    ),
                                )
                            );
                            print!(
                                "{}",
                                pretty::label_value(
                                    &format!("Version v{}", version.version_no),
                                    &format!("{} · brouillon", version.id.short_ref()),
                                )
                            );
                            println!(
                                "Elle reste en brouillon ; lance `nemo iter start questions --course {}` pour la revue.",
                                question.course_id.short_ref()
                            );
                        }
                    }
                    QuestionsCommand::List(args) => {
                        if !(1..=500).contains(&args.limit) {
                            bail!("--limit doit être compris entre 1 et 500");
                        }
                        let state = args.state.as_deref().map(str::parse::<QuestionState>).transpose()
                            .context("état de question invalide ; valeurs : draft, active, disabled, archived")?;
                        let questions =
                            app.list_questions(args.course.as_deref(), state, args.limit)?;
                        if cli.json {
                            emit(true, &questions)?;
                        } else if questions.is_empty() {
                            println!(
                                "{}",
                                pretty::status_label(
                                    "Aucune question dans ce cours pour ce filtre."
                                )
                            );
                        } else {
                            let rows = questions
                                .iter()
                                .map(|entry| {
                                    vec![
                                        entry.question.id.short_ref(),
                                        entry.question.question_type.to_string(),
                                        entry.question.state.to_string(),
                                        format!(
                                            "v{} · {}",
                                            entry.latest_version_no.unwrap_or(0),
                                            entry.latest_version_state.map_or_else(
                                                || "sans version".to_owned(),
                                                |value| value.to_string()
                                            )
                                        ),
                                    ]
                                })
                                .collect::<Vec<_>>();
                            print!(
                                "{}",
                                pretty::render_table(
                                    &["Réf.", "Type", "État", "Version"],
                                    &rows,
                                    &[2],
                                )
                            );
                            for entry in &questions {
                                print!(
                                    "{}",
                                    pretty::label_value(
                                        &format!("Énoncé {}", entry.question.id.short_ref()),
                                        entry
                                            .latest_prompt
                                            .as_deref()
                                            .unwrap_or("(aucune version)"),
                                    )
                                );
                            }
                        }
                    }
                    QuestionsCommand::Show { reference, course } => {
                        let details = app.show_question(&reference, course.as_deref())?;
                        if cli.json {
                            emit(true, &details)?;
                        } else {
                            print_question_details(&details);
                        }
                    }
                    QuestionsCommand::Versions { reference, course } => {
                        let versions = app.list_question_versions(&reference, course.as_deref())?;
                        if cli.json {
                            emit(true, &versions)?;
                        } else {
                            print_question_versions(&versions);
                        }
                    }
                    QuestionsCommand::Revise(args) => {
                        let payload = read_question_payload(&args.input)?;
                        let version =
                            app.revise_question(&args.reference, payload, args.course.as_deref())?;
                        if cli.json {
                            emit(true, &version)?;
                        } else {
                            print!("{}", pretty::heading("Nouvelle version créée"));
                            print!(
                                "{}",
                                pretty::label_value(
                                    "Version",
                                    &format!(
                                        "{} · v{} · brouillon",
                                        version.id.short_ref(),
                                        version.version_no
                                    ),
                                )
                            );
                            println!(
                                "La version précédente est conservée ; lance `nemo iter start questions --course <course-ref>` pour revoir la dernière version."
                            );
                        }
                    }
                    QuestionsCommand::Archive { reference, course } => {
                        if !cli.yes {
                            if cli.json || cli.no_interactive || !io::stdin().is_terminal() {
                                bail!("l'archivage exige une confirmation interactive ou --yes");
                            }
                            if !prompt_yes_no("Archiver cette question et toutes ses versions ?")? {
                                println!(
                                    "{}",
                                    pretty::status_label(
                                        "Archivage annulé ; aucune modification effectuée."
                                    )
                                );
                            } else {
                                let question =
                                    app.archive_question(&reference, course.as_deref())?;
                                emit(false, &question)?;
                            }
                        } else {
                            let question = app.archive_question(&reference, course.as_deref())?;
                            emit(cli.json, &question)?;
                        }
                    }
                },
                Command::Iter { command } => match command {
                    None => {
                        let mut iteration = app.current_review_iteration()?.ok_or_else(|| {
                            anyhow::anyhow!("aucune itération courante ; démarrez-en une avec `nemo iter start topics --session <séance>`, `nemo iter start questions --course <cours>` ou `nemo iter start digest --run <run-ref>`")
                        })?;
                        if iteration.state == nemo_app::ReviewIterationState::Suspended {
                            iteration = app.resume_review_iteration()?;
                        }
                        if cli.json
                            || cli.no_interactive
                            || !io::stdin().is_terminal()
                            || !io::stdout().is_terminal()
                        {
                            if cli.json {
                                emit(true, &iteration)?;
                            } else {
                                print_review_iteration(&iteration);
                            }
                        } else {
                            run_review_iteration_interactive(&app)?;
                        }
                    }
                    Some(IterCommand::Start { kind, session, course, run }) => {
                        let iteration = match kind.as_str() {
                            "topics" => {
                                if run.is_some() {
                                    anyhow::bail!("--run ne s'utilise qu'avec `kind=digest`");
                                }
                                app.start_topic_suggestion_review_iteration(
                                    session.as_deref(),
                                    course.as_deref(),
                                )?
                            }
                            "questions" => {
                                if session.is_some() || run.is_some() {
                                    anyhow::bail!(
                                        "`questions` accepte uniquement --course ; --session et --run ne sont pas pris en charge"
                                    );
                                }
                                app.start_question_review_iteration(course.as_deref())?
                            }
                            "digest" => {
                                if session.is_some() || course.is_some() {
                                    anyhow::bail!(
                                        "--session et --course ne s'utilisent pas avec `kind=digest` ; utilise --run"
                                    );
                                }
                                let run = run.as_deref().ok_or_else(|| {
                                    anyhow::anyhow!(
                                        "`nemo iter start digest` exige --run <run-ref>"
                                    )
                                })?;
                                app.start_digest_review_iteration(run)?
                            }
                            _ => anyhow::bail!(
                                "adaptateur de revue inconnu `{kind}` ; disponibles : topics, questions, digest"
                            ),
                        };
                        if cli.json
                            || cli.no_interactive
                            || !io::stdin().is_terminal()
                            || !io::stdout().is_terminal()
                        {
                            if cli.json {
                                emit(true, &iteration)?;
                            } else {
                                print_review_iteration(&iteration);
                            }
                        } else {
                            run_review_iteration_interactive(&app)?;
                        }
                    }
                    Some(IterCommand::Show) => {
                        let iteration = app
                            .current_review_iteration()?
                            .ok_or_else(|| anyhow::anyhow!("aucune itération courante"))?;
                        if cli.json {
                            emit(true, &iteration)?;
                        } else {
                            print_review_iteration(&iteration);
                        }
                    }
                    Some(IterCommand::History { limit }) => {
                        let iterations = app.review_iteration_history(limit)?;
                        if cli.json {
                            emit(true, &iterations)?;
                        } else {
                            print_review_iteration_history(&iterations);
                        }
                    }
                    Some(IterCommand::Resume) => {
                        let current = app
                            .current_review_iteration()?
                            .ok_or_else(|| anyhow::anyhow!("aucune itération courante"))?;
                        let iteration =
                            if current.state == nemo_app::ReviewIterationState::Suspended {
                                app.resume_review_iteration()?
                            } else {
                                current
                            };
                        if cli.json
                            || cli.no_interactive
                            || !io::stdin().is_terminal()
                            || !io::stdout().is_terminal()
                        {
                            if cli.json {
                                emit(true, &iteration)?;
                            } else {
                                print_review_iteration(&iteration);
                            }
                        } else {
                            run_review_iteration_interactive(&app)?;
                        }
                    }
                    Some(IterCommand::Pause) => {
                        let iteration = app.suspend_review_iteration()?;
                        if cli.json {
                            emit(true, &iteration)?;
                        } else {
                            println!(
                                "Itération suspendue : {} · position {}/{}",
                                iteration.id.short_ref(),
                                iteration.cursor.saturating_add(1).min(iteration.items.len()),
                                iteration.items.len()
                            );
                        }
                    }
                    Some(IterCommand::Choose { item, option }) => {
                        let iteration = app.choose_review_iteration_item(&item, &option, None)?;
                        if cli.json {
                            emit(true, &iteration)?;
                        } else {
                            print_review_iteration(&iteration);
                        }
                    }
                    Some(IterCommand::Respond { item, text }) => {
                        let iteration = app.respond_review_iteration_item(&item, &text)?;
                        if cli.json {
                            emit(true, &iteration)?;
                        } else {
                            print_review_iteration(&iteration);
                        }
                    }
                    Some(IterCommand::Correct { item, content, latex, explanation }) => {
                        let iteration = app.correct_review_iteration_item(
                            &item,
                            content.as_deref(),
                            latex.as_deref(),
                            explanation.as_deref(),
                        )?;
                        if cli.json {
                            emit(true, &iteration)?;
                        } else {
                            print_review_iteration(&iteration);
                        }
                    }
                    Some(IterCommand::All { option }) => {
                        let iteration = app.choose_all_review_iteration_items(&option)?;
                        if cli.json {
                            emit(true, &iteration)?;
                        } else {
                            print_review_iteration(&iteration);
                        }
                    }
                    Some(IterCommand::Revise { item }) => {
                        let iteration = app.reopen_review_iteration(item.as_deref())?;
                        if cli.json {
                            emit(true, &iteration)?;
                        } else {
                            print_review_iteration(&iteration);
                        }
                    }
                    Some(IterCommand::Confirm) => {
                        if !cli.yes {
                            if cli.json || cli.no_interactive || !io::stdin().is_terminal() {
                                anyhow::bail!("la confirmation non interactive exige --yes");
                            }
                            if !prompt_yes_no(
                                "Appliquer définitivement toutes les décisions de ce récapitulatif ?",
                            )? {
                                println!("Confirmation annulée ; l'itération reste en attente.");
                            } else {
                                let iteration = app.confirm_review_iteration()?;
                                if cli.json {
                                    emit(true, &iteration)?;
                                } else {
                                    println!(
                                        "Revue confirmée : {} · {} éléments traités.",
                                        iteration.id.short_ref(),
                                        iteration.items.len()
                                    );
                                }
                            }
                        } else {
                            let iteration = app.confirm_review_iteration()?;
                            if cli.json {
                                emit(true, &iteration)?;
                            } else {
                                println!(
                                    "Revue confirmée : {} · {} éléments traités.",
                                    iteration.id.short_ref(),
                                    iteration.items.len()
                                );
                            }
                        }
                    }
                    Some(IterCommand::Cancel) => {
                        let iteration = app.cancel_review_iteration()?;
                        if cli.json {
                            emit(true, &iteration)?;
                        } else {
                            println!(
                                "Itération annulée : {}. Aucun élément métier n'a été modifié.",
                                iteration.id.short_ref()
                            );
                        }
                    }
                },
                Command::Transcript { command: TranscriptCommand::Show(args) } => {
                    if args.open && args.output.is_none() {
                        bail!(
                            "--open nécessite --output PATH pour exporter la transcription avant de l'ouvrir"
                        );
                    }
                    let (job_reference, run_reference) = resolve_transcript_references(
                        &app,
                        &args.reference,
                        args.legacy_run_reference.as_deref(),
                    )?;
                    let draft =
                        app.load_transcription_edit_draft(&job_reference, &run_reference)?;
                    // --json est le mode d'automatisation global et prend priorité sur --format.
                    let format = if cli.json { TranscriptFormat::Json } else { args.format };
                    let rendered = render_transcript(&draft, format)?;
                    if let Some(path) = args.output.as_deref() {
                        write_new_export(path, rendered.as_bytes())?;
                        if args.open {
                            open_in_system_app(path)?;
                        }
                        if cli.json {
                            let mut output = serde_json::json!({
                                "status": "exported",
                                "path": path.display().to_string(),
                                "format": format.as_str(),
                                "segments": draft.segments.len(),
                                "run_reference": draft.run_reference,
                            });
                            if args.open {
                                output["opened"] = serde_json::Value::Bool(true);
                            }
                            emit(true, &output)?;
                        } else {
                            println!("Transcription exportée : {}", path.display());
                            println!(
                                "Format : {} · segments : {}",
                                format.as_str(),
                                draft.segments.len()
                            );
                            if args.open {
                                println!("Ouverte dans l'application système.");
                            }
                        }
                    } else if cli.json {
                        emit(true, &draft)?;
                    } else {
                        print!("{rendered}");
                    }
                }
                Command::Transcript { command: TranscriptCommand::Edit(args) } => {
                    if cli.no_interactive || !io::stdin().is_terminal() {
                        bail!(
                            "la correction par éditeur nécessite un terminal interactif ; retire --no-interactive"
                        );
                    }
                    let (job_reference, run_reference) = resolve_transcript_references(
                        &app,
                        &args.reference,
                        args.legacy_run_reference.as_deref(),
                    )?;
                    let draft =
                        app.load_transcription_edit_draft(&job_reference, &run_reference)?;
                    let editor_command = if let Some(editor_path) = args.editor {
                        Some((editor_path.to_string_lossy().into_owned(), Vec::<String>::new()))
                    } else {
                        std::env::var("VISUAL").or_else(|_| std::env::var("EDITOR")).ok().map(
                            |configured| {
                                let mut words = configured.split_whitespace();
                                let program = words.next().unwrap_or_default().to_owned();
                                let arguments = words.map(str::to_owned).collect::<Vec<_>>();
                                (program, arguments)
                            },
                        )
                    }
                    .filter(|(program, _)| !program.is_empty())
                    .context("éditeur absent ; passe --editor PATH ou définis VISUAL/EDITOR")?;
                    let nonce = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .context("horloge système invalide")?
                        .as_nanos();
                    let temp_path = std::env::temp_dir()
                        .join(format!("nemo-transcript-edit-{}-{nonce}.json", std::process::id(),));
                    let edit_result = (|| -> Result<_> {
                        let mut open_options = OpenOptions::new();
                        open_options.write(true).create_new(true);
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::OpenOptionsExt;
                            open_options.mode(0o600);
                        }
                        let mut file = open_options.open(&temp_path).with_context(|| {
                            format!("création du fichier temporaire {}", temp_path.display())
                        })?;
                        serde_json::to_writer_pretty(&mut file, &draft.segments)?;
                        file.write_all(b"\n")?;
                        file.sync_all()?;
                        drop(file);
                        let status = std::process::Command::new(&editor_command.0)
                            .args(&editor_command.1)
                            .arg(&temp_path)
                            .status()
                            .with_context(|| {
                                format!("lancement de l'éditeur {}", editor_command.0)
                            })?;
                        if !status.success() {
                            bail!("l'éditeur s'est terminé avec le statut {status}");
                        }
                        let edited: Vec<nemo_app::TranscriptionSegmentEdit> =
                            serde_json::from_slice(&fs::read(&temp_path)?).context(
                                "le fichier édité doit rester un tableau JSON de segments",
                            )?;
                        Ok(app.save_transcription_revision(&draft, edited)?)
                    })();
                    let _remove_temp_file = fs::remove_file(&temp_path);
                    emit(cli.json, &edit_result?)?;
                }
                Command::Jobs { command } => match command {
                    JobsCommand::List(args) => {
                        emit(cli.json, &app.list_processing_jobs(args.state, args.limit)?)?;
                    }
                    JobsCommand::Show { reference } => {
                        emit(cli.json, &app.show_processing_job(&reference)?)?;
                    }
                    JobsCommand::Retry { reference } => {
                        emit(cli.json, &app.retry_processing_job(&reference)?)?;
                    }
                    JobsCommand::Cancel { reference } => {
                        emit(cli.json, &app.cancel_processing_job(&reference)?)?;
                    }
                },
                Command::Backup(args) => match args.command {
                    Some(BackupCommand::List) => {
                        if args.exclude_media || args.verify {
                            bail!(
                                "--exclude-media et --verify ne s'appliquent qu'à `nemo backup` sans sous-commande"
                            );
                        }
                        let backups = app.list_backups()?;
                        if cli.json {
                            emit(true, &backups)?;
                        } else if backups.is_empty() {
                            println!(
                                "{}",
                                pretty::status_label("Aucune sauvegarde dans ce vault.")
                            );
                        } else {
                            print!("{}", pretty::heading("Sauvegardes locales"));
                            println!("Le contenu n'est pas intégralement vérifié par cette liste.");
                            let mut rows = Vec::new();
                            let mut issues = Vec::new();
                            for backup in backups {
                                let status = match backup.manifest_status {
                                    nemo_app::BackupManifestStatus::Valid => "À vérifier",
                                    nemo_app::BackupManifestStatus::Invalid => "Invalide",
                                    nemo_app::BackupManifestStatus::Unsafe => "Dangereux",
                                };
                                let created_at = backup
                                    .created_at
                                    .map(|value| value.to_rfc3339())
                                    .unwrap_or_else(|| "date inconnue".to_owned());
                                let files = backup
                                    .files_count
                                    .map(|value| value.to_string())
                                    .unwrap_or_else(|| "?".to_owned());
                                let bytes = backup
                                    .total_bytes
                                    .map(|value| value.to_string())
                                    .unwrap_or_else(|| "?".to_owned());
                                let media = match backup.media_included {
                                    Some(true) => "médias inclus",
                                    Some(false) => "médias exclus",
                                    None => "médias inconnus",
                                };
                                rows.push(vec![
                                    backup.backup_id.clone(),
                                    created_at,
                                    files,
                                    bytes,
                                    media.to_owned(),
                                    status.to_owned(),
                                ]);
                                if let Some(issue) = backup.issue {
                                    issues.push(format!("{} : {issue}", backup.backup_id));
                                }
                            }
                            print!(
                                "{}",
                                pretty::render_table(
                                    &[
                                        "Réf.",
                                        "Créée le",
                                        "Fichiers",
                                        "Octets",
                                        "Médias",
                                        "Manifest"
                                    ],
                                    &rows,
                                    &[5],
                                )
                            );
                            for issue in issues {
                                println!("  Détail : {issue}");
                            }
                            println!(
                                "\nPour contrôler les empreintes : nemo backup verify <BACKUP_REF>"
                            );
                        }
                    }
                    Some(BackupCommand::Verify { reference }) => {
                        if args.exclude_media || args.verify {
                            bail!(
                                "--exclude-media et --verify ne s'appliquent qu'à `nemo backup` sans sous-commande"
                            );
                        }
                        let verification = app.verify_backup_reference(&reference)?;
                        if cli.json {
                            emit(true, &verification)?;
                        } else {
                            print!("{}", pretty::heading("Intégrité de la sauvegarde vérifiée"));
                            print!("{}", pretty::label_value("Référence", &verification.backup_id));
                            print!(
                                "{}",
                                pretty::label_value(
                                    "Fichiers contrôlés",
                                    &format!(
                                        "{} · {} octets",
                                        verification.files_checked, verification.total_bytes
                                    ),
                                )
                            );
                            print!("{}", pretty::label_value("Base SQLite", "présente"));
                        }
                    }
                    None => {
                        let summary =
                            app.create_backup(BackupOptions { exclude_media: args.exclude_media })?;
                        let verification = if args.verify {
                            Some(app.verify_backup(&summary.path)?)
                        } else {
                            None
                        };
                        if cli.json {
                            emit(
                                true,
                                &serde_json::json!({
                                    "backup": summary,
                                    "verification": verification,
                                }),
                            )?;
                        } else {
                            print!("{}", pretty::heading("Sauvegarde créée"));
                            print!(
                                "{}",
                                pretty::label_value("Fichier", &summary.path.display().to_string())
                            );
                            print!("{}", pretty::label_value("Identifiant", &summary.backup_id));
                            print!(
                                "{}",
                                pretty::label_value(
                                    "Fichiers",
                                    &format!(
                                        "{} · {} octets",
                                        summary.files_count, summary.total_bytes
                                    ),
                                )
                            );
                            if summary.media_included {
                                print!(
                                    "{}",
                                    pretty::label_value(
                                        "Médias",
                                        "inclus (comportement par défaut)"
                                    )
                                );
                            } else {
                                print!(
                                    "{}",
                                    pretty::label_value(
                                        "Médias exclus",
                                        &format!("{} fichier(s)", summary.excluded_media_count),
                                    )
                                );
                            }
                            if let Some(verification) = verification {
                                print!(
                                    "{}",
                                    pretty::label_value(
                                        "Vérification",
                                        &format!(
                                            "OK · {} fichier(s) contrôlé(s)",
                                            verification.files_checked
                                        ),
                                    )
                                );
                            }
                        }
                    }
                },
                Command::Today => emit(cli.json, &app.today()?)?,
                Command::Context { command: ContextCommand::Show } => {
                    let today = app.today()?;
                    if cli.json {
                        emit(
                            true,
                            &serde_json::json!({
                                "context": today.current_context,
                                "active_year": today.active_year,
                                "course": today.current_course,
                                "session": today.current_session,
                            }),
                        )?;
                    } else {
                        print!("{}", pretty::heading("Contexte courant"));
                        print!(
                            "{}",
                            pretty::label_value(
                                "Année",
                                &format!(
                                    "{}{}",
                                    today.active_year.as_deref().unwrap_or("—"),
                                    today
                                        .current_context
                                        .academic_year_id
                                        .map(|id| format!(" ({})", id.short_ref()))
                                        .unwrap_or_default()
                                ),
                            )
                        );
                        print!(
                            "{}",
                            pretty::label_value(
                                "Cours",
                                &format!(
                                    "{}{}",
                                    today.current_course.as_deref().unwrap_or("—"),
                                    today
                                        .current_context
                                        .course_id
                                        .map(|id| format!(" ({})", id.short_ref()))
                                        .unwrap_or_default()
                                ),
                            )
                        );
                        print!(
                            "{}",
                            pretty::label_value(
                                "Séance",
                                &format!(
                                    "{}{}",
                                    today.current_session.as_deref().unwrap_or("—"),
                                    today
                                        .current_context
                                        .session_id
                                        .map(|id| format!(" ({})", id.short_ref()))
                                        .unwrap_or_default()
                                ),
                            )
                        );
                        println!(
                            "Ce contexte sert à résoudre les prochaines commandes sans référence explicite."
                        );
                        println!(
                            "Utilise `nemo use <ref>` pour le changer ou `nemo context clear` pour l'effacer (l'historique récent est conservé)."
                        );
                    }
                }
                Command::Context { command: ContextCommand::Clear } => {
                    app.clear_current_context()?;
                    emit(
                        cli.json,
                        &serde_json::json!({
                            "status": "cleared",
                            "history_preserved": true,
                            "context": app.current_context()?,
                        }),
                    )?;
                }
                Command::Status(args) => {
                    let today = app.today()?;
                    let result = if let Some(reference) = args.course {
                        let course = app.show_course(&reference)?;
                        serde_json::json!({"date":today.date, "context":today.current_context, "active_year":today.active_year, "course":course})
                    } else {
                        serde_json::to_value(today)?
                    };
                    emit(cli.json, &result)?;
                }
                Command::Setup(_)
                | Command::Init(_)
                | Command::Open { .. }
                | Command::Doctor(_)
                | Command::Restore(_)
                | Command::History(_)
                | Command::Pdf { .. } => {
                    anyhow::bail!("commande interne non routée")
                }
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn run_git_history(vault_root: &Path, git_args: &[OsString]) -> Result<ExitCode> {
    run_git_history_with_binary(vault_root, git_args, OsStr::new("git"))
}

fn run_git_history_with_binary(
    vault_root: &Path,
    git_args: &[OsString],
    binary: &OsStr,
) -> Result<ExitCode> {
    let status = std::process::Command::new(binary)
        .args(git_args)
        .current_dir(vault_root)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .with_context(|| format!("impossible de lancer Git depuis {}", vault_root.display()))?;
    let code = status.code().unwrap_or(1);
    Ok(ExitCode::from(u8::try_from(code).unwrap_or(1)))
}

fn run_quiz_flow(
    app: &NemoApp,
    mut details: nemo_app::QuizSessionDetails,
    scripted_answers: &[String],
    interactive: bool,
    json: bool,
) -> Result<()> {
    if details.session.state == nemo_app::QuizSessionState::Completed {
        if json {
            emit(true, &details)?;
        } else {
            print_quiz_session(&details);
        }
        return Ok(());
    }
    if details.session.state == nemo_app::QuizSessionState::Abandoned {
        bail!(
            "la session {} est abandonnée et ne peut pas être reprise",
            details.session.id.short_ref()
        );
    }

    let unanswered_count = details
        .plan
        .ordered_questions
        .iter()
        .filter(|planned| {
            !details.answers.iter().any(|answer| answer.question_id == planned.question_id)
        })
        .count();
    if scripted_answers.len() > unanswered_count {
        bail!(
            "{} réponses fournies pour seulement {} question(s) sans réponse",
            scripted_answers.len(),
            unanswered_count
        );
    }
    let mut script_index = 0_usize;
    for (index, planned) in details.plan.ordered_questions.iter().enumerate() {
        if details.answers.iter().any(|answer| answer.question_id == planned.question_id) {
            continue;
        }
        let scripted = scripted_answers.get(script_index);
        if scripted.is_none() && !interactive {
            break;
        }
        if !json {
            println!(
                "\nQuestion {} / {} · {} · v{}",
                index + 1,
                details.plan.question_count(),
                planned.payload.question_type,
                planned.version_no
            );
            println!("{}", planned.payload.prompt);
            for option in &planned.payload.options {
                println!("  {}. {}", option.key, option.text);
            }
        }
        let started = Instant::now();
        let raw_answer = match scripted {
            Some(value) => value.clone(),
            None => prompt_line(if planned.payload.question_type == QuestionType::MultiSelect {
                "Réponse (plusieurs clés séparées par des virgules, vide pour passer) > "
            } else {
                "Réponse (clé, vide pour passer) > "
            })?,
        };
        let selected_option_ids = parse_quiz_answer(&raw_answer);
        let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let answer = QuizAnswer {
            question_id: planned.question_id,
            version_id: planned.version_id,
            selected_option_ids,
            elapsed_ms: Some(elapsed_ms),
            answered_at: Utc::now(),
        };
        let graded = app.answer_quiz(details.session.id, &answer)?;
        if !json {
            println!(
                "{}",
                if graded.is_correct {
                    "✓ Bonne réponse"
                } else {
                    "✗ Réponse incorrecte ou passée"
                }
            );
            println!("{}", graded.explanation);
        }
        if scripted.is_some() {
            script_index += 1;
        }
    }

    details = app.show_quiz_session(&details.session.id.short_ref())?;
    if details.answers.len() == details.plan.question_count() {
        let completed = app.finish_quiz(details.session.id)?;
        if json {
            emit(true, &completed)?;
        } else {
            print_quiz_session(&completed);
        }
    } else if json {
        emit(true, &details)?;
    } else {
        let remaining = details.plan.question_count().saturating_sub(details.answers.len());
        println!(
            "\nSession {} enregistrée ; {} question(s) restante(s).",
            details.session.id.short_ref(),
            remaining
        );
        println!("Reprise : nemo quiz resume {}", details.session.id.short_ref());
    }
    Ok(())
}

fn parse_quiz_answer(value: &str) -> Vec<String> {
    let value = value.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("pass") || value == "-" {
        return Vec::new();
    }
    value
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

fn print_quiz_session(details: &nemo_app::QuizSessionDetails) {
    print!(
        "{}",
        pretty::heading(&format!(
            "Quiz {} · {}",
            details.session.id.short_ref(),
            details.session.state.as_str()
        ))
    );
    print!("{}", pretty::label_value("Cours", &details.session.course_id.short_ref()));
    print!(
        "{}",
        pretty::label_value(
            "Réponses",
            &format!("{}/{}", details.answers.len(), details.plan.question_count()),
        )
    );
    if let Some(grade) = &details.session.grade {
        print!(
            "{}",
            pretty::label_value(
                "Résultat",
                &format!(
                    "{}/{} · {:.2}% · durée {} ms",
                    grade.correct_count,
                    grade.total_count,
                    grade.percentage(),
                    grade.elapsed_total_ms
                ),
            )
        );
        for answer in &grade.answers {
            let result = if answer.is_correct { "Correct" } else { "Incorrect" };
            println!("{} {}", pretty::status_label(result), answer.prompt);
            if !answer.is_correct {
                print!(
                    "{}",
                    pretty::label_value("  Attendu", &answer.correct_option_ids.join(", "))
                );
            }
        }
    } else if details.session.state == nemo_app::QuizSessionState::InProgress {
        println!(
            "{}",
            pretty::status_label(&format!(
                "Session en cours ; reprise avec `nemo quiz resume {}`.",
                details.session.id.short_ref()
            ))
        );
    }
}

fn print_quiz_statistics(statistics: &nemo_app::QuizStatistics, include_sessions: bool) {
    print!("{}", pretty::heading(&format!("Statistiques — {}", statistics.course_name)));
    let total_attempts = statistics.history.questions.iter().map(|item| item.attempts).sum::<u32>();
    let total_correct =
        statistics.history.questions.iter().map(|item| item.correct_answers).sum::<u32>();
    if total_attempts == 0 {
        println!(
            "{}",
            pretty::status_label("Aucune tentative terminée n'est encore comptabilisée.")
        );
    } else {
        print!(
            "{}",
            pretty::label_value(
                "Réponses correctes",
                &format!(
                    "{total_correct}/{total_attempts} · {:.2}%",
                    f64::from(total_correct) * 100.0 / f64::from(total_attempts)
                ),
            )
        );
    }
    println!("\nPar notion");
    if statistics.history.topics.is_empty() {
        println!("  Aucune donnée thématique.");
    }
    let mut topic_performances = statistics.history.topics.iter().collect::<Vec<_>>();
    topic_performances.sort_by_key(|item| item.accuracy_basis_points().unwrap_or(u16::MAX));
    let topic_rows = topic_performances
        .iter()
        .map(|performance| {
            let name = statistics
                .topics
                .iter()
                .find(|topic| topic.id == performance.topic_id)
                .map_or_else(|| performance.topic_id.short_ref(), |topic| topic.name.clone());
            let accuracy = performance.accuracy_basis_points().map_or_else(
                || "—".to_owned(),
                |value| format!("{:.2}%", f64::from(value) / 100.0),
            );
            vec![
                name,
                format!("{}/{}", performance.correct_answers, performance.attempts),
                accuracy,
            ]
        })
        .collect::<Vec<_>>();
    if !topic_rows.is_empty() {
        print!(
            "{}",
            pretty::render_table(
                &["Notion", "Bonnes / tentatives", "Exactitude"],
                &topic_rows,
                &[]
            )
        );
    }

    println!("\nPar question (versions distinctes)");
    let mut question_performances = statistics.history.questions.iter().collect::<Vec<_>>();
    question_performances.sort_by_key(|item| item.accuracy_basis_points().unwrap_or(u16::MAX));
    let question_rows = question_performances
        .iter()
        .map(|question| {
            let accuracy = question.accuracy_basis_points().map_or_else(
                || "—".to_owned(),
                |value| format!("{:.2}%", f64::from(value) / 100.0),
            );
            vec![
                format!(
                    "{} · v{}",
                    question.question_id.short_ref(),
                    question.version_id.short_ref()
                ),
                format!("{}/{}", question.correct_answers, question.attempts),
                accuracy,
            ]
        })
        .collect::<Vec<_>>();
    if question_rows.is_empty() {
        println!("  Aucune question comptabilisée.");
    } else {
        print!(
            "{}",
            pretty::render_table(
                &["Question", "Bonnes / tentatives", "Exactitude"],
                &question_rows,
                &[]
            )
        );
    }
    if include_sessions {
        println!("\nSessions");
        let session_rows = statistics
            .sessions
            .iter()
            .map(|session| {
                let score = session.grade.as_ref().map_or_else(
                    || "—".to_owned(),
                    |grade| {
                        format!(
                            "{}/{} ({:.2}%)",
                            grade.correct_count,
                            grade.total_count,
                            grade.percentage()
                        )
                    },
                );
                vec![session.id.short_ref(), session.state.as_str().to_owned(), score]
            })
            .collect::<Vec<_>>();
        if session_rows.is_empty() {
            println!("  Aucune session.");
        } else {
            print!(
                "{}",
                pretty::render_table(&["Session", "État", "Résultat"], &session_rows, &[1])
            );
        }
    }
}

fn write_anki_export(path: &Path, cards: &[nemo_app::AnkiExportCard]) -> Result<()> {
    let mut file =
        OpenOptions::new().write(true).create_new(true).open(path).with_context(|| {
            format!("création du fichier Anki sans écrasement {}", path.display())
        })?;
    for card in cards {
        let front = anki_tsv_field(&card.front);
        let back = anki_tsv_field(&card.back);
        let tags = card.tags.iter().map(|tag| anki_tsv_field(tag)).collect::<Vec<_>>().join(" ");
        writeln!(file, "{front}\t{back}\t{tags}")?;
    }
    file.sync_all()?;
    Ok(())
}

fn anki_tsv_field(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\t', " ")
        .replace("\r\n", "<br>")
        .replace('\r', "")
        .replace('\n', "<br>")
}

fn validate_ingest_source(value: &str) -> Result<String> {
    let source = value.trim().to_ascii_lowercase();
    match source.as_str() {
        "professor_lecture" | "professor_material" | "exercise" | "lab_report"
        | "personal_note" | "external_reference" | "other" => Ok(source),
        _ => bail!(
            "source invalide `{value}` ; valeurs : professor_lecture, professor_material, exercise, lab_report, personal_note, external_reference, other"
        ),
    }
}

fn run_ingest_add(
    app: &NemoApp,
    args: &IngestAddArgs,
    json_output: bool,
) -> Result<nemo_app::IngestOutcome> {
    let source = validate_ingest_source(&args.source)?;
    if args.upload {
        let transport = if args.upload_tunnel {
            nemo_web::DeviceUploadTransport::CloudflareQuickTunnel
        } else {
            nemo_web::DeviceUploadTransport::Lan
        };
        let uploaded = nemo_web::receive_file_over_lan(json_output, transport)?;
        let original_name = uploaded.original_name().to_owned();
        return match app.ingest_add(
            uploaded.path(),
            &source,
            args.course.as_deref(),
            args.session.as_deref(),
        ) {
            Ok(outcome) => Ok(outcome),
            Err(error) => {
                let retained_path = uploaded.retain();
                Err(error).context(format!(
                    "fichier `{original_name}` reçu, mais l'import dans le vault a échoué ; fichier conservé à `{}` pour réessayer",
                    retained_path.display(),
                ))
            }
        };
    }

    let path = args.path.as_deref().context("indique un chemin local ou utilise --upload")?;
    app.ingest_add(path, &source, args.course.as_deref(), args.session.as_deref())
        .map_err(Into::into)
}

fn prompt_ingest_source() -> Result<String> {
    loop {
        println!("Provenance de la ressource :");
        println!("  professor_lecture · professor_material · exercise · lab_report");
        println!("  personal_note · external_reference · other");
        print!("Source > ");
        io::stdout().flush()?;
        let mut source = String::new();
        if io::stdin().read_line(&mut source)? == 0 {
            bail!("saisie de la provenance annulée");
        }
        match validate_ingest_source(&source) {
            Ok(source) => return Ok(source),
            Err(error) => eprintln!("{error}"),
        }
    }
}

fn print_recovery_report(report: &nemo_app::AudioCaptureRecoveryReport) {
    if report.candidates.is_empty() {
        println!("{}", pretty::status_label("Aucune capture récupérable détectée."));
    }
    for candidate in &report.candidates {
        println!();
        print!("{}", pretty::heading(&format!("Capture {}", candidate.capture_id)));
        print!(
            "{}",
            pretty::label_value(
                "Manifeste / artefact",
                &format!("{} · {}", candidate.manifest_state, candidate.artifact_kind),
            )
        );
        print!(
            "{}",
            pretty::label_value(
                "Séance",
                &format!("{} · {}", candidate.session_title, candidate.session_id),
            )
        );
        print!(
            "{}",
            pretty::label_value(
                "Démarrée / périphérique",
                &format!("{} · {}", candidate.started_at, candidate.device_name),
            )
        );
        print!(
            "{}",
            pretty::label_value(
                "Audio récupérable",
                &format!(
                    "{} Hz · {} canal(aux) · {} frames · {} ms",
                    candidate.sample_rate_hz,
                    candidate.channels,
                    candidate.frames_recoverable,
                    candidate.duration_ms
                ),
            )
        );
        print!(
            "{}",
            pretty::label_value(
                "Taille / job",
                &format!(
                    "{} octets · {} ({})",
                    candidate.size_bytes,
                    candidate.job_reference,
                    candidate.job_state.as_deref().unwrap_or("introuvable")
                ),
            )
        );
        print!(
            "{}",
            pretty::label_value(
                "Import",
                if candidate.recoverable {
                    "possible après confirmation explicite"
                } else {
                    "indisponible"
                },
            )
        );
        if let Some(warning) = &candidate.warning {
            print!("{}", pretty::label_value("Attention", warning));
        }
    }
    for issue in &report.issues {
        eprintln!(
            "{}",
            pretty::status_label(&format!("Capture {} : {}", issue.capture_id, issue.message))
        );
    }
}

fn print_recovery_outcome(outcome: &nemo_app::AudioCaptureRecoveryOutcome) {
    print!("{}", pretty::heading("Capture récupérée et importée"));
    print!("{}", pretty::label_value("Capture", &outcome.capture_id));
    print!(
        "{}",
        pretty::label_value(
            "Origine",
            if outcome.recovered_from_partial { "partial" } else { "ready" },
        )
    );
    print!(
        "{}",
        pretty::label_value(
            "Frames / durée",
            &format!("{} · {} ms", outcome.frames_recovered, outcome.duration_ms),
        )
    );
    print!("{}", pretty::label_value("Ressource", &outcome.ingest.material.id.short_ref()));
    print!("{}", pretty::label_value("Stockage", &outcome.ingest.material.stored_path));
}

enum DigestProgressMessage {
    Event(ExecutionProgress),
    Finish,
}

struct DigestProgressReporter {
    started_at: Instant,
    tick: usize,
    json: bool,
    stderr_is_terminal: bool,
    sender: Option<mpsc::Sender<DigestProgressMessage>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl DigestProgressReporter {
    fn new(json: bool) -> Result<Self> {
        let started_at = Instant::now();
        let stderr_is_terminal = io::stderr().is_terminal();
        let (sender, worker) = if stderr_is_terminal && !json {
            let (sender, receiver) = mpsc::channel();
            let worker = thread::Builder::new().name("nemo-digest-progress".to_owned()).spawn(
                move || {
                    let mut current = ExecutionProgress::activity("Démarrage du digest");
                    let mut history = VecDeque::new();
                    history.push_back(current.message.clone());
                    let mut tick = 0_usize;
                    loop {
                        match receiver.recv_timeout(Duration::from_millis(100)) {
                            Ok(DigestProgressMessage::Event(event)) => {
                                if history.back() != Some(&event.message) {
                                    history.push_back(event.message.clone());
                                    while history.len() > 4 {
                                        history.pop_front();
                                    }
                                }
                                current = event;
                            }
                            Ok(DigestProgressMessage::Finish)
                            | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                        }
                        render_digest_spinner(&current, started_at, &mut tick);
                    }
                    eprint!("\r\x1b[2K");
                    eprintln!();
                    if history.len() > 1 {
                        eprintln!("Étapes récentes :");
                        for message in history {
                            eprintln!("  · {message}");
                        }
                    }
                },
            )?;
            (Some(sender), Some(worker))
        } else {
            (None, None)
        };
        Ok(Self { started_at, tick: 0, json, stderr_is_terminal, sender, worker })
    }

    fn report(&mut self, event: ExecutionProgress) {
        if let Some(sender) = &self.sender {
            if sender.send(DigestProgressMessage::Event(event.clone())).is_ok() {
                return;
            }
            self.sender = None;
        }
        render_progress_event(
            event,
            self.started_at,
            &mut self.tick,
            self.json,
            self.stderr_is_terminal,
        );
    }

    fn finish(&mut self) -> Result<()> {
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(DigestProgressMessage::Finish);
        } else {
            finish_progress_line(self.stderr_is_terminal, self.json);
        }
        if let Some(worker) = self.worker.take() {
            worker.join().map_err(|_| {
                anyhow::anyhow!("le rendu de progression du digest s'est interrompu")
            })?;
        }
        Ok(())
    }
}

fn render_digest_spinner(event: &ExecutionProgress, started_at: Instant, tick: &mut usize) {
    const SPINNER: [&str; 4] = ["|", "/", "-", "\\"];
    let symbol = SPINNER[*tick % SPINNER.len()];
    *tick = tick.wrapping_add(1);
    let seconds = started_at.elapsed().as_secs();
    eprint!("\r\x1b[2K{symbol} {} · {:02}:{:02}", event.message, seconds / 60, seconds % 60);
    let _flush_result = io::stderr().flush();
}

fn render_progress_event(
    event: ExecutionProgress,
    started_at: Instant,
    tick: &mut usize,
    json: bool,
    stderr_is_terminal: bool,
) {
    let elapsed = started_at.elapsed();
    let elapsed_ms = elapsed.as_millis();
    if json {
        let value = serde_json::json!({
            "type": "progress",
            "elapsed_ms": elapsed_ms,
            "percent": event.percent,
            "message": event.message,
        });
        eprintln!("{}", value);
        return;
    }

    if stderr_is_terminal {
        const SPINNER: [&str; 4] = ["|", "/", "-", "\\"];
        let symbol = SPINNER[*tick % SPINNER.len()];
        *tick = tick.wrapping_add(1);
        let seconds = elapsed.as_secs();
        let elapsed_label = format!("{:02}:{:02}", seconds / 60, seconds % 60);
        match event.percent {
            Some(percent) => {
                let filled = ((percent as usize * 24) / 100).min(24);
                let bar = format!("{}{}", "━".repeat(filled), "─".repeat(24 - filled));
                let eta = if percent > 0 {
                    let remaining_ms = elapsed_ms
                        .saturating_mul(100u128.saturating_sub(percent as u128))
                        / percent as u128;
                    let remaining_seconds = (remaining_ms / 1000) as u64;
                    format!(" · reste ~{:02}:{:02}", remaining_seconds / 60, remaining_seconds % 60)
                } else {
                    String::new()
                };
                eprint!(
                    "\r\x1b[2K{symbol} {}  {bar} [{percent:3}%] · {elapsed_label}{eta}",
                    event.message
                );
            }
            None => eprint!("\r\x1b[2K{symbol} {} · {elapsed_label}", event.message),
        }
        let _flush_result = io::stderr().flush();
    } else {
        let seconds = elapsed.as_secs();
        match event.percent {
            Some(percent) => eprintln!(
                "[{:02}:{:02}] {} [{percent:3}%]",
                seconds / 60,
                seconds % 60,
                event.message
            ),
            None => eprintln!("[{:02}:{:02}] {}", seconds / 60, seconds % 60, event.message),
        }
    }
}

fn finish_progress_line(stderr_is_terminal: bool, json: bool) {
    if stderr_is_terminal && !json {
        eprintln!();
    }
}

fn render_transcript(
    draft: &nemo_app::TranscriptionEditDraft,
    format: TranscriptFormat,
) -> Result<String> {
    let mut output = String::new();
    match format {
        TranscriptFormat::Json => return Ok(serde_json::to_string_pretty(draft)? + "\n"),
        TranscriptFormat::Text => {
            writeln!(&mut output, "TRANSCRIPTION NEMO")?;
            writeln!(&mut output, "Ressource : {}", draft.material_id)?;
            writeln!(&mut output, "Job / run : {} / {}", draft.job_reference, draft.run_reference,)?;
            writeln!(
                &mut output,
                "Langue : {}\n",
                draft.detected_language.as_deref().unwrap_or("inconnue"),
            )?;
            if draft.segments.is_empty() {
                writeln!(&mut output, "Aucun segment vocal détecté.")?;
            }
            for segment in &draft.segments {
                let speaker = segment
                    .speaker_label
                    .as_deref()
                    .map(clean_transcript_field)
                    .filter(|value| !value.is_empty())
                    .map(|value| format!("[{value}] "))
                    .unwrap_or_default();
                let text = clean_transcript_field(&segment.text);
                writeln!(
                    &mut output,
                    "[{} → {}] {}{}",
                    format_transcript_timestamp(segment.start_ms, '.'),
                    format_transcript_timestamp(segment.end_ms, '.'),
                    speaker,
                    text,
                )?;
            }
        }
        TranscriptFormat::Srt => {
            for (index, segment) in draft.segments.iter().enumerate() {
                let speaker = segment
                    .speaker_label
                    .as_deref()
                    .map(clean_transcript_field)
                    .filter(|value| !value.is_empty())
                    .map(|value| format!("[{value}] "))
                    .unwrap_or_default();
                writeln!(&mut output, "{}", index + 1)?;
                writeln!(
                    &mut output,
                    "{} --> {}",
                    format_transcript_timestamp(segment.start_ms, ','),
                    format_transcript_timestamp(segment.end_ms, ','),
                )?;
                writeln!(&mut output, "{}{}\n", speaker, clean_transcript_field(&segment.text))?;
            }
        }
        TranscriptFormat::Vtt => {
            output.push_str("WEBVTT\n\n");
            for segment in &draft.segments {
                let speaker = segment
                    .speaker_label
                    .as_deref()
                    .map(clean_transcript_field)
                    .filter(|value| !value.is_empty())
                    .map(|value| format!("[{value}] "))
                    .unwrap_or_default();
                writeln!(
                    &mut output,
                    "{} --> {}",
                    format_transcript_timestamp(segment.start_ms, '.'),
                    format_transcript_timestamp(segment.end_ms, '.'),
                )?;
                writeln!(&mut output, "{}{}\n", speaker, clean_transcript_field(&segment.text))?;
            }
        }
    }
    Ok(output)
}

fn format_transcript_timestamp(milliseconds: u64, decimal_separator: char) -> String {
    let hours = milliseconds / 3_600_000;
    let minutes = (milliseconds / 60_000) % 60;
    let seconds = (milliseconds / 1_000) % 60;
    let millis = milliseconds % 1_000;
    format!("{hours:02}:{minutes:02}:{seconds:02}{decimal_separator}{millis:03}")
}

fn clean_transcript_field(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn write_new_export(path: &Path, contents: &[u8]) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).with_context(|| {
        format!(
            "création du fichier d'export {} (un fichier existant ne sera pas écrasé)",
            path.display()
        )
    })?;
    if let Err(error) = file.write_all(contents).and_then(|()| file.sync_all()) {
        drop(file);
        let _remove_incomplete_export = fs::remove_file(path);
        return Err(error).with_context(|| format!("écriture de l'export {}", path.display()));
    }
    Ok(())
}

fn print_review_iteration_history(iterations: &[nemo_app::ReviewIteration]) {
    if iterations.is_empty() {
        println!("{}", pretty::status_label("Aucune itération enregistrée."));
        return;
    }
    print!("{}", pretty::heading("Historique des revues"));
    let rows = iterations
        .iter()
        .map(|iteration| {
            vec![
                iteration.id.short_ref(),
                iteration.kind.to_string(),
                iteration.state.to_string(),
                format!("{}/{}", iteration.decided_count(), iteration.items.len()),
                iteration.title.clone(),
            ]
        })
        .collect::<Vec<_>>();
    print!(
        "{}",
        pretty::render_table(&["Réf.", "Type", "État", "Décisions", "Titre"], &rows, &[2],)
    );
    for iteration in iterations {
        if iteration.items.iter().any(|item| item.selected_option.is_some()) {
            println!("\nDécisions — {}", iteration.id.short_ref());
        }
        for item in &iteration.items {
            if let Some(option) = item.selected_option.as_deref() {
                print!("    {} → {}", item.title, option);
                if let Some(payload) = item.selection_payload.as_ref() {
                    if let Some(text) = payload.get("text").and_then(serde_json::Value::as_str) {
                        print!(" · Avis : {text}");
                    }
                    if let Some(reason) = payload.get("reason").and_then(serde_json::Value::as_str)
                    {
                        print!(" · Motif : {reason}");
                    }
                    if let Some(content) =
                        payload.get("content").and_then(serde_json::Value::as_str)
                    {
                        print!(" · Correction : {content}");
                    }
                    if let Some(latex) = payload.get("latex").and_then(serde_json::Value::as_str) {
                        print!(" · LaTeX : {latex}");
                    }
                    if let Some(explanation) =
                        payload.get("explanation").and_then(serde_json::Value::as_str)
                    {
                        print!(" · Explication : {explanation}");
                    }
                }
                println!();
            }
        }
    }
}

fn print_review_item_details(details: &serde_json::Value) {
    let Some(object) = details.as_object() else {
        return;
    };
    for (key, label) in [
        ("question_type", "Type de question"),
        ("prompt", "Question"),
        ("suggested_label", "Notion proposée"),
        ("reason", "Justification proposée"),
        ("content", "Contenu proposé"),
        ("latex", "Formule LaTeX"),
        ("explanation", "Explication"),
        ("review_state", "État actuel"),
        ("review_reason", "Motif actuel"),
    ] {
        if let Some(value) = object.get(key).and_then(serde_json::Value::as_str) {
            println!("  {label} : {value}");
        }
    }
    if let Some(version_no) = object.get("version_no").and_then(serde_json::Value::as_u64) {
        println!("  Version : v{version_no}");
    }
    if let Some(options) = object.get("options").and_then(serde_json::Value::as_array) {
        println!("  Choix proposés :");
        for option in options {
            let Some(option) = option.as_object() else {
                continue;
            };
            let key = option.get("key").and_then(serde_json::Value::as_str).unwrap_or("?");
            let text =
                option.get("text").and_then(serde_json::Value::as_str).unwrap_or("(texte absent)");
            let correctness =
                if option.get("is_correct").and_then(serde_json::Value::as_bool).unwrap_or(false) {
                    " · bonne réponse"
                } else {
                    ""
                };
            println!("    [{key}] {text}{correctness}");
        }
    }
    if let Some(correct_option_ids) =
        object.get("correct_option_ids").and_then(serde_json::Value::as_array)
    {
        let values =
            correct_option_ids.iter().filter_map(serde_json::Value::as_str).collect::<Vec<_>>();
        if !values.is_empty() {
            println!("  Clé attendue : {}", values.join(", "));
        }
    }
    if let Some(confidence) = object.get("confidence").and_then(serde_json::Value::as_f64) {
        println!("  Confiance indicative : {:.0} %", confidence * 100.0);
    }
    if let Some(topic_id) = object.get("suggested_topic_id").and_then(serde_json::Value::as_str) {
        let reference = short_ref_from_str(topic_id).unwrap_or_else(|| topic_id.to_owned());
        println!("  Notion canonique cible : {reference}");
    }
    if let Some(topic_ids) = object
        .get("topic_ids")
        .and_then(serde_json::Value::as_array)
        .filter(|values| !values.is_empty())
    {
        let references = topic_ids
            .iter()
            .filter_map(serde_json::Value::as_str)
            .map(|value| short_ref_from_str(value).unwrap_or_else(|| value.to_owned()))
            .collect::<Vec<_>>()
            .join(", ");
        println!("  Notions liées : {references}");
    }
    if let Some(evidence_items) = object
        .get("evidence")
        .and_then(serde_json::Value::as_array)
        .filter(|values| !values.is_empty())
    {
        println!("  Preuves :");
        for (index, evidence) in evidence_items.iter().enumerate() {
            let Some(evidence) = evidence.as_object() else {
                continue;
            };
            let resource = evidence
                .get("resource_id")
                .or_else(|| evidence.get("material_id"))
                .and_then(serde_json::Value::as_str)
                .map(|value| short_ref_from_str(value).unwrap_or_else(|| value.to_owned()))
                .unwrap_or_else(|| "ressource inconnue".to_owned());
            let mut location = Vec::new();
            if let Some(page) = evidence.get("page_number").and_then(serde_json::Value::as_u64) {
                location.push(format!("page {page}"));
            }
            if let Some(pages) = evidence.get("page_numbers").and_then(serde_json::Value::as_array)
            {
                let values = pages
                    .iter()
                    .filter_map(serde_json::Value::as_u64)
                    .map(|page| page.to_string())
                    .collect::<Vec<_>>();
                if !values.is_empty() {
                    location.push(format!("pages {}", values.join(", ")));
                }
            }
            if let (Some(start), Some(end)) = (
                evidence.get("start_ms").and_then(serde_json::Value::as_u64),
                evidence.get("end_ms").and_then(serde_json::Value::as_u64),
            ) {
                location.push(format!(
                    "{}–{}",
                    format_transcript_timestamp(start, ','),
                    format_transcript_timestamp(end, ',')
                ));
            }
            let location = if location.is_empty() {
                String::new()
            } else {
                format!(" · {}", location.join(" · "))
            };
            println!("    {}. {}{}", index + 1, resource, location);
            if let Some(quote) =
                evidence.get("quote_or_excerpt").and_then(serde_json::Value::as_str)
            {
                let excerpt = quote.chars().take(500).collect::<String>();
                println!(
                    "       «{}{}»",
                    excerpt,
                    if quote.chars().count() > 500 { "…" } else { "" }
                );
            }
        }
    }
}

fn print_review_iteration(iteration: &nemo_app::ReviewIteration) {
    print!("{}", pretty::heading(&iteration.title));
    print!(
        "{}",
        pretty::label_value(
            "Itération",
            &format!(
                "{} · type {} · état {}",
                iteration.id.short_ref(),
                iteration.kind,
                iteration.state
            ),
        )
    );
    print!(
        "{}",
        pretty::label_value(
            "Progression",
            &format!(
                "{}/{} choix · {} restant(s)",
                iteration.decided_count(),
                iteration.items.len(),
                iteration.pending_count()
            ),
        )
    );
    if iteration.state == nemo_app::ReviewIterationState::AwaitingConfirmation {
        println!();
        print!("{}", pretty::heading("Récapitulatif des décisions"));
        for (index, item) in iteration.items.iter().enumerate() {
            let choice = item.selected_option.as_deref().unwrap_or("sans choix");
            print!(
                "{}",
                pretty::label_value(
                    &format!("{}. {} → {}", index + 1, item.title, choice),
                    &item.summary,
                )
            );
            if let Some(payload) = item.selection_payload.as_ref() {
                if let Some(text) = payload.get("text").and_then(serde_json::Value::as_str) {
                    print!("{}", pretty::label_value("Avis", text));
                }
                if let Some(reason) = payload.get("reason").and_then(serde_json::Value::as_str) {
                    print!("{}", pretty::label_value("Motif", reason));
                }
                if let Some(content) = payload.get("content").and_then(serde_json::Value::as_str) {
                    print!("{}", pretty::label_value("Correction", content));
                }
                if let Some(latex) = payload.get("latex").and_then(serde_json::Value::as_str) {
                    print!("{}", pretty::label_value("LaTeX", latex));
                }
                if let Some(explanation) =
                    payload.get("explanation").and_then(serde_json::Value::as_str)
                {
                    print!("{}", pretty::label_value("Explication", explanation));
                }
            }
        }
        println!();
        print!(
            "{}",
            pretty::label_value(
                "Actions",
                "`nemo iter confirm --yes` · `nemo iter revise` · `nemo iter all <option>` · `nemo iter pause` · `nemo iter history`",
            )
        );
        return;
    }
    if let Some(item) = iteration.current_item() {
        println!();
        print!(
            "{}",
            pretty::heading(&format!(
                "Élément {}/{} — {}",
                iteration.cursor + 1,
                iteration.items.len(),
                item.title
            ))
        );
        println!("{}", item.summary);
        print_review_item_details(&item.details);
        if let Some(selected) = item.selected_option.as_deref() {
            print!(
                "{}",
                pretty::label_value(
                    "Dernier choix",
                    &format!("{selected} (Entrée pour le conserver)")
                )
            );
        }
        for option in &item.options {
            println!(
                "  [{}] {}{} — {}",
                option.key,
                option.label,
                if option.recommended { " · recommandé" } else { "" },
                option.description.as_deref().unwrap_or("")
            );
        }
    }
    println!();
    print!(
        "{}",
        pretty::label_value(
            "Commandes",
            "`nemo iter resume` · `nemo iter pause` · `nemo iter show`",
        )
    );
}

fn run_review_iteration_interactive(app: &NemoApp) -> Result<()> {
    loop {
        let Some(iteration) = app.current_review_iteration()? else {
            println!("Aucune itération ouverte.");
            return Ok(());
        };
        match iteration.state {
            nemo_app::ReviewIterationState::Suspended => {
                let _iteration = app.resume_review_iteration()?;
            }
            nemo_app::ReviewIterationState::AwaitingConfirmation => {
                print_review_iteration(&iteration);
                println!(
                    "\nTout est correct ? [o] confirmer · [r] revoir les choix · [t] appliquer une action groupée · [s] suspendre · [x] annuler"
                );
                let answer = prompt_line("Récapitulatif > ")?.to_ascii_lowercase();
                match answer.as_str() {
                    "o" | "oui" => {
                        if prompt_yes_no("Appliquer définitivement toutes les décisions ?")? {
                            let completed = app.confirm_review_iteration()?;
                            println!(
                                "Revue confirmée : {} éléments traités.",
                                completed.items.len()
                            );
                            return Ok(());
                        }
                    }
                    "r" | "revoir" => {
                        let _iteration = app.reopen_review_iteration(None)?;
                    }
                    "t" | "tout" => {
                        let bulk_key = if iteration
                            .items
                            .iter()
                            .all(|item| item.options.iter().any(|option| option.key == "accept"))
                        {
                            "accept"
                        } else if iteration
                            .items
                            .iter()
                            .all(|item| item.options.iter().any(|option| option.key == "approve"))
                        {
                            "approve"
                        } else {
                            anyhow::bail!(
                                "aucune action positive commune ; utilisez `nemo iter all <option>`"
                            );
                        };
                        let _iteration = app.choose_all_review_iteration_items(bulk_key)?;
                    }
                    "s" | "suspendre" | "q" => {
                        let paused = app.suspend_review_iteration()?;
                        println!(
                            "Itération suspendue : {}. Reprise avec `nemo iter resume`.",
                            paused.id.short_ref()
                        );
                        return Ok(());
                    }
                    "x" | "annuler" => {
                        let cancelled = app.cancel_review_iteration()?;
                        println!("Itération annulée : {}.", cancelled.id.short_ref());
                        return Ok(());
                    }
                    _ => eprintln!("Choix invalide ; le récapitulatif est conservé."),
                }
            }
            nemo_app::ReviewIterationState::InProgress => {
                let Some(item) = iteration.current_item() else {
                    anyhow::bail!("itération incohérente : curseur sans élément courant");
                };
                println!("\n{}", iteration.title);
                println!(
                    "Élément {}/{} — {}",
                    iteration.cursor + 1,
                    iteration.items.len(),
                    item.title
                );
                println!("{}", item.summary);
                print_review_item_details(&item.details);
                if let Some(selected) = item.selected_option.as_deref() {
                    println!(
                        "Dernier choix : {selected} · Entrée conserve le choix et la réponse."
                    );
                }
                if let Some(payload) = item.selection_payload.as_ref() {
                    if let Some(text) = payload.get("text").and_then(serde_json::Value::as_str) {
                        println!("Dernier avis : {text}");
                    }
                    if let Some(reason) = payload.get("reason").and_then(serde_json::Value::as_str)
                    {
                        println!("Dernier motif : {reason}");
                    }
                    if let Some(content) =
                        payload.get("content").and_then(serde_json::Value::as_str)
                    {
                        println!("Dernier contenu corrigé : {content}");
                    }
                    if let Some(latex) = payload.get("latex").and_then(serde_json::Value::as_str) {
                        println!("Dernier LaTeX corrigé : {latex}");
                    }
                    if let Some(explanation) =
                        payload.get("explanation").and_then(serde_json::Value::as_str)
                    {
                        println!("Dernière explication corrigée : {explanation}");
                    }
                }
                for option in &item.options {
                    println!(
                        "  [{}] {}{} — {}",
                        option.key,
                        option.label,
                        if option.recommended { " · recommandé" } else { "" },
                        option.description.as_deref().unwrap_or("")
                    );
                }
                let answer = prompt_line("Choix (clé, Entrée = conserver, p = suspendre) > ")?;
                if answer.eq_ignore_ascii_case("p")
                    || answer.eq_ignore_ascii_case("pause")
                    || answer.eq_ignore_ascii_case("q")
                {
                    let paused = app.suspend_review_iteration()?;
                    println!(
                        "Itération suspendue : {}. Reprise avec `nemo iter resume`.",
                        paused.id.short_ref()
                    );
                    return Ok(());
                }
                let reuse_previous = answer.is_empty();
                let selected = if reuse_previous {
                    item.selected_option.clone().ok_or_else(|| {
                        anyhow::anyhow!("aucun choix précédent ; sélectionnez une option")
                    })?
                } else {
                    let normalized = answer.to_ascii_lowercase();
                    let matches = item
                        .options
                        .iter()
                        .filter(|option| {
                            option.key == normalized || option.key.starts_with(&normalized)
                        })
                        .map(|option| option.key.as_str())
                        .collect::<Vec<_>>();
                    match matches.as_slice() {
                        [only] => (*only).to_owned(),
                        [] => anyhow::bail!("option inconnue `{answer}`"),
                        _ => anyhow::bail!(
                            "préfixe ambigu `{answer}` ; choisissez une clé complète : {}",
                            matches.join(", ")
                        ),
                    }
                };
                let payload = if reuse_previous {
                    item.selection_payload.clone()
                } else {
                    match selected.as_str() {
                        "respond" => {
                            let response = prompt_line("Votre avis / réponse > ")?;
                            if response.trim().is_empty() {
                                anyhow::bail!("la réponse ne peut pas être vide");
                            }
                            Some(serde_json::json!({"text": response}))
                        }
                        "correct" => {
                            let content = prompt_line("Contenu corrigé (vide pour conserver) > ")?;
                            let latex = prompt_line("LaTeX corrigé (vide pour conserver) > ")?;
                            let explanation =
                                prompt_line("Explication corrigée (vide pour conserver) > ")?;
                            let mut fields = serde_json::Map::new();
                            if !content.trim().is_empty() {
                                fields.insert(
                                    "content".to_owned(),
                                    serde_json::Value::String(content),
                                );
                            }
                            if !latex.trim().is_empty() {
                                fields.insert("latex".to_owned(), serde_json::Value::String(latex));
                            }
                            if !explanation.trim().is_empty() {
                                fields.insert(
                                    "explanation".to_owned(),
                                    serde_json::Value::String(explanation),
                                );
                            }
                            if fields.is_empty() {
                                anyhow::bail!(
                                    "aucun champ corrigé ; le choix n'a pas été enregistré"
                                );
                            }
                            Some(serde_json::Value::Object(fields))
                        }
                        "reject" if iteration.kind == "digest_items" => {
                            let reason = prompt_line("Motif du rejet > ")?;
                            if reason.trim().is_empty() {
                                anyhow::bail!("le motif de rejet ne peut pas être vide");
                            }
                            Some(serde_json::json!({"reason": reason}))
                        }
                        "reject" if iteration.kind == "question_versions" => {
                            let reason = prompt_line("Motif du rejet (facultatif) > ")?;
                            if reason.trim().is_empty() {
                                None
                            } else {
                                Some(serde_json::json!({"reason": reason}))
                            }
                        }
                        _ => None,
                    }
                };
                app.choose_review_iteration_item(&item.item_ref, &selected, payload)?;
            }
            nemo_app::ReviewIterationState::Completed
            | nemo_app::ReviewIterationState::Cancelled => {
                println!("Cette itération est déjà terminée.");
                return Ok(());
            }
        }
    }
}

fn prompt_line(prompt: &str) -> Result<String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    prompt_line_from(&mut input, &mut output, prompt)
}

fn prompt_line_from<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
    prompt: &str,
) -> Result<String> {
    write!(output, "{prompt}")?;
    output.flush()?;
    let mut answer = String::new();
    if input.read_line(&mut answer)? == 0 {
        bail!(
            "saisie interrompue ; la configuration n'est pas finalisée et pourra être reprise avec `nemo setup`"
        );
    }
    Ok(answer.trim().to_owned())
}

fn prompt_yes_no(prompt: &str) -> Result<bool> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    prompt_yes_no_from(&mut input, &mut output, prompt)
}

fn prompt_yes_no_from<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
    prompt: &str,
) -> Result<bool> {
    loop {
        let answer =
            prompt_line_from(input, output, &format!("{prompt} [o/N] "))?.to_ascii_lowercase();
        match answer.as_str() {
            "o" | "oui" | "y" | "yes" => return Ok(true),
            "" | "n" | "non" | "no" => return Ok(false),
            _ => writeln!(output, "Répondez par oui ou non.")?,
        }
    }
}

fn print_pdf_export_catalog(
    catalog: &nemo_app::DigestExportCatalog,
    profile: PdfProfile,
    detail_level: &str,
    selected_categories: &[ElementCategory],
) {
    print!("{}", pretty::heading(&format!("Catalogue PDF — {}", catalog.session_title)));
    print!(
        "{}",
        pretty::label_value(
            "Run / révision",
            &format!("{} · {}", catalog.run_reference, catalog.review_revision),
        )
    );
    print!(
        "{}",
        pretty::label_value(
            "Éléments",
            &format!(
                "{} approuvés · {} en attente · {} rejetés · {} non pris en charge",
                catalog.catalog.approved_item_count,
                catalog.catalog.pending_item_count,
                catalog.catalog.rejected_item_count,
                catalog.catalog.unsupported_item_count
            ),
        )
    );
    if catalog.catalog.entries.is_empty() {
        println!("Aucune catégorie approuvée pour le moment.");
    } else {
        let rows = catalog
            .catalog
            .entries
            .iter()
            .map(|entry| {
                vec![
                    entry.label.clone(),
                    entry.category.as_str().to_owned(),
                    entry.approved_count.to_string(),
                ]
            })
            .collect::<Vec<_>>();
        print!("{}", pretty::render_table(&["Catégorie", "Identifiant", "Approuvés"], &rows, &[]));
    }
    print!(
        "{}",
        pretty::label_value(
            "Sélection",
            &format!("profil {} · détail {}", profile.as_str(), detail_level),
        )
    );
    if selected_categories.is_empty() {
        println!("  Aucune catégorie du profil n'est disponible dans ce digest.");
    } else {
        let rows = selected_categories
            .iter()
            .map(|category| vec![category.as_str().to_owned()])
            .collect::<Vec<_>>();
        print!("{}", pretty::render_table(&["Catégorie sélectionnée"], &rows, &[]));
    }
}

fn record_pdf_build(
    app: &NemoApp,
    session: &nemo_domain::Session,
    document: &nemo_export::ApprovedDigestDocument,
    format: &str,
    output_path: &Path,
    manifest_path: Option<&Path>,
) -> Result<PathBuf> {
    let output_path = fs::canonicalize(output_path)
        .with_context(|| format!("résolution du fichier construit {}", output_path.display()))?;
    let manifest_path = manifest_path
        .map(fs::canonicalize)
        .transpose()
        .with_context(|| "résolution du manifeste PDF construit")?;
    let course_title = document
        .metadata
        .course_title
        .as_deref()
        .filter(|title| !title.trim().is_empty())
        .context("le document construit ne contient pas de titre de cours")?;
    let record = PdfBuildCatalogRecord {
        schema_version: 1,
        artifact_kind: "nemo_build".to_owned(),
        course_id: session.course_id.to_string(),
        course_title: course_title.to_owned(),
        session_id: session.id.to_string(),
        session_title: document
            .metadata
            .session_title
            .clone()
            .unwrap_or_else(|| session.title.clone()),
        format: format.to_owned(),
        output_path: output_path.display().to_string(),
        manifest_path: manifest_path.map(|path| path.display().to_string()),
        digest_run_reference: document.metadata.digest_run_ref.clone(),
        review_revision: document.metadata.review_revision,
        profile: document.profile.as_str().to_owned(),
        detail_level: match document.detail_level {
            DetailLevel::Compact => "compact",
            DetailLevel::Standard => "standard",
            DetailLevel::Detailed => "detailed",
        }
        .to_owned(),
        generated_at: Utc::now().to_rfc3339(),
    };
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("horloge système antérieure à l'époque Unix")?
        .as_nanos();
    let course_directory = PathBuf::from(PDF_BUILD_CATALOG_DIRECTORY).join(&record.course_id);
    app.vault().ensure_directory(&course_directory)?;
    let record_path = course_directory.join(format!("{}-{timestamp}.json", session.id.short_ref()));
    let bytes =
        serde_json::to_vec_pretty(&record).context("sérialisation du catalogue de builds")?;
    app.vault()
        .write_atomic(&record_path, &bytes)
        .with_context(|| format!("enregistrement du build dans {}", record_path.display()))?;
    Ok(record_path)
}

fn list_pdf_builds(app: &NemoApp, course_id: &str) -> Result<Vec<PdfBuildCatalogRecord>> {
    let relative_directory = PathBuf::from(PDF_BUILD_CATALOG_DIRECTORY).join(course_id);
    let directory = app.vault().resolve_relative(&relative_directory)?;
    let metadata = match fs::symlink_metadata(&directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("lecture du catalogue {}", directory.display()));
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        bail!("le catalogue de builds doit être un dossier régulier : {}", directory.display());
    }

    let mut records = Vec::new();
    for entry in fs::read_dir(&directory)
        .with_context(|| format!("lecture du catalogue {}", directory.display()))?
    {
        let entry = entry.context("lecture d'une entrée du catalogue de builds")?;
        let entry_path = entry.path();
        let metadata = fs::symlink_metadata(&entry_path)
            .with_context(|| format!("lecture des métadonnées de {}", entry_path.display()))?;
        if metadata.file_type().is_symlink() {
            bail!("lien symbolique interdit dans le catalogue : {}", entry_path.display());
        }
        if !metadata.is_file() || entry_path.extension().and_then(OsStr::to_str) != Some("json") {
            continue;
        }
        if metadata.len() > MAX_PDF_BUILD_RECORD_BYTES {
            bail!("entrée de catalogue trop volumineuse : {}", entry_path.display());
        }
        let bytes = fs::read(&entry_path)
            .with_context(|| format!("lecture de {}", entry_path.display()))?;
        let record: PdfBuildCatalogRecord = serde_json::from_slice(&bytes)
            .with_context(|| format!("catalogue invalide : {}", entry_path.display()))?;
        if record.schema_version != 1
            || record.artifact_kind != "nemo_build"
            || record.course_id != course_id
            || !matches!(record.format.as_str(), "pdf" | "typst")
            || !Path::new(&record.output_path).is_absolute()
            || record.session_id.trim().is_empty()
            || record.session_title.trim().is_empty()
        {
            bail!("entrée de build invalide : {}", entry_path.display());
        }
        records.push(record);
    }
    records.sort_by(|left, right| right.generated_at.cmp(&left.generated_at));
    Ok(records)
}

fn build_file_exists(path: &str) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(metadata.is_file() && !metadata.file_type().is_symlink()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("vérification du fichier {path}")),
    }
}

fn open_command(path: &Path) -> String {
    format!("nemo open {}", quote_shell_argument(&path.display().to_string()))
}

#[cfg(windows)]
fn quote_shell_argument(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\\\""))
}

#[cfg(not(windows))]
fn quote_shell_argument(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn print_pdf_builds(course_title: &str, records: &[PdfBuildCatalogRecord]) -> Result<()> {
    print!("{}", pretty::heading(&format!("Fichiers construits — {course_title}")));
    if records.is_empty() {
        println!("Aucun build Nemo enregistré pour ce cours.");
        return Ok(());
    }
    for (index, record) in records.iter().enumerate() {
        let availability =
            if build_file_exists(&record.output_path)? { "présent" } else { "introuvable" };
        if index > 0 {
            println!();
        }
        print!(
            "{}",
            pretty::label_value(
                &format!("{} · {}", record.format.to_uppercase(), record.session_title),
                &format!(
                    "{} · révision {} · {} · détail {}",
                    availability, record.review_revision, record.profile, record.detail_level
                ),
            )
        );
        println!("  Fichier : {}", record.output_path);
        if let Some(manifest_path) = &record.manifest_path {
            println!("  Manifeste : {manifest_path}");
        }
        println!("  Ouvrir : {}", open_command(Path::new(&record.output_path)));
    }
    Ok(())
}

fn print_digest_review(review: &nemo_app::DigestReviewDraft) {
    print!(
        "{}",
        pretty::heading(&format!("Digest {} — {}", review.run_reference, review.session_title))
    );
    print!("{}", pretty::label_value("Séance", &review.session_id));
    print!(
        "{}",
        pretty::label_value(
            "Révision",
            &format!(
                "{} · {} approuvés · {} rejetés · {} en attente",
                review.review_revision,
                review.approved_count,
                review.rejected_count,
                review.pending_count,
            ),
        )
    );
    print!("{}", pretty::label_value("Artefact", &review.digest_path));
    for (index, entry) in review.items.iter().enumerate() {
        let label = match entry.review_state.as_str() {
            "approved" => "APPROUVÉ",
            "rejected" => "REJETÉ",
            "unsupported" => "SANS SUPPORT",
            _ => "À RELIRE",
        };
        println!();
        print!(
            "{}",
            pretty::heading(&format!("{}. {:?} · {}", index + 1, entry.item.kind, entry.item.id,))
        );
        println!("État : {}", pretty::status_label(label));
        println!("{}", entry.item.content);
        if let Some(importance) = entry.item.importance {
            println!(
                "Importance : {}",
                match importance {
                    nemo_llm::DigestImportance::Essential => "essentielle",
                    nemo_llm::DigestImportance::Important => "importante",
                    nemo_llm::DigestImportance::Supplementary => "complémentaire",
                }
            );
        }
        if !entry.item.purposes.is_empty() {
            let purposes = entry
                .item
                .purposes
                .iter()
                .map(|purpose| match purpose {
                    nemo_llm::DigestPurpose::Memorize => "mémoriser",
                    nemo_llm::DigestPurpose::Understand => "comprendre",
                    nemo_llm::DigestPurpose::Apply => "appliquer",
                    nemo_llm::DigestPurpose::Revise => "réviser",
                    nemo_llm::DigestPurpose::PrepareExam => "préparer une évaluation",
                })
                .collect::<Vec<_>>()
                .join(", ");
            println!("Finalités : {purposes}");
        }
        if let Some(presentation) = entry.item.presentation.as_ref() {
            if let Some(compact) = presentation.compact.as_deref() {
                println!("Version compacte : {compact}");
            }
            if let Some(detailed) = presentation.detailed.as_deref() {
                println!("Version développée : {detailed}");
            }
        }
        if let Some(latex) = entry.item.latex.as_deref() {
            println!("LaTeX : {latex}");
        }
        if let Some(explanation) = entry.item.explanation.as_deref() {
            println!("Explication : {explanation}");
        }
        if !entry.item.topic_ids.is_empty() {
            println!("Topics : {}", entry.item.topic_ids.join(", "));
        }
        if let Some(reason) = entry.review_reason.as_deref() {
            println!("Motif : {reason}");
        }
        for evidence in &entry.item.evidence {
            let source = short_ref_from_str(&evidence.resource_id)
                .unwrap_or_else(|| evidence.resource_id.clone());
            let location = if let Some(page) = evidence.page_number {
                format!("page {page}")
            } else if let (Some(start), Some(end)) = (evidence.start_ms, evidence.end_ms) {
                format!("{start}–{end} ms")
            } else {
                "extrait texte".to_owned()
            };
            println!("  Source : {source} · {location}");
            if let Some(quote) = evidence.quote_or_excerpt.as_deref() {
                println!("    Citation : {}", quote.replace('\n', " "));
            }
        }
    }
    println!(
        "\nActions : nemo review {} approve <item-id> | reject <item-id> [--reason TEXT] | edit <item-id> [--content TEXT] [--latex TEX] [--explanation TEXT] | adopt",
        review.run_reference
    );
}

fn resolve_transcript_references(
    app: &NemoApp,
    reference: &str,
    legacy_run_reference: Option<&str>,
) -> Result<(String, String)> {
    if let Some(run_reference) = legacy_run_reference {
        Ok((reference.to_owned(), run_reference.to_owned()))
    } else {
        app.resolve_transcription_for_material(reference).map_err(Into::into)
    }
}

fn print_transcription_summary(outcome: &TranscriptionOutcome) {
    let language = outcome.transcription.detected_language.as_deref().unwrap_or("inconnue");
    print!("{}", pretty::heading("Transcription terminée"));
    print!("{}", pretty::label_value("Ressource", &outcome.material_id.short_ref()));
    print!(
        "{}",
        pretty::label_value(
            "Job",
            &format!("{} · {}", outcome.job.id.short_ref(), outcome.job.state),
        )
    );
    print!(
        "{}",
        pretty::label_value(
            "Run",
            &format!("{} · {}", outcome.run.id.short_ref(), outcome.run.state),
        )
    );
    print!("{}", pretty::label_value("Langue détectée", language));
    print!(
        "{}",
        pretty::label_value("Segments", &outcome.transcription.segments.len().to_string())
    );
    print!("{}", pretty::label_value("Durée audio", &format!("{} ms", outcome.audio_duration_ms)));
    print!("{}", pretty::label_value("Transcript", &outcome.transcript_path));
    print!("{}", pretty::label_value("JSON Whisper brut", &outcome.raw_output_path));
    println!(
        "Écouter : nemo audio play {} | dérivée : nemo audio play {} --normalized",
        outcome.material_id.short_ref(),
        outcome.material_id.short_ref()
    );
    print!("{}", pretty::heading("Validation humaine"));
    println!("La transcription est produite mais n'est pas encore approuvée.");
    println!("Prochaine commande : nemo transcript edit {}", outcome.material_id.short_ref());
    println!(
        "Après correction, l'action approuve la révision et la rend utilisable par les digests."
    );
}

fn print_transcription_next_actions(app: &NemoApp, material_id: &nemo_domain::MaterialId) {
    let context = app.current_context().ok();
    if let Some(context) = context {
        if let Some(session_id) = context.session_id {
            let session_reference = session_id.short_ref();
            if let Ok(materials) = app.list_materials(None, Some(&session_id.to_string())) {
                let remaining = materials
                    .iter()
                    .filter(|material| material.id != *material_id)
                    .filter(|material| material.media_kind == MediaKind::Audio)
                    .collect::<Vec<_>>();
                if !remaining.is_empty() {
                    println!("\nAutres audios à transcrire dans la séance {session_reference} :");
                    for material in remaining.iter().take(5) {
                        println!("  nemo transcribe {}", material.id.short_ref());
                    }
                }
            }
            println!(
                "\nAprès validation, préparer le digest : nemo digest prepare {session_reference}"
            );
        }
    }
}

fn emit<T: Serialize>(json: bool, value: &T) -> Result<()> {
    let mut value = serde_json::to_value(value)?;
    add_short_references(&mut value);
    if json {
        println!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        print!("{}", pretty::render_value(&value));
    }
    Ok(())
}

fn list_doc_entries(app: &NemoApp, args: &DocListArgs) -> Result<Vec<DocListEntry>> {
    let context = app.current_context()?;
    let current_session = context.session_id.map(|id| id.to_string());
    let current_course = match context.course_id {
        Some(id) => Some(id.to_string()),
        None => context
            .session_id
            .map(|id| {
                app.show_session(&id.to_string()).map(|session| session.course_id.to_string())
            })
            .transpose()?,
    };
    let course_reference = match args.course.as_deref() {
        Some(reference) if !reference.trim().is_empty() => Some(reference),
        Some(_) => Some(current_course.as_deref().with_context(
            || "aucun cours courant ; utilise `nemo use <cours>` ou passe `--course <réf>`",
        )?),
        None => None,
    };
    let session_reference = match args.session.as_deref() {
        Some(reference) if !reference.trim().is_empty() => Some(reference),
        Some(_) => Some(current_session.as_deref().with_context(
            || "aucune séance courante ; utilise `nemo use <séance>` ou passe `--session <réf>`",
        )?),
        None => None,
    };
    let materials = if args.all {
        app.list_materials(None, None)?
    } else if args.course.is_some() || args.session.is_some() {
        app.list_materials(course_reference, session_reference)?
    } else {
        match (current_session.as_deref(), current_course.as_deref()) {
            (Some(session), _) => app.list_materials(None, Some(session))?,
            (None, Some(course)) => app.list_materials(Some(course), None)?,
            (None, None) => {
                bail!(
                    "aucun cours ni séance courant ; utilise `nemo use <cours|séance>` ou `nemo doc list --all`"
                )
            }
        }
    };
    let material_ids =
        materials.iter().map(|material| material.id.to_string()).collect::<BTreeSet<_>>();
    let course_ids =
        materials.iter().map(|material| material.course_id.to_string()).collect::<BTreeSet<_>>();
    let mut course_names = BTreeMap::new();
    let mut sessions_by_material = BTreeMap::<String, Vec<DocListSession>>::new();

    for course_id in course_ids {
        let course = app.show_course(&course_id)?;
        course_names.insert(course_id.clone(), course.name);

        for session in app.list_sessions(Some(&course_id))? {
            let session_id = session.id.to_string();
            for linked_material in app.list_materials(None, Some(&session_id))? {
                let material_id = linked_material.id.to_string();
                if material_ids.contains(&material_id) {
                    sessions_by_material.entry(material_id).or_default().push(DocListSession {
                        id: session_id.clone(),
                        title: session.title.clone(),
                        session_date: session.session_date.to_string(),
                        status: session.status.as_str().to_owned(),
                    });
                }
            }
        }
    }

    materials
        .into_iter()
        .map(|material| {
            let id = material.id.to_string();
            let course_id = material.course_id.to_string();
            let course_name = course_names
                .get(&course_id)
                .cloned()
                .with_context(|| format!("nom absent pour le cours {course_id}"))?;
            let mut sessions = sessions_by_material.remove(&id).unwrap_or_default();
            sessions.sort_by(|left, right| {
                (&left.session_date, &left.title, &left.id).cmp(&(
                    &right.session_date,
                    &right.title,
                    &right.id,
                ))
            });
            let reference = material.id.short_ref();
            Ok(DocListEntry {
                id,
                original_name: material.original_name,
                course_id,
                course_name,
                source_kind: material.source_kind.as_str().to_owned(),
                media_kind: material.media_kind.as_str().to_owned(),
                stored_path: material.stored_path,
                sha256: material.sha256,
                size_bytes: material.size_bytes,
                metadata: material.metadata,
                created_at: material.created_at.to_rfc3339(),
                sessions,
                open_command: format!("nemo doc open {reference}"),
            })
        })
        .collect()
}

fn print_doc_list(app: &NemoApp, entries: &[DocListEntry]) {
    if entries.is_empty() {
        println!("Aucun document.");
        return;
    }

    let rows = entries
        .iter()
        .map(|entry| {
            let sessions = if entry.sessions.is_empty() {
                "Non lié".to_owned()
            } else {
                entry
                    .sessions
                    .iter()
                    .map(|session| format!("{} · {}", session.title, session.session_date))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            vec![
                short_ref_from_str(&entry.id).unwrap_or_else(|| entry.id.clone()),
                entry.original_name.clone(),
                entry.media_kind.clone(),
                entry.source_kind.clone(),
                format!("{} o", entry.size_bytes),
                entry.course_name.clone(),
                sessions,
            ]
        })
        .collect::<Vec<_>>();
    print!(
        "{}",
        pretty::render_table(
            &["Réf.", "Document", "Format", "Provenance", "Taille", "Cours", "Séances associées"],
            &rows,
            &[],
        )
    );

    for entry in entries {
        let reference = short_ref_from_str(&entry.id).unwrap_or_else(|| entry.id.clone());
        println!("\n{reference} · {}", entry.original_name);
        println!(
            "  Cours : {} ({}) · ajouté le {}",
            entry.course_name,
            short_ref_from_str(&entry.course_id).unwrap_or_else(|| entry.course_id.clone()),
            entry.created_at
        );
        println!(
            "  Type : {} · provenance : {} · taille : {} octets",
            entry.media_kind, entry.source_kind, entry.size_bytes
        );
        println!("  SHA-256 : {}", entry.sha256);
        println!("  Fichier : {}", app.vault().root().join(&entry.stored_path).display());
        println!("  Ouvrir : {}", entry.open_command);
        if entry.sessions.is_empty() {
            println!("  Séances : aucune (document non lié)");
        } else {
            println!("  Séances :");
            for session in &entry.sessions {
                println!(
                    "    {} · {} · {} ({})",
                    session.title,
                    session.session_date,
                    session.status,
                    short_ref_from_str(&session.id).unwrap_or_else(|| session.id.clone())
                );
            }
        }
    }
}

fn print_ingest_next_actions(app: &NemoApp, material: &nemo_domain::Material) {
    let reference = material.id.short_ref();
    print!("{}", pretty::heading("Étape suivante"));
    match material.media_kind {
        MediaKind::Pdf => {
            println!("Extraire ce PDF : nemo extract {reference}");
        }
        MediaKind::Audio => {
            println!("Transcrire cet audio : nemo transcribe {reference}");
        }
        _ => {
            println!("Indexé comme ressource : nemo doc show {reference}");
        }
    }

    if let Ok(context) = app.current_context() {
        if let Some(session_id) = context.session_id {
            let session_reference = session_id.short_ref();
            if let Ok(materials) = app.list_materials(None, Some(&session_id.to_string())) {
                let remaining = materials
                    .iter()
                    .filter(|candidate| candidate.id != material.id)
                    .filter(|candidate| match material.media_kind {
                        MediaKind::Audio => candidate.media_kind == MediaKind::Audio,
                        MediaKind::Pdf => candidate.media_kind == MediaKind::Pdf,
                        _ => false,
                    })
                    .collect::<Vec<_>>();
                if !remaining.is_empty() {
                    println!("Autres ressources de la séance {session_reference} :");
                    for candidate in remaining.iter().take(5) {
                        let action = match material.media_kind {
                            MediaKind::Audio => "nemo transcribe",
                            MediaKind::Pdf => "nemo extract",
                            _ => "nemo doc show",
                        };
                        println!("  {} {}", action, candidate.id.short_ref());
                    }
                }
            }
            println!("Préparer le contexte de digest : nemo digest prepare {session_reference}");
        }
    }
}

fn validate_open_target(path: &Path) -> Result<PathBuf> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("lecture de la cible à ouvrir {}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!(
            "la cible doit être un fichier régulier et non un lien symbolique : {}",
            path.display()
        );
    }
    fs::canonicalize(path)
        .with_context(|| format!("résolution de la cible à ouvrir {}", path.display()))
}

fn open_in_system_app(path: &Path) -> Result<PathBuf> {
    let path = validate_open_target(path)?;
    #[cfg(target_os = "linux")]
    {
        let status = ProcessCommand::new("xdg-open")
            .arg(&path)
            .status()
            .context("impossible de lancer xdg-open")?;
        if !status.success() {
            bail!("l'application système a refusé l'ouverture de {}", path.display());
        }
    }
    #[cfg(target_os = "macos")]
    {
        let status =
            ProcessCommand::new("open").arg(&path).status().context("impossible de lancer open")?;
        if !status.success() {
            bail!("l'application système a refusé l'ouverture de {}", path.display());
        }
    }
    #[cfg(target_os = "windows")]
    {
        let status = ProcessCommand::new("explorer.exe")
            .arg(&path)
            .status()
            .context("impossible de lancer l'explorateur de fichiers")?;
        if !status.success() {
            bail!("l'application système a refusé l'ouverture de {}", path.display());
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    bail!("l'ouverture par application système n'est pas prise en charge sur cette plateforme");
    Ok(path)
}

fn add_short_references(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Array(items) => {
            for item in items {
                add_short_references(item);
            }
        }
        serde_json::Value::Object(fields) => {
            if let Some(serde_json::Value::String(id)) = fields.get("id") {
                if let Some(reference) = short_ref_from_str(id) {
                    fields.insert("ref".to_owned(), serde_json::Value::String(reference));
                }
            }
            for child in fields.values_mut() {
                add_short_references(child);
            }
        }
        _ => {}
    }
}

fn print_digest_run_diff(diff: &nemo_app::DigestRunDiffOutcome) {
    print!("{}", pretty::heading(&format!("Comparaison des digests — {}", diff.session_title)));
    print!(
        "{}",
        pretty::label_value(
            "Base",
            &format!(
                "{} · {} · {} · {} / {}",
                diff.previous_run.run_reference,
                diff.previous_run.created_at,
                diff.previous_run.provider_profile_id,
                diff.previous_run.provider_kind,
                diff.previous_run.model,
            ),
        )
    );
    print!(
        "{}",
        pretty::label_value(
            "Cible",
            &format!(
                "{} · {} · {} · {} / {}",
                diff.current_run.run_reference,
                diff.current_run.created_at,
                diff.current_run.provider_profile_id,
                diff.current_run.provider_kind,
                diff.current_run.model,
            ),
        )
    );
    print!(
        "{}",
        pretty::label_value(
            "Éléments",
            &format!(
                "+{} ajoutés · -{} supprimés · ~{} modifiés · ={} inchangés",
                diff.added_items.len(),
                diff.removed_items.len(),
                diff.changed_items.len(),
                diff.unchanged_items,
            ),
        )
    );
    for item in &diff.added_items {
        println!();
        print!("{}", pretty::heading(&format!("Ajout · {:?} · {}", item.kind, item.id)));
        println!("{}", item.content);
    }
    for item in &diff.removed_items {
        println!();
        print!("{}", pretty::heading(&format!("Suppression · {:?} · {}", item.kind, item.id)));
        println!("{}", item.content);
    }
    for item in &diff.changed_items {
        println!();
        print!("{}", pretty::heading(&format!("Modification · {}", item.item_id)));
        print!("{}", pretty::label_value("Champs modifiés", &item.changed_fields.join(", ")));
        if item.before.content != item.after.content {
            print!("{}", pretty::label_value("Avant", &item.before.content));
            print!("{}", pretty::label_value("Après", &item.after.content));
        }
    }

    let coverage = &diff.source_coverage;
    let before_percent = coverage
        .before
        .coverage_percent
        .map(|value| format!("{value}%"))
        .unwrap_or_else(|| "n/a".to_owned());
    let after_percent = coverage
        .after
        .coverage_percent
        .map(|value| format!("{value}%"))
        .unwrap_or_else(|| "n/a".to_owned());
    println!();
    print!("{}", pretty::heading("Couverture des sources"));
    print!(
        "{}",
        pretty::label_value(
            "Base",
            &format!(
                "{}/{} sources citées ({before_percent}) · {} preuves",
                coverage.before.cited_source_ids.len(),
                coverage.before.available_source_ids.len(),
                coverage.before.evidence_reference_count,
            ),
        )
    );
    print!(
        "{}",
        pretty::label_value(
            "Cible",
            &format!(
                "{}/{} sources citées ({after_percent}) · {} preuves",
                coverage.after.cited_source_ids.len(),
                coverage.after.available_source_ids.len(),
                coverage.after.evidence_reference_count,
            ),
        )
    );
    if !coverage.newly_cited_source_ids.is_empty() {
        print!(
            "{}",
            pretty::label_value(
                "Nouvelles sources citées",
                &coverage.newly_cited_source_ids.join(", ")
            )
        );
    }
    if !coverage.no_longer_cited_source_ids.is_empty() {
        print!(
            "{}",
            pretty::label_value(
                "Sources qui ne sont plus citées",
                &coverage.no_longer_cited_source_ids.join(", ")
            )
        );
    }
    if !coverage.before.uncited_source_ids.is_empty() {
        print!(
            "{}",
            pretty::label_value(
                "Non citées dans la base",
                &coverage.before.uncited_source_ids.join(", ")
            )
        );
    }
    if !coverage.after.uncited_source_ids.is_empty() {
        print!(
            "{}",
            pretty::label_value(
                "Non citées dans la cible",
                &coverage.after.uncited_source_ids.join(", ")
            )
        );
    }
}

const MAX_PROVIDER_CONFIG_BYTES: u64 = 1024 * 1024;

fn user_config_directory() -> Result<PathBuf> {
    let directories = directories::ProjectDirs::from("org", "Nemo", "Nemo")
        .context("impossible de déterminer le répertoire de configuration utilisateur")?;
    Ok(directories.config_dir().to_path_buf())
}

fn provider_config_path() -> Result<PathBuf> {
    Ok(user_config_directory()?.join("providers.toml"))
}

fn defaults_config_path() -> Result<PathBuf> {
    Ok(user_config_directory()?.join("defaults.toml"))
}

fn load_defaults(path: &Path) -> Result<DefaultsRegistry> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(DefaultsRegistry::default());
        }
        Err(error) => return Err(error).with_context(|| format!("lecture de {}", path.display())),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!(
            "les defaults doivent être un fichier régulier, pas un lien symbolique : {}",
            path.display()
        );
    }
    if metadata.len() > MAX_PROVIDER_CONFIG_BYTES {
        bail!("le fichier defaults dépasse {MAX_PROVIDER_CONFIG_BYTES} octets");
    }
    let raw = fs::read_to_string(path)
        .with_context(|| format!("lecture UTF-8 des defaults {}", path.display()))?;
    let defaults: DefaultsRegistry =
        toml::from_str(&raw).with_context(|| format!("analyse des defaults {}", path.display()))?;
    defaults.validate().context("validation des defaults")?;
    Ok(defaults)
}

fn effective_default_value(defaults: &DefaultsRegistry, key: &str) -> Result<String> {
    if let Some(value) = defaults.values.get(key) {
        return Ok(value.clone());
    }
    nemo_config::defaults()
        .user_defaults
        .get(key)
        .cloned()
        .with_context(|| format!("aucune valeur par défaut Nemo livrée pour `{key}`"))
}

fn resolve_digest_detail_level(
    explicit: Option<&str>,
    defaults: &DefaultsRegistry,
) -> Result<DigestDetailLevel> {
    let value = match explicit {
        Some(value) => value.to_owned(),
        None => effective_default_value(defaults, "digest.detail_level")?,
    };
    DigestDetailLevel::parse(&value)
        .with_context(|| format!("niveau de détail digest invalide : `{value}`"))
}

fn resolve_quiz_settings(args: &QuizArgs, defaults: &DefaultsRegistry) -> Result<(usize, u32)> {
    let count = match args.count {
        Some(count) => count,
        None => effective_default_value(defaults, "quiz.count")?
            .parse::<usize>()
            .context("quiz.count invalide")?,
    };
    let repeat_after_days = match args.repeat_after_days {
        Some(days) => days,
        None => effective_default_value(defaults, "quiz.repeat_after_days")?
            .parse::<u32>()
            .context("quiz.repeat_after_days invalide")?,
    };
    Ok((count, repeat_after_days))
}

fn save_defaults(path: &Path, defaults: &DefaultsRegistry) -> Result<()> {
    defaults.validate().context("validation des defaults")?;
    let parent = path.parent().context("répertoire parent des defaults absent")?;
    fs::create_dir_all(parent)
        .with_context(|| format!("création du répertoire de configuration {}", parent.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).with_context(|| {
            format!("protection du répertoire de configuration {}", parent.display())
        })?;
    }
    if let Ok(metadata) = fs::symlink_metadata(path) {
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            bail!(
                "refus d'écraser des defaults non réguliers ou un lien symbolique : {}",
                path.display()
            );
        }
    }
    let serialized = toml::to_string_pretty(defaults).context("sérialisation des defaults")?;
    if serialized.len() as u64 > MAX_PROVIDER_CONFIG_BYTES {
        bail!("le fichier defaults dépasse {MAX_PROVIDER_CONFIG_BYTES} octets");
    }
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let temporary = parent.join(format!(".defaults-{}-{nonce}.partial", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| -> Result<()> {
        let mut file = options.open(&temporary).with_context(|| {
            format!("création des defaults temporaires {}", temporary.display())
        })?;
        file.write_all(serialized.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, path)
            .with_context(|| format!("publication des defaults {}", path.display()))?;
        if let Ok(directory) = fs::File::open(parent) {
            let _ = directory.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _remove_temporary = fs::remove_file(&temporary);
    }
    result
}

fn apply_digest_profile_defaults(
    profile: &mut ProviderProfile,
    explicit_model: Option<&str>,
    defaults: &DefaultsRegistry,
) -> Result<()> {
    // Le modèle et ses capacités forment une seule identité de profil. Un
    // override de modèle sans capacités déclarées dans ce même profil ferait
    // calculer les budgets sur le mauvais modèle : on le refuse donc explicitement.
    if let Some(model) = explicit_model {
        if model != profile.model {
            bail!(
                "le modèle `{model}` diffère du modèle `{}` enregistré dans le profil `{}` ; crée ou mets à jour un profil provider dédié avec ses propres capacités et ratios, puis sélectionne-le avec `--provider`",
                profile.model,
                profile.id,
            );
        }
    }
    if let Some(model) = defaults.values.get("digest.model") {
        if model != &profile.model {
            bail!(
                "digest.model est obsolète : le modèle doit être défini dans le profil provider `{}` avec ses propres capacités ; supprime ce default avec `nemo config defaults reset digest.model`",
                profile.id,
            );
        }
    }
    apply_digest_non_model_defaults(profile, defaults)
}

/// Applique les defaults transversaux à chaque route de fallback, sans jamais
/// remplacer le modèle propre à cette route par le modèle du profil principal.
fn apply_digest_non_model_defaults(
    profile: &mut ProviderProfile,
    defaults: &DefaultsRegistry,
) -> Result<()> {
    if let Some(value) = defaults.values.get("digest.temperature") {
        profile.temperature =
            value.parse::<f32>().context("digest.temperature invalide dans les defaults")?;
    }
    if let Some(value) = defaults.values.get("digest.timeout_seconds") {
        profile.timeout_seconds =
            value.parse::<u64>().context("digest.timeout_seconds invalide dans les defaults")?;
    }
    profile.validate().context("profil fournisseur invalide après application des defaults")?;
    Ok(())
}

fn validate_default_value(key: &str, value: &str, registry: &ProviderRegistry) -> Result<()> {
    match key {
        "vault.path" => {
            let path = Path::new(value);
            if !path.is_absolute() {
                bail!("vault.path doit être un chemin absolu");
            }
        }
        "digest.provider" => {
            if registry.get(value).is_none() {
                bail!(
                    "profil fournisseur `{value}` introuvable ; consulte `nemo config providers list`"
                );
            }
        }
        "digest.model" => {
            bail!(
                "digest.model est obsolète : renseigne le modèle directement dans `nemo config providers add` ; chaque modèle doit partager son profil avec ses propres capacités et ratios"
            );
        }
        "transcription.model" => {
            if value.trim().is_empty() || value.chars().any(char::is_control) {
                bail!("la référence de modèle est invalide");
            }
        }
        "digest.temperature" => {
            let temperature =
                value.parse::<f32>().context("digest.temperature doit être un nombre")?;
            if !temperature.is_finite() || !(0.0..=2.0).contains(&temperature) {
                bail!("digest.temperature doit être comprise entre 0 et 2");
            }
        }
        "digest.max_output_tokens" => {
            bail!(
                "digest.max_output_tokens est obsolète : configure les capacités et ratios avec `nemo config providers set-model-limits` et `set-digest-ratios`"
            );
        }
        "digest.timeout_seconds" => {
            let seconds =
                value.parse::<u64>().context("digest.timeout_seconds doit être un entier")?;
            if !(1..=600).contains(&seconds) {
                bail!("digest.timeout_seconds doit être compris entre 1 et 600");
            }
        }
        "transcription.language" => {
            let normalized = value.trim();
            if normalized != "auto"
                && (normalized.len() < 2
                    || normalized.len() > 16
                    || !normalized.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'))
            {
                bail!("langue invalide ; utilise auto, fr, en, pt ou un code de langue court");
            }
        }
        "transcription.threads" => {
            let threads =
                value.parse::<usize>().context("transcription.threads doit être un entier")?;
            if !(1..=64).contains(&threads) {
                bail!("transcription.threads doit être compris entre 1 et 64");
            }
        }
        "extract.ocr" => {
            if !matches!(value, "true" | "false") {
                bail!("extract.ocr doit valoir true ou false");
            }
        }
        "extract.ocr_languages" => {
            validate_ocr_languages(value)?;
        }
        _ => bail!("clé de default non prise en charge : {key}"),
    }
    Ok(())
}

fn validate_ocr_languages(value: &str) -> Result<&'static str> {
    match value {
        "fra" => Ok("fra"),
        "eng" => Ok("eng"),
        "fra+eng" => Ok("fra+eng"),
        _ => bail!("langues OCR autorisées : fra, eng, fra+eng"),
    }
}

fn resolve_boolean_option(
    explicit_yes: bool,
    explicit_no: bool,
    configured: Option<&str>,
    fallback: bool,
) -> Result<bool> {
    if explicit_yes && explicit_no {
        bail!("--ocr et --no-ocr sont mutuellement exclusifs");
    }
    if explicit_yes {
        return Ok(true);
    }
    if explicit_no {
        return Ok(false);
    }
    match configured {
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(_) => bail!("valeur boolean invalide dans les defaults"),
        None => Ok(fallback),
    }
}

fn run_defaults_config(command: DefaultsCommand, json: bool) -> Result<()> {
    let defaults_path = defaults_config_path()?;
    let providers_path = provider_config_path()?;
    let registry = load_provider_registry(&providers_path)?;
    let mut defaults = load_defaults(&defaults_path)?;
    match command {
        DefaultsCommand::Show => {
            let digest_detail_level = effective_default_value(&defaults, "digest.detail_level")?;
            let question_generation_max_questions =
                effective_default_value(&defaults, "question_generation.max_questions")?;
            let quiz_count = effective_default_value(&defaults, "quiz.count")?;
            let quiz_repeat_after_days =
                effective_default_value(&defaults, "quiz.repeat_after_days")?;
            let available =
                registry.providers.iter().map(|profile| profile.id.clone()).collect::<Vec<_>>();
            let effective_provider = if available.is_empty() {
                serde_json::json!({"value": null, "source": "none", "detail": "aucun fournisseur configuré"})
            } else {
                match defaults.resolve(
                    "digest.provider",
                    None,
                    registry.default_provider.as_deref(),
                    &available,
                ) {
                    Ok(resolved) => {
                        serde_json::json!({"value": resolved.value, "source": resolved.source})
                    }
                    Err(error) => {
                        serde_json::json!({"value": null, "source": "ambiguous_or_missing", "detail": error.to_string()})
                    }
                }
            };
            let result = serde_json::json!({
                "config_file": defaults_path.display().to_string(),
                "configured": defaults.values.clone(),
                "effective": {
                    "vault.path": defaults.values.get("vault.path").cloned().unwrap_or_else(|| "non configuré".to_owned()),
                    "digest.provider": effective_provider.clone(),
                    "digest.model": "obsolète (ignoré) — modèle stocké dans le profil fournisseur",
                    "digest.detail_level": digest_detail_level,
                    "digest.temperature": defaults.values.get("digest.temperature").cloned().unwrap_or_else(|| effective_provider.get("value").and_then(serde_json::Value::as_str).and_then(|id| registry.get(id)).map(|profile| profile.temperature.to_string()).unwrap_or_else(|| format!("{} (profil)", nemo_config::defaults().llm.generation.temperature))),
                    "digest.max_output_tokens": "obsolète (ignoré) — budgets calculés depuis le profil fournisseur",
                    "digest.timeout_seconds": defaults.values.get("digest.timeout_seconds").cloned().unwrap_or_else(|| effective_provider.get("value").and_then(serde_json::Value::as_str).and_then(|id| registry.get(id)).map(|profile| profile.timeout_seconds.to_string()).unwrap_or_else(|| format!("{} (profil)", nemo_config::defaults().llm.generation.timeout_seconds))),
                    "question_generation.max_questions": question_generation_max_questions,
                    "quiz.count": quiz_count,
                    "quiz.repeat_after_days": quiz_repeat_after_days,
                    "transcription.model": defaults.values.get("transcription.model").cloned().or_else(|| std::env::var("NEMO_WHISPER_MODEL").ok()).unwrap_or_else(|| "non configuré".to_owned()),
                    "transcription.language": defaults.values.get("transcription.language").cloned().unwrap_or_else(|| nemo_config::defaults().transcription.language.clone()),
                    "transcription.threads": defaults.values.get("transcription.threads").cloned().unwrap_or_else(|| nemo_config::defaults().transcription.threads.to_string()),
                    "extract.ocr": defaults.values.get("extract.ocr").cloned().unwrap_or_else(|| nemo_config::defaults().document_extraction.ocr.to_string()),
                    "extract.ocr_languages": defaults.values.get("extract.ocr_languages").cloned().unwrap_or_else(|| nemo_config::defaults().document_extraction.ocr_languages.clone()),
                },
            });
            if json {
                emit(true, &result)?;
            } else {
                println!("Defaults configurés (distincts du contexte courant)");
                if defaults.values.is_empty() {
                    println!("  Aucun default explicite configuré.");
                } else {
                    for (key, value) in &defaults.values {
                        println!("  {key} = {value}");
                    }
                }
                match effective_provider.get("value").and_then(serde_json::Value::as_str) {
                    Some(value) => println!(
                        "Fournisseur digest effectif : {value} ({})",
                        effective_provider["source"].as_str().unwrap_or("unknown")
                    ),
                    None => println!(
                        "Fournisseur digest effectif : non résolu — {}",
                        effective_provider["detail"].as_str().unwrap_or("configure un default")
                    ),
                }
                println!(
                    "Vault effectif : {}",
                    result["effective"]["vault.path"].as_str().unwrap_or("non configuré")
                );
                println!(
                    "Digest : modèle {} · température {} · budgets issus du profil provider · timeout {} s",
                    result["effective"]["digest.model"].as_str().unwrap_or("—"),
                    result["effective"]["digest.temperature"].as_str().unwrap_or("—"),
                    result["effective"]["digest.timeout_seconds"].as_str().unwrap_or("—")
                );
                println!(
                    "Digest : détail {}",
                    result["effective"]["digest.detail_level"].as_str().unwrap_or(nemo_config::defaults().user_defaults.get("digest.detail_level").map(String::as_str).unwrap_or(""))
                );
                println!(
                    "Enrichissement : au plus {} questions candidates par génération",
                    result["effective"]["question_generation.max_questions"]
                        .as_str()
                        .unwrap_or(nemo_config::defaults().user_defaults.get("question_generation.max_questions").map(String::as_str).unwrap_or(""))
                );
                println!(
                    "Quiz : {} questions · répétition après {} jour(s)",
                    result["effective"]["quiz.count"].as_str().unwrap_or(nemo_config::defaults().user_defaults.get("quiz.count").map(String::as_str).unwrap_or("")),
                    result["effective"]["quiz.repeat_after_days"].as_str().unwrap_or(nemo_config::defaults().user_defaults.get("quiz.repeat_after_days").map(String::as_str).unwrap_or(""))
                );
                println!(
                    "Transcription : modèle {} · {} threads · langue {}",
                    result["effective"]["transcription.model"].as_str().unwrap_or("—"),
                    result["effective"]["transcription.threads"].as_str().unwrap_or("—"),
                    result["effective"]["transcription.language"].as_str().unwrap_or(nemo_config::defaults().transcription.language.as_str())
                );
                println!(
                    "OCR : {} · langues : {}",
                    result["effective"]["extract.ocr"].as_str().unwrap_or("—"),
                    result["effective"]["extract.ocr_languages"].as_str().unwrap_or(nemo_config::defaults().document_extraction.ocr_languages.as_str())
                );
            }
        }
        DefaultsCommand::Set { key, value } => {
            validate_default_value(&key, &value, &registry)?;
            defaults.set(&key, &value)?;
            save_defaults(&defaults_path, &defaults)?;
            emit(
                json,
                &serde_json::json!({"status":"saved", "key":key, "value":value, "config":defaults_path.display().to_string()}),
            )?;
        }
        DefaultsCommand::Reset { key } => {
            let reset_provider = key.as_deref().is_none_or(|value| value == "digest.provider");
            defaults.reset(key.as_deref())?;
            if reset_provider {
                let mut registry = registry;
                registry.clear_default();
                save_provider_registry(&providers_path, &registry)?;
            }
            save_defaults(&defaults_path, &defaults)?;
            emit(
                json,
                &serde_json::json!({"status":"reset", "key":key, "remaining":defaults.values}),
            )?;
        }
    }
    Ok(())
}

fn load_provider_registry(path: &Path) -> Result<ProviderRegistry> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(ProviderRegistry::default());
        }
        Err(error) => return Err(error).with_context(|| format!("lecture de {}", path.display())),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!(
            "le registre fournisseur doit être un fichier régulier, pas un lien symbolique : {}",
            path.display()
        );
    }
    if metadata.len() > MAX_PROVIDER_CONFIG_BYTES {
        bail!("le registre fournisseur dépasse {MAX_PROVIDER_CONFIG_BYTES} octets");
    }
    let raw = fs::read_to_string(path)
        .with_context(|| format!("lecture UTF-8 du registre fournisseur {}", path.display()))?;
    let mut registry: ProviderRegistry = toml::from_str(&raw)
        .with_context(|| format!("analyse du registre fournisseur {}", path.display()))?;
    let config_directory =
        fs::canonicalize(path.parent().context("répertoire du registre fournisseur absent")?)
            .with_context(|| format!("résolution du répertoire de {}", path.display()))?;
    for profile in &mut registry.providers {
        if let Some(tokenizer_file) = profile.model_contract.tokenizer.tokenizer_file.as_mut() {
            let tokenizer_path = Path::new(tokenizer_file);
            if tokenizer_path.is_relative() {
                *tokenizer_file =
                    config_directory.join(tokenizer_path).to_string_lossy().into_owned();
            }
        }
    }
    registry.validate().context("validation du registre fournisseur")?;
    Ok(registry)
}

fn save_provider_registry(path: &Path, registry: &ProviderRegistry) -> Result<()> {
    registry.validate().context("validation du registre fournisseur")?;
    let parent = path.parent().context("répertoire parent du registre absent")?;
    fs::create_dir_all(parent)
        .with_context(|| format!("création du répertoire de configuration {}", parent.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).with_context(|| {
            format!("protection du répertoire de configuration {}", parent.display())
        })?;
    }
    if let Ok(metadata) = fs::symlink_metadata(path) {
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            bail!(
                "refus d'écraser un registre non régulier ou un lien symbolique : {}",
                path.display()
            );
        }
    }
    let config_directory = fs::canonicalize(parent)
        .with_context(|| format!("résolution du répertoire {}", parent.display()))?;
    let mut serializable_registry = registry.clone();
    for profile in &mut serializable_registry.providers {
        if let Some(tokenizer_file) = profile.model_contract.tokenizer.tokenizer_file.as_mut() {
            let tokenizer_path = Path::new(tokenizer_file);
            if tokenizer_path.is_absolute() {
                if let Ok(relative_path) = tokenizer_path.strip_prefix(&config_directory) {
                    *tokenizer_file = relative_path.to_string_lossy().into_owned();
                }
            }
        }
    }
    let serialized = toml::to_string_pretty(&serializable_registry)
        .context("sérialisation du registre fournisseur")?;
    if serialized.len() as u64 > MAX_PROVIDER_CONFIG_BYTES {
        bail!("le registre fournisseur dépasse {MAX_PROVIDER_CONFIG_BYTES} octets");
    }
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let temporary = parent.join(format!(".providers-{}-{nonce}.partial", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| -> Result<()> {
        let mut file = options
            .open(&temporary)
            .with_context(|| format!("création du registre temporaire {}", temporary.display()))?;
        file.write_all(serialized.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, path)
            .with_context(|| format!("publication du registre {}", path.display()))?;
        if let Ok(directory) = fs::File::open(parent) {
            let _ = directory.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn format_provider_tokens(tokens: Option<u64>, fallback: &str) -> String {
    let Some(tokens) = tokens else {
        return fallback.to_owned();
    };
    let digits = tokens.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().rev().enumerate() {
        if index > 0 && index % 3 == 0 {
            grouped.push(' ');
        }
        grouped.push(digit);
    }
    grouped.chars().rev().collect()
}

fn format_provider_token_pair(input: Option<u32>, output: Option<u32>) -> String {
    format!(
        "{} / {}",
        format_provider_tokens(input.map(u64::from), "—"),
        format_provider_tokens(output.map(u64::from), "—")
    )
}

fn render_provider_summary_tables(
    profiles: &[ProviderProfile],
    default_provider: Option<&str>,
) -> String {
    let capacity_rows = profiles
        .iter()
        .map(|profile| {
            vec![
                profile.id.clone(),
                if default_provider.is_some_and(|id| id.eq_ignore_ascii_case(&profile.id)) {
                    "Oui".to_owned()
                } else {
                    "—".to_owned()
                },
                profile.kind.as_str().to_owned(),
                profile.model.clone(),
                format_provider_tokens(profile.max_context_tokens.map(u64::from), "non déclaré"),
                format_provider_tokens(
                    profile.max_input_tokens.map(u64::from),
                    if profile.max_context_tokens.is_some() {
                        "comme contexte"
                    } else {
                        "non déclaré"
                    },
                ),
                format_provider_tokens(
                    profile.max_supported_output_tokens.map(u64::from),
                    "non déclaré",
                ),
            ]
        })
        .collect::<Vec<_>>();
    let safety_rows = profiles
        .iter()
        .map(|profile| {
            let usable = BudgetEngine::usable(profile);
            vec![
                profile.id.clone(),
                format!("{:?}", profile.model_contract.context_accounting),
                format!(
                    "{} % / {} %",
                    profile.model_contract.context_utilization_percent,
                    profile.model_contract.output_utilization_percent
                ),
                match &usable {
                    Ok(budgets) => format_provider_token_pair(
                        Some(budgets.safe_input_tokens),
                        Some(budgets.safe_output_tokens),
                    ),
                    Err(error) => format!("Erreur: {error}"),
                },
                format!(
                    "{} / {}",
                    format_provider_tokens(
                        Some(u64::from(profile.model_contract.context_safety_reserve_tokens)),
                        "0"
                    ),
                    format_provider_tokens(
                        Some(u64::from(profile.model_contract.output_safety_reserve_tokens)),
                        "0"
                    )
                ),
                format!("{} %", profile.model_contract.max_estimation_error_percent),
            ]
        })
        .collect::<Vec<_>>();
    let digest_rows = profiles
        .iter()
        .map(|profile| {
            let budgets = profile.digest_token_budgets();
            vec![
                profile.id.clone(),
                match &budgets {
                    Ok(budgets) => format_provider_token_pair(
                        Some(budgets.single_shot_input_tokens),
                        Some(budgets.single_shot_output_tokens),
                    ),
                    Err(error) => format!("Erreur: {error}"),
                },
                match &budgets {
                    Ok(budgets) => format_provider_token_pair(
                        Some(budgets.map_input_tokens),
                        Some(budgets.map_output_tokens),
                    ),
                    Err(error) => format!("Erreur: {error}"),
                },
                match &budgets {
                    Ok(budgets) => format_provider_token_pair(
                        Some(budgets.reduce_input_tokens),
                        Some(budgets.reduce_output_tokens),
                    ),
                    Err(_) => "—".to_owned(),
                },
                match &budgets {
                    Ok(budgets) => {
                        format_provider_tokens(Some(u64::from(budgets.map_output_retry_cap)), "—")
                    }
                    Err(_) => "—".to_owned(),
                },
                match &budgets {
                    Ok(budgets) => {
                        if budgets.reduce_max_children == u32::MAX {
                            "illimité".to_owned()
                        } else {
                            budgets.reduce_max_children.to_string()
                        }
                    }
                    Err(_) => "—".to_owned(),
                },
            ]
        })
        .collect::<Vec<_>>();
    let tokenizer_rows = profiles
        .iter()
        .map(|profile| {
            let tokenizer = &profile.model_contract.tokenizer;
            vec![
                profile.id.clone(),
                format!(
                    "{:?} / {:?} ±{} %",
                    tokenizer.backend, tokenizer.counting_scope, tokenizer.uncertainty_percent
                ),
                format!(
                    "{} / {}",
                    tokenizer.encoding.as_deref().unwrap_or("—"),
                    tokenizer.revision.as_deref().unwrap_or("—")
                ),
                tokenizer.sha256.as_deref().unwrap_or("—").to_owned(),
                if tokenizer.allow_estimator_fallback {
                    "Oui".to_owned()
                } else {
                    "Non".to_owned()
                },
                format!(
                    "{} fixe + {} / message + {} / outil",
                    format_provider_tokens(
                        Some(u64::from(
                            profile.model_contract.request_accounting.fixed_overhead_tokens,
                        )),
                        "0",
                    ),
                    format_provider_tokens(
                        Some(u64::from(
                            profile.model_contract.request_accounting.per_message_overhead_tokens,
                        )),
                        "0"
                    ),
                    format_provider_tokens(
                        Some(u64::from(
                            profile.model_contract.request_accounting.per_tool_overhead_tokens,
                        )),
                        "0"
                    )
                ),
            ]
        })
        .collect::<Vec<_>>();
    let endpoint_rows = profiles
        .iter()
        .map(|profile| {
            vec![
                profile.id.clone(),
                profile.effective_base_url().to_owned(),
                profile.credential_env.as_deref().map_or_else(
                    || "Trousseau système".to_owned(),
                    |variable| format!("Trousseau système, puis {variable}"),
                ),
            ]
        })
        .collect::<Vec<_>>();
    let runtime_rows = profiles
        .iter()
        .map(|profile| {
            vec![
                profile.id.clone(),
                profile
                    .runtime
                    .max_requests_per_minute
                    .map_or_else(|| "non configuré".to_owned(), |value| value.to_string()),
                profile.runtime.max_tokens_per_minute.map_or_else(
                    || "non configuré".to_owned(),
                    |value| format_provider_tokens(Some(value), "non configuré"),
                ),
                profile.runtime.max_concurrent_requests.to_string(),
                format!(
                    "{}–{} s",
                    profile.runtime.cooldown_base_seconds, profile.runtime.cooldown_max_seconds
                ),
                if profile.fallback_profiles.is_empty() {
                    "—".to_owned()
                } else {
                    profile.fallback_profiles.join(" → ")
                },
            ]
        })
        .collect::<Vec<_>>();

    let mut output = String::new();
    output.push_str(&pretty::heading("Capacités des profils"));
    output.push_str(&pretty::render_table(
        &["Profil", "Défaut", "Fournisseur", "Modèle", "Contexte", "Entrée max", "Sortie max"],
        &capacity_rows,
        &[],
    ));
    output.push_str(&pretty::heading("Budgets sûrs et utilisation"));
    output.push_str(&pretty::render_table(
        &[
            "Profil",
            "Comptabilisation",
            "Util. contexte / sortie",
            "Entrée / sortie sûres",
            "Réserves entrée / sortie",
            "Incertitude max",
        ],
        &safety_rows,
        &[],
    ));
    output.push_str(&pretty::heading("Budgets Digest calculés (entrée / sortie)"));
    output.push_str(&pretty::render_table(
        &["Profil", "One-Shot", "Map", "Reduce", "Retry sortie Map", "Fan-in Reduce"],
        &digest_rows,
        &[],
    ));
    output.push_str(&pretty::heading("Tokenizer et comptabilisation de requête"));
    output.push_str(&pretty::render_table(
        &[
            "Profil",
            "Backend / portée / incertitude",
            "Encodage / révision",
            "SHA-256 vocabulaire",
            "Fallback estimateur",
            "Overhead requête",
        ],
        &tokenizer_rows,
        &[],
    ));
    output.push_str(&pretty::heading("Endpoint et identifiants"));
    output.push_str(&pretty::render_wrapped_table(
        &["Profil", "Endpoint", "Source d'identifiant"],
        &endpoint_rows,
        &[],
    ));
    output.push_str(&pretty::heading("Quotas runtime et reprises"));
    output.push_str(&pretty::render_table(
        &["Profil", "RPM local", "TPM local", "Concurrence", "Cooldown local", "Fallbacks"],
        &runtime_rows,
        &[],
    ));
    output
}

fn run_provider_config(command: ProviderConfigCommand, json: bool) -> Result<()> {
    let path = provider_config_path()?;
    let defaults_path = defaults_config_path()?;
    let mut registry = load_provider_registry(&path)?;
    let mut defaults = load_defaults(&defaults_path)?;
    match command {
        ProviderConfigCommand::Inspect { provider } => {
            let profile = registry
                .providers
                .iter()
                .find(|profile| profile.id.eq_ignore_ascii_case(&provider))
                .ok_or_else(|| anyhow::anyhow!("profil fournisseur `{provider}` introuvable"))?;
            profile.validate().context("contrat fournisseur invalide")?;
            let budgets = BudgetEngine::usable(profile).map_err(|error| anyhow::anyhow!(error))?;
            let report = serde_json::json!({
                "provider_profile": profile,
                "usable_budgets": budgets,
                "model_contract": profile.model_contract,
            });
            if json {
                emit(true, &report)?;
            } else {
                print!(
                    "{}",
                    render_provider_summary_tables(
                        std::slice::from_ref(profile),
                        Some(&profile.id)
                    )
                );
                print!("{}", pretty::heading("Configuration détaillée"));
                let details = serde_json::json!({
                    "provider_profile": profile,
                    "usable_budgets": budgets,
                });
                print!("{}", pretty::render_value(&details));
            }
        }
        ProviderConfigCommand::List => {
            if json {
                emit(true, &registry)?;
            } else if registry.providers.is_empty() {
                println!(
                    "Aucun fournisseur configuré. Utilise `nemo config providers add --help`."
                );
            } else {
                let marked_default = defaults
                    .values
                    .get("digest.provider")
                    .or(registry.default_provider.as_ref())
                    .map(String::as_str)
                    .or_else(|| {
                        registry
                            .providers
                            .first()
                            .filter(|_| registry.providers.len() == 1)
                            .map(|profile| profile.id.as_str())
                    });
                print!("{}", render_provider_summary_tables(&registry.providers, marked_default));
            }
        }
        ProviderConfigCommand::Add {
            id,
            kind,
            model,
            base_url,
            api_key_env,
            timeout_seconds,
            max_context_tokens,
            max_supported_output_tokens,
            temperature,
            default,
        } => {
            let kind = ProviderKind::from_str(&kind).context("type de fournisseur invalide")?;
            let existing = registry.get(&id).cloned();
            let configured_endpoint = base_url
                .as_deref()
                .unwrap_or_else(|| kind.default_base_url())
                .trim_end_matches('/');
            let mut profile = ProviderProfile::new(id, kind, model);
            if let Some(existing) = existing {
                // Une mise à jour des champs exposés par `add` ne doit pas effacer
                // les réglages de fallback/retry, qui ont leurs propres commandes.
                // En revanche, les capacités sont invalidées dès que le modèle,
                // le protocole ou l'endpoint change : elles ne sont pas transférables.
                let same_model_target = existing.kind == kind
                    && existing.model == profile.model
                    && existing.effective_base_url() == configured_endpoint;
                profile.retry_policy = existing.retry_policy;
                profile.fallback_profiles = existing.fallback_profiles;
                if same_model_target {
                    profile.max_context_tokens = existing.max_context_tokens;
                    profile.max_input_tokens = existing.max_input_tokens;
                    profile.max_supported_output_tokens = existing.max_supported_output_tokens;
                    profile.model_contract = existing.model_contract;
                }
                profile.digest_budget_ratios = existing.digest_budget_ratios;
                profile.runtime = existing.runtime;
            }
            profile.base_url = base_url;
            profile.credential_env = api_key_env;
            profile.timeout_seconds = timeout_seconds;
            // Les anciennes limites absolues sont ignorées : le Digest calcule
            // ses budgets depuis les capacités et ratios du profil.
            profile.legacy_max_output_tokens = None;
            profile.max_context_tokens = max_context_tokens.or(profile.max_context_tokens);
            profile.max_supported_output_tokens =
                max_supported_output_tokens.or(profile.max_supported_output_tokens);
            profile.temperature = temperature;
            let profile_id = profile.id.clone();
            registry.upsert(profile)?;
            if default {
                registry.set_default(&profile_id)?;
                defaults.set("digest.provider", &profile_id)?;
            }
            save_provider_registry(&path, &registry)?;
            if default {
                save_defaults(&defaults_path, &defaults)?;
            }
            emit(
                json,
                &serde_json::json!({
                    "status": "saved",
                    "config": path.display().to_string(),
                    "registry": registry,
                    "defaults": defaults.values,
                }),
            )?;
        }
        ProviderConfigCommand::Remove { id } => {
            registry.remove(&id)?;
            defaults.remove_value("digest.provider", &id);
            save_provider_registry(&path, &registry)?;
            save_defaults(&defaults_path, &defaults)?;
            emit(
                json,
                &serde_json::json!({"status":"removed", "id":id, "registry":registry, "defaults":defaults.values}),
            )?;
        }
        ProviderConfigCommand::Use { id } => {
            registry.set_default(&id)?;
            defaults.set("digest.provider", &id)?;
            save_provider_registry(&path, &registry)?;
            save_defaults(&defaults_path, &defaults)?;
            emit(
                json,
                &serde_json::json!({"status":"selected", "default_provider":id, "registry":registry, "defaults":defaults.values}),
            )?;
        }
        ProviderConfigCommand::SetFallbacks { id, fallback_profiles } => {
            let profile = registry
                .providers
                .iter_mut()
                .find(|profile| profile.id == id)
                .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
            profile.fallback_profiles = fallback_profiles;
            registry.validate().context("validation de la chaîne fallback")?;
            save_provider_registry(&path, &registry)?;
            emit(
                json,
                &serde_json::json!({
                    "status": "fallbacks_saved",
                    "profile": id,
                    "fallback_profiles": registry.get(&id).map(|profile| profile.fallback_profiles.clone()).unwrap_or_default(),
                    "registry": registry,
                }),
            )?;
        }
        ProviderConfigCommand::SetContextLimit { id, tokens } => {
            let profile = registry
                .providers
                .iter_mut()
                .find(|profile| profile.id == id)
                .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
            profile.max_context_tokens = tokens;
            registry
                .validate()
                .context("validation de la limite de contexte et des chaînes fallback")?;
            save_provider_registry(&path, &registry)?;
            emit(
                json,
                &serde_json::json!({
                    "status": "context_limit_saved",
                    "profile": id,
                    "max_context_tokens": tokens,
                    "registry": registry,
                }),
            )?;
        }
        ProviderConfigCommand::SetModelLimits {
            id,
            max_context_tokens,
            max_input_tokens,
            max_output_capacity_tokens,
            context_accounting,
            context_utilization_percent,
            output_utilization_percent,
            max_estimation_error_percent,
            context_safety_reserve_tokens,
            output_safety_reserve_tokens,
        } => {
            if max_context_tokens.is_none()
                && max_input_tokens.is_none()
                && max_output_capacity_tokens.is_none()
                && context_accounting.is_none()
                && context_utilization_percent.is_none()
                && output_utilization_percent.is_none()
                && max_estimation_error_percent.is_none()
                && context_safety_reserve_tokens.is_none()
                && output_safety_reserve_tokens.is_none()
            {
                bail!("indique au moins une capacité ou politique à modifier");
            }
            let profile = registry
                .providers
                .iter_mut()
                .find(|profile| profile.id == id)
                .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
            if let Some(context) = max_context_tokens {
                profile.max_context_tokens = Some(context);
            }
            if let Some(input) = max_input_tokens {
                profile.max_input_tokens = Some(input);
            }
            if let Some(output) = max_output_capacity_tokens {
                profile.max_supported_output_tokens = Some(output);
            }
            if let Some(accounting) = context_accounting {
                profile.model_contract.context_accounting =
                    ProviderContextAccounting::from_str(&accounting)
                        .context("mode de comptabilisation du contexte invalide")?;
            }
            if let Some(percent) = context_utilization_percent {
                profile.model_contract.context_utilization_percent = percent;
            }
            if let Some(percent) = output_utilization_percent {
                profile.model_contract.output_utilization_percent = percent;
            }
            if let Some(percent) = max_estimation_error_percent {
                profile.model_contract.max_estimation_error_percent = percent;
            }
            if let Some(tokens) = context_safety_reserve_tokens {
                profile.model_contract.context_safety_reserve_tokens = tokens;
            }
            if let Some(tokens) = output_safety_reserve_tokens {
                profile.model_contract.output_safety_reserve_tokens = tokens;
            }
            // Supprime le plafond absolu historique lors de la migration du profil.
            profile.legacy_max_output_tokens = None;
            profile.validate().context("validation des capacités et du contrat du modèle")?;
            registry.validate().context("validation du registre fournisseurs")?;
            save_provider_registry(&path, &registry)?;
            let updated = registry.get(&id).context("profil mis à jour introuvable")?;
            emit(
                json,
                &serde_json::json!({
                    "status": "model_contract_saved",
                    "profile": id,
                    "max_context_tokens": updated.max_context_tokens,
                    "max_input_tokens": updated.max_input_tokens,
                    "max_supported_output_tokens": updated.max_supported_output_tokens,
                    "model_contract": updated.model_contract,
                    "digest_token_budgets": updated.digest_token_budgets().ok(),
                    "registry": registry,
                }),
            )?;
        }
        ProviderConfigCommand::SetTokenizer {
            id,
            backend,
            encoding,
            tokenizer_file,
            revision,
            sha256,
            counting_scope,
            allow_estimator_fallback,
            uncertainty_percent,
        } => {
            if backend.is_none()
                && encoding.is_none()
                && tokenizer_file.is_none()
                && revision.is_none()
                && sha256.is_none()
                && counting_scope.is_none()
                && allow_estimator_fallback.is_none()
                && uncertainty_percent.is_none()
            {
                bail!("indique au moins un paramètre de tokenizer à modifier");
            }
            let profile = registry
                .providers
                .iter_mut()
                .find(|profile| profile.id == id)
                .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
            let tokenizer = &mut profile.model_contract.tokenizer;
            if let Some(value) = backend {
                tokenizer.backend = ProviderTokenizerBackend::from_str(&value)
                    .context("backend tokenizer invalide")?;
            }
            if let Some(value) = encoding {
                tokenizer.encoding = Some(value);
            }
            if let Some(value) = tokenizer_file {
                tokenizer.tokenizer_file = Some(value);
            }
            if let Some(value) = revision {
                tokenizer.revision = Some(value);
            }
            if let Some(value) = sha256 {
                tokenizer.sha256 = Some(value);
            }
            if let Some(value) = counting_scope {
                tokenizer.counting_scope = ProviderTokenCountingScope::from_str(&value)
                    .context("portée de comptage invalide")?;
            }
            if let Some(value) = allow_estimator_fallback {
                tokenizer.allow_estimator_fallback = value;
            }
            if let Some(value) = uncertainty_percent {
                tokenizer.uncertainty_percent = value;
            }
            profile.validate().context("validation de la configuration tokenizer")?;
            registry.validate().context("validation du registre fournisseurs")?;
            save_provider_registry(&path, &registry)?;
            let updated = registry.get(&id).context("profil mis à jour introuvable")?;
            emit(
                json,
                &serde_json::json!({
                    "status": "tokenizer_saved",
                    "profile": id,
                    "tokenizer": updated.model_contract.tokenizer,
                    "registry": registry,
                }),
            )?;
        }
        ProviderConfigCommand::SetRequestAccounting {
            id,
            fixed_overhead_tokens,
            per_message_overhead_tokens,
            per_tool_overhead_tokens,
            multimodal_accounting,
        } => {
            if fixed_overhead_tokens.is_none()
                && per_message_overhead_tokens.is_none()
                && per_tool_overhead_tokens.is_none()
                && multimodal_accounting.is_none()
            {
                bail!("indique au moins un paramètre de comptabilisation à modifier");
            }
            let profile = registry
                .providers
                .iter_mut()
                .find(|profile| profile.id == id)
                .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
            let accounting = &mut profile.model_contract.request_accounting;
            if let Some(value) = fixed_overhead_tokens {
                accounting.fixed_overhead_tokens = value;
            }
            if let Some(value) = per_message_overhead_tokens {
                accounting.per_message_overhead_tokens = value;
            }
            if let Some(value) = per_tool_overhead_tokens {
                accounting.per_tool_overhead_tokens = value;
            }
            if let Some(value) = multimodal_accounting {
                accounting.multimodal_accounting =
                    ProviderMultimodalAccounting::from_str(&value)
                        .context("politique de comptabilisation multimodale invalide")?;
            }
            profile.validate().context("validation de la comptabilisation des requêtes")?;
            registry.validate().context("validation du registre fournisseurs")?;
            save_provider_registry(&path, &registry)?;
            let updated = registry.get(&id).context("profil mis à jour introuvable")?;
            emit(
                json,
                &serde_json::json!({
                    "status": "request_accounting_saved",
                    "profile": id,
                    "request_accounting": updated.model_contract.request_accounting,
                    "registry": registry,
                }),
            )?;
        }
        ProviderConfigCommand::SetDigestRatios {
            id,
            context_overhead_divisor,
            single_shot_input_context_divisor,
            single_shot_output_capacity_divisor,
            single_shot_output_compression_divisor,
            map_input_context_divisor,
            map_overlap_divisor,
            map_output_capacity_divisor,
            reduce_input_context_divisor,
            reduce_output_capacity_divisor,
            reduce_output_group_balance_divisor,
            reduce_fan_in_divisor,
            output_escalation_multiplier,
            tokens_per_byte_numerator,
            tokens_per_byte_denominator,
        } => {
            let changes = [
                context_overhead_divisor,
                single_shot_input_context_divisor,
                single_shot_output_capacity_divisor,
                single_shot_output_compression_divisor,
                map_input_context_divisor,
                map_overlap_divisor,
                map_output_capacity_divisor,
                reduce_input_context_divisor,
                reduce_output_capacity_divisor,
                reduce_output_group_balance_divisor,
                reduce_fan_in_divisor,
                output_escalation_multiplier,
                tokens_per_byte_numerator,
                tokens_per_byte_denominator,
            ];
            if changes.into_iter().all(|value| value.is_none()) {
                bail!("indique au moins un ratio Digest à modifier");
            }
            let profile = registry
                .providers
                .iter_mut()
                .find(|profile| profile.id == id)
                .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
            let ratios = &mut profile.digest_budget_ratios;
            if let Some(value) = context_overhead_divisor {
                ratios.context_overhead_divisor = value;
            }
            if let Some(value) = single_shot_input_context_divisor {
                ratios.single_shot_input_context_divisor = value;
            }
            if let Some(value) = single_shot_output_capacity_divisor {
                ratios.single_shot_output_capacity_divisor = value;
            }
            if let Some(value) = single_shot_output_compression_divisor {
                ratios.single_shot_output_compression_divisor = value;
            }
            if let Some(value) = map_input_context_divisor {
                ratios.map_input_context_divisor = value;
            }
            if let Some(value) = map_overlap_divisor {
                ratios.map_overlap_divisor = value;
            }
            if let Some(value) = map_output_capacity_divisor {
                ratios.map_output_capacity_divisor = value;
            }
            if let Some(value) = reduce_input_context_divisor {
                ratios.reduce_input_context_divisor = value;
            }
            if let Some(value) = reduce_output_capacity_divisor {
                ratios.reduce_output_capacity_divisor = value;
            }
            if let Some(value) = reduce_output_group_balance_divisor {
                ratios.reduce_output_group_balance_divisor = value;
            }
            if let Some(value) = reduce_fan_in_divisor {
                ratios.reduce_fan_in_divisor = value;
            }
            if let Some(value) = output_escalation_multiplier {
                ratios.output_escalation_multiplier = value;
            }
            if let Some(value) = tokens_per_byte_numerator {
                ratios.tokens_per_byte_numerator = value;
            }
            if let Some(value) = tokens_per_byte_denominator {
                ratios.tokens_per_byte_denominator = value;
            }
            ratios.validate().context("validation des ratios Digest")?;
            registry.validate().context("validation du registre fournisseurs")?;
            save_provider_registry(&path, &registry)?;
            let updated = registry.get(&id).context("profil mis à jour introuvable")?;
            emit(
                json,
                &serde_json::json!({
                    "status": "digest_ratios_saved",
                    "profile": id,
                    "digest_budget_ratios": updated.digest_budget_ratios,
                    "digest_token_budgets": updated.digest_token_budgets().ok(),
                    "registry": registry,
                }),
            )?;
        }
        ProviderConfigCommand::SetRuntime {
            id,
            rpm,
            tpm,
            concurrency,
            cooldown_base_seconds,
            cooldown_max_seconds,
            clear_rpm,
            clear_tpm,
        } => {
            if rpm.is_none()
                && tpm.is_none()
                && concurrency.is_none()
                && cooldown_base_seconds.is_none()
                && cooldown_max_seconds.is_none()
                && !clear_rpm
                && !clear_tpm
            {
                bail!("indique au moins une limite runtime à modifier");
            }
            if (clear_rpm && rpm.is_some()) || (clear_tpm && tpm.is_some()) {
                bail!("une limite ne peut pas être définie et effacée dans la même commande");
            }
            let profile = registry
                .providers
                .iter_mut()
                .find(|profile| profile.id == id)
                .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
            let mut runtime = profile.runtime.clone();
            if clear_rpm {
                runtime.max_requests_per_minute = None;
            }
            if clear_tpm {
                runtime.max_tokens_per_minute = None;
            }
            if let Some(value) = rpm {
                runtime.max_requests_per_minute = Some(value);
            }
            if let Some(value) = tpm {
                runtime.max_tokens_per_minute = Some(value);
            }
            if let Some(value) = concurrency {
                runtime.max_concurrent_requests = value;
            }
            if let Some(value) = cooldown_base_seconds {
                runtime.cooldown_base_seconds = value;
            }
            if let Some(value) = cooldown_max_seconds {
                runtime.cooldown_max_seconds = value;
            }
            runtime.validate().context("validation des limites runtime")?;
            profile.runtime = runtime.clone();
            registry.validate().context("validation du registre fournisseurs")?;
            save_provider_registry(&path, &registry)?;
            emit(
                json,
                &serde_json::json!({
                    "status": "runtime_saved",
                    "profile": id,
                    "runtime": runtime,
                    "registry": registry,
                }),
            )?;
        }
        ProviderConfigCommand::SetCredential { id } => {
            if registry.get(&id).is_none() {
                bail!(
                    "profil fournisseur `{id}` introuvable ; ajoute-le avec `nemo config providers add`"
                );
            }
            prompt_and_store_provider_credential(&id)?;
            emit(
                json,
                &serde_json::json!({"status":"credential_saved", "profile":id, "storage":"system_keyring"}),
            )?;
        }
        ProviderConfigCommand::CredentialStatus { id } => {
            let profile = registry
                .get(&id)
                .with_context(|| format!("profil fournisseur `{id}` introuvable"))?;
            let inspection = inspect_provider_credential(profile);
            if json {
                emit(true, &inspection)?;
            } else {
                println!("Profil : {id}");
                match inspection.keyring {
                    nemo_llm::CredentialKeyringStatus::Present => {
                        println!("Trousseau : entrée trouvée et relue")
                    }
                    nemo_llm::CredentialKeyringStatus::Missing => {
                        println!("Trousseau : backend accessible, aucune entrée pour ce profil")
                    }
                    nemo_llm::CredentialKeyringStatus::Unavailable => {
                        println!("Trousseau : indisponible")
                    }
                }
                match inspection.source {
                    nemo_llm::CredentialSource::SystemKeyring => {
                        println!("Source effective : trousseau système")
                    }
                    nemo_llm::CredentialSource::Environment => println!(
                        "Source effective : variable d'environnement {}",
                        inspection.environment_variable.as_deref().unwrap_or("(non précisée)")
                    ),
                    nemo_llm::CredentialSource::None => {
                        println!("Source effective : aucun identifiant disponible")
                    }
                }
                if let Some(error) = inspection.keyring_error.as_deref() {
                    println!("Diagnostic Secret Service : {error}");
                }
                println!("Valeur du secret : jamais affichée");
            }
        }
        ProviderConfigCommand::RemoveCredential { id } => {
            let removed = delete_provider_credential(&id)?;
            emit(
                json,
                &serde_json::json!({
                    "status": if removed { "credential_removed" } else { "credential_not_found" },
                    "profile": id,
                }),
            )?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
struct SetupProviderOptions {
    id: String,
    kind: ProviderKind,
    model: String,
    base_url: Option<String>,
    credential_env: Option<String>,
}

const SETUP_PROVIDER_CHOICES: &[(&str, &str, ProviderKind)] = &[
    ("1", "Anthropic / Claude", ProviderKind::Anthropic),
    ("2", "Google / Gemini", ProviderKind::Gemini),
    ("3", "OpenAI", ProviderKind::OpenAi),
    ("4", "API compatible OpenAI", ProviderKind::OpenAiCompatible),
    ("5", "Ollama local", ProviderKind::Ollama),
    ("6", "llama.cpp local", ProviderKind::LlamaCpp),
];

fn run_setup(
    args: SetupArgs,
    no_interactive: bool,
    json: bool,
    default_path: Option<PathBuf>,
) -> Result<()> {
    let config_directory = user_config_directory()?;
    run_setup_with_config_directory(args, no_interactive, json, default_path, &config_directory)
}

fn run_setup_with_config_directory(
    args: SetupArgs,
    no_interactive: bool,
    json: bool,
    default_path: Option<PathBuf>,
    config_directory: &Path,
) -> Result<()> {
    let interactive = !no_interactive && !json && io::stdin().is_terminal();
    let mut selected_path = default_path;
    if interactive {
        let fallback = selected_path.as_ref().map(|path| path.display().to_string());
        let entered = match fallback.as_deref() {
            Some(value) => prompt_line_default("Emplacement du vault Nemo", value)?,
            None => prompt_required_line("Emplacement du vault Nemo")?,
        };
        if !entered.trim().is_empty() {
            selected_path = Some(PathBuf::from(entered));
        }
    }
    let vault_path = selected_path.context(
        "impossible de déterminer le vault ; indique --vault PATH ou un emplacement interactif",
    )?;

    let has_config = vault_config_file_exists(&vault_path)?;
    if interactive {
        println!("Bienvenue dans la configuration de Nemo.");
        println!(
            "Le vault est nécessaire. Un fournisseur IA est facultatif : seuls les digests nécessitent un modèle configuré."
        );
    }
    if has_config && args.timezone.is_some() {
        bail!(
            "le fuseau d'un vault existant est conservé ; `setup --timezone` ne modifie que les nouveaux vaults"
        );
    }
    let timezone = if has_config {
        None
    } else if let Some(timezone) = args.timezone.as_deref() {
        validate_setup_timezone(timezone)?;
        Some(timezone.trim().to_owned())
    } else if interactive {
        println!("\nÉtape 1/3 — Fuseau horaire");
        println!(
            "Le fuseau sert à afficher les dates et à déterminer le jour local. Il reste propre à ce vault."
        );
        Some(prompt_timezone(nemo_app::default_timezone())?)
    } else {
        Some(nemo_app::default_timezone().to_owned())
    };

    let allow_non_empty_directory = if !has_config
        && interactive
        && directory_has_entries(&vault_path)?
    {
        println!(
            "\nLe dossier existe déjà et contient des fichiers, mais ce n'est pas encore un vault Nemo."
        );
        prompt_yes_no("Ajouter la structure Nemo sans supprimer les fichiers existants ?")?
    } else {
        false
    };
    let app = ensure_setup_vault(
        &vault_path,
        timezone.as_deref().unwrap_or(nemo_app::default_timezone()),
        allow_non_empty_directory,
    )?;
    let absolute_vault_path = vault_path
        .canonicalize()
        .with_context(|| format!("résolution du chemin du vault {}", vault_path.display()))?;
    let defaults_path = config_directory.join("defaults.toml");
    let mut defaults = load_defaults(&defaults_path)?;
    defaults.set("vault.path", &absolute_vault_path.to_string_lossy())?;
    save_defaults(&defaults_path, &defaults)?;

    let providers_path = config_directory.join("providers.toml");
    let defaults_path = config_directory.join("defaults.toml");
    let mut registry = load_provider_registry(&providers_path)?;
    let mut defaults = load_defaults(&defaults_path)?;
    let mut credential_stored_in_keyring = false;

    if interactive && !registry.providers.is_empty() {
        println!("Profils IA déjà configurés (ils seront conservés) :");
        for profile in &registry.providers {
            let marker = if registry.default_provider.as_deref() == Some(profile.id.as_str())
                || defaults.values.get("digest.provider").is_some_and(|value| value == &profile.id)
            {
                " [défaut]"
            } else {
                ""
            };
            println!("  {} — {} — {}{}", profile.id, profile.kind.as_str(), profile.model, marker);
        }
    }

    let provider_options = if let Some(kind) = args.provider.as_deref() {
        let parsed = ProviderKind::from_str(kind).context("type de fournisseur invalide")?;
        let id = args.provider_id.clone().unwrap_or_else(|| format!("{}-main", parsed.as_str()));
        let model = args.model.clone().context("--model est requis avec --provider")?;
        let credential_env =
            args.api_key_env.clone().or_else(|| default_credential_env(parsed).map(str::to_owned));
        Some(SetupProviderOptions {
            id,
            kind: parsed,
            model,
            base_url: args.base_url.clone(),
            credential_env,
        })
    } else if interactive && !args.skip_provider {
        println!("\nÉtape 2/3 — Fournisseur IA (facultatif)");
        println!(
            "La gestion du vault, l'import, la recherche, la transcription locale et les quiz déterministes fonctionnent sans API IA. Un fournisseur est nécessaire pour générer des digests."
        );
        if prompt_yes_no("Configurer un fournisseur IA maintenant ?")? {
            Some(prompt_provider_profile()?)
        } else {
            None
        }
    } else {
        None
    };

    let mut configured_profile: Option<ProviderProfile> = None;
    if let Some(options) = provider_options {
        let make_default = args.default_provider
            || (registry.default_provider.is_none()
                && !defaults.values.contains_key("digest.provider"))
            || (interactive
                && prompt_yes_no(&format!(
                    "Définir `{}` comme fournisseur par défaut des digests ?",
                    options.id
                ))?);
        let profile =
            configure_setup_provider(&mut registry, &mut defaults, options, make_default)?;
        save_provider_registry(&providers_path, &registry)?;
        if make_default {
            save_defaults(&defaults_path, &defaults)?;
        }
        if setup_should_offer_credential_prompt(interactive, &profile)
            && prompt_yes_no(&format!(
                "Saisir et enregistrer le secret du profil `{}` dans le trousseau maintenant ?",
                profile.id
            ))?
        {
            prompt_and_store_provider_credential(&profile.id)?;
            credential_stored_in_keyring = true;
        }
        configured_profile = Some(profile);
    }

    let doctor = app.doctor(false);
    if doctor.has_errors() {
        bail!(
            "la configuration du vault a été créée, mais `doctor` a détecté une erreur bloquante ; exécute `nemo doctor` pour le détail"
        );
    }

    let environment_credential_available = configured_profile
        .as_ref()
        .and_then(|profile| profile.credential_env.as_deref())
        .map(credential_env_available);
    if json {
        emit(
            true,
            &serde_json::json!({
                "status": "configured",
                "vault": app.vault().root().display().to_string(),
                "timezone": app.config().timezone,
                "database": app.vault().database_path().display().to_string(),
                "provider": configured_profile,
                "environment_credential_available": environment_credential_available,
                "credential_stored_in_keyring": credential_stored_in_keyring,
                "default_provider": registry.default_provider,
                "doctor": doctor,
            }),
        )?;
    } else {
        println!("\nÉtape 3/3 — Vérification");
        println!("Vault : {}", app.vault().root().display());
        println!("Fuseau : {}", app.config().timezone);
        println!("Base SQLite : {}", app.vault().database_path().display());
        if let Some(profile) = configured_profile {
            println!(
                "Fournisseur : {} · {} · modèle {}",
                profile.id,
                profile.kind.as_str(),
                profile.model
            );
            if credential_stored_in_keyring {
                println!(
                    "Clé API : identifiant enregistré dans le trousseau système (valeur masquée)"
                );
            } else if profile.kind.requires_api_credential() || profile.credential_env.is_some() {
                if let Some(variable) = profile.credential_env.as_deref() {
                    if std::env::var_os(variable).is_some_and(|value| !value.is_empty()) {
                        println!(
                            "Clé API : trousseau système prioritaire ; variable {variable} disponible en repli (valeur masquée)"
                        );
                    } else {
                        println!(
                            "Clé API : trousseau système à configurer avec `nemo config providers set-credential {}` ou variable {variable} en repli.",
                            profile.id
                        );
                    }
                } else {
                    println!(
                        "Clé API : trousseau système à configurer avec `nemo config providers set-credential {}` (ou ajoute une variable avec --api-key-env).",
                        profile.id
                    );
                }
            } else {
                println!(
                    "Clé API : facultative pour ce type de profil ; si configurée, le trousseau système est prioritaire."
                );
            }
        } else if registry.providers.is_empty() {
            println!(
                "Fournisseur IA : non configuré (facultatif ; les fonctions locales restent disponibles)."
            );
        } else {
            println!(
                "Fournisseur IA : {} profil(s) déjà configuré(s), configuration conservée.",
                registry.providers.len()
            );
        }
        for check in &doctor.checks {
            let marker = match check.status {
                nemo_app::CheckStatus::Ok => "OK",
                nemo_app::CheckStatus::OptionalMissing => "OPTIONNEL",
                nemo_app::CheckStatus::Warning => "ATTENTION",
                nemo_app::CheckStatus::Error => "ERREUR",
            };
            println!("[{marker}] {}: {}", check.name, check.detail);
        }
        println!("\nConfiguration terminée. Lance `nemo doctor` pour relancer le diagnostic.");
        println!(
            "Aide : `nemo --help` · fournisseurs : `nemo config providers list` · configuration : `nemo config show`"
        );
    }
    Ok(())
}

fn validate_setup_timezone(value: &str) -> Result<()> {
    value
        .trim()
        .parse::<chrono_tz::Tz>()
        .map(|_| ())
        .with_context(|| format!("fuseau horaire IANA inconnu : `{}`", value.trim()))
}

fn prompt_timezone(default: &str) -> Result<String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    prompt_timezone_from(&mut input, &mut output, default)
}

fn prompt_timezone_from<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
    default: &str,
) -> Result<String> {
    loop {
        let value = prompt_line_default_from(input, output, "Fuseau IANA", default)?;
        match validate_setup_timezone(&value) {
            Ok(()) => return Ok(value.trim().to_owned()),
            Err(error) => writeln!(
                output,
                "{error:#}. Réessaie avec un fuseau IANA, par exemple Africa/Porto-Novo."
            )?,
        }
    }
}

fn credential_env_available(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

fn provider_kind_from_setup_choice(value: &str) -> Option<ProviderKind> {
    SETUP_PROVIDER_CHOICES
        .iter()
        .find(|(number, _, _)| *number == value.trim())
        .map(|(_, _, kind)| *kind)
}

fn vault_config_file_exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            bail!("le chemin du vault est un lien symbolique refusé : {}", path.display());
        }
        Ok(metadata) if !metadata.is_dir() => {
            bail!("le chemin du vault n'est pas un dossier : {}", path.display());
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(error).with_context(|| format!("inspection du vault {}", path.display()));
        }
    }
    let config = path.join("nemo-vault.toml");
    match fs::symlink_metadata(&config) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            bail!("la configuration du vault doit être un fichier régulier : {}", config.display());
        }
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("inspection de {}", config.display())),
    }
}

fn directory_has_entries(path: &Path) -> Result<bool> {
    match fs::read_dir(path) {
        Ok(mut entries) => Ok(entries.next().transpose()?.is_some()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("lecture du dossier {}", path.display())),
    }
}

fn ensure_setup_vault(
    path: &Path,
    timezone: &str,
    allow_non_empty_directory: bool,
) -> Result<NemoApp> {
    if path.join(".nemo-restore-in-progress").exists() {
        bail!(
            "ce dossier contient un marqueur de restauration incomplète et ne peut pas être configuré : {}",
            path.display()
        );
    }
    if vault_config_file_exists(path)? {
        return NemoApp::open(path)
            .with_context(|| format!("ouverture du vault existant {}", path.display()));
    }
    if directory_has_entries(path)? && !allow_non_empty_directory {
        bail!(
            "le dossier {} existe et n'est pas vide, mais ne contient pas de vault Nemo ; confirme son initialisation interactive ou choisis un nouveau chemin",
            path.display()
        );
    }
    validate_setup_timezone(timezone)?;
    NemoApp::initialize(path, Some(timezone))
        .with_context(|| format!("initialisation du vault {}", path.display()))
}

fn default_credential_env(kind: ProviderKind) -> Option<&'static str> {
    match kind {
        ProviderKind::Anthropic => Some("ANTHROPIC_API_KEY"),
        ProviderKind::Gemini => Some("GEMINI_API_KEY"),
        ProviderKind::OpenAi => Some("OPENAI_API_KEY"),
        ProviderKind::OpenAiCompatible | ProviderKind::Ollama | ProviderKind::LlamaCpp => None,
    }
}

fn prompt_provider_profile() -> Result<SetupProviderOptions> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    prompt_provider_profile_from(&mut input, &mut output)
}

fn prompt_provider_profile_from<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
) -> Result<SetupProviderOptions> {
    writeln!(output, "Choisis le fournisseur :")?;
    for (number, label, _) in SETUP_PROVIDER_CHOICES {
        writeln!(output, "  {number}. {label}")?;
    }
    let kind = loop {
        let choice = prompt_line_from(input, output, "Fournisseur [1-6] > ")?;
        if let Some(kind) = provider_kind_from_setup_choice(&choice) {
            break kind;
        }
        writeln!(output, "Choix invalide ; sélectionne un nombre entre 1 et 6.")?;
    };
    let default_id = format!("{}-main", kind.as_str());
    let id = prompt_line_default_from(input, output, "Identifiant local du profil", &default_id)?;
    let model = prompt_required_line_from(
        input,
        output,
        "Nom exact du modèle (voir la documentation du fournisseur)",
    )?;
    let default_base = kind.default_base_url();
    let base = prompt_line_from(
        input,
        output,
        &format!("URL personnalisée (Entrée = {default_base}) > "),
    )?;
    let base_url = (!base.is_empty()).then_some(base);
    let credential_default = default_credential_env(kind).unwrap_or("");
    let credential_prompt = if credential_default.is_empty() {
        "Nom de variable d'environnement contenant la clé API (facultatif, pas la clé elle-même)"
    } else {
        "Nom de variable d'environnement contenant la clé API (pas la clé elle-même)"
    };
    let credential =
        prompt_line_default_from(input, output, credential_prompt, credential_default)?;
    let credential_env = (!credential.is_empty()).then_some(credential);
    Ok(SetupProviderOptions { id, kind, model, base_url, credential_env })
}

fn prompt_line_default(prompt: &str, default: &str) -> Result<String> {
    let answer = prompt_line(&format!("{prompt} [{default}] > "))?;
    Ok(if answer.is_empty() { default.to_owned() } else { answer })
}

fn prompt_line_default_from<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
    prompt: &str,
    default: &str,
) -> Result<String> {
    let answer = prompt_line_from(input, output, &format!("{prompt} [{default}] > "))?;
    Ok(if answer.is_empty() { default.to_owned() } else { answer })
}

fn prompt_required_line(prompt: &str) -> Result<String> {
    loop {
        let answer = prompt_line(&format!("{prompt} > "))?;
        if !answer.trim().is_empty() {
            return Ok(answer);
        }
        eprintln!("Cette valeur est obligatoire.");
    }
}

fn prompt_required_line_from<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
    prompt: &str,
) -> Result<String> {
    loop {
        let answer = prompt_line_from(input, output, &format!("{prompt} > "))?;
        if !answer.trim().is_empty() {
            return Ok(answer);
        }
        writeln!(output, "Cette valeur est obligatoire.")?;
    }
}

fn configure_setup_provider(
    registry: &mut ProviderRegistry,
    defaults: &mut DefaultsRegistry,
    options: SetupProviderOptions,
    make_default: bool,
) -> Result<ProviderProfile> {
    let mut profile = ProviderProfile::new(options.id, options.kind, options.model);
    profile.base_url = options.base_url;
    profile.credential_env = options.credential_env;
    profile
        .validate()
        .context("profil fournisseur invalide ; aucune configuration n'a été écrite")?;
    registry.upsert(profile.clone()).context("impossible d'ajouter le profil fournisseur")?;
    if make_default {
        registry
            .set_default(&profile.id)
            .context("impossible de sélectionner le fournisseur par défaut")?;
        defaults
            .set("digest.provider", &profile.id)
            .context("impossible de définir le fournisseur par défaut des digests")?;
    }
    Ok(profile)
}

fn setup_should_offer_credential_prompt(interactive: bool, profile: &ProviderProfile) -> bool {
    interactive
        && (matches!(
            profile.kind,
            ProviderKind::Anthropic
                | ProviderKind::Gemini
                | ProviderKind::OpenAi
                | ProviderKind::OpenAiCompatible
        ) || profile.credential_env.is_some())
}

fn prompt_and_store_provider_credential(profile_id: &str) -> Result<()> {
    let credential = rpassword::prompt_password("Clé API (saisie masquée) : ")
        .context("impossible de lire la clé API de façon masquée")?;
    let confirmation = rpassword::prompt_password("Confirme la clé API : ")
        .context("impossible de confirmer la clé API de façon masquée")?;
    if credential != confirmation {
        bail!("les deux saisies ne correspondent pas ; aucun identifiant n'a été enregistré");
    }
    store_provider_credential(profile_id, &credential).with_context(|| {
        format!(
            "impossible d'enregistrer l'identifiant dans le trousseau ; le profil `{profile_id}` reste configuré, réessaie avec `nemo config providers set-credential {profile_id}`"
        )
    })
}

fn default_vault_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("org", "Nemo", "Nemo")
        .map(|directories| directories.data_dir().join("vault"))
}

fn resolve_vault_path(explicit: Option<PathBuf>) -> Result<Option<PathBuf>> {
    if let Some(path) = explicit {
        return Ok(Some(path));
    }
    let defaults_path = defaults_config_path()?;
    let defaults = load_defaults(&defaults_path)?;
    if let Some(path) = defaults.values.get("vault.path") {
        let path = PathBuf::from(path);
        if path.is_absolute() {
            return Ok(Some(path));
        }
        bail!("vault.path doit être un chemin absolu : {}", path.display());
    }
    Ok(default_vault_path())
}

fn pdf_themes_directory() -> Result<PathBuf> {
    let directories = directories::ProjectDirs::from("org", "Nemo", "Nemo")
        .context("impossible de déterminer le répertoire de configuration utilisateur")?;
    Ok(pdf_export::themes_directory(directories.config_dir()))
}

fn run_pdf_theme_command(command: PdfCommand, json_output: bool) -> Result<()> {
    let PdfCommand::Theme { command } = command;
    let directory = pdf_themes_directory()?;
    match command {
        PdfThemeCommand::List => {
            let themes = pdf_export::list_themes(&directory)?;
            if json_output {
                emit(
                    true,
                    &serde_json::json!({
                        "status": "themes_listed",
                        "themes": themes,
                    }),
                )?;
            } else if themes.is_empty() {
                println!("Aucun thème PDF installé.");
            } else {
                for theme in themes {
                    println!("{theme}");
                }
            }
        }
        PdfThemeCommand::Init { name } => {
            pdf_export::initialize_theme(&directory, &name)?;
            let path = directory.join(&name);
            if json_output {
                emit(
                    true,
                    &serde_json::json!({
                        "status": "theme_created",
                        "name": name,
                        "path": path,
                    }),
                )?;
            } else {
                println!("Thème créé : {}", path.display());
            }
        }
        PdfThemeCommand::Validate { name } => {
            pdf_export::validate_theme(&directory, &name)?;
            if json_output {
                emit(
                    true,
                    &serde_json::json!({
                        "status": "theme_validated",
                        "name": name,
                    }),
                )?;
            } else {
                println!("Thème valide et compilé : {name}");
            }
        }
    }
    Ok(())
}

const MAX_QUESTION_INPUT_BYTES: u64 = 1024 * 1024;

fn read_pdf_theme_file(path: &Path) -> Result<PdfTheme> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("lecture des métadonnées du thème PDF {}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!(
            "le thème PDF doit être un fichier régulier, pas un lien symbolique : {}",
            path.display()
        );
    }
    if metadata.len() > MAX_THEME_TOML_BYTES as u64 {
        bail!("le thème PDF dépasse la limite de {MAX_THEME_TOML_BYTES} octets");
    }
    let source = fs::read_to_string(path)
        .with_context(|| format!("lecture UTF-8 du thème PDF {}", path.display()))?;
    PdfTheme::from_toml(&source)
        .with_context(|| format!("analyse et validation du thème PDF {}", path.display()))
}

/// Lit un payload JSON de question sans suivre les liens symboliques et avec une taille bornée.
fn read_question_payload(path: &Path) -> Result<QuestionPayload> {
    let metadata = fs::symlink_metadata(path).with_context(|| {
        format!("lecture des métadonnées du fichier question {}", path.display())
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!(
            "le fichier question doit être un fichier régulier, pas un lien symbolique : {}",
            path.display()
        );
    }
    if metadata.len() > MAX_QUESTION_INPUT_BYTES {
        bail!("le fichier question dépasse la limite de {MAX_QUESTION_INPUT_BYTES} octets");
    }
    let bytes = fs::read(path)
        .with_context(|| format!("lecture du fichier question {}", path.display()))?;
    let actual_size =
        u64::try_from(bytes.len()).context("taille du fichier question hors limites")?;
    if actual_size > MAX_QUESTION_INPUT_BYTES {
        bail!("le fichier question dépasse la limite de {MAX_QUESTION_INPUT_BYTES} octets");
    }
    let input: QuestionInputFile = serde_json::from_slice(&bytes).with_context(|| {
        format!("le fichier question {} doit respecter le contrat JSON", path.display())
    })?;
    input.into_payload()
}

fn print_question_details(details: &nemo_app::QuestionDetails) {
    let question = &details.question;
    print!(
        "{}",
        pretty::heading(&format!(
            "Question {} — {}",
            question.id.short_ref(),
            question.question_type
        ))
    );
    print!("{}", pretty::label_value("Cours", &question.course_id.short_ref()));
    print!("{}", pretty::label_value("État", &question.state.to_string()));
    if let Some(active_id) = question.active_version_id {
        print!("{}", pretty::label_value("Version active", &active_id.short_ref()));
    } else {
        print!("{}", pretty::label_value("Version active", "aucune"));
    }
    print_question_versions(&details.versions);
}

fn print_question_versions(versions: &[nemo_app::QuestionVersion]) {
    if versions.is_empty() {
        println!("Aucune version enregistrée.");
        return;
    }
    for version in versions {
        println!();
        print!(
            "{}",
            pretty::heading(&format!(
                "Version v{} — {}",
                version.version_no,
                version.id.short_ref(),
            ))
        );
        print!("{}", pretty::label_value("État", &version.state.to_string()));
        print!("{}", pretty::label_value("Créée le", &version.created_at.to_string()));
        if let Some(approved_at) = version.approved_at.as_ref() {
            print!("{}", pretty::label_value("Approuvée le", &approved_at.to_string()));
        }
        println!("{}", version.payload.prompt);
        for option in &version.payload.options {
            let marker = if option.is_correct { "[correcte]" } else { "" };
            println!("  {}. {} {}", option.key, option.text, marker);
        }
        print!("{}", pretty::label_value("Explication", &version.payload.explanation));
        print!(
            "{}",
            pretty::label_value(
                "Notions",
                &version
                    .payload
                    .topic_ids
                    .iter()
                    .map(|id| id.short_ref())
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        );
        println!("{}", pretty::heading("Preuves"));
        for proof in &version.payload.evidence {
            let location = match (proof.page_number, proof.start_ms, proof.end_ms) {
                (Some(page), None, None) => format!("page {page}"),
                (None, Some(start), Some(end)) => format!("{}–{} ms", start, end),
                _ => "position invalide".to_owned(),
            };
            println!("  - {} · ressource {}", location, proof.material_id.short_ref());
            if let Some(excerpt) = proof.quote_or_excerpt.as_deref() {
                println!("    « {excerpt} »");
            }
        }
    }
}

const MAX_LEXICON_FILE_BYTES: u64 = 16 * 1024;
const MAX_LEXICON_TERMS: usize = 32;
const MAX_LEXICON_TERM_CHARS: usize = 64;

/// Charge un lexique UTF-8 sans suivre les liens symboliques et avec des bornes strictes.
fn read_lexicon_file(path: &Path) -> Result<Vec<String>> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("lecture des métadonnées du lexique {}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!(
            "le lexique doit être un fichier régulier, pas un lien symbolique : {}",
            path.display()
        );
    }
    if metadata.len() > MAX_LEXICON_FILE_BYTES {
        bail!("le lexique dépasse la limite de {MAX_LEXICON_FILE_BYTES} octets");
    }
    let content = fs::read_to_string(path)
        .with_context(|| format!("lecture UTF-8 du lexique {}", path.display()))?;
    parse_lexicon_contents(&content)
        .with_context(|| format!("validation du lexique {}", path.display()))
}

fn parse_lexicon_contents(content: &str) -> Result<Vec<String>> {
    if content.len() as u64 > MAX_LEXICON_FILE_BYTES {
        bail!("le lexique dépasse la limite de {MAX_LEXICON_FILE_BYTES} octets");
    }
    let mut terms = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (index, line) in content.lines().enumerate() {
        let term = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if term.is_empty() {
            continue;
        }
        if term.chars().any(char::is_control) {
            bail!("caractère de contrôle interdit à la ligne {}", index + 1);
        }
        if term.chars().count() > MAX_LEXICON_TERM_CHARS {
            bail!("le terme à la ligne {} dépasse {MAX_LEXICON_TERM_CHARS} caractères", index + 1);
        }
        if !seen.insert(term.to_lowercase()) {
            continue;
        }
        if terms.len() >= MAX_LEXICON_TERMS {
            bail!("le lexique dépasse {MAX_LEXICON_TERMS} termes distincts");
        }
        terms.push(term);
    }
    if terms.is_empty() {
        bail!("le lexique ne contient aucun terme");
    }
    Ok(terms)
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use nemo_app::{QuestionEvidence, QuestionOption, QuestionType};
    use nemo_domain::{MaterialId, TopicId};
    use nemo_llm::{ProviderRegistry, ProviderTokenizerBackend};
    use std::ffi::OsString;

    use super::{
        Cli, PdfBuildCatalogRecord, PdfTheme, ProviderKind, ProviderProfile, build_file_exists,
        format_provider_tokens, list_pdf_builds, render_provider_summary_tables,
    };

    #[test]
    fn provider_tables_show_calculated_budgets_and_unavailable_capacities() {
        let mut configured = ProviderProfile::new(
            "gemini-main".to_owned(),
            ProviderKind::Gemini,
            "gemini-flash".to_owned(),
        );
        configured.max_context_tokens = Some(1_000_000);
        configured.max_input_tokens = Some(1_000_000);
        configured.max_supported_output_tokens = Some(65_536);
        let unconfigured = ProviderProfile::new(
            "openai-missing-limits".to_owned(),
            ProviderKind::OpenAi,
            "model-x".to_owned(),
        );

        let rendered =
            render_provider_summary_tables(&[configured, unconfigured], Some("GEMINI-MAIN"));

        assert!(rendered.contains("Budgets Digest calculés"));
        assert!(rendered.contains("Map"));
        assert!(rendered.contains("1 000 000"));
        assert!(rendered.contains("65 536"));
        assert!(rendered.contains("Erreur:"));
        assert!(rendered.contains("Trousseau système"));
        assert!(rendered.contains("Oui"));
    }

    #[test]
    fn provider_token_counts_are_grouped_without_overflow() {
        assert_eq!(format_provider_tokens(Some(1_234_567_890), "—"), "1 234 567 890");
        assert_eq!(format_provider_tokens(None, "non déclaré"), "non déclaré");
    }

    #[test]
    fn setup_command_parses_interactive_and_explicit_provider_options()
    -> Result<(), Box<dyn std::error::Error>> {
        let interactive = Cli::try_parse_from(["nemo", "setup"])?;
        assert!(matches!(interactive.command, super::Command::Setup(_)));

        let configured = Cli::try_parse_from([
            "nemo",
            "--no-interactive",
            "--vault",
            "/tmp/nemo-vault",
            "setup",
            "--timezone",
            "Africa/Porto-Novo",
            "--provider",
            "openai",
            "--model",
            "model-x",
            "--api-key-env",
            "OPENAI_API_KEY",
            "--default-provider",
        ])?;
        let super::Command::Setup(args) = configured.command else {
            return Err("commande setup attendue".into());
        };
        assert_eq!(args.provider.as_deref(), Some("openai"));
        assert_eq!(args.model.as_deref(), Some("model-x"));
        assert_eq!(args.api_key_env.as_deref(), Some("OPENAI_API_KEY"));
        assert!(args.default_provider);
        assert!(Cli::try_parse_from(["nemo", "setup", "--provider", "openai"]).is_err());
        assert!(
            Cli::try_parse_from([
                "nemo",
                "setup",
                "--skip-provider",
                "--provider",
                "openai",
                "--model",
                "x"
            ])
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn provider_tokenizer_paths_are_config_relative_and_remain_relative_on_save()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let config_directory = directory.path().join("config");
        let providers_path = config_directory.join("providers.toml");
        let mut profile = ProviderProfile::new(
            "local-tokenizer".to_owned(),
            ProviderKind::OpenAiCompatible,
            "test-model".to_owned(),
        );
        profile.model_contract.tokenizer.backend = ProviderTokenizerBackend::HuggingFace;
        profile.model_contract.tokenizer.tokenizer_file = Some("models/tokenizer.json".to_owned());
        profile.model_contract.tokenizer.sha256 = Some("a".repeat(64));
        let registry = ProviderRegistry {
            schema_version: ProviderRegistry::CURRENT_SCHEMA_VERSION,
            default_provider: Some(profile.id.clone()),
            providers: vec![profile],
        };
        super::save_provider_registry(&providers_path, &registry)?;
        let loaded = super::load_provider_registry(&providers_path)?;
        assert_eq!(
            loaded.providers[0].model_contract.tokenizer.tokenizer_file.as_deref(),
            Some(config_directory.join("models/tokenizer.json").to_string_lossy().as_ref())
        );
        super::save_provider_registry(&providers_path, &loaded)?;
        let persisted = std::fs::read_to_string(&providers_path)?;
        assert!(persisted.contains("tokenizer_file = \"models/tokenizer.json\""));
        Ok(())
    }

    #[test]
    fn open_command_parses_a_single_path() -> Result<(), Box<dyn std::error::Error>> {
        let parsed = Cli::try_parse_from(["nemo", "--json", "open", "/tmp/course.pdf"])?;
        assert!(parsed.json);
        assert!(matches!(
            parsed.command,
            super::Command::Open { path } if path == std::path::Path::new("/tmp/course.pdf")
        ));
        Ok(())
    }

    #[test]
    fn open_target_must_be_a_regular_non_symlink_file() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let file_path = directory.path().join("report.txt");
        std::fs::write(&file_path, "rapport")?;
        assert_eq!(super::validate_open_target(&file_path)?, std::fs::canonicalize(&file_path)?);
        assert!(super::validate_open_target(directory.path()).is_err());

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let link_path = directory.path().join("report-link.txt");
            symlink(&file_path, &link_path)?;
            assert!(super::validate_open_target(&link_path).is_err());
        }
        Ok(())
    }

    #[test]
    fn history_passthrough_requires_separator_and_preserves_git_arguments()
    -> Result<(), Box<dyn std::error::Error>> {
        let parsed = Cli::try_parse_from([
            "nemo",
            "history",
            "--",
            "status",
            "--short",
            "path with spaces",
        ])?;
        let super::Command::History(args) = parsed.command else {
            return Err("commande history attendue".into());
        };
        assert_eq!(
            args.git_args,
            [
                OsString::from("status"),
                OsString::from("--short"),
                OsString::from("path with spaces")
            ]
        );
        assert!(args.command.is_none());
        assert!(matches!(
            Cli::try_parse_from(["nemo", "history", "status"])?.command,
            super::Command::History(super::history::HistoryArgs {
                command: Some(super::history::HistoryCommand::Status),
                ..
            })
        ));
        Ok(())
    }

    #[test]
    fn history_high_level_commands_parse_with_expected_options()
    -> Result<(), Box<dyn std::error::Error>> {
        let log = Cli::try_parse_from(["nemo", "history", "log", "--limit", "25"])?;
        assert!(matches!(
            log.command,
            super::Command::History(super::history::HistoryArgs {
                command: Some(super::history::HistoryCommand::Log { limit: 25 }),
                ..
            })
        ));
        let diff = Cli::try_parse_from(["nemo", "history", "diff", "HEAD~2"])?;
        assert!(matches!(
            diff.command,
            super::Command::History(super::history::HistoryArgs {
                command: Some(super::history::HistoryCommand::Diff { reference: Some(ref value) }),
                ..
            }) if value == "HEAD~2"
        ));
        let restore = Cli::try_parse_from([
            "nemo",
            "history",
            "restore",
            "HEAD",
            "prompts/digest.md",
            "--to",
            "/tmp/digest.md",
        ])?;
        assert!(matches!(
            restore.command,
            super::Command::History(super::history::HistoryArgs {
                command: Some(super::history::HistoryCommand::Restore { .. }),
                ..
            })
        ));
        assert!(Cli::try_parse_from(["nemo", "history", "log", "--limit", "101"]).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn history_passthrough_uses_vault_root_and_relays_git_exit_code()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir()?;
        let vault_root = directory.path().join("vault");
        std::fs::create_dir(&vault_root)?;
        let fake_git = directory.path().join("git-fixture");
        std::fs::write(
            &fake_git,
            "#!/bin/sh\n{\n  printf 'cwd=%s\\n' \"$PWD\"\n  for argument do printf 'arg=%s\\n' \"$argument\"; done\n} > invocation.txt\nexit 37\n",
        )?;
        let mut permissions = std::fs::metadata(&fake_git)?.permissions();
        permissions.set_mode(0o700);
        std::fs::set_permissions(&fake_git, permissions)?;

        let git_args = [
            OsString::from("status"),
            OsString::from("--short"),
            OsString::from("argument with spaces; still one argument"),
        ];
        let exit_code =
            super::run_git_history_with_binary(&vault_root, &git_args, fake_git.as_os_str())?;
        assert_eq!(exit_code, super::ExitCode::from(37));
        assert_eq!(
            std::fs::read_to_string(vault_root.join("invocation.txt"))?,
            format!(
                "cwd={}\narg=status\narg=--short\narg=argument with spaces; still one argument\n",
                vault_root.display()
            )
        );
        Ok(())
    }

    fn empty_setup_args() -> super::SetupArgs {
        super::SetupArgs {
            timezone: None,
            provider: None,
            model: None,
            provider_id: None,
            base_url: None,
            api_key_env: None,
            default_provider: false,
            skip_provider: false,
        }
    }

    #[test]
    fn initialization_creates_an_empty_vault() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let app = nemo_app::NemoApp::initialize(directory.path().join("vault"), None)?;
        assert!(app.list_years()?.is_empty());
        assert!(app.list_courses(None)?.is_empty());
        assert!(app.list_sessions(None)?.is_empty());
        assert!(app.list_materials(None, None)?.is_empty());
        Ok(())
    }

    #[test]
    fn non_interactive_setup_creates_a_vault_without_requiring_an_ai_provider()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault_path = directory.path().join("vault");
        let config_directory = directory.path().join("config");
        super::run_setup_with_config_directory(
            empty_setup_args(),
            true,
            false,
            Some(vault_path.clone()),
            &config_directory,
        )?;
        let app = nemo_app::NemoApp::open(&vault_path)?;
        assert_eq!(app.config().timezone, "Africa/Porto-Novo");
        assert!(!config_directory.join("providers.toml").exists());
        Ok(())
    }

    #[test]
    fn non_interactive_setup_configures_local_provider_and_is_safe_to_rerun()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault_path = directory.path().join("vault");
        let config_directory = directory.path().join("config");
        let mut args = empty_setup_args();
        args.provider = Some("ollama".to_owned());
        args.model = Some("qwen-local".to_owned());
        args.provider_id = Some("ollama-local".to_owned());
        super::run_setup_with_config_directory(
            args,
            true,
            false,
            Some(vault_path.clone()),
            &config_directory,
        )?;

        let vault_id = nemo_app::NemoApp::open(&vault_path)?.config().vault_id.clone();
        let registry = super::load_provider_registry(&config_directory.join("providers.toml"))?;
        let defaults = super::load_defaults(&config_directory.join("defaults.toml"))?;
        assert_eq!(registry.providers.len(), 1);
        assert_eq!(registry.default_provider.as_deref(), Some("ollama-local"));
        assert_eq!(
            defaults.values.get("digest.provider").map(String::as_str),
            Some("ollama-local")
        );

        let mut rerun_args = empty_setup_args();
        rerun_args.skip_provider = true;
        super::run_setup_with_config_directory(
            rerun_args,
            true,
            false,
            Some(vault_path.clone()),
            &config_directory,
        )?;
        assert_eq!(nemo_app::NemoApp::open(&vault_path)?.config().vault_id, vault_id);
        let after = super::load_provider_registry(&config_directory.join("providers.toml"))?;
        assert_eq!(after, registry);
        Ok(())
    }

    #[test]
    fn setup_vault_creation_is_idempotent_and_preserves_existing_vaults()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault_path = directory.path().join("vault");
        let first = super::ensure_setup_vault(&vault_path, "Africa/Porto-Novo", false)?;
        let vault_id = first.config().vault_id.clone();
        drop(first);

        let second = super::ensure_setup_vault(&vault_path, "Europe/Paris", false)?;
        assert_eq!(second.config().vault_id, vault_id);
        assert_eq!(second.config().timezone, "Africa/Porto-Novo");
        Ok(())
    }

    #[test]
    fn setup_refuses_non_empty_non_vault_directories_without_confirmation()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let vault_path = directory.path().join("existing");
        std::fs::create_dir(&vault_path)?;
        std::fs::write(vault_path.join("keep.txt"), "keep")?;
        assert!(super::ensure_setup_vault(&vault_path, "Africa/Porto-Novo", false).is_err());
        assert!(!vault_path.join("nemo-vault.toml").exists());

        let app = super::ensure_setup_vault(&vault_path, "Africa/Porto-Novo", true)?;
        assert_eq!(std::fs::read_to_string(vault_path.join("keep.txt"))?, "keep");
        assert_eq!(app.config().timezone, "Africa/Porto-Novo");
        Ok(())
    }

    #[test]
    fn setup_provider_configuration_preserves_existing_profiles_and_never_stores_secret_values()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut registry = ProviderRegistry::default();
        let mut defaults = nemo_llm::DefaultsRegistry::default();
        let existing = ProviderProfile::new(
            "ollama-local".to_owned(),
            ProviderKind::Ollama,
            "qwen-local".to_owned(),
        );
        registry.upsert(existing)?;
        registry.set_default("ollama-local")?;
        defaults.set("digest.provider", "ollama-local")?;

        let profile = super::configure_setup_provider(
            &mut registry,
            &mut defaults,
            super::SetupProviderOptions {
                id: "openai-main".to_owned(),
                kind: ProviderKind::OpenAi,
                model: "model-x".to_owned(),
                base_url: None,
                credential_env: Some("OPENAI_API_KEY".to_owned()),
            },
            false,
        )?;
        assert_eq!(registry.providers.len(), 2);
        assert_eq!(registry.default_provider.as_deref(), Some("ollama-local"));
        assert_eq!(
            defaults.values.get("digest.provider").map(String::as_str),
            Some("ollama-local")
        );
        assert_eq!(profile.credential_env.as_deref(), Some("OPENAI_API_KEY"));
        let serialized = toml::to_string(&registry)?;
        assert!(!serialized.contains("sk-secret"));
        assert!(serialized.contains("OPENAI_API_KEY"));
        Ok(())
    }

    #[test]
    fn setup_can_select_a_new_provider_as_default_for_the_digest()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut registry = ProviderRegistry::default();
        let mut defaults = nemo_llm::DefaultsRegistry::default();
        super::configure_setup_provider(
            &mut registry,
            &mut defaults,
            super::SetupProviderOptions {
                id: "gemini-main".to_owned(),
                kind: ProviderKind::Gemini,
                model: "gemini-model".to_owned(),
                base_url: None,
                credential_env: Some("GEMINI_API_KEY".to_owned()),
            },
            true,
        )?;
        assert_eq!(registry.default_provider.as_deref(), Some("gemini-main"));
        assert_eq!(defaults.values.get("digest.provider").map(String::as_str), Some("gemini-main"));
        Ok(())
    }

    #[test]
    fn setup_provider_configuration_rejects_invalid_profile_without_mutating_registries()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut registry = ProviderRegistry::default();
        let mut defaults = nemo_llm::DefaultsRegistry::default();
        let before_registry = registry.clone();
        let before_defaults = defaults.clone();
        assert!(
            super::configure_setup_provider(
                &mut registry,
                &mut defaults,
                super::SetupProviderOptions {
                    id: "invalid id".to_owned(),
                    kind: ProviderKind::Gemini,
                    model: "model-x".to_owned(),
                    base_url: None,
                    credential_env: Some("INVALID-NAME".to_owned()),
                },
                true,
            )
            .is_err()
        );
        assert_eq!(registry, before_registry);
        assert_eq!(defaults, before_defaults);
        Ok(())
    }

    #[test]
    fn setup_timezone_validation_accepts_iana_and_rejects_unknown_values() {
        assert!(super::validate_setup_timezone("Africa/Porto-Novo").is_ok());
        assert!(super::validate_setup_timezone("UTC").is_ok());
        assert!(super::validate_setup_timezone("Mars/Olympus").is_err());
        assert!(super::validate_setup_timezone(" ").is_err());
    }

    #[test]
    fn setup_interactive_provider_wizard_reprompts_and_uses_safe_defaults()
    -> Result<(), Box<dyn std::error::Error>> {
        let scripted = "7\n5\n\n\nqwen-local\n\n\n";
        let mut input = std::io::Cursor::new(scripted.as_bytes());
        let mut output = Vec::new();
        let options = super::prompt_provider_profile_from(&mut input, &mut output)?;
        assert_eq!(options.kind, ProviderKind::Ollama);
        assert_eq!(options.id, "ollama-main");
        assert_eq!(options.model, "qwen-local");
        assert_eq!(options.base_url, None);
        assert_eq!(options.credential_env, None);
        let output = String::from_utf8(output)?;
        assert!(output.contains("Choix invalide"));
        assert!(output.contains("Ollama local"));
        Ok(())
    }

    #[test]
    fn setup_interactive_gemini_prompt_distinguishes_environment_name_from_api_key()
    -> Result<(), Box<dyn std::error::Error>> {
        let scripted = "2\n\ngemini-flash-latest\n\n\n";
        let mut input = std::io::Cursor::new(scripted.as_bytes());
        let mut output = Vec::new();
        let options = super::prompt_provider_profile_from(&mut input, &mut output)?;
        assert_eq!(options.kind, ProviderKind::Gemini);
        assert_eq!(options.credential_env.as_deref(), Some("GEMINI_API_KEY"));
        let output = String::from_utf8(output)?;
        assert!(output.contains("Nom de variable d'environnement"));
        assert!(output.contains("pas la clé elle-même"));
        assert!(output.contains("[GEMINI_API_KEY]"));
        Ok(())
    }

    #[test]
    fn setup_interactive_prompts_validate_timezone_and_retry_yes_no()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut timezone_input =
            std::io::Cursor::new("Mars/Olympus\nAfrica/Porto-Novo\n".as_bytes());
        let mut timezone_output = Vec::new();
        let timezone =
            super::prompt_timezone_from(&mut timezone_input, &mut timezone_output, "UTC")?;
        assert_eq!(timezone, "Africa/Porto-Novo");
        assert!(String::from_utf8(timezone_output)?.contains("fuseau horaire IANA inconnu"));

        let mut yes_no_input = std::io::Cursor::new("peut-être\noui\n".as_bytes());
        let mut yes_no_output = Vec::new();
        assert!(super::prompt_yes_no_from(&mut yes_no_input, &mut yes_no_output, "Continuer ?")?);
        assert!(String::from_utf8(yes_no_output)?.contains("Répondez par oui ou non"));
        Ok(())
    }

    #[test]
    fn setup_prompt_reports_end_of_input_without_silently_accepting_defaults() {
        let mut input = std::io::Cursor::new(b"");
        let mut output = Vec::new();
        assert!(super::prompt_line_from(&mut input, &mut output, "Question > ").is_err());
    }

    #[test]
    fn setup_provider_menu_choices_are_complete_and_unambiguous() {
        let choices = [
            ("1", ProviderKind::Anthropic),
            ("2", ProviderKind::Gemini),
            ("3", ProviderKind::OpenAi),
            ("4", ProviderKind::OpenAiCompatible),
            ("5", ProviderKind::Ollama),
            ("6", ProviderKind::LlamaCpp),
        ];
        for (choice, expected) in choices {
            assert_eq!(super::provider_kind_from_setup_choice(choice), Some(expected));
        }
        assert_eq!(super::provider_kind_from_setup_choice("7"), None);
        assert_eq!(super::provider_kind_from_setup_choice("openai"), None);
    }

    #[test]
    fn setup_credential_check_reports_presence_without_returning_secret_contents() {
        assert!(!super::credential_env_available("NEMO_TEST_SETUP_MISSING_SECRET_9F41"));
    }

    #[test]
    fn setup_default_credential_environment_names_match_provider_families() {
        assert_eq!(
            super::default_credential_env(ProviderKind::Anthropic),
            Some("ANTHROPIC_API_KEY")
        );
        assert_eq!(super::default_credential_env(ProviderKind::Gemini), Some("GEMINI_API_KEY"));
        assert_eq!(super::default_credential_env(ProviderKind::OpenAi), Some("OPENAI_API_KEY"));
        assert_eq!(super::default_credential_env(ProviderKind::Ollama), None);
        assert_eq!(super::default_credential_env(ProviderKind::LlamaCpp), None);
    }

    #[test]
    fn setup_offers_keyring_input_for_remote_profiles_and_configured_local_credentials() {
        let remote = ProviderProfile::new(
            "remote".to_owned(),
            ProviderKind::OpenAiCompatible,
            "remote-model".to_owned(),
        );
        assert!(super::setup_should_offer_credential_prompt(true, &remote));
        assert!(!super::setup_should_offer_credential_prompt(false, &remote));

        let mut local = ProviderProfile::new(
            "local".to_owned(),
            ProviderKind::Ollama,
            "local-model".to_owned(),
        );
        assert!(!super::setup_should_offer_credential_prompt(true, &local));
        local.credential_env = Some("LOCAL_API_KEY".to_owned());
        assert!(super::setup_should_offer_credential_prompt(true, &local));
    }

    #[cfg(unix)]
    #[test]
    fn setup_refuses_a_symlink_vault_path() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;
        let directory = tempfile::tempdir()?;
        let target = directory.path().join("target");
        std::fs::create_dir(&target)?;
        let link = directory.path().join("vault-link");
        symlink(&target, &link)?;
        assert!(super::ensure_setup_vault(&link, "Africa/Porto-Novo", false).is_err());
        assert!(!target.join("nemo-vault.toml").exists());
        Ok(())
    }

    #[test]
    fn quiz_and_stats_commands_parse_the_phase_five_contract()
    -> Result<(), Box<dyn std::error::Error>> {
        let start = Cli::try_parse_from([
            "nemo",
            "quiz",
            "--course",
            "course-ref",
            "--topic",
            "regularisation",
            "--mode",
            "deterministic",
            "--count",
            "2",
            "--repeat-after-days",
            "7",
            "--answer",
            "a",
            "--answer",
            "b,c",
        ])?;
        let super::Command::Quiz(args) = start.command else {
            return Err("commande quiz attendue".into());
        };
        assert!(args.action.is_none());
        assert_eq!(args.course.as_deref(), Some("course-ref"));
        assert_eq!(args.topics, vec!["regularisation"]);
        assert_eq!(args.mode, super::QuizMode::Deterministic);
        assert_eq!(args.count, Some(2));
        assert_eq!(args.repeat_after_days, Some(7));
        assert_eq!(args.answers, vec!["a", "b,c"]);

        let defaults = nemo_llm::DefaultsRegistry::default();
        let omitted = Cli::try_parse_from(["nemo", "quiz"])?;
        let super::Command::Quiz(omitted_args) = omitted.command else {
            return Err("commande quiz attendue".into());
        };
        assert_eq!(super::resolve_quiz_settings(&omitted_args, &defaults)?, (5, 0));

        let resume =
            Cli::try_parse_from(["nemo", "quiz", "resume", "01a1b163fd385b85", "--answer", "a"])?;
        assert!(matches!(
            resume.command,
            super::Command::Quiz(super::QuizArgs {
                action: Some(super::QuizCommand::Resume { .. }),
                ..
            })
        ));

        let abandon = Cli::try_parse_from(["nemo", "quiz", "abandon", "session-ref"])?;
        assert!(matches!(
            abandon.command,
            super::Command::Quiz(super::QuizArgs {
                action: Some(super::QuizCommand::Abandon { .. }),
                ..
            })
        ));

        let export = Cli::try_parse_from([
            "nemo",
            "quiz",
            "export-anki",
            "--course",
            "course-ref",
            "--output",
            "/tmp/cards.tsv",
        ])?;
        assert!(matches!(
            export.command,
            super::Command::Quiz(super::QuizArgs {
                action: Some(super::QuizCommand::ExportAnki(_)),
                ..
            })
        ));

        let web = Cli::try_parse_from(["nemo", "quiz", "web", "--lan", "--ttl", "45"])?;
        assert!(matches!(
            web.command,
            super::Command::Quiz(super::QuizArgs {
                action: Some(super::QuizCommand::Web { lan: true, ttl: 45 }),
                ..
            })
        ));

        let stats = Cli::try_parse_from([
            "nemo",
            "stats",
            "--course",
            "course-ref",
            "--topic",
            "regularisation",
            "--sessions",
        ])?;
        let super::Command::Stats(args) = stats.command else {
            return Err("commande stats attendue".into());
        };
        assert!(args.sessions);
        assert_eq!(args.topics, vec!["regularisation"]);
        Ok(())
    }

    #[test]
    fn scripted_quiz_cli_flow_completes_and_persists_a_session()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let app = nemo_app::NemoApp::initialize(directory.path().join("vault"), None)?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Apprentissage automatique", None)?;
        app.use_reference(&course.id.short_ref())?;
        let topic = app.create_topic(
            "Régularisation",
            Some(&course.id.short_ref()),
            None,
            Vec::new(),
            None,
        )?;
        let source_path = directory.path().join("support.txt");
        std::fs::write(&source_path, "La régularisation L2 pénalise les coefficients élevés.")?;
        let material =
            app.ingest_add(&source_path, "professor_material", Some(&course.id.short_ref()), None)?;
        let payload = nemo_app::QuestionPayload::new(
            QuestionType::SingleChoice,
            "Quel est l'effet de la régularisation L2 ?",
            vec![
                QuestionOption::new("a", "Pénaliser les coefficients élevés", true)?,
                QuestionOption::new("b", "Supprimer les variables", false)?,
            ],
            "La pénalité L2 limite l'amplitude des coefficients.",
            vec![topic.id],
            vec![QuestionEvidence::new(
                material.material.id,
                None,
                Some(0),
                Some(1_000),
                Some("pénalise les coefficients élevés".to_owned()),
            )?],
        )?;
        let (question, version) =
            app.create_question_draft(payload, Some(&course.id.short_ref()))?;
        app.start_question_review_iteration(Some(&course.id.short_ref()))?;
        app.choose_review_iteration_item(&version.id.to_string(), "approve", None)?;
        app.confirm_review_iteration()?;

        let details =
            app.start_quiz(Some(&course.id.short_ref()), &["regularisation".to_owned()], 1, 0)?;
        let session_id = details.session.id;
        super::run_quiz_flow(&app, details, &["A".to_owned()], false, false)?;

        let persisted = app.show_quiz_session(&session_id.short_ref())?;
        assert_eq!(persisted.session.state, nemo_app::QuizSessionState::Completed);
        let grade = persisted.session.grade.as_ref().ok_or("correction persistée absente")?;
        assert_eq!(grade.correct_count, 1);
        assert_eq!(grade.total_count, 1);
        assert_eq!(persisted.answers.len(), 1);
        assert_eq!(persisted.answers[0].question_id, question.id);
        assert_eq!(persisted.answers[0].version_id, version.id);
        Ok(())
    }

    #[test]
    fn quiz_answer_and_anki_tsv_fields_are_normalized() {
        assert_eq!(super::parse_quiz_answer(" a, B ,, c "), vec!["a", "b", "c"]);
        assert!(super::parse_quiz_answer("pass").is_empty());
        assert_eq!(super::anki_tsv_field("a\tb\nc"), "a b<br>c");
        assert_eq!(super::anki_tsv_field("<x> & y"), "&lt;x&gt; &amp; y");
    }

    #[test]
    fn anki_export_does_not_overwrite_an_existing_file() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("cards.tsv");
        let cards = vec![nemo_app::AnkiExportCard {
            front: "Recto".to_owned(),
            back: "Verso".to_owned(),
            tags: vec!["notion".to_owned()],
        }];
        super::write_anki_export(&path, &cards)?;
        assert_eq!(std::fs::read_to_string(&path)?, "Recto\tVerso\tnotion\n");
        assert!(super::write_anki_export(&path, &cards).is_err());
        assert_eq!(std::fs::read_to_string(&path)?, "Recto\tVerso\tnotion\n");
        Ok(())
    }

    #[test]
    fn configured_boolean_defaults_respect_explicit_cli_overrides()
    -> Result<(), Box<dyn std::error::Error>> {
        assert!(super::resolve_boolean_option(false, false, Some("true"), false)?);
        assert!(!super::resolve_boolean_option(false, false, Some("false"), true)?);
        assert!(!super::resolve_boolean_option(false, true, Some("true"), false)?);
        assert!(super::resolve_boolean_option(true, false, Some("false"), false)?);
        assert!(super::resolve_boolean_option(false, false, None, true)?);
        Ok(())
    }

    #[test]
    fn defaults_validate_known_option_values() {
        let registry = ProviderRegistry::default();
        assert!(super::validate_default_value("extract.ocr", "true", &registry).is_ok());
        assert!(super::validate_default_value("extract.ocr", "yes", &registry).is_err());
        assert!(
            super::validate_default_value("extract.ocr_languages", "fra+eng", &registry).is_ok()
        );
        assert!(super::validate_default_value("transcription.threads", "64", &registry).is_ok());
        assert!(super::validate_default_value("transcription.threads", "65", &registry).is_err());
        assert!(super::validate_default_value("digest.temperature", "0.7", &registry).is_ok());
        assert!(super::validate_default_value("digest.temperature", "2.1", &registry).is_err());
        assert!(
            super::validate_default_value("digest.max_output_tokens", "8192", &registry).is_err()
        );
        assert!(super::validate_default_value("digest.max_output_tokens", "0", &registry).is_err());
        assert!(super::validate_default_value("digest.timeout_seconds", "240", &registry).is_ok());
        assert!(super::validate_default_value("digest.timeout_seconds", "601", &registry).is_err());
    }

    #[test]
    fn digest_profile_keeps_model_bound_to_its_provider_capabilities()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut profile = ProviderProfile::new(
            "claude-main".to_owned(),
            ProviderKind::Anthropic,
            "profile-model".to_owned(),
        );
        let mut defaults = nemo_llm::DefaultsRegistry::default();
        defaults.set("digest.temperature", "0.6")?;
        defaults.set("digest.max_output_tokens", "8192")?;
        defaults.set("digest.timeout_seconds", "240")?;

        super::apply_digest_profile_defaults(&mut profile, None, &defaults)?;
        assert_eq!(profile.model, "profile-model");
        assert!((profile.temperature - 0.6).abs() < f32::EPSILON);
        assert_eq!(profile.legacy_max_output_tokens, None);
        assert_eq!(profile.timeout_seconds, 240);

        assert!(
            super::apply_digest_profile_defaults(&mut profile, Some("explicit-model"), &defaults)
                .is_err()
        );
        assert!(
            super::validate_default_value(
                "digest.model",
                "configured-model",
                &ProviderRegistry::default()
            )
            .is_err()
        );

        let mut fallback = ProviderProfile::new(
            "fallback-profile".to_owned(),
            ProviderKind::Gemini,
            "fallback-model".to_owned(),
        );
        super::apply_digest_non_model_defaults(&mut fallback, &defaults)?;
        assert_eq!(
            fallback.model, "fallback-model",
            "les defaults ne doivent pas remplacer le modèle de fallback"
        );
        assert_eq!(
            fallback.legacy_max_output_tokens, None,
            "le legacy max_output_tokens ne doit plus piloter le budget Digest"
        );
        assert_eq!(fallback.timeout_seconds, 240);
        Ok(())
    }

    #[test]
    fn provider_configuration_commands_parse_without_a_vault()
    -> Result<(), Box<dyn std::error::Error>> {
        let add = Cli::try_parse_from([
            "nemo",
            "config",
            "providers",
            "add",
            "claude-main",
            "--kind",
            "anthropic",
            "--model",
            "claude-sonnet-latest",
            "--api-key-env",
            "ANTHROPIC_API_KEY",
            "--max-context-tokens",
            "200000",
            "--default",
        ])?;
        assert!(matches!(
            add.command,
            super::Command::Config {
                command: super::ConfigCommand::Providers {
                    command: super::ProviderConfigCommand::Add { .. }
                }
            }
        ));

        let fallbacks = Cli::try_parse_from([
            "nemo",
            "config",
            "providers",
            "set-fallbacks",
            "claude-main",
            "--fallback",
            "gemini-backup",
            "--fallback",
            "local-ollama",
        ])?;
        assert!(matches!(
            fallbacks.command,
            super::Command::Config {
                command: super::ConfigCommand::Providers {
                    command: super::ProviderConfigCommand::SetFallbacks { .. }
                }
            }
        ));

        let context_limit = Cli::try_parse_from([
            "nemo",
            "config",
            "providers",
            "set-context-limit",
            "gemini-backup",
            "--tokens",
            "128000",
        ])?;
        assert!(matches!(
            context_limit.command,
            super::Command::Config {
                command: super::ConfigCommand::Providers {
                    command: super::ProviderConfigCommand::SetContextLimit { .. }
                }
            }
        ));

        let model_limits = Cli::try_parse_from([
            "nemo",
            "config",
            "providers",
            "set-model-limits",
            "gemini-main",
            "--max-context-tokens",
            "1048576",
            "--max-output-capacity-tokens",
            "65536",
            "--max-input-tokens",
            "1048576",
            "--context-accounting",
            "shared-window",
            "--context-utilization-percent",
            "85",
            "--output-utilization-percent",
            "85",
        ])?;
        assert!(matches!(
            model_limits.command,
            super::Command::Config {
                command: super::ConfigCommand::Providers {
                    command: super::ProviderConfigCommand::SetModelLimits { .. }
                }
            }
        ));

        let tokenizer = Cli::try_parse_from([
            "nemo",
            "config",
            "providers",
            "set-tokenizer",
            "gemini-main",
            "--backend",
            "hugging-face",
            "--tokenizer-file",
            "models/gemini/tokenizer.json",
            "--sha256",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "--counting-scope",
            "provider-specific",
        ])?;
        assert!(matches!(
            tokenizer.command,
            super::Command::Config {
                command: super::ConfigCommand::Providers {
                    command: super::ProviderConfigCommand::SetTokenizer { .. }
                }
            }
        ));

        let accounting = Cli::try_parse_from([
            "nemo",
            "config",
            "providers",
            "set-request-accounting",
            "gemini-main",
            "--fixed-overhead-tokens",
            "12",
            "--per-message-overhead-tokens",
            "4",
            "--multimodal-accounting",
            "provider-reported",
        ])?;
        assert!(matches!(
            accounting.command,
            super::Command::Config {
                command: super::ConfigCommand::Providers {
                    command: super::ProviderConfigCommand::SetRequestAccounting { .. }
                }
            }
        ));

        let digest_ratios = Cli::try_parse_from([
            "nemo",
            "config",
            "providers",
            "set-digest-ratios",
            "gemini-main",
            "--map-input-context-divisor",
            "32",
            "--reduce-input-context-divisor",
            "8",
            "--reduce-output-capacity-divisor",
            "4",
            "--single-shot-output-compression-divisor",
            "4",
            "--reduce-fan-in-divisor",
            "2",
        ])?;
        assert!(matches!(
            digest_ratios.command,
            super::Command::Config {
                command: super::ConfigCommand::Providers {
                    command: super::ProviderConfigCommand::SetDigestRatios { .. }
                }
            }
        ));

        let runtime = Cli::try_parse_from([
            "nemo",
            "config",
            "providers",
            "set-runtime",
            "openai-main",
            "--rpm",
            "60",
            "--tpm",
            "90000",
            "--concurrency",
            "2",
            "--cooldown-base-seconds",
            "30",
            "--cooldown-max-seconds",
            "300",
        ])?;
        assert!(matches!(
            runtime.command,
            super::Command::Config {
                command: super::ConfigCommand::Providers {
                    command: super::ProviderConfigCommand::SetRuntime { .. }
                }
            }
        ));

        let clear_runtime = Cli::try_parse_from([
            "nemo",
            "config",
            "providers",
            "set-runtime",
            "openai-main",
            "--clear-rpm",
            "--clear-tpm",
        ])?;
        assert!(matches!(
            clear_runtime.command,
            super::Command::Config {
                command: super::ConfigCommand::Providers {
                    command: super::ProviderConfigCommand::SetRuntime {
                        clear_rpm: true,
                        clear_tpm: true,
                        ..
                    }
                }
            }
        ));

        let list = Cli::try_parse_from(["nemo", "config", "providers", "list"])?;
        assert!(matches!(
            list.command,
            super::Command::Config {
                command: super::ConfigCommand::Providers {
                    command: super::ProviderConfigCommand::List
                }
            }
        ));

        let selected = Cli::try_parse_from(["nemo", "config", "providers", "use", "ollama-local"])?;
        assert!(matches!(
            selected.command,
            super::Command::Config {
                command: super::ConfigCommand::Providers {
                    command: super::ProviderConfigCommand::Use { .. }
                }
            }
        ));

        let set_credential =
            Cli::try_parse_from(["nemo", "config", "providers", "set-credential", "claude-main"])?;
        assert!(matches!(
            set_credential.command,
            super::Command::Config {
                command: super::ConfigCommand::Providers {
                    command: super::ProviderConfigCommand::SetCredential { .. }
                }
            }
        ));

        let credential_status = Cli::try_parse_from([
            "nemo",
            "config",
            "providers",
            "credential-status",
            "claude-main",
        ])?;
        assert!(matches!(
            credential_status.command,
            super::Command::Config {
                command: super::ConfigCommand::Providers {
                    command: super::ProviderConfigCommand::CredentialStatus { .. }
                }
            }
        ));

        let remove_credential = Cli::try_parse_from([
            "nemo",
            "config",
            "providers",
            "remove-credential",
            "claude-main",
        ])?;
        assert!(matches!(
            remove_credential.command,
            super::Command::Config {
                command: super::ConfigCommand::Providers {
                    command: super::ProviderConfigCommand::RemoveCredential { .. }
                }
            }
        ));
        assert!(
            Cli::try_parse_from([
                "nemo",
                "config",
                "providers",
                "set-credential",
                "claude-main",
                "plain-text-secret",
            ])
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn lexicon_parser_trims_empty_lines_and_deduplicates_case_insensitively()
    -> Result<(), Box<dyn std::error::Error>> {
        let terms = super::parse_lexicon_contents("\n  QoS  \nVoIP\nqos\nMikroTik\n")?;
        assert_eq!(terms, vec!["QoS", "VoIP", "MikroTik"]);
        Ok(())
    }

    #[test]
    fn lexicon_parser_rejects_empty_oversized_and_controlled_entries() {
        assert!(super::parse_lexicon_contents("  \n\t\n").is_err());
        assert!(super::parse_lexicon_contents(&"x".repeat(65)).is_err());
        assert!(super::parse_lexicon_contents("terme\u{0000}invalide").is_err());
        let too_many = (0..33).map(|index| format!("term-{index}\n")).collect::<String>();
        assert!(super::parse_lexicon_contents(&too_many).is_err());
    }

    #[test]
    fn ingest_record_and_recover_parse_explicit_contract_options()
    -> Result<(), Box<dyn std::error::Error>> {
        let local_import = Cli::try_parse_from([
            "nemo",
            "ingest",
            "add",
            "/tmp/support.pdf",
            "--source",
            "professor_material",
        ])?;
        assert!(matches!(
            local_import.command,
            super::Command::Ingest {
                command: super::IngestCommand::Add(super::IngestAddArgs {
                    path: Some(_),
                    upload: false,
                    ..
                })
            }
        ));

        let remote_report = Cli::try_parse_from([
            "nemo",
            "ingest",
            "add",
            "--upload",
            "--source",
            "lab_report",
            "--session",
            "session-ref",
        ])?;
        match remote_report.command {
            super::Command::Ingest {
                command:
                    super::IngestCommand::Add(super::IngestAddArgs {
                        path: None,
                        upload: true,
                        source,
                        ..
                    }),
            } => assert_eq!(source, "lab_report"),
            _ => panic!("remote report import did not parse to the expected command"),
        }
        assert!(Cli::try_parse_from(["nemo", "ingest", "add", "--source", "exercise",]).is_err());
        assert!(
            Cli::try_parse_from([
                "nemo",
                "ingest",
                "add",
                "/tmp/tp.pdf",
                "--upload",
                "--source",
                "exercise",
            ])
            .is_err()
        );

        let remote_doc =
            Cli::try_parse_from(["nemo", "doc", "add", "--upload", "--source", "exercise"])?;
        assert!(matches!(
            remote_doc.command,
            super::Command::Doc {
                command: super::DocCommand::Add(super::IngestAddArgs {
                    path: None,
                    upload: true,
                    ..
                })
            }
        ));

        let tunnel_report = Cli::try_parse_from([
            "nemo",
            "ingest",
            "add",
            "--upload",
            "--upload-tunnel",
            "--source",
            "lab_report",
        ])?;
        assert!(matches!(
            tunnel_report.command,
            super::Command::Ingest {
                command: super::IngestCommand::Add(super::IngestAddArgs {
                    upload: true,
                    upload_tunnel: true,
                    path: None,
                    ..
                })
            }
        ));

        let record = Cli::try_parse_from([
            "nemo",
            "ingest",
            "record",
            "--session",
            "01a1b163fd385b85",
            "--source",
            "professor_lecture",
            "--device",
            "alsa:default",
        ])?;
        assert!(matches!(
            record.command,
            super::Command::Ingest {
                command: super::IngestCommand::Record(super::IngestRecordArgs {
                    source: Some(_),
                    ..
                })
            }
        ));
        let record_without_source =
            Cli::try_parse_from(["nemo", "ingest", "record", "--session", "01a1b163fd385b85"])?;
        assert!(matches!(
            record_without_source.command,
            super::Command::Ingest {
                command: super::IngestCommand::Record(super::IngestRecordArgs { source: None, .. })
            }
        ));
        let record_from_context = Cli::try_parse_from(["nemo", "ingest", "record"])?;
        assert!(matches!(
            record_from_context.command,
            super::Command::Ingest {
                command: super::IngestCommand::Record(super::IngestRecordArgs {
                    session: None,
                    ..
                })
            }
        ));

        let recover =
            Cli::try_parse_from(["nemo", "ingest", "recover", "--session", "01a1b163fd385b85"])?;
        assert!(matches!(
            recover.command,
            super::Command::Ingest {
                command: super::IngestCommand::Recover(super::IngestRecoverArgs {
                    import: None,
                    ..
                })
            }
        ));

        let import = Cli::try_parse_from([
            "nemo",
            "--json",
            "ingest",
            "recover",
            "--import",
            "capture-uuid",
        ])?;
        assert!(import.json);
        assert!(matches!(
            import.command,
            super::Command::Ingest {
                command: super::IngestCommand::Recover(super::IngestRecoverArgs {
                    import: Some(_),
                    ..
                })
            }
        ));
        let discard = Cli::try_parse_from(["nemo", "ingest", "discard", "01a1b163fd385b85"])?;
        assert!(matches!(discard.command, super::Command::Ingest {
            command: super::IngestCommand::Discard { capture_id }
        } if capture_id == "01a1b163fd385b85"));
        let remove = Cli::try_parse_from(["nemo", "--yes", "doc", "remove", "01a1b163fd385b85"])?;
        assert!(remove.yes);
        assert!(matches!(remove.command, super::Command::Doc {
            command: super::DocCommand::Remove { reference }
        } if reference == "01a1b163fd385b85"));
        Ok(())
    }

    #[test]
    fn ingest_record_source_validation_uses_known_provenance_values() {
        assert!(matches!(
            super::validate_ingest_source("  PROFESSOR_LECTURE "),
            Ok(source) if source == "professor_lecture"
        ));
        assert!(matches!(
            super::validate_ingest_source("lab_report"),
            Ok(source) if source == "lab_report"
        ));
        assert!(super::validate_ingest_source("audio_recording").is_err());
    }

    #[test]
    fn digest_prepare_parses_session_and_ocr_options() -> Result<(), Box<dyn std::error::Error>> {
        let parsed = Cli::try_parse_from([
            "nemo",
            "digest",
            "prepare",
            "session-ref",
            "--ocr",
            "--ocr-languages",
            "fra+eng",
            "--exclude",
            "material-one",
            "--exclude",
            "material-two",
        ])?;
        let super::Command::Digest { command: super::DigestCommand::Prepare(args) } =
            parsed.command
        else {
            return Err("commande digest prepare attendue".into());
        };
        assert_eq!(args.session.as_deref(), Some("session-ref"));
        assert!(args.ocr);
        assert_eq!(args.ocr_languages.as_deref(), Some("fra+eng"));
        assert_eq!(args.excluded_materials, vec!["material-one", "material-two"]);
        Ok(())
    }

    #[test]
    fn digest_run_parses_provider_and_packet_selection() -> Result<(), Box<dyn std::error::Error>> {
        let parsed = Cli::try_parse_from([
            "nemo",
            "digest",
            "run",
            "session-ref",
            "--provider",
            "claude",
            "--model",
            "claude-latest",
            "--detail-level",
            "concise",
            "--packet",
            "packet-ref",
        ])?;
        let super::Command::Digest { command: super::DigestCommand::Run(args) } = parsed.command
        else {
            return Err("commande digest run attendue".into());
        };
        assert_eq!(args.session.as_deref(), Some("session-ref"));
        assert_eq!(args.provider.as_deref(), Some("claude"));
        assert_eq!(args.model.as_deref(), Some("claude-latest"));
        assert_eq!(args.detail_level.as_deref(), Some("concise"));
        assert_eq!(args.packet_reference.as_deref(), Some("packet-ref"));
        let mut defaults = nemo_llm::DefaultsRegistry::default();
        defaults.set("digest.detail_level", "concise")?;
        assert_eq!(
            super::resolve_digest_detail_level(None, &defaults)?,
            nemo_app::DigestDetailLevel::Concise
        );
        assert_eq!(
            super::resolve_digest_detail_level(Some("standard"), &defaults)?,
            nemo_app::DigestDetailLevel::Standard
        );
        Ok(())
    }

    #[test]
    fn digest_runs_list_and_resume_parse() -> Result<(), Box<dyn std::error::Error>> {
        let list = Cli::try_parse_from(["nemo", "digest", "runs", "list", "--limit", "12"])?;
        assert!(matches!(
            list.command,
            super::Command::Digest {
                command: super::DigestCommand::Runs {
                    command: super::DigestRunsCommand::List { limit: 12 }
                }
            }
        ));
        let resume = Cli::try_parse_from(["nemo", "digest", "resume", "01a1b163fd385b86"])?;
        assert!(matches!(resume.command, super::Command::Digest {
            command: super::DigestCommand::Resume(super::DigestResumeArgs { run_reference, force: false })
        } if run_reference == "01a1b163fd385b86"));
        let forced =
            Cli::try_parse_from(["nemo", "digest", "resume", "01a1b163fd385b86", "--force"])?;
        assert!(matches!(forced.command, super::Command::Digest {
            command: super::DigestCommand::Resume(super::DigestResumeArgs { run_reference, force: true })
        } if run_reference == "01a1b163fd385b86"));
        Ok(())
    }

    #[test]
    fn extract_parses_ocr_languages_and_output() -> Result<(), Box<dyn std::error::Error>> {
        let parsed = Cli::try_parse_from([
            "nemo",
            "extract",
            "pdf-ref",
            "--ocr",
            "--ocr-languages",
            "fra+eng",
            "--output",
            "/tmp/extraction.txt",
        ])?;
        let super::Command::Extract(args) = parsed.command else {
            return Err("commande extract attendue".into());
        };
        assert!(args.ocr);
        assert_eq!(args.ocr_languages.as_deref(), Some("fra+eng"));
        assert_eq!(args.output, Some(std::path::PathBuf::from("/tmp/extraction.txt")));
        Ok(())
    }

    #[test]
    fn pdf_build_parses_profile_filters_and_detail_level() -> Result<(), Box<dyn std::error::Error>>
    {
        let parsed = Cli::try_parse_from([
            "nemo",
            "build",
            "session-ref",
            "--format",
            "pdf",
            "--profile",
            "exam",
            "--include",
            "definition,formula",
            "--detail-level",
            "compact",
            "--list-elements",
        ])?;
        let super::Command::Build(args) = parsed.command else {
            return Err("commande build attendue".into());
        };
        assert_eq!(args.session.as_deref(), Some("session-ref"));
        assert!(matches!(args.format, super::PdfBuildFormat::Pdf));
        assert!(matches!(args.profile, super::PdfBuildProfile::Exam));
        assert_eq!(args.include.as_deref(), Some("definition,formula"));
        assert_eq!(args.exclude, None);
        assert!(matches!(args.detail_level, super::PdfBuildDetailLevel::Compact));
        assert!(args.list_elements);
        assert!(!args.open);
        Ok(())
    }

    #[test]
    fn pdf_build_parses_explicit_open_option() -> Result<(), Box<dyn std::error::Error>> {
        let parsed = Cli::try_parse_from([
            "nemo",
            "build",
            "session-ref",
            "--format",
            "pdf",
            "--output",
            "support.pdf",
            "--open",
        ])?;
        let super::Command::Build(args) = parsed.command else {
            return Err("commande build attendue".into());
        };
        assert!(args.open);
        assert_eq!(args.output, Some(std::path::PathBuf::from("support.pdf")));
        Ok(())
    }

    #[test]
    fn pdf_build_parses_course_build_listing() -> Result<(), Box<dyn std::error::Error>> {
        let parsed =
            Cli::try_parse_from(["nemo", "build", "--list-builds", "--course", "course-ref"])?;
        let super::Command::Build(args) = parsed.command else {
            return Err("commande build attendue".into());
        };
        assert!(args.list_builds);
        assert_eq!(args.course.as_deref(), Some("course-ref"));
        assert!(args.session.is_none());
        Ok(())
    }

    #[test]
    fn build_catalog_lists_outputs_by_course() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let app = nemo_app::NemoApp::initialize(directory.path().join("vault"), None)?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Cours avec builds", None)?;
        let course_id = course.id.to_string();
        let output = directory.path().join("cours.pdf");
        std::fs::write(&output, b"%PDF-1.7\n")?;
        let record = PdfBuildCatalogRecord {
            schema_version: 1,
            artifact_kind: "nemo_build".to_owned(),
            course_id: course_id.clone(),
            course_title: course.name,
            session_id: "session-id".to_owned(),
            session_title: "Séance 1".to_owned(),
            format: "pdf".to_owned(),
            output_path: output.canonicalize()?.display().to_string(),
            manifest_path: None,
            digest_run_reference: "run-ref".to_owned(),
            review_revision: 1,
            profile: "understanding".to_owned(),
            detail_level: "standard".to_owned(),
            generated_at: "2026-11-23T12:00:00+01:00".to_owned(),
        };
        let course_directory =
            std::path::PathBuf::from(super::PDF_BUILD_CATALOG_DIRECTORY).join(&course_id);
        app.vault().ensure_directory(&course_directory)?;
        app.vault()
            .write_atomic(course_directory.join("fixture.json"), &serde_json::to_vec(&record)?)?;

        let records = list_pdf_builds(&app, &course_id)?;
        assert_eq!(records, vec![record]);
        assert!(build_file_exists(&records[0].output_path)?);
        assert!(
            super::open_command(std::path::Path::new(&records[0].output_path))
                .starts_with("nemo open ")
        );
        Ok(())
    }

    #[test]
    fn typst_build_parses_output_and_theme_file() -> Result<(), Box<dyn std::error::Error>> {
        let parsed = Cli::try_parse_from([
            "nemo",
            "build",
            "session-ref",
            "--format",
            "typst",
            "--output",
            "support.typ",
            "--theme-file",
            "theme.toml",
        ])?;
        let super::Command::Build(args) = parsed.command else {
            return Err("commande build attendue".into());
        };
        assert!(matches!(args.format, super::PdfBuildFormat::Typst));
        assert_eq!(args.output, Some(std::path::PathBuf::from("support.typ")));
        assert_eq!(args.theme_file, Some(std::path::PathBuf::from("theme.toml")));
        assert!(!args.list_elements);
        assert!(!args.open);
        Ok(())
    }

    #[test]
    fn pdf_build_and_theme_commands_parse() -> Result<(), Box<dyn std::error::Error>> {
        let parsed = Cli::try_parse_from([
            "nemo",
            "build",
            "session-ref",
            "--format",
            "pdf",
            "--theme",
            "academic",
            "--output",
            "support.pdf",
        ])?;
        let super::Command::Build(args) = parsed.command else {
            return Err("commande build attendue".into());
        };
        assert_eq!(args.theme.as_deref(), Some("academic"));
        assert_eq!(args.output, Some(std::path::PathBuf::from("support.pdf")));
        assert!(!args.list_elements);

        let list = Cli::try_parse_from(["nemo", "pdf", "theme", "list"])?;
        assert!(matches!(
            list.command,
            super::Command::Pdf {
                command: super::PdfCommand::Theme { command: super::PdfThemeCommand::List }
            }
        ));
        let init = Cli::try_parse_from(["nemo", "pdf", "theme", "init", "academic"])?;
        assert!(matches!(
            init.command,
            super::Command::Pdf {
                command: super::PdfCommand::Theme { command: super::PdfThemeCommand::Init { .. } }
            }
        ));
        Ok(())
    }

    #[test]
    fn pdf_theme_file_is_bounded_and_validated() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("theme.toml");
        let serialized = toml::to_string(&PdfTheme::default())?;
        std::fs::write(&path, &serialized)?;
        assert_eq!(super::read_pdf_theme_file(&path)?, PdfTheme::default());

        std::fs::write(&path, "[theme]\nname = 'bad'\nversion = 2\n")?;
        assert!(super::read_pdf_theme_file(&path).is_err());
        Ok(())
    }

    #[test]
    fn digest_commands_allow_the_current_context_to_supply_the_session()
    -> Result<(), Box<dyn std::error::Error>> {
        let prepare = Cli::try_parse_from(["nemo", "digest", "prepare"])?;
        assert!(matches!(
            prepare.command,
            super::Command::Digest {
                command: super::DigestCommand::Prepare(super::DigestPrepareArgs {
                    session: None,
                    ..
                })
            }
        ));
        let run = Cli::try_parse_from(["nemo", "digest", "run", "--provider", "local"])?;
        assert!(matches!(
            run.command,
            super::Command::Digest {
                command: super::DigestCommand::Run(super::DigestRunArgs { session: None, .. })
            }
        ));
        Ok(())
    }

    #[test]
    fn defaults_and_context_commands_parse_separately() -> Result<(), Box<dyn std::error::Error>> {
        let set = Cli::try_parse_from([
            "nemo",
            "config",
            "defaults",
            "set",
            "digest.provider",
            "gemini-main",
        ])?;
        assert!(matches!(
            set.command,
            super::Command::Config {
                command: super::ConfigCommand::Defaults {
                    command: super::DefaultsCommand::Set { .. }
                }
            }
        ));
        let clear_defaults = Cli::try_parse_from(["nemo", "config", "defaults", "reset"])?;
        assert!(matches!(
            clear_defaults.command,
            super::Command::Config {
                command: super::ConfigCommand::Defaults {
                    command: super::DefaultsCommand::Reset { key: None }
                }
            }
        ));
        let show_context = Cli::try_parse_from(["nemo", "context", "show"])?;
        assert!(matches!(
            show_context.command,
            super::Command::Context { command: super::ContextCommand::Show }
        ));
        let clear_context = Cli::try_parse_from(["nemo", "context", "clear"])?;
        assert!(matches!(
            clear_context.command,
            super::Command::Context { command: super::ContextCommand::Clear }
        ));
        Ok(())
    }

    #[test]
    fn review_commands_parse_show_approve_reject_edit_and_adopt()
    -> Result<(), Box<dyn std::error::Error>> {
        let show = Cli::try_parse_from(["nemo", "review", "01a1b163fd385b85"])?;
        let super::Command::Review(args) = show.command else {
            return Err("commande review attendue".into());
        };
        assert!(args.action.is_none());

        let approve =
            Cli::try_parse_from(["nemo", "review", "run-ref", "approve", "definition-1"])?;
        assert!(matches!(
            approve.command,
            super::Command::Review(super::ReviewArgs {
                action: Some(super::ReviewAction::Approve { .. }),
                ..
            })
        ));

        let reject = Cli::try_parse_from([
            "nemo",
            "review",
            "run-ref",
            "reject",
            "definition-1",
            "--reason",
            "non conforme",
        ])?;
        let super::Command::Review(super::ReviewArgs {
            action: Some(super::ReviewAction::Reject { reason, .. }),
            ..
        }) = reject.command
        else {
            return Err("commande review reject attendue".into());
        };
        assert_eq!(reason.as_deref(), Some("non conforme"));

        let edit = Cli::try_parse_from([
            "nemo",
            "review",
            "run-ref",
            "edit",
            "definition-1",
            "--content",
            "Texte corrigé",
        ])?;
        assert!(matches!(
            edit.command,
            super::Command::Review(super::ReviewArgs {
                action: Some(super::ReviewAction::Edit { .. }),
                ..
            })
        ));
        let formula_edit = Cli::try_parse_from([
            "nemo",
            "review",
            "run-ref",
            "edit",
            "formula-1",
            "--latex",
            r"\beta_0 + \beta_1 x",
            "--explanation",
            "Explication corrigée",
        ])?;
        assert!(matches!(
            formula_edit.command,
            super::Command::Review(super::ReviewArgs {
                action: Some(super::ReviewAction::Edit {
                    content: None,
                    latex: Some(_),
                    explanation: Some(_),
                    ..
                }),
                ..
            })
        ));

        let adopt = Cli::try_parse_from(["nemo", "review", "run-ref", "adopt"])?;
        assert!(matches!(
            adopt.command,
            super::Command::Review(super::ReviewArgs {
                action: Some(super::ReviewAction::Adopt),
                ..
            })
        ));
        Ok(())
    }

    #[test]
    fn runs_diff_parses_single_run_reference() -> Result<(), Box<dyn std::error::Error>> {
        let parsed = Cli::try_parse_from(["nemo", "runs", "diff", "run-ref"])?;
        assert!(matches!(
            parsed.command,
            super::Command::Runs {
                command: super::RunsCommand::Diff { reference }
            } if reference == "run-ref"
        ));
        Ok(())
    }

    #[test]
    fn iterative_review_commands_parse_resume_pause_and_bulk_choice()
    -> Result<(), Box<dyn std::error::Error>> {
        let start = super::Cli::try_parse_from([
            "nemo",
            "iter",
            "start",
            "topics",
            "--session",
            "session-ref",
        ])?;
        assert!(matches!(
            start.command,
            super::Command::Iter { command: Some(super::IterCommand::Start { .. }) }
        ));
        let pause = super::Cli::try_parse_from(["nemo", "iter", "pause"])?;
        assert!(matches!(
            pause.command,
            super::Command::Iter { command: Some(super::IterCommand::Pause) }
        ));
        let all = super::Cli::try_parse_from(["nemo", "iter", "all", "accept"])?;
        assert!(
            matches!(all.command, super::Command::Iter { command: Some(super::IterCommand::All { option }) } if option == "accept")
        );
        let digest =
            super::Cli::try_parse_from(["nemo", "iter", "start", "digest", "--run", "run-1"])?;
        assert!(
            matches!(digest.command, super::Command::Iter { command: Some(super::IterCommand::Start { kind, run: Some(run), .. }) } if kind == "digest" && run == "run-1")
        );
        let questions =
            super::Cli::try_parse_from(["nemo", "iter", "start", "questions", "--course", "ml"])?;
        assert!(
            matches!(questions.command, super::Command::Iter { command: Some(super::IterCommand::Start { kind, course: Some(course), session: None, run: None }) } if kind == "questions" && course == "ml")
        );
        let response =
            super::Cli::try_parse_from(["nemo", "iter", "respond", "item-1", "Explication utile"])?;
        assert!(
            matches!(response.command, super::Command::Iter { command: Some(super::IterCommand::Respond { item, text }) } if item == "item-1" && text == "Explication utile")
        );
        let history = super::Cli::try_parse_from(["nemo", "iter", "history", "--limit", "15"])?;
        assert!(matches!(
            history.command,
            super::Command::Iter { command: Some(super::IterCommand::History { limit: 15 }) }
        ));
        Ok(())
    }

    #[test]
    fn question_commands_parse_crud_and_version_workflow() -> Result<(), Box<dyn std::error::Error>>
    {
        let generate = Cli::try_parse_from([
            "nemo",
            "questions",
            "generate",
            "--run",
            "run-ref",
            "--topic",
            "topic-ref",
            "--max-questions",
            "12",
        ])?;
        assert!(matches!(
            generate.command,
            super::Command::Questions {
                command: super::QuestionsCommand::Generate(super::QuestionGenerateArgs {
                    run,
                    topics,
                    max_questions,
                    ..
                })
            } if run == "run-ref" && topics == ["topic-ref"] && max_questions == Some(12)
        ));
        assert_eq!(
            super::effective_default_value(
                &nemo_llm::DefaultsRegistry::default(),
                "question_generation.max_questions"
            )?,
            "50"
        );

        let new = Cli::try_parse_from([
            "nemo",
            "questions",
            "new",
            "--input",
            "question.json",
            "--course",
            "ml",
        ])?;
        assert!(matches!(new.command, super::Command::Questions {
            command: super::QuestionsCommand::New(super::QuestionCreateArgs { course: Some(course), .. })
        } if course == "ml"));

        let list = Cli::try_parse_from([
            "nemo",
            "questions",
            "list",
            "--state",
            "active",
            "--limit",
            "25",
        ])?;
        assert!(matches!(list.command, super::Command::Questions {
            command: super::QuestionsCommand::List(super::QuestionListArgs { state: Some(state), limit: 25, .. })
        } if state == "active"));

        let show = Cli::try_parse_from(["nemo", "questions", "show", "question-ref"])?;
        assert!(
            matches!(show.command, super::Command::Questions { command: super::QuestionsCommand::Show { reference, .. } } if reference == "question-ref")
        );

        let revise = Cli::try_parse_from([
            "nemo",
            "questions",
            "revise",
            "question-ref",
            "--input",
            "revised.json",
        ])?;
        assert!(matches!(revise.command, super::Command::Questions {
            command: super::QuestionsCommand::Revise(super::QuestionReviseArgs { reference, .. })
        } if reference == "question-ref"));

        let archive =
            Cli::try_parse_from(["nemo", "questions", "archive", "question-ref", "--yes"])?;
        assert!(matches!(archive.command, super::Command::Questions {
            command: super::QuestionsCommand::Archive { reference, .. }
        } if reference == "question-ref"));
        Ok(())
    }

    #[test]
    fn question_input_reader_validates_json_and_refuses_symlinks()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("question.json");
        let input = serde_json::json!({
            "question_type": "single_choice",
            "prompt": "Quelle option est correcte ?",
            "options": [
                {"key": "a", "text": "A", "is_correct": true},
                {"key": "b", "text": "B", "is_correct": false}
            ],
            "explanation": "La première option est correcte.",
            "topic_ids": ["00000000-0000-7000-8000-000000000001"],
            "evidence": [{
                "material_id": "00000000-0000-7000-8000-000000000002",
                "page_number": 1
            }]
        });
        std::fs::write(&path, serde_json::to_vec(&input)?)?;
        let payload = super::read_question_payload(&path)?;
        assert_eq!(payload.correct_option_ids, vec!["a"]);

        let oversized_path = directory.path().join("oversized-question.json");
        let oversized_len = usize::try_from(super::MAX_QUESTION_INPUT_BYTES + 1)?;
        std::fs::write(&oversized_path, vec![b' '; oversized_len])?;
        assert!(super::read_question_payload(&oversized_path).is_err());

        #[cfg(unix)]
        {
            let link = directory.path().join("question-link.json");
            std::os::unix::fs::symlink(&path, &link)?;
            assert!(super::read_question_payload(&link).is_err());
        }
        Ok(())
    }

    #[test]
    fn question_input_file_builds_derived_correct_option_ids()
    -> Result<(), Box<dyn std::error::Error>> {
        let input = super::QuestionInputFile {
            question_type: QuestionType::SingleChoice,
            prompt: "Quelle option est correcte ?".to_owned(),
            options: vec![
                QuestionOption::new("a", "A", true)?,
                QuestionOption::new("b", "B", false)?,
            ],
            explanation: "La première option est correcte.".to_owned(),
            topic_ids: vec![TopicId::new()],
            evidence: vec![QuestionEvidence::new(MaterialId::new(), Some(1), None, None, None)?],
        };
        let payload = input.into_payload()?;
        assert_eq!(payload.correct_option_ids, vec!["a"]);
        assert!(payload.validate().is_ok());
        Ok(())
    }

    #[test]
    fn topic_commands_parse_taxonomy_and_target_contracts() -> Result<(), Box<dyn std::error::Error>>
    {
        let new = Cli::try_parse_from([
            "nemo",
            "topics",
            "new",
            "Régularisation",
            "--course",
            "ml",
            "--alias",
            "penalty",
            "--alias",
            "regularization",
            "--description",
            "Contrôle de complexité",
        ])?;
        let super::Command::Topics { command: super::TopicsCommand::New(args) } = new.command
        else {
            return Err("topics new attendu".into());
        };
        assert_eq!(args.name, "Régularisation");
        assert_eq!(args.course.as_deref(), Some("ml"));
        assert_eq!(args.aliases, vec!["penalty", "regularization"]);

        let relate = Cli::try_parse_from([
            "nemo",
            "topics",
            "relate",
            "regularisation",
            "validation",
            "--kind",
            "related_to",
        ])?;
        let kind = match relate.command {
            super::Command::Topics { command: super::TopicsCommand::Relate { kind, .. } } => kind,
            _ => return Err("topics relate attendu".into()),
        };
        assert_eq!(kind, "related_to");

        let attach = Cli::try_parse_from([
            "nemo",
            "topics",
            "attach",
            "regularisation",
            "--session",
            "session-ref",
        ])?;
        assert!(matches!(
            attach.command,
            super::Command::Topics {
                command: super::TopicsCommand::Attach(super::TopicTargetArgs {
                    session: Some(_),
                    material: None,
                    ..
                })
            }
        ));
        let detach = Cli::try_parse_from([
            "nemo",
            "topics",
            "detach",
            "regularisation",
            "--material",
            "material-ref",
        ])?;
        assert!(matches!(
            detach.command,
            super::Command::Topics {
                command: super::TopicsCommand::Detach(super::TopicTargetArgs {
                    session: None,
                    material: Some(_),
                    ..
                })
            }
        ));
        let attach_from_context =
            Cli::try_parse_from(["nemo", "topics", "attach", "regularisation"])?;
        assert!(matches!(
            attach_from_context.command,
            super::Command::Topics {
                command: super::TopicsCommand::Attach(super::TopicTargetArgs {
                    session: None,
                    material: None,
                    ..
                })
            }
        ));
        assert!(
            Cli::try_parse_from([
                "nemo",
                "topics",
                "attach",
                "regularisation",
                "--session",
                "s",
                "--material",
                "m"
            ])
            .is_err()
        );
        let suggest = Cli::try_parse_from([
            "nemo",
            "topics",
            "suggest",
            "session-ref",
            "--provider",
            "local",
            "--model",
            "gemma4:e2b",
        ])?;
        assert!(matches!(
            suggest.command,
            super::Command::Topics { command: super::TopicsCommand::Suggest { .. } }
        ));
        let suggest_from_context = Cli::try_parse_from(["nemo", "topics", "suggest"])?;
        assert!(matches!(
            suggest_from_context.command,
            super::Command::Topics { command: super::TopicsCommand::Suggest { session: None, .. } }
        ));
        let list = Cli::try_parse_from(["nemo", "topics", "suggestions", "--state", "pending"])?;
        assert!(matches!(
            list.command,
            super::Command::Topics { command: super::TopicsCommand::Suggestions { .. } }
        ));
        assert!(matches!(
            Cli::try_parse_from(["nemo", "topics", "accept", "suggestion-ref"])?.command,
            super::Command::Topics { command: super::TopicsCommand::Accept { .. } }
        ));
        assert!(matches!(
            Cli::try_parse_from(["nemo", "topics", "reject", "suggestion-ref"])?.command,
            super::Command::Topics { command: super::TopicsCommand::Reject { .. } }
        ));
        Ok(())
    }

    #[test]
    fn transcript_show_parses_format_and_output_options() -> Result<(), Box<dyn std::error::Error>>
    {
        let parsed = Cli::try_parse_from([
            "nemo",
            "transcript",
            "show",
            "job-ref",
            "run-ref",
            "--format",
            "srt",
            "--output",
            "/tmp/course.srt",
            "--open",
        ])?;
        let super::Command::Transcript { command: super::TranscriptCommand::Show(args) } =
            parsed.command
        else {
            return Err("commande transcript show attendue".into());
        };
        assert!(matches!(args.format, super::TranscriptFormat::Srt));
        assert_eq!(args.output, Some(std::path::PathBuf::from("/tmp/course.srt")));
        assert!(args.open);
        Ok(())
    }

    #[test]
    fn transcript_export_formats_preserve_timestamps_and_clean_segment_lines() {
        let draft = nemo_app::TranscriptionEditDraft {
            job_reference: "job-ref".to_owned(),
            run_reference: "run-ref".to_owned(),
            run_id: "run-id".to_owned(),
            material_id: "material-id".to_owned(),
            transcript_path: "derived/transcripts/run/transcript.json".to_owned(),
            transcript_sha256: "a".repeat(64),
            parent_revision_id: None,
            detected_language: Some("fr".to_owned()),
            segments: vec![nemo_app::TranscriptionSegmentEdit {
                start_ms: 1_250,
                end_ms: 2_480,
                text: "Bonjour\n tout le monde".to_owned(),
                speaker_label: Some("Professeur".to_owned()),
                confidence: Some(0.9),
            }],
        };
        let srt = match super::render_transcript(&draft, super::TranscriptFormat::Srt) {
            Ok(value) => value,
            Err(error) => panic!("format SRT valide attendu : {error}"),
        };
        assert!(srt.contains("00:00:01,250 --> 00:00:02,480"));
        assert!(srt.contains("[Professeur] Bonjour tout le monde"));

        let vtt = match super::render_transcript(&draft, super::TranscriptFormat::Vtt) {
            Ok(value) => value,
            Err(error) => panic!("format VTT valide attendu : {error}"),
        };
        assert!(vtt.starts_with("WEBVTT\n\n"));
        assert!(vtt.contains("00:00:01.250 --> 00:00:02.480"));

        let text = match super::render_transcript(&draft, super::TranscriptFormat::Text) {
            Ok(value) => value,
            Err(error) => panic!("format texte valide attendu : {error}"),
        };
        assert!(text.contains("Langue : fr"));
        assert!(text.contains("[00:00:01.250 → 00:00:02.480] [Professeur] Bonjour tout le monde"));
    }

    #[test]
    fn transcript_export_refuses_to_overwrite_an_existing_file()
    -> Result<(), Box<dyn std::error::Error>> {
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos();
        let directory = std::env::temp_dir().join(format!("nemo-transcript-export-test-{nonce}"));
        std::fs::create_dir(&directory)?;
        let path = directory.join("transcript.txt");
        super::write_new_export(&path, b"premier export")?;
        let second = super::write_new_export(&path, b"ne doit pas remplacer le premier");
        assert!(second.is_err());
        assert_eq!(std::fs::read(&path)?, b"premier export");
        std::fs::remove_dir_all(directory)?;
        Ok(())
    }

    #[test]
    fn restore_command_requires_source_destination_and_parses_dry_run()
    -> Result<(), Box<dyn std::error::Error>> {
        let dry_run = Cli::try_parse_from([
            "nemo",
            "restore",
            "/media/backup-snapshot",
            "--to",
            "/tmp/nemo-restored",
            "--dry-run",
        ])?;
        assert!(matches!(
            dry_run.command,
            super::Command::Restore(super::RestoreArgs { backup_path, destination, dry_run: true })
                if backup_path.as_path() == std::path::Path::new("/media/backup-snapshot")
                    && destination.as_path() == std::path::Path::new("/tmp/nemo-restored")
        ));
        assert!(Cli::try_parse_from(["nemo", "restore", "/media/backup-snapshot"]).is_err());
        Ok(())
    }

    #[test]
    fn backup_command_parses_creation_catalogue_and_targeted_verification()
    -> Result<(), Box<dyn std::error::Error>> {
        let backup = Cli::try_parse_from([
            "nemo",
            "--vault",
            "/tmp/nemo-vault",
            "backup",
            "--exclude-media",
            "--verify",
        ])?;
        let super::Command::Backup(args) = backup.command else {
            return Err("commande backup attendue".into());
        };
        assert!(args.exclude_media);
        assert!(args.verify);
        assert!(args.command.is_none());

        let default_backup = Cli::try_parse_from(["nemo", "backup"])?;
        let super::Command::Backup(args) = default_backup.command else {
            return Err("commande backup attendue".into());
        };
        assert!(!args.exclude_media);
        assert!(!args.verify);
        assert!(args.command.is_none());

        let list = Cli::try_parse_from(["nemo", "backup", "list"])?;
        assert!(matches!(
            list.command,
            super::Command::Backup(super::BackupArgs {
                command: Some(super::BackupCommand::List),
                ..
            })
        ));

        let verify = Cli::try_parse_from(["nemo", "backup", "verify", "01a2b3c4"])?;
        assert!(matches!(
            verify.command,
            super::Command::Backup(super::BackupArgs {
                command: Some(super::BackupCommand::Verify { reference }),
                ..
            }) if reference == "01a2b3c4"
        ));
        Ok(())
    }

    #[test]
    fn jobs_subcommands_parse_contract_options() -> Result<(), Box<dyn std::error::Error>> {
        let list = Cli::try_parse_from([
            "nemo",
            "--vault",
            "/tmp/nemo-vault",
            "jobs",
            "list",
            "--state",
            "failed",
            "--limit",
            "10",
        ])?;
        assert!(matches!(
            list.command,
            super::Command::Jobs { command: super::JobsCommand::List(_) }
        ));

        let retry = Cli::try_parse_from(["nemo", "jobs", "retry", "01a1b163fd385b85"])?;
        assert!(matches!(
            retry.command,
            super::Command::Jobs { command: super::JobsCommand::Retry { .. } }
        ));

        let devices = Cli::try_parse_from(["nemo", "audio", "devices"])?;
        assert!(matches!(
            devices.command,
            super::Command::Audio { command: super::AudioCommand::Devices }
        ));

        let json_devices = Cli::try_parse_from(["nemo", "--json", "audio", "devices"])?;
        assert!(json_devices.json);
        assert!(matches!(
            json_devices.command,
            super::Command::Audio { command: super::AudioCommand::Devices }
        ));

        let inspect = Cli::try_parse_from(["nemo", "audio", "inspect", "01a1b163fd385b85"])?;
        assert!(matches!(
            inspect.command,
            super::Command::Audio { command: super::AudioCommand::Inspect { .. } }
        ));

        let normalize = Cli::try_parse_from(["nemo", "audio", "normalize", "01a1b163fd385b85"])?;
        assert!(matches!(
            normalize.command,
            super::Command::Audio { command: super::AudioCommand::Normalize { .. } }
        ));

        let play_original = Cli::try_parse_from(["nemo", "audio", "play", "01a1b163fd385b85"])?;
        assert!(matches!(
            play_original.command,
            super::Command::Audio { command: super::AudioCommand::Play { normalized: false, .. } }
        ));
        let play_normalized =
            Cli::try_parse_from(["nemo", "audio", "play", "01a1b163fd385b85", "--normalized"])?;
        assert!(matches!(
            play_normalized.command,
            super::Command::Audio { command: super::AudioCommand::Play { normalized: true, .. } }
        ));

        let transcribe = Cli::try_parse_from([
            "nemo",
            "transcribe",
            "01a1b163fd385b85",
            "--model",
            "/models/ggml-small-q5_1.bin",
            "--language",
            "fr",
            "--threads",
            "4",
            "--prompt",
            "Cours de sécurité réseau",
            "--lexicon",
            "/tmp/nemo-lexicon.txt",
        ])?;
        let super::Command::Transcribe(args) = transcribe.command else {
            return Err("commande transcribe attendue".into());
        };
        assert_eq!(args.prompt.as_deref(), Some("Cours de sécurité réseau"));
        assert_eq!(args.lexicon, Some(std::path::PathBuf::from("/tmp/nemo-lexicon.txt")));

        let edit = Cli::try_parse_from([
            "nemo",
            "transcript",
            "edit",
            "01a1b163fd385b85",
            "01a1b163fd385b86",
            "--editor",
            "/usr/bin/nano",
        ])?;
        let super::Command::Transcript { command: super::TranscriptCommand::Edit(args) } =
            edit.command
        else {
            return Err("commande transcript edit attendue".into());
        };
        assert_eq!(args.reference, "01a1b163fd385b85");
        assert_eq!(args.legacy_run_reference.as_deref(), Some("01a1b163fd385b86"));
        assert_eq!(args.editor, Some(std::path::PathBuf::from("/usr/bin/nano")));
        let by_material = Cli::try_parse_from([
            "nemo",
            "transcript",
            "edit",
            "01a1b163fd385b85",
            "--editor",
            "/usr/bin/nano",
        ])?;
        let super::Command::Transcript { command: super::TranscriptCommand::Edit(args) } =
            by_material.command
        else {
            return Err("commande transcript edit par ressource attendue".into());
        };
        assert_eq!(args.reference, "01a1b163fd385b85");
        assert_eq!(args.legacy_run_reference, None);
        Ok(())
    }
}
