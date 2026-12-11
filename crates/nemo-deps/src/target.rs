//! Cible d'exécution : système, architecture et ABI binaire.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Système d'exploitation reconnu par le gestionnaire de ressources.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Os {
    Linux,
    Macos,
    Windows,
}

impl Os {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Macos => "macos",
            Self::Windows => "windows",
        }
    }
}

/// Architecture processeur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Arch {
    X86_64,
    Aarch64,
}

impl Arch {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Aarch64 => "aarch64",
        }
    }
}

/// Environnement binaire : une archive glibc ne s'exécute pas sur musl, et
/// inversement une archive musl statique fonctionne sur toute distribution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Abi {
    Gnu,
    Musl,
    Msvc,
    Darwin,
}

impl Abi {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Gnu => "gnu",
            Self::Musl => "musl",
            Self::Msvc => "msvc",
            Self::Darwin => "darwin",
        }
    }
}

/// Cible complète.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Target {
    pub os: Os,
    pub arch: Arch,
    pub abi: Abi,
}

/// Cible non reconnue par le gestionnaire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedTarget {
    pub os: &'static str,
    pub arch: &'static str,
}

impl fmt::Display for UnsupportedTarget {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}/{}", self.os, self.arch)
    }
}

impl Target {
    #[must_use]
    pub const fn new(os: Os, arch: Arch, abi: Abi) -> Self {
        Self { os, arch, abi }
    }

    /// Cible du processus courant.
    pub fn current() -> Result<Self, UnsupportedTarget> {
        let unsupported =
            || UnsupportedTarget { os: std::env::consts::OS, arch: std::env::consts::ARCH };
        let os = if cfg!(target_os = "linux") {
            Os::Linux
        } else if cfg!(target_os = "macos") {
            Os::Macos
        } else if cfg!(target_os = "windows") {
            Os::Windows
        } else {
            return Err(unsupported());
        };
        let arch = if cfg!(target_arch = "x86_64") {
            Arch::X86_64
        } else if cfg!(target_arch = "aarch64") {
            Arch::Aarch64
        } else {
            return Err(unsupported());
        };
        let abi = match os {
            Os::Linux if cfg!(target_env = "musl") => Abi::Musl,
            Os::Linux => Abi::Gnu,
            Os::Macos => Abi::Darwin,
            Os::Windows => Abi::Msvc,
        };
        Ok(Self { os, arch, abi })
    }

    /// Cibles des archives officielles de Nemo.
    #[must_use]
    pub fn is_release_target(self) -> bool {
        RELEASE_TARGETS.contains(&self)
    }

    /// Nom de fichier d'un exécutable sur cette cible.
    #[must_use]
    pub fn executable_file_name(self, name: &str) -> String {
        if self.os == Os::Windows && !name.to_ascii_lowercase().ends_with(".exe") {
            format!("{name}.exe")
        } else {
            name.to_owned()
        }
    }
}

impl fmt::Display for Target {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}-{}-{}", self.os.as_str(), self.arch.as_str(), self.abi.as_str())
    }
}

/// Cibles produites par les releases Nemo. Les autres cibles restent
/// inspectables, mais aucune installation automatique n'y est promise.
pub const RELEASE_TARGETS: &[Target] = &[
    Target::new(Os::Linux, Arch::X86_64, Abi::Gnu),
    Target::new(Os::Macos, Arch::X86_64, Abi::Darwin),
    Target::new(Os::Macos, Arch::Aarch64, Abi::Darwin),
    Target::new(Os::Windows, Arch::X86_64, Abi::Msvc),
];

/// Ensemble de cibles auquel un candidat s'applique.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TargetSelector {
    pub os: Os,
    pub arch: Option<Arch>,
    pub abi: Option<Abi>,
}

impl TargetSelector {
    /// Toutes les architectures et ABI d'un système.
    #[must_use]
    pub const fn os(os: Os) -> Self {
        Self { os, arch: None, abi: None }
    }

    /// Un système et une architecture précis.
    #[must_use]
    pub const fn exact(os: Os, arch: Arch) -> Self {
        Self { os, arch: Some(arch), abi: None }
    }

    /// Un système, une architecture et une ABI précis.
    #[must_use]
    pub const fn exact_abi(os: Os, arch: Arch, abi: Abi) -> Self {
        Self { os, arch: Some(arch), abi: Some(abi) }
    }

    #[must_use]
    pub fn matches(self, target: Target) -> bool {
        self.os == target.os
            && self.arch.is_none_or(|arch| arch == target.arch)
            && self.abi.is_none_or(|abi| abi == target.abi)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selectors_match_os_architecture_and_abi() {
        let linux = Target::new(Os::Linux, Arch::X86_64, Abi::Gnu);
        assert!(TargetSelector::os(Os::Linux).matches(linux));
        assert!(TargetSelector::exact(Os::Linux, Arch::X86_64).matches(linux));
        assert!(!TargetSelector::exact(Os::Linux, Arch::Aarch64).matches(linux));
        assert!(!TargetSelector::exact_abi(Os::Linux, Arch::X86_64, Abi::Musl).matches(linux));
        assert!(!TargetSelector::os(Os::Macos).matches(linux));
    }

    #[test]
    fn release_targets_and_executable_names() {
        assert!(Target::new(Os::Windows, Arch::X86_64, Abi::Msvc).is_release_target());
        assert!(!Target::new(Os::Linux, Arch::Aarch64, Abi::Gnu).is_release_target());
        let windows = Target::new(Os::Windows, Arch::X86_64, Abi::Msvc);
        assert_eq!(windows.executable_file_name("typst"), "typst.exe");
        assert_eq!(windows.executable_file_name("typst.exe"), "typst.exe");
        assert_eq!(
            Target::new(Os::Linux, Arch::X86_64, Abi::Gnu).executable_file_name("typst"),
            "typst"
        );
    }

    #[test]
    fn current_target_is_known_on_supported_hosts() {
        if cfg!(any(target_os = "linux", target_os = "macos", target_os = "windows"))
            && cfg!(any(target_arch = "x86_64", target_arch = "aarch64"))
        {
            assert!(Target::current().is_ok());
        }
    }
}
