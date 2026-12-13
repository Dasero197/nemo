//! Répertoires utilisateur de Nemo (configuration, données, ressources, cache).

use std::path::PathBuf;

use directories::ProjectDirs;

use crate::DefaultsError;

/// Initialise et valide les defaults avant de démarrer les commandes de l'application.
/// Renvoie le répertoire de configuration utilisateur commun aux commandes CLI et à l'application.
///
/// `XDG_CONFIG_HOME` est honoré sur toutes les plateformes où il est défini ; à défaut,
/// le chemin natif de `ProjectDirs` est utilisé. Le répertoire n'est pas créé par cette fonction.
pub fn user_config_directory() -> Result<PathBuf, DefaultsError> {
    if let Some(value) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        let root = PathBuf::from(value);
        if !root.is_absolute() {
            return Err(DefaultsError::Invalid(
                "XDG_CONFIG_HOME doit être un chemin absolu".to_owned(),
            ));
        }
        return Ok(root.join("nemo"));
    }
    ProjectDirs::from("org", "Nemo", "Nemo")
        .map(|directories| directories.config_dir().to_path_buf())
        .ok_or_else(|| {
            DefaultsError::Invalid(
                "impossible de déterminer le répertoire de configuration utilisateur".to_owned(),
            )
        })
}

/// Renvoie le répertoire de données utilisateur de Nemo.
///
/// `XDG_DATA_HOME` est honoré lorsqu'il est défini et absolu ; à défaut, le
/// répertoire natif fourni par `ProjectDirs` est utilisé. Les ressources gérées,
/// les defaults installés et les autres données applicatives partagent cette racine.
pub fn user_data_directory() -> Result<PathBuf, DefaultsError> {
    if let Some(value) = std::env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty()) {
        let root = PathBuf::from(value);
        if !root.is_absolute() {
            return Err(DefaultsError::Invalid(
                "XDG_DATA_HOME doit être un chemin absolu".to_owned(),
            ));
        }
        return Ok(root.join("nemo"));
    }
    #[cfg(target_os = "linux")]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| {
            DefaultsError::Invalid(
                "HOME doit être défini pour déterminer les données Nemo".to_owned(),
            )
        })?;
        if !home.is_absolute() {
            Err(DefaultsError::Invalid("HOME doit être un chemin absolu".to_owned()))
        } else {
            Ok(home.join(".local").join("share").join("nemo"))
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        ProjectDirs::from("org", "Nemo", "Nemo")
            .map(|directories| directories.data_dir().to_path_buf())
            .ok_or_else(|| {
                DefaultsError::Invalid(
                    "impossible de déterminer le répertoire de données utilisateur".to_owned(),
                )
            })
    }
}

/// Renvoie la racine du magasin de ressources externes gérées par Nemo
/// (exécutables téléchargés ou compilés, modèles), sous les données utilisateur.
///
/// Sous Windows, ces fichiers volumineux et propres à la machine vont dans les
/// données locales (`%LOCALAPPDATA%`), jamais dans le profil itinérant
/// synchronisé entre machines. `XDG_DATA_HOME` reste prioritaire partout.
pub fn user_resources_directory() -> Result<PathBuf, DefaultsError> {
    #[cfg(windows)]
    {
        if std::env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty()).is_none() {
            return ProjectDirs::from("org", "Nemo", "Nemo")
                .map(|directories| directories.data_local_dir().join("resources"))
                .ok_or_else(|| {
                    DefaultsError::Invalid(
                        "impossible de déterminer le répertoire de données locales".to_owned(),
                    )
                });
        }
    }
    Ok(user_data_directory()?.join("resources"))
}

/// Renvoie le répertoire de cache utilisateur de Nemo.
pub fn user_cache_directory() -> Result<PathBuf, DefaultsError> {
    if let Some(value) = std::env::var_os("XDG_CACHE_HOME").filter(|value| !value.is_empty()) {
        let root = PathBuf::from(value);
        if !root.is_absolute() {
            return Err(DefaultsError::Invalid(
                "XDG_CACHE_HOME doit être un chemin absolu".to_owned(),
            ));
        }
        return Ok(root.join("nemo"));
    }
    ProjectDirs::from("org", "Nemo", "Nemo")
        .map(|directories| directories.cache_dir().to_path_buf())
        .ok_or_else(|| {
            DefaultsError::Invalid(
                "impossible de déterminer le répertoire de cache utilisateur".to_owned(),
            )
        })
}
