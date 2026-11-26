use serde::{Deserialize, Serialize};

/// Résultat applicatif stable, indépendant du terminal et des adaptateurs graphiques.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApplicationResult<T>
where
    T: Serialize,
{
    pub data: T,
    pub warnings: Vec<String>,
    pub suggestions: Vec<CommandSuggestion>,
    pub partial_errors: Vec<String>,
}

impl<T> ApplicationResult<T>
where
    T: Serialize,
{
    #[must_use]
    pub fn ok(data: T) -> Self {
        Self {
            data,
            warnings: Vec::new(),
            suggestions: Vec::new(),
            partial_errors: Vec::new(),
        }
    }

    pub fn with_warning(mut self, warning: impl Into<String>) -> Self {
        self.warnings.push(warning.into());
        self
    }

    pub fn with_suggestion(mut self, suggestion: CommandSuggestion) -> Self {
        self.suggestions.push(suggestion);
        self
    }

    /// Ajoute une erreur non bloquante sans transformer le résultat en échec total.
    pub fn with_partial_error(mut self, error: impl Into<String>) -> Self {
        self.partial_errors.push(error.into());
        self
    }

    /// Indique qu'au moins une partie du traitement n'a pas pu être terminée.
    #[must_use]
    pub fn is_partial(&self) -> bool {
        !self.partial_errors.is_empty()
    }
}

/// Échec applicatif normalisé pour les adaptateurs qui ne consomment pas `AppError`.
///
/// `message` est volontairement générique : les détails internes peuvent contenir des
/// chemins locaux ou des informations de configuration et restent dans l'erreur native.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{message}")]
#[serde(deny_unknown_fields)]
pub struct ApplicationFailure {
    pub code: String,
    pub message: String,
    /// `None` signifie que la possibilité d'une reprise n'a pas été déterminée.
    pub retryable: Option<bool>,
}

impl ApplicationFailure {
    #[must_use]
    pub fn new(
        code: impl Into<String>,
        message: impl Into<String>,
        retryable: Option<bool>,
    ) -> Self {
        Self { code: code.into(), message: message.into(), retryable }
    }
}

/// Suggestion de commande suivante : elle doit être présentée, jamais exécutée automatiquement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandSuggestion {
    pub command: String,
    pub description: String,
}

/// Demande d'interaction que toute interface peut rendre avec ses propres composants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InteractionRequest {
    pub id: String,
    pub kind: InteractionKind,
    pub prompt: String,
    pub options: Vec<String>,
}

impl InteractionRequest {
    /// Vérifie qu'une réponse correspond à cette demande et à ses choix autorisés.
    #[must_use]
    pub fn accepts_action(&self, action: &OperationAction) -> bool {
        match (&self.kind, action) {
            (InteractionKind::Confirmation, OperationAction::Confirm { request_id, .. }) => {
                request_id == &self.id
            }
            (InteractionKind::Choice, OperationAction::Choose { request_id, selected }) => {
                request_id == &self.id && self.options.iter().any(|option| option == selected)
            }
            (InteractionKind::Text, OperationAction::Text { request_id, .. }) => {
                request_id == &self.id
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InteractionKind {
    Confirmation,
    Choice,
    Text,
}

/// Actions utilisateur typées retournées par une interface à une opération active.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationAction {
    Confirm { request_id: String, accepted: bool },
    Choose { request_id: String, selected: String },
    Text { request_id: String, value: String },
    Pause,
    Resume,
    Cancel,
}

/// Événement commun pour les opérations longues et les traitements IA.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OperationEvent {
    pub operation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_operation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    pub kind: OperationEventKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OperationEventKind {
    Started,
    StepStarted { step: String },
    Progress { percent: Option<u8>, message: String },
    Informational { message: String },
    Warning { message: String },
    Error { message: String },
    IntermediateResult { name: String },
    InteractionRequested(InteractionRequest),
    Completed,
}

pub type OperationEventCallback<'a> =
    dyn FnMut(OperationEvent) + 'a;


#[cfg(test)]
mod tests {
    use super::{
        ApplicationResult, InteractionKind, InteractionRequest, OperationAction, OperationEvent,
        OperationEventKind,
    };

    #[test]
    fn application_result_tracks_partial_failures() {
        let result = ApplicationResult::ok(7_u8).with_partial_error("source indisponible");
        assert!(result.is_partial());
        assert_eq!(result.partial_errors, vec!["source indisponible"]);
    }

    #[test]
    fn choice_interaction_rejects_unknown_request_ids_and_options() {
        let request = InteractionRequest {
            id: "question-1".to_owned(),
            kind: InteractionKind::Choice,
            prompt: "Choisir une réponse".to_owned(),
            options: vec!["A".to_owned(), "B".to_owned()],
        };

        assert!(request.accepts_action(&OperationAction::Choose {
            request_id: "question-1".to_owned(),
            selected: "B".to_owned(),
        }));
        assert!(!request.accepts_action(&OperationAction::Choose {
            request_id: "question-2".to_owned(),
            selected: "B".to_owned(),
        }));
        assert!(!request.accepts_action(&OperationAction::Choose {
            request_id: "question-1".to_owned(),
            selected: "C".to_owned(),
        }));
    }

    #[test]
    fn typed_actions_round_trip_through_json() -> Result<(), serde_json::Error> {
        let action = OperationAction::Choose {
            request_id: "question-1".to_owned(),
            selected: "A".to_owned(),
        };
        let encoded = serde_json::to_vec(&action)?;
        let decoded: OperationAction = serde_json::from_slice(&encoded)?;
        assert_eq!(decoded, action);
        Ok(())
    }


    #[test]
    fn operation_event_serializes_run_and_ai_correlation_without_null_noise() -> Result<(), serde_json::Error> {
        let event = OperationEvent {
            operation_id: "digest.run:operation-1".to_owned(),
            ai_operation_id: Some("ai-operation-1".to_owned()),
            run_id: Some("processing-run-1".to_owned()),
            kind: OperationEventKind::Completed,
        };
        let encoded = serde_json::to_value(&event)?;
        assert_eq!(encoded["operation_id"], "digest.run:operation-1");
        assert_eq!(encoded["ai_operation_id"], "ai-operation-1");
        assert_eq!(encoded["run_id"], "processing-run-1");
        let decoded: OperationEvent = serde_json::from_value(encoded.clone())?;
        assert_eq!(decoded, event);

        let event_without_correlations = OperationEvent {
            operation_id: "audio.inspect:operation-2".to_owned(),
            ai_operation_id: None,
            run_id: None,
            kind: OperationEventKind::Started,
        };
        let encoded_without_correlations = serde_json::to_value(&event_without_correlations)?;
        assert!(encoded_without_correlations.get("ai_operation_id").is_none());
        assert!(encoded_without_correlations.get("run_id").is_none());
        Ok(())
    }

    #[test]
    fn interaction_rejects_action_with_wrong_kind() {
        let request = InteractionRequest {
            id: "confirm-1".to_owned(),
            kind: InteractionKind::Confirmation,
            prompt: "Confirmer ?".to_owned(),
            options: Vec::new(),
        };

        assert!(!request.accepts_action(&OperationAction::Text {
            request_id: "confirm-1".to_owned(),
            value: "oui".to_owned(),
        }));
    }
}
