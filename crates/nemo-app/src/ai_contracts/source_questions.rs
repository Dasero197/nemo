//! Contrats de validation pour l'extraction des questions déjà présentes dans les sources.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::MAX_MODEL_RESPONSE_BYTES;
use super::{LlmError, SOURCE_QUESTIONS_SCHEMA_VERSION};
use nemo_ai::unwrap_model_outcome;
use nemo_domain::digest::{DigestEvidence, DigestEvidenceSource};

const MAX_SOURCE_QUESTIONS: usize = 200;
const MAX_PROMPT_CHARS: usize = 4_000;
const MAX_EXPLANATION_CHARS: usize = 4_000;
const MAX_EXPECTED_ANSWER_CHARS: usize = 4_000;

/// Statut de la réponse d'une question extraite des sources.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractedAnswerStatus {
    PresentInSource,
    NotInSource,
}

/// Option d'une question extraite d'un document source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceQuestionOption {
    pub key: String,
    pub text: String,
    pub is_correct: Option<bool>,
}

/// Question déjà présente dans les sources préparées.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceQuestionProposal {
    pub question_type: String,
    pub prompt: String,
    pub options: Vec<SourceQuestionOption>,
    pub answer_status: ExtractedAnswerStatus,
    #[serde(default)]
    pub expected_answer: Option<String>,
    #[serde(default)]
    pub explanation: Option<String>,
    pub topic_ids: Vec<String>,
    pub evidence: Vec<DigestEvidence>,
}

/// Lot de questions extraites des sources pour persistance en brouillon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceQuestionBatch {
    pub schema_version: u32,
    pub questions: Vec<SourceQuestionProposal>,
    /// Motif de chaque question écartée car invalide, dans l'ordre de la réponse.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dropped: Vec<String>,
}

impl SourceQuestionBatch {
    /// Parse la réponse JSON et valide chaque question contre les bornes de provenance.
    pub fn parse_and_validate(
        raw_json: &str,
        sources: &[DigestEvidenceSource],
        allowed_topic_ids: &[String],
    ) -> Result<Self, LlmError> {
        if raw_json.len() > MAX_MODEL_RESPONSE_BYTES {
            return Err(LlmError::InvalidResponse(
                "la réponse d'extraction des questions sources dépasse la limite autorisée"
                    .to_owned(),
            ));
        }
        let allowed_input_refs =
            sources.iter().map(|source| source.resource_id.clone()).collect::<Vec<_>>();
        let unwrapped = unwrap_model_outcome(raw_json, &allowed_input_refs)?;
        let raw_json = unwrapped.as_deref().unwrap_or(raw_json);
        let mut batch: Self = serde_json::from_str(raw_json).map_err(|error| {
            LlmError::InvalidResponse(format!(
                "JSON des questions sources non conforme : {}",
                super::model_json_error(&error)
            ))
        })?;
        // `dropped` est produit par Nemo seul : ce que le modèle y met est ignoré.
        batch.dropped.clear();
        strip_invisible_question_text(&mut batch.questions);
        normalize_extracted_option_keys(&mut batch.questions);
        normalize_extracted_option_texts(&mut batch.questions);
        batch.retain_valid_questions(sources, allowed_topic_ids)?;
        batch.validate(sources, allowed_topic_ids)?;
        Ok(batch)
    }

    /// Écarte chaque question extraite qui ne respecte pas le contrat (avec une trace du
    /// motif), au lieu de faire échouer tout le lot : l'extraction des questions des sources
    /// est une passe facultative, et le digest déjà produit et facturé ne doit pas être perdu
    /// pour une option mal découpée ou une citation inexacte. Chaque question conservée est
    /// contrôlée ensuite par `validate`.
    fn retain_valid_questions(
        &mut self,
        sources: &[DigestEvidenceSource],
        allowed_topic_ids: &[String],
    ) -> Result<(), LlmError> {
        self.validate_batch_header()?;
        let source_map = nemo_domain::digest::DigestSourceMap::new(sources)
            .map_err(super::digest::invalid_digest)?;
        let allowed_topics = allowed_topic_ids.iter().map(String::as_str).collect::<HashSet<_>>();
        let mut causes = Vec::new();
        let mut position = 0_usize;
        self.questions.retain(|question| {
            position += 1;
            match validate_question(position, question, &source_map, &allowed_topics) {
                Ok(()) => true,
                Err(error) => {
                    tracing::warn!(%error, "question source extraite invalide écartée");
                    causes.push(super::dropped_cause(&error));
                    false
                }
            }
        });
        if !causes.is_empty() {
            tracing::warn!(
                dropped = causes.len(),
                "questions des sources : questions invalides écartées"
            );
        }
        self.dropped.extend(causes);
        Ok(())
    }

    fn validate_batch_header(&self) -> Result<(), LlmError> {
        if self.schema_version != SOURCE_QUESTIONS_SCHEMA_VERSION {
            return Err(LlmError::InvalidResponse(format!(
                "schema_version des questions sources {} non prise en charge (attendu {})",
                self.schema_version, SOURCE_QUESTIONS_SCHEMA_VERSION
            )));
        }
        if self.questions.len() > MAX_SOURCE_QUESTIONS {
            return Err(LlmError::InvalidResponse(format!(
                "trop de questions sources extraites (maximum {MAX_SOURCE_QUESTIONS})"
            )));
        }
        Ok(())
    }

    pub fn validate(
        &self,
        sources: &[DigestEvidenceSource],
        allowed_topic_ids: &[String],
    ) -> Result<(), LlmError> {
        self.validate_batch_header()?;
        let source_map = nemo_domain::digest::DigestSourceMap::new(sources)
            .map_err(super::digest::invalid_digest)?;
        let allowed_topics = allowed_topic_ids.iter().map(String::as_str).collect::<HashSet<_>>();
        for (index, question) in self.questions.iter().enumerate() {
            validate_question(index.saturating_add(1), question, &source_map, &allowed_topics)?;
        }
        Ok(())
    }
}

/// Contrôle une question extraite ; `number` (à partir de 1) sert aux messages.
fn validate_question(
    number: usize,
    question: &SourceQuestionProposal,
    source_map: &nemo_domain::digest::DigestSourceMap<'_>,
    allowed_topics: &HashSet<&str>,
) -> Result<(), LlmError> {
    if !matches!(
        question.question_type.as_str(),
        "single_choice" | "multi_select" | "true_false" | "open_question"
    ) {
        return Err(LlmError::InvalidResponse(format!(
            "type de question source invalide (question {number})"
        )));
    }
    if question.prompt.trim().is_empty()
        || question.prompt.chars().count() > MAX_PROMPT_CHARS
        || nemo_domain::has_disallowed_text_char(&question.prompt, true)
    {
        return Err(LlmError::InvalidResponse(format!(
            "énoncé de question source invalide (question {number})"
        )));
    }
    if let Some(expected_answer) = question.expected_answer.as_deref()
        && (expected_answer.trim().is_empty()
            || expected_answer.chars().count() > MAX_EXPECTED_ANSWER_CHARS
            || nemo_domain::has_disallowed_text_char(expected_answer, true))
    {
        return Err(LlmError::InvalidResponse(format!(
            "réponse attendue invalide (question {number})"
        )));
    }
    if let Some(explanation) = question.explanation.as_deref()
        && (explanation.trim().is_empty()
            || explanation.chars().count() > MAX_EXPLANATION_CHARS
            || nemo_domain::has_disallowed_text_char(explanation, true))
    {
        return Err(LlmError::InvalidResponse(format!("explication invalide (question {number})")));
    }

    let is_open = question.question_type == "open_question";
    if is_open {
        if !question.options.is_empty() {
            return Err(LlmError::InvalidResponse(format!(
                "une open_question ne doit pas avoir d'options fermées (question {number})"
            )));
        }
    } else {
        if !(2..=8).contains(&question.options.len()) {
            return Err(LlmError::InvalidResponse(format!(
                "question {number} à choix doit contenir de 2 à 8 options"
            )));
        }
        let mut keys = HashSet::with_capacity(question.options.len());
        for option in &question.options {
            if !is_valid_option_key(&option.key)
                || option.text.trim().is_empty()
                || option.text.chars().count() > 1_000
                || nemo_domain::has_disallowed_text_char(&option.text, false)
                || !keys.insert(option.key.to_ascii_lowercase())
            {
                return Err(LlmError::InvalidResponse(format!(
                    "option invalide ou dupliquée (question {number})"
                )));
            }
        }
        if question.question_type == "true_false"
            && (question.options.len() != 2 || !keys.contains("true") || !keys.contains("false"))
        {
            return Err(LlmError::InvalidResponse(format!(
                "true_false exige les clés true et false (question {number})"
            )));
        }
    }

    match question.answer_status {
        ExtractedAnswerStatus::NotInSource => {
            if question.expected_answer.is_some()
                || question.explanation.is_some()
                || question.options.iter().any(|opt| opt.is_correct.is_some())
            {
                return Err(LlmError::InvalidResponse(format!(
                    "answer_status=not_in_source interdit toute réponse ou correction renseignée (question {number})"
                )));
            }
        }
        ExtractedAnswerStatus::PresentInSource => {
            if is_open {
                if question.expected_answer.is_none() {
                    return Err(LlmError::InvalidResponse(format!(
                        "open_question avec réponse présente exige expected_answer (question {number})"
                    )));
                }
            } else {
                if question.options.iter().any(|opt| opt.is_correct.is_none()) {
                    return Err(LlmError::InvalidResponse(format!(
                        "chaque option doit préciser is_correct quand answer_status=present_in_source (question {number})"
                    )));
                }
                let correct_count =
                    question.options.iter().filter(|opt| opt.is_correct == Some(true)).count();
                match question.question_type.as_str() {
                    "single_choice" | "true_false" if correct_count != 1 => {
                        return Err(LlmError::InvalidResponse(format!(
                            "{} exige une seule bonne réponse (question {number})",
                            question.question_type
                        )));
                    }
                    "multi_select" if correct_count == 0 => {
                        return Err(LlmError::InvalidResponse(format!(
                            "multi_select exige au moins une bonne réponse (question {number})"
                        )));
                    }
                    _ => {}
                }
            }
        }
    }

    if question.topic_ids.len() > 64 {
        return Err(LlmError::InvalidResponse(format!(
            "trop de topics dans la question source {number}"
        )));
    }
    let mut seen_topics = HashSet::with_capacity(question.topic_ids.len());
    if question.topic_ids.iter().any(|topic_id| {
        !allowed_topics.contains(topic_id.as_str()) || !seen_topics.insert(topic_id.as_str())
    }) {
        return Err(LlmError::InvalidResponse(format!(
            "topic absent du périmètre ou dupliqué (question {number})"
        )));
    }

    if question.evidence.is_empty() || question.evidence.len() > 16 {
        return Err(LlmError::InvalidResponse(format!(
            "question source {number} exige entre 1 et 16 preuves"
        )));
    }
    let item_label = format!("source-question-{number}");
    let mut seen_evidence = HashSet::with_capacity(question.evidence.len());
    for evidence in &question.evidence {
        source_map
            .validate_evidence(&item_label, evidence)
            .map_err(super::digest::invalid_digest)?;
        let quote_identity = if evidence.page_number.is_none()
            && evidence.start_ms.is_none()
            && evidence.end_ms.is_none()
        {
            evidence.quote_or_excerpt.as_deref()
        } else {
            None
        };
        let key = (
            evidence.resource_id.as_str(),
            evidence.page_number,
            evidence.start_ms,
            evidence.end_ms,
            quote_identity,
        );
        if !seen_evidence.insert(key) {
            return Err(LlmError::InvalidResponse(format!(
                "preuve dupliquée dans la question source {number}"
            )));
        }
    }
    Ok(())
}

/// Retire des textes écrits par le modèle (énoncé, réponse, explication, choix) les caractères
/// invisibles : un trait d'union conditionnel copié d'un PDF ne fait pas perdre la réponse.
/// Les caractères de contrôle restent refusés par la validation.
fn strip_invisible_question_text(questions: &mut [SourceQuestionProposal]) {
    for question in questions {
        question.prompt = nemo_domain::strip_invisible_format(&question.prompt);
        for text in [&mut question.expected_answer, &mut question.explanation] {
            *text = text.as_deref().map(nemo_domain::strip_invisible_format);
        }
        for option in &mut question.options {
            option.text = nemo_domain::strip_invisible_format(&option.text);
        }
    }
}

fn normalize_extracted_option_texts(questions: &mut [SourceQuestionProposal]) {
    for option in questions.iter_mut().flat_map(|question| question.options.iter_mut()) {
        option.text = super::single_line_option_text(&option.text);
    }
}

fn normalize_extracted_option_keys(questions: &mut [SourceQuestionProposal]) {
    for question in questions {
        match question.question_type.as_str() {
            "single_choice" | "multi_select" => {
                let mut keys = HashSet::new();
                let valid = question.options.iter().all(|option| {
                    is_valid_option_key(&option.key) && keys.insert(option.key.to_ascii_lowercase())
                });
                if !valid {
                    for (index, option) in question.options.iter_mut().enumerate() {
                        option.key = match u8::try_from(index) {
                            Ok(i) if i < 26 => char::from(b'a' + i).to_string(),
                            _ => format!("option-{}", index.saturating_add(1)),
                        };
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
