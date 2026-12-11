//! Gestionnaires de paquets système : identité, détection et commandes.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

use crate::model::ResourceId;
use crate::process::CommandSpec;
use crate::target::Os;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageManager {
    Apt,
    Dnf,
    Pacman,
    Homebrew,
    Winget,
}

impl PackageManager {
    pub const ALL: [Self; 5] = [Self::Apt, Self::Dnf, Self::Pacman, Self::Homebrew, Self::Winget];

    /// Commande système utilisée pour détecter et invoquer le gestionnaire.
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

    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Apt => "APT",
            Self::Dnf => "DNF",
            Self::Pacman => "Pacman",
            Self::Homebrew => "Homebrew",
            Self::Winget => "WinGet",
        }
    }

    /// Ressource du catalogue qui représente ce gestionnaire.
    #[must_use]
    pub const fn resource_id(self) -> ResourceId {
        match self {
            Self::Apt => ResourceId::Apt,
            Self::Dnf => ResourceId::Dnf,
            Self::Pacman => ResourceId::Pacman,
            Self::Homebrew => ResourceId::Homebrew,
            Self::Winget => ResourceId::Winget,
        }
    }

    /// Système sur lequel le gestionnaire est utilisé par Nemo.
    #[must_use]
    pub const fn os(self) -> Os {
        match self {
            Self::Apt | Self::Dnf | Self::Pacman => Os::Linux,
            Self::Homebrew => Os::Macos,
            Self::Winget => Os::Windows,
        }
    }

    /// Les gestionnaires Linux exigent les droits administrateur (sudo).
    #[must_use]
    pub const fn needs_elevation(self) -> bool {
        matches!(self, Self::Apt | Self::Dnf | Self::Pacman)
    }

    /// Déduit le gestionnaire Linux à partir de `ID` et `ID_LIKE` de os-release.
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

    /// Commande d'actualisation de l'index préalable à une installation.
    #[must_use]
    pub fn refresh_command(self) -> Option<CommandSpec> {
        match self {
            Self::Apt => Some(CommandSpec::new(self.program_name()).arg("update").elevated()),
            Self::Dnf | Self::Pacman | Self::Homebrew | Self::Winget => None,
        }
    }

    /// Commandes d'installation de paquets. Les arguments sont séparés et ne
    /// passent jamais par un shell ; les noms de paquets viennent uniquement
    /// du catalogue compilé. Une seule commande installe tous les paquets,
    /// sauf avec WinGet qui n'accepte qu'un identifiant exact à la fois.
    ///
    /// Aucune commande ne met à niveau un paquet déjà installé, et aucune ne
    /// pose de question : Nemo n'a pas de terminal interactif à offrir.
    #[must_use]
    pub fn install_commands(self, packages: &[&str]) -> Vec<CommandSpec> {
        match self {
            // `sudo` réinitialise l'environnement : la variable qui rend
            // debconf non interactif passe donc par `env`.
            Self::Apt => vec![
                CommandSpec::new("env")
                    .args(["DEBIAN_FRONTEND=noninteractive", self.program_name()])
                    .args(["install", "-y", "--no-upgrade"])
                    .args(packages.iter().copied())
                    .elevated(),
            ],
            Self::Dnf => vec![
                CommandSpec::new(self.program_name())
                    .args(["install", "-y"])
                    .args(packages.iter().copied())
                    .elevated(),
            ],
            // Jamais `-Sy` : une mise à jour partielle n'est pas prise en
            // charge par Arch.
            Self::Pacman => vec![
                CommandSpec::new(self.program_name())
                    .args(["-S", "--needed", "--noconfirm"])
                    .args(packages.iter().copied())
                    .elevated(),
            ],
            Self::Homebrew => vec![
                CommandSpec::new(self.program_name())
                    .arg("install")
                    .args(packages.iter().copied())
                    .env("HOMEBREW_NO_INSTALL_UPGRADE", "1"),
            ],
            Self::Winget => packages
                .iter()
                .map(|package| {
                    CommandSpec::new(self.program_name()).args([
                        "install",
                        "--id",
                        package,
                        "--exact",
                        "--source",
                        "winget",
                        "--silent",
                        "--accept-source-agreements",
                        "--accept-package-agreements",
                        "--disable-interactivity",
                        "--no-upgrade",
                    ])
                })
                .collect(),
        }
    }

    /// Indication à joindre à l'échec d'une installation par ce gestionnaire.
    #[must_use]
    pub const fn failure_hint(self) -> Option<&'static str> {
        match self {
            Self::Pacman => Some(
                "si un téléchargement échoue (fichier introuvable), la base des paquets est \
                 périmée : mets le système à jour avec `sudo pacman -Syu`, puis relance",
            ),
            Self::Apt => Some(
                "si un paquet est introuvable, vérifie que le dépôt `universe` (Ubuntu) ou `main` (Debian) est activé",
            ),
            Self::Dnf | Self::Homebrew | Self::Winget => None,
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_release_maps_distributions_to_their_manager() {
        assert_eq!(
            PackageManager::from_linux_os_release("ID=fedora\nVERSION_ID=45\n"),
            Some(PackageManager::Dnf)
        );
        assert_eq!(
            PackageManager::from_linux_os_release("ID=pop\nID_LIKE=\"ubuntu debian\"\n"),
            Some(PackageManager::Apt)
        );
        assert_eq!(
            PackageManager::from_linux_os_release("ID='manjaro'\n"),
            Some(PackageManager::Pacman)
        );
        assert_eq!(PackageManager::from_linux_os_release("ID=nixos\n"), None);
        // `ID_LIKE` ne doit pas être lu comme `ID`.
        assert_eq!(PackageManager::from_linux_os_release("ID_LIKE=\n"), None);
    }

    #[test]
    fn install_commands_are_structured_and_never_upgrade_silently() {
        let apt = PackageManager::Apt.install_commands(&["ffmpeg"]);
        assert_eq!(apt.len(), 1);
        let apt = apt.first();
        assert!(apt.is_some_and(|command| command.elevate && command.program == "env"));
        assert_eq!(
            apt.map(CommandSpec::argument_strings),
            Some(
                [
                    "DEBIAN_FRONTEND=noninteractive",
                    "apt-get",
                    "install",
                    "-y",
                    "--no-upgrade",
                    "ffmpeg"
                ]
                .map(str::to_owned)
                .to_vec()
            )
        );

        let winget = PackageManager::Winget.install_commands(&["Kitware.CMake", "Other.Id"]);
        assert_eq!(winget.len(), 2);
        for command in &winget {
            assert!(!command.elevate);
            let arguments = command.argument_strings();
            assert!(arguments.contains(&"--no-upgrade".to_owned()));
            assert!(arguments.contains(&"--silent".to_owned()));
        }
        assert_eq!(
            winget.first().and_then(|command| command.argument_strings().get(2).cloned()),
            Some("Kitware.CMake".to_owned())
        );

        let pacman = PackageManager::Pacman.install_commands(&["tesseract", "tesseract-data-fra"]);
        assert_eq!(
            pacman.first().map(CommandSpec::argument_strings),
            Some(
                ["-S", "--needed", "--noconfirm", "tesseract", "tesseract-data-fra"]
                    .map(str::to_owned)
                    .to_vec()
            )
        );
        let brew = PackageManager::Homebrew.install_commands(&["tesseract", "tesseract-lang"]);
        assert!(brew.first().is_some_and(|command| {
            command
                .env
                .iter()
                .any(|(key, value)| key == "HOMEBREW_NO_INSTALL_UPGRADE" && value == "1")
        }));
        assert!(PackageManager::Apt.refresh_command().is_some());
        assert!(PackageManager::Dnf.refresh_command().is_none());
    }

    #[test]
    fn only_linux_managers_need_elevation() {
        for manager in PackageManager::ALL {
            assert_eq!(manager.needs_elevation(), manager.os() == Os::Linux);
        }
    }
}
