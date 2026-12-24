//! Restes d'un arrêt brutal dans les dossiers de l'utilisateur (configuration, données).
//!
//! Tout fichier que Nemo écrit en deux temps (`nemo_fs::write_atomic`, copie
//! volumineuse) passe par un temporaire au nom reconnaissable (`.nemo-*.partial`).
//! Si Nemo meurt en route (arrêt brutal, coupure de courant), ce temporaire reste :
//! le balayage le retire quand son auteur n'existe plus, comme pour le vault.

use std::path::{Path, PathBuf};

use nemo_fs::scratch::{SweepReport, partial};

use crate::paths::{
    user_config_directory, user_data_directory, user_resources_directory, user_work_directory,
};

/// Profondeur du balayage du magasin de ressources (`<racine>/<clé>/<version>/`) :
/// les dossiers plus profonds sont ceux des outils installés, que Nemo n'écrit pas.
const RESOURCES_DEPTH: usize = 2;

/// Fichier qui marque la racine d'un vault (`nemo-vault.toml`). Un vault suit ses
/// propres règles de balayage (sauvegardes et dépôt Git exclus, parcours à intervalle) :
/// le parcours des dossiers de l'utilisateur ne le traverse jamais, qu'il soit à sa
/// place par défaut sous les données ou ailleurs.
const VAULT_MARKER: &str = "nemo-vault.toml";

fn is_vault_root(path: &Path) -> bool {
    std::fs::symlink_metadata(path.join(VAULT_MARKER)).is_ok_and(|metadata| metadata.is_file())
}

fn walk(directories: [Option<PathBuf>; 4], remove: bool) -> SweepReport {
    let [config, data, resources, work] = directories;
    // Le magasin de ressources et le dossier de travail sont parcourus à part.
    let skip_special = |path: &Path| {
        resources.as_deref() == Some(path) || work.as_deref() == Some(path) || is_vault_root(path)
    };
    let mut total = SweepReport::default();
    let mut add = |report: SweepReport| {
        total.removed += report.removed;
        total.bytes = total.bytes.saturating_add(report.bytes);
        total.kept += report.kept;
    };
    let scan = |root: &Path, depth: usize, skip: &dyn Fn(&Path) -> bool| {
        if remove {
            partial::sweep_tree(root, depth, skip)
        } else {
            partial::inspect_tree(root, depth, skip)
        }
    };
    for root in [config, data].into_iter().flatten() {
        if is_vault_root(&root) {
            continue;
        }
        add(scan(&root, usize::MAX, &skip_special));
    }
    // Le magasin de ressources est parcouru à part, en profondeur limitée.
    if let Some(root) = &resources {
        add(scan(root, RESOURCES_DEPTH, &|_| false));
    }
    // Un groupe de travail dont le propriétaire est mort ; un groupe vivant reste.
    if let Some(work) = &work {
        for kind in child_directories(work) {
            add(if remove {
                nemo_fs::scratch::sweep(&kind, nemo_fs::scratch::UNLOCKED_GROUP_MIN_AGE)
            } else {
                nemo_fs::scratch::inspect(&kind, nemo_fs::scratch::UNLOCKED_GROUP_MIN_AGE)
            });
        }
    }
    total
}

fn child_directories(directory: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir()))
        .collect()
}

fn user_directories() -> [Option<PathBuf>; 4] {
    [
        user_config_directory().ok(),
        user_data_directory().ok(),
        user_resources_directory().ok(),
        user_work_directory().ok(),
    ]
}

/// Ce que le balayage de ce processus a retiré, pour que `nemo doctor` le rapporte.
static SWEPT: std::sync::OnceLock<SweepReport> = std::sync::OnceLock::new();

/// Retire les temporaires abandonnés des dossiers de configuration, de données et de
/// travail. Meilleur effort : un temporaire dont l'auteur vit encore, ou écrit depuis moins
/// d'une minute, n'est jamais touché. Le premier résultat du processus est mémorisé
/// ([`swept_user_leftovers`]).
#[must_use]
pub fn sweep_user_leftovers() -> SweepReport {
    let report = walk(user_directories(), true);
    let _first = SWEPT.set(report);
    report
}

/// Ce que le premier balayage de ce processus a retiré (rien s'il n'a pas eu lieu).
#[must_use]
pub fn swept_user_leftovers() -> SweepReport {
    SWEPT.get().copied().unwrap_or_default()
}

/// Profondeur du balayage des dossiers de travail du magasin de ressources
/// (`.staging-*`, `.removing-*`, `.replaced-*`, `.downloads`).
const STORE_WORKDIR_DEPTH: usize = 4;

/// Inventaire (lecture seule) des dossiers de travail présents dans le magasin
/// de ressources (`.staging-*`, `.removing-*`, `.replaced-*`, `.downloads`).
/// Ils ne sont pas supprimés automatiquement : `.replaced-*` sert au retour
/// arrière et `.downloads` reprend un téléchargement interrompu.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StoreWorkdirInventory {
    pub count: usize,
    pub bytes: u64,
}

fn is_store_workdir(name: &str) -> bool {
    name.starts_with(".staging-")
        || name.starts_with(".removing-")
        || name.starts_with(".replaced-")
        || name == ".downloads"
}

fn directory_bytes(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0_u64;
    for entry in entries.flatten() {
        let entry_path = entry.path();
        let Ok(metadata) = std::fs::symlink_metadata(&entry_path) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            total = total.saturating_add(directory_bytes(&entry_path));
        } else if metadata.is_file() {
            total = total.saturating_add(metadata.len());
        }
    }
    total
}

fn collect_store_workdirs(root: &Path, depth: usize, report: &mut StoreWorkdirInventory) {
    if depth > STORE_WORKDIR_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_store_workdir(&name) {
            report.count = report.count.saturating_add(1);
            report.bytes = report.bytes.saturating_add(directory_bytes(&path));
        } else if !name.starts_with('.') {
            collect_store_workdirs(&path, depth.saturating_add(1), report);
        }
    }
}

/// Inspecte les dossiers de travail du magasin de ressources de l'utilisateur
/// sans rien supprimer.
#[must_use]
pub fn user_store_workdirs_inventory() -> StoreWorkdirInventory {
    let Some(root) = user_resources_directory().ok() else {
        return StoreWorkdirInventory::default();
    };
    let mut report = StoreWorkdirInventory::default();
    collect_store_workdirs(&root, 0, &mut report);
    report
}

/// Comme [`sweep_user_leftovers`], sans rien retirer : `removed` compte les orphelins.
#[must_use]
pub fn user_leftover_inventory() -> SweepReport {
    walk(user_directories(), false)
}

#[cfg(test)]
mod tests {
    use std::{fs, time::Duration};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn dead_partial(directory: &Path, name: &str) -> std::io::Result<PathBuf> {
        fs::create_dir_all(directory)?;
        let path = directory.join(name);
        fs::write(&path, b"12345")?;
        let old = std::time::SystemTime::now() - 2 * Duration::from_secs(60);
        fs::File::options().write(true).open(&path)?.set_modified(old)?;
        Ok(path)
    }

    #[test]
    fn a_vault_under_the_data_directory_is_left_to_the_vault_sweep() -> TestResult {
        let root = tempfile::tempdir()?;
        let data = root.path().join("data");
        let vault = data.join("vault");
        fs::create_dir_all(&vault)?;
        fs::write(vault.join(VAULT_MARKER), b"")?;
        let name = ".nemo-write-0198aabbccddeeff0011223344556610.partial";
        let in_backups = dead_partial(&vault.join(".nemo/backups/x/payload"), name)?;
        let in_git = dead_partial(&vault.join(".git/o"), name)?;
        let in_year = dead_partial(&vault.join("academic-years"), name)?;
        let beside = dead_partial(&data.join("logs"), name)?;
        let directories = || [None, Some(data.clone()), None, None];

        assert_eq!(walk(directories(), false).removed, 1, "seul le dossier hors vault compte");
        assert_eq!(walk(directories(), true).removed, 1);
        assert!(!beside.exists());
        assert!(in_backups.exists() && in_git.exists() && in_year.exists());
        Ok(())
    }

    #[test]
    fn dead_temporaries_of_the_config_data_and_resources_directories_are_swept() -> TestResult {
        let root = tempfile::tempdir()?;
        let config = root.path().join("config");
        let data = root.path().join("data");
        let resources = data.join("resources");
        let current =
            dead_partial(&config, ".nemo-write-0198aabbccddeeff0011223344556601.partial")?;
        let legacy = dead_partial(
            &config.join("ai"),
            ".providers.toml.623511.01a2a31c76697293ac75281c8c1ade0f.partial",
        )?;
        let receipt = dead_partial(
            &resources.join("typst").join("0.13"),
            ".nemo-write-0198aabbccddeeff0011223344556602.partial",
        )?;
        let too_deep = dead_partial(
            &resources.join("typst").join("0.13").join("bin"),
            ".nemo-write-0198aabbccddeeff0011223344556603.partial",
        )?;
        let work = data.join("work");
        let abandoned = work.join("build").join("0198-dead");
        fs::create_dir_all(&abandoned)?;
        fs::write(abandoned.join("lock"), b"")?;
        fs::write(abandoned.join("document.pdf"), b"12")?;
        let held = nemo_fs::scratch::ScratchGroup::create(&work.join("build"))?;
        let directories = || {
            [Some(config.clone()), Some(data.clone()), Some(resources.clone()), Some(work.clone())]
        };

        let inventory = walk(directories(), false);
        assert_eq!((inventory.removed, inventory.bytes), (4, 17));
        assert!(current.exists(), "l'inventaire ne retire rien");

        let report = walk(directories(), true);
        assert_eq!((report.removed, report.bytes), (4, 17));
        assert!(!abandoned.exists() && held.path().exists());
        assert!(!current.exists() && !legacy.exists() && !receipt.exists());
        assert!(too_deep.exists(), "les outils installés ne sont pas parcourus");
        assert_eq!(walk(directories(), true).removed, 0);
        Ok(())
    }

    #[test]
    fn store_workdirs_are_reported_without_being_deleted_by_the_sweep() -> TestResult {
        let root = tempfile::tempdir()?;
        let resources = root.path().join("resources");
        for relative in [
            "typst/.staging-1",
            "typst/.removing-1.0-2",
            "typst/.replaced-1.0-3",
            "asr/whisper/.downloads",
        ] {
            let dir = resources.join(relative);
            fs::create_dir_all(&dir)?;
            fs::write(dir.join("data.bin"), b"12345")?;
        }
        let mut inventory = StoreWorkdirInventory::default();
        collect_store_workdirs(&resources, 0, &mut inventory);
        assert_eq!((inventory.count, inventory.bytes), (4, 20));

        let report = walk([None, None, Some(resources.clone()), None], true);
        assert_eq!(report.removed, 0);
        assert!(resources.join("typst/.replaced-1.0-3").is_dir());
        assert!(resources.join("asr/whisper/.downloads").is_dir());
        Ok(())
    }
}
