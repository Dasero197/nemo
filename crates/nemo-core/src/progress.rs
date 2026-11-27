//! Événements communs de progression pour les traitements longs.

use crate::InteractionRequest;
use serde::{Deserialize, Serialize};

/// Nature sémantique d'un événement de progression transmis aux adaptateurs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum ExecutionProgressKind {
    /// Activité avec ou sans pourcentage, conservant le comportement historique.
    Activity,
    StepStarted,
    Informational,
    Warning,
    Error,
    IntermediateResult { name: String },
    InteractionRequested(InteractionRequest),
}

impl ExecutionProgressKind {
    /// Retourne une copie sûre pour les sorties d'adaptateur et les flux JSON.
    #[must_use]
    pub fn redacted(&self) -> Self {
        match self {
            Self::IntermediateResult { name } => Self::IntermediateResult {
                name: crate::redact_secrets(name),
            },
            Self::InteractionRequested(request) => {
                Self::InteractionRequested(InteractionRequest {
                    id: request.id.clone(),
                    kind: request.kind.clone(),
                    prompt: crate::redact_secrets(&request.prompt),
                    options: request
                        .options
                        .iter()
                        .map(|option| crate::redact_secrets(option))
                        .collect(),
                })
            }
            other => other.clone(),
        }
    }
}

/// Progression d'une opération locale ou d'un processus externe.
///
/// `percent` reste absent lorsque l'outil ne fournit pas de mesure fiable ;
/// Nemo affiche alors une activité et un temps écoulé, sans inventer un pourcentage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionProgress {
    pub percent: Option<u8>,
    pub message: String,
    pub kind: ExecutionProgressKind,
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
            kind: ExecutionProgressKind::Activity,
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
            kind: ExecutionProgressKind::Activity,
            operation_id: None,
            ai_operation_id: None,
            run_id: None,
        }
    }


    /// Signale le début d'une étape nommée.
    #[must_use]
    pub fn step_started(step: impl Into<String>) -> Self {
        let mut event = Self::activity(step);
        event.kind = ExecutionProgressKind::StepStarted;
        event
    }

    /// Émet une information qui n'est ni une mesure de progression ni un avertissement.
    #[must_use]
    pub fn informational(message: impl Into<String>) -> Self {
        let mut event = Self::activity(message);
        event.kind = ExecutionProgressKind::Informational;
        event
    }

    /// Émet un avertissement structuré.
    #[must_use]
    pub fn warning(message: impl Into<String>) -> Self {
        let mut event = Self::activity(message);
        event.kind = ExecutionProgressKind::Warning;
        event
    }

    /// Émet un diagnostic d'erreur structuré sans décider à lui seul du résultat final.
    #[must_use]
    pub fn error(message: impl Into<String>) -> Self {
        let mut event = Self::activity(message);
        event.kind = ExecutionProgressKind::Error;
        event
    }

    /// Signale la disponibilité d'un artefact intermédiaire.
    #[must_use]
    pub fn intermediate_result(name: impl Into<String>) -> Self {
        let name = name.into();
        let mut event = Self::activity(name.clone());
        event.kind = ExecutionProgressKind::IntermediateResult { name };
        event
    }

    /// Demande une réponse utilisateur typée à l'adaptateur hôte.
    #[must_use]
    pub fn interaction_requested(request: InteractionRequest) -> Self {
        let mut event = Self::activity(request.prompt.clone());
        event.kind = ExecutionProgressKind::InteractionRequested(request);
        event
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
        assert_eq!(event.kind, super::ExecutionProgressKind::Activity);
    }

    #[test]
    fn typed_progress_builders_preserve_semantics() {
        use crate::{InteractionKind, InteractionRequest};
        use super::ExecutionProgressKind;

        assert!(matches!(
            ExecutionProgress::step_started("Préparation").kind,
            ExecutionProgressKind::StepStarted
        ));
        assert!(matches!(
            ExecutionProgress::informational("Information").kind,
            ExecutionProgressKind::Informational
        ));
        assert!(matches!(
            ExecutionProgress::warning("Source indisponible").kind,
            ExecutionProgressKind::Warning
        ));
        assert!(matches!(
            ExecutionProgress::error("Échec local").kind,
            ExecutionProgressKind::Error
        ));
        assert!(matches!(
            ExecutionProgress::intermediate_result("map-1").kind,
            ExecutionProgressKind::IntermediateResult { name } if name == "map-1"
        ));
        let request = InteractionRequest {
            id: "confirm-1".to_owned(),
            kind: InteractionKind::Confirmation,
            prompt: "Confirmer ?".to_owned(),
            options: Vec::new(),
        };
        assert!(matches!(
            ExecutionProgress::interaction_requested(request.clone()).kind,
            ExecutionProgressKind::InteractionRequested(actual) if actual == request
        ));

        let sensitive = ExecutionProgressKind::InteractionRequested(InteractionRequest {
            id: "provider-1".to_owned(),
            kind: InteractionKind::Text,
            prompt: "x-api-key: secret_prompt_token_123456".to_owned(),
            options: vec!["x-api-key: secret_option_123456".to_owned()],
        });
        let redacted = sensitive.redacted();
        assert!(matches!(
            redacted,
            ExecutionProgressKind::InteractionRequested(request)
                if !request.prompt.contains("secret_prompt_token_123456")
                    && request.prompt.contains("sec***456")
                    && request.options.first().is_some_and(|option| {
                        !option.contains("secret_option_123456") && option.contains("sec***456")
                    })
        ));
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
