use clap::{Args, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
pub(crate) enum DigestCommand {
    /// Prépare les documents et transcriptions approuvées ; aucun LLM n'est appelé.
    Prepare(DigestPrepareArgs),
    /// Plan à blanc du moteur nemo-ai : mode, budgets et unités Map, sans appel fournisseur.
    Plan(DigestPlanArgs),
    /// Estime les jetons d'entrée et de sortie du run, sans appel fournisseur.
    Estimate(DigestEstimateArgs),
    /// Génère un digest à relire ; reprend un run incomplet ou réutilise un run terminé
    /// aux mêmes entrées (`--recompute`, `--resume`, `--abandon` pour décider autrement).
    Run(DigestRunArgs),
    /// Reprend un run Digest échoué ou interrompu : seules les étapes non validées sont rejouées.
    Resume(DigestResumeArgs),
    /// Liste, inspecte et sélectionne les runs Digest (reprenables, à vérifier ou valides).
    Runs {
        #[command(subcommand)]
        command: DigestRunsCommand,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum AiCommand {
    /// Liste les opérations du moteur nemo-ai du vault, les plus récentes d'abord.
    List {
        /// Type d'opération : digest, digest_source_questions, digest_enrichment,
        /// question_drafts, topic_suggestions…
        #[arg(long = "type")]
        operation_type: Option<String>,
        /// Nombre maximal d'opérations affichées
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Inspecte une opération : état, rapport et unités validées (checkpoints).
    Show {
        /// Identifiant complet ou référence courte de l'opération (voir `nemo ai list`)
        operation_id: String,
    },
    /// Consommation enregistrée par nemo-ai (tous vaults), avec filtres et regroupement.
    Usage(AiUsageArgs),
    /// Pauses (cooldowns) actives des profils après des erreurs transitoires répétées.
    Cooldowns {
        #[command(subcommand)]
        command: Option<AiCooldownCommand>,
    },
}

/// Gestion des cooldowns partagés par tous les vaults.
#[derive(Debug, Subcommand)]
pub(crate) enum AiCooldownCommand {
    /// Liste les cooldowns actifs (comportement par défaut).
    List,
    /// Lève le cooldown d'un profil, ou de tous avec `--all` ; les quotas ne sont pas touchés.
    Clear {
        /// Identifiant du profil fournisseur
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        profile: Option<String>,
        /// Lève tous les cooldowns actifs.
        #[arg(long)]
        all: bool,
    },
}

/// Regroupement des agrégats d'usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum AiUsageBy {
    Profile,
    Kind,
    Model,
    Capability,
    Operation,
    Day,
}

#[derive(Debug, Args)]
pub(crate) struct AiUsageArgs {
    /// Fenêtre en jours, jusqu'à maintenant ; défaut : tout l'historique.
    #[arg(long, value_name = "DAYS")]
    pub(crate) days: Option<u32>,
    /// Une opération précise (toutes ses exécutions et reprises).
    #[arg(long)]
    pub(crate) operation: Option<String>,
    /// Type d'opération (digest, question_drafts…).
    #[arg(long = "type")]
    pub(crate) operation_type: Option<String>,
    /// Profil fournisseur.
    #[arg(long)]
    pub(crate) provider: Option<String>,
    /// Modèle.
    #[arg(long)]
    pub(crate) model: Option<String>,
    /// Regroupe les totaux par profil, type de fournisseur, modèle, capacité, type d'opération
    /// (digest, question_drafts...) ou jour UTC (le jour d'un appel se compte à minuit UTC, pas
    /// à l'heure du coffre).
    #[arg(long, value_enum)]
    pub(crate) by: Option<AiUsageBy>,
}

#[derive(Debug, Args)]
pub(crate) struct DigestPlanArgs {
    /// Référence de séance ; sinon contexte courant ou séance unique du contexte.
    pub(crate) session: Option<String>,
    /// Détaille chaque unité Map (éléments regroupés, jetons estimés).
    #[arg(long)]
    pub(crate) explain: bool,
    /// Profil fournisseur à inspecter ; défaut : fournisseur digest sélectionné.
    #[arg(long)]
    pub(crate) provider: Option<String>,
    /// Modèle attendu ; doit correspondre à celui du profil (un autre modèle exige son propre profil).
    #[arg(long)]
    pub(crate) model: Option<String>,
    /// Niveau de détail planifié : concise, standard ou detailed ; défaut global Nemo.
    #[arg(long, value_parser = ["concise", "standard", "detailed"])]
    pub(crate) detail_level: Option<String>,
    /// Paquet préparé facultatif ; défaut : dernier paquet de la séance.
    #[arg(long)]
    pub(crate) packet: Option<String>,
    /// Consigne ponctuelle qui complète le prompt Nemo.
    #[arg(long, conflicts_with = "instructions_file")]
    pub(crate) instructions: Option<String>,
    /// Fichier UTF-8 contenant la consigne ponctuelle (maximum 16 KiB).
    #[arg(long, value_name = "FILE", conflicts_with = "instructions")]
    pub(crate) instructions_file: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub(crate) struct DigestEstimateArgs {
    /// Référence de séance ; sinon contexte courant ou séance unique du contexte.
    pub(crate) session: Option<String>,
    /// Profil fournisseur à estimer ; défaut : fournisseur digest sélectionné.
    #[arg(long)]
    pub(crate) provider: Option<String>,
    /// Modèle attendu ; doit correspondre à celui du profil (un autre modèle exige son propre profil).
    #[arg(long)]
    pub(crate) model: Option<String>,
    /// Niveau de détail planifié : concise, standard ou detailed ; défaut global Nemo.
    #[arg(long, value_parser = ["concise", "standard", "detailed"])]
    pub(crate) detail_level: Option<String>,
    /// Paquet préparé facultatif ; défaut : dernier paquet de la séance.
    #[arg(long)]
    pub(crate) packet: Option<String>,
    /// Consigne ponctuelle qui complète le prompt Nemo.
    #[arg(long, conflicts_with = "instructions_file")]
    pub(crate) instructions: Option<String>,
    /// Fichier UTF-8 contenant la consigne ponctuelle (maximum 16 KiB).
    #[arg(long, value_name = "FILE", conflicts_with = "instructions")]
    pub(crate) instructions_file: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum DigestRunsCommand {
    /// Liste les derniers runs Digest reprenables ou nécessitant une vérification.
    List {
        /// Nombre maximal de runs affichés
        #[arg(long, default_value_t = nemo_config::defaults().cli.digest_runs_limit)]
        limit: usize,
    },
    /// Affiche le diagnostic d'un run : étapes, budgets, usage IA enregistré et opération nemo-ai.
    Show {
        /// Référence du run Digest (identifiant complet ou court)
        run_ref: String,
        /// Limite l'affichage au profil, au modèle, au mode et au rapport de budget
        #[arg(long)]
        budget: bool,
    },
    /// Sélectionne un run digest précis ou le dernier run valide d'une séance.
    Select {
        /// Référence de séance ; sinon contexte courant ou séance unique du contexte
        #[arg(long)]
        session: Option<String>,
        /// Run Digest à sélectionner ; absent, le dernier run valide de la séance
        #[arg(long)]
        run: Option<String>,
    },
}

#[derive(Debug, Args)]
pub(crate) struct DigestResumeArgs {
    /// Référence courte ou complète du run Digest échoué ou interrompu.
    pub(crate) run_reference: String,
    /// Désactive les fournisseurs alternatifs ; les tentatives du profil principal restent actives.
    #[arg(long = "no-fallback", visible_alias = "primary-only")]
    pub(crate) no_fallback: bool,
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
    /// Compaction des extraits : auto (compaction IA la plus récente de chaque extrait,
    /// sinon normalisation), normalisation, nettoyage ou condensation ; défaut : `digest.compaction`.
    #[arg(long, value_parser = ["auto", "normalisation", "nettoyage", "condensation"])]
    pub(crate) compaction: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct DigestRunArgs {
    /// Référence de séance ; sinon contexte courant ou séance unique du contexte.
    pub(crate) session: Option<String>,
    /// Identifiant du profil dans `nemo config providers`; défaut : profil sélectionné.
    #[arg(long)]
    pub(crate) provider: Option<String>,
    /// Modèle attendu ; doit correspondre à celui du profil (un autre modèle exige son propre profil).
    #[arg(long)]
    pub(crate) model: Option<String>,
    /// Niveau de détail : concise, standard ou detailed ; défaut global Nemo.
    #[arg(long, value_parser = ["concise", "standard", "detailed"])]
    pub(crate) detail_level: Option<String>,
    /// Référence complète ou courte du paquet préparé ; défaut : paquet actif (le dernier choisi par `digest prepare`).
    #[arg(long = "packet")]
    pub(crate) packet_reference: Option<String>,
    /// Consigne ponctuelle qui complète le prompt Nemo.
    #[arg(long, conflicts_with = "instructions_file")]
    pub(crate) instructions: Option<String>,
    /// Fichier UTF-8 contenant la consigne ponctuelle (maximum 16 KiB).
    #[arg(long, value_name = "FILE", conflicts_with = "instructions")]
    pub(crate) instructions_file: Option<PathBuf>,
    /// Désactive les fournisseurs alternatifs ; les tentatives du profil principal restent actives.
    #[arg(long = "no-fallback", visible_alias = "primary-only")]
    pub(crate) no_fallback: bool,
    /// Recalcule entièrement, même si un run terminé existe aux mêmes entrées.
    #[arg(long, conflicts_with_all = ["abandon", "resume"])]
    pub(crate) recompute: bool,
    /// Abandonne les runs incomplets de la séance, puis recalcule sur les entrées actuelles.
    #[arg(long, conflicts_with = "resume")]
    pub(crate) abandon: bool,
    /// Reprend ce run incomplet avec ses entrées, son profil et son modèle d'origine ; si les limites du modèle ont changé, aucune étape validée n'est réutilisable et tout est rejoué.
    #[arg(
        long,
        value_name = "RUN",
        conflicts_with_all = ["provider", "model", "detail_level", "packet_reference", "instructions", "instructions_file", "enrich", "no_enrich"]
    )]
    pub(crate) resume: Option<String>,
    /// Ajoute des compléments pédagogiques hors sources, marqués et à revoir
    /// (default `digest.enrichment`).
    #[arg(long, conflicts_with = "no_enrich")]
    pub(crate) enrich: bool,
    /// Désactive l'enrichissement même si le default `digest.enrichment` l'active.
    #[arg(long = "no-enrich")]
    pub(crate) no_enrich: bool,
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
    Approve {
        /// Identifiant exact de l'élément dans le digest du run
        item_id: String,
    },
    /// Rejette un élément avec un motif conservé dans l'historique.
    Reject {
        /// Identifiant exact de l'élément dans le digest du run
        item_id: String,
        /// Motif du rejet (2 000 caractères max) ; défaut : « rejeté lors de la revue humaine »
        #[arg(long)]
        reason: Option<String>,
    },
    /// Corrige le contenu, le LaTeX et/ou l'explication ; l'élément repasse en attente.
    Edit {
        /// Identifiant exact de l'élément dans le digest du run
        item_id: String,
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
