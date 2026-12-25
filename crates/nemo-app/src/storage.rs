//! Rapport en lecture seule sur l’espace occupé par Nemo.

use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

use chrono::{DateTime, Utc};
use nemo_fs::{ReadablePath, usage::UsageWalker};
use serde::{Deserialize, Serialize};

/// Entrées de l’inventaire d’espace.
#[derive(Debug, Clone)]
pub struct StorageInput {
    /// Dossier qui contient le binaire Nemo.
    pub executable_directory: PathBuf,
    /// Dossier personnel à inspecter; `None` résout celui de l'utilisateur actif.
    pub home_directory: Option<PathBuf>,
    /// Racines supplémentaires demandées par l’utilisateur.
    pub search_roots: Vec<PathBuf>,
    /// Remplace les chemins absolus par une mention masquée dans le rapport.
    pub redact_paths: bool,
}

/// Mesures d’une racine, utilisables aussi pour les totaux du rapport.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageUsage {
    /// Nombre de fichiers ordinaires distincts comptés.
    pub files: u64,
    /// Octets apparents; les liens durs sont dédupliqués quand le système expose leur identité.
    pub apparent_bytes: u64,
    /// Octets alloués, `None` si la plateforme ne les expose pas sans API non sûre.
    pub allocated_bytes: Option<u64>,
    /// Entrées inaccessibles ou dont les métadonnées ont échoué.
    pub inaccessible_entries: u64,
    /// Liens symboliques laissés hors parcours.
    pub skipped_symlinks: u64,
}

/// Racine connue de données Nemo ou d’un cache externe.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageLocation {
    /// Identifiant stable de la catégorie.
    pub kind: String,
    /// Chemin affiché, éventuellement masqué.
    pub path: String,
    /// `present`, `missing`, `symlink` ou `inaccessible`.
    pub status: String,
    /// Mesures lorsque le chemin est présent et lisible.
    pub usage: Option<StorageUsage>,
    /// Espace libre du volume contenant le chemin, si disponible.
    pub free_bytes: Option<u64>,
}

/// Vault repéré par ses fichiers de signature.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageVault {
    /// Chemin affiché, éventuellement masqué.
    pub path: String,
    /// Mesure du contenu du vault sans ouvrir sa base SQLite.
    pub usage: StorageUsage,
    /// Espace libre sur le volume du vault, si disponible.
    pub free_bytes: Option<u64>,
    /// Répartition physique des fichiers du vault, sans lecture de leur contenu.
    pub categories: Vec<StorageCategory>,
}

/// Mesures par emplacement physique dans un vault.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageCategory {
    /// Identifiant stable de la catégorie.
    pub kind: String,
    /// Mesures des fichiers classés dans cette catégorie.
    pub usage: StorageUsage,
    /// Pourquoi les fichiers sont conservés par Nemo.
    pub retained_because: String,
    /// Commande existante qui peut libérer ces fichiers, si elle est connue.
    pub release_command: Option<String>,
}

/// Rapport versionné produit par `nemo storage`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageReport {
    /// Version de la structure JSON.
    pub schema_version: u32,
    /// Instant de génération du rapport.
    pub generated_at: DateTime<Utc>,
    /// Indique que les mesures viennent du cache privé de Nemo.
    pub cached: bool,
    /// Total unique de toutes les localisations reportées.
    pub total: StorageUsage,
    /// Répertoires de configuration, données, cache et ressources.
    pub locations: Vec<StorageLocation>,
    /// Vaults découverts depuis les racines de recherche.
    pub vaults: Vec<StorageVault>,
    /// Erreurs rencontrées pendant la recherche.
    pub search_inaccessible_entries: u64,
    /// Liens symboliques ignorés pendant la recherche.
    pub search_skipped_symlinks: u64,
    /// Messages non bloquants sur les chemins Nemo indisponibles.
    pub warnings: Vec<String>,
}

/// Construit un rapport local; aucun contenu de fichier n’est lu ni modifié.
#[must_use]
pub fn inspect_storage(input: &StorageInput) -> StorageReport {
    let home = input.home_directory.clone().or_else(|| nemo_config::user_home_directory().ok());
    let mut discovery_roots = Vec::new();
    if let Some(home) = &home {
        discovery_roots.push(home.clone());
    }
    discovery_roots.push(input.executable_directory.clone());
    discovery_roots.extend(input.search_roots.iter().cloned());
    deduplicate_paths(&mut discovery_roots);

    let mut found = HashSet::new();
    let mut vault_paths = Vec::new();
    let mut search_inaccessible_entries = 0_u64;
    let mut search_skipped_symlinks = 0_u64;
    for root in discovery_roots {
        let discovery = discover_vaults(&root);
        search_inaccessible_entries =
            search_inaccessible_entries.saturating_add(discovery.inaccessible_entries);
        search_skipped_symlinks =
            search_skipped_symlinks.saturating_add(discovery.skipped_symlinks);
        for path in discovery.vaults {
            let canonical = fs::canonicalize(&path).unwrap_or(path);
            if found.insert(canonical.clone()) {
                vault_paths.push(canonical);
            }
        }
    }
    vault_paths.sort();

    let mut warnings = Vec::new();
    let mut locations = Vec::new();
    let mut total_roots = Vec::new();
    for path in [
        nemo_config::user_config_directory(),
        nemo_config::user_data_directory(),
        nemo_config::user_cache_directory(),
        nemo_config::user_resources_directory(),
    ]
    .into_iter()
    .flatten()
    {
        total_roots.push(path);
    }
    push_location(
        &mut locations,
        &mut warnings,
        "configuration",
        nemo_config::user_config_directory(),
        home.as_deref(),
        input.redact_paths,
    );
    push_location(
        &mut locations,
        &mut warnings,
        "data",
        nemo_config::user_data_directory(),
        home.as_deref(),
        input.redact_paths,
    );
    push_location(
        &mut locations,
        &mut warnings,
        "cache",
        nemo_config::user_cache_directory(),
        home.as_deref(),
        input.redact_paths,
    );
    push_location(
        &mut locations,
        &mut warnings,
        "resources",
        nemo_config::user_resources_directory(),
        home.as_deref(),
        input.redact_paths,
    );
    if let Some(home) = &home {
        for (kind, path) in [
            ("huggingface-cache", home.join(".cache/huggingface")),
            ("ollama-models", home.join(".ollama/models")),
        ] {
            total_roots.push(path.clone());
            push_location(
                &mut locations,
                &mut warnings,
                kind,
                Ok::<_, String>(path),
                Some(home),
                input.redact_paths,
            );
        }
    }

    let vaults: Vec<_> = vault_paths
        .iter()
        .map(|path| StorageVault {
            path: display_path(path, home.as_deref(), input.redact_paths),
            usage: measure(path),
            free_bytes: nemo_fs::available_space_near(path).ok(),
            categories: measure_vault_categories(path),
        })
        .collect();
    let mut total = UsageWalker::new();
    for path in &total_roots {
        if fs::symlink_metadata(path).is_ok_and(|metadata| !metadata.file_type().is_symlink()) {
            total.add_root(path);
        }
    }
    for path in &vault_paths {
        total.add_root(path);
    }

    StorageReport {
        schema_version: 1,
        generated_at: Utc::now(),
        cached: false,
        total: into_usage(total.finish()),
        locations,
        vaults,
        search_inaccessible_entries,
        search_skipped_symlinks,
        warnings,
    }
}

#[derive(Debug, Default)]
struct Discovery {
    vaults: Vec<PathBuf>,
    inaccessible_entries: u64,
    skipped_symlinks: u64,
}

fn discover_vaults(root: &Path) -> Discovery {
    let mut result = Discovery::default();
    let mut pending = vec![root.to_path_buf()];
    let mut visited = HashSet::new();
    while let Some(path) = pending.pop() {
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => {
                result.inaccessible_entries = result.inaccessible_entries.saturating_add(1);
                continue;
            }
        };
        if metadata.file_type().is_symlink() {
            result.skipped_symlinks = result.skipped_symlinks.saturating_add(1);
            continue;
        }
        if !metadata.is_dir() {
            continue;
        }
        let canonical = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !visited.insert(canonical.clone()) {
            continue;
        }
        if nemo_vault::Vault::has_vault_signature(&path) {
            result.vaults.push(canonical);
            // Un vault contient souvent des sauvegardes et paquets : ne pas
            // prendre leurs copies imbriquées pour des vaults actifs.
            continue;
        }
        let entries = match fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(_) => {
                result.inaccessible_entries = result.inaccessible_entries.saturating_add(1);
                continue;
            }
        };
        for entry in entries {
            match entry {
                Ok(entry) => pending.push(entry.path()),
                Err(_) => {
                    result.inaccessible_entries = result.inaccessible_entries.saturating_add(1);
                }
            }
        }
    }
    result
}

fn deduplicate_paths(paths: &mut Vec<PathBuf>) {
    let mut normalized: Vec<_> = paths
        .drain(..)
        .map(|path| {
            let is_symlink =
                fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.file_type().is_symlink());
            let path = if is_symlink { path } else { fs::canonicalize(&path).unwrap_or(path) };
            (path, is_symlink)
        })
        .collect();
    normalized.sort_by_key(|(path, _)| (path.components().count(), path.clone()));

    let mut unique = Vec::<(PathBuf, bool)>::new();
    for (path, is_symlink) in normalized {
        if unique.iter().any(|(parent, parent_is_symlink)| {
            *parent == path || (!is_symlink && !parent_is_symlink && path.starts_with(parent))
        }) {
            continue;
        }
        unique.push((path, is_symlink));
    }
    *paths = unique.into_iter().map(|(path, _)| path).collect();
}

fn push_location(
    locations: &mut Vec<StorageLocation>,
    warnings: &mut Vec<String>,
    kind: &str,
    path: Result<PathBuf, impl std::fmt::Display>,
    home: Option<&Path>,
    redact_paths: bool,
) {
    let path = match path {
        Ok(path) => path,
        Err(error) => {
            if redact_paths {
                warnings.push(format!("le chemin Nemo `{kind}` est indisponible"));
            } else {
                warnings.push(format!("le chemin Nemo `{kind}` est indisponible : {error}"));
            }
            return;
        }
    };
    let display = display_path(&path, home, redact_paths);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            locations.push(StorageLocation {
                kind: kind.to_owned(),
                path: display,
                status: "symlink".to_owned(),
                usage: None,
                free_bytes: None,
            });
            return;
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            locations.push(StorageLocation {
                kind: kind.to_owned(),
                path: display,
                status: "missing".to_owned(),
                usage: None,
                free_bytes: nemo_fs::available_space_near(&path).ok(),
            });
            return;
        }
        Err(_) => {
            locations.push(StorageLocation {
                kind: kind.to_owned(),
                path: display,
                status: "inaccessible".to_owned(),
                usage: None,
                free_bytes: None,
            });
            return;
        }
    }
    locations.push(StorageLocation {
        kind: kind.to_owned(),
        path: display,
        status: "present".to_owned(),
        usage: Some(measure(&path)),
        free_bytes: nemo_fs::available_space_near(&path).ok(),
    });
}

fn measure(path: &Path) -> StorageUsage {
    into_usage(nemo_fs::usage::measure_tree(path))
}

fn measure_vault_categories(root: &Path) -> Vec<StorageCategory> {
    let mut pending = vec![root.to_path_buf()];
    let mut measurements = BTreeMap::<String, UsageWalker>::new();
    while let Some(path) = pending.pop() {
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            if let Ok(entries) = fs::read_dir(&path) {
                pending.extend(entries.filter_map(Result::ok).map(|entry| entry.path()));
            }
            continue;
        }
        if !metadata.is_file() {
            continue;
        }
        let relative = path.strip_prefix(root).unwrap_or(&path);
        let kind = classify_vault_file(relative);
        measurements.entry(kind.to_owned()).or_default().add_root(path);
    }

    measurements
        .into_iter()
        .map(|(kind, walker)| {
            let (retained_because, release_command) = match kind.as_str() {
                "database" => (
                    "La base contient le catalogue, les décisions et les états de traitement.",
                    None,
                ),
                "ai-runs" => (
                    "Les runs et résultats IA sont conservés pour la consultation, les preuves et la reprise.",
                    None,
                ),
                "originals" => (
                    "Les originaux sont les sources importées et restent nécessaires à leur propriétaire.",
                    Some("nemo doc remove <référence>"),
                ),
                "extracted" => (
                    "Les extractions servent à la recherche locale et à la préparation des traitements.",
                    Some("nemo doc remove <référence>"),
                ),
                "derived" => (
                    "Les fichiers dérivés peuvent être réutilisés par une transcription ou un traitement.",
                    Some("nemo doc remove <référence>"),
                ),
                "work" => (
                    "Les dossiers de travail actifs sont conservés pour permettre la reprise.",
                    None,
                ),
                "backups" => (
                    "Les sauvegardes sont gardées pour la restauration du vault.",
                    None,
                ),
                "logs" => (
                    "Les journaux servent au diagnostic des commandes Nemo.",
                    None,
                ),
                _ => (
                    "Nemo ne peut pas déduire qu’un fichier inconnu est inutile.",
                    None,
                ),
            };
            StorageCategory {
                kind,
                usage: into_usage(walker.finish()),
                retained_because: retained_because.to_owned(),
                release_command: release_command.map(str::to_owned),
            }
        })
        .collect()
}

fn classify_vault_file(relative: &Path) -> &'static str {
    let components: Vec<_> =
        relative.components().filter_map(|component| component.as_os_str().to_str()).collect();
    if components.starts_with(&[".nemo", "backups"]) {
        "backups"
    } else if components.starts_with(&[".nemo", "work"]) {
        "work"
    } else if components.starts_with(&[".nemo", "logs"]) {
        "logs"
    } else if ["digests", "compactions", "assistance"]
        .iter()
        .any(|directory| components.starts_with(&[".nemo", directory]))
    {
        "ai-runs"
    } else if components.first() == Some(&".nemo")
        && components.get(1).is_some_and(|name| name.starts_with("state.sqlite3"))
    {
        "database"
    } else if components.contains(&"original")
        || components.last().is_some_and(|name| name.starts_with("original."))
    {
        "originals"
    } else if components.contains(&"extracted") {
        "extracted"
    } else if components.contains(&"derived") {
        "derived"
    } else {
        "other"
    }
}

fn into_usage(usage: nemo_fs::usage::TreeUsage) -> StorageUsage {
    StorageUsage {
        files: usage.files,
        apparent_bytes: usage.apparent_bytes,
        allocated_bytes: usage.allocated_bytes,
        inaccessible_entries: usage.inaccessible_entries,
        skipped_symlinks: usage.skipped_symlinks,
    }
}

fn display_path(path: &Path, home: Option<&Path>, redact_paths: bool) -> String {
    if redact_paths {
        return "<chemin masqué>".to_owned();
    }
    if let Some(home) = home
        && let Ok(relative) = path.strip_prefix(home)
    {
        if relative.as_os_str().is_empty() {
            return "~".to_owned();
        }
        return format!("~/{}", relative.readable());
    }
    path.readable().to_string()
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::deduplicate_paths;
    use super::{StorageInput, classify_vault_file, inspect_storage};
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn scans_vault_signatures_without_opening_the_database_and_redacts_paths()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempdir()?;
        let root = directory.path().join("scan");
        let vault = root.join("nested/vault");
        fs::create_dir_all(vault.join(".nemo"))?;
        fs::write(vault.join("nemo-vault.toml"), b"not parsed")?;
        fs::write(vault.join(".nemo/state.sqlite3"), b"not opened")?;
        fs::write(vault.join("document.txt"), b"test")?;

        let report = inspect_storage(&StorageInput {
            executable_directory: directory.path().join("bin"),
            home_directory: Some(directory.path().to_path_buf()),
            search_roots: vec![root],
            redact_paths: true,
        });
        assert_eq!(report.schema_version, 1);
        assert!(report.vaults.iter().any(|entry| entry.path == "<chemin masqué>"));
        assert_eq!(report.vaults.len(), 1);
        assert_eq!(report.vaults[0].usage.files, 3);
        assert_eq!(report.vaults[0].usage.apparent_bytes, 24);
        assert!(report.locations.iter().all(|entry| entry.path == "<chemin masqué>"));
        Ok(())
    }

    #[test]
    fn deduplicates_overlapping_search_roots() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempdir()?;
        let home = directory.path().join("home");
        fs::create_dir(&home)?;
        let root = directory.path().join("scan");
        let vault = root.join("vault");
        fs::create_dir_all(vault.join(".nemo"))?;
        fs::write(vault.join("nemo-vault.toml"), b"signature")?;
        fs::write(vault.join(".nemo/state.sqlite3"), b"database")?;
        let report = inspect_storage(&StorageInput {
            executable_directory: directory.path().to_path_buf(),
            home_directory: Some(home),
            search_roots: vec![root, vault.clone()],
            redact_paths: false,
        });
        let exact = fs::canonicalize(vault)?;
        assert_eq!(
            report.vaults.iter().filter(|entry| entry.path == exact.display().to_string()).count(),
            1
        );
        assert!(report.vaults[0].categories.iter().any(|category| category.kind == "other"));
        assert!(report.vaults[0].categories.iter().any(|category| category.kind == "database"));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn overlapping_roots_are_pruned_without_resolving_symlinks()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;

        let directory = tempdir()?;
        let parent = directory.path().join("parent");
        let child = parent.join("child");
        fs::create_dir_all(&child)?;
        let link = directory.path().join("link");
        symlink(&parent, &link)?;

        let mut roots = vec![child, link.clone(), parent.clone()];
        deduplicate_paths(&mut roots);
        assert!(roots.contains(&parent));
        assert!(roots.contains(&link));
        assert_eq!(roots.len(), 2);
        Ok(())
    }

    #[test]
    fn categorizes_vault_files_by_their_paths() {
        assert_eq!(
            classify_vault_file(std::path::Path::new(".nemo/state.sqlite3-wal")),
            "database"
        );
        assert_eq!(
            classify_vault_file(std::path::Path::new(".nemo/backups/one/payload/original.pdf")),
            "backups"
        );
        assert_eq!(
            classify_vault_file(std::path::Path::new(
                "academic-years/y/c/materials/id/original.pdf"
            )),
            "originals"
        );
        assert_eq!(
            classify_vault_file(std::path::Path::new(
                "academic-years/y/c/materials/id/extracted/text.txt"
            )),
            "extracted"
        );
        assert_eq!(
            classify_vault_file(std::path::Path::new(
                "academic-years/y/c/materials/id/derived/audio/a.wav"
            )),
            "derived"
        );
        assert_eq!(
            classify_vault_file(std::path::Path::new(".nemo/digests/runs/session/run/result.json")),
            "ai-runs"
        );
        assert_eq!(
            classify_vault_file(std::path::Path::new(".nemo/compactions/session/run/result.json")),
            "ai-runs"
        );
    }
}
