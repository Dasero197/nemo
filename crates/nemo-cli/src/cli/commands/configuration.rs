use super::system::StatusArgs;
use clap::{Args, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
pub(crate) enum ConfigCommand {
    Show,
    /// Configure le moteur local, le modèle et les profils techniques de transcription.
    Asr {
        #[command(subcommand)]
        command: AsrConfigCommand,
    },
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
#[command(rename_all = "kebab-case")]
pub(crate) enum AsrConfigCommand {
    /// Affiche la configuration ASR effective et l'état des ressources locales.
    Show,
    /// Choisit le moteur de transcription par défaut.
    Engine {
        #[command(subcommand)]
        command: AsrEngineCommand,
    },
    /// Consulte et gère les modèles ASR du catalogue.
    Model {
        #[command(subcommand)]
        command: AsrModelCommand,
    },
    /// Gère les profils techniques versionnés de transcription.
    TranscribeSet {
        #[command(subcommand)]
        command: TranscribeSetCommand,
    },
}

#[derive(Debug, Subcommand)]
#[command(rename_all = "kebab-case")]
pub(crate) enum AsrEngineCommand {
    /// Affiche le moteur par défaut et sa compatibilité avec le set actif.
    Show,
    /// Sélectionne faster-whisper ou whisper.cpp.
    Set { engine: String },
}

#[derive(Debug, Subcommand)]
#[command(rename_all = "kebab-case")]
pub(crate) enum AsrModelCommand {
    /// Liste les modèles logiques et l'état de leurs artefacts pour un moteur.
    List {
        #[arg(long)]
        engine: Option<String>,
    },
    /// Affiche les métadonnées et le chemin résolu d'un modèle.
    Show {
        model: String,
        #[arg(long)]
        engine: Option<String>,
    },
    /// Télécharge un artefact uniquement lorsque son manifeste est intégralement qualifié.
    Download {
        model: String,
        #[arg(long)]
        engine: Option<String>,
    },
    /// Vérifie la structure locale de l'artefact sans prétendre vérifier sa provenance.
    Verify {
        model: String,
        #[arg(long)]
        engine: Option<String>,
    },
    /// Supprime un artefact du cache ASR après confirmation.
    Remove {
        model: String,
        #[arg(long)]
        engine: Option<String>,
    },
    /// Définit l'identifiant logique du modèle par défaut.
    SetDefault { model: String },
}

#[derive(Debug, Subcommand)]
#[command(rename_all = "kebab-case")]
pub(crate) enum TranscribeSetCommand {
    /// Liste le profil intégré et les profils personnalisés.
    List,
    /// Affiche un profil complet.
    Show { id: String },
    /// Clone un profil existant vers un nouvel identifiant utilisateur.
    Clone { source: String, id: String },
    /// Valide un profil et sa compatibilité avec le moteur demandé ou actif.
    Validate {
        id: String,
        #[arg(long)]
        engine: Option<String>,
    },
    /// Sélectionne le profil technique par défaut.
    SetDefault { id: String },
    /// Exporte un profil vers un nouveau fichier TOML.
    Export { id: String, output: PathBuf },
    /// Importe un profil TOML sans écraser un profil existant.
    Import { input: PathBuf },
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
        /// Autorise HTTP non chiffré pour cet endpoint distant de confiance.
        #[arg(long, visible_alias = "force-http")]
        allow_insecure_http: bool,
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
    /// Supprime les identifiants de tous les profils configurés du trousseau système.
    RemoveAllCredentials,
}
