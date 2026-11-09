//! Événements communs de progression pour les traitements longs.

/// Progression d'une opération locale ou d'un processus externe.
///
/// `percent` reste absent lorsque l'outil ne fournit pas de mesure fiable ;
/// Nemo affiche alors une activité et un temps écoulé, sans inventer un pourcentage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionProgress {
    pub percent: Option<u8>,
    pub message: String,
}

impl ExecutionProgress {
    /// Crée un événement d'activité sans estimation artificielle d'avancement.
    #[must_use]
    pub fn activity(message: impl Into<String>) -> Self {
        Self { percent: None, message: message.into() }
    }

    /// Crée un événement chiffré, avec un pourcentage borné par le type `u8`.
    #[must_use]
    pub fn percentage(percent: u8, message: impl Into<String>) -> Self {
        Self { percent: Some(percent.min(100)), message: message.into() }
    }
}

/// Callback synchrone, appelé depuis le thread qui orchestre le traitement.
pub type ProgressCallback<'a> = dyn FnMut(ExecutionProgress) + 'a;

#[cfg(test)]
mod tests {
    use super::ExecutionProgress;

    #[test]
    fn activity_does_not_invent_a_percentage() {
        let event = ExecutionProgress::activity("outil actif");
        assert_eq!(event.percent, None);
        assert_eq!(event.message, "outil actif");
    }

    #[test]
    fn percentage_events_are_bounded() {
        assert_eq!(ExecutionProgress::percentage(120, "terminé").percent, Some(100));
        assert_eq!(ExecutionProgress::percentage(55, "en cours").percent, Some(55));
    }
}
