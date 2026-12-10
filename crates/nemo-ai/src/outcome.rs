//! Contrat commun pour les résultats métier et les blocages exceptionnels du modèle.

use std::{collections::HashSet, fmt};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::LlmError;

pub const MODEL_OUTCOME_SCHEMA_VERSION: u32 = 1;

/// Issue métier que le modèle peut signaler uniquement lorsqu'un meilleur effort
/// valide serait trompeur ou contre-productif.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelOutcomeIssueKind {
    InsufficientInput,
    ContradictorySources,
    AmbiguousRequest,
    UnusableOrIncompleteInput,
    TaskNotApplicable,
    Other,
}

impl ModelOutcomeIssueKind {
    fn label(self) -> &'static str {
        match self {
            Self::InsufficientInput => "données insuffisantes",
            Self::ContradictorySources => "sources contradictoires",
            Self::AmbiguousRequest => "demande ambiguë",
            Self::UnusableOrIncompleteInput => "entrée inutilisable ou incomplète",
            Self::TaskNotApplicable => "tâche non applicable",
            Self::Other => "autre issue métier",
        }
    }
}

/// Diagnostic structuré retourné par le modèle pour un blocage exceptionnel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelOutcomeIssue {
    pub kind: ModelOutcomeIssueKind,
    pub summary: String,
    pub affected_input_refs: Vec<String>,
    pub suggested_actions: Vec<String>,
}

impl fmt::Display for ModelOutcomeIssue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "le modèle ne peut pas produire un résultat fiable ({}) : {}",
            self.kind.label(),
            self.summary
        )?;
        if !self.affected_input_refs.is_empty() {
            write!(formatter, " ; entrées concernées : {}", self.affected_input_refs.join(", "))?;
        }
        write!(formatter, " ; actions suggérées : {}", self.suggested_actions.join(" ; "))
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelOutcomeEnvelope {
    schema_version: u32,
    outcome: ModelOutcomeStatus,
    result: Option<Value>,
    issue: Option<ModelOutcomeIssue>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ModelOutcomeStatus {
    Success,
    Blocked,
}

/// Enveloppe un schéma métier tout en gardant son payload succès intact.
///
/// Les contraintes conditionnelles sont décrites pour les validateurs JSON Schema
/// complets et vérifiées systématiquement par `unwrap_model_outcome`. Les
/// fournisseurs qui n'acceptent qu'un sous-ensemble du standard reçoivent aussi
/// les propriétés, types et descriptions portables.
pub fn model_outcome_schema(success_schema: &Value) -> Result<Value, LlmError> {
    let success = success_schema.as_object().ok_or_else(|| {
        LlmError::InvalidRequest("le schéma succès doit être un objet JSON".to_owned())
    })?;
    let success_properties = success.get("properties").ok_or_else(|| {
        LlmError::InvalidRequest("le schéma succès doit déclarer ses propriétés".to_owned())
    })?;
    let success_required = success.get("required").cloned().unwrap_or_else(|| json!([]));
    if !success_properties.is_object() || !success_required.is_array() {
        return Err(LlmError::InvalidRequest(
            "les propriétés ou champs requis du schéma succès sont invalides".to_owned(),
        ));
    }

    let issue_kinds = [
        "insufficient_input",
        "contradictory_sources",
        "ambiguous_request",
        "unusable_or_incomplete_input",
        "task_not_applicable",
        "other",
    ];
    let mut schema = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": "https://nemo.local/schemas/model-outcome-v1.schema.json",
        "title": "Nemo Structured Model Outcome v1",
        "description": concat!(
            "Priorité absolue : produire le meilleur résultat valide et utile possible à partir ",
            "des données disponibles. Les lacunes, ambiguïtés ordinaires et contradictions ",
            "localisées doivent être traitées prudemment dans le résultat succès, avec incertitude ",
            "et preuves; elles ne justifient pas à elles seules un blocage. Utiliser outcome=blocked ",
            "seulement si une donnée essentielle est si incohérente, inutilisable ou incomplète ",
            "qu'un résultat serait trompeur ou contre-productif. Ne jamais prétendre détecter une ",
            "troncature cachée; citer uniquement les identifiants d'entrée fournis et proposer des ",
            "actions concrètes de correction."
        ),
        "type": "object",
        "additionalProperties": false,
        "required": ["schema_version", "outcome", "result", "issue"],
        "properties": {
            "schema_version": {"const": MODEL_OUTCOME_SCHEMA_VERSION},
            "outcome": {
                "type": "string",
                "enum": ["success", "blocked"],
                "description": "Choisir success par défaut; blocked est réservé aux cas de force majeure."
            },
            "result": {
                "type": ["object", "null"],
                "properties": success_properties,
                "required": success_required,
                "additionalProperties": false,
                "description": "Payload succès conforme au schéma métier demandé; null uniquement si blocked."
            },
            "issue": {
                "type": ["object", "null"],
                "properties": {
                    "kind": {"type": "string", "enum": issue_kinds},
                    "summary": {"type": "string", "minLength": 1, "maxLength": 2000},
                    "affected_input_refs": {
                        "type": "array",
                        "maxItems": 64,
                        "items": {"type": "string", "minLength": 1, "maxLength": 256}
                    },
                    "suggested_actions": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 5,
                        "items": {"type": "string", "minLength": 1, "maxLength": 500}
                    }
                },
                "required": [
                    "kind",
                    "summary",
                    "affected_input_refs",
                    "suggested_actions"
                ],
                "additionalProperties": false,
                "description": "Diagnostic obligatoire uniquement pour blocked; sinon null."
            }
        },
        "oneOf": [
            {
                "properties": {
                    "outcome": {"const": "success"},
                    "result": {"type": "object"},
                    "issue": {"type": "null"}
                }
            },
            {
                "properties": {
                    "outcome": {"const": "blocked"},
                    "result": {"type": "null"},
                    "issue": {"type": "object"}
                }
            }
        ]
    });

    if let Some(definitions) = success.get("$defs") {
        schema["$defs"] = definitions.clone();
    }
    Ok(schema)
}

/// Retire l'enveloppe d'une réponse structurée, ou retourne `None` pour les
/// payloads historiques/synthétiques déjà au format métier.
pub fn unwrap_model_outcome(
    raw_json: &str,
    allowed_input_refs: &[String],
) -> Result<Option<String>, LlmError> {
    let Ok(value) = serde_json::from_str::<Value>(raw_json) else {
        return Ok(None);
    };
    if value.get("outcome").is_none() {
        return Ok(None);
    }
    let envelope: ModelOutcomeEnvelope = serde_json::from_value(value).map_err(|error| {
        LlmError::InvalidResponse(format!("enveloppe de résultat Nemo non conforme : {error}"))
    })?;
    if envelope.schema_version != MODEL_OUTCOME_SCHEMA_VERSION {
        return Err(LlmError::InvalidResponse(format!(
            "version d'enveloppe de résultat {} non prise en charge (attendu {})",
            envelope.schema_version, MODEL_OUTCOME_SCHEMA_VERSION
        )));
    }

    match (envelope.outcome, envelope.result, envelope.issue) {
        (ModelOutcomeStatus::Success, Some(result), None) if result.is_object() => {
            serde_json::to_string(&result).map(Some).map_err(|error| {
                LlmError::InvalidResponse(format!(
                    "sérialisation du résultat métier impossible : {error}"
                ))
            })
        }
        (ModelOutcomeStatus::Blocked, None, Some(issue)) => {
            validate_model_outcome_issue(&issue, allowed_input_refs)?;
            Err(LlmError::ModelOutcomeIssue(issue))
        }
        _ => Err(LlmError::InvalidResponse(
            "l'enveloppe doit contenir soit un résultat succès, soit une issue bloquante"
                .to_owned(),
        )),
    }
}

fn validate_model_outcome_issue(
    issue: &ModelOutcomeIssue,
    allowed_input_refs: &[String],
) -> Result<(), LlmError> {
    let valid_text = |value: &str, max_chars: usize| {
        !value.trim().is_empty()
            && value.chars().count() <= max_chars
            && !value.chars().any(|character| character.is_control())
    };
    if !valid_text(&issue.summary, 2_000)
        || issue.affected_input_refs.len() > 64
        || !(1..=5).contains(&issue.suggested_actions.len())
        || issue.suggested_actions.iter().any(|action| !valid_text(action, 500))
    {
        return Err(LlmError::InvalidResponse(
            "le diagnostic de blocage est vide, trop long ou incomplet".to_owned(),
        ));
    }

    let allowed_refs = allowed_input_refs.iter().map(String::as_str).collect::<HashSet<_>>();
    let mut references = HashSet::with_capacity(issue.affected_input_refs.len());
    for reference in &issue.affected_input_refs {
        if !valid_text(reference, 256)
            || !references.insert(reference.as_str())
            || !allowed_refs.contains(reference.as_str())
        {
            return Err(LlmError::InvalidResponse(
                "le diagnostic cite un identifiant d'entrée absent ou dupliqué".to_owned(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        MODEL_OUTCOME_SCHEMA_VERSION, ModelOutcomeIssueKind, model_outcome_schema,
        unwrap_model_outcome,
    };
    use crate::LlmError;
    use serde_json::json;

    #[test]
    fn outcome_schema_wraps_success_payload_and_describes_the_high_bar_for_blocking()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = model_outcome_schema(&json!({
            "type": "object",
            "properties": {"items": {"type": "array"}},
            "required": ["items"],
            "additionalProperties": false
        }))?;

        assert_eq!(schema["properties"]["schema_version"]["const"], MODEL_OUTCOME_SCHEMA_VERSION);
        assert_eq!(schema["properties"]["result"]["properties"]["items"]["type"], "array");
        let issue_kinds = schema["properties"]["issue"]["properties"]["kind"]["enum"]
            .as_array()
            .ok_or_else(|| std::io::Error::other("énumération des types de blocage absente"))?;
        assert_eq!(issue_kinds.len(), 6);
        let description = schema["description"]
            .as_str()
            .ok_or_else(|| std::io::Error::other("description du schéma absente"))?;
        assert!(description.contains("résultat serait trompeur"));
        Ok(())
    }

    #[test]
    fn unwraps_success_and_keeps_legacy_success_payloads_compatible()
    -> Result<(), Box<dyn std::error::Error>> {
        let allowed_refs = vec!["source-1".to_owned()];
        let response = json!({
            "schema_version": 1,
            "outcome": "success",
            "result": {"items": []},
            "issue": null
        });

        assert_eq!(
            unwrap_model_outcome(&response.to_string(), &allowed_refs)?,
            Some(r#"{"items":[]}"#.to_owned())
        );
        assert_eq!(unwrap_model_outcome(r#"{"items":[]}"#, &allowed_refs)?, None);
        Ok(())
    }

    #[test]
    fn rejects_blocked_outcomes_with_unknown_references_or_without_actions() {
        let allowed_refs = vec!["source-1".to_owned()];
        let unknown_reference = json!({
            "schema_version": 1,
            "outcome": "blocked",
            "result": null,
            "issue": {
                "kind": "unusable_or_incomplete_input",
                "summary": "Une partie essentielle est illisible.",
                "affected_input_refs": ["unknown"],
                "suggested_actions": ["Réimporter le document."]
            }
        });
        assert!(matches!(
            unwrap_model_outcome(&unknown_reference.to_string(), &allowed_refs),
            Err(LlmError::InvalidResponse(_))
        ));

        let missing_actions = json!({
            "schema_version": 1,
            "outcome": "blocked",
            "result": null,
            "issue": {
                "kind": "other",
                "summary": "Impossible de continuer.",
                "affected_input_refs": [],
                "suggested_actions": []
            }
        });
        assert!(matches!(
            unwrap_model_outcome(&missing_actions.to_string(), &allowed_refs),
            Err(LlmError::InvalidResponse(_))
        ));
    }

    #[test]
    fn blocked_outcome_is_a_non_retryable_typed_business_issue()
    -> Result<(), Box<dyn std::error::Error>> {
        let allowed_refs = vec!["source-1".to_owned()];
        let response = json!({
            "schema_version": 1,
            "outcome": "blocked",
            "result": null,
            "issue": {
                "kind": "contradictory_sources",
                "summary": "Les passages incompatibles ne permettent pas une synthèse fiable.",
                "affected_input_refs": ["source-1"],
                "suggested_actions": ["Vérifier la source puis préparer de nouveau les données."]
            }
        });
        let error = match unwrap_model_outcome(&response.to_string(), &allowed_refs) {
            Err(error) => error,
            Ok(_) => {
                return Err(std::io::Error::other("une issue métier devait être remontée").into());
            }
        };

        assert!(!error.is_retryable());
        assert!(!error.is_fallback_eligible());
        assert!(matches!(
            error,
            LlmError::ModelOutcomeIssue(ref issue)
                if issue.kind == ModelOutcomeIssueKind::ContradictorySources
        ));
        assert!(error.to_string().contains("actions suggérées"));
        Ok(())
    }
}
