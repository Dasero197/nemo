//! Moteur de revue humaine itérative, indépendant du type de contenu revu.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{DomainError, ReviewIterationId};

const MAX_REVIEW_ITEMS: usize = 500;
const MAX_REVIEW_OPTIONS: usize = 8;
const MAX_REVIEW_TEXT: usize = 4_000;

/// État persistant d'une itération de revue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewIterationState {
    InProgress,
    Suspended,
    AwaitingConfirmation,
    Completed,
    Cancelled,
}

impl ReviewIterationState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InProgress => "in_progress",
            Self::Suspended => "suspended",
            Self::AwaitingConfirmation => "awaiting_confirmation",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }

    #[must_use]
    pub const fn is_open(self) -> bool {
        matches!(self, Self::InProgress | Self::Suspended | Self::AwaitingConfirmation)
    }
}

impl std::fmt::Display for ReviewIterationState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl std::str::FromStr for ReviewIterationState {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "in_progress" => Ok(Self::InProgress),
            "suspended" => Ok(Self::Suspended),
            "awaiting_confirmation" => Ok(Self::AwaitingConfirmation),
            "completed" => Ok(Self::Completed),
            "cancelled" => Ok(Self::Cancelled),
            _ => Err(DomainError::invalid_field("review_iteration.state", value)),
        }
    }
}

/// Option affichée à l'utilisateur pour un élément donné.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewOption {
    /// Clé stable utilisée par le CLI et les intégrations (`accept`, `reject`, `defer`, etc.).
    pub key: String,
    pub label: String,
    pub description: Option<String>,
    pub recommended: bool,
}

impl ReviewOption {
    pub fn new(
        key: impl Into<String>,
        label: impl Into<String>,
        description: Option<String>,
        recommended: bool,
    ) -> Result<Self, DomainError> {
        let key = review_non_empty("review_option.key", key.into(), 64)?;
        if !key.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        }) {
            return Err(DomainError::invalid_field(
                "review_option.key",
                "utilisez des caractères ASCII minuscules, chiffres, _ ou -",
            ));
        }
        let label = review_non_empty("review_option.label", label.into(), 120)?;
        let description = description
            .map(|value| review_non_empty("review_option.description", value, 500))
            .transpose()?;
        Ok(Self { key, label, description, recommended })
    }
}

/// Élément présenté dans une itération. `details` est un instantané explicatif et non une source de vérité.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewIterationItem {
    /// Identifiant stable de l'élément métier, généralement un UUID complet.
    pub item_ref: String,
    pub item_type: String,
    pub title: String,
    pub summary: String,
    pub details: Value,
    pub options: Vec<ReviewOption>,
    /// Dernier choix conservé ; il reste visible lors d'une reprise ou d'une révision.
    pub selected_option: Option<String>,
    /// Données complémentaires d'une correction humaine (jamais interprétées comme commande SQL).
    pub selection_payload: Option<Value>,
}

impl ReviewIterationItem {
    pub fn new(
        item_ref: impl Into<String>,
        item_type: impl Into<String>,
        title: impl Into<String>,
        summary: impl Into<String>,
        details: Value,
        options: Vec<ReviewOption>,
    ) -> Result<Self, DomainError> {
        let item_ref = review_non_empty("review_item.item_ref", item_ref.into(), 128)?;
        let item_type = review_non_empty("review_item.item_type", item_type.into(), 64)?;
        let title = review_non_empty("review_item.title", title.into(), 240)?;
        let summary = review_non_empty("review_item.summary", summary.into(), MAX_REVIEW_TEXT)?;
        if options.len() < 2 || options.len() > MAX_REVIEW_OPTIONS {
            return Err(DomainError::invalid_field(
                "review_item.options",
                "deux à huit options sont requises",
            ));
        }
        let mut keys = std::collections::HashSet::with_capacity(options.len());
        if options.iter().any(|option| !keys.insert(option.key.to_ascii_lowercase())) {
            return Err(DomainError::invalid_field(
                "review_item.options",
                "les clés d'options doivent être uniques",
            ));
        }
        Ok(Self {
            item_ref,
            item_type,
            title,
            summary,
            details,
            options,
            selected_option: None,
            selection_payload: None,
        })
    }

    #[must_use]
    pub fn is_decided(&self) -> bool {
        self.selected_option.is_some()
    }
}

/// Itération générique de revue. Les adaptateurs métier fournissent les éléments et appliquent
/// les décisions après confirmation explicite du récapitulatif.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewIteration {
    pub id: ReviewIterationId,
    /// Identifiant stable de l'adaptateur (`topic_suggestions`, `digest_items`, `question_drafts`, ...).
    pub kind: String,
    pub scope_type: String,
    pub scope_ref: String,
    pub title: String,
    pub state: ReviewIterationState,
    /// Index zéro-based de l'élément courant.
    pub cursor: usize,
    /// Vrai lorsque l'utilisateur a demandé de revoir les choix déjà affichés au récapitulatif.
    pub revision_mode: bool,
    pub items: Vec<ReviewIterationItem>,
    /// Révision optimiste de persistance SQLite.
    pub revision: u64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

impl ReviewIteration {
    pub fn new(
        kind: impl Into<String>,
        scope_type: impl Into<String>,
        scope_ref: impl Into<String>,
        title: impl Into<String>,
        items: Vec<ReviewIterationItem>,
    ) -> Result<Self, DomainError> {
        let kind = review_non_empty("review_iteration.kind", kind.into(), 64)?;
        let scope_type = review_non_empty("review_iteration.scope_type", scope_type.into(), 64)?;
        let scope_ref = review_non_empty("review_iteration.scope_ref", scope_ref.into(), 128)?;
        let title = review_non_empty("review_iteration.title", title.into(), 240)?;
        if items.is_empty() || items.len() > MAX_REVIEW_ITEMS {
            return Err(DomainError::invalid_field(
                "review_iteration.items",
                "une à cinq cents propositions sont requises",
            ));
        }
        let mut refs = std::collections::HashSet::with_capacity(items.len());
        if items.iter().any(|item| !refs.insert(item.item_ref.clone())) {
            return Err(DomainError::invalid_field(
                "review_iteration.items",
                "un élément est présent plusieurs fois",
            ));
        }
        let now = Utc::now();
        Ok(Self {
            id: ReviewIterationId::new(),
            kind,
            scope_type,
            scope_ref,
            title,
            state: ReviewIterationState::InProgress,
            cursor: 0,
            revision_mode: false,
            items,
            revision: 0,
            created_at: now,
            updated_at: now,
            completed_at: None,
        })
    }

    #[must_use]
    pub fn current_item(&self) -> Option<&ReviewIterationItem> {
        self.items.get(self.cursor)
    }

    #[must_use]
    pub fn decided_count(&self) -> usize {
        self.items.iter().filter(|item| item.is_decided()).count()
    }

    #[must_use]
    pub fn pending_count(&self) -> usize {
        self.items.len().saturating_sub(self.decided_count())
    }

    /// Enregistre ou remplace un choix sans appliquer encore la modification métier.
    pub fn choose(
        &mut self,
        item_ref: &str,
        option_key: &str,
        payload: Option<Value>,
    ) -> Result<(), DomainError> {
        self.ensure_in_progress()?;
        let item_index =
            self.items.iter().position(|item| item.item_ref == item_ref).ok_or_else(|| {
                DomainError::invalid_field("review_item.item_ref", "élément absent de l'itération")
            })?;
        let item = &mut self.items[item_index];
        if !item.options.iter().any(|option| option.key == option_key) {
            return Err(DomainError::invalid_field(
                "review_item.choice",
                "option non proposée pour cet élément",
            ));
        }
        if let Some(value) = payload.as_ref() {
            if !value.is_object() {
                return Err(DomainError::invalid_field(
                    "review_item.selection_payload",
                    "la réponse doit être un objet JSON",
                ));
            }
            let payload_size = serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len());
            if payload_size > 32 * 1024 {
                return Err(DomainError::invalid_field(
                    "review_item.selection_payload",
                    "la réponse dépasse 32 Kio",
                ));
            }
        }
        match option_key {
            "respond" => {
                let response = payload
                    .as_ref()
                    .and_then(Value::as_object)
                    .and_then(|value| value.get("text"))
                    .and_then(Value::as_str)
                    .map(str::trim);
                if response.is_none_or(str::is_empty) {
                    return Err(DomainError::invalid_field(
                        "review_item.selection_payload",
                        "une réponse textuelle non vide est requise pour `respond`",
                    ));
                }
            }
            "correct"
                if payload
                    .as_ref()
                    .and_then(Value::as_object)
                    .is_none_or(|value| value.is_empty()) =>
            {
                return Err(DomainError::invalid_field(
                    "review_item.selection_payload",
                    "une correction structurée est requise pour `correct`",
                ));
            }
            _ => {}
        }
        item.selected_option = Some(option_key.to_owned());
        item.selection_payload = payload;
        if self.revision_mode {
            self.cursor = item_index + 1;
            if self.cursor >= self.items.len() {
                self.cursor = self.items.len();
                self.state = ReviewIterationState::AwaitingConfirmation;
                self.revision_mode = false;
            }
        } else {
            self.cursor = self
                .items
                .iter()
                .position(|candidate| !candidate.is_decided())
                .unwrap_or(self.items.len());
            if self.pending_count() == 0 {
                self.state = ReviewIterationState::AwaitingConfirmation;
            }
        }
        self.updated_at = Utc::now();
        Ok(())
    }

    /// Réouvre la revue en conservant tous les derniers choix pour correction ciblée.
    pub fn reopen_for_revision(&mut self, cursor: Option<usize>) -> Result<(), DomainError> {
        if self.state != ReviewIterationState::AwaitingConfirmation {
            return Err(DomainError::InvalidTransition {
                entity: "review_iteration",
                from: self.state.to_string(),
                to: ReviewIterationState::InProgress.to_string(),
            });
        }
        let next_cursor = cursor.unwrap_or(0);
        if next_cursor >= self.items.len() {
            return Err(DomainError::invalid_field(
                "review_iteration.cursor",
                "position hors limites",
            ));
        }
        self.cursor = next_cursor;
        self.revision_mode = true;
        self.state = ReviewIterationState::InProgress;
        self.updated_at = Utc::now();
        Ok(())
    }

    /// Conserve le dernier choix de l'élément courant et avance sans le réinitialiser.
    pub fn keep_and_advance(&mut self, item_ref: &str) -> Result<(), DomainError> {
        self.ensure_in_progress()?;
        let item_index =
            self.items.iter().position(|item| item.item_ref == item_ref).ok_or_else(|| {
                DomainError::invalid_field("review_item.item_ref", "élément absent de l'itération")
            })?;
        if !self.items[item_index].is_decided() {
            return Err(DomainError::invalid_field(
                "review_item.choice",
                "aucun choix précédent à conserver",
            ));
        }
        if self.revision_mode {
            self.cursor = item_index + 1;
            if self.cursor >= self.items.len() {
                self.cursor = self.items.len();
                self.state = ReviewIterationState::AwaitingConfirmation;
                self.revision_mode = false;
            }
        } else {
            self.cursor =
                self.items.iter().position(|item| !item.is_decided()).unwrap_or(self.items.len());
            if self.pending_count() == 0 {
                self.state = ReviewIterationState::AwaitingConfirmation;
            }
        }
        self.updated_at = Utc::now();
        Ok(())
    }

    /// Impose un choix uniforme à tous les éléments qui proposent cette option.
    pub fn choose_all(&mut self, option_key: &str) -> Result<(), DomainError> {
        self.ensure_in_progress()?;
        if matches!(option_key, "respond" | "correct") {
            return Err(DomainError::invalid_field(
                "review_iteration.choice",
                "une réponse ou une correction exige une saisie individuelle",
            ));
        }
        for item in &self.items {
            if !item.options.iter().any(|option| option.key == option_key) {
                return Err(DomainError::invalid_field(
                    "review_iteration.choice",
                    format!("l'option `{option_key}` n'est pas disponible pour `{}`", item.title),
                ));
            }
        }
        for item in &mut self.items {
            item.selected_option = Some(option_key.to_owned());
            item.selection_payload = None;
        }
        self.cursor = self.items.len();
        self.revision_mode = false;
        self.state = ReviewIterationState::AwaitingConfirmation;
        self.updated_at = Utc::now();
        Ok(())
    }

    /// Suspend sans perdre la position ni les derniers choix.
    pub fn suspend(&mut self) -> Result<(), DomainError> {
        if !matches!(
            self.state,
            ReviewIterationState::InProgress | ReviewIterationState::AwaitingConfirmation
        ) {
            return Err(DomainError::InvalidTransition {
                entity: "review_iteration",
                from: self.state.to_string(),
                to: ReviewIterationState::Suspended.to_string(),
            });
        }
        self.state = ReviewIterationState::Suspended;
        self.updated_at = Utc::now();
        Ok(())
    }

    /// Reprend à la position mémorisée ou retourne au récapitulatif si tout est déjà choisi.
    pub fn resume(&mut self) -> Result<(), DomainError> {
        if self.state != ReviewIterationState::Suspended {
            return Err(DomainError::InvalidTransition {
                entity: "review_iteration",
                from: self.state.to_string(),
                to: ReviewIterationState::InProgress.to_string(),
            });
        }
        self.state = if self.pending_count() == 0 && !self.revision_mode {
            ReviewIterationState::AwaitingConfirmation
        } else {
            ReviewIterationState::InProgress
        };
        if self.state == ReviewIterationState::InProgress && self.cursor >= self.items.len() {
            self.cursor = if self.revision_mode {
                0
            } else {
                self.items.iter().position(|item| !item.is_decided()).unwrap_or(0)
            };
        }
        self.updated_at = Utc::now();
        Ok(())
    }

    pub fn cancel(&mut self) -> Result<(), DomainError> {
        if !self.state.is_open() {
            return Err(DomainError::InvalidTransition {
                entity: "review_iteration",
                from: self.state.to_string(),
                to: ReviewIterationState::Cancelled.to_string(),
            });
        }
        self.state = ReviewIterationState::Cancelled;
        self.updated_at = Utc::now();
        Ok(())
    }

    /// Marque l'itération terminée après succès de l'adaptateur métier.
    pub fn complete(&mut self) -> Result<(), DomainError> {
        if self.state != ReviewIterationState::AwaitingConfirmation || self.pending_count() != 0 {
            return Err(DomainError::InvalidTransition {
                entity: "review_iteration",
                from: self.state.to_string(),
                to: ReviewIterationState::Completed.to_string(),
            });
        }
        let now = Utc::now();
        self.state = ReviewIterationState::Completed;
        self.revision_mode = false;
        self.completed_at = Some(now);
        self.updated_at = now;
        Ok(())
    }

    fn ensure_in_progress(&self) -> Result<(), DomainError> {
        if self.state != ReviewIterationState::InProgress {
            return Err(DomainError::InvalidTransition {
                entity: "review_iteration",
                from: self.state.to_string(),
                to: ReviewIterationState::InProgress.to_string(),
            });
        }
        Ok(())
    }
}

fn review_non_empty(
    field: &'static str,
    value: String,
    maximum: usize,
) -> Result<String, DomainError> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().count() > maximum {
        return Err(DomainError::invalid_field(
            field,
            format!("doit contenir entre 1 et {maximum} caractères"),
        ));
    }
    Ok(trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{ReviewIteration, ReviewIterationItem, ReviewIterationState, ReviewOption};

    fn item(reference: &str) -> Result<ReviewIterationItem, crate::DomainError> {
        let options = vec![
            ReviewOption::new("accept", "Accepter", None, true)?,
            ReviewOption::new("reject", "Rejeter", None, false)?,
            ReviewOption::new("defer", "Reporter", None, false)?,
            ReviewOption::new("respond", "Donner un avis", None, false)?,
        ];
        ReviewIterationItem::new(
            reference,
            "topic_suggestion",
            format!("Suggestion {reference}"),
            "Proposition issue du cours",
            json!({"confidence": 0.8}),
            options,
        )
    }

    #[test]
    fn decisions_are_staged_and_last_choice_survives_revision_and_pause()
    -> Result<(), crate::DomainError> {
        let mut iteration = ReviewIteration::new(
            "topic_suggestions",
            "session",
            "session-1",
            "Revue topics",
            vec![item("a")?, item("b")?],
        )?;
        iteration.choose("a", "accept", None)?;
        assert_eq!(iteration.cursor, 1);
        iteration.choose("b", "reject", None)?;
        assert_eq!(iteration.state, ReviewIterationState::AwaitingConfirmation);
        iteration.reopen_for_revision(Some(0))?;
        assert_eq!(iteration.items[0].selected_option.as_deref(), Some("accept"));
        iteration.suspend()?;
        iteration.resume()?;
        assert_eq!(iteration.cursor, 0);
        assert_eq!(iteration.items[1].selected_option.as_deref(), Some("reject"));
        Ok(())
    }

    #[test]
    fn freeform_response_requires_non_empty_object_payload() -> Result<(), crate::DomainError> {
        let mut iteration = ReviewIteration::new(
            "topic_suggestions",
            "session",
            "session-1",
            "Revue topics",
            vec![item("a")?],
        )?;
        assert!(iteration.choose("a", "respond", None).is_err());
        assert!(iteration.choose("a", "respond", Some(serde_json::json!({"text": "  "}))).is_err());
        iteration.choose("a", "respond", Some(serde_json::json!({"text": "Avis utile"})))?;
        assert_eq!(iteration.items[0].selected_option.as_deref(), Some("respond"));
        assert_eq!(
            iteration.items[0].selection_payload.as_ref().and_then(|value| value["text"].as_str()),
            Some("Avis utile")
        );
        Ok(())
    }

    #[test]
    fn suspending_a_completed_summary_resumes_to_confirmation() -> Result<(), crate::DomainError> {
        let mut iteration = ReviewIteration::new(
            "topic_suggestions",
            "course",
            "course-1",
            "Revue des topics",
            vec![item("a")?],
        )?;
        iteration.choose("a", "accept", None)?;
        assert_eq!(iteration.state, ReviewIterationState::AwaitingConfirmation);
        iteration.suspend()?;
        iteration.resume()?;
        assert_eq!(iteration.state, ReviewIterationState::AwaitingConfirmation);
        assert_eq!(iteration.cursor, 1);
        Ok(())
    }

    #[test]
    fn bulk_choice_requires_an_option_available_for_every_item() -> Result<(), crate::DomainError> {
        let mut iteration = ReviewIteration::new(
            "topic_suggestions",
            "session",
            "session-1",
            "Revue topics",
            vec![item("a")?, item("b")?],
        )?;
        iteration.choose_all("accept")?;
        assert_eq!(iteration.pending_count(), 0);
        assert_eq!(iteration.state, ReviewIterationState::AwaitingConfirmation);
        Ok(())
    }
}
