//! Modèle déclaratif des ressources : identités, sondes, candidats et sources.

use serde::{Deserialize, Serialize};

use crate::managers::PackageManager;
use crate::target::TargetSelector;

/// Identité stable d'une ressource du catalogue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceId {
    Apt,
    Dnf,
    Pacman,
    Homebrew,
    Winget,
    Cmake,
    #[serde(rename = "make")]
    NativeBuildTools,
    #[serde(rename = "c_plus_plus")]
    CppCompiler,
    Ffmpeg,
    Ffprobe,
    Poppler,
    WhisperCli,
    #[serde(rename = "nemo_faster_whisper_worker")]
    FasterWhisperWorker,
    Tesseract,
    Typst,
    Ollama,
    LlamaCpp,
    DeepFilter,
}

impl ResourceId {
    /// Ensemble exhaustif, dans l'ordre d'affichage.
    pub const ALL: [Self; 18] = [
        Self::Ffmpeg,
        Self::Ffprobe,
        Self::DeepFilter,
        Self::Poppler,
        Self::FasterWhisperWorker,
        Self::WhisperCli,
        Self::Tesseract,
        Self::Typst,
        Self::Ollama,
        Self::LlamaCpp,
        Self::Cmake,
        Self::NativeBuildTools,
        Self::CppCompiler,
        Self::Apt,
        Self::Dnf,
        Self::Pacman,
        Self::Homebrew,
        Self::Winget,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Apt => "apt",
            Self::Dnf => "dnf",
            Self::Pacman => "pacman",
            Self::Homebrew => "homebrew",
            Self::Winget => "winget",
            Self::Cmake => "cmake",
            Self::NativeBuildTools => "make",
            Self::CppCompiler => "c_plus_plus",
            Self::Ffmpeg => "ffmpeg",
            Self::Ffprobe => "ffprobe",
            Self::Poppler => "poppler",
            Self::WhisperCli => "whisper_cli",
            Self::FasterWhisperWorker => "nemo_faster_whisper_worker",
            Self::Tesseract => "tesseract",
            Self::Typst => "typst",
            Self::Ollama => "ollama",
            Self::LlamaCpp => "llama_cpp",
            Self::DeepFilter => "deep_filter",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|id| id.as_str() == value)
    }

    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Apt => "APT",
            Self::Dnf => "DNF",
            Self::Pacman => "Pacman",
            Self::Homebrew => "Homebrew",
            Self::Winget => "WinGet",
            Self::Cmake => "CMake",
            Self::NativeBuildTools => "outil de build natif (Make/MSBuild)",
            Self::CppCompiler => "compilateur C++",
            Self::Ffmpeg => "FFmpeg",
            Self::Ffprobe => "FFprobe",
            Self::Poppler => "Poppler",
            Self::WhisperCli => "whisper.cpp / whisper-cli",
            Self::FasterWhisperWorker => "worker faster-whisper Nemo",
            Self::Tesseract => "Tesseract OCR",
            Self::Typst => "Typst",
            Self::Ollama => "Ollama",
            Self::LlamaCpp => "llama.cpp",
            Self::DeepFilter => "DeepFilterNet (deep-filter)",
        }
    }
}

/// Fonctionnalité servie par une ressource.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    PackageManagement,
    BuildTools,
    Audio,
    PdfExtraction,
    Asr,
    Ocr,
    PdfExport,
    LlmLocal,
}

impl Feature {
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::PackageManagement => "gestion des paquets",
            Self::BuildTools => "outils de compilation",
            Self::Audio => "audio",
            Self::PdfExtraction => "extraction PDF",
            Self::Asr => "reconnaissance vocale",
            Self::Ocr => "OCR",
            Self::PdfExport => "export PDF",
            Self::LlmLocal => "LLM local",
        }
    }
}

/// Nécessité d'une ressource.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Importance {
    /// Nécessaire au fonctionnement de la fonctionnalité associée.
    Required,
    /// Améliore une fonctionnalité facultative.
    Optional,
    /// Utilisée seulement pour installer une autre ressource.
    Conditional,
}

/// Contrôle qui établit qu'une ressource est présente et saine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Probe {
    /// Un exécutable qui répond avec `args`.
    Executable { name: &'static str, args: &'static [&'static str] },
    /// Plusieurs exécutables qui doivent tous répondre.
    AllExecutables { names: &'static [&'static str], args: &'static [&'static str] },
    /// Compilateur C++ propre à la plateforme (Xcode, Visual Studio, GCC/Clang).
    CppCompiler,
    /// Outil de build natif (Make sous Unix, MSBuild sous Windows).
    NativeBuildTools,
    /// Gestionnaire de paquets : programme présent et adapté à la distribution.
    PackageManager(PackageManager),
}

impl Probe {
    /// Exécutable principal, pour l'affichage et la localisation.
    #[must_use]
    pub const fn primary_executable(self) -> Option<&'static str> {
        match self {
            Self::Executable { name, .. } => Some(name),
            Self::AllExecutables { names, .. } => match names.first() {
                Some(name) => Some(name),
                None => None,
            },
            Self::PackageManager(manager) => Some(manager.program_name()),
            Self::CppCompiler | Self::NativeBuildTools => None,
        }
    }
}

/// Où chercher un exécutable en plus du `PATH`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Locate {
    /// Variable d'environnement qui désigne explicitement le binaire.
    pub override_env: Option<&'static str>,
    /// Chercher à côté du binaire Nemo en cours d'exécution.
    pub sibling: bool,
    /// Chercher dans `~/.local/bin` (Unix).
    pub user_bin: bool,
    /// Sous-dossier de `%ProgramFiles%` où l'installeur Windows du paquet
    /// place l'exécutable sans l'ajouter au `PATH`. Consulté après le `PATH`.
    pub program_files: Option<&'static str>,
}

impl Locate {
    pub const PATH_ONLY: Self =
        Self { override_env: None, sibling: false, user_bin: false, program_files: None };
}

/// Format du fichier téléchargé.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveFormat {
    /// Fichier publié tel quel.
    Raw,
    Zip,
    Tar,
    TarGz,
    TarXz,
}

/// Ce qui est conservé du contenu téléchargé.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Layout {
    /// Un exécutable unique. `path` est son chemin dans l'archive (ignoré pour
    /// un fichier brut) ; il est installé sous `bin/<file_name>`.
    Executable { path: &'static str, file_name: &'static str },
    /// Arborescence complète conservée telle quelle. `root` est le dossier de
    /// l'archive qui devient la racine installée (vide : toute l'archive) et
    /// `entry_point` le chemin relatif de l'exécutable principal.
    Bundle { root: &'static str, entry_point: &'static str },
}

/// Version de release suivie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "tag")]
pub enum Release {
    /// Dernière release publiée.
    Latest,
    /// Tag précis.
    Tag(&'static str),
}

/// Sélection déterministe d'un asset de release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum AssetName {
    /// Nom exact.
    Exact { name: &'static str },
    /// Nom qui commence et finit par ces fragments ; la partie variable
    /// (souvent la version) ne peut contenir ni `/` ni `\`.
    Affixes { prefix: &'static str, suffix: &'static str },
}

impl AssetName {
    #[must_use]
    pub fn matches(self, candidate: &str) -> bool {
        match self {
            Self::Exact { name } => candidate == name,
            Self::Affixes { prefix, suffix } => candidate
                .strip_prefix(prefix)
                .and_then(|rest| rest.strip_suffix(suffix))
                .is_some_and(|middle| {
                    !middle.is_empty() && !middle.contains(['/', '\\']) && !middle.contains("..")
                }),
        }
    }
}

/// Asset d'une release GitHub. L'empreinte est lue sur GitHub au moment de
/// l'installation (champ `digest` de l'asset, ou fichier de sommes publié).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct GithubRelease {
    /// `propriétaire/dépôt`.
    pub repository: &'static str,
    pub release: Release,
    pub asset: AssetName,
    /// Fichier de sommes SHA-256 publié dans la même release, si l'asset n'a
    /// pas d'empreinte GitHub.
    pub checksums_asset: Option<&'static str>,
    pub format: ArchiveFormat,
    pub layout: Layout,
}

/// Téléchargement direct : l'empreinte est obligatoirement épinglée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct DirectDownload {
    pub url: &'static str,
    pub version: &'static str,
    pub sha256: &'static str,
    pub format: ArchiveFormat,
    pub layout: Layout,
}

/// Étape de compilation : programme et arguments séparés, jamais un shell.
/// Les arguments acceptent `{source}`, `{build}` et `{jobs}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct BuildStep {
    pub program: &'static str,
    pub args: &'static [&'static str],
}

/// Compilation depuis une archive de sources épinglée à un commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SourceBuild {
    pub url: &'static str,
    /// Version affichée et utilisée pour le dossier d'installation.
    pub version: &'static str,
    /// Commit exact des sources.
    pub commit: &'static str,
    pub sha256: &'static str,
    pub format: ArchiveFormat,
    /// Dossier racine des sources dans l'archive.
    pub root: &'static str,
    pub steps: &'static [BuildStep],
    /// Chemin de l'exécutable produit, relatif au dossier de build.
    pub output: &'static str,
    /// Nom de l'exécutable installé sous `bin/`.
    pub file_name: &'static str,
}

/// Installation qui demande une action humaine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Guidance {
    pub message: &'static str,
    pub url: Option<&'static str>,
}

/// Méthode d'installation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Source {
    /// Paquets installés ensemble par une seule commande du gestionnaire (un
    /// programme et ses données, comme les langues de Tesseract).
    Package {
        manager: PackageManager,
        packages: &'static [&'static str],
    },
    GithubRelease(GithubRelease),
    Download(DirectDownload),
    Build(SourceBuild),
    Guided(Guidance),
}

impl Source {
    /// Méthode exécutable sans intervention humaine.
    #[must_use]
    pub const fn is_automatic(self) -> bool {
        !matches!(self, Self::Guided(_))
    }

    /// Libellé court de la méthode.
    #[must_use]
    pub const fn kind_label(self) -> &'static str {
        match self {
            Self::Package { .. } => "paquet système",
            Self::GithubRelease(_) => "release GitHub",
            Self::Download(_) => "téléchargement direct",
            Self::Build(_) => "compilation",
            Self::Guided(_) => "installation manuelle",
        }
    }

    /// Description lisible de la source.
    #[must_use]
    pub fn describe(self) -> String {
        match self {
            Self::Package { manager, packages } => {
                let names =
                    packages.iter().map(|name| format!("`{name}`")).collect::<Vec<_>>().join(", ");
                let noun = if packages.len() > 1 { "paquets" } else { "paquet" };
                format!("{noun} {names} via {}", manager.display_name())
            }
            Self::GithubRelease(release) => match release.release {
                Release::Latest => format!("dernière release GitHub de {}", release.repository),
                Release::Tag(tag) => format!("release GitHub {}@{tag}", release.repository),
            },
            Self::Download(download) => {
                format!("téléchargement {} (version {})", download.url, download.version)
            }
            Self::Build(build) => {
                format!("compilation des sources {} ({})", build.version, build.commit)
            }
            Self::Guided(guidance) => match guidance.url {
                Some(url) => format!("{} ({url})", guidance.message),
                None => guidance.message.to_owned(),
            },
        }
    }
}

/// Une manière d'obtenir une ressource sur un ensemble de cibles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Candidate {
    pub target: TargetSelector,
    pub source: Source,
    /// Prérequis propres à cette méthode. Le gestionnaire d'un candidat
    /// paquet est ajouté automatiquement (voir [`Candidate::prerequisites`]).
    pub requires: &'static [ResourceId],
}

impl Candidate {
    /// Tous les prérequis de la méthode, gestionnaire de paquets compris.
    #[must_use]
    pub fn prerequisites(&self) -> Vec<ResourceId> {
        let mut prerequisites = Vec::with_capacity(self.requires.len().saturating_add(1));
        if let Source::Package { manager, .. } = self.source {
            prerequisites.push(manager.resource_id());
        }
        for requirement in self.requires {
            if !prerequisites.contains(requirement) {
                prerequisites.push(*requirement);
            }
        }
        prerequisites
    }

    /// Droits administrateur nécessaires.
    #[must_use]
    pub const fn needs_elevation(&self) -> bool {
        match self.source {
            Source::Package { manager, .. } => manager.needs_elevation(),
            _ => false,
        }
    }
}

/// Déclaration complète d'une ressource.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ResourceSpec {
    pub id: ResourceId,
    pub feature: Feature,
    pub importance: Importance,
    pub probe: Probe,
    pub locate: Locate,
    /// Candidats dans l'ordre de préférence.
    pub candidates: &'static [Candidate],
    /// Version minimale exigée de l'exécutable principal, lue dans la sortie
    /// de sa sonde. Une version plus ancienne rend la ressource inutilisable.
    pub minimum_version: Option<&'static str>,
}

/// Premier numéro de version (`0.15.1`, `v1.9.5`, `7.1`) d'un texte, en
/// composants numériques.
#[must_use]
pub fn parse_version(text: &str) -> Option<Vec<u64>> {
    text.split(|character: char| character.is_whitespace() || matches!(character, '(' | ')' | ','))
        .map(|token| token.trim_start_matches('v'))
        .find(|token| {
            token.contains('.')
                && token
                    .split('.')
                    .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        })
        .and_then(|token| token.split('.').map(|part| part.parse::<u64>().ok()).collect())
}

/// Vérifie qu'une sortie de sonde annonce au moins `minimum`.
pub fn check_minimum_version(output: &str, minimum: &str) -> Result<(), String> {
    let required = parse_version(minimum)
        .ok_or_else(|| format!("version minimale invalide dans le catalogue : {minimum}"))?;
    let found = output.lines().find_map(parse_version).ok_or_else(|| {
        format!("version illisible ; la version {minimum} ou plus récente est requise")
    })?;
    let rendered = found.iter().map(u64::to_string).collect::<Vec<_>>().join(".");
    if found >= required {
        Ok(())
    } else {
        Err(format!(
            "version {rendered} trop ancienne ; la version {minimum} ou plus récente est requise"
        ))
    }
}

#[cfg(test)]
mod version_tests {
    use super::{check_minimum_version, parse_version};

    #[test]
    fn versions_are_read_from_probe_output() {
        assert_eq!(parse_version("typst 0.15.1 (unknown commit)"), Some(vec![0, 15, 1]));
        assert_eq!(parse_version("whisper.cpp v1.9.5"), Some(vec![1, 9, 5]));
        assert_eq!(parse_version("ffmpeg version 7.1 Copyright"), Some(vec![7, 1]));
        assert_eq!(parse_version("aucune version"), None);
    }

    #[test]
    fn minimum_versions_compare_numerically() {
        assert!(check_minimum_version("typst 0.14.0", "0.14.0").is_ok());
        assert!(check_minimum_version("typst 0.15.10", "0.15.2").is_ok());
        assert!(check_minimum_version("typst 1.0.0", "0.14.0").is_ok());
        assert!(check_minimum_version("typst 0.13.1", "0.14.0").is_err());
        assert!(check_minimum_version("typst", "0.14.0").is_err());
    }
}
