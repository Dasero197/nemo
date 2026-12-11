use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    DigestEvidence, DigestItem, LlmError, QUESTION_DRAFT_GENERATION_SCHEMA_VERSION,
    model_outcome_schema,
};
use nemo_ai::unwrap_model_outcome;

pub const MAX_SUPPORTED_QUESTION_DRAFTS: usize = nemo_config::MAX_QUESTION_GENERATION_COUNT;
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const MAX_PROMPT_CHARS: usize = 4_000;
const MAX_EXPLANATION_CHARS: usize = 4_000;
const MAX_TOPIC_IDS_PER_QUESTION: usize = 64;
const MAX_SOURCE_ITEMS_PER_QUESTION: usize = MAX_SUPPORTED_QUESTION_DRAFTS;

/// Prompt système versionné pour produire des questions en attente de revue.
#[must_use]
pub const fn question_draft_generation_prompt() -> &'static str {
    include_str!("../../../../prompts/question-drafts-v3.md")
}

/// Schéma JSON strict des questions candidates.
pub fn question_draft_generation_schema(max_questions: usize) -> Result<Value, LlmError> {
    if !(1..=MAX_SUPPORTED_QUESTION_DRAFTS).contains(&max_questions) {
        return Err(LlmError::InvalidRequest(format!(
            "max_questions doit être compris entre 1 et {MAX_SUPPORTED_QUESTION_DRAFTS}"
        )));
    }
    let mut schema: Value =
        serde_json::from_str(include_str!("../../../../schemas/question-drafts.schema.json"))
            .map_err(|error| {
                LlmError::InvalidResponse(format!(
                    "schéma des questions générées embarqué invalide : {error}"
                ))
            })?;
    schema["properties"]["questions"]["maxItems"] = serde_json::json!(max_questions);
    model_outcome_schema(&schema)
}

/// Lot de questions candidates validées contre le digest et les topics fournis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionDraftBatch {
    pub schema_version: u32,
    pub questions: Vec<QuestionDraftProposal>,
}

impl QuestionDraftBatch {
    /// Parse une réponse stricte et contrôle les références, les preuves et les doublons.
    pub fn parse_and_validate(
        raw_json: &str,
        digest_items: &[DigestItem],
        allowed_topic_ids: &[String],
        max_questions: usize,
    ) -> Result<Self, LlmError> {
        if raw_json.len() > MAX_RESPONSE_BYTES {
            return Err(LlmError::InvalidResponse(
                "réponse de génération des questions supérieure à la limite autorisée".to_owned(),
            ));
        }
        let allowed_input_refs =
            digest_items.iter().map(|item| item.id.clone()).collect::<Vec<_>>();
        let unwrapped = unwrap_model_outcome(raw_json, &allowed_input_refs)?;
        let raw_json = unwrapped.as_deref().unwrap_or(raw_json);
        let mut draft: Self = serde_json::from_str(raw_json).map_err(|error| {
            LlmError::InvalidResponse(format!("JSON des questions non conforme : {error}"))
        })?;
        normalize_generated_option_keys(&mut draft.questions);
        draft.validate(digest_items, allowed_topic_ids, max_questions)?;
        Ok(draft)
    }

    pub fn validate(
        &self,
        digest_items: &[DigestItem],
        allowed_topic_ids: &[String],
        max_questions: usize,
    ) -> Result<(), LlmError> {
        if self.schema_version != QUESTION_DRAFT_GENERATION_SCHEMA_VERSION {
            return Err(LlmError::InvalidResponse(format!(
                "version des questions {} non prise en charge (attendu {})",
                self.schema_version, QUESTION_DRAFT_GENERATION_SCHEMA_VERSION
            )));
        }
        if !(1..=MAX_SUPPORTED_QUESTION_DRAFTS).contains(&max_questions) {
            return Err(LlmError::InvalidRequest(format!(
                "max_questions doit être compris entre 1 et {MAX_SUPPORTED_QUESTION_DRAFTS}"
            )));
        }
        if self.questions.len() > max_questions {
            return Err(LlmError::InvalidResponse(format!(
                "le nombre de questions dépasse la limite configurée de {max_questions}"
            )));
        }

        let items = digest_items
            .iter()
            .map(|item| (item.id.as_str(), item))
            .collect::<std::collections::HashMap<_, _>>();
        let allowed_topics = allowed_topic_ids.iter().map(String::as_str).collect::<HashSet<_>>();
        let mut used_source_items = HashSet::new();
        let mut prompts = HashSet::new();

        for (index, question) in self.questions.iter().enumerate() {
            let question_number = index + 1;
            if !matches!(
                question.question_type.as_str(),
                "single_choice" | "multi_select" | "true_false"
            ) {
                return Err(LlmError::InvalidResponse(format!(
                    "type de question invalide dans la question {question_number}"
                )));
            }
            if question.prompt.trim().is_empty()
                || question.prompt.chars().count() > MAX_PROMPT_CHARS
                || question.prompt.chars().any(char::is_control)
                || question.explanation.trim().is_empty()
                || question.explanation.chars().count() > MAX_EXPLANATION_CHARS
                || question.explanation.chars().any(|character| {
                    character.is_control() && !matches!(character, '\n' | '\r' | '\t')
                })
            {
                return Err(LlmError::InvalidResponse(format!(
                    "énoncé ou explication invalide dans la question {question_number}"
                )));
            }
            let normalized_prompt = normalize_prompt(&question.prompt);
            if normalized_prompt.is_empty() || !prompts.insert(normalized_prompt) {
                return Err(LlmError::InvalidResponse(format!(
                    "énoncé vide ou répété dans la question {question_number}"
                )));
            }

            if !(2..=8).contains(&question.options.len()) {
                return Err(LlmError::InvalidResponse(format!(
                    "la question {question_number} doit avoir de deux à huit choix"
                )));
            }
            let mut keys = HashSet::new();
            let mut correct_count = 0_usize;
            for option in &question.options {
                if !is_valid_option_key(&option.key)
                    || option.text.trim().is_empty()
                    || option.text.chars().count() > 1_000
                    || option.text.chars().any(char::is_control)
                    || !keys.insert(option.key.to_ascii_lowercase())
                {
                    return Err(LlmError::InvalidResponse(format!(
                        "choix invalide ou répété dans la question {question_number}"
                    )));
                }
                correct_count += usize::from(option.is_correct);
            }
            match question.question_type.as_str() {
                "single_choice" if correct_count != 1 => {
                    return Err(LlmError::InvalidResponse(format!(
                        "single_choice exige une seule bonne réponse (question {question_number})"
                    )));
                }
                "multi_select" if correct_count == 0 => {
                    return Err(LlmError::InvalidResponse(format!(
                        "multi_select exige au moins une bonne réponse (question {question_number})"
                    )));
                }
                "true_false"
                    if question.options.len() != 2
                        || correct_count != 1
                        || !keys.contains("true")
                        || !keys.contains("false") =>
                {
                    return Err(LlmError::InvalidResponse(format!(
                        "true_false exige les choix true/false et une seule bonne réponse (question {question_number})"
                    )));
                }
                _ => {}
            }

            if question.topic_ids.is_empty()
                || question.topic_ids.len() > MAX_TOPIC_IDS_PER_QUESTION
            {
                return Err(LlmError::InvalidResponse(format!(
                    "la question {question_number} doit référencer au moins un topic"
                )));
            }
            let mut question_topics = HashSet::new();
            if question.topic_ids.iter().any(|topic_id| {
                !allowed_topics.contains(topic_id.as_str())
                    || !question_topics.insert(topic_id.as_str())
            }) {
                return Err(LlmError::InvalidResponse(format!(
                    "topic absent du périmètre ou répété dans la question {question_number}"
                )));
            }

            if question.source_item_ids.is_empty()
                || question.source_item_ids.len() > MAX_SOURCE_ITEMS_PER_QUESTION
            {
                return Err(LlmError::InvalidResponse(format!(
                    "la question {question_number} doit référencer entre 1 et {MAX_SOURCE_ITEMS_PER_QUESTION} éléments du digest"
                )));
            }
            let mut source_evidence = Vec::new();
            let mut question_sources = HashSet::new();
            for item_id in &question.source_item_ids {
                let Some(item) = items.get(item_id.as_str()) else {
                    return Err(LlmError::InvalidResponse(format!(
                        "élément digest inconnu dans la question {question_number}"
                    )));
                };
                if !question_sources.insert(item_id.as_str())
                    || !used_source_items.insert(item_id.as_str())
                {
                    return Err(LlmError::InvalidResponse(format!(
                        "élément digest associé à plusieurs questions (question {question_number})"
                    )));
                }
                source_evidence.extend(item.evidence.iter());
            }
            if question.evidence.is_empty() || question.evidence.len() > 16 {
                return Err(LlmError::InvalidResponse(format!(
                    "la question {question_number} doit avoir entre 1 et 16 preuves"
                )));
            }
            let mut evidence_seen = Vec::new();
            for evidence in &question.evidence {
                if !source_evidence.contains(&evidence) || evidence_seen.contains(&evidence) {
                    return Err(LlmError::InvalidResponse(format!(
                        "preuve absente du digest ou répétée dans la question {question_number}"
                    )));
                }
                evidence_seen.push(evidence);
            }
        }
        Ok(())
    }
}

/// Question candidate ; Nemo la persiste en brouillon après validation métier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionDraftProposal {
    pub source_item_ids: Vec<String>,
    pub question_type: String,
    pub prompt: String,
    pub options: Vec<QuestionDraftOption>,
    pub explanation: String,
    pub topic_ids: Vec<String>,
    pub evidence: Vec<DigestEvidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionDraftOption {
    pub key: String,
    pub text: String,
    pub is_correct: bool,
}

fn normalize_prompt(value: &str) -> String {
    value
        .chars()
        .flat_map(char::to_lowercase)
        .filter(|character| character.is_alphanumeric())
        .collect()
}

fn normalize_generated_option_keys(questions: &mut [QuestionDraftProposal]) {
    for question in questions {
        match question.question_type.as_str() {
            "single_choice" | "multi_select" => {
                let mut keys = HashSet::new();
                let keys_are_valid_and_unique = question.options.iter().all(|option| {
                    is_valid_option_key(&option.key) && keys.insert(option.key.to_ascii_lowercase())
                });
                if !keys_are_valid_and_unique {
                    for (index, option) in question.options.iter_mut().enumerate() {
                        option.key = generated_option_key(index);
                    }
                }
            }
            "true_false" => {
                for option in &mut question.options {
                    match option.key.trim().to_ascii_lowercase().as_str() {
                        "true" | "vrai" => option.key = "true".to_owned(),
                        "false" | "faux" => option.key = "false".to_owned(),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

fn is_valid_option_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 24
        && key.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        })
}

fn generated_option_key(index: usize) -> String {
    match u8::try_from(index) {
        Ok(index) if index < 26 => char::from(b'a' + index).to_string(),
        _ => format!("option-{}", index.saturating_add(1)),
    }
}
