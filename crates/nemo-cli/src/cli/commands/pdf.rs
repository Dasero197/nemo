use clap::{Args, Subcommand};
use nemo_export::{DetailLevel, PdfProfile};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Args)]
pub(crate) struct ExtractArgs {
    /// Ressources PDF importées ; plusieurs références sont extraites l'une après l'autre.
    #[arg(value_name = "RESOURCE", required = true, num_args = 1..)]
    pub(crate) references: Vec<String>,
    /// Active l'OCR complémentaire des images intégrées et des pages à texte natif très faible.
    #[arg(long, conflicts_with = "no_ocr")]
    pub(crate) ocr: bool,
    /// Désactive l'OCR même si un default l'active.
    #[arg(long)]
    pub(crate) no_ocr: bool,
    /// Langues Tesseract ; à défaut, surcharge utilisateur puis valeur livrée dans defaults.json.
    #[arg(long)]
    pub(crate) ocr_languages: Option<String>,
    /// Exporte vers un nouveau fichier ; un fichier existant n'est jamais écrasé (une seule ressource).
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
    #[arg(long)]
    pub(crate) output: Option<PathBuf>,
    /// Thème personnalisé installé via `nemo pdf theme init`.
    #[arg(long, conflicts_with = "theme_file")]
    pub(crate) theme: Option<String>,
    /// Charge un thème TOML local sans template personnalisé.
    #[arg(long, conflicts_with = "theme")]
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
    Init {
        /// Nom du thème à créer (ASCII alphanumérique, `-` et `_`)
        name: String,
    },
    /// Valide le thème et compile un document de fixture complet.
    Validate {
        /// Nom du thème installé
        name: String,
    },
    /// Génère un PDF de démonstration avec toutes les catégories et données Typst.
    Demo {
        /// Thème installé à prévisualiser ; absent, le renderer intégré est utilisé.
        name: Option<String>,
        /// Chemin du PDF à créer ; sans cette option, un nom Nemo est choisi.
        #[arg(long)]
        output: Option<PathBuf>,
        /// Ouvre le PDF après sa création.
        #[arg(long)]
        open: bool,
    },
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
