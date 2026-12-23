//! Mise à niveau des copies `legacy-threads-N` restées identiques à une version
//! précédente du set intégré `standard` : elles suivent le `standard` courant et
//! gardent leur nombre de threads.
//!
//! Elle n'a lieu qu'à l'ouverture du magasin des profils techniques
//! ([`TranscribeSetStore::open`]) : seules les commandes ASR la déclenchent, et
//! la lecture de `defaults.toml` ne touche jamais aux sets. Elle n'échoue
//! jamais : un set qu'elle ne peut pas traiter est laissé tel quel et signalé
//! dans le rapport, sans bloquer la commande. Elle ne tient aucun marqueur :
//! elle se fonde sur le contenu des fichiers, et la sauvegarde
//! `.pre-standard-update.bak` en garde la trace.

use nemo_fs::ReadablePath;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde::Serialize;

use crate::{
    TranscribeSet, TranscribeSetError, TranscribeSetStore,
    migration::{
        AsrMigrationError, LEGACY_THREADS_SET_PREFIX, atomic_replace, legacy_thread_copy,
        lock_configuration, recover_interrupted_replace, write_backup,
    },
};

/// Versions précédentes du set intégré `standard`, la plus ancienne d'abord.
/// Une copie `legacy-threads-N` identique à l'une d'elles n'a jamais été
/// modifiée par l'utilisateur : elle suit alors le `standard` courant.
pub(crate) const PREVIOUS_STANDARD_TOML: &[&str] =
    &[include_str!("../profiles/history/standard-0.5.toml")];

/// Ce que le `standard` courant change par rapport à sa version précédente,
/// cité dans l'annonce d'une mise à niveau. À réécrire avec chaque nouvelle
/// version de `profiles/standard.toml` : le test
/// `a_standard_set_change_requires_its_history_entry` le rappelle.
const CURRENT_STANDARD_CHANGES: &str = "VAD Silero, replis plus courts";

/// Nom du sous-dossier des sets dans le répertoire de configuration.
pub(crate) const TRANSCRIBE_SETS_DIRECTORY: &str = "transcribe-sets";

/// Bilan de la mise à niveau faite à l'ouverture du magasin.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct LegacySetUpgradeReport {
    pub upgraded: Vec<UpgradedLegacySet>,
    pub skipped: Vec<SkippedLegacySet>,
}

impl LegacySetUpgradeReport {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.upgraded.is_empty() && self.skipped.is_empty()
    }
}

/// Copie alignée sur le `standard` courant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UpgradedLegacySet {
    pub id: String,
    pub threads: usize,
    /// Ancienne version, gardée à côté du set.
    pub backup: PathBuf,
}

impl UpgradedLegacySet {
    /// Annonce destinée à l'utilisateur.
    #[must_use]
    pub fn notice(&self) -> String {
        format!(
            "Profil technique `{}` aligné sur le `standard` actuel ({CURRENT_STANDARD_CHANGES}) ; {} threads conservés. Ancienne version : {}.",
            self.id,
            self.threads,
            self.backup.readable()
        )
    }
}

/// Copie laissée telle quelle parce que la mise à niveau n'a pas pu la traiter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkippedLegacySet {
    /// `None` quand c'est le dossier des sets lui-même qui pose problème.
    pub id: Option<String>,
    pub path: PathBuf,
    pub reason: String,
}

impl SkippedLegacySet {
    /// Annonce destinée à l'utilisateur.
    #[must_use]
    pub fn notice(&self) -> String {
        let subject = match &self.id {
            Some(id) => format!("Profil technique `{id}` laissé tel quel"),
            None => "Profils techniques hérités laissés tels quels".to_owned(),
        };
        format!(
            "{subject} : {}. Corrige ou supprime {} ; le reste de Nemo n'est pas affecté.",
            self.reason,
            self.path.readable()
        )
    }
}

impl TranscribeSetStore {
    /// Magasin des sets du répertoire de configuration `config_directory`,
    /// après mise à niveau des copies `legacy-threads-N` restées identiques à
    /// un ancien `standard`. C'est le seul moyen d'obtenir un magasin : aucun
    /// chemin ASR ne peut oublier la mise à niveau. Elle n'échoue jamais ; son
    /// bilan est rendu avec le magasin et consigné dans le journal.
    #[must_use]
    pub fn open(config_directory: &Path) -> (Self, LegacySetUpgradeReport) {
        let store = Self::new(config_directory.join(TRANSCRIBE_SETS_DIRECTORY));
        let report = upgrade_legacy_sets(config_directory, &store);
        for upgraded in &report.upgraded {
            tracing::warn!(target: "nemo::asr::transcribe_sets", "{}", upgraded.notice());
        }
        for skipped in &report.skipped {
            tracing::warn!(target: "nemo::asr::transcribe_sets", "{}", skipped.notice());
        }
        (store, report)
    }
}

/// Ce que la mise à niveau doit faire d'une copie.
enum Plan {
    /// Rien : copie à jour, modifiée par l'utilisateur ou qui n'est pas un set.
    Keep,
    /// Copie d'un ancien `standard`, ou remplacement interrompu à terminer.
    Upgrade,
    /// Impossible à examiner.
    Skip(String),
}

fn upgrade_legacy_sets(
    config_directory: &Path,
    store: &TranscribeSetStore,
) -> LegacySetUpgradeReport {
    let mut report = LegacySetUpgradeReport::default();
    let root = store.root();
    match fs::symlink_metadata(root) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            // Le magasin refuse ce dossier avec son propre message, à l'usage.
            return report;
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return report,
        Err(error) => {
            report.skipped.push(directory_skip(root, &error.to_string()));
            return report;
        }
    }
    let standards = match Standards::load() {
        Ok(standards) => standards,
        Err(error) => {
            report.skipped.push(directory_skip(root, &error.to_string()));
            return report;
        }
    };
    let ids = match legacy_ids(root) {
        Ok(ids) => ids,
        Err(error) => {
            report.skipped.push(directory_skip(root, &error.to_string()));
            return report;
        }
    };

    // Premier passage sans rien écrire ni verrouiller : la plupart des
    // ouvertures n'ont rien à faire.
    let mut pending = Vec::new();
    for id in ids {
        match plan(store, &id, &standards) {
            Plan::Keep => {}
            Plan::Upgrade => pending.push(id),
            Plan::Skip(reason) => report.skipped.push(SkippedLegacySet {
                path: set_path(root, &id),
                id: Some(id),
                reason,
            }),
        }
    }
    if pending.is_empty() {
        return report;
    }

    let lock = match lock_configuration(config_directory) {
        Ok(lock) => lock,
        Err(error) => {
            report.skipped.extend(pending.into_iter().map(|id| SkippedLegacySet {
                path: set_path(root, &id),
                id: Some(id),
                reason: error.to_string(),
            }));
            return report;
        }
    };
    for id in pending {
        match upgrade_one(store, &id, &standards) {
            Ok(Some(upgraded)) => report.upgraded.push(upgraded),
            Ok(None) => {}
            Err(error) => report.skipped.push(SkippedLegacySet {
                path: set_path(root, &id),
                id: Some(id),
                reason: error.to_string(),
            }),
        }
    }
    if let Err(error) = lock.release() {
        tracing::warn!(target: "nemo::asr::transcribe_sets", %error, "verrou de configuration ASR non relâché");
    }
    report
}

/// `standard` courant et ses versions précédentes.
struct Standards {
    current: TranscribeSet,
    previous: Vec<TranscribeSet>,
}

impl Standards {
    fn load() -> Result<Self, TranscribeSetError> {
        Ok(Self {
            current: TranscribeSet::builtin_standard()?,
            previous: PREVIOUS_STANDARD_TOML
                .iter()
                .map(|source| TranscribeSet::parse(source))
                .collect::<Result<Vec<_>, _>>()?,
        })
    }
}

/// IDs `legacy-threads-N` du dossier, y compris ceux dont seul le fichier
/// `.swap` d'un remplacement interrompu subsiste.
fn legacy_ids(root: &Path) -> io::Result<Vec<String>> {
    let mut ids = Vec::new();
    for entry in fs::read_dir(root)? {
        let name = entry?.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        // Un remplacement interrompu laisse `.<id>.toml.asr-migrate.swap`.
        let file = name
            .strip_prefix('.')
            .and_then(|rest| rest.strip_suffix(".asr-migrate.swap"))
            .unwrap_or(name);
        if let Some(id) = file.strip_suffix(".toml")
            && id.starts_with(LEGACY_THREADS_SET_PREFIX)
            && !ids.iter().any(|known| known == id)
        {
            ids.push(id.to_owned());
        }
    }
    ids.sort();
    Ok(ids)
}

fn plan(store: &TranscribeSetStore, id: &str, standards: &Standards) -> Plan {
    let path = set_path(store.root(), id);
    let swap = swap_path(&path);
    match fs::symlink_metadata(&swap) {
        Ok(_) => return Plan::Upgrade,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Plan::Skip(error.to_string()),
    }
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Plan::Skip("ce n'est pas un fichier régulier".to_owned());
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Plan::Keep,
        Err(error) => return Plan::Skip(error.to_string()),
    }
    match store.load(id) {
        Ok(existing) => {
            if upgraded_copy(&existing, standards).is_some() {
                Plan::Upgrade
            } else {
                Plan::Keep
            }
        }
        // Illisible par le système : impossible de savoir si c'est une copie.
        Err(error @ TranscribeSetError::Io { .. }) => Plan::Skip(error.to_string()),
        // Un TOML invalide n'a jamais été écrit par Nemo : la copie a été
        // modifiée, elle n'est pas concernée. Le magasin le signalera à l'usage.
        Err(_) => Plan::Keep,
    }
}

/// Copie alignée sur le `standard` courant quand `existing` est une copie
/// intacte d'un ancien `standard` qui en diffère.
fn upgraded_copy(existing: &TranscribeSet, standards: &Standards) -> Option<TranscribeSet> {
    let threads = existing.common.execution.threads;
    if !standards.previous.iter().any(|base| legacy_thread_copy(base, threads) == *existing) {
        return None;
    }
    let next = legacy_thread_copy(&standards.current, threads);
    (next != *existing).then_some(next)
}

/// Même décision que [`plan`], prise à nouveau sous le verrou, puis appliquée.
fn upgrade_one(
    store: &TranscribeSetStore,
    id: &str,
    standards: &Standards,
) -> Result<Option<UpgradedLegacySet>, AsrMigrationError> {
    let path = set_path(store.root(), id);
    recover_interrupted_replace(&path)?;
    let existing = match store.load(id) {
        Ok(existing) => existing,
        Err(error @ TranscribeSetError::Io { .. }) => return Err(error.into()),
        Err(_) => return Ok(None),
    };
    let Some(next) = upgraded_copy(&existing, standards) else {
        return Ok(None);
    };
    next.validate()?;
    let original =
        fs::read(&path).map_err(|source| AsrMigrationError::Io { path: path.clone(), source })?;
    let backup = write_backup(&path, &original, "pre-standard-update")?;
    atomic_replace(&path, next.to_toml()?.as_bytes())?;
    Ok(Some(UpgradedLegacySet {
        id: id.to_owned(),
        threads: next.common.execution.threads,
        backup,
    }))
}

fn set_path(root: &Path, id: &str) -> PathBuf {
    root.join(format!("{id}.toml"))
}

fn swap_path(path: &Path) -> PathBuf {
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    path.with_file_name(format!(".{name}.asr-migrate.swap"))
}

fn directory_skip(root: &Path, reason: &str) -> SkippedLegacySet {
    SkippedLegacySet { id: None, path: root.to_path_buf(), reason: reason.to_owned() }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::{fs, path::Path};

    use nemo_core::AsrEngineId;
    use tempfile::tempdir;

    use super::{LegacySetUpgradeReport, PREVIOUS_STANDARD_TOML};
    use crate::{TranscribeSet, TranscribeSetStore, migration::legacy_thread_copy};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Copie `legacy-threads-N` telle qu'une migration 0.5.x l'a écrite.
    pub(crate) fn write_untouched_legacy_copy(
        directory: &Path,
        threads: usize,
    ) -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
        let base = TranscribeSet::parse(PREVIOUS_STANDARD_TOML[0])?;
        let copy = legacy_thread_copy(&base, threads);
        let sets = directory.join("transcribe-sets");
        fs::create_dir_all(&sets)?;
        let path = sets.join(format!("legacy-threads-{threads}.toml"));
        fs::write(&path, copy.to_toml()?)?;
        Ok(path)
    }

    /// SHA-256 du set `standard` livré, sous sa forme TOML canonique : les
    /// commentaires de `profiles/standard.toml` n'y entrent pas.
    const STANDARD_SET_SHA256: &str =
        "29e5858056c013cc7f8d84c3685221bf7205cb3a1cc3835a10bfebcc945c3f69";

    /// Un changement du `standard` sans entrée d'historique laisserait les
    /// copies `legacy-threads-N` de la version précédente figées pour toujours.
    #[test]
    fn a_standard_set_change_requires_its_history_entry() -> TestResult {
        use sha2::{Digest, Sha256};
        let canonical = TranscribeSet::builtin_standard()?.to_toml()?;
        let current = hex::encode(Sha256::digest(canonical.as_bytes()));
        assert_eq!(
            current, STANDARD_SET_SHA256,
            "les réglages du set `standard` ont changé. Si la version remplacée a été publiée, \
             copie-la dans profiles/history/standard-<version>.toml et ajoute-la à la fin de \
             PREVIOUS_STANDARD_TOML ; réécris CURRENT_STANDARD_CHANGES ; puis remplace \
             STANDARD_SET_SHA256 par {current}. Si seule la sérialisation a changé, sans aucun \
             réglage modifié, remplace seulement STANDARD_SET_SHA256."
        );
        Ok(())
    }

    /// Chaque version précédente se lit encore et diffère de la suivante : la
    /// plus récente diffère du `standard` courant, sinon l'annonce mentirait.
    #[test]
    fn every_previous_standard_parses_and_differs_from_the_next() -> TestResult {
        let mut versions = PREVIOUS_STANDARD_TOML
            .iter()
            .map(|source| TranscribeSet::parse(source))
            .collect::<Result<Vec<_>, _>>()?;
        versions.push(TranscribeSet::builtin_standard()?);
        assert!(versions.len() >= 2);
        for pair in versions.windows(2) {
            assert_ne!(pair[0], pair[1], "deux versions successives de `standard` identiques");
        }
        Ok(())
    }

    fn upgraded_ids(report: &LegacySetUpgradeReport) -> Vec<&str> {
        report.upgraded.iter().map(|set| set.id.as_str()).collect()
    }

    fn skipped_ids(report: &LegacySetUpgradeReport) -> Vec<Option<&str>> {
        report.skipped.iter().map(|set| set.id.as_deref()).collect()
    }

    #[test]
    fn an_untouched_legacy_copy_follows_the_current_standard_and_keeps_its_threads() -> TestResult {
        let directory = tempdir()?;
        let legacy_path = write_untouched_legacy_copy(directory.path(), 8)?;
        let original = fs::read(&legacy_path)?;

        let (store, report) = TranscribeSetStore::open(directory.path());
        assert_eq!(upgraded_ids(&report), ["legacy-threads-8"]);
        assert!(report.skipped.is_empty());
        let backup = legacy_path.with_file_name("legacy-threads-8.toml.pre-standard-update.bak");
        assert_eq!(report.upgraded[0].backup, backup);
        assert_eq!(report.upgraded[0].threads, 8);
        let notice = report.upgraded[0].notice();
        assert!(notice.contains("`legacy-threads-8` aligné sur le `standard` actuel"), "{notice}");
        assert!(notice.contains("8 threads conservés"), "{notice}");
        assert!(notice.contains(&backup.display().to_string()), "{notice}");

        let upgraded = store.load("legacy-threads-8")?;
        let expected = legacy_thread_copy(&TranscribeSet::builtin_standard()?, 8);
        assert_eq!(upgraded, expected);
        assert!(upgraded.engine_options(AsrEngineId::FasterWhisper)?["vad_filter"] == true);
        // L'ancienne copie reste disponible, hors de la liste des sets.
        assert_eq!(fs::read(&backup)?, original);
        assert_eq!(store.list()?.len(), 2);

        // Deuxième ouverture : rien à faire, rien à annoncer.
        let (store, again) = TranscribeSetStore::open(directory.path());
        assert!(again.is_empty(), "{again:?}");
        assert_eq!(store.load("legacy-threads-8")?, expected);
        Ok(())
    }

    #[test]
    fn a_legacy_copy_edited_by_the_user_is_never_upgraded() -> TestResult {
        let directory = tempdir()?;
        let legacy_path = write_untouched_legacy_copy(directory.path(), 8)?;
        let edited = fs::read_to_string(&legacy_path)?.replace("beam_size = 5", "beam_size = 3");
        fs::write(&legacy_path, &edited)?;
        // Un TOML cassé n'a pas été écrit par Nemo : il n'est pas concerné non plus.
        let broken = legacy_path.with_file_name("legacy-threads-2.toml");
        fs::write(&broken, "id = ")?;

        let (_store, report) = TranscribeSetStore::open(directory.path());
        assert!(report.is_empty(), "{report:?}");
        assert_eq!(fs::read_to_string(&legacy_path)?, edited);
        assert_eq!(fs::read_to_string(&broken)?, "id = ");
        assert!(
            !legacy_path.with_file_name("legacy-threads-8.toml.pre-standard-update.bak").exists()
        );
        Ok(())
    }

    #[test]
    fn no_set_directory_means_nothing_to_report() -> TestResult {
        let directory = tempdir()?;
        let (_store, report) = TranscribeSetStore::open(&directory.path().join("absent"));
        assert!(report.is_empty());
        let (_store, report) = TranscribeSetStore::open(directory.path());
        assert!(report.is_empty());
        Ok(())
    }

    /// Un set qu'elle ne peut pas traiter est signalé et laissé tel quel ; les
    /// autres sont quand même mis à niveau.
    #[test]
    fn an_odd_set_is_reported_and_the_others_still_upgrade() -> TestResult {
        let directory = tempdir()?;
        let sets = directory.path().join("transcribe-sets");
        write_untouched_legacy_copy(directory.path(), 8)?;
        // Set qui est un dossier.
        fs::create_dir_all(sets.join("legacy-threads-2.toml"))?;
        // Fichier d'échange d'un remplacement interrompu qui est un dossier.
        let swapped = write_untouched_legacy_copy(directory.path(), 3)?;
        let swapped_original = fs::read(&swapped)?;
        fs::create_dir(sets.join(".legacy-threads-3.toml.asr-migrate.swap"))?;
        // Dossier à l'emplacement de la sauvegarde.
        let blocked = write_untouched_legacy_copy(directory.path(), 6)?;
        let blocked_original = fs::read(&blocked)?;
        fs::create_dir(sets.join("legacy-threads-6.toml.pre-standard-update.bak"))?;

        let (store, report) = TranscribeSetStore::open(directory.path());
        assert_eq!(upgraded_ids(&report), ["legacy-threads-8"]);
        assert_eq!(
            skipped_ids(&report),
            [Some("legacy-threads-2"), Some("legacy-threads-3"), Some("legacy-threads-6")]
        );
        for skipped in &report.skipped {
            let notice = skipped.notice();
            assert!(notice.contains("laissé tel quel"), "{notice}");
            assert!(notice.contains("le reste de Nemo n'est pas affecté"), "{notice}");
            assert!(notice.contains(&skipped.path.display().to_string()), "{notice}");
        }
        assert_eq!(fs::read(&swapped)?, swapped_original);
        assert_eq!(fs::read(&blocked)?, blocked_original);
        assert_eq!(store.load("legacy-threads-8")?.common.execution.threads, 8);

        // Le signalement revient tant que rien n'est corrigé, sans rien écrire.
        let (_store, again) = TranscribeSetStore::open(directory.path());
        assert!(again.upgraded.is_empty());
        assert_eq!(again.skipped.len(), 3);
        Ok(())
    }

    /// Un dossier en lecture seule laisse le set tel quel et la commande continue.
    #[cfg(unix)]
    #[test]
    fn a_read_only_set_directory_is_reported_not_fatal() -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempdir()?;
        let legacy_path = write_untouched_legacy_copy(directory.path(), 8)?;
        let original = fs::read(&legacy_path)?;
        let sets = directory.path().join("transcribe-sets");
        fs::set_permissions(&sets, fs::Permissions::from_mode(0o500))?;
        let writable = fs::write(sets.join("sonde"), b"x").is_ok();

        let (store, report) = TranscribeSetStore::open(directory.path());
        fs::set_permissions(&sets, fs::Permissions::from_mode(0o700))?;
        // Sous root, le dossier reste inscriptible : la mise à niveau passe alors.
        if writable {
            assert_eq!(upgraded_ids(&report), ["legacy-threads-8"]);
            return Ok(());
        }
        assert!(report.upgraded.is_empty());
        assert_eq!(skipped_ids(&report), [Some("legacy-threads-8")]);
        assert_eq!(fs::read(&legacy_path)?, original);
        // Le set reste utilisable tel quel.
        assert_eq!(store.load("legacy-threads-8")?.common.execution.threads, 8);
        Ok(())
    }
}
