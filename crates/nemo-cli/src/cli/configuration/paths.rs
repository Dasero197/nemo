use super::*;

fn xdg_nemo_dir(env_var: &str) -> Option<PathBuf> {
    std::env::var_os(env_var)
        .filter(|value| !value.is_empty())
        .map(|value| PathBuf::from(value).join("nemo"))
}

pub(crate) fn user_config_directory() -> Result<PathBuf> {
    if let Some(config_dir) = xdg_nemo_dir("XDG_CONFIG_HOME") {
        return Ok(config_dir);
    }
    let directories = directories::ProjectDirs::from("org", "Nemo", "Nemo")
        .context("impossible de déterminer le répertoire de configuration utilisateur")?;
    Ok(directories.config_dir().to_path_buf())
}

pub(crate) fn provider_config_path() -> Result<PathBuf> {
    Ok(user_config_directory()?.join("providers.toml"))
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
        bail!("vault.path doit être un chemin absolu : {}", path.display());
    }
    Ok(default_vault_path())
}
