use super::system::StatusArgs;
use clap::{Args, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
pub(crate) enum ConfigCommand {
    /// Affiche la configuration du vault courant (`nemo-vault.toml`).
    Show,
    /// Configure toute la transcription : moteur, langue, moteurs locaux et moteur distant.
    Asr {
        #[command(subcommand)]
        command: AsrConfigCommand,
    },
    /// Configure la préparation audio : profil de normalisation et débruitage vocal par défaut.
    Audio {
        #[command(subcommand)]
        command: AudioConfigCommand,
    },
    /// Configure les documents PDF : thèmes Typst.
    Pdf {
        #[command(subcommand)]
        command: PdfConfigCommand,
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

/// `nemo config asr` regroupe toute la configuration de la transcription : les
/// réglages communs à tous les moteurs, puis `local` (faster-whisper,
/// whisper.cpp) et `remote` (transcription par un profil fournisseur).
#[derive(Debug, Subcommand)]
#[command(rename_all = "kebab-case")]
pub(crate) enum AsrConfigCommand {
    /// Affiche toute la configuration ASR effective : moteur, langue, moteurs locaux et distant.
    Show,
    /// Choisit le moteur de transcription par défaut.
    Engine {
        #[command(subcommand)]
        command: AsrEngineCommand,
    },
    /// Définit la langue parlée, commune à tous les moteurs.
    SetLanguage {
        /// auto (détection) ou code de langue ISO de deux ou trois lettres (fr, en…)
        language: String,
    },
    /// Configure les moteurs locaux : modèles, profils techniques, délai et exécutable.
    Local {
        #[command(subcommand)]
        command: AsrLocalCommand,
    },
    /// Configure le moteur distant : profil fournisseur et découpage de l'audio.
    Remote {
        #[command(subcommand)]
        command: AsrRemoteCommand,
    },
    /// Profil ASR d'un cours : langue, prompt et lexique propres au cours.
    CourseProfile {
        #[command(subcommand)]
        command: CourseProfileCommand,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum CourseProfileCommand {
    /// Modifie les champs fournis du profil ASR persistant d'un cours.
    Set {
        /// Cours cible ; à défaut, cours courant ou cours unique de l'année active.
        reference: Option<String>,
        /// Langue prioritaire unique du cours : auto, fr, en, pt, etc.
        #[arg(long)]
        language: Option<String>,
        /// Efface la langue du cours et rétablit l'héritage global.
        #[arg(long, conflicts_with = "language")]
        clear_language: bool,
        /// Contexte permanent du prompt initial de Whisper. Avec le set
        /// `standard`, faster-whisper ne l'applique qu'aux 30 premières
        /// secondes de parole, whisper.cpp ne le reçoit pas, et le moteur
        /// distant ne reçoit que le lexique.
        #[arg(long)]
        prompt: Option<String>,
        /// Efface le prompt permanent.
        #[arg(long, conflicts_with = "prompt")]
        clear_prompt: bool,
        /// Fichier UTF-8 contenant un terme du lexique par ligne.
        #[arg(long)]
        lexicon: Option<std::path::PathBuf>,
        /// Efface le lexique permanent.
        #[arg(long, conflicts_with = "lexicon")]
        clear_lexicon: bool,
    },
    /// Efface le profil ASR du cours explicite ou du cours courant.
    Reset {
        /// Cours cible ; à défaut, cours courant ou cours unique de l'année active.
        reference: Option<String>,
    },
}

/// `nemo config audio` : réglages de la préparation audio appliqués quand
/// `audio normalize` ou `transcribe` ne les précisent pas.
#[derive(Debug, Subcommand)]
#[command(rename_all = "kebab-case")]
pub(crate) enum AudioConfigCommand {
    /// Affiche le profil audio, le débruitage par défaut et l'état de ses ressources.
    Show,
    /// Choisit le profil de normalisation appliqué sans `--enhance`.
    SetProfile {
        /// Profil : minimal, speech ou lecture-room
        #[arg(value_enum)]
        profile: super::AudioEnhancementArg,
    },
    /// Débruitage vocal : débruiteur appliqué par défaut et réglages de chaque débruiteur.
    VoiceEnhancement {
        #[command(subcommand)]
        command: VoiceEnhancementConfigCommand,
    },
}

#[derive(Debug, Subcommand)]
#[command(rename_all = "kebab-case")]
pub(crate) enum VoiceEnhancementConfigCommand {
    /// Affiche le débruiteur par défaut et les réglages de chaque débruiteur.
    Show,
    /// Choisit le débruiteur appliqué à chaque normalisation ; none le désactive.
    Set {
        /// Débruiteur : none, rnnoise ou deep-filter
        #[arg(value_enum)]
        method: super::VoiceEnhancementChoice,
    },
    /// Règle RNNoise ; sans option, affiche ses réglages.
    Rnnoise {
        /// Modèle : std (Xiph), sh, bd, cb, lq ou mp (Gregor Richards)
        #[arg(long, value_enum)]
        model: Option<RnnoiseModelArg>,
        /// Part du signal débruité dans la sortie, de 1 à 100 %
        #[arg(long, value_name = "PERCENT", value_parser = clap::value_parser!(u8).range(1..=100))]
        mix_percent: Option<u8>,
    },
    /// Règle DeepFilterNet3 ; sans option, affiche ses réglages.
    DeepFilter {
        /// Réduction maximale du bruit, de 1 à 100 dB (100 : sans limite)
        #[arg(long, value_name = "DB", value_parser = clap::value_parser!(u8).range(1..=100))]
        attenuation_limit_db: Option<u8>,
        /// Post-filtre qui atténue davantage les trames bruitées : true ou false
        #[arg(long, value_name = "BOOL")]
        post_filter: Option<bool>,
    },
}

/// Modèle RNNoise choisi dans la configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum RnnoiseModelArg {
    Std,
    Sh,
    Bd,
    Cb,
    Lq,
    Mp,
}

impl From<RnnoiseModelArg> for nemo_core::RnnoiseModel {
    fn from(value: RnnoiseModelArg) -> Self {
        match value {
            RnnoiseModelArg::Std => Self::Std,
            RnnoiseModelArg::Sh => Self::Sh,
            RnnoiseModelArg::Bd => Self::Bd,
            RnnoiseModelArg::Cb => Self::Cb,
            RnnoiseModelArg::Lq => Self::Lq,
            RnnoiseModelArg::Mp => Self::Mp,
        }
    }
}

/// `nemo config pdf` : réglages des documents PDF.
#[derive(Debug, Subcommand)]
pub(crate) enum PdfConfigCommand {
    /// Gère les thèmes Typst stockés dans la configuration utilisateur.
    Theme {
        #[command(subcommand)]
        command: super::PdfThemeCommand,
    },
}

#[derive(Debug, Subcommand)]
#[command(rename_all = "kebab-case")]
pub(crate) enum AsrEngineCommand {
    /// Affiche le moteur par défaut et sa compatibilité avec le set actif.
    Show,
    /// Sélectionne faster-whisper, whisper.cpp ou remote.
    Set {
        /// Moteur : faster-whisper, whisper.cpp ou remote (transcription par un profil fournisseur)
        #[arg(value_parser = super::values::asr_engine())]
        engine: String,
    },
}

#[derive(Debug, Subcommand)]
#[command(rename_all = "kebab-case")]
pub(crate) enum AsrLocalCommand {
    /// Affiche la configuration des moteurs locaux et l'état du modèle par défaut.
    Show,
    /// Choisit le modèle logique par défaut des moteurs locaux.
    SetModel {
        /// Modèle logique : tiny, base, small, medium ou large-v3 (pour le moteur par défaut)
        #[arg(value_parser = super::values::asr_model())]
        model: String,
    },
    #[command(hide = true)]
    Model(super::MovedArgs),
    /// Gère les profils techniques versionnés de transcription (threads, décodage).
    TranscribeSet {
        #[command(subcommand)]
        command: TranscribeSetCommand,
    },
    /// Choisit le moteur local (celui de `transcribe --engine local` quand le moteur par défaut est distant).
    SetEngine {
        /// Moteur local : faster-whisper ou whisper.cpp
        #[arg(value_parser = super::values::asr_engine())]
        engine: String,
    },
    /// Définit le délai maximal d'une transcription locale.
    SetTimeout {
        /// Délai en secondes (1 à 86400)
        seconds: u64,
    },
    /// Définit l'exécutable whisper.cpp à lancer.
    SetWhisperCppProgram {
        /// Nom ou chemin de l'exécutable (whisper-cli par défaut)
        program: String,
    },
}

#[derive(Debug, Subcommand)]
#[command(rename_all = "kebab-case")]
pub(crate) enum AsrRemoteCommand {
    /// Affiche le profil de transcription résolu, son modèle et la durée des morceaux.
    Show,
    /// Choisit le profil fournisseur de transcription (défaut de la capacité `transcription`).
    SetProvider {
        /// Identifiant d'un profil qui déclare la capacité transcription
        id: String,
    },
    /// Définit la durée des morceaux d'audio envoyés au fournisseur.
    SetSegmentSeconds {
        /// Durée en secondes (60 à 1800)
        seconds: u64,
    },
}

#[derive(Debug, Subcommand)]
#[command(rename_all = "kebab-case")]
pub(crate) enum AsrModelCommand {
    /// Liste les modèles logiques d'un moteur, l'état de leurs artefacts et ceux qu'ils partagent.
    List {
        /// Moteur ciblé : faster-whisper ou whisper.cpp ; sinon moteur par défaut
        #[arg(long, value_parser = super::values::asr_engine())]
        engine: Option<String>,
    },
    /// Affiche les métadonnées et le chemin résolu d'un modèle.
    Show {
        /// Modèle logique (tiny, base, small, medium ou large-v3), ou silero-vad, le VAD
        /// partagé des modèles whisper.cpp
        #[arg(value_parser = super::values::asr_artifact())]
        model: String,
        /// Moteur ciblé : faster-whisper ou whisper.cpp ; sinon moteur par défaut
        #[arg(long, value_parser = super::values::asr_engine())]
        engine: Option<String>,
    },
    /// Télécharge un modèle depuis sa révision Hugging Face épinglée et vérifie chaque fichier.
    Download {
        /// Modèle logique (tiny, base, small, medium ou large-v3), ou silero-vad, le VAD
        /// partagé des modèles whisper.cpp
        #[arg(value_parser = super::values::asr_artifact())]
        model: String,
        /// Moteur ciblé : faster-whisper ou whisper.cpp ; sinon moteur par défaut
        #[arg(long, value_parser = super::values::asr_engine())]
        engine: Option<String>,
    },
    /// Vérifie en ligne les SHA-256 de l'artefact installé contre sa révision épinglée, puis sa structure ; enregistre un modèle encore inconnu. silero-vad est vérifié hors ligne contre l'empreinte épinglée dans Nemo.
    Verify {
        /// Modèle logique (tiny, base, small, medium ou large-v3), ou silero-vad, le VAD
        /// partagé des modèles whisper.cpp
        #[arg(value_parser = super::values::asr_artifact())]
        model: String,
        /// Moteur ciblé : faster-whisper ou whisper.cpp ; sinon moteur par défaut
        #[arg(long, value_parser = super::values::asr_engine())]
        engine: Option<String>,
    },
    /// Supprime un modèle ASR installé, après confirmation ; le dernier modèle whisper.cpp emmène silero-vad.
    Remove {
        /// Modèle logique (tiny, base, small, medium ou large-v3), ou silero-vad, le VAD
        /// partagé des modèles whisper.cpp
        #[arg(value_parser = super::values::asr_artifact())]
        model: String,
        /// Moteur ciblé : faster-whisper ou whisper.cpp ; sinon moteur par défaut
        #[arg(long, value_parser = super::values::asr_engine())]
        engine: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
#[command(rename_all = "kebab-case")]
pub(crate) enum TranscribeSetCommand {
    /// Liste le profil intégré et les profils personnalisés.
    List,
    /// Affiche un profil complet.
    Show {
        /// Identifiant du profil de transcription
        id: String,
    },
    /// Clone un profil existant vers un nouvel identifiant utilisateur.
    Clone {
        /// Identifiant du profil à copier
        source: String,
        /// Identifiant du nouveau profil
        id: String,
    },
    /// Valide un profil et sa compatibilité avec le moteur demandé ou actif.
    Validate {
        /// Identifiant du profil de transcription
        id: String,
        /// Moteur à vérifier : faster-whisper ou whisper.cpp ; sinon moteur par défaut
        #[arg(long, value_parser = super::values::asr_engine())]
        engine: Option<String>,
    },
    /// Sélectionne le profil technique par défaut.
    SetDefault {
        /// Identifiant du profil, compatible avec le moteur par défaut
        id: String,
    },
    /// Exporte un profil vers un nouveau fichier TOML.
    Export {
        /// Identifiant du profil à exporter
        id: String,
        /// Chemin du fichier TOML à créer
        output: PathBuf,
    },
    /// Importe un profil TOML sans écraser un profil existant.
    Import {
        /// Fichier TOML du profil à importer
        input: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum DefaultsCommand {
    /// Affiche les valeurs configurées et le fournisseur effectif (ou l'ambiguïté).
    Show,
    /// Liste les clés prises en charge, leurs types et leurs contraintes.
    List,
    /// Définit un default (voir `nemo config defaults list`).
    Set {
        /// Clé à définir (voir `nemo config defaults list`)
        key: String,
        /// Valeur, validée selon le type et les contraintes de la clé
        value: String,
    },
    /// Ajoute des éléments à un default qui est une liste (mots, événements).
    Add {
        /// Clé de liste (voir `nemo config defaults list`, types « liste »)
        key: String,
        /// Éléments à ajouter ; la liste livrée sert de base tant que la clé n'est pas réglée
        #[arg(required = true, num_args = 1..)]
        items: Vec<String>,
    },
    /// Retire des éléments d'un default qui est une liste.
    Remove {
        /// Clé de liste (voir `nemo config defaults list`, types « liste »)
        key: String,
        /// Éléments à retirer
        #[arg(required = true, num_args = 1..)]
        items: Vec<String>,
    },
    /// Efface un default ; sans clé, efface toute la table.
    Reset {
        /// Clé à effacer ; absente, toutes les valeurs sont effacées
        key: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum ContextCommand {
    /// Affiche le contexte courant et l'état de la journée.
    Show(StatusArgs),
    /// Sélectionne un cours ou une séance par référence.
    Use {
        /// Cours ou séance : nom, identifiant complet ou court, préfixe course:/session:, last ou @N
        reference: String,
    },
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

/// Un profil par défaut est attaché à une capacité, jamais à une fonctionnalité :
/// chaque fonctionnalité déclare la capacité dont elle a besoin et reçoit son défaut.
#[derive(Debug, Subcommand)]
pub(crate) enum ProviderDefaultsCommand {
    /// Affiche, pour chaque capacité, le profil par défaut et l'origine du choix.
    Show,
    /// Fait d'un profil le défaut d'une capacité qu'il déclare.
    Set {
        /// Capacité : text_generation, decision, transcription ou embeddings
        #[arg(value_parser = super::values::capability())]
        capability: String,
        /// Identifiant du profil fournisseur
        id: String,
    },
    /// Retire le défaut d'une capacité.
    Clear {
        /// Capacité : text_generation, decision, transcription ou embeddings
        #[arg(value_parser = super::values::capability())]
        capability: String,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum ProviderConnectionCommand {
    /// Liste les connexions, l'état de leur clé et les profils qui les utilisent.
    List,
    /// Ajoute ou met à jour une connexion ; ses profils reprennent sa nouvelle adresse,
    /// après confirmation (ou --yes) quand elle change.
    Add {
        /// Identifiant local stable (par exemple google ou ollama-local).
        id: String,
        /// Type : anthropic, gemini, openai, openai-compatible, ollama ou llama-cpp.
        #[arg(long, value_parser = super::values::provider_kind())]
        kind: String,
        /// URL racine ; obligatoire pour openai-compatible, sinon l'URL du type. Omise, celle
        /// de la connexion existante de même type.
        #[arg(long)]
        base_url: Option<String>,
        /// Autorise HTTP non chiffré pour cet endpoint distant de confiance. Omise,
        /// l'autorisation de la connexion existante reste tant que son adresse ne change pas.
        #[arg(long, visible_alias = "force-http", conflicts_with = "https_only")]
        allow_insecure_http: bool,
        /// Retire l'autorisation HTTP non chiffré de la connexion : HTTPS redevient obligatoire.
        #[arg(long)]
        https_only: bool,
        /// Nom de variable d'environnement contenant la clé API, jamais la clé elle-même. Omise,
        /// celle de la connexion existante reste tant que son adresse ne change pas.
        #[arg(long, conflicts_with = "no_api_key_env")]
        api_key_env: Option<String>,
        /// Retire la variable d'environnement de la connexion : seule la clé du trousseau sert.
        #[arg(long)]
        no_api_key_env: bool,
    },
    /// Supprime une connexion qu'aucun profil n'utilise, avec sa clé du trousseau.
    Remove {
        /// Identifiant de la connexion
        id: String,
    },
    /// Enregistre la clé de la connexion dans le trousseau, par saisie masquée.
    SetCredential {
        /// Identifiant de la connexion
        id: String,
        /// Reprend la clé déjà enregistrée pour ce profil, s'il vise la même adresse, sans la ressaisir.
        #[arg(long)]
        from_profile: Option<String>,
    },
    /// Supprime la clé de la connexion du trousseau.
    RemoveCredential {
        /// Identifiant de la connexion
        id: String,
    },
    /// Garde la clé déjà enregistrée pour l'adresse actuelle de la connexion, après confirmation
    RebindCredential {
        /// Identifiant de la connexion
        id: String,
    },
    /// Rattache des profils à la connexion : ils utilisent son adresse et sa clé.
    Attach {
        /// Identifiant de la connexion
        id: String,
        /// Profils à rattacher, du même type que la connexion
        #[arg(required = true)]
        profiles: Vec<String>,
    },
    /// Détache des profils de leur connexion ; chacun garde son adresse et une clé propre
    /// valable pour elle.
    Detach {
        /// Profils à détacher
        #[arg(required = true)]
        profiles: Vec<String>,
        /// Clé que garde chaque profil quand la sienne et celle de la connexion valent et
        /// diffèrent ; sans elle, la question est posée, ou la commande s'arrête hors terminal.
        #[arg(long, value_enum)]
        key: Option<DetachKeyChoice>,
    },
}

/// Clé gardée par un profil détaché.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum DetachKeyChoice {
    /// Sa clé propre, liée à l'adresse qu'il garde même si elle a été saisie pour une autre
    Own,
    /// La clé de la connexion, recopiée dans son entrée propre
    Connection,
}

/// Fournisseur à interroger : une connexion, un profil, ou un type et son adresse.
#[derive(Debug, Args)]
pub(crate) struct ProviderTargetArgs {
    /// Connexion partagée dont l'adresse et la clé sont utilisées
    #[arg(long, group = "target")]
    pub(crate) connection: Option<String>,
    /// Profil dont l'adresse et la clé sont utilisées
    #[arg(long, group = "target")]
    pub(crate) profile: Option<String>,
    /// Type de fournisseur, sans rien enregistrer : anthropic, gemini, openai,
    /// openai-compatible, ollama ou llama-cpp
    #[arg(long, group = "target", value_parser = super::values::provider_kind())]
    pub(crate) kind: Option<String>,
    /// URL racine, avec --kind ; sinon l'URL du type
    #[arg(long, requires = "kind")]
    pub(crate) base_url: Option<String>,
    /// Autorise HTTP non chiffré pour cet endpoint distant de confiance, avec --kind
    #[arg(long, visible_alias = "force-http", requires = "kind")]
    pub(crate) allow_insecure_http: bool,
    /// Variable d'environnement contenant la clé API, avec --kind
    #[arg(long, requires = "kind")]
    pub(crate) api_key_env: Option<String>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum ProviderConfigCommand {
    /// Liste les profils sans tester leur connectivité.
    List,
    /// Inspecte le contrat de capacités complet d'un profil.
    Inspect {
        /// Identifiant du profil (casse ignorée)
        provider: String,
    },
    /// Ajoute ou met à jour un profil fournisseur.
    Add {
        /// Identifiant local stable (par exemple openai-main ou ollama-local).
        id: String,
        /// Type : anthropic, gemini, openai, openai-compatible, ollama ou llama-cpp ;
        /// facultatif avec --connection, qui le fixe.
        #[arg(
            long,
            required_unless_present = "connection",
            value_parser = super::values::provider_kind()
        )]
        kind: Option<String>,
        /// Identifiant exact du modèle sur le fournisseur choisi.
        #[arg(long)]
        model: String,
        /// Connexion partagée dont le profil reprend l'adresse et la clé
        /// (voir `nemo config providers connections`).
        #[arg(
            long,
            conflicts_with_all = [
                "base_url",
                "allow_insecure_http",
                "https_only",
                "api_key_env",
                "no_api_key_env",
            ]
        )]
        connection: Option<String>,
        /// URL racine facultative ; utile pour les API compatibles OpenAI et les serveurs locaux.
        /// Omise, celle du profil existant de même type.
        #[arg(long)]
        base_url: Option<String>,
        /// Autorise HTTP non chiffré pour cet endpoint distant de confiance. Omise, l'autorisation
        /// du profil existant reste tant que son type et son adresse ne changent pas.
        #[arg(long, visible_alias = "force-http", conflicts_with = "https_only")]
        allow_insecure_http: bool,
        /// Retire l'autorisation HTTP non chiffré du profil existant : HTTPS redevient obligatoire.
        #[arg(long)]
        https_only: bool,
        /// Nom de variable d'environnement contenant la clé API, jamais la clé elle-même. Omise,
        /// celle du profil existant reste tant que son type et son adresse ne changent pas.
        #[arg(long, conflicts_with = "no_api_key_env")]
        api_key_env: Option<String>,
        /// Retire la variable d'environnement du profil existant : seule la clé du trousseau sert.
        #[arg(long)]
        no_api_key_env: bool,
        /// Délai maximal en secondes (1 à 1800) ; sans elle, celui du profil existant,
        /// sinon le défaut de Nemo.
        #[arg(
            long,
            value_parser = clap::value_parser!(u64).range(1..=nemo_ai::MAX_PROVIDER_TIMEOUT_SECONDS)
        )]
        timeout_seconds: Option<u64>,
        /// Taille de contexte maximale déclarée pour ce modèle.
        #[arg(long)]
        max_context_tokens: Option<u32>,
        /// Capacité maximale de sortie déclarée par le fournisseur pour ce modèle.
        #[arg(long)]
        max_supported_output_tokens: Option<u32>,
        /// Température (0 à 2) ; sans elle, celle du profil existant, sinon le défaut de Nemo.
        #[arg(long, value_parser = super::values::temperature())]
        temperature: Option<f32>,
        /// Capacité déclarée : text_generation, decision, transcription ou embeddings ;
        /// option répétable. Sans elle, les capacités d'un profil existant de même
        /// modèle sont conservées, sinon text_generation.
        #[arg(long = "capability", action = clap::ArgAction::Append, value_parser = super::values::capability())]
        capabilities: Vec<String>,
        /// Définit ce profil comme fournisseur par défaut de chacune de ses capacités.
        #[arg(long)]
        default: bool,
    },
    /// Supprime un profil ; sa clé reste dans le trousseau, et la commande le signale,
    /// sauf avec --with-credential.
    Remove {
        /// Identifiant du profil fournisseur
        id: String,
        /// Retire aussi la clé propre du profil du trousseau.
        #[arg(long)]
        with_credential: bool,
    },
    /// Liste les modèles visibles avec une clé et ce que le fournisseur en publie
    /// (contexte, sortie, capacités), sans rien générer ni consommer de quota.
    Models {
        #[command(flatten)]
        target: ProviderTargetArgs,
        /// Ne garde que les modèles qui peuvent remplir cette capacité (annoncée ou à vérifier) :
        /// text_generation, decision, transcription ou embeddings
        #[arg(long, value_parser = super::values::capability())]
        capability: Option<String>,
        /// Ne garde que les modèles dont l'identifiant contient ce texte (casse ignorée)
        #[arg(long)]
        search: Option<String>,
    },
    /// Vérifie qu'un modèle répond comme Nemo l'attend, par une requête minimale ;
    /// le coût est annoncé avant tout envoi (--yes l'accepte sans question).
    Test {
        /// Profil à tester : son modèle, son adresse, sa clé et ses capacités
        #[arg(conflicts_with_all = ["connection", "profile", "kind"])]
        id: Option<String>,
        #[command(flatten)]
        target: ProviderTargetArgs,
        /// Modèle à tester ; option répétable. Obligatoire avec --connection ou --kind.
        #[arg(long = "model", action = clap::ArgAction::Append)]
        models: Vec<String>,
        /// Capacité à tester ; option répétable. Par défaut, celles du profil, sinon
        /// text_generation (le même test vaut pour decision).
        #[arg(long = "capability", action = clap::ArgAction::Append, value_parser = super::values::capability())]
        capabilities: Vec<String>,
    },
    /// Relit la liste des modèles et teste les modèles configurés, puis propose
    /// les mises à jour ; une valeur choisie à la main n'est jamais remplacée.
    Refresh {
        /// Rafraîchit les profils de cette connexion
        #[arg(long, group = "refresh_scope")]
        connection: Option<String>,
        /// Rafraîchit tous les profils de ce type : anthropic, gemini, openai,
        /// openai-compatible, ollama ou llama-cpp
        #[arg(long, group = "refresh_scope", value_parser = super::values::provider_kind())]
        kind: Option<String>,
        /// Rafraîchit ce profil ; option répétable. Sans cible, tous les profils.
        #[arg(long = "profile", group = "refresh_scope", action = clap::ArgAction::Append)]
        profiles: Vec<String>,
        /// Relit seulement la liste des modèles : aucun test, aucun coût
        #[arg(long)]
        no_probe: bool,
        /// Retire sans question les profils dont la disparition du modèle est confirmée,
        /// par la liste ou par un test ; les autres sont demandés un par un dans un
        /// terminal (--yes ne retire rien)
        #[arg(long)]
        remove_missing: bool,
    },
    /// Connexions partagées : une adresse et une clé communes à plusieurs profils.
    Connections {
        #[command(subcommand)]
        command: ProviderConnectionCommand,
    },
    /// Consulte et choisit le profil par défaut de chaque capacité.
    Defaults {
        #[command(subcommand)]
        command: ProviderDefaultsCommand,
    },
    /// Remplace les capacités déclarées d'un profil.
    SetCapabilities {
        /// Identifiant du profil fournisseur
        id: String,
        /// Capacité : text_generation, decision, transcription ou embeddings ; option répétable
        #[arg(
            long = "capability",
            action = clap::ArgAction::Append,
            required = true,
            value_parser = super::values::capability()
        )]
        capabilities: Vec<String>,
    },
    /// Définit les profils alternatifs dans l'ordre ; sans --fallback, efface la chaîne.
    SetFallbacks {
        /// Identifiant du profil fournisseur
        id: String,
        /// Profil alternatif, essayé dans l'ordre donné ; option répétable
        #[arg(long = "fallback", action = clap::ArgAction::Append)]
        fallback_profiles: Vec<String>,
    },
    /// Modifie la limite de contexte déclarée sans remplacer les autres réglages du profil.
    SetContextLimit {
        /// Identifiant du profil fournisseur
        id: String,
        /// Taille de contexte déclarée, en jetons
        #[arg(long, required_unless_present = "clear", conflicts_with = "clear")]
        tokens: Option<u32>,
        /// Efface la limite déclarée ; le profil n'a plus de taille de contexte connue
        #[arg(long)]
        clear: bool,
    },
    /// Déclare le tarif du modèle pour calculer le coût dans `nemo ai usage` ; Nemo n'en connaît aucun.
    SetPricing {
        /// Identifiant du profil fournisseur
        id: String,
        /// Devise du tarif, code ISO à trois lettres (EUR, USD...)
        #[arg(long, required_unless_present = "clear", conflicts_with = "clear")]
        currency: Option<String>,
        /// Prix d'un million de jetons d'entrée, dans cette devise (virgule ou point décimal)
        #[arg(
            long,
            required_unless_present = "clear",
            conflicts_with = "clear",
            value_parser = super::values::input_price_per_million()
        )]
        input_per_million: Option<f64>,
        /// Prix d'un million de jetons de sortie, dans cette devise (virgule ou point décimal)
        #[arg(
            long,
            required_unless_present = "clear",
            conflicts_with = "clear",
            value_parser = super::values::output_price_per_million()
        )]
        output_per_million: Option<f64>,
        /// Nom du barème, gardé avec chaque coût calculé ; par défaut le mois courant (AAAA-MM)
        #[arg(long, conflicts_with = "clear")]
        pricing_version: Option<String>,
        /// Retire le tarif : le coût n'est plus calculé pour ce profil
        #[arg(long)]
        clear: bool,
    },
    /// Déclare les capacités techniques du modèle associé au profil.
    SetModelLimits {
        /// Identifiant du profil fournisseur
        id: String,
        /// Taille de la fenêtre de contexte du modèle, en jetons
        #[arg(long)]
        max_context_tokens: Option<u32>,
        /// Capacité d'entrée maximale du modèle, en jetons (bornée par la fenêtre de contexte)
        #[arg(long)]
        max_input_tokens: Option<u32>,
        /// Capacité de sortie maximale du modèle, en jetons
        #[arg(long)]
        max_output_capacity_tokens: Option<u32>,
        /// shared-window ou separate-input-output.
        #[arg(long)]
        context_accounting: Option<String>,
        /// Pourcentage maximal de contexte utilisable (1 à 100).
        #[arg(long, value_parser = super::values::context_utilization_percent())]
        context_utilization_percent: Option<u8>,
        /// Pourcentage maximal de sortie utilisable (1 à 100).
        #[arg(long, value_parser = super::values::output_utilization_percent())]
        output_utilization_percent: Option<u8>,
        /// Incertitude maximale autorisée pour un estimateur non exact.
        #[arg(long, value_parser = super::values::max_estimation_error_percent())]
        max_estimation_error_percent: Option<u8>,
        /// Réserve fixe non allouable côté contexte/entrée.
        #[arg(long)]
        context_safety_reserve_tokens: Option<u32>,
        /// Réserve fixe non allouable côté sortie.
        #[arg(long)]
        output_safety_reserve_tokens: Option<u32>,
    },
    /// Configure le décompte des jetons et ses métadonnées locales pour un fournisseur.
    SetTokenizer {
        /// Identifiant du profil fournisseur
        id: String,
        /// Backend : provider-estimate, tiktoken, hugging-face, sentencepiece ou provider-reported
        #[arg(long)]
        backend: Option<String>,
        /// Nom de l'encodage tiktoken ; obligatoire avec le backend tiktoken
        #[arg(long)]
        encoding: Option<String>,
        /// Fichier local de découpage en jetons, relatif au dossier `ai/` de la configuration de Nemo ; requis par hugging-face et sentencepiece
        #[arg(long)]
        tokenizer_file: Option<String>,
        /// Révision déclarée du découpage en jetons, conservée comme métadonnée
        #[arg(long)]
        revision: Option<String>,
        /// Empreinte SHA-256 attendue du fichier de découpage (64 caractères hexadécimaux) ; requise avec --tokenizer-file
        #[arg(long)]
        sha256: Option<String>,
        /// Partie de la requête comptée : text-only, chat-messages, chat-messages-and-tools ou provider-specific
        #[arg(long)]
        counting_scope: Option<String>,
        /// true ou false : autorise l'estimateur local si le décompte exact est indisponible
        #[arg(long, action = clap::ArgAction::Set)]
        allow_estimator_fallback: Option<bool>,
        /// Incertitude des estimations non exactes (0 à 100), plafonnée par max-estimation-error-percent
        #[arg(long, value_parser = super::values::uncertainty_percent())]
        uncertainty_percent: Option<u8>,
    },
    /// Configure les surcoûts en jetons ajoutés par le format de requête.
    SetRequestAccounting {
        /// Identifiant du profil fournisseur
        id: String,
        /// Surcoût fixe ajouté à chaque requête, en jetons
        #[arg(long)]
        fixed_overhead_tokens: Option<u32>,
        /// Surcoût ajouté par message, en jetons
        #[arg(long)]
        per_message_overhead_tokens: Option<u32>,
        /// Surcoût ajouté par outil déclaré, en jetons
        #[arg(long)]
        per_tool_overhead_tokens: Option<u32>,
    },
    /// Modifie les ratios de budget one-shot/Map-Reduce du profil, communs à toutes les opérations IA.
    SetBudgetRatios {
        /// Identifiant du profil fournisseur
        id: String,
        /// Réserve pour instructions, schémas et métadonnées : contexte ÷ ce diviseur
        #[arg(long)]
        context_overhead_divisor: Option<u32>,
        /// Budget d'entrée one-shot (seuil de bascule Map-Reduce) : entrée utilisable ÷ ce diviseur
        #[arg(long)]
        single_shot_input_context_divisor: Option<u32>,
        /// Plafond de sortie one-shot : sortie utilisable ÷ ce diviseur
        #[arg(long)]
        single_shot_output_capacity_divisor: Option<u32>,
        /// Sortie one-shot attendue : jetons d'entrée ÷ ce diviseur (taux de compression)
        #[arg(long)]
        single_shot_output_compression_divisor: Option<u32>,
        /// Budget d'entrée d'une unité Map : entrée utilisable ÷ ce diviseur
        #[arg(long)]
        map_input_context_divisor: Option<u32>,
        /// Plafond de sortie d'une réponse Map : sortie utilisable ÷ ce diviseur
        #[arg(long)]
        map_output_capacity_divisor: Option<u32>,
        /// Budget d'entrée d'un groupe Reduce : entrée utilisable ÷ ce diviseur
        #[arg(long)]
        reduce_input_context_divisor: Option<u32>,
        /// Plafond de sortie d'une réponse Reduce : sortie utilisable ÷ ce diviseur
        #[arg(long)]
        reduce_output_capacity_divisor: Option<u32>,
        /// Multiplicateur du fan-in Reduce : enfants max = map-input × ce facteur ÷ reduce-input ÷ fan-in
        #[arg(long)]
        reduce_fan_in_multiplier: Option<u32>,
        /// Diviseur du fan-in Reduce théorique (enfants max par groupe, au moins 2)
        #[arg(long)]
        reduce_fan_in_divisor: Option<u32>,
        /// Multiplicateur du plafond de sortie quand une réponse tronquée est relancée (> 1)
        #[arg(long)]
        output_escalation_multiplier: Option<u32>,
        /// Numérateur du ratio d'estimation jetons par octet UTF-8
        #[arg(long)]
        tokens_per_byte_numerator: Option<u32>,
        /// Dénominateur du ratio d'estimation jetons par octet UTF-8
        #[arg(long)]
        tokens_per_byte_denominator: Option<u32>,
    },
    /// Configure les limites RPM/TPM/RPD, la concurrence et le cooldown d'un profil.
    SetRuntime {
        /// Identifiant du profil fournisseur
        id: String,
        /// Requêtes maximales sur une fenêtre glissante de 60 secondes
        #[arg(long)]
        rpm: Option<u32>,
        /// Jetons maximaux sur une fenêtre glissante de 60 secondes
        #[arg(long)]
        tpm: Option<u64>,
        /// Requêtes maximales par jour (quota journalier du fournisseur)
        #[arg(long)]
        rpd: Option<u32>,
        /// Fuseau IANA de la remise à zéro des quotas journaliers du fournisseur
        /// (America/Los_Angeles, Europe/Paris, UTC…) ; sans fuseau, fenêtre glissante de 24 h
        #[arg(long, value_name = "FUSEAU")]
        daily_reset_timezone: Option<String>,
        /// Heure locale de cette remise à zéro, HH:MM dans le fuseau (défaut : 00:00)
        #[arg(long, value_name = "HH:MM")]
        daily_reset_time: Option<String>,
        /// Nombre maximal de requêtes simultanées (au moins 1)
        #[arg(long)]
        concurrency: Option<u32>,
        /// Cooldown de base après un échec définitif, en secondes (au moins 1)
        #[arg(long)]
        cooldown_base_seconds: Option<u64>,
        /// Plafond du cooldown exponentiel, en secondes (au moins la base)
        #[arg(long)]
        cooldown_max_seconds: Option<u64>,
        /// Retire la limite RPM.
        #[arg(long)]
        clear_rpm: bool,
        /// Retire la limite TPM.
        #[arg(long)]
        clear_tpm: bool,
        /// Retire la limite de requêtes par jour.
        #[arg(long)]
        clear_rpd: bool,
        /// Retire fuseau et heure de remise à zéro : fenêtre glissante de 24 h.
        #[arg(long)]
        clear_daily_reset: bool,
    },
    /// Configure les nouvelles tentatives d'un profil après une erreur transitoire
    /// (délai dépassé, transport, HTTP 408/425/429/500/502/503/504/529).
    SetRetry {
        /// Identifiant du profil fournisseur
        id: String,
        /// Nombre total d'appels, tentative initiale incluse (au moins 1)
        #[arg(long)]
        max_attempts: Option<u8>,
        /// Délai de base avant la première nouvelle tentative, en millisecondes ; doublé à chaque essai
        #[arg(long)]
        base_delay_ms: Option<u64>,
        /// Plafond du délai entre deux tentatives, en millisecondes (au moins la base)
        #[arg(long)]
        max_delay_ms: Option<u64>,
        /// Retry-After maximal accepté pour réessayer le même profil, en secondes
        #[arg(long)]
        max_retry_after_seconds: Option<u64>,
        /// Réduction aléatoire du délai, en pourcentage (0 à 50)
        #[arg(long, value_parser = super::values::jitter_percent())]
        jitter_percent: Option<u8>,
        /// Revient à la politique par défaut de Nemo avant d'appliquer les autres options.
        #[arg(long)]
        reset: bool,
    },
    /// Enregistre un identifiant dans le trousseau système via une saisie masquée.
    SetCredential {
        /// Identifiant du profil fournisseur
        id: String,
    },
    /// Vérifie la disponibilité de l'identifiant sans afficher sa valeur.
    CredentialStatus {
        /// Identifiant du profil fournisseur
        id: String,
    },
    /// Supprime l'identifiant d'un profil du trousseau système.
    RemoveCredential {
        /// Identifiant du profil fournisseur
        id: String,
    },
    /// Garde la clé déjà enregistrée pour l'adresse actuelle du profil, après confirmation
    RebindCredential {
        /// Identifiant du profil fournisseur
        id: String,
    },
    /// Supprime du trousseau toutes les clés de Nemo (profils, connexions, clés restées
    /// sans propriétaire), après un aperçu et une confirmation (--yes hors terminal).
    RemoveAllCredentials {
        /// Montre les clés qui seraient retirées, sans rien retirer.
        #[arg(long)]
        dry_run: bool,
        /// Avec --dry-run, ne liste que les clés, sans la commande qui les retire (réservé aux
        /// désinstalleurs, qui ne laissent plus de commande Nemo à lancer).
        #[arg(long, requires = "dry_run", hide = true)]
        list_only: bool,
    },
}

#[cfg(test)]
mod tests {
    use crate::cli::Cli;
    use clap::CommandFactory;

    fn provider_add(timeout: &str) -> Result<clap::ArgMatches, clap::Error> {
        Cli::command().try_get_matches_from([
            "nemo",
            "config",
            "providers",
            "add",
            "local",
            "--kind",
            "ollama",
            "--model",
            "qwen3",
            "--timeout-seconds",
            timeout,
        ])
    }

    /// L'aide de `--timeout-seconds` annonce la borne que le profil applique,
    /// et Clap refuse ce qui la dépasse avant toute écriture.
    #[test]
    fn the_timeout_help_and_check_follow_the_profile_cap() {
        let maximum = nemo_ai::MAX_PROVIDER_TIMEOUT_SECONDS;
        let cli = Cli::command();
        let help = ["config", "providers", "add"]
            .iter()
            .try_fold(&cli, |command, name| command.find_subcommand(name))
            .and_then(|add| add.get_arguments().find(|arg| arg.get_id() == "timeout_seconds"))
            .and_then(|arg| arg.get_help())
            .map(ToString::to_string)
            .unwrap_or_default();
        assert!(help.contains(&format!("1 à {maximum}")), "aide : {help}");

        assert!(provider_add(&maximum.to_string()).is_ok());
        assert!(provider_add(&(maximum + 1).to_string()).is_err());
        assert!(provider_add("0").is_err());
    }
}
