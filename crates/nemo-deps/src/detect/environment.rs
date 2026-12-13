//! Faits sur la machine (cible, variables d'environnement, distribution), capturés une fois.

use super::*;

/// Faits sur la machine, capturés une fois.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Environment {
    pub target: Target,
    pub os_release: Option<String>,
    pub home: Option<PathBuf>,
    pub current_exe_dir: Option<PathBuf>,
    pub path_dirs: Vec<PathBuf>,
    /// Variables utiles : surcharges déclarées, DEVELOPER_DIR, ProgramFiles et
    /// ProgramFiles(x86).
    pub vars: HashMap<String, OsString>,
}

impl Environment {
    /// Capture l'environnement du processus courant.
    pub fn detect() -> Result<Self, UnsupportedTarget> {
        let target = Target::current()?;
        let mut names = vec![
            "DEVELOPER_DIR".to_owned(),
            "ProgramFiles".to_owned(),
            "ProgramFiles(x86)".to_owned(),
        ];
        names.extend(
            RESOURCE_CATALOG.iter().filter_map(|spec| spec.locate.override_env).map(str::to_owned),
        );
        let vars = names
            .into_iter()
            .filter_map(|name| {
                std::env::var_os(&name).filter(|value| !value.is_empty()).map(|value| (name, value))
            })
            .collect();
        Ok(Self {
            target,
            os_release: (target.os == Os::Linux)
                .then(|| std::fs::read_to_string("/etc/os-release").ok())
                .flatten(),
            home: std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .filter(|home| !home.is_empty())
                .map(PathBuf::from),
            current_exe_dir: std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(Path::to_path_buf)),
            path_dirs: std::env::var_os("PATH")
                .map(|path| std::env::split_paths(&path).collect())
                .unwrap_or_default(),
            vars,
        })
    }

    /// Environnement vide pour une cible donnée (tests, simulations).
    #[must_use]
    pub fn bare(target: Target) -> Self {
        Self {
            target,
            os_release: None,
            home: None,
            current_exe_dir: None,
            path_dirs: Vec::new(),
            vars: HashMap::new(),
        }
    }

    /// Gestionnaire attendu d'après la distribution Linux.
    #[must_use]
    pub fn distribution_manager(&self) -> Option<PackageManager> {
        self.os_release.as_deref().and_then(PackageManager::from_linux_os_release)
    }
}
