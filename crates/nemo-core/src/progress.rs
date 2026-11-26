//! Événements communs de progression pour les traitements longs.

/// Progression d'une opération locale ou d'un processus externe.
///
/// `percent` reste absent lorsque l'outil ne fournit pas de mesure fiable ;
/// Nemo affiche alors une activité et un temps écoulé, sans inventer un pourcentage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionProgress {
    pub percent: Option<u8>,
    pub message: String,
    /// Identifiant du cas d'utilisation qui transporte cette progression, lorsqu'il est connu.
    pub operation_id: Option<String>,
    /// Identifiant de l'opération IA persistée associée à l'étape, lorsqu'il est connu.
    pub ai_operation_id: Option<String>,
    /// Identifiant du run persistant associé à l'étape, lorsqu'il est connu.
    pub run_id: Option<String>,
}

impl ExecutionProgress {
    /// Crée un événement d'activité sans estimation artificielle d'avancement.
    #[must_use]
    pub fn activity(message: impl Into<String>) -> Self {
        Self {
            percent: None,
            message: message.into(),
            operation_id: None,
            ai_operation_id: None,
            run_id: None,
        }
    }

    /// Crée un événement chiffré, avec un pourcentage borné par le type `u8`.
    #[must_use]
    pub fn percentage(percent: u8, message: impl Into<String>) -> Self {
        Self {
            percent: Some(percent.min(100)),
            message: message.into(),
            operation_id: None,
            ai_operation_id: None,
            run_id: None,
        }
    }

    /// Associe l'événement au cas d'utilisation qui le transporte.
    #[must_use]
    pub fn with_operation_id(mut self, operation_id: impl Into<String>) -> Self {
        self.operation_id = Some(operation_id.into());
        self
    }

    /// Associe l'événement à une opération IA persistée.
    #[must_use]
    pub fn with_ai_operation_id(mut self, ai_operation_id: impl Into<String>) -> Self {
        self.ai_operation_id = Some(ai_operation_id.into());
        self
    }

    /// Associe l'événement à un run persistant démarré pendant le traitement.
    #[must_use]
    pub fn with_run_id(mut self, run_id: impl Into<String>) -> Self {
        self.run_id = Some(run_id.into());
        self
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
        assert_eq!(event.operation_id, None);
        assert_eq!(event.ai_operation_id, None);
        assert_eq!(event.run_id, None);
    }

    #[test]
    fn percentage_events_are_bounded() {
        assert_eq!(ExecutionProgress::percentage(120, "terminé").percent, Some(100));
        assert_eq!(ExecutionProgress::percentage(55, "en cours").percent, Some(55));
    }

    #[test]
    fn correlation_metadata_is_optional_and_builder_based() {
        let event = ExecutionProgress::activity("run démarré")
            .with_operation_id("digest.run:operation")
            .with_ai_operation_id("01a21523-6a0e-7249-85e6-a9c5b181699c")
            .with_run_id("01a21523-6a0e-7249-85e6-a9c5b181699d");
        assert_eq!(event.operation_id.as_deref(), Some("digest.run:operation"));
        assert_eq!(event.ai_operation_id.as_deref(), Some("01a21523-6a0e-7249-85e6-a9c5b181699c"));
        assert_eq!(event.run_id.as_deref(), Some("01a21523-6a0e-7249-85e6-a9c5b181699d"));
    }
}
