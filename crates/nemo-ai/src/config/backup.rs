//! Copies du registre prises avant une modification qui retire un profil ou une
//! connexion. Le registre ne contient aucun secret : une copie peut remplacer
//! `providers.toml` pour revenir en arrière.

use super::{
    fs_guard::{config_parent, ensure_directory_chain, read_optional_regular_file},
    *,
};
use nemo_fs::ReadablePath;

/// Dossier des copies, à côté du registre.
const BACKUP_DIRECTORY: &str = "backups";
/// Tentatives pour trouver un nom libre : l'horodatage à la nanoseconde suffit
/// d'ordinaire dès la première.
const NAME_ATTEMPTS: usize = 16;

/// Copie du registre prise avant un retrait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryBackup {
    pub path: PathBuf,
    /// Les copies les plus anciennes n'ont pas pu être supprimées ; la copie
    /// elle-même est écrite.
    pub prune_error: Option<String>,
}

/// La modification retire un profil ou une connexion.
pub(super) fn removes_entries(before: &ProviderRegistry, after: &ProviderRegistry) -> bool {
    before.providers.iter().any(|profile| after.get(&profile.id).is_none())
        || before.connections.iter().any(|connection| after.connection(&connection.id).is_none())
}

/// Copie le registre tel qu'il est sur le disque, puis ne garde que les `kept`
/// copies les plus récentes. Rien n'est copié si le fichier n'existe pas encore :
/// un ancien emplacement, lui, n'est jamais modifié.
pub(super) fn back_up(
    registry: &Path,
    kept: usize,
) -> Result<Option<RegistryBackup>, ProviderConfigError> {
    let Some(raw) = read_optional_regular_file(registry, "configuration IA")? else {
        return Ok(None);
    };
    let directory = config_parent(registry).join(BACKUP_DIRECTORY);
    ensure_directory_chain(&directory, "dossier des copies du registre")?;
    restrict_directory(&directory)?;
    let stem = backup_stem(registry);
    let path = free_name(&directory, &stem)?;
    nemo_fs::write_atomic(&path, raw.as_bytes(), nemo_fs::Mode::Private).map_err(|error| {
        ProviderConfigError::Invalid(format!(
            "copie du registre avant retrait {} : {error}",
            path.readable()
        ))
    })?;
    let prune_error = prune(&directory, &stem, kept.max(1)).err().map(|error| error.to_string());
    Ok(Some(RegistryBackup { path, prune_error }))
}

fn backup_stem(registry: &Path) -> String {
    registry
        .file_stem()
        .map_or_else(|| "providers".to_owned(), |stem| stem.to_string_lossy().into_owned())
}

/// Nom horodaté en UTC, à largeur fixe : l'ordre des noms est celui des copies.
fn free_name(directory: &Path, stem: &str) -> Result<PathBuf, ProviderConfigError> {
    for _ in 0..NAME_ATTEMPTS {
        let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%S%.9fZ");
        let path = directory.join(format!("{stem}-{stamp}.toml"));
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(path),
            Ok(_) => {}
            Err(error) => {
                return Err(ProviderConfigError::Invalid(format!(
                    "inspection de {} : {error}",
                    path.readable()
                )));
            }
        }
    }
    Err(ProviderConfigError::Invalid(format!(
        "aucun nom libre pour la copie du registre dans {}",
        directory.readable()
    )))
}

/// Retire les copies au-delà des `kept` plus récentes. Seuls les fichiers
/// réguliers nommés comme une copie sont considérés.
fn prune(directory: &Path, stem: &str, kept: usize) -> std::io::Result<()> {
    let prefix = format!("{stem}-");
    let mut copies: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with(&prefix)
            && name.ends_with(".toml")
            && fs::symlink_metadata(entry.path())?.is_file()
        {
            copies.push(entry.path());
        }
    }
    copies.sort();
    let excess = copies.len().saturating_sub(kept);
    for path in &copies[..excess] {
        fs::remove_file(path)?;
    }
    Ok(())
}

#[cfg(unix)]
fn restrict_directory(directory: &Path) -> Result<(), ProviderConfigError> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(directory, fs::Permissions::from_mode(0o700)).map_err(|error| {
        ProviderConfigError::Invalid(format!("droits de {} : {error}", directory.readable()))
    })
}

#[cfg(not(unix))]
fn restrict_directory(_directory: &Path) -> Result<(), ProviderConfigError> {
    Ok(())
}
