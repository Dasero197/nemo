//! Résolution déclarative des dépendances externes de Nemo.
#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Linux,
    Macos,
    Windows,
}

impl Platform {
    #[must_use]
    pub fn current() -> Option<Self> {
        if cfg!(target_os = "linux") {
            Some(Self::Linux)
        } else if cfg!(target_os = "macos") {
            Some(Self::Macos)
        } else if cfg!(target_os = "windows") {
            Some(Self::Windows)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Architecture {
    X86_64,
    Aarch64,
    Unsupported,
}

impl Architecture {
    #[must_use]
    pub fn current() -> Self {
        if cfg!(target_arch = "x86_64") {
            Self::X86_64
        } else if cfg!(target_arch = "aarch64") {
            Self::Aarch64
        } else {
            Self::Unsupported
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DependencyId {
    Git,
    Cmake,
    Make,
    CPlusPlus,
    Curl,
    Tar,
    Xz,
    Homebrew,
    Winget,
    Ffmpeg,
    Ffprobe,
    Poppler,
    WhisperCli,
    WhisperModelSmall,
    Tesseract,
    Typst,
    Ollama,
    LlamaCpp,
}

impl DependencyId {
    /// Ensemble exhaustif des identifiants du catalogue.
    pub const ALL: [Self; 18] = [
        Self::Git,
        Self::Cmake,
        Self::Make,
        Self::CPlusPlus,
        Self::Curl,
        Self::Tar,
        Self::Xz,
        Self::Homebrew,
        Self::Winget,
        Self::Ffmpeg,
        Self::Ffprobe,
        Self::Poppler,
        Self::WhisperCli,
        Self::WhisperModelSmall,
        Self::Tesseract,
        Self::Typst,
        Self::Ollama,
        Self::LlamaCpp,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Git => "git",
            Self::Cmake => "cmake",
            Self::Make => "make",
            Self::CPlusPlus => "c_plus_plus",
            Self::Curl => "curl",
            Self::Tar => "tar",
            Self::Xz => "xz",
            Self::Homebrew => "homebrew",
            Self::Winget => "winget",
            Self::Ffmpeg => "ffmpeg",
            Self::Ffprobe => "ffprobe",
            Self::Poppler => "poppler",
            Self::WhisperCli => "whisper_cli",
            Self::WhisperModelSmall => "whisper_model_small",
            Self::Tesseract => "tesseract",
            Self::Typst => "typst",
            Self::Ollama => "ollama",
            Self::LlamaCpp => "llama_cpp",
        }
    }

    /// Nom d'exécutable principal déclaré dans le contrat de vérification.
    #[must_use]
    pub fn executable_name(self) -> Option<&'static str> {
        find_dependency(self).and_then(|spec| spec.verification.primary_executable())
    }

    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Git => "Git",
            Self::Cmake => "CMake",
            Self::Make => "outil de build natif (Make/MSBuild)",
            Self::CPlusPlus => "compilateur C++",
            Self::Curl => "outil de téléchargement HTTP",
            Self::Tar => "tar",
            Self::Xz => "XZ",
            Self::Homebrew => "Homebrew",
            Self::Winget => "WinGet",
            Self::Ffmpeg => "FFmpeg",
            Self::Ffprobe => "FFprobe",
            Self::Poppler => "Poppler",
            Self::WhisperCli => "whisper.cpp / whisper-cli",
            Self::WhisperModelSmall => "Modèle Whisper small",
            Self::Tesseract => "Tesseract OCR",
            Self::Typst => "Typst",
            Self::Ollama => "Ollama",
            Self::LlamaCpp => "llama.cpp",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Importance {
    /// Nécessaire au fonctionnement de la fonctionnalité associée.
    Required,
    /// Améliore une fonctionnalité facultative sans être requise par Nemo.
    Optional,
    /// Prérequis utilisé uniquement par le plan d'installation d'une autre dépendance.
    Conditional,
}

/// Méthode de vérification déclarée pour une dépendance.
///
/// Les variantes spécialisées décrivent les vérifications qui ne se réduisent
/// pas à l'exécution d'un seul binaire (toolchain, outils multiples, modèle).
/// Leur implémentation appartient aux consommateurs du catalogue, tandis que
/// le choix de la méthode reste centralisé ici.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationProbe {
    /// Vérifie un exécutable unique avec `verification_args`.
    Executable { name: &'static str },
    /// La dépendance est disponible si au moins un exécutable répond.
    AnyExecutable { names: &'static [&'static str] },
    /// La dépendance est disponible si tous les exécutables répondent.
    AllExecutables { names: &'static [&'static str] },
    /// Vérifie la présence d'un compilateur C++ adapté à la plateforme.
    CppCompiler { linux_names: &'static [&'static str], macos_name: &'static str },
    /// Vérifie les outils de build natifs adaptés à la plateforme.
    NativeBuildTool { unix_name: &'static str },
    /// Vérifie un outil de téléchargement HTTP adapté à la plateforme.
    HttpDownloader {
        unix_names: &'static [&'static str],
        windows_program: &'static str,
        windows_arguments: &'static [&'static str],
    },
    /// Vérifie whisper-cli en tenant compte des chemins Nemo personnalisés.
    WhisperCli {
        name: &'static str,
        override_env: &'static str,
        search_sibling: bool,
        user_bin_directories: &'static [&'static str],
    },
    /// Vérifie le fichier du modèle décrit dans le catalogue.
    ModelFile { config_key: &'static str, override_env: &'static str },
}

impl VerificationProbe {
    /// Premier exécutable représentatif du contrôle, pour les interfaces CLI.
    #[must_use]
    pub fn primary_executable(self) -> Option<&'static str> {
        self.primary_executable_on(Platform::Linux)
    }

    /// Exécutable ou outil représentatif sur une plateforme donnée.
    #[must_use]
    pub fn primary_executable_on(self, platform: Platform) -> Option<&'static str> {
        match self {
            Self::Executable { name } | Self::WhisperCli { name, .. } => Some(name),
            Self::AnyExecutable { names } | Self::AllExecutables { names } => {
                names.first().copied()
            }
            Self::CppCompiler { linux_names, macos_name } => match platform {
                Platform::Linux => linux_names.first().copied(),
                Platform::Macos => Some(macos_name),
                Platform::Windows => Some("Visual Studio Build Tools (C++ x64)"),
            },
            Self::NativeBuildTool { unix_name } => match platform {
                Platform::Linux | Platform::Macos => Some(unix_name),
                Platform::Windows => Some("Visual Studio Build Tools"),
            },
            Self::HttpDownloader { unix_names, windows_program, .. } => match platform {
                Platform::Windows => Some(windows_program),
                Platform::Linux | Platform::Macos => unix_names.first().copied(),
            },
            Self::ModelFile { .. } => None,
        }
    }

    /// Indique si cet exécutable fait partie du contrat déclaré.
    #[must_use]
    pub fn contains_executable(self, executable: &str) -> bool {
        match self {
            Self::Executable { name } | Self::WhisperCli { name, .. } => name == executable,
            Self::AnyExecutable { names } | Self::AllExecutables { names } => {
                names.contains(&executable)
            }
            Self::CppCompiler { linux_names, macos_name } => {
                linux_names.contains(&executable) || macos_name == executable
            }
            Self::NativeBuildTool { unix_name } => unix_name == executable,
            Self::HttpDownloader { unix_names, windows_program, .. } => {
                unix_names.contains(&executable) || windows_program == executable
            }
            Self::ModelFile { .. } => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionStrategy {
    PackageManager,
    GithubRelease,
    BuildFromSource,
    ModelDownload,
    UserProvided,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageManager {
    Apt,
    Dnf,
    Pacman,
    Homebrew,
    Winget,
}

impl PackageManager {
    /// Nom de la commande système utilisée pour détecter et invoquer le gestionnaire.
    #[must_use]
    pub const fn program_name(self) -> &'static str {
        match self {
            Self::Apt => "apt-get",
            Self::Dnf => "dnf",
            Self::Pacman => "pacman",
            Self::Homebrew => "brew",
            Self::Winget => "winget",
        }
    }

    /// Identifiant catalogue du gestionnaire lorsqu'il doit lui-même être
    /// installé comme prérequis. Les gestionnaires Linux sont détectés par
    /// distribution et n'ont pas d'installation système Nemo dédiée.
    #[must_use]
    pub const fn dependency_id(self) -> Option<DependencyId> {
        match self {
            Self::Homebrew => Some(DependencyId::Homebrew),
            Self::Winget => Some(DependencyId::Winget),
            Self::Apt | Self::Dnf | Self::Pacman => None,
        }
    }

    /// Déduit le gestionnaire Linux à partir de `ID` et `ID_LIKE` de os-release.
    /// La correspondance distributions/gestionnaires appartient au catalogue deps,
    /// pas à l'orchestrateur CLI.
    #[must_use]
    pub fn from_linux_os_release(contents: &str) -> Option<Self> {
        const DISTRIBUTIONS: &[(PackageManager, &[&str])] = &[
            (
                PackageManager::Apt,
                &[
                    "debian",
                    "ubuntu",
                    "linuxmint",
                    "pop",
                    "elementary",
                    "zorin",
                    "kali",
                    "raspbian",
                    "deepin",
                ],
            ),
            (
                PackageManager::Dnf,
                &["fedora", "rhel", "centos", "rocky", "almalinux", "ol", "amzn"],
            ),
            (PackageManager::Pacman, &["arch", "manjaro", "endeavouros", "artix"]),
        ];
        let identifiers = ["ID", "ID_LIKE"]
            .into_iter()
            .filter_map(|key| os_release_value(contents, key))
            .flat_map(|value| {
                value.split_whitespace().map(str::to_ascii_lowercase).collect::<Vec<_>>()
            })
            .collect::<HashSet<_>>();

        DISTRIBUTIONS.iter().find_map(|(manager, supported_ids)| {
            identifiers
                .iter()
                .any(|identifier| supported_ids.contains(&identifier.as_str()))
                .then_some(*manager)
        })
    }
}

fn os_release_value(contents: &str, key: &str) -> Option<String> {
    let raw = contents.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix('='))?.trim();
    let value = raw
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .or_else(|| raw.strip_prefix('\'').and_then(|value| value.strip_suffix('\'')))
        .unwrap_or(raw)
        .trim();
    (!value.is_empty()).then(|| value.to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionPolicy {
    Latest,
    Minimum,
    Pinned,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionCapability {
    NemoInstallable,
    Guided,
    UserOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageSource {
    pub platform: Platform,
    pub manager: PackageManager,
    pub package_id: &'static str,
    pub version_policy: VersionPolicy,
    pub pinned_version: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubReleaseSource {
    pub repository: &'static str,
    pub pinned_tag: &'static str,
    /// Plateforme sur laquelle l'archive publiée peut être installée.
    pub platform: Platform,
    /// Nom exact de l'asset attaché à la release.
    pub asset_name: &'static str,
    /// Chemin du binaire à extraire de l'archive.
    pub archive_binary_path: &'static str,
    /// Nom du binaire installé dans le répertoire utilisateur.
    pub binary_name: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildSource {
    /// Plateforme pour laquelle le script/cible de compilation est valide.
    pub platform: Platform,
    pub repository: &'static str,
    pub pinned_tag: &'static str,
    pub build_target: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelDownloadSource {
    pub repository: &'static str,
    /// Révision Git immuable du dépôt de modèles Hugging Face.
    pub revision: &'static str,
    pub filename: &'static str,
    /// SHA-256 hexadécimal du contenu téléchargé (pas du pointeur Git LFS/Xet).
    pub sha256_hex: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InstallSource {
    Package(PackageSource),
    GithubRelease(GithubReleaseSource),
    Build(BuildSource),
    ModelDownload(ModelDownloadSource),
    UserProvided { reason: &'static str },
}

impl InstallSource {
    #[must_use]
    pub const fn supported_on(self, platform: Platform) -> bool {
        match self {
            Self::Package(source) => matches!(
                (source.platform, platform),
                (Platform::Linux, Platform::Linux)
                    | (Platform::Macos, Platform::Macos)
                    | (Platform::Windows, Platform::Windows)
            ),
            Self::Build(source) => matches!(
                (source.platform, platform),
                (Platform::Linux, Platform::Linux)
                    | (Platform::Macos, Platform::Macos)
                    | (Platform::Windows, Platform::Windows)
            ),
            Self::GithubRelease(source) => matches!(
                (source.platform, platform),
                (Platform::Linux, Platform::Linux)
                    | (Platform::Macos, Platform::Macos)
                    | (Platform::Windows, Platform::Windows)
            ),
            Self::ModelDownload(_) | Self::UserProvided { .. } => true,
        }
    }

    #[must_use]
    pub const fn strategy(self) -> ResolutionStrategy {
        match self {
            Self::Package(_) => ResolutionStrategy::PackageManager,
            Self::GithubRelease(_) => ResolutionStrategy::GithubRelease,
            Self::Build(_) => ResolutionStrategy::BuildFromSource,
            Self::ModelDownload(_) => ResolutionStrategy::ModelDownload,
            Self::UserProvided { .. } => ResolutionStrategy::UserProvided,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ResolutionCandidate {
    pub source: InstallSource,
    pub capability: ResolutionCapability,
    pub prerequisites: &'static [DependencyId],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct DependencySpec {
    pub id: DependencyId,
    pub feature: Feature,
    pub importance: Importance,
    pub candidates: &'static [ResolutionCandidate],
    /// Contrat déclaratif de détection utilisé par `nemo doctor` et `nemo deps`.
    pub verification: VerificationProbe,
    pub verification_args: &'static [&'static str],
}

const HOMEBREW_PACKAGE_MANAGER_PREREQUISITES: &[DependencyId] = &[DependencyId::Homebrew];
const WINGET_PACKAGE_MANAGER_PREREQUISITES: &[DependencyId] = &[DependencyId::Winget];

const fn package_candidate(
    platform: Platform,
    manager: PackageManager,
    package_id: &'static str,
) -> ResolutionCandidate {
    let prerequisites = match manager {
        PackageManager::Homebrew => HOMEBREW_PACKAGE_MANAGER_PREREQUISITES,
        PackageManager::Winget => WINGET_PACKAGE_MANAGER_PREREQUISITES,
        PackageManager::Apt | PackageManager::Dnf | PackageManager::Pacman => &[],
    };
    ResolutionCandidate {
        source: InstallSource::Package(PackageSource {
            platform,
            manager,
            package_id,
            version_policy: VersionPolicy::Latest,
            pinned_version: None,
        }),
        capability: ResolutionCapability::NemoInstallable,
        prerequisites,
    }
}

const fn package_candidate_with_prerequisites(
    platform: Platform,
    manager: PackageManager,
    package_id: &'static str,
    prerequisites: &'static [DependencyId],
) -> ResolutionCandidate {
    let mut candidate = package_candidate(platform, manager, package_id);
    candidate.prerequisites = prerequisites;
    candidate
}

const fn whisper_build_candidate(
    platform: Platform,
    prerequisites: &'static [DependencyId],
) -> ResolutionCandidate {
    ResolutionCandidate {
        source: InstallSource::Build(BuildSource {
            platform,
            repository: "ggml-org/whisper.cpp",
            pinned_tag: "v1.9.5",
            build_target: "whisper-cli",
        }),
        capability: ResolutionCapability::NemoInstallable,
        prerequisites,
    }
}

const WHISPER_UNIX_PREREQUISITES: &[DependencyId] =
    &[DependencyId::Git, DependencyId::Cmake, DependencyId::CPlusPlus, DependencyId::Make];
const WHISPER_WINDOWS_PREREQUISITES: &[DependencyId] =
    &[DependencyId::Git, DependencyId::Cmake, DependencyId::CPlusPlus];

/// Source de vérité des dépendances : fonctionnalités, criticité,
/// vérification système et stratégies de résolution par plateforme.
pub const DEPENDENCY_CATALOG: &[DependencySpec] = &[
    DependencySpec {
        id: DependencyId::Git,
        feature: Feature::BuildTools,
        importance: Importance::Conditional,
        verification: VerificationProbe::Executable { name: "git" },
        candidates: &[
            package_candidate(Platform::Linux, PackageManager::Apt, "git"),
            package_candidate(Platform::Linux, PackageManager::Dnf, "git"),
            package_candidate(Platform::Linux, PackageManager::Pacman, "git"),
            package_candidate(Platform::Macos, PackageManager::Homebrew, "git"),
            package_candidate(Platform::Windows, PackageManager::Winget, "Git.Git"),
            ResolutionCandidate {
                source: InstallSource::UserProvided {
                    reason: "installe Git depuis https://git-scm.com/downloads",
                },
                capability: ResolutionCapability::Guided,
                prerequisites: &[],
            },
        ],
        verification_args: &["--version"],
    },
    DependencySpec {
        id: DependencyId::Cmake,
        feature: Feature::BuildTools,
        importance: Importance::Conditional,
        verification: VerificationProbe::Executable { name: "cmake" },
        candidates: &[
            package_candidate(Platform::Linux, PackageManager::Apt, "cmake"),
            package_candidate(Platform::Linux, PackageManager::Dnf, "cmake"),
            package_candidate(Platform::Linux, PackageManager::Pacman, "cmake"),
            package_candidate(Platform::Macos, PackageManager::Homebrew, "cmake"),
            package_candidate(Platform::Windows, PackageManager::Winget, "Kitware.CMake"),
            ResolutionCandidate {
                source: InstallSource::UserProvided {
                    reason: "installe CMake depuis https://cmake.org/download/",
                },
                capability: ResolutionCapability::Guided,
                prerequisites: &[],
            },
        ],
        verification_args: &["--version"],
    },
    DependencySpec {
        id: DependencyId::Make,
        feature: Feature::BuildTools,
        importance: Importance::Conditional,
        verification: VerificationProbe::NativeBuildTool { unix_name: "make" },
        candidates: &[
            package_candidate(Platform::Linux, PackageManager::Apt, "make"),
            package_candidate(Platform::Linux, PackageManager::Dnf, "make"),
            package_candidate(Platform::Linux, PackageManager::Pacman, "make"),
            ResolutionCandidate {
                source: InstallSource::UserProvided {
                    reason: "installe GNU Make (paquet make sous Linux, Xcode Command Line Tools sous macOS ou les outils de build compatibles Windows)",
                },
                capability: ResolutionCapability::Guided,
                prerequisites: &[],
            },
        ],
        verification_args: &["--version"],
    },
    DependencySpec {
        id: DependencyId::CPlusPlus,
        feature: Feature::BuildTools,
        importance: Importance::Conditional,
        verification: VerificationProbe::CppCompiler {
            linux_names: &["c++", "g++", "clang++"],
            macos_name: "clang++",
        },
        candidates: &[
            package_candidate(Platform::Linux, PackageManager::Apt, "build-essential"),
            package_candidate_with_prerequisites(
                Platform::Linux,
                PackageManager::Dnf,
                "gcc-c++",
                &[DependencyId::Make],
            ),
            package_candidate(Platform::Linux, PackageManager::Pacman, "base-devel"),
            ResolutionCandidate {
                source: InstallSource::UserProvided {
                    reason: "installe un compilateur C++ adapté à ta plateforme (GCC/Clang, Xcode Command Line Tools ou Visual Studio Build Tools avec les outils C++ x64)",
                },
                capability: ResolutionCapability::Guided,
                prerequisites: &[],
            },
        ],
        verification_args: &["--version"],
    },
    DependencySpec {
        id: DependencyId::Curl,
        feature: Feature::BuildTools,
        importance: Importance::Conditional,
        verification: VerificationProbe::HttpDownloader {
            unix_names: &["curl", "wget", "wget2"],
            windows_program: "powershell.exe",
            windows_arguments: &["-NoProfile", "-Command", "exit 0"],
        },
        candidates: &[
            package_candidate(Platform::Linux, PackageManager::Apt, "curl"),
            package_candidate(Platform::Linux, PackageManager::Dnf, "curl"),
            package_candidate(Platform::Linux, PackageManager::Pacman, "curl"),
            package_candidate(Platform::Macos, PackageManager::Homebrew, "curl"),
            ResolutionCandidate {
                source: InstallSource::UserProvided {
                    reason: "installe curl ou wget pour télécharger les modèles ; Windows peut utiliser Invoke-WebRequest fourni par PowerShell",
                },
                capability: ResolutionCapability::UserOnly,
                prerequisites: &[],
            },
        ],
        verification_args: &["--version"],
    },
    DependencySpec {
        id: DependencyId::Tar,
        feature: Feature::BuildTools,
        importance: Importance::Conditional,
        verification: VerificationProbe::Executable { name: "tar" },
        candidates: &[
            package_candidate(Platform::Linux, PackageManager::Apt, "tar"),
            package_candidate(Platform::Linux, PackageManager::Dnf, "tar"),
            package_candidate(Platform::Linux, PackageManager::Pacman, "tar"),
            ResolutionCandidate {
                source: InstallSource::UserProvided {
                    reason: "installe tar depuis les dépôts de ta distribution",
                },
                capability: ResolutionCapability::Guided,
                prerequisites: &[],
            },
        ],
        verification_args: &["--version"],
    },
    DependencySpec {
        id: DependencyId::Xz,
        feature: Feature::BuildTools,
        importance: Importance::Conditional,
        verification: VerificationProbe::Executable { name: "xz" },
        candidates: &[
            package_candidate(Platform::Linux, PackageManager::Apt, "xz-utils"),
            package_candidate(Platform::Linux, PackageManager::Dnf, "xz"),
            package_candidate(Platform::Linux, PackageManager::Pacman, "xz"),
            ResolutionCandidate {
                source: InstallSource::UserProvided {
                    reason: "installe xz-utils (ou l'équivalent fourni par ta distribution)",
                },
                capability: ResolutionCapability::Guided,
                prerequisites: &[],
            },
        ],
        verification_args: &["--version"],
    },
    DependencySpec {
        id: DependencyId::Homebrew,
        feature: Feature::BuildTools,
        importance: Importance::Conditional,
        verification: VerificationProbe::Executable {
            name: PackageManager::Homebrew.program_name(),
        },
        candidates: &[ResolutionCandidate {
            source: InstallSource::UserProvided {
                reason: "installe Homebrew depuis https://brew.sh ; Nemo ne lance pas l'installeur privilégié à ta place",
            },
            capability: ResolutionCapability::Guided,
            prerequisites: &[],
        }],
        verification_args: &["--version"],
    },
    DependencySpec {
        id: DependencyId::Winget,
        feature: Feature::BuildTools,
        importance: Importance::Conditional,
        verification: VerificationProbe::Executable { name: PackageManager::Winget.program_name() },
        candidates: &[ResolutionCandidate {
            source: InstallSource::UserProvided {
                reason: "installe ou mets à jour App Installer depuis Microsoft Store pour obtenir WinGet",
            },
            capability: ResolutionCapability::Guided,
            prerequisites: &[],
        }],
        verification_args: &["--version"],
    },
    DependencySpec {
        id: DependencyId::Ffmpeg,
        feature: Feature::Audio,
        importance: Importance::Required,
        verification: VerificationProbe::Executable { name: "ffmpeg" },
        candidates: &[
            package_candidate(Platform::Linux, PackageManager::Apt, "ffmpeg"),
            package_candidate(Platform::Linux, PackageManager::Dnf, "ffmpeg-free"),
            package_candidate(Platform::Linux, PackageManager::Pacman, "ffmpeg"),
            package_candidate(Platform::Macos, PackageManager::Homebrew, "ffmpeg"),
            package_candidate(Platform::Windows, PackageManager::Winget, "Gyan.FFmpeg"),
            ResolutionCandidate {
                source: InstallSource::UserProvided {
                    reason: "installe FFmpeg depuis https://ffmpeg.org/download.html",
                },
                capability: ResolutionCapability::Guided,
                prerequisites: &[],
            },
        ],
        verification_args: &["-version"],
    },
    DependencySpec {
        id: DependencyId::Ffprobe,
        feature: Feature::Audio,
        importance: Importance::Required,
        verification: VerificationProbe::Executable { name: "ffprobe" },
        candidates: &[
            package_candidate(Platform::Linux, PackageManager::Apt, "ffmpeg"),
            package_candidate(Platform::Linux, PackageManager::Dnf, "ffmpeg-free"),
            package_candidate(Platform::Linux, PackageManager::Pacman, "ffmpeg"),
            package_candidate(Platform::Macos, PackageManager::Homebrew, "ffmpeg"),
            package_candidate(Platform::Windows, PackageManager::Winget, "Gyan.FFmpeg"),
            ResolutionCandidate {
                source: InstallSource::UserProvided {
                    reason: "FFprobe est fourni avec FFmpeg : https://ffmpeg.org/download.html",
                },
                capability: ResolutionCapability::Guided,
                prerequisites: &[],
            },
        ],
        verification_args: &["-version"],
    },
    DependencySpec {
        id: DependencyId::Poppler,
        feature: Feature::PdfExtraction,
        importance: Importance::Required,
        verification: VerificationProbe::AllExecutables {
            names: &["pdftotext", "pdfimages", "pdftoppm"],
        },
        candidates: &[
            ResolutionCandidate {
                source: InstallSource::Package(PackageSource {
                    platform: Platform::Linux,
                    manager: PackageManager::Apt,
                    package_id: "poppler-utils",
                    version_policy: VersionPolicy::Latest,
                    pinned_version: None,
                }),
                capability: ResolutionCapability::NemoInstallable,
                prerequisites: &[],
            },
            ResolutionCandidate {
                source: InstallSource::Package(PackageSource {
                    platform: Platform::Linux,
                    manager: PackageManager::Dnf,
                    package_id: "poppler-utils",
                    version_policy: VersionPolicy::Latest,
                    pinned_version: None,
                }),
                capability: ResolutionCapability::NemoInstallable,
                prerequisites: &[],
            },
            ResolutionCandidate {
                source: InstallSource::Package(PackageSource {
                    platform: Platform::Linux,
                    manager: PackageManager::Pacman,
                    package_id: "poppler",
                    version_policy: VersionPolicy::Latest,
                    pinned_version: None,
                }),
                capability: ResolutionCapability::NemoInstallable,
                prerequisites: &[],
            },
            package_candidate(Platform::Macos, PackageManager::Homebrew, "poppler"),
            package_candidate(Platform::Windows, PackageManager::Winget, "oschwartz10612.Poppler"),
            ResolutionCandidate {
                source: InstallSource::UserProvided {
                    reason: "installe les outils Poppler depuis https://poppler.freedesktop.org",
                },
                capability: ResolutionCapability::Guided,
                prerequisites: &[],
            },
        ],
        verification_args: &["-v"],
    },
    DependencySpec {
        id: DependencyId::WhisperCli,
        feature: Feature::Asr,
        importance: Importance::Required,
        verification: VerificationProbe::WhisperCli {
            name: "whisper-cli",
            override_env: "NEMO_WHISPER_CLI_BIN",
            search_sibling: true,
            user_bin_directories: &[".local", "bin"],
        },
        candidates: &[
            whisper_build_candidate(Platform::Linux, WHISPER_UNIX_PREREQUISITES),
            whisper_build_candidate(Platform::Macos, WHISPER_UNIX_PREREQUISITES),
            whisper_build_candidate(Platform::Windows, WHISPER_WINDOWS_PREREQUISITES),
        ],
        verification_args: &["--version"],
    },
    DependencySpec {
        id: DependencyId::WhisperModelSmall,
        feature: Feature::Asr,
        importance: Importance::Required,
        verification: VerificationProbe::ModelFile {
            config_key: "transcription.model",
            override_env: "NEMO_WHISPER_MODEL",
        },
        candidates: &[ResolutionCandidate {
            source: InstallSource::ModelDownload(ModelDownloadSource {
                repository: "ggerganov/whisper.cpp",
                revision: "fb5ed9369c26eaf08392504d8446da431e0fffb9",
                filename: "ggml-small.bin",
                sha256_hex: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
            }),
            capability: ResolutionCapability::NemoInstallable,
            prerequisites: &[DependencyId::WhisperCli, DependencyId::Curl],
        }],
        verification_args: &[],
    },
    DependencySpec {
        id: DependencyId::Tesseract,
        feature: Feature::Ocr,
        importance: Importance::Optional,
        verification: VerificationProbe::Executable { name: "tesseract" },
        candidates: &[
            package_candidate(Platform::Linux, PackageManager::Apt, "tesseract-ocr"),
            package_candidate(Platform::Linux, PackageManager::Dnf, "tesseract"),
            package_candidate(Platform::Linux, PackageManager::Pacman, "tesseract"),
            package_candidate(Platform::Macos, PackageManager::Homebrew, "tesseract"),
            package_candidate(
                Platform::Windows,
                PackageManager::Winget,
                "UB-Mannheim.TesseractOCR",
            ),
            ResolutionCandidate {
                source: InstallSource::UserProvided {
                    reason: "consulte https://tesseract-ocr.github.io pour une installation adaptée au système",
                },
                capability: ResolutionCapability::Guided,
                prerequisites: &[],
            },
        ],
        verification_args: &["--version"],
    },
    DependencySpec {
        id: DependencyId::Typst,
        feature: Feature::PdfExport,
        importance: Importance::Optional,
        verification: VerificationProbe::Executable { name: "typst" },
        candidates: &[
            // Arch fournit Typst dans ses dépôts officiels : préférer Pacman.
            package_candidate(Platform::Linux, PackageManager::Pacman, "typst"),
            // Ubuntu et Fedora ne proposent pas systématiquement le paquet `typst`.
            // Utiliser l'archive Linux officielle, épinglée et autonome (musl).
            ResolutionCandidate {
                source: InstallSource::GithubRelease(GithubReleaseSource {
                    repository: "typst/typst",
                    pinned_tag: "v0.15.1",
                    platform: Platform::Linux,
                    asset_name: "typst-x86_64-unknown-linux-musl.tar.xz",
                    archive_binary_path: "typst-x86_64-unknown-linux-musl/typst",
                    binary_name: "typst",
                }),
                capability: ResolutionCapability::NemoInstallable,
                prerequisites: &[DependencyId::Curl, DependencyId::Tar, DependencyId::Xz],
            },
            package_candidate(Platform::Macos, PackageManager::Homebrew, "typst"),
            package_candidate(Platform::Windows, PackageManager::Winget, "Typst.Typst"),
            ResolutionCandidate {
                source: InstallSource::UserProvided {
                    reason: "consulte https://typst.app pour une version adaptée au système",
                },
                capability: ResolutionCapability::Guided,
                prerequisites: &[],
            },
        ],
        verification_args: &["--version"],
    },
    DependencySpec {
        id: DependencyId::Ollama,
        feature: Feature::LlmLocal,
        importance: Importance::Optional,
        verification: VerificationProbe::Executable { name: "ollama" },
        candidates: &[
            package_candidate(Platform::Macos, PackageManager::Homebrew, "ollama"),
            package_candidate(Platform::Windows, PackageManager::Winget, "Ollama.Ollama"),
            ResolutionCandidate {
                source: InstallSource::UserProvided {
                    reason: "installe Ollama depuis https://ollama.com/download selon ta plateforme",
                },
                capability: ResolutionCapability::Guided,
                prerequisites: &[],
            },
        ],
        verification_args: &["--version"],
    },
    DependencySpec {
        id: DependencyId::LlamaCpp,
        feature: Feature::LlmLocal,
        importance: Importance::Optional,
        verification: VerificationProbe::Executable { name: "llama-cli" },
        candidates: &[ResolutionCandidate {
            source: InstallSource::UserProvided {
                reason: "llama.cpp doit être installé séparément selon le runtime et l'accélération souhaités",
            },
            capability: ResolutionCapability::UserOnly,
            prerequisites: &[],
        }],
        verification_args: &["--version"],
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolutionContext {
    pub platform: Platform,
    pub architecture: Architecture,
    pub package_manager: Option<PackageManager>,
}

impl ResolutionContext {
    /// Cibles couvertes par les archives officielles Nemo.
    #[must_use]
    pub const fn is_supported_release_target(self) -> bool {
        matches!(
            (self.platform, self.architecture),
            (Platform::Linux, Architecture::X86_64)
                | (Platform::Macos, Architecture::X86_64 | Architecture::Aarch64)
                | (Platform::Windows, Architecture::X86_64)
        )
    }

    #[must_use]
    pub fn current() -> Option<Self> {
        Platform::current().map(|platform| Self {
            platform,
            architecture: Architecture::current(),
            package_manager: None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogError {
    UnsupportedPlatform,
    DependencyNotFound,
    UnsupportedArchitecture,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolutionStep {
    pub dependency: &'static DependencySpec,
    pub candidate: &'static ResolutionCandidate,
}

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum ResolutionError {
    #[error("dépendance absente du catalogue : {0:?}")]
    DependencyNotFound(DependencyId),
    #[error("aucune source déclarée pour {0:?} sur la plateforme choisie")]
    NoCompatibleSource(DependencyId),
    #[error("cycle détecté dans le graphe de dépendances autour de {0:?}")]
    DependencyCycle(DependencyId),
    #[error("architecture non prise en charge")]
    UnsupportedArchitecture,
}

#[must_use]
pub fn find_dependency(id: DependencyId) -> Option<&'static DependencySpec> {
    DEPENDENCY_CATALOG.iter().find(|dependency| dependency.id == id)
}

#[must_use]
pub fn find_executable(executable: &str) -> Option<&'static DependencySpec> {
    DEPENDENCY_CATALOG
        .iter()
        .find(|dependency| dependency.verification.contains_executable(executable))
}

pub fn candidates_for(
    id: DependencyId,
    context: ResolutionContext,
) -> Result<Vec<ResolutionCandidate>, CatalogError> {
    if !context.is_supported_release_target() {
        return Err(CatalogError::UnsupportedArchitecture);
    }
    let dependency = find_dependency(id).ok_or(CatalogError::DependencyNotFound)?;
    let candidates = dependency
        .candidates
        .iter()
        .filter(|candidate| candidate.source.supported_on(context.platform))
        .copied()
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        return Err(CatalogError::UnsupportedPlatform);
    }
    Ok(candidates)
}

pub fn resolve_plan(
    root: DependencyId,
    context: ResolutionContext,
) -> Result<Vec<ResolutionStep>, ResolutionError> {
    if !context.is_supported_release_target() {
        return Err(ResolutionError::UnsupportedArchitecture);
    }
    let mut visiting = Vec::new();
    let mut visited = HashSet::new();
    let mut plan = Vec::new();
    resolve_dependency(root, context, &mut visiting, &mut visited, &mut plan)?;
    Ok(plan)
}

fn resolve_dependency(
    id: DependencyId,
    context: ResolutionContext,
    visiting: &mut Vec<DependencyId>,
    visited: &mut HashSet<DependencyId>,
    plan: &mut Vec<ResolutionStep>,
) -> Result<(), ResolutionError> {
    if visited.contains(&id) {
        return Ok(());
    }
    if visiting.contains(&id) {
        return Err(ResolutionError::DependencyCycle(id));
    }
    let spec = find_dependency(id).ok_or(ResolutionError::DependencyNotFound(id))?;
    let candidate = spec
        .candidates
        .iter()
        .find(|candidate| match candidate.source {
            InstallSource::Package(source) => {
                source.platform == context.platform
                    && Some(source.manager) == context.package_manager
            }
            _ => candidate.source.supported_on(context.platform),
        })
        .ok_or(ResolutionError::NoCompatibleSource(id))?;

    visiting.push(id);
    for prerequisite in candidate.prerequisites {
        resolve_dependency(*prerequisite, context, visiting, visited, plan)?;
    }
    let popped = visiting.pop();
    debug_assert_eq!(popped, Some(id));
    visited.insert(id);
    plan.push(ResolutionStep { dependency: spec, candidate });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_has_unique_dependency_ids() {
        let mut seen = std::collections::HashSet::new();
        assert!(DEPENDENCY_CATALOG.iter().all(|item| seen.insert(item.id)));
    }

    #[test]
    fn whisper_source_is_pinned() {
        let Some(whisper) = find_dependency(DependencyId::WhisperCli) else {
            panic!("whisper doit être enregistré");
        };
        assert!(whisper.candidates.iter().any(|candidate| {
            matches!(
                candidate.source,
                InstallSource::Build(BuildSource { pinned_tag: "v1.9.5", .. })
            )
        }));
    }

    #[test]
    fn candidate_lookup_rejects_unsupported_architecture() {
        let context = ResolutionContext {
            platform: Platform::Linux,
            architecture: Architecture::Aarch64,
            package_manager: None,
        };
        assert_eq!(
            candidates_for(DependencyId::Ffmpeg, context),
            Err(CatalogError::UnsupportedArchitecture)
        );
    }

    #[test]
    fn catalog_contains_every_declared_dependency_id_once() {
        assert_eq!(DEPENDENCY_CATALOG.len(), DependencyId::ALL.len());
        assert!(DependencyId::ALL.into_iter().all(|id| find_dependency(id).is_some()));
    }

    #[test]
    fn every_dependency_has_a_complete_verification_contract() {
        assert!(DEPENDENCY_CATALOG.iter().all(|spec| match spec.verification {
            VerificationProbe::Executable { name } => {
                !name.is_empty() && !spec.verification_args.is_empty()
            }
            VerificationProbe::AnyExecutable { names }
            | VerificationProbe::AllExecutables { names } => {
                !names.is_empty()
                    && names.iter().all(|name| !name.is_empty())
                    && !spec.verification_args.is_empty()
            }
            VerificationProbe::CppCompiler { linux_names, macos_name } => {
                !linux_names.is_empty()
                    && linux_names.iter().all(|name| !name.is_empty())
                    && !macos_name.is_empty()
                    && !spec.verification_args.is_empty()
            }
            VerificationProbe::NativeBuildTool { unix_name } => {
                !unix_name.is_empty() && !spec.verification_args.is_empty()
            }
            VerificationProbe::HttpDownloader {
                unix_names,
                windows_program,
                windows_arguments,
            } => {
                !unix_names.is_empty()
                    && unix_names.iter().all(|name| !name.is_empty())
                    && !windows_program.is_empty()
                    && !windows_arguments.is_empty()
                    && !spec.verification_args.is_empty()
            }
            VerificationProbe::WhisperCli { name, override_env, user_bin_directories, .. } => {
                spec.id == DependencyId::WhisperCli
                    && !name.is_empty()
                    && !override_env.is_empty()
                    && !user_bin_directories.is_empty()
                    && user_bin_directories.iter().all(|part| !part.is_empty())
                    && !spec.verification_args.is_empty()
            }
            VerificationProbe::ModelFile { config_key, override_env } => {
                spec.id == DependencyId::WhisperModelSmall
                    && !config_key.is_empty()
                    && !override_env.is_empty()
                    && spec.verification_args.is_empty()
            }
        }));
    }

    #[test]
    fn verification_targets_are_platform_specific() {
        let Some(curl) = find_dependency(DependencyId::Curl) else {
            panic!("curl doit être enregistré");
        };
        assert_eq!(
            curl.verification.primary_executable_on(Platform::Windows),
            Some("powershell.exe")
        );
        let Some(compiler) = find_dependency(DependencyId::CPlusPlus) else {
            panic!("le compilateur C++ doit être enregistré");
        };
        assert_eq!(
            compiler.verification.primary_executable_on(Platform::Windows),
            Some("Visual Studio Build Tools (C++ x64)")
        );
    }

    #[test]
    fn whisper_model_is_checked_as_a_catalogued_model_file() {
        assert_eq!(
            find_dependency(DependencyId::WhisperModelSmall).map(|spec| spec.verification),
            Some(VerificationProbe::ModelFile {
                config_key: "transcription.model",
                override_env: "NEMO_WHISPER_MODEL",
            })
        );
    }

    #[test]
    fn poppler_diagnostic_requires_every_tool_used_by_pdf_extraction() {
        assert_eq!(
            find_dependency(DependencyId::Poppler).map(|spec| spec.verification),
            Some(VerificationProbe::AllExecutables {
                names: &["pdftotext", "pdfimages", "pdftoppm"]
            })
        );
    }

    #[test]
    fn catalog_distinguishes_required_optional_and_conditional_dependencies() {
        let importance = |id| find_dependency(id).map(|spec| spec.importance);
        assert_eq!(importance(DependencyId::Ffmpeg), Some(Importance::Required));
        assert_eq!(importance(DependencyId::Tesseract), Some(Importance::Optional));
        assert_eq!(importance(DependencyId::Git), Some(Importance::Conditional));
        assert_eq!(importance(DependencyId::Homebrew), Some(Importance::Conditional));
        assert_eq!(importance(DependencyId::Winget), Some(Importance::Conditional));
    }

    #[test]
    fn every_package_candidate_declares_its_non_system_manager_prerequisite() {
        assert!(DEPENDENCY_CATALOG.iter().all(|dependency| {
            dependency.candidates.iter().all(|candidate| match candidate.source {
                InstallSource::Package(source) => source
                    .manager
                    .dependency_id()
                    .is_none_or(|manager_id| candidate.prerequisites.contains(&manager_id)),
                _ => true,
            })
        }));
    }

    #[test]
    fn whisper_build_prerequisites_match_each_platform_script() {
        let spec = find_dependency(DependencyId::WhisperCli)
            .unwrap_or_else(|| panic!("whisper-cli doit être enregistré"));
        for platform in [Platform::Linux, Platform::Macos] {
            let candidate = spec.candidates.iter().find(|candidate| {
                matches!(candidate.source, InstallSource::Build(source) if source.platform == platform)
            }).unwrap_or_else(|| panic!("candidat de build absent pour {platform:?}"));
            assert!(candidate.prerequisites.contains(&DependencyId::Make));
        }
        let windows = spec.candidates.iter().find(|candidate| {
            matches!(candidate.source, InstallSource::Build(source) if source.platform == Platform::Windows)
        }).unwrap_or_else(|| panic!("candidat de build Windows absent"));
        assert!(!windows.prerequisites.contains(&DependencyId::Make));
        assert!(windows.prerequisites.contains(&DependencyId::CPlusPlus));
    }

    #[test]
    fn package_manager_dependencies_are_declared_in_the_catalogue() {
        assert_eq!(PackageManager::Homebrew.dependency_id(), Some(DependencyId::Homebrew));
        assert_eq!(PackageManager::Winget.dependency_id(), Some(DependencyId::Winget));
        assert_eq!(PackageManager::Apt.dependency_id(), None);
        assert_eq!(PackageManager::Dnf.dependency_id(), None);
        assert_eq!(PackageManager::Pacman.dependency_id(), None);
        assert_eq!(
            find_dependency(DependencyId::Homebrew)
                .and_then(|spec| spec.verification.primary_executable()),
            Some(PackageManager::Homebrew.program_name())
        );
        assert_eq!(
            find_dependency(DependencyId::Winget)
                .and_then(|spec| spec.verification.primary_executable()),
            Some(PackageManager::Winget.program_name())
        );
    }

    #[test]
    fn every_conditional_dependency_is_referenced_as_a_prerequisite() {
        assert!(
            DEPENDENCY_CATALOG
                .iter()
                .filter(|spec| spec.importance == Importance::Conditional)
                .all(|conditional| {
                    DEPENDENCY_CATALOG
                        .iter()
                        .flat_map(|spec| spec.candidates)
                        .flat_map(|candidate| candidate.prerequisites)
                        .any(|id| *id == conditional.id)
                })
        );
    }

    #[test]
    fn catalog_prerequisites_resolve_to_registered_dependencies() {
        assert!(DEPENDENCY_CATALOG.iter().all(|dependency| {
            dependency
                .candidates
                .iter()
                .flat_map(|candidate| candidate.prerequisites)
                .all(|id| find_dependency(*id).is_some())
        }));
    }

    #[test]
    fn platform_resolution_filters_package_manager_candidates() {
        let context = ResolutionContext {
            platform: Platform::Windows,
            architecture: Architecture::X86_64,
            package_manager: None,
        };
        let Ok(candidates) = candidates_for(DependencyId::Ffmpeg, context) else {
            panic!("Windows doit avoir une méthode d'installation");
        };
        assert!(candidates.iter().all(|candidate| candidate.source.supported_on(context.platform)));
        assert!(candidates.iter().any(|candidate| {
            matches!(
                candidate.source,
                InstallSource::Package(PackageSource { manager: PackageManager::Winget, .. })
            )
        }));
    }

    #[test]
    fn github_release_source_is_restricted_to_its_declared_platform() {
        let Some(source) = find_dependency(DependencyId::Typst).and_then(|spec| {
            spec.candidates.iter().find_map(|candidate| match candidate.source {
                InstallSource::GithubRelease(source) => Some(source),
                _ => None,
            })
        }) else {
            panic!("la source GitHub Release de Typst doit être déclarée");
        };

        let install_source = InstallSource::GithubRelease(source);
        assert!(install_source.supported_on(Platform::Linux));
        assert!(!install_source.supported_on(Platform::Macos));
        assert!(!install_source.supported_on(Platform::Windows));
    }

    #[test]
    fn resolution_orders_prerequisites_before_whisper_and_model() {
        let context = ResolutionContext {
            platform: Platform::Linux,
            architecture: Architecture::X86_64,
            package_manager: Some(PackageManager::Apt),
        };
        let Ok(plan) = resolve_plan(DependencyId::WhisperModelSmall, context) else {
            panic!("le plan Whisper doit être résoluble");
        };
        let resolved = plan.iter().map(|step| step.dependency.id).collect::<Vec<_>>();
        assert_eq!(
            resolved,
            [
                DependencyId::Git,
                DependencyId::Cmake,
                DependencyId::CPlusPlus,
                DependencyId::Make,
                DependencyId::WhisperCli,
                DependencyId::Curl,
                DependencyId::WhisperModelSmall,
            ]
        );
    }

    #[test]
    fn whisper_build_plan_excludes_make_on_windows() {
        let context = ResolutionContext {
            platform: Platform::Windows,
            architecture: Architecture::X86_64,
            package_manager: None,
        };
        let plan = resolve_plan(DependencyId::WhisperCli, context)
            .unwrap_or_else(|error| panic!("plan Windows non résolu : {error}"));
        let resolved = plan.iter().map(|step| step.dependency.id).collect::<Vec<_>>();
        assert_eq!(
            resolved,
            [
                DependencyId::Git,
                DependencyId::Cmake,
                DependencyId::CPlusPlus,
                DependencyId::WhisperCli
            ]
        );
    }

    #[test]
    fn dnf_compiler_plan_includes_make() {
        let context = ResolutionContext {
            platform: Platform::Linux,
            architecture: Architecture::X86_64,
            package_manager: Some(PackageManager::Dnf),
        };
        let plan = resolve_plan(DependencyId::WhisperCli, context)
            .unwrap_or_else(|error| panic!("plan DNF non résolu : {error}"));
        assert!(plan.iter().any(|step| step.dependency.id == DependencyId::Make));
    }

    #[test]
    fn resolver_uses_declared_manual_fallback_without_package_manager() {
        let context = ResolutionContext {
            platform: Platform::Linux,
            architecture: Architecture::X86_64,
            package_manager: None,
        };
        let Ok(plan) = resolve_plan(DependencyId::Ffmpeg, context) else {
            panic!("le fallback manuel doit être disponible");
        };
        assert!(matches!(plan[0].candidate.source, InstallSource::UserProvided { .. }));
    }
    #[test]
    fn model_download_is_immutable_and_has_a_sha256_digest() {
        let Some(model) = find_dependency(DependencyId::WhisperModelSmall).and_then(|spec| {
            spec.candidates.iter().find_map(|candidate| match candidate.source {
                InstallSource::ModelDownload(source) => Some(source),
                _ => None,
            })
        }) else {
            panic!("source de modèle enregistrée");
        };
        assert_eq!(model.revision.len(), 40);
        assert!(model.revision.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(model.sha256_hex.len(), 64);
        assert!(model.sha256_hex.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }

    #[test]
    fn detects_linux_package_managers_from_os_release_metadata() {
        assert_eq!(
            PackageManager::from_linux_os_release("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n"),
            Some(PackageManager::Apt)
        );
        assert_eq!(
            PackageManager::from_linux_os_release("NAME=Fedora\nID=fedora\nVERSION_ID=45\n"),
            Some(PackageManager::Dnf)
        );
        assert_eq!(
            PackageManager::from_linux_os_release("ID=endeavouros\nID_LIKE=\"arch\"\n"),
            Some(PackageManager::Pacman)
        );
        assert_eq!(
            PackageManager::from_linux_os_release("ID=opensuse-tumbleweed\nID_LIKE=suse\n"),
            None
        );
        assert_eq!(
            PackageManager::from_linux_os_release("ID='fedora'\n"),
            Some(PackageManager::Dnf)
        );
    }

    #[test]
    fn package_managers_are_explicit_catalogue_prerequisites() {
        let Some(ffmpeg) = find_dependency(DependencyId::Ffmpeg) else {
            panic!("FFmpeg catalogué");
        };
        assert!(ffmpeg.candidates.iter().any(|candidate| {
            matches!(
                candidate.source,
                InstallSource::Package(PackageSource {
                    platform: Platform::Macos,
                    manager: PackageManager::Homebrew,
                    ..
                })
            ) && candidate.prerequisites == [DependencyId::Homebrew]
        }));
        assert!(ffmpeg.candidates.iter().any(|candidate| {
            matches!(
                candidate.source,
                InstallSource::Package(PackageSource {
                    platform: Platform::Windows,
                    manager: PackageManager::Winget,
                    ..
                })
            ) && candidate.prerequisites == [DependencyId::Winget]
        }));
        assert!(find_dependency(DependencyId::Homebrew).is_some());
        assert!(find_dependency(DependencyId::Winget).is_some());
    }

    #[test]
    fn windows_package_ids_match_the_catalogued_tools() {
        let Some(poppler) = find_dependency(DependencyId::Poppler) else {
            panic!("Poppler catalogué");
        };
        assert!(poppler.candidates.iter().any(|candidate| matches!(
            candidate.source,
            InstallSource::Package(PackageSource {
                platform: Platform::Windows,
                manager: PackageManager::Winget,
                package_id: "oschwartz10612.Poppler",
                ..
            })
        )));
        let Some(typst) = find_dependency(DependencyId::Typst) else {
            panic!("Typst catalogué");
        };
        assert!(typst.candidates.iter().any(|candidate| matches!(
            candidate.source,
            InstallSource::Package(PackageSource {
                platform: Platform::Windows,
                manager: PackageManager::Winget,
                package_id: "Typst.Typst",
                ..
            })
        )));
    }

    #[test]
    fn typst_resolution_uses_supported_installers_per_platform() {
        let linux_context = |manager| ResolutionContext {
            platform: Platform::Linux,
            architecture: Architecture::X86_64,
            package_manager: Some(manager),
        };

        for manager in [PackageManager::Apt, PackageManager::Dnf] {
            let plan = resolve_plan(DependencyId::Typst, linux_context(manager))
                .unwrap_or_else(|error| panic!("plan Typst {manager:?} non résolu : {error}"));
            let Some(step) = plan.last() else {
                panic!("le plan Typst doit contenir sa dépendance racine en dernière étape");
            };
            let InstallSource::GithubRelease(source) = step.candidate.source else {
                panic!("Ubuntu/Fedora doivent utiliser l'archive officielle Typst");
            };
            assert_eq!(source.repository, "typst/typst");
            assert_eq!(source.pinned_tag, "v0.15.1");
            assert_eq!(source.asset_name, "typst-x86_64-unknown-linux-musl.tar.xz");
            assert_eq!(
                step.candidate.prerequisites,
                &[DependencyId::Curl, DependencyId::Tar, DependencyId::Xz]
            );
            assert_eq!(step.candidate.capability, ResolutionCapability::NemoInstallable);
        }

        let arch = resolve_plan(DependencyId::Typst, linux_context(PackageManager::Pacman))
            .unwrap_or_else(|error| panic!("plan Typst Arch non résolu : {error}"));
        assert!(matches!(
            arch.last().map(|step| step.candidate.source),
            Some(InstallSource::Package(PackageSource {
                manager: PackageManager::Pacman,
                package_id: "typst",
                ..
            }))
        ));

        let macos = resolve_plan(
            DependencyId::Typst,
            ResolutionContext {
                platform: Platform::Macos,
                architecture: Architecture::Aarch64,
                package_manager: Some(PackageManager::Homebrew),
            },
        )
        .unwrap_or_else(|error| panic!("plan Typst macOS non résolu : {error}"));
        assert!(matches!(
            macos.last().map(|step| step.candidate.source),
            Some(InstallSource::Package(PackageSource {
                manager: PackageManager::Homebrew,
                package_id: "typst",
                ..
            }))
        ));

        let windows = resolve_plan(
            DependencyId::Typst,
            ResolutionContext {
                platform: Platform::Windows,
                architecture: Architecture::X86_64,
                package_manager: Some(PackageManager::Winget),
            },
        )
        .unwrap_or_else(|error| panic!("plan Typst Windows non résolu : {error}"));
        assert!(matches!(
            windows.last().map(|step| step.candidate.source),
            Some(InstallSource::Package(PackageSource {
                manager: PackageManager::Winget,
                package_id: "Typst.Typst",
                ..
            }))
        ));
    }

    #[test]
    fn every_catalogue_dependency_resolves_without_cycles_on_supported_targets() {
        let contexts = [
            ResolutionContext {
                platform: Platform::Linux,
                architecture: Architecture::X86_64,
                package_manager: Some(PackageManager::Apt),
            },
            ResolutionContext {
                platform: Platform::Linux,
                architecture: Architecture::X86_64,
                package_manager: Some(PackageManager::Dnf),
            },
            ResolutionContext {
                platform: Platform::Linux,
                architecture: Architecture::X86_64,
                package_manager: Some(PackageManager::Pacman),
            },
            ResolutionContext {
                platform: Platform::Macos,
                architecture: Architecture::Aarch64,
                package_manager: Some(PackageManager::Homebrew),
            },
            ResolutionContext {
                platform: Platform::Windows,
                architecture: Architecture::X86_64,
                package_manager: Some(PackageManager::Winget),
            },
        ];
        for context in contexts {
            for dependency in DEPENDENCY_CATALOG {
                resolve_plan(dependency.id, context).unwrap_or_else(|error| {
                    panic!(
                        "résolution impossible de {:?} sur {:?}/{:?} avec {:?}: {error}",
                        dependency.id,
                        context.platform,
                        context.architecture,
                        context.package_manager
                    )
                });
            }
        }
    }

    #[test]
    fn official_release_targets_match_the_release_matrix() {
        for (platform, architecture, supported) in [
            (Platform::Linux, Architecture::X86_64, true),
            (Platform::Linux, Architecture::Aarch64, false),
            (Platform::Macos, Architecture::X86_64, true),
            (Platform::Macos, Architecture::Aarch64, true),
            (Platform::Windows, Architecture::X86_64, true),
            (Platform::Windows, Architecture::Aarch64, false),
        ] {
            let context = ResolutionContext { platform, architecture, package_manager: None };
            assert_eq!(context.is_supported_release_target(), supported);
        }
    }
}
