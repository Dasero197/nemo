//! Répertoires utilisateur de Nemo (configuration, données, ressources, cache).

use std::path::PathBuf;

use directories::{BaseDirs, ProjectDirs};

use crate::DefaultsError;

/// Racine `nemo` sous une variable XDG : `None` si elle est absente ou vide,
/// erreur si elle n'est pas absolue. Pure, pour être testée sur toutes les plateformes.
fn xdg_root(
    name: &str,
    value: Option<std::ffi::OsString>,
) -> Result<Option<PathBuf>, DefaultsError> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let root = PathBuf::from(value);
    if !root.is_absolute() {
        return Err(DefaultsError::Invalid(format!("{name} doit être un chemin absolu")));
    }
    Ok(Some(root.join("nemo")))
}

/// Renvoie le dossier personnel de l’utilisateur actif, sans créer de répertoire.
pub fn user_home_directory() -> Result<PathBuf, DefaultsError> {
    BaseDirs::new().map(|directories| directories.home_dir().to_path_buf()).ok_or_else(|| {
        DefaultsError::Invalid(
            "impossible de déterminer le dossier personnel de l’utilisateur".to_owned(),
        )
    })
}

/// Initialise et valide les defaults avant de démarrer les commandes de l'application.
/// Renvoie le répertoire de configuration utilisateur commun aux commandes CLI et à l'application.
///
/// `XDG_CONFIG_HOME` est honoré sur toutes les plateformes où il est défini ; à défaut,
/// le chemin natif de `ProjectDirs` est utilisé. Le répertoire n'est pas créé par cette fonction.
pub fn user_config_directory() -> Result<PathBuf, DefaultsError> {
    if let Some(root) = xdg_root("XDG_CONFIG_HOME", std::env::var_os("XDG_CONFIG_HOME"))? {
        return Ok(root);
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
    if let Some(root) = xdg_root("XDG_DATA_HOME", std::env::var_os("XDG_DATA_HOME"))? {
        return Ok(root);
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

/// Renvoie le dossier de travail de Nemo hors du vault, sous les données utilisateur :
/// `<données>/work/<genre>/<uuid>/`. Y vivent les copies et compilations que Nemo fait
/// sans vault (validation d'une restauration, construction d'un PDF). Chaque groupe est
/// verrouillé tant que son auteur vit ; `sweep_user_leftovers` retire les autres.
pub fn user_work_directory() -> Result<PathBuf, DefaultsError> {
    Ok(user_data_directory()?.join("work"))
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
    if let Some(root) = xdg_root("XDG_CACHE_HOME", std::env::var_os("XDG_CACHE_HOME"))? {
        return Ok(root);
    }
    ProjectDirs::from("org", "Nemo", "Nemo")
        .map(|directories| directories.cache_dir().to_path_buf())
        .ok_or_else(|| {
            DefaultsError::Invalid(
                "impossible de déterminer le répertoire de cache utilisateur".to_owned(),
            )
        })
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use super::xdg_root;

    #[cfg(unix)]
    const ABSOLUTE: &str = "/srv/xdg";
    #[cfg(windows)]
    const ABSOLUTE: &str = r"C:\srv\xdg";

    #[test]
    fn an_absolute_xdg_value_is_used_under_nemo() {
        for name in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"] {
            let root = xdg_root(name, Some(OsString::from(ABSOLUTE)));
            assert!(
                matches!(root, Ok(Some(ref path)) if *path == PathBuf::from(ABSOLUTE).join("nemo"))
            );
        }
    }

    #[test]
    fn an_empty_or_missing_xdg_value_is_ignored() {
        assert!(matches!(xdg_root("XDG_DATA_HOME", None), Ok(None)));
        assert!(matches!(xdg_root("XDG_DATA_HOME", Some(OsString::new())), Ok(None)));
    }

    #[test]
    fn a_relative_xdg_value_is_refused_and_names_the_variable() {
        for name in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"] {
            let result = xdg_root(name, Some(OsString::from("relatif/dir")));
            let expected = format!("{name} doit être un chemin absolu");
            assert!(matches!(result, Err(ref error) if error.to_string().contains(&expected)));
        }
    }
}
