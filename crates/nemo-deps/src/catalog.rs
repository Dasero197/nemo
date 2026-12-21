//! Catalogue de toutes les ressources externes de Nemo : où les trouver selon
//! la cible, dans quel ordre essayer les sources et avec quels prérequis.

use crate::managers::PackageManager;
use crate::model::{
    ArchiveFormat, AssetName, BuildStep, Candidate, DirectDownload, Feature, GithubRelease,
    Guidance, Importance, Layout, Locate, Probe, Release, ResourceId, ResourceSpec, Source,
    SourceBuild,
};
use crate::target::{Abi, Arch, Os, Target, TargetSelector};

const fn package(os: Os, manager: PackageManager, packages: &'static [&'static str]) -> Candidate {
    Candidate {
        target: TargetSelector::os(os),
        source: Source::Package { manager, packages },
        requires: &[],
    }
}

const fn apt(packages: &'static [&'static str]) -> Candidate {
    package(Os::Linux, PackageManager::Apt, packages)
}

const fn dnf(packages: &'static [&'static str]) -> Candidate {
    package(Os::Linux, PackageManager::Dnf, packages)
}

const fn pacman(packages: &'static [&'static str]) -> Candidate {
    package(Os::Linux, PackageManager::Pacman, packages)
}

const fn brew(packages: &'static [&'static str]) -> Candidate {
    package(Os::Macos, PackageManager::Homebrew, packages)
}

const fn winget(packages: &'static [&'static str]) -> Candidate {
    package(Os::Windows, PackageManager::Winget, packages)
}

const fn guided(os: Os, message: &'static str, url: Option<&'static str>) -> Candidate {
    Candidate {
        target: TargetSelector::os(os),
        source: Source::Guided(Guidance { message, url }),
        requires: &[],
    }
}

/// Même indication sur les trois systèmes.
const fn guided_everywhere(message: &'static str, url: Option<&'static str>) -> [Candidate; 3] {
    [
        guided(Os::Linux, message, url),
        guided(Os::Macos, message, url),
        guided(Os::Windows, message, url),
    ]
}

const fn manager_spec(manager: PackageManager, guidance: &'static [Candidate]) -> ResourceSpec {
    ResourceSpec {
        id: manager.resource_id(),
        feature: Feature::PackageManagement,
        importance: Importance::Conditional,
        probe: Probe::PackageManager(manager),
        locate: Locate::PATH_ONLY,
        candidates: guidance,
        minimum_version: None,
    }
}

const VERSION_ARG: &[&str] = &["--version"];

// ---------------------------------------------------------------------------
// Gestionnaires de paquets : toujours guidés, jamais amorcés par Nemo.
// ---------------------------------------------------------------------------

const APT_CANDIDATES: &[Candidate] = &[guided(
    Os::Linux,
    "APT est fourni par Debian, Ubuntu et leurs dérivées ; il ne s'installe pas sur une autre distribution",
    None,
)];
const DNF_CANDIDATES: &[Candidate] = &[guided(
    Os::Linux,
    "DNF est fourni par Fedora, RHEL et leurs dérivées ; il ne s'installe pas sur une autre distribution",
    None,
)];
const PACMAN_CANDIDATES: &[Candidate] = &[guided(
    Os::Linux,
    "Pacman est fourni par Arch Linux et ses dérivées ; il ne s'installe pas sur une autre distribution",
    None,
)];
const HOMEBREW_CANDIDATES: &[Candidate] = &[guided(
    Os::Macos,
    "installe Homebrew en suivant la procédure officielle ; Nemo ne lance pas d'installeur privilégié à ta place",
    Some("https://brew.sh"),
)];
const WINGET_CANDIDATES: &[Candidate] = &[guided(
    Os::Windows,
    "installe ou mets à jour « App Installer » depuis le Microsoft Store pour obtenir WinGet",
    Some("https://learn.microsoft.com/windows/package-manager/winget/"),
)];

// ---------------------------------------------------------------------------
// Outils de compilation (prérequis conditionnels des compilations).
// ---------------------------------------------------------------------------

const CMAKE_GUIDE: [Candidate; 3] =
    guided_everywhere("installe CMake", Some("https://cmake.org/download/"));
const CMAKE_CANDIDATES: &[Candidate] = &[
    apt(&["cmake"]),
    dnf(&["cmake"]),
    pacman(&["cmake"]),
    brew(&["cmake"]),
    winget(&["Kitware.CMake"]),
    CMAKE_GUIDE[0],
    CMAKE_GUIDE[1],
    CMAKE_GUIDE[2],
];

const BUILD_TOOLS_CANDIDATES: &[Candidate] = &[
    apt(&["make"]),
    dnf(&["make"]),
    pacman(&["make"]),
    guided(Os::Linux, "installe GNU Make depuis les dépôts de ta distribution", None),
    guided(
        Os::Macos,
        "installe les Xcode Command Line Tools avec `xcode-select --install`",
        Some("https://developer.apple.com/xcode/resources/"),
    ),
    guided(
        Os::Windows,
        "installe Visual Studio Build Tools avec la charge de travail « Développement Desktop en C++ »",
        Some("https://visualstudio.microsoft.com/downloads/"),
    ),
];

const CPP_CANDIDATES: &[Candidate] = &[
    apt(&["build-essential"]),
    dnf(&["gcc-c++"]),
    pacman(&["base-devel"]),
    guided(
        Os::Linux,
        "installe GCC ou Clang avec le support C++ depuis les dépôts de ta distribution",
        None,
    ),
    guided(
        Os::Macos,
        "installe les Xcode Command Line Tools avec `xcode-select --install`",
        Some("https://developer.apple.com/xcode/resources/"),
    ),
    guided(
        Os::Windows,
        "installe Visual Studio Build Tools avec les outils C++ x64",
        Some("https://visualstudio.microsoft.com/downloads/"),
    ),
];

// ---------------------------------------------------------------------------
// Ressources fonctionnelles.
// ---------------------------------------------------------------------------

const FFMPEG_GUIDE: [Candidate; 3] = guided_everywhere(
    "installe FFmpeg (FFprobe est fourni avec)",
    Some("https://ffmpeg.org/download.html"),
);
const FFMPEG_CANDIDATES: &[Candidate] = &[
    apt(&["ffmpeg"]),
    dnf(&["ffmpeg-free"]),
    pacman(&["ffmpeg"]),
    brew(&["ffmpeg"]),
    winget(&["Gyan.FFmpeg"]),
    FFMPEG_GUIDE[0],
    FFMPEG_GUIDE[1],
    FFMPEG_GUIDE[2],
];

const POPPLER_GUIDE: [Candidate; 3] =
    guided_everywhere("installe les outils Poppler", Some("https://poppler.freedesktop.org"));
const POPPLER_CANDIDATES: &[Candidate] = &[
    apt(&["poppler-utils"]),
    dnf(&["poppler-utils"]),
    pacman(&["poppler"]),
    brew(&["poppler"]),
    winget(&["oschwartz10612.Poppler"]),
    POPPLER_GUIDE[0],
    POPPLER_GUIDE[1],
    POPPLER_GUIDE[2],
];

const TESSERACT_GUIDE: [Candidate; 3] =
    guided_everywhere("installe Tesseract OCR", Some("https://tesseract-ocr.github.io"));
const TESSERACT_CANDIDATES: &[Candidate] = &[
    // Langues utilisées par Nemo (`fra`, `eng`) installées avec le moteur.
    apt(&["tesseract-ocr", "tesseract-ocr-eng", "tesseract-ocr-fra"]),
    dnf(&["tesseract", "tesseract-langpack-eng", "tesseract-langpack-fra"]),
    // Nommer les langues évite que Pacman choisisse seul un fournisseur de
    // `tessdata` (le premier par ordre alphabétique).
    pacman(&["tesseract", "tesseract-data-eng", "tesseract-data-fra"]),
    brew(&["tesseract", "tesseract-lang"]),
    // Installeur officiel du projet Tesseract : installation machine (UAC),
    // dans `%ProgramFiles%\Tesseract-OCR`, sans ajout au PATH.
    winget(&["tesseract-ocr.tesseract"]),
    TESSERACT_GUIDE[0],
    TESSERACT_GUIDE[1],
    TESSERACT_GUIDE[2],
];

/// Version de Typst installée par Nemo quand aucun paquet ne convient.
const TYPST_TAG: &str = "v0.15.1";
/// Plus ancienne version de Typst qui compile les documents de Nemo : les
/// options `--package-path`/`--package-cache-path` et `par(spacing:)` datent de
/// 0.12 ; 0.14.0 est la plus ancienne version vérifiée sur tous les modèles.
const TYPST_MINIMUM_VERSION: &str = "0.14.0";

const fn typst_release(
    target: TargetSelector,
    asset: &'static str,
    format: ArchiveFormat,
    root: &'static str,
    entry_point: &'static str,
) -> Candidate {
    Candidate {
        target,
        source: Source::GithubRelease(GithubRelease {
            repository: "typst/typst",
            release: Release::Tag(TYPST_TAG),
            asset: AssetName::Exact { name: asset },
            checksums_asset: None,
            format,
            // Le bundle garde LICENSE et NOTICE à côté de l'exécutable.
            layout: Layout::Bundle { root, entry_point },
        }),
        requires: &[],
    }
}

const TYPST_GUIDE: [Candidate; 3] = guided_everywhere("installe Typst", Some("https://typst.app"));
const TYPST_CANDIDATES: &[Candidate] = &[
    // Arch fournit Typst dans ses dépôts officiels.
    pacman(&["typst"]),
    typst_release(
        TargetSelector::exact(Os::Linux, Arch::X86_64),
        "typst-x86_64-unknown-linux-musl.tar.xz",
        ArchiveFormat::TarXz,
        "typst-x86_64-unknown-linux-musl",
        "typst",
    ),
    typst_release(
        TargetSelector::exact(Os::Linux, Arch::Aarch64),
        "typst-aarch64-unknown-linux-musl.tar.xz",
        ArchiveFormat::TarXz,
        "typst-aarch64-unknown-linux-musl",
        "typst",
    ),
    // Homebrew ne publie plus de binaires (bottles) pour les Mac Intel :
    // il y compilerait Typst ; la release officielle est préférée.
    Candidate {
        target: TargetSelector::exact(Os::Macos, Arch::Aarch64),
        source: Source::Package { manager: PackageManager::Homebrew, packages: &["typst"] },
        requires: &[],
    },
    typst_release(
        TargetSelector::exact(Os::Macos, Arch::X86_64),
        "typst-x86_64-apple-darwin.tar.xz",
        ArchiveFormat::TarXz,
        "typst-x86_64-apple-darwin",
        "typst",
    ),
    typst_release(
        TargetSelector::exact(Os::Macos, Arch::Aarch64),
        "typst-aarch64-apple-darwin.tar.xz",
        ArchiveFormat::TarXz,
        "typst-aarch64-apple-darwin",
        "typst",
    ),
    winget(&["Typst.Typst"]),
    typst_release(
        TargetSelector::exact(Os::Windows, Arch::X86_64),
        "typst-x86_64-pc-windows-msvc.zip",
        ArchiveFormat::Zip,
        "typst-x86_64-pc-windows-msvc",
        "typst.exe",
    ),
    typst_release(
        TargetSelector::exact(Os::Windows, Arch::Aarch64),
        "typst-aarch64-pc-windows-msvc.zip",
        ArchiveFormat::Zip,
        "typst-aarch64-pc-windows-msvc",
        "typst.exe",
    ),
    TYPST_GUIDE[0],
    TYPST_GUIDE[1],
    TYPST_GUIDE[2],
];

/// Le worker suit toujours la dernière release : il garantit lui-même sa
/// compatibilité avec le protocole demandé par Nemo.
const fn worker_release(
    target: TargetSelector,
    target_label: &'static str,
    suffix: &'static str,
    format: ArchiveFormat,
    entry_point: &'static str,
) -> Candidate {
    Candidate {
        target,
        source: Source::GithubRelease(GithubRelease {
            repository: "Dasero197/nemo_faster_whisper_worker",
            release: Release::Latest,
            asset: AssetName::Affixes { prefix: "nemo-faster-whisper-worker-v", suffix },
            checksums_asset: Some("SHA256SUMS.txt"),
            format,
            layout: Layout::Bundle { root: target_label, entry_point },
        }),
        requires: &[],
    }
}

const WORKER_GUIDE: [Candidate; 3] = guided_everywhere(
    "installe le bundle du worker depuis ses releases, ou définis NEMO_FASTER_WHISPER_WORKER_BIN",
    Some("https://github.com/Dasero197/nemo_faster_whisper_worker/releases"),
);
const WORKER_CANDIDATES: &[Candidate] = &[
    worker_release(
        TargetSelector::exact_abi(Os::Linux, Arch::X86_64, Abi::Gnu),
        "nemo-faster-whisper-worker-linux-x86_64",
        "-linux-x86_64.tar.gz",
        ArchiveFormat::TarGz,
        "bin/nemo-faster-whisper-worker",
    ),
    worker_release(
        TargetSelector::exact(Os::Macos, Arch::X86_64),
        "nemo-faster-whisper-worker-macos-x86_64",
        "-macos-x86_64.tar.gz",
        ArchiveFormat::TarGz,
        "bin/nemo-faster-whisper-worker",
    ),
    worker_release(
        TargetSelector::exact(Os::Macos, Arch::Aarch64),
        "nemo-faster-whisper-worker-macos-aarch64",
        "-macos-aarch64.tar.gz",
        ArchiveFormat::TarGz,
        "bin/nemo-faster-whisper-worker",
    ),
    worker_release(
        TargetSelector::exact(Os::Windows, Arch::X86_64),
        "nemo-faster-whisper-worker-windows-x86_64",
        "-windows-x86_64.zip",
        ArchiveFormat::Zip,
        "nemo-faster-whisper-worker.exe",
    ),
    WORKER_GUIDE[0],
    WORKER_GUIDE[1],
    WORKER_GUIDE[2],
];

/// whisper.cpp v1.9.6, épinglé au commit exact de son tag. L'archive des
/// sources est vérifiée par son empreinte SHA-256 avant extraction.
const WHISPER_CPP_VERSION: &str = "v1.9.6";
const WHISPER_CPP_COMMIT: &str = "96ec4d9823e9d0211944172da35f9f29134af990";
const WHISPER_CPP_ARCHIVE_SHA256: &str =
    "4d46e659151f31535b3947e322a58b0c604d3cbe93dfb284294e989a19d25ad7";
const WHISPER_CPP_URL: &str = "https://github.com/ggml-org/whisper.cpp/archive/96ec4d9823e9d0211944172da35f9f29134af990.tar.gz";
const WHISPER_CPP_STEPS: &[BuildStep] = &[
    BuildStep {
        program: "cmake",
        args: &[
            "-S",
            "{source}",
            "-B",
            "{build}",
            "-DCMAKE_BUILD_TYPE=Release",
            "-DGGML_NATIVE=ON",
            // Binaire autonome : aucune bibliothèque partagée liée au dossier de build.
            "-DBUILD_SHARED_LIBS=OFF",
            "-DWHISPER_BUILD_TESTS=OFF",
            "-DWHISPER_BUILD_SERVER=OFF",
            // Version affichée sans suffixe « -dev ».
            "-DWHISPER_BUILD_IS_DEV=OFF",
            // Même dossier de sortie quel que soit le générateur : les
            // générateurs multi-configurations (Visual Studio) n'y ajoutent
            // pas de sous-dossier « Release ».
            "-DCMAKE_RUNTIME_OUTPUT_DIRECTORY_RELEASE={build}/out",
        ],
    },
    BuildStep {
        program: "cmake",
        args: &[
            "--build",
            "{build}",
            "--config",
            "Release",
            "--target",
            "whisper-cli",
            "--parallel",
            "{jobs}",
        ],
    },
];

const fn whisper_build(
    os: Os,
    output: &'static str,
    file_name: &'static str,
    requires: &'static [ResourceId],
) -> Candidate {
    Candidate {
        target: TargetSelector::os(os),
        source: Source::Build(SourceBuild {
            url: WHISPER_CPP_URL,
            version: WHISPER_CPP_VERSION,
            commit: WHISPER_CPP_COMMIT,
            sha256: WHISPER_CPP_ARCHIVE_SHA256,
            format: ArchiveFormat::TarGz,
            root: "whisper.cpp-96ec4d9823e9d0211944172da35f9f29134af990",
            steps: WHISPER_CPP_STEPS,
            output,
            file_name,
        }),
        requires,
    }
}

const WHISPER_UNIX_BUILD_REQUIREMENTS: &[ResourceId] =
    &[ResourceId::Cmake, ResourceId::CppCompiler, ResourceId::NativeBuildTools];
const WHISPER_WINDOWS_BUILD_REQUIREMENTS: &[ResourceId] =
    &[ResourceId::Cmake, ResourceId::CppCompiler, ResourceId::NativeBuildTools];

const WHISPER_GUIDE: [Candidate; 3] = guided_everywhere(
    "compile whisper.cpp et définis NEMO_WHISPER_CLI_BIN",
    Some("https://github.com/ggml-org/whisper.cpp"),
);
const WHISPER_CANDIDATES: &[Candidate] = &[
    brew(&["whisper.cpp"]),
    // Arch fournit whisper-cli dans ses dépôts officiels. Les paquets Fedora
    // n'ont que les bibliothèques, et Debian/Ubuntu stables n'en ont pas.
    pacman(&["whisper-cpp"]),
    whisper_build(Os::Linux, "out/whisper-cli", "whisper-cli", WHISPER_UNIX_BUILD_REQUIREMENTS),
    whisper_build(Os::Macos, "out/whisper-cli", "whisper-cli", WHISPER_UNIX_BUILD_REQUIREMENTS),
    whisper_build(
        Os::Windows,
        "out/whisper-cli.exe",
        "whisper-cli.exe",
        WHISPER_WINDOWS_BUILD_REQUIREMENTS,
    ),
    WHISPER_GUIDE[0],
    WHISPER_GUIDE[1],
    WHISPER_GUIDE[2],
];

const OLLAMA_GUIDE: [Candidate; 3] =
    guided_everywhere("installe Ollama selon ta plateforme", Some("https://ollama.com/download"));
const OLLAMA_CANDIDATES: &[Candidate] = &[
    // Le paquet Fedora a des mois de retard sur Ollama : le guide officiel
    // lui est préféré.
    pacman(&["ollama"]),
    brew(&["ollama"]),
    winget(&["Ollama.Ollama"]),
    OLLAMA_GUIDE[0],
    OLLAMA_GUIDE[1],
    OLLAMA_GUIDE[2],
];

const LLAMA_GUIDE: [Candidate; 3] = guided_everywhere(
    "installe llama.cpp selon le runtime et l'accélération souhaités",
    Some("https://github.com/ggml-org/llama.cpp"),
);
const LLAMA_CANDIDATES: &[Candidate] = &[
    dnf(&["llama-cpp"]),
    pacman(&["llama-cpp"]),
    brew(&["llama.cpp"]),
    // Build Vulkan publiée par ggml-org (x64 et arm64).
    winget(&["ggml.llamacpp"]),
    LLAMA_GUIDE[0],
    LLAMA_GUIDE[1],
    LLAMA_GUIDE[2],
];

/// Version de DeepFilterNet installée par Nemo. Le modèle DeepFilterNet3 est
/// embarqué dans l'exécutable. Les assets de la release ne portent pas
/// d'empreinte GitHub : chacune est épinglée ici, mesurée sur l'asset publié.
const DEEP_FILTER_VERSION: &str = "0.5.6";

const fn deep_filter_download(
    target: TargetSelector,
    url: &'static str,
    sha256: &'static str,
    file_name: &'static str,
) -> Candidate {
    Candidate {
        target,
        source: Source::Download(DirectDownload {
            url,
            version: DEEP_FILTER_VERSION,
            sha256,
            format: ArchiveFormat::Raw,
            layout: Layout::Executable { path: "", file_name },
        }),
        requires: &[],
    }
}

const DEEP_FILTER_GUIDE: [Candidate; 3] = guided_everywhere(
    "télécharge l'exécutable deep-filter de DeepFilterNet pour ta plateforme et place-le dans le PATH",
    Some("https://github.com/Rikorose/DeepFilterNet/releases"),
);
const DEEP_FILTER_CANDIDATES: &[Candidate] = &[
    // Binaire musl statique : il fonctionne sur toute distribution x86_64.
    deep_filter_download(
        TargetSelector::exact(Os::Linux, Arch::X86_64),
        "https://github.com/Rikorose/DeepFilterNet/releases/download/v0.5.6/deep-filter-0.5.6-x86_64-unknown-linux-musl",
        "70775e251eee44c0f2451a1e833326cf8bcbbe304d3e7cd12851e6fce72ef7da",
        "deep-filter",
    ),
    deep_filter_download(
        TargetSelector::exact_abi(Os::Linux, Arch::Aarch64, Abi::Gnu),
        "https://github.com/Rikorose/DeepFilterNet/releases/download/v0.5.6/deep-filter-0.5.6-aarch64-unknown-linux-gnu",
        "14e02a1c0028f3ca0bdf83b62b3336e56ba0556894ef295a95e8573f06557166",
        "deep-filter",
    ),
    deep_filter_download(
        TargetSelector::exact(Os::Macos, Arch::X86_64),
        "https://github.com/Rikorose/DeepFilterNet/releases/download/v0.5.6/deep-filter-0.5.6-x86_64-apple-darwin",
        "d3be84003acb7c23e738ad7f70a158ec779a8d233a82e7fa3e717d112eb5b50f",
        "deep-filter",
    ),
    deep_filter_download(
        TargetSelector::exact(Os::Macos, Arch::Aarch64),
        "https://github.com/Rikorose/DeepFilterNet/releases/download/v0.5.6/deep-filter-0.5.6-aarch64-apple-darwin",
        "4601e7f4e4c03e59a4c5b5000216ef3add3e808799cfccd95e14e83ea4611081",
        "deep-filter",
    ),
    deep_filter_download(
        TargetSelector::exact(Os::Windows, Arch::X86_64),
        "https://github.com/Rikorose/DeepFilterNet/releases/download/v0.5.6/deep-filter-0.5.6-x86_64-pc-windows-msvc.exe",
        "75e11fa16445f560cb6b021521ddb89e89270d13b83089705d98776f58fd7915",
        "deep-filter.exe",
    ),
    DEEP_FILTER_GUIDE[0],
    DEEP_FILTER_GUIDE[1],
    DEEP_FILTER_GUIDE[2],
];

/// Source de vérité de toutes les ressources externes de Nemo.
pub const RESOURCE_CATALOG: &[ResourceSpec] = &[
    ResourceSpec {
        id: ResourceId::Ffmpeg,
        feature: Feature::Audio,
        importance: Importance::Required,
        probe: Probe::Executable { name: "ffmpeg", args: &["-version"] },
        locate: Locate::PATH_ONLY,
        candidates: FFMPEG_CANDIDATES,
        minimum_version: None,
    },
    ResourceSpec {
        id: ResourceId::Ffprobe,
        feature: Feature::Audio,
        importance: Importance::Required,
        probe: Probe::Executable { name: "ffprobe", args: &["-version"] },
        locate: Locate::PATH_ONLY,
        candidates: FFMPEG_CANDIDATES,
        minimum_version: None,
    },
    ResourceSpec {
        id: ResourceId::DeepFilter,
        feature: Feature::Audio,
        importance: Importance::Optional,
        probe: Probe::Executable { name: "deep-filter", args: VERSION_ARG },
        locate: Locate {
            override_env: Some("NEMO_DEEP_FILTER_BIN"),
            sibling: false,
            user_bin: true,
            program_files: None,
        },
        candidates: DEEP_FILTER_CANDIDATES,
        minimum_version: Some(DEEP_FILTER_VERSION),
    },
    ResourceSpec {
        id: ResourceId::Poppler,
        feature: Feature::PdfExtraction,
        importance: Importance::Required,
        probe: Probe::AllExecutables {
            names: &["pdftotext", "pdfimages", "pdftoppm", "pdfinfo"],
            args: &["-v"],
        },
        locate: Locate::PATH_ONLY,
        candidates: POPPLER_CANDIDATES,
        minimum_version: None,
    },
    ResourceSpec {
        id: ResourceId::FasterWhisperWorker,
        feature: Feature::Asr,
        importance: Importance::Optional,
        probe: Probe::Executable { name: "nemo-faster-whisper-worker", args: VERSION_ARG },
        locate: Locate {
            override_env: Some("NEMO_FASTER_WHISPER_WORKER_BIN"),
            sibling: true,
            user_bin: true,
            program_files: None,
        },
        candidates: WORKER_CANDIDATES,
        minimum_version: None,
    },
    ResourceSpec {
        id: ResourceId::WhisperCli,
        feature: Feature::Asr,
        importance: Importance::Optional,
        probe: Probe::Executable { name: "whisper-cli", args: VERSION_ARG },
        locate: Locate {
            override_env: Some("NEMO_WHISPER_CLI_BIN"),
            sibling: true,
            user_bin: true,
            program_files: None,
        },
        candidates: WHISPER_CANDIDATES,
        minimum_version: None,
    },
    ResourceSpec {
        id: ResourceId::Tesseract,
        feature: Feature::Ocr,
        importance: Importance::Optional,
        probe: Probe::Executable { name: "tesseract", args: VERSION_ARG },
        locate: Locate { program_files: Some("Tesseract-OCR"), ..Locate::PATH_ONLY },
        candidates: TESSERACT_CANDIDATES,
        minimum_version: None,
    },
    ResourceSpec {
        id: ResourceId::Typst,
        feature: Feature::PdfExport,
        importance: Importance::Optional,
        probe: Probe::Executable { name: "typst", args: VERSION_ARG },
        locate: Locate::PATH_ONLY,
        candidates: TYPST_CANDIDATES,
        minimum_version: Some(TYPST_MINIMUM_VERSION),
    },
    ResourceSpec {
        id: ResourceId::Ollama,
        feature: Feature::LlmLocal,
        importance: Importance::Optional,
        probe: Probe::Executable { name: "ollama", args: VERSION_ARG },
        locate: Locate::PATH_ONLY,
        candidates: OLLAMA_CANDIDATES,
        minimum_version: None,
    },
    ResourceSpec {
        id: ResourceId::LlamaCpp,
        feature: Feature::LlmLocal,
        importance: Importance::Optional,
        probe: Probe::Executable { name: "llama-cli", args: VERSION_ARG },
        locate: Locate::PATH_ONLY,
        candidates: LLAMA_CANDIDATES,
        minimum_version: None,
    },
    ResourceSpec {
        id: ResourceId::Cmake,
        feature: Feature::BuildTools,
        importance: Importance::Conditional,
        probe: Probe::Executable { name: "cmake", args: VERSION_ARG },
        locate: Locate::PATH_ONLY,
        candidates: CMAKE_CANDIDATES,
        minimum_version: None,
    },
    ResourceSpec {
        id: ResourceId::NativeBuildTools,
        feature: Feature::BuildTools,
        importance: Importance::Conditional,
        probe: Probe::NativeBuildTools,
        locate: Locate::PATH_ONLY,
        candidates: BUILD_TOOLS_CANDIDATES,
        minimum_version: None,
    },
    ResourceSpec {
        id: ResourceId::CppCompiler,
        feature: Feature::BuildTools,
        importance: Importance::Conditional,
        probe: Probe::CppCompiler,
        locate: Locate::PATH_ONLY,
        candidates: CPP_CANDIDATES,
        minimum_version: None,
    },
    manager_spec(PackageManager::Apt, APT_CANDIDATES),
    manager_spec(PackageManager::Dnf, DNF_CANDIDATES),
    manager_spec(PackageManager::Pacman, PACMAN_CANDIDATES),
    manager_spec(PackageManager::Homebrew, HOMEBREW_CANDIDATES),
    manager_spec(PackageManager::Winget, WINGET_CANDIDATES),
];

/// Déclaration d'une ressource.
#[must_use]
pub fn find(id: ResourceId) -> Option<&'static ResourceSpec> {
    RESOURCE_CATALOG.iter().find(|spec| spec.id == id)
}

/// Téléchargement épinglé d'une ressource pour une cible : la version et
/// l'empreinte que Nemo installe, source unique de leur vérification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinnedDownload {
    pub version: &'static str,
    pub sha256: &'static str,
    pub format: ArchiveFormat,
    pub layout: Layout,
}

/// Premier téléchargement direct qui s'applique à `target`, s'il en existe un :
/// les sources par paquet ou guidées ne sont jamais épinglées. Sélection
/// partagée par l'installation et par la vérification de l'empreinte.
#[must_use]
pub(crate) fn direct_download(id: ResourceId, target: Target) -> Option<DirectDownload> {
    find(id)?.candidates.iter().find_map(|candidate| match candidate.source {
        Source::Download(download) if candidate.target.matches(target) => Some(download),
        _ => None,
    })
}

/// Téléchargement direct épinglé de `id` pour `target`, s'il en existe un.
#[must_use]
pub fn pinned_download(id: ResourceId, target: Target) -> Option<PinnedDownload> {
    direct_download(id, target).map(|download| PinnedDownload {
        version: download.version,
        sha256: download.sha256,
        format: download.format,
        layout: download.layout,
    })
}

/// Ressource dont la sonde contrôle cet exécutable.
#[must_use]
pub fn find_by_executable(executable: &str) -> Option<&'static ResourceSpec> {
    RESOURCE_CATALOG.iter().find(|spec| match spec.probe {
        Probe::Executable { name, .. } => name == executable,
        Probe::AllExecutables { names, .. } => names.contains(&executable),
        Probe::PackageManager(manager) => manager.program_name() == executable,
        Probe::CppCompiler | Probe::NativeBuildTools => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::{RELEASE_TARGETS, Target};
    use std::collections::HashSet;

    #[test]
    fn catalog_declares_every_resource_exactly_once() {
        let mut seen = HashSet::new();
        assert!(RESOURCE_CATALOG.iter().all(|spec| seen.insert(spec.id)));
        assert_eq!(RESOURCE_CATALOG.len(), ResourceId::ALL.len());
        assert!(ResourceId::ALL.into_iter().all(|id| find(id).is_some()));
        assert!(ResourceId::ALL.into_iter().all(|id| ResourceId::parse(id.as_str()) == Some(id)));
    }

    #[test]
    fn every_package_candidate_requires_its_manager_and_targets_its_os() {
        for spec in RESOURCE_CATALOG {
            for candidate in spec.candidates {
                if let Source::Package { manager, packages } = candidate.source {
                    assert!(!packages.is_empty());
                    assert!(packages.iter().all(|package| !package.is_empty()));
                    assert_eq!(candidate.target.os, manager.os(), "{:?}", spec.id);
                    assert_eq!(candidate.prerequisites().first(), Some(&manager.resource_id()));
                    let manager_spec = find(manager.resource_id());
                    assert_eq!(
                        manager_spec.map(|spec| spec.probe),
                        Some(Probe::PackageManager(manager))
                    );
                }
            }
        }
    }

    #[test]
    fn every_resource_has_an_answer_on_every_release_target() {
        for spec in RESOURCE_CATALOG {
            for target in RELEASE_TARGETS {
                let applicable =
                    spec.candidates.iter().any(|candidate| candidate.target.matches(*target));
                let is_foreign_manager = matches!(
                    spec.probe,
                    Probe::PackageManager(manager) if manager.os() != target.os
                );
                assert!(applicable || is_foreign_manager, "{:?} sur {target}", spec.id);
            }
        }
    }

    #[test]
    fn pinned_sources_have_well_formed_digests_and_safe_layouts() {
        let hex64 =
            |value: &str| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit());
        let safe_relative = |value: &str| {
            !value.is_empty()
                && !value.starts_with(['/', '\\'])
                && !value.contains(':')
                && value
                    .split(['/', '\\'])
                    .all(|part| !part.is_empty() && part != "." && part != "..")
        };
        for spec in RESOURCE_CATALOG {
            for candidate in spec.candidates {
                match candidate.source {
                    Source::Download(download) => {
                        assert!(hex64(download.sha256));
                        assert!(download.url.starts_with("https://"));
                        assert!(download.url.contains(download.version));
                    }
                    Source::Build(build) => {
                        assert!(hex64(build.sha256));
                        assert_eq!(build.commit.len(), 40);
                        assert!(build.url.starts_with("https://"));
                        assert!(build.url.contains(build.commit));
                        assert!(safe_relative(build.output));
                        assert!(safe_relative(build.root));
                    }
                    Source::GithubRelease(release) => {
                        assert_eq!(release.repository.split('/').count(), 2);
                        if let Layout::Bundle { root, entry_point } = release.layout {
                            assert!(safe_relative(root));
                            assert!(safe_relative(entry_point));
                        }
                    }
                    Source::Package { .. } | Source::Guided(_) => {}
                }
            }
        }
    }

    #[test]
    fn docs_dependencies_mentions_every_pinned_version() -> Result<(), Box<dyn std::error::Error>> {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/dependencies.md");
        let doc = std::fs::read_to_string(&path)?;
        let mut missing = Vec::new();
        // La version doit figurer sur une ligne qui nomme la ressource : un numéro
        // court (`0.5.6`, `1.8`) apparaît ailleurs et masquerait une ligne périmée.
        let mut require = |id: ResourceId, needle: &str| {
            let name = id.as_str().replace('_', "-");
            let cited = doc.lines().any(|line| {
                let line = line.to_lowercase();
                line.contains(&name) && line.contains(&needle.to_lowercase())
            });
            if !cited {
                missing.push(format!("{id:?} : `{needle}`"));
            }
        };
        for spec in RESOURCE_CATALOG {
            for candidate in spec.candidates {
                match candidate.source {
                    Source::Download(download) => require(spec.id, download.version),
                    Source::Build(build) => {
                        require(spec.id, build.version);
                        require(spec.id, &build.commit[..8]);
                    }
                    Source::GithubRelease(GithubRelease { release: Release::Tag(tag), .. }) => {
                        require(spec.id, tag)
                    }
                    _ => {}
                }
            }
        }
        assert!(
            missing.is_empty(),
            "docs/dependencies.md doit citer les versions épinglées du catalogue : {missing:?}"
        );
        Ok(())
    }

    #[test]
    fn worker_follows_the_latest_release_on_each_published_target() -> Result<(), String> {
        let worker = find(ResourceId::FasterWhisperWorker).ok_or("worker absent du catalogue")?;
        let linux = Target::new(Os::Linux, Arch::X86_64, Abi::Gnu);
        let musl = Target::new(Os::Linux, Arch::X86_64, Abi::Musl);
        let release_for = |target: Target| {
            worker.candidates.iter().find_map(|candidate| match candidate.source {
                Source::GithubRelease(release) if candidate.target.matches(target) => Some(release),
                _ => None,
            })
        };
        let release = release_for(linux).ok_or("aucune release Linux glibc")?;
        assert_eq!(release.release, Release::Latest);
        assert!(release.asset.matches("nemo-faster-whisper-worker-v0.1.0-linux-x86_64.tar.gz"));
        assert!(!release.asset.matches("nemo-faster-whisper-worker-v0.1.0-macos-x86_64.tar.gz"));
        assert!(!release.asset.matches("nemo-faster-whisper-worker-v-linux-x86_64.tar.gz"));
        // Le bundle Linux est construit pour glibc : musl n'a pas de candidat automatique.
        assert!(release_for(musl).is_none());
        Ok(())
    }

    #[test]
    fn pinned_download_matches_the_catalog_for_every_deep_filter_target() -> Result<(), String> {
        let spec = find(ResourceId::DeepFilter).ok_or("deep-filter absent du catalogue")?;
        for target in RELEASE_TARGETS {
            let declared = spec
                .candidates
                .iter()
                .find_map(|candidate| match candidate.source {
                    Source::Download(download) if candidate.target.matches(*target) => {
                        Some(download)
                    }
                    _ => None,
                })
                .ok_or_else(|| format!("aucun téléchargement épinglé sur {target}"))?;
            let pin = pinned_download(ResourceId::DeepFilter, *target)
                .ok_or_else(|| format!("épingle absente sur {target}"))?;
            assert_eq!((pin.version, pin.sha256), (declared.version, declared.sha256));
            assert_eq!(Some(pin.version), spec.minimum_version);
            assert_eq!(pin.format, ArchiveFormat::Raw);
            assert!(
                pin.sha256.len() == 64
                    && pin
                        .sha256
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            );
        }
        Ok(())
    }

    #[test]
    fn pinned_download_is_none_without_a_download_for_the_target() {
        // Windows arm64 n'a pas de binaire deep-filter publié.
        let unsupported = Target::new(Os::Windows, Arch::Aarch64, Abi::Msvc);
        assert_eq!(pinned_download(ResourceId::DeepFilter, unsupported), None);
        // Un paquet système n'est jamais une épingle.
        let linux = Target::new(Os::Linux, Arch::X86_64, Abi::Gnu);
        assert_eq!(pinned_download(ResourceId::Ffmpeg, linux), None);
    }

    #[test]
    fn executables_map_back_to_their_resource() {
        assert_eq!(find_by_executable("pdfimages").map(|spec| spec.id), Some(ResourceId::Poppler));
        assert_eq!(
            find_by_executable("whisper-cli").map(|spec| spec.id),
            Some(ResourceId::WhisperCli)
        );
        assert_eq!(find_by_executable("apt-get").map(|spec| spec.id), Some(ResourceId::Apt));
        assert_eq!(find_by_executable("inconnu").map(|spec| spec.id), None);
    }
}
