use super::*;
use nemo_fs::ReadablePath;

fn xdg_nemo_dir(env_var: &str) -> Option<PathBuf> {
    std::env::var_os(env_var)
        .filter(|value| !value.is_empty())
        .map(|value| PathBuf::from(value).join("nemo"))
}

#[cfg(test)]
thread_local! {
    /// Répertoire de configuration imposé au thread d'un test : jamais celui de
    /// l'utilisateur, sans toucher à l'environnement du processus.
    static TEST_CONFIG_DIRECTORY: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// Exécute `run` avec `directory` pour répertoire de configuration utilisateur.
#[cfg(test)]
pub(crate) fn with_config_directory<T>(directory: &Path, run: impl FnOnce() -> T) -> T {
    let previous =
        TEST_CONFIG_DIRECTORY.with(|current| current.replace(Some(directory.to_path_buf())));
    let result = run();
    TEST_CONFIG_DIRECTORY.with(|current| *current.borrow_mut() = previous);
    result
}

pub(crate) fn user_config_directory() -> Result<PathBuf> {
    #[cfg(test)]
    if let Some(directory) = TEST_CONFIG_DIRECTORY.with(|current| current.borrow().clone()) {
        return Ok(directory);
    }
    nemo_config::user_config_directory()
        .context("impossible de déterminer le répertoire de configuration utilisateur")
}

pub(crate) fn provider_config_store() -> Result<AiConfigStore> {
    Ok(provider_config_store_in(&user_config_directory()?))
}

/// Chemin absolu et résolu d'un vault, sous la forme lisible qu'on enregistre et
/// qu'on affiche : `canonicalize` rend `\\?\C:\…` sous Windows, sans ce préfixe ici.
pub(crate) fn readable_canonical_path(path: &Path) -> std::io::Result<PathBuf> {
    path.canonicalize().map(|canonical| nemo_fs::without_verbatim_prefix(&canonical))
}

pub(crate) fn defaults_config_path() -> Result<PathBuf> {
    Ok(user_config_directory()?.join("defaults.toml"))
}

pub(crate) fn default_vault_path() -> Option<PathBuf> {
    if let Some(data_dir) = xdg_nemo_dir("XDG_DATA_HOME") {
        return Some(data_dir.join("vault"));
    }
    directories::ProjectDirs::from("org", "Nemo", "Nemo")
        .map(|directories| directories.data_dir().join("vault"))
}

pub(crate) fn resolve_vault_path(explicit: Option<PathBuf>) -> Result<Option<PathBuf>> {
    if let Some(path) = explicit {
        return Ok(Some(path));
    }
    let defaults_path = defaults_config_path()?;
    let defaults = load_defaults(&defaults_path)?;
    if let Some(path) = defaults.values.get("vault.path") {
        let path = PathBuf::from(path);
        if path.is_absolute() {
            return Ok(Some(path));
        }
        bail!("vault.path doit être un chemin absolu : {}", path.readable());
    }
    Ok(default_vault_path())
}

#[cfg(test)]
mod readable_path_tests {
    use super::*;

    #[test]
    fn a_readable_canonical_path_is_the_resolved_path_without_the_verbatim_prefix()
    -> std::io::Result<()> {
        let directory = tempfile::tempdir()?;
        let readable = readable_canonical_path(directory.path())?;
        assert_eq!(readable, nemo_fs::without_verbatim_prefix(&directory.path().canonicalize()?));
        assert!(!readable.to_string_lossy().starts_with(r"\\?\"));
        assert!(readable_canonical_path(&directory.path().join("absent")).is_err());
        Ok(())
    }
}
