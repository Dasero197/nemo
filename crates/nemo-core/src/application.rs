use serde::Serialize;

/// Résultat applicatif stable, indépendant du terminal et des adaptateurs graphiques.
#[derive(Debug, Clone, PartialEq, Serialize)]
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
}

/// Suggestion de commande suivante : elle doit être présentée, jamais exécutée automatiquement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommandSuggestion {
    pub command: String,
    pub description: String,
}

/// Demande d'interaction que toute interface peut rendre avec ses propres composants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InteractionRequest {
    pub id: String,
    pub kind: InteractionKind,
    pub prompt: String,
    pub options: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InteractionKind {
    Confirmation,
    Choice,
    Text,
}

/// Actions utilisateur typées retournées par une interface à une opération active.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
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
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OperationEvent {
    pub operation_id: String,
    pub run_id: Option<String>,
    pub kind: OperationEventKind,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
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
