//! Erreurs typées : leur catégorie décide du nouvel essai et du repli.

use serde::Serialize;
use std::fmt;
use std::time::Duration;

/// Catégorie d'erreur. Elle n'est jamais déduite d'un message localisé.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    /// Cible non prise en charge.
    UnsupportedTarget,
    /// Aucun candidat utilisable.
    NoCandidate,
    /// Prérequis absent et non installable.
    MissingPrerequisite,
    /// Une action humaine est nécessaire.
    ManualActionRequired,
    /// Droits insuffisants ou élévation refusée.
    PermissionDenied,
    /// Annulation demandée.
    Cancelled,
    /// Erreur réseau temporaire (délai, connexion, 429, 5xx).
    TransientNetwork,
    /// Source ou asset indisponible pour cette cible (404, asset absent).
    SourceUnavailable,
    /// Le contenu reçu ne correspond pas à l'empreinte attendue.
    IntegrityMismatch,
    /// Aucune empreinte fiable n'est disponible pour ce contenu.
    IntegrityUnavailable,
    /// Archive qui tente de sortir de sa racine ou contient un lien interdit.
    UnsafeArchive,
    /// Archive illisible ou incohérente.
    InvalidArchive,
    /// Programme externe introuvable.
    ProgramNotFound,
    /// Programme externe terminé en erreur.
    ProcessFailed,
    /// La vérification après installation a échoué.
    VerificationFailed,
    /// Conflit avec une installation existante.
    Conflict,
    /// Cycle dans les prérequis.
    Cycle,
    /// Erreur d'entrée/sortie locale.
    Io,
    /// Catalogue incohérent.
    InvalidCatalog,
}

impl ErrorKind {
    /// Un nouvel essai du même candidat peut réussir.
    #[must_use]
    pub const fn is_retryable(self) -> bool {
        matches!(self, Self::TransientNetwork)
    }

    /// Le candidat suivant peut être essayé. Annulation, refus de droits et
    /// erreurs d'intégrité ou de sécurité arrêtent tout.
    #[must_use]
    pub const fn allows_fallback(self) -> bool {
        matches!(
            self,
            Self::TransientNetwork
                | Self::SourceUnavailable
                | Self::IntegrityUnavailable
                | Self::MissingPrerequisite
                | Self::ProgramNotFound
                | Self::ProcessFailed
                | Self::VerificationFailed
                | Self::NoCandidate
                | Self::ManualActionRequired
        )
    }
}

/// Erreur du gestionnaire de ressources. Le message ne contient jamais de
/// secret : seulement des noms de ressources, de fichiers et d'URL publiques.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepsError {
    pub kind: ErrorKind,
    pub message: String,
    /// Délai indiqué par le serveur avant un nouvel essai.
    pub retry_after: Option<Duration>,
}

impl DepsError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into(), retry_after: None }
    }

    #[must_use]
    pub fn with_retry_after(mut self, delay: Option<Duration>) -> Self {
        self.retry_after = delay;
        self
    }

    pub fn io(context: impl fmt::Display, error: &std::io::Error) -> Self {
        let kind = match error.kind() {
            std::io::ErrorKind::PermissionDenied => ErrorKind::PermissionDenied,
            std::io::ErrorKind::AlreadyExists => ErrorKind::Conflict,
            _ => ErrorKind::Io,
        };
        Self::new(kind, format!("{context} : {error}"))
    }

    /// Erreur d'un renommage de dossier : un refus passager (accès refusé, partage, verrou),
    /// que `nemo_fs::rename_retrying` a déjà rejoué, est expliqué et mène à la relance.
    pub fn rename(context: impl fmt::Display, error: &std::io::Error) -> Self {
        let mut failure = Self::io(&context, error);
        if nemo_fs::is_transient_rename_error(error) {
            failure.message.push_str(
                " ; un antivirus ou un programme encore lancé retient sans doute ce dossier : \
                 attends un instant ou ferme-le, puis relance la même commande",
            );
        }
        failure
    }

    #[must_use]
    pub fn cancelled() -> Self {
        Self::new(ErrorKind::Cancelled, "opération annulée")
    }
}

impl fmt::Display for DepsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for DepsError {}

pub type Result<T, E = DepsError> = std::result::Result<T, E>;

/// Demande d'arrêt coopératif.
pub trait Cancellation {
    fn is_cancelled(&self) -> bool;
}

/// Jeton qui n'est jamais annulé.
#[derive(Debug, Clone, Copy, Default)]
pub struct NeverCancelled;

impl Cancellation for NeverCancelled {
    fn is_cancelled(&self) -> bool {
        false
    }
}

impl<F: Fn() -> bool> Cancellation for F {
    fn is_cancelled(&self) -> bool {
        self()
    }
}

/// Politique de nouvel essai : deux tentatives au total par défaut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    pub attempts: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self { attempts: 2, base_delay: Duration::from_secs(2), max_delay: Duration::from_secs(60) }
    }
}

impl RetryPolicy {
    /// Délai avant la tentative `attempt` (1 pour le premier nouvel essai),
    /// borné par `max_delay` même si le serveur demande davantage.
    #[must_use]
    pub fn delay(self, attempt: u32, requested: Option<Duration>) -> Duration {
        let exponential = self
            .base_delay
            .checked_mul(2_u32.saturating_pow(attempt.saturating_sub(1)))
            .unwrap_or(self.max_delay);
        requested.unwrap_or(exponential).min(self.max_delay)
    }

    /// Exécute `operation` avec nouvel essai sur erreur temporaire.
    pub fn run<T>(
        self,
        cancel: &dyn Cancellation,
        mut on_retry: impl FnMut(u32, &DepsError, Duration),
        mut operation: impl FnMut() -> Result<T>,
    ) -> Result<T> {
        let attempts = self.attempts.max(1);
        let mut attempt = 1;
        loop {
            if cancel.is_cancelled() {
                return Err(DepsError::cancelled());
            }
            match operation() {
                Ok(value) => return Ok(value),
                Err(error) if error.kind.is_retryable() && attempt < attempts => {
                    let delay = self.delay(attempt, error.retry_after);
                    on_retry(attempt, &error, delay);
                    sleep_cancellable(delay, cancel)?;
                    attempt = attempt.saturating_add(1);
                }
                Err(error) => return Err(error),
            }
        }
    }
}

/// Attente découpée pour rester réactive à l'annulation.
pub fn sleep_cancellable(delay: Duration, cancel: &dyn Cancellation) -> Result<()> {
    let step = Duration::from_millis(100);
    let mut remaining = delay;
    while !remaining.is_zero() {
        if cancel.is_cancelled() {
            return Err(DepsError::cancelled());
        }
        let slice = remaining.min(step);
        std::thread::sleep(slice);
        remaining = remaining.saturating_sub(slice);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_transient_rename_refusal_explains_the_antivirus_on_windows_only() {
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let message = DepsError::rename("publication de x", &denied).message;
        assert!(message.starts_with("publication de x : "), "{message}");
        assert_eq!(
            message.contains("antivirus") && message.contains("relance la même commande"),
            cfg!(windows),
            "{message}"
        );
        let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert!(!DepsError::rename("publication de x", &missing).message.contains("antivirus"));
    }

    #[test]
    fn security_and_cancellation_errors_never_fall_back() {
        for kind in [
            ErrorKind::IntegrityMismatch,
            ErrorKind::UnsafeArchive,
            ErrorKind::InvalidArchive,
            ErrorKind::Cancelled,
            ErrorKind::PermissionDenied,
        ] {
            assert!(!kind.allows_fallback(), "{kind:?}");
            assert!(!kind.is_retryable(), "{kind:?}");
        }
        assert!(ErrorKind::TransientNetwork.is_retryable());
        assert!(ErrorKind::TransientNetwork.allows_fallback());
        assert!(ErrorKind::SourceUnavailable.allows_fallback());
        assert!(!ErrorKind::SourceUnavailable.is_retryable());
    }

    #[test]
    fn retry_runs_twice_on_transient_errors_only() {
        let policy = RetryPolicy {
            attempts: 2,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(5),
        };
        let calls = Cell::new(0_u32);
        let result: Result<()> = policy.run(
            &NeverCancelled,
            |_, _, _| {},
            || {
                calls.set(calls.get().saturating_add(1));
                Err(DepsError::new(ErrorKind::TransientNetwork, "délai"))
            },
        );
        assert_eq!(result.map_err(|error| error.kind), Err(ErrorKind::TransientNetwork));
        assert_eq!(calls.get(), 2);

        calls.set(0);
        let result: Result<()> = policy.run(
            &NeverCancelled,
            |_, _, _| {},
            || {
                calls.set(calls.get().saturating_add(1));
                Err(DepsError::new(ErrorKind::IntegrityMismatch, "empreinte"))
            },
        );
        assert_eq!(result.map_err(|error| error.kind), Err(ErrorKind::IntegrityMismatch));
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn server_delay_is_honoured_within_the_cap() {
        let policy = RetryPolicy::default();
        assert_eq!(policy.delay(1, None), Duration::from_secs(2));
        assert_eq!(policy.delay(2, None), Duration::from_secs(4));
        assert_eq!(policy.delay(1, Some(Duration::from_secs(10))), Duration::from_secs(10));
        assert_eq!(policy.delay(1, Some(Duration::from_secs(3600))), Duration::from_secs(60));
    }

    #[test]
    fn cancellation_stops_before_the_first_attempt() {
        let cancelled = || true;
        let result: Result<()> = RetryPolicy::default().run(&cancelled, |_, _, _| {}, || Ok(()));
        assert_eq!(result.map_err(|error| error.kind), Err(ErrorKind::Cancelled));
    }
}
