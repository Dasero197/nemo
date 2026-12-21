//! Lecture et écriture de `onboarding.toml`, sur `nemo-fs`.
//!
//! `nemo-onboarding` ne fait que lire et écrire le texte de l'état ; l'accès au
//! disque se fait ici : lecture bornée qui refuse un lien symbolique, écriture
//! atomique en `0600`.
//!
//! Un état qu'on ne sait pas lire n'est jamais écrasé : il est mis de côté sous un
//! nom daté, et l'accueil repart de zéro. Un état écrit par une version plus
//! récente de Nemo n'est pas « illisible » : il reste en place, intact.
use super::*;

use chrono::DateTime;
use nemo_onboarding::{
    MAX_STATE_BYTES, ONBOARDING_LOCK_FILE, ONBOARDING_STATE_FILE, OnboardingState, SCHEMA_VERSION,
    StateError,
};

/// Ce que contient le fichier d'état.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum LoadOutcome {
    /// Pas de fichier : l'accueil n'a jamais été proposé.
    Absent,
    Valid(OnboardingState),
    /// Écrit par une version plus récente de Nemo (sa `schema_version`).
    Newer(u32),
    /// Trop gros, pas du texte, syntaxe ou champ inconnu, version inconnue.
    Unreadable {
        reason: String,
    },
}

/// Résultat final d'un chargement qui a déjà traité un fichier inutilisable.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Resolved {
    /// Rien à reprendre : pas de fichier, ou un fichier mis de côté par un autre
    /// processus entre-temps.
    Absent,
    Valid(OnboardingState),
    /// Fichier plus récent que cette version de Nemo, laissé tel quel.
    Newer(u32),
    /// Fichier inutilisable mis de côté : l'accueil repart de zéro. `notice` est la
    /// phrase d'avertissement, sur une ligne et sans préfixe.
    SetAside {
        notice: String,
    },
    /// Fichier inutilisable, mis de côté impossible : il reste en place, rien n'est
    /// écrit par-dessus. `notice` dit pourquoi et ce qui le débloque ; à l'appelant
    /// d'ajouter ce qui se passe ensuite.
    Stuck {
        notice: String,
    },
}

/// Tentatives de nom daté avant d'abandonner : un compteur, jamais une boucle sans fin.
const QUARANTINE_ATTEMPTS: u32 = 1000;

/// Fichier d'état de l'accueil.
pub(super) struct OnboardingStore {
    path: PathBuf,
}

impl OnboardingStore {
    /// Le fichier du dossier de configuration de l'utilisateur.
    pub(super) fn open() -> Result<Self> {
        Ok(Self::at(nemo_config::user_config_directory()?.join(ONBOARDING_STATE_FILE)))
    }

    pub(super) fn at(path: PathBuf) -> Self {
        Self { path }
    }

    /// Prend le verrou de l'accueil, posé sur son propre fichier à côté de l'état
    /// (jamais sur l'état : `nemo-fs` le remplace par renommage). `Ok(None)` : un autre
    /// terminal, ou ce processus, tient déjà le verrou. Le système le libère à la
    /// fermeture de la garde, donc aussi quand le processus meurt.
    pub(super) fn try_lock(&self) -> Result<Option<nemo_fs::lock::LockGuard>> {
        let directory = self.path.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(directory)
            .with_context(|| format!("création de {}", directory.display()))?;
        let lock = directory.join(ONBOARDING_LOCK_FILE);
        nemo_fs::lock::try_exclusive(&lock)
            .with_context(|| format!("verrou de l'accueil {}", lock.display()))
    }

    /// Classe le fichier d'état sans jamais le modifier.
    pub(super) fn load(&self) -> LoadOutcome {
        let text = match nemo_fs::read_bounded_to_string(&self.path, MAX_STATE_BYTES) {
            Ok(Some(text)) => text,
            Ok(None) => return LoadOutcome::Absent,
            Err(error) => return LoadOutcome::Unreadable { reason: one_line(&error.to_string()) },
        };
        match OnboardingState::parse_schema_version(&text) {
            Some(version) if version > SCHEMA_VERSION => return LoadOutcome::Newer(version),
            _ => {}
        }
        match OnboardingState::parse(&text) {
            Ok(state) => LoadOutcome::Valid(state),
            Err(StateError::Invalid(reason)) => LoadOutcome::Unreadable { reason },
        }
    }

    /// Charge l'état ; un fichier illisible est mis de côté, jamais écrasé.
    pub(super) fn resolve(&self, now: DateTime<Utc>) -> Resolved {
        match self.load() {
            LoadOutcome::Absent => Resolved::Absent,
            LoadOutcome::Valid(state) => Resolved::Valid(state),
            LoadOutcome::Newer(version) => Resolved::Newer(version),
            LoadOutcome::Unreadable { reason } => {
                // Le détail de l'analyseur ne va pas à l'écran : une ligne suffit.
                tracing::warn!(%reason, "état de l'accueil illisible");
                self.set_aside(now, "était illisible")
            }
        }
    }

    /// Met le fichier d'état de côté, sous `onboarding.toml.illisible-<date>`, pour
    /// que l'accueil reparte de zéro sans perdre ses octets. `why` complète
    /// « l'état de l'accueil … » dans l'avertissement.
    pub(super) fn set_aside(&self, now: DateTime<Utc>, why: &str) -> Resolved {
        match self.quarantine(now) {
            Ok(Some(kept)) => Resolved::SetAside {
                notice: format!(
                    "l'état de l'accueil {why} ; il est gardé dans {} et l'accueil repart de zéro.",
                    kept.display()
                ),
            },
            // Un autre terminal l'a déjà déplacé : l'état est bien parti.
            Ok(None) => Resolved::Absent,
            Err(error) => Resolved::Stuck {
                notice: format!(
                    "l'état de l'accueil {why} et n'a pas pu être mis de côté ({}) ; déplace ou supprime {} à la main, puis relance `nemo onboarding`.",
                    one_line(&format!("{error:#}")),
                    self.path.display()
                ),
            },
        }
    }

    /// Déplace le fichier d'état vers un nom daté libre (UTC, suffixe `-2`, `-3`…
    /// en cas de collision). Le déplacement n'écrase jamais rien (`nemo-fs`) : deux
    /// terminaux qui s'y mettent ensemble ne perdent aucun octet. `Ok(None)` si le
    /// fichier n'existe plus.
    fn quarantine(&self, now: DateTime<Utc>) -> Result<Option<PathBuf>> {
        let mut base = self.path.clone().into_os_string();
        base.push(format!(".illisible-{}", now.format("%Y%m%dT%H%M%SZ")));
        for attempt in 1..=QUARANTINE_ATTEMPTS {
            let mut target = base.clone();
            if attempt > 1 {
                target.push(format!("-{attempt}"));
            }
            let target = PathBuf::from(target);
            match nemo_fs::rename_no_replace(&self.path, &target) {
                Ok(()) => return Ok(Some(target)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        bail!("tous les noms datés de {} sont déjà pris", self.path.display())
    }

    /// Remplace l'état enregistré d'un bloc.
    pub(super) fn save(&self, state: &OnboardingState) -> Result<()> {
        let text = state.to_toml()?;
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("création du dossier de configuration {}", parent.display())
            })?;
        }
        nemo_fs::write_atomic(&self.path, text.as_bytes(), nemo_fs::Mode::Private)
            .with_context(|| format!("écriture de l'état de l'accueil {}", self.path.display()))?;
        // Les versions précédentes écrivaient par un temporaire à nom fixe, laissé
        // en place quand l'écriture échouait.
        let _leftover = fs::remove_file(self.path.with_extension("toml.tmp"));
        Ok(())
    }
}

/// Un message sur une seule ligne.
pub(super) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::super::flow;
    use super::*;
    use chrono::TimeZone;
    use nemo_onboarding::{OnboardingStatus, OnboardingStep};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn the_state_round_trips_privately_and_drops_the_old_fixed_temporary() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("nemo").join(ONBOARDING_STATE_FILE);
        let store = OnboardingStore::at(path.clone());
        assert_eq!(store.load(), LoadOutcome::Absent);

        let mut state = OnboardingState::default();
        state.complete_step(OnboardingStep::Ai);
        std::fs::create_dir_all(directory.path().join("nemo"))?;
        std::fs::write(path.with_extension("toml.tmp"), "moitié")?;
        store.save(&state)?;

        let LoadOutcome::Valid(loaded) = store.load() else {
            return Err("état absent".into());
        };
        assert_eq!(loaded, state);
        assert_eq!(loaded.status, OnboardingStatus::InProgress);
        assert!(!path.with_extension("toml.tmp").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        }
        Ok(())
    }

    #[test]
    fn an_oversized_state_is_refused_without_being_read_whole() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(ONBOARDING_STATE_FILE);
        let oversized = usize::try_from(MAX_STATE_BYTES)? + 1;
        std::fs::write(&path, "#".repeat(oversized))?;
        assert!(matches!(OnboardingStore::at(path).load(), LoadOutcome::Unreadable { .. }));
        Ok(())
    }

    fn at_noon() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 21, 12, 30, 5).single().unwrap_or_default()
    }

    fn corrupt_store(
        directory: &Path,
        bytes: &[u8],
    ) -> Result<(OnboardingStore, PathBuf), Box<dyn std::error::Error>> {
        let path = directory.join(ONBOARDING_STATE_FILE);
        std::fs::write(&path, bytes)?;
        Ok((OnboardingStore::at(path.clone()), path))
    }

    #[test]
    fn an_unreadable_state_is_set_aside_with_its_bytes_and_counts_as_never_run() -> TestResult {
        let directory = tempfile::tempdir()?;
        let original = b"schema_version = [\nstatus = \n";
        let (store, path) = corrupt_store(directory.path(), original)?;
        assert!(matches!(store.load(), LoadOutcome::Unreadable { .. }));

        let Resolved::SetAside { notice } = store.resolve(at_noon()) else {
            return Err("l'état illisible aurait dû être mis de côté".into());
        };
        let kept = directory.path().join("onboarding.toml.illisible-20261221T123005Z");
        assert!(!path.exists());
        assert_eq!(std::fs::read(&kept)?, original);
        assert!(notice.contains(&kept.display().to_string()), "{notice}");
        assert!(!notice.contains('\n'), "{notice:?}");
        assert_eq!(notice.matches("illisible").count(), 2, "un seul mot dans la phrase : {notice}");
        // Le fichier est parti : l'avertissement ne revient pas.
        assert_eq!(store.resolve(at_noon()), Resolved::Absent);
        Ok(())
    }

    #[test]
    fn a_second_set_aside_in_the_same_second_keeps_the_first_copy() -> TestResult {
        let directory = tempfile::tempdir()?;
        let (store, path) = corrupt_store(directory.path(), b"un = [")?;
        store.resolve(at_noon());
        std::fs::write(&path, b"deux = [")?;
        store.resolve(at_noon());
        std::fs::write(&path, b"trois = [")?;
        store.resolve(at_noon());

        let name = "onboarding.toml.illisible-20261221T123005Z";
        assert_eq!(std::fs::read(directory.path().join(name))?, b"un = [");
        assert_eq!(std::fs::read(directory.path().join(format!("{name}-2")))?, b"deux = [");
        assert_eq!(std::fs::read(directory.path().join(format!("{name}-3")))?, b"trois = [");
        Ok(())
    }

    #[test]
    fn a_newer_state_is_reported_and_left_untouched() -> TestResult {
        let directory = tempfile::tempdir()?;
        let original = b"schema_version = 9\nstatus = \"completed\"\nnouveau_champ = true\n";
        let (store, path) = corrupt_store(directory.path(), original)?;
        assert_eq!(store.load(), LoadOutcome::Newer(9));
        assert_eq!(store.resolve(at_noon()), Resolved::Newer(9));
        assert_eq!(std::fs::read(&path)?, original);
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn every_unreadable_shape_is_classified_unreadable() -> TestResult {
        let directory = tempfile::tempdir()?;
        let cases: [&[u8]; 4] = [
            b"schema_version = 1\nsurprise = 1\n",
            b"schema_version = 1\nstep = \"inconnue\"\n",
            b"\xff\xfe\x00",
            b"schema_version = 0\n",
        ];
        for bytes in cases {
            let (store, _) = corrupt_store(directory.path(), bytes)?;
            assert!(
                matches!(store.load(), LoadOutcome::Unreadable { ref reason } if !reason.contains('\n')),
                "{bytes:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_restart_sets_aside_a_newer_state_but_replaces_a_valid_one() -> TestResult {
        let directory = tempfile::tempdir()?;
        let newer = b"schema_version = 9\n";
        let (store, path) = corrupt_store(directory.path(), newer)?;
        let fresh = flow::restart_state(&store)?;
        assert_eq!(fresh, Some(OnboardingState::default()));
        assert!(!path.exists());
        let kept = std::fs::read_dir(directory.path())?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read(&kept[0])?, newer);

        let mut state = OnboardingState::default();
        state.complete_step(OnboardingStep::Ai);
        store.save(&state)?;
        assert_eq!(flow::restart_state(&store)?, Some(OnboardingState::default()));
        // Un état valide est remplacé sans copie : le dossier ne gagne aucun fichier.
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 2);
        Ok(())
    }

    #[test]
    fn a_resumed_onboarding_stops_on_a_newer_state_and_restarts_after_a_corrupt_one() -> TestResult
    {
        let directory = tempfile::tempdir()?;
        let newer = b"schema_version = 9\n";
        let (store, path) = corrupt_store(directory.path(), newer)?;
        assert_eq!(flow::resume_state(&store)?, None);
        assert_eq!(std::fs::read(&path)?, newer);

        std::fs::write(&path, b"[[")?;
        assert_eq!(flow::resume_state(&store)?, Some(OnboardingState::default()));
        assert!(!path.exists());
        // L'enregistrement qui suit ne détruit pas la copie mise de côté.
        store.save(&OnboardingState::default())?;
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 2);
        Ok(())
    }

    #[test]
    fn a_restart_sets_aside_a_corrupt_state_and_keeps_its_bytes() -> TestResult {
        let directory = tempfile::tempdir()?;
        let original = b"schema_version = [\nstatus = \n";
        let (store, path) = corrupt_store(directory.path(), original)?;
        assert_eq!(flow::restart_state(&store)?, Some(OnboardingState::default()));
        assert!(!path.exists());
        let kept = std::fs::read_dir(directory.path())?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read(&kept[0])?, original);
        Ok(())
    }

    #[test]
    fn setting_aside_a_file_that_is_already_gone_is_not_an_error() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = OnboardingStore::at(directory.path().join(ONBOARDING_STATE_FILE));
        assert_eq!(store.set_aside(at_noon(), "était illisible"), Resolved::Absent);
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 0);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_state_that_cannot_be_moved_is_left_in_place_with_one_warning() -> TestResult {
        let directory = tempfile::tempdir()?;
        let target = directory.path().join("ailleurs.toml");
        std::fs::write(&target, b"schema_version = 1\n")?;
        let path = directory.path().join(ONBOARDING_STATE_FILE);
        std::os::unix::fs::symlink(&target, &path)?;
        let store = OnboardingStore::at(path.clone());

        let Resolved::Stuck { notice } = store.resolve(at_noon()) else {
            return Err("un lien symbolique ne doit pas être déplacé".into());
        };
        assert!(!notice.contains('\n'), "{notice:?}");
        assert!(std::fs::symlink_metadata(&path)?.file_type().is_symlink());
        assert_eq!(std::fs::read(&target)?, b"schema_version = 1\n");
        assert!(flow::resume_state(&store).is_err());
        assert!(flow::restart_state(&store).is_err());
        assert!(std::fs::symlink_metadata(&path)?.file_type().is_symlink());
        Ok(())
    }

    #[test]
    fn a_directory_at_the_state_path_is_left_in_place_with_one_warning() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(ONBOARDING_STATE_FILE);
        std::fs::create_dir(&path)?;
        std::fs::write(path.join("dedans.txt"), b"a garder")?;
        let store = OnboardingStore::at(path.clone());

        let Resolved::Stuck { notice } = store.resolve(at_noon()) else {
            return Err("un dossier ne doit pas être déplacé".into());
        };
        assert!(!notice.contains('\n'), "{notice:?}");
        assert!(notice.contains("nemo onboarding"), "{notice:?}");
        assert!(flow::restart_state(&store).is_err());
        assert!(path.is_dir());
        assert_eq!(std::fs::read(path.join("dedans.txt"))?, b"a garder");
        Ok(())
    }

    #[test]
    fn the_lock_is_exclusive_until_dropped_and_leaves_the_state_alone() -> TestResult {
        let directory = tempfile::tempdir()?;
        let store = OnboardingStore::at(directory.path().join("nemo").join(ONBOARDING_STATE_FILE));
        let first = store.try_lock()?.ok_or("le verrou libre doit être pris")?;
        assert!(store.try_lock()?.is_none());
        drop(first);
        assert!(store.try_lock()?.is_some());
        let lock = directory.path().join("nemo").join(ONBOARDING_LOCK_FILE);
        assert!(lock.is_file());
        assert!(!directory.path().join("nemo").join(ONBOARDING_STATE_FILE).exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&lock)?.permissions().mode() & 0o777, 0o600);
        }
        Ok(())
    }
}
