//! Repère de dernier balayage complet : un parcours entier d'un gros dossier n'a pas
//! à se refaire à chaque commande.
//!
//! Le repère est un petit fichier privé dont la date de modification dit quand le
//! dernier balayage complet a eu lieu. Un repère absent, illisible ou daté du futur
//! (copié d'une autre machine, horloge reculée) compte pour échu : en cas de doute,
//! on balaie.

use std::{
    io,
    path::PathBuf,
    time::{Duration, SystemTime},
};

use crate::{Mode, create_dir_all_private, write_atomic};

/// Intervalle entre deux balayages complets quand aucune commande n'a besoin d'un
/// dossier propre : un reste mort vit au plus ce temps de plus, `nemo doctor` le
/// compte toujours, et la sauvegarde balaie d'abord.
pub const SWEEP_INTERVAL: Duration = Duration::from_secs(600);

/// Repère de dernier balayage complet d'un dossier.
#[derive(Debug, Clone)]
pub struct SweepStamp {
    path: PathBuf,
}

impl SweepStamp {
    /// Repère rangé dans le fichier `path` (créé au premier [`SweepStamp::record`]).
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Vrai si le dernier balayage complet remonte à `interval` ou plus, ou s'il est
    /// inconnu ou daté du futur.
    #[must_use]
    pub fn is_due(&self, interval: Duration) -> bool {
        self.is_due_at(SystemTime::now(), interval)
    }

    fn is_due_at(&self, now: SystemTime, interval: Duration) -> bool {
        let modified = std::fs::symlink_metadata(&self.path)
            .ok()
            .filter(std::fs::Metadata::is_file)
            .and_then(|metadata| metadata.modified().ok());
        match modified.map(|time| now.duration_since(time)) {
            Some(Ok(age)) => age >= interval,
            Some(Err(_)) | None => true,
        }
    }

    /// Note qu'un balayage complet vient d'avoir lieu. Meilleur effort : si le repère
    /// ne peut s'écrire (disque en lecture seule), le prochain balayage a simplement
    /// lieu plus tôt.
    ///
    /// # Errors
    /// L'erreur du système, que l'appelant peut ignorer.
    pub fn record(&self) -> io::Result<()> {
        if let Some(parent) = self.path.parent() {
            create_dir_all_private(parent)?;
        }
        write_atomic(&self.path, b"", Mode::Private)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_stamp_is_due_when_missing_old_or_dated_in_the_future() -> TestResult {
        let directory = tempfile::tempdir()?;
        let stamp = SweepStamp::new(directory.path().join("work").join("sweep-stamp"));
        assert!(stamp.is_due(SWEEP_INTERVAL), "pas de repère : échu");
        stamp.record()?;
        assert!(!stamp.is_due(SWEEP_INTERVAL), "repère frais : pas échu");
        let now = SystemTime::now();
        assert!(stamp.is_due_at(now + 2 * SWEEP_INTERVAL, SWEEP_INTERVAL));
        assert!(stamp.is_due_at(now - 2 * SWEEP_INTERVAL, SWEEP_INTERVAL), "repère du futur");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn the_stamp_is_private() -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("work").join("sweep-stamp");
        SweepStamp::new(&path).record()?;
        assert_eq!(std::fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        assert_eq!(
            std::fs::metadata(path.parent().ok_or("parent")?)?.permissions().mode() & 0o777,
            0o700
        );
        Ok(())
    }
}
