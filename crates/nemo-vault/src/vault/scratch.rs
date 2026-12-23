//! Fichiers de travail du vault : où ils vivent, comment les reconnaître, comment
//! retirer ceux d'anciennes versions.

use std::time::Duration;

use nemo_fs::scratch::{self, SweepReport, partial};

use super::*;

/// Dossier de travail du vault, relatif à sa racine, exclu des sauvegardes et des
/// exports. Chaque traitement y range ses fichiers dans `<genre>/<uuid>/`.
pub const SCRATCH_RELATIVE: &str = ".nemo/work";

/// Dossier de travail de repli, à côté d'une sortie, quand aucun dossier du vault
/// n'est donné (tests, usages sans vault).
const FALLBACK_SCRATCH_NAME: &str = ".nemo-work";

/// Vrai si ce chemin relatif au vault désigne un fichier de travail de Nemo : le
/// dossier `.nemo/work`, ou un reste que la 0.5.2 et les versions de travail
/// suivantes laissaient dans les dossiers de ressources (WAV partiel de
/// normalisation, dossier de DeepFilterNet3, fichier temporaire d'écriture).
///
/// Un seul prédicat sert à la sauvegarde, à l'export et au balayage. Il s'applique
/// aussi aux noms de dossiers : l'appelant élague alors tout le contenu, dont les
/// noms ordinaires (`source.wav`) ne trahiraient rien.
#[must_use]
pub fn is_scratch_path(relative: &Path) -> bool {
    let mut names = relative.components().filter_map(|component| match component {
        Component::Normal(name) => name.to_str(),
        _ => None,
    });
    let first = names.next();
    if first == Some(".nemo") && names.next() == Some("work") {
        return true;
    }
    relative.components().any(|component| match component {
        Component::Normal(name) => name.to_str().is_some_and(is_scratch_name),
        _ => false,
    })
}

fn is_scratch_name(name: &str) -> bool {
    name == FALLBACK_SCRATCH_NAME || (name.starts_with(".nemo-") && name.contains(".partial"))
}

impl Vault {
    /// Dossier de travail d'un genre de traitement (`audio`) : `.nemo/work/<genre>`.
    /// Rien n'est créé ici, le premier groupe le crée.
    #[must_use]
    pub fn scratch_root(&self, kind: &str) -> PathBuf {
        self.root.join(SCRATCH_RELATIVE).join(kind)
    }

    /// Vérifie que Nemo peut écrire dans les dossiers de travail qui existent
    /// (`.nemo/work` et chacun de ses genres, dont `audio`) : un fichier d'essai y
    /// est créé puis retiré. Un dossier absent n'est pas une anomalie, le premier
    /// traitement le crée.
    ///
    /// # Errors
    /// Le premier dossier inutilisable avec l'erreur du système.
    pub fn work_directories_probe(&self) -> Result<(), (PathBuf, std::io::Error)> {
        let work = self.root.join(SCRATCH_RELATIVE);
        match fs::symlink_metadata(&work) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err((work, error)),
        }
        let mut directories = vec![work.clone()];
        match fs::read_dir(&work) {
            Ok(entries) => directories.extend(
                entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())),
            ),
            Err(error) => return Err((work, error)),
        }
        directories.sort();
        for directory in directories {
            let probe = directory.join(format!(".doctor-{}.tmp", Uuid::now_v7()));
            let created = nemo_fs::private_create_new().open(&probe).map(drop);
            created.map_err(|error| (directory.clone(), error))?;
            fs::remove_file(&probe).map_err(|error| (directory.clone(), error))?;
        }
        Ok(())
    }

    /// Retire ce qu'un arrêt brutal a laissé dans le vault : les dossiers de travail
    /// de `.nemo/work` dont le propriétaire est mort (audio, réception depuis un
    /// appareil) et les fichiers partiels (`.nemo-*.partial`) de `academic-years`
    /// dont l'auteur n'existe plus, copies d'originaux et d'extractions comprises.
    /// Un élément dont le verrou est tenu par un autre processus n'est jamais touché.
    #[must_use]
    pub fn sweep_crash_leftovers(&self) -> SweepReport {
        self.crash_leftovers(true)
    }

    /// Comme [`Vault::sweep_crash_leftovers`], sans rien retirer : `removed` compte
    /// les restes orphelins.
    #[must_use]
    pub fn crash_leftover_inventory(&self) -> SweepReport {
        self.crash_leftovers(false)
    }

    fn crash_leftovers(&self, remove: bool) -> SweepReport {
        let mut total = SweepReport::default();
        let mut add = |report: SweepReport| {
            total.removed += report.removed;
            total.bytes = total.bytes.saturating_add(report.bytes);
            total.kept += report.kept;
        };
        for kind in child_directories(&self.root.join(SCRATCH_RELATIVE)) {
            add(if remove {
                scratch::sweep(&kind, scratch::UNLOCKED_GROUP_MIN_AGE)
            } else {
                scratch::inspect(&kind, scratch::UNLOCKED_GROUP_MIN_AGE)
            });
        }
        let mut pending = vec![self.root.join("academic-years")];
        while let Some(directory) = pending.pop() {
            add(if remove { partial::sweep(&directory) } else { partial::inspect(&directory) });
            pending.extend(child_directories(&directory));
        }
        total
    }

    /// Retire les restes de travail audio laissés dans les dossiers de ressources
    /// par les versions sans dossier de travail, quand rien n'y a été écrit
    /// depuis `min_age`. Un `normalized.wav` sans `normalization.json` à côté
    /// (arrêt brutal entre la publication du fichier et celle du manifeste) est
    /// retiré de la même façon. Ces restes n'ont pas de verrou : l'âge est le seul
    /// indice d'abandon.
    #[must_use]
    pub fn sweep_legacy_audio_scratch(&self, min_age: Duration) -> SweepReport {
        self.legacy_audio_scratch(min_age, true)
    }

    /// Compte, sans rien retirer, ce que [`Vault::sweep_legacy_audio_scratch`]
    /// et le balayage de `.nemo/work/audio` retireraient, y compris un
    /// `normalized.wav` sans `normalization.json` plus ancien que `legacy_min_age`.
    #[must_use]
    pub fn audio_scratch_inventory(&self, legacy_min_age: Duration) -> SweepReport {
        let current =
            scratch::inspect(&self.scratch_root("audio"), scratch::UNLOCKED_GROUP_MIN_AGE);
        let legacy = self.legacy_audio_scratch(legacy_min_age, false);
        SweepReport {
            removed: current.removed + legacy.removed,
            bytes: current.bytes.saturating_add(legacy.bytes),
            kept: current.kept + legacy.kept,
        }
    }

    fn legacy_audio_scratch(&self, min_age: Duration, remove: bool) -> SweepReport {
        let mut total = SweepReport::default();
        for run in self.audio_run_directories() {
            // Un `normalized.wav` sans `normalization.json` voisin est publié mais jamais
            // déclaré : le processus s'est arrêté entre les deux (SIGKILL, coupure de
            // courant). Aucun lecteur ne l'utilise sans son manifeste.
            let undeclared = !run.join("normalization.json").exists();
            let matcher = |path: &Path| {
                path.file_name().is_some_and(|name| {
                    is_scratch_path(Path::new(name)) || (undeclared && name == "normalized.wav")
                })
            };
            let report = if remove {
                scratch::sweep_stale_files(&run, matcher, min_age)
            } else {
                scratch::inspect_stale_files(&run, matcher, min_age)
            };
            total.removed += report.removed;
            total.bytes = total.bytes.saturating_add(report.bytes);
            total.kept += report.kept;
        }
        total
    }

    /// Dossiers `academic-years/*/courses/*/materials/*` (un par ressource), triés,
    /// sans suivre de lien symbolique.
    pub fn material_directories(&self) -> Vec<PathBuf> {
        let mut directories = vec![self.root.join("academic-years")];
        for segment in [None, Some("courses"), None, Some("materials"), None] {
            directories = directories
                .iter()
                .flat_map(|directory| match segment {
                    Some(name) => vec![directory.join(name)],
                    None => child_directories(directory),
                })
                .collect();
        }
        directories
    }

    /// `academic-years/*/courses/*/materials/*/derived/audio/run-*`, sans suivre
    /// de lien symbolique.
    fn audio_run_directories(&self) -> Vec<PathBuf> {
        self.material_directories()
            .iter()
            .flat_map(|material| child_directories(&material.join("derived").join("audio")))
            .filter(|run| {
                run.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("run-"))
            })
            .collect()
    }
}

fn child_directories(directory: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut children = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir()))
        .collect::<Vec<_>>();
    children.sort();
    children
}

#[cfg(test)]
mod tests {
    use std::{fs::File, time::SystemTime};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn is_scratch_path_covers_work_area_and_legacy_names() {
        for scratch in [
            ".nemo/work/audio/x/lock",
            ".nemo/work",
            "academic-years/a/courses/c/materials/m/derived/audio/run-x/.nemo-audio-1.partial.wav",
            "run-x/.nemo-audio-1.partial.deepfilter/source.wav",
            "m/.nemo-0198.partial",
            "run-x/.nemo-work/g/output.partial.wav",
        ] {
            assert!(is_scratch_path(Path::new(scratch)), "{scratch} est du travail");
        }
        for ordinary in [
            "academic-years/a/courses/c/materials/m/derived/audio/run-x/normalized.wav",
            "source.wav",
            "original.m4a",
            "metadata.json",
            "notes.partial",
            ".nemo/state.sqlite3",
            "models/.nemo-model-manifest.json",
            "a/work/b",
        ] {
            assert!(!is_scratch_path(Path::new(ordinary)), "{ordinary} est un fichier ordinaire");
        }
    }

    fn age(path: &Path, by: Duration) -> std::io::Result<()> {
        File::open(path)?.set_modified(SystemTime::now() - by)
    }

    fn run_directory(vault: &Vault) -> Result<PathBuf, Box<dyn std::error::Error>> {
        let run = vault
            .root()
            .join("academic-years/2026/courses/c1_algo/materials/m1/derived/audio/run-abc");
        fs::create_dir_all(&run)?;
        Ok(run)
    }

    #[test]
    fn legacy_sweep_removes_old_leftovers_and_keeps_fresh_ones() -> TestResult {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path(), "Europe/Paris")?;
        let run = run_directory(&vault)?;
        let old_file = run.join(".nemo-audio-1.partial.wav");
        let old_directory = run.join(".nemo-audio-2.partial.deepfilter");
        let fresh_file = run.join(".nemo-audio-3.partial.wav");
        let normalized = run.join("normalized.wav");
        fs::write(&old_file, b"1234")?;
        fs::create_dir(old_directory.as_path())?;
        fs::write(old_directory.join("source.wav"), b"123456")?;
        fs::write(&fresh_file, b"x")?;
        fs::write(&normalized, b"audio")?;
        fs::write(run.join("normalization.json"), b"{}")?;
        let day = Duration::from_secs(86_400);
        age(&old_directory.join("source.wav"), day)?;
        age(&old_directory, day)?;
        age(&old_file, day)?;
        age(&normalized, day)?;

        let inventory = vault.audio_scratch_inventory(Duration::from_secs(3600));
        assert_eq!(inventory.removed, 2);
        assert!(old_file.exists(), "l'inventaire ne retire rien");

        let report = vault.sweep_legacy_audio_scratch(Duration::from_secs(3600));

        assert_eq!((report.removed, report.bytes, report.kept), (2, 10, 1));
        assert!(!old_file.exists() && !old_directory.exists());
        assert!(fresh_file.exists() && normalized.exists());
        Ok(())
    }

    #[test]
    fn legacy_sweep_removes_an_old_normalized_wav_that_has_no_manifest() -> TestResult {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path(), "Europe/Paris")?;
        let run = run_directory(&vault)?;
        let normalized = run.join("normalized.wav");
        fs::write(&normalized, b"audio")?;

        let fresh = vault.sweep_legacy_audio_scratch(Duration::from_secs(3600));
        assert_eq!((fresh.removed, fresh.kept), (0, 1));
        assert!(normalized.exists(), "une publication récente peut encore être déclarée");

        age(&normalized, Duration::from_secs(86_400))?;
        let inventory = vault.audio_scratch_inventory(Duration::from_secs(3600));
        assert_eq!((inventory.removed, inventory.bytes), (1, 5));
        assert!(normalized.exists(), "l'inventaire ne retire rien");
        let report = vault.sweep_legacy_audio_scratch(Duration::from_secs(3600));
        assert_eq!((report.removed, report.bytes), (1, 5));
        assert!(!normalized.exists());
        Ok(())
    }

    #[test]
    fn the_inventory_counts_abandoned_groups_under_the_work_area() -> TestResult {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path(), "Europe/Paris")?;
        let root = vault.scratch_root("audio");
        assert_eq!(vault.audio_scratch_inventory(Duration::from_secs(3600)).removed, 0);
        assert!(!root.exists(), "l'inventaire ne crée rien");
        let abandoned = root.join("0198-dead");
        fs::create_dir_all(&abandoned)?;
        fs::write(abandoned.join("lock"), b"")?;
        fs::write(abandoned.join("output.partial.wav"), b"123")?;
        let live = scratch::ScratchGroup::create(&root)?;

        let inventory = vault.audio_scratch_inventory(Duration::from_secs(3600));

        assert_eq!((inventory.removed, inventory.bytes, inventory.kept), (1, 3, 1));
        assert!(abandoned.exists() && live.path().exists());
        Ok(())
    }

    #[test]
    fn the_crash_sweep_removes_dead_partials_and_groups_but_keeps_live_ones() -> TestResult {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path(), "Europe/Paris")?;
        let material = vault.root().join("academic-years/2026/courses/c1_algo/materials/m1");
        let derived = material.join("derived/extractions/run-1");
        fs::create_dir_all(&derived)?;
        let dead_copy = material.join(".nemo-copy-0198aabbccddeeff0011223344556601.partial");
        let dead_extraction = derived.join(".nemo-copy-0198aabbccddeeff0011223344556602.partial");
        fs::write(&dead_copy, b"12345")?;
        fs::write(&dead_extraction, b"123")?;
        let live = partial::PartialFile::create(&material, "copy")?;
        let fresh = material.join(".nemo-copy-0198aabbccddeeff0011223344556603.partial");
        fs::write(&fresh, b"x")?;
        let ordinary = material.join("original.pdf");
        fs::write(&ordinary, b"pdf")?;
        let minute = Duration::from_secs(120);
        for old in [&dead_copy, &dead_extraction, live.path(), &ordinary] {
            age(old, minute)?;
        }
        let abandoned = vault.scratch_root("upload").join("0198-dead");
        fs::create_dir_all(&abandoned)?;
        fs::write(abandoned.join("lock"), b"")?;
        fs::write(abandoned.join("partiel.bin"), b"1234567")?;
        let held = scratch::ScratchGroup::create(&vault.scratch_root("upload"))?;

        let inventory = vault.crash_leftover_inventory();
        assert_eq!((inventory.removed, inventory.bytes), (3, 15));
        assert!(dead_copy.exists() && abandoned.exists(), "l'inventaire ne retire rien");

        let report = vault.sweep_crash_leftovers();

        assert_eq!((report.removed, report.bytes), (3, 15));
        assert!(!dead_copy.exists() && !dead_extraction.exists() && !abandoned.exists());
        assert!(live.path().exists() && fresh.exists() && ordinary.exists());
        assert!(held.path().exists());
        assert_eq!(vault.sweep_crash_leftovers().removed, 0);
        Ok(())
    }

    #[test]
    fn a_copy_publishes_without_leaving_a_partial() -> TestResult {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path(), "Europe/Paris")?;
        let source = directory.path().join("source.bin");
        fs::write(&source, vec![7_u8; 200_000])?;
        let relative = "academic-years/2026/courses/c1_algo/materials/m1/original.bin";
        vault.copy_file_new(&source, relative)?;
        assert!(vault.copy_file_new(&source, relative).is_err(), "jamais de remplacement");
        vault.copy_file_atomic(&source, relative)?;
        vault.write_new("academic-years/2026/courses/c1_algo/materials/m1/note.txt", b"x")?;
        let folder = vault.root().join("academic-years/2026/courses/c1_algo/materials/m1");
        let leftovers = fs::read_dir(&folder)?
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".partial"))
            .count();
        assert_eq!(leftovers, 0);
        assert_eq!(vault.crash_leftover_inventory().removed, 0);
        Ok(())
    }

    #[test]
    fn an_empty_directory_is_removed_and_one_with_content_is_kept() -> TestResult {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path(), "Europe/Paris")?;
        let run =
            vault.ensure_directory("academic-years/a/materials/m/derived/extractions/run-1")?;
        let kept =
            vault.ensure_directory("academic-years/a/materials/m/derived/extractions/run-2")?;
        fs::write(kept.join("whisper-output.json"), b"{}")?;
        assert!(
            vault
                .remove_empty_directory("academic-years/a/materials/m/derived/extractions/run-1")?
        );
        assert!(!run.exists());
        assert!(
            !vault
                .remove_empty_directory("academic-years/a/materials/m/derived/extractions/run-2")?
        );
        assert!(kept.join("whisper-output.json").exists());
        assert!(
            !vault
                .remove_empty_directory("academic-years/a/materials/m/derived/extractions/run-9")?
        );
        assert!(vault.remove_empty_directory("../dehors").is_err(), "chemin hors du vault refusé");
        Ok(())
    }

    #[test]
    fn the_scratch_root_lives_under_the_work_area() -> TestResult {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path(), "Europe/Paris")?;
        let root = vault.scratch_root("audio");
        let relative = root.strip_prefix(vault.root())?;
        assert!(is_scratch_path(relative));
        assert_eq!(relative, Path::new(".nemo/work/audio"));
        Ok(())
    }
}
