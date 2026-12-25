//! Fichiers de travail du vault : où ils vivent, comment les reconnaître, comment
//! retirer ceux d'anciennes versions.

use std::time::Duration;

use nemo_fs::scratch::{self, SweepReport, partial};

use super::*;

/// Dossier de travail du vault, relatif à sa racine, exclu des sauvegardes et des
/// exports. Chaque traitement y range ses fichiers dans `<genre>/<uuid>/`.
pub const SCRATCH_RELATIVE: &str = ".nemo/work";

/// Staging des appels IA, relatif à la racine du vault : un groupe verrouillé par appel.
const STAGING_RELATIVE: &str = "ai/operation-staging";

/// Nom du repère de dernier balayage complet, dans `.nemo/work`.
const SWEEP_STAMP_FILE: &str = "sweep-stamp";

/// Dossier de travail de repli, à côté d'une sortie, quand aucun dossier du vault
/// n'est donné (tests, usages sans vault).
const FALLBACK_SCRATCH_NAME: &str = ".nemo-work";

/// Vrai si ce chemin relatif au vault désigne un fichier de travail de Nemo : le
/// dossier `.nemo/work`, le staging des appels IA (`ai/operation-staging`), ou un reste que la 0.5.2 et les versions de travail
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
    let second = names.next();
    if (first == Some(".nemo") && second == Some("work"))
        || (first == Some("ai") && second == Some("operation-staging"))
    {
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
    /// de `.nemo/work` et du staging des appels IA dont le propriétaire est mort,
    /// les fichiers partiels (`.nemo-*.partial`, et les temporaires d'écriture des
    /// versions antérieures) de tout le vault dont l'auteur n'existe plus, puis les dossiers de
    /// ressource que ce balayage a laissés vides.
    /// Un élément dont le verrou est tenu par un autre processus n'est jamais touché.
    ///
    /// Le parcours est toujours complet : c'est celui qu'appellent la sauvegarde et
    /// les commandes qui exigent un vault propre. À l'ouverture ordinaire, voir
    /// [`Vault::sweep_crash_leftovers_if_due`].
    #[must_use]
    pub fn sweep_crash_leftovers(&self) -> SweepReport {
        let report = self.crash_leftovers(true, true);
        self.record_full_sweep();
        report
    }

    /// Comme [`Vault::sweep_crash_leftovers`], mais le parcours de tout le vault (le
    /// seul qui coûte avec des dizaines de milliers de fichiers) n'a lieu que si le
    /// dernier remonte à [`scratch::stamp::SWEEP_INTERVAL`] ou plus. Les dossiers de
    /// travail, peu nombreux, sont toujours examinés. Un reste mort peut donc vivre
    /// jusqu'à l'intervalle de plus ; `nemo doctor` l'inventorie toujours en entier et la
    /// sauvegarde balaie d'abord en entier.
    #[must_use]
    pub fn sweep_crash_leftovers_if_due(&self) -> SweepReport {
        let full = self.sweep_stamp().is_due(scratch::stamp::SWEEP_INTERVAL);
        let report = self.crash_leftovers(true, full);
        if full {
            self.record_full_sweep();
        }
        report
    }

    /// Comme [`Vault::sweep_crash_leftovers`], sans rien retirer : `removed` compte
    /// les restes orphelins.
    #[must_use]
    pub fn crash_leftover_inventory(&self) -> SweepReport {
        self.crash_leftovers(false, true)
    }

    /// Repère du dernier balayage complet, dans `.nemo/work` : exclu des sauvegardes
    /// et des exports comme tout le dossier de travail.
    fn sweep_stamp(&self) -> scratch::stamp::SweepStamp {
        scratch::stamp::SweepStamp::new(self.root.join(SCRATCH_RELATIVE).join(SWEEP_STAMP_FILE))
    }

    fn record_full_sweep(&self) {
        // Meilleur effort : sans repère, le prochain balayage complet a lieu plus tôt.
        let _unrecorded = self.sweep_stamp().record();
    }

    fn crash_leftovers(&self, remove: bool, full: bool) -> SweepReport {
        let mut total = SweepReport::default();
        let mut add = |report: SweepReport| {
            total.removed += report.removed;
            total.bytes = total.bytes.saturating_add(report.bytes);
            total.kept += report.kept;
        };
        let mut group_roots = child_directories(&self.root.join(SCRATCH_RELATIVE));
        group_roots.push(self.root.join(STAGING_RELATIVE));
        for root in group_roots {
            add(if remove {
                scratch::sweep(&root, scratch::UNLOCKED_GROUP_MIN_AGE)
            } else {
                scratch::inspect(&root, scratch::UNLOCKED_GROUP_MIN_AGE)
            });
        }
        // Le repère de balayage s'écrit à la racine de `.nemo/work` : un temporaire
        // d'écriture laissé là par un arrêt brutal n'est dans aucun groupe.
        let work_root = self.root.join(SCRATCH_RELATIVE);
        add(if remove { partial::sweep(&work_root) } else { partial::inspect(&work_root) });
        if !full {
            return total;
        }
        // Tout le vault : un temporaire d'écriture atomique peut dormir dans `ai/`, `.nemo/`
        // ou n'importe quel dossier d'année. Les dossiers à verrou propre, les sauvegardes
        // (leur payload est une copie) et un dépôt Git éventuel ne sont pas parcourus.
        let skip = |path: &Path| self.is_unswept_directory(path);
        add(if remove {
            partial::sweep_tree(&self.root, usize::MAX, &skip)
        } else {
            partial::inspect_tree(&self.root, usize::MAX, &skip)
        });
        let materials = self.material_directories();
        add(if remove {
            scratch::sweep_empty_directories(&materials, partial::MIN_AGE)
        } else {
            scratch::inspect_empty_directories(&materials, partial::MIN_AGE)
        });
        total
    }

    /// Dossiers que le balayage des partiels ne parcourt pas : `.nemo/work` et le
    /// staging IA (groupes à verrou propre), `.nemo/backups` et un dépôt Git.
    fn is_unswept_directory(&self, path: &Path) -> bool {
        if path.file_name().is_some_and(|name| name == ".git") {
            return true;
        }
        path.strip_prefix(&self.root).is_ok_and(|relative| {
            [SCRATCH_RELATIVE, STAGING_RELATIVE, ".nemo/backups"]
                .iter()
                .any(|skipped| relative == Path::new(skipped))
        })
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

    /// Compte les restes audio historiques admissibles sans modifier le vault.
    #[must_use]
    pub fn legacy_audio_scratch_inventory(&self, min_age: Duration) -> SweepReport {
        self.legacy_audio_scratch(min_age, false)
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
            "ai/operation-staging/0198-x/operation/operation.json",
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
        let mut options = File::options();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // Windows exige BACKUP_SEMANTICS pour ouvrir un dossier et régler son mtime.
            // WRITE_ATTRIBUTES suffit et évite de demander un accès en écriture au contenu.
            options.access_mode(0x0100).custom_flags(0x0200_0000);
        }
        #[cfg(not(windows))]
        options.read(true);
        options.open(path)?.set_modified(SystemTime::now() - by)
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
    fn a_dead_temporary_loose_in_the_work_root_is_swept_even_without_a_full_walk() -> TestResult {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path(), "Europe/Paris")?;
        let work = vault.root.join(SCRATCH_RELATIVE);
        fs::create_dir_all(&work)?;
        let loose = work.join(partial::new_name("write"));
        fs::write(&loose, b"")?;
        age(&loose, Duration::from_secs(120))?;
        vault.record_full_sweep();

        assert_eq!(vault.crash_leftover_inventory().removed, 1);
        assert!(loose.exists(), "l'inventaire ne retire rien");
        assert_eq!(vault.sweep_crash_leftovers_if_due().removed, 1);
        assert!(!loose.exists());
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

    #[test]
    fn the_due_sweep_walks_the_whole_vault_at_most_once_per_interval() -> TestResult {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path(), "Europe/Paris")?;
        let minute = Duration::from_secs(120);
        let plant = |name: &str| -> std::io::Result<PathBuf> {
            let path = vault.root().join("ai").join(name);
            fs::create_dir_all(path.parent().unwrap_or(vault.root()))?;
            fs::write(&path, b"12")?;
            age(&path, minute)?;
            Ok(path)
        };
        let first = plant(".nemo-write-0198aabbccddeeff0011223344556611.partial")?;
        let stamp = vault.root().join(SCRATCH_RELATIVE).join(SWEEP_STAMP_FILE);
        assert!(!stamp.exists());

        assert_eq!(vault.sweep_crash_leftovers_if_due().removed, 1, "pas de repère : parcours");
        assert!(!first.exists() && stamp.exists());

        let second = plant(".nemo-write-0198aabbccddeeff0011223344556612.partial")?;
        assert_eq!(
            vault.sweep_crash_leftovers_if_due().removed,
            0,
            "repère frais : pas de parcours"
        );
        assert!(second.exists());
        assert_eq!(vault.crash_leftover_inventory().removed, 1, "doctor compte toujours en entier");

        // Un groupe de travail mort est retiré même quand le parcours complet est sauté.
        let dead_group = vault.scratch_root("audio").join("0198-dead");
        fs::create_dir_all(&dead_group)?;
        fs::write(dead_group.join("lock"), b"")?;
        age(&dead_group, minute)?;
        assert_eq!(vault.sweep_crash_leftovers_if_due().removed, 1);
        assert!(!dead_group.exists() && second.exists());

        // Le parcours complet explicite (sauvegarde) ignore le repère.
        assert_eq!(vault.sweep_crash_leftovers().removed, 1);
        assert!(!second.exists());

        // Un repère trop ancien rend le parcours à nouveau dû.
        let third = plant(".nemo-write-0198aabbccddeeff0011223344556613.partial")?;
        age(&stamp, 2 * scratch::stamp::SWEEP_INTERVAL)?;
        assert_eq!(vault.sweep_crash_leftovers_if_due().removed, 1);
        assert!(!third.exists());
        Ok(())
    }

    #[test]
    fn the_crash_sweep_covers_the_whole_vault_the_ai_staging_and_empty_resource_folders()
    -> TestResult {
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path(), "Europe/Paris")?;
        let minute = Duration::from_secs(120);
        let plant = |relative: &str, bytes: &[u8]| -> std::io::Result<PathBuf> {
            let path = vault.root().join(relative);
            fs::create_dir_all(path.parent().unwrap_or(vault.root()))?;
            fs::write(&path, bytes)?;
            age(&path, minute)?;
            Ok(path)
        };
        let current = plant("ai/.nemo-write-0198aabbccddeeff0011223344556601.partial", b"123")?;
        let legacy =
            plant("ai/.providers.toml.4242.01a2a31c76697293ac75281c8c1ade0f.partial", b"1234")?;
        let at_root = plant(".nemo/.nemo-write-0198aabbccddeeff0011223344556602.partial", b"12")?;
        let backups = plant(
            ".nemo/backups/x/payload/.nemo-write-0198aabbccddeeff0011223344556603.partial",
            b"1",
        )?;
        let git = plant(".git/objects/.nemo-write-0198aabbccddeeff0011223344556604.partial", b"1")?;
        let staging = vault.root().join("ai/operation-staging/0198-dead");
        fs::create_dir_all(staging.join("operation"))?;
        fs::write(staging.join("lock"), b"")?;
        fs::write(staging.join("operation/operation.json"), b"{}")?;
        let live_staging =
            scratch::ScratchGroup::create(&vault.root().join("ai/operation-staging"))?;
        let empty = vault.root().join("academic-years/2026/courses/c1/materials/m-empty");
        fs::create_dir_all(&empty)?;
        age(&empty, minute)?;
        let fresh_empty = vault.root().join("academic-years/2026/courses/c1/materials/m-fresh");
        fs::create_dir_all(&fresh_empty)?;

        let inventory = vault.crash_leftover_inventory();
        assert_eq!(inventory.removed, 5, "{inventory:?}");
        assert!(current.exists() && staging.exists(), "l'inventaire ne retire rien");

        let report = vault.sweep_crash_leftovers();

        assert_eq!(report.removed, 5);
        assert_eq!(report.bytes, 3 + 4 + 2 + 2);
        for gone in [&current, &legacy, &at_root, &staging, &empty] {
            assert!(!gone.exists(), "{} doit être retiré", gone.display());
        }
        assert!(backups.exists() && git.exists(), "sauvegardes et dépôt Git ne sont pas parcourus");
        assert!(live_staging.path().exists() && fresh_empty.exists());
        assert_eq!(vault.sweep_crash_leftovers().removed, 0);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_copy_does_not_leave_the_resource_folder_it_created() -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir()?;
        let vault = Vault::initialize(directory.path(), "Europe/Paris")?;
        let source = directory.path().join("source.bin");
        fs::write(&source, b"contenu")?;
        fs::set_permissions(&source, fs::Permissions::from_mode(0o000))?;
        let relative = "academic-years/2026/courses/c1_algo/materials/m-new/original.bin";
        let readable = fs::File::open(&source).is_ok();

        let result = vault.copy_file_new(&source, relative);

        fs::set_permissions(&source, fs::Permissions::from_mode(0o600))?;
        if readable {
            return Ok(()); // exécuté avec des droits qui ignorent le mode 000 (root)
        }
        assert!(result.is_err());
        assert!(
            !vault.root().join("academic-years/2026/courses/c1_algo/materials/m-new").exists(),
            "le dossier créé par la copie ratée est retiré"
        );
        Ok(())
    }
}
