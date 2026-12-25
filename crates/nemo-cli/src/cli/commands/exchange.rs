//! Arguments des commandes d'échange `nemo export` et `nemo import`.
use clap::{Args, Subcommand, ValueEnum};
use std::path::PathBuf;

/// Portée d'un package exporté.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum ExportScopeArg {
    /// Une année académique, ses cours et tout leur contenu.
    Year,
    /// Un cours, ses séances, documents, notions et questions.
    Course,
    /// Une séance, ses documents, digests, notes et questions associées.
    Session,
    /// Un document, ses dérivations et les questions qui s'appuient dessus.
    Document,
}

impl ExportScopeArg {
    pub(crate) const fn scope(self) -> nemo_app::ExchangeScope {
        match self {
            Self::Year => nemo_app::ExchangeScope::AcademicYear,
            Self::Course => nemo_app::ExchangeScope::Course,
            Self::Session => nemo_app::ExchangeScope::Session,
            Self::Document => nemo_app::ExchangeScope::Document,
        }
    }
}

/// Forme de l'export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub(crate) enum ExportFormatArg {
    /// Package Nemo (.nemo-pack) : tout le savoir du cours, réimportable dans un vault.
    #[default]
    Pack,
    /// Archive ZIP des seuls documents sources, sous leur nom d'origine.
    Zip,
    /// Dossier des seuls documents sources, sous leur nom d'origine.
    Folder,
}

/// Niveau de compression du package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub(crate) enum ExportCompressionArg {
    /// Compression la plus forte (zstd 19, longue fenêtre) ; plus lent à produire.
    #[default]
    Maximum,
    /// Compromis entre taille et vitesse (zstd 12).
    Balanced,
    /// Compression rapide (zstd 3).
    Fast,
}

impl ExportCompressionArg {
    pub(crate) const fn compression(self) -> nemo_app::ExportCompression {
        match self {
            Self::Maximum => nemo_app::ExportCompression::Maximum,
            Self::Balanced => nemo_app::ExportCompression::Balanced,
            Self::Fast => nemo_app::ExportCompression::Fast,
        }
    }
}

#[derive(Debug, Args)]
#[command(after_help = "Exemples :
  nemo export year 2026-2027 --output ~/partages/
  nemo export course anglais --output ./anglais
  nemo export session <SESSION_REF> --output ./seance.nemo-pack --encrypt
  nemo export course anglais --format zip --output ~/Documents/
  nemo export year 2026-2027 --format folder --output ~/Cours")]
pub(crate) struct ExportArgs {
    /// Portée exportée : year, course, session ou document.
    #[arg(value_enum, value_name = "year|course|session|document")]
    pub(crate) scope: ExportScopeArg,
    /// Année (libellé ou identifiant), cours, séance ou document à exporter.
    pub(crate) reference: String,
    /// Dossier ou nom du package ; l'extension .nemo-pack est toujours appliquée (ajoutée si
    /// absente). Un dossier existant reçoit un fichier nommé d'après l'élément exporté.
    /// Avec --format zip : archive .zip ou dossier qui la reçoit ; avec --format folder :
    /// dossier de destination.
    #[arg(short, long, value_name = "CHEMIN")]
    pub(crate) output: PathBuf,
    /// `pack` (défaut) : package Nemo complet. `zip` ou `folder` : uniquement les documents
    /// sources (ni transcription, ni extraction, ni digest), sous leur nom d'origine, rangés
    /// Année/Cours/Séance ; les documents liés à aucune séance vont dans « Documents du cours ».
    #[arg(long, value_enum, default_value_t)]
    pub(crate) format: ExportFormatArg,
    /// Niveau de compression ; sans perte dans tous les cas.
    #[arg(long, value_enum, default_value_t)]
    pub(crate) compression: ExportCompressionArg,
    /// Remplace le fichier de sortie s'il existe déjà.
    #[arg(long)]
    pub(crate) force: bool,
    /// Inclut les originaux marqués confidentiels dans le package.
    #[arg(long)]
    pub(crate) include_sensitive: bool,
    /// Chiffre le package par phrase secrète (format age), demandée deux fois en saisie masquée.
    #[arg(long)]
    pub(crate) encrypt: bool,
    /// Chiffre le package avec la phrase secrète lue sur l'entrée standard (première ligne).
    #[arg(long)]
    pub(crate) passphrase_stdin: bool,
}

/// Accès à un package reçu : phrase secrète et code de contrôle annoncé.
#[derive(Debug, Clone, Default, Args)]
pub(crate) struct PackageAccessArgs {
    /// Lit la phrase secrète d'un package chiffré sur l'entrée standard (première ligne) ;
    /// sans cette option, elle est demandée en saisie masquée si le package est chiffré.
    #[arg(long)]
    pub(crate) passphrase_stdin: bool,
    /// Code de contrôle annoncé par l'expéditeur (XXXX-XXXX-XXXX-XXXX) ; refuse le package
    /// s'il diffère.
    #[arg(long, value_name = "CODE")]
    pub(crate) expect: Option<String>,
}

/// Destination locale d'un import.
#[derive(Debug, Clone, Default, Args)]
pub(crate) struct ImportTargetArgs {
    /// Année locale cible : fusionne une année, ou accueille un cours importé.
    #[arg(long)]
    pub(crate) into_year: Option<String>,
    /// Cours local cible : fusionne un cours, ou accueille une séance ou un document.
    #[arg(long)]
    pub(crate) into_course: Option<String>,
    /// Séance locale à laquelle rattacher un document importé.
    #[arg(long)]
    pub(crate) into_session: Option<String>,
    /// Importe seulement cette année, ce cours, cette séance ou ce document du package
    /// (référence affichée par `nemo import inspect`), avec ses dépendances. Répétable ;
    /// sans cette option, tout le package est importé.
    #[arg(long, value_name = "REF")]
    pub(crate) only: Vec<String>,
}

impl ImportTargetArgs {
    pub(crate) fn input(&self) -> nemo_app::ImportTargetInput {
        nemo_app::ImportTargetInput {
            into_year: self.into_year.clone(),
            into_course: self.into_course.clone(),
            into_session: self.into_session.clone(),
            only: self.only.clone(),
        }
    }
}

#[derive(Debug, Args)]
#[command(subcommand_precedence_over_arg = true, args_conflicts_with_subcommands = true)]
pub(crate) struct ImportArgs {
    #[command(subcommand)]
    pub(crate) command: Option<ImportCommand>,
    /// Package à importer en une étape : vérification, plan, confirmation puis application.
    pub(crate) package: Option<PathBuf>,
    #[command(flatten)]
    pub(crate) target: ImportTargetArgs,
    #[command(flatten)]
    pub(crate) access: PackageAccessArgs,
    /// S'arrête après le plan, sans rien modifier.
    #[arg(long)]
    pub(crate) dry_run: bool,
    /// En cas de conflit de fichier, garde la version locale et range la version importée à part.
    #[arg(long)]
    pub(crate) keep_local: bool,
}

#[derive(Debug, Subcommand)]
pub(crate) enum ImportCommand {
    /// Affiche le contenu d'un package (années, cours, séances, documents et leurs
    /// références) sans l'extraire.
    Inspect {
        /// Fichier package.
        package: PathBuf,
        #[command(flatten)]
        access: PackageAccessArgs,
    },
    /// Vérifie intégralement un package : structure, empreintes et références.
    Verify {
        /// Fichier package.
        package: PathBuf,
        #[command(flatten)]
        access: PackageAccessArgs,
    },
    /// Vérifie et extrait un package, puis calcule et enregistre le plan d'import.
    Plan {
        /// Fichier package.
        package: PathBuf,
        #[command(flatten)]
        target: ImportTargetArgs,
        #[command(flatten)]
        access: PackageAccessArgs,
    },
    /// Applique un plan enregistré (confirmation demandée, sauf --yes).
    Apply {
        /// Plan d'import : référence courte (celle de `nemo import list`), identifiant complet ou préfixe.
        plan: String,
        /// En cas de conflit de fichier, garde la version locale et range la version importée à part.
        #[arg(long)]
        keep_local: bool,
    },
    /// Liste les plans d'import enregistrés.
    List,
    /// Abandonne un plan non appliqué et libère son extraction.
    Abandon {
        /// Plan d'import : référence courte (celle de `nemo import list`), identifiant complet ou préfixe.
        plan: String,
    },
}
