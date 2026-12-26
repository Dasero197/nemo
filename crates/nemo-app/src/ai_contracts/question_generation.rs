use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    DigestEvidence, DigestItem, LlmError, MAX_MODEL_RESPONSE_BYTES,
    QUESTION_DRAFT_GENERATION_SCHEMA_VERSION, model_outcome_schema,
};
use nemo_ai::unwrap_model_outcome;

pub const MAX_SUPPORTED_QUESTION_DRAFTS: usize = nemo_config::MAX_QUESTION_GENERATION_COUNT;
pub(super) const MAX_PROMPT_CHARS: usize = 4_000;
pub(super) const MAX_EXPLANATION_CHARS: usize = 4_000;
pub(super) const MAX_TOPIC_IDS_PER_QUESTION: usize = 8;
pub(super) const MAX_OPTION_CHARS: usize = 1_000;
const MAX_SOURCE_ITEMS_PER_QUESTION: usize = MAX_SUPPORTED_QUESTION_DRAFTS;

/// Prompt système versionné pour produire des questions en attente de revue.
#[must_use]
pub const fn question_draft_generation_prompt() -> &'static str {
    include_str!("../../../../prompts/question-drafts-v4.md")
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
    super::schema::without_artifact_fields(&mut schema);
    schema["properties"]["questions"]["maxItems"] = serde_json::json!(max_questions);
    model_outcome_schema(&schema)
}

/// Lot de questions candidates validées contre le digest et les topics fournis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionDraftBatch {
    pub schema_version: u32,
    pub questions: Vec<QuestionDraftProposal>,
    /// Motif de chaque question écartée car invalide, dans l'ordre de la réponse : le lot
    /// reste utilisable, mais l'utilisateur doit savoir pourquoi il est plus court (ou vide).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dropped: Vec<String>,
}

impl QuestionDraftBatch {
    /// Parse une réponse stricte, écarte les questions invalides une à une (une seule question
    /// mal formée ne fait plus échouer tout le lot) et contrôle ce qui reste.
    pub fn parse_and_validate(
        raw_json: &str,
        digest_items: &[DigestItem],
        allowed_topic_ids: &[String],
        max_questions: usize,
    ) -> Result<Self, LlmError> {
        if raw_json.len() > MAX_MODEL_RESPONSE_BYTES {
            return Err(LlmError::InvalidResponse(
                "réponse de génération des questions supérieure à la limite autorisée".to_owned(),
            ));
        }
        let allowed_input_refs =
            digest_items.iter().map(|item| item.id.clone()).collect::<Vec<_>>();
        let unwrapped = unwrap_model_outcome(raw_json, &allowed_input_refs)?;
        let raw_json = unwrapped.as_deref().unwrap_or(raw_json);
        let mut draft: Self = serde_json::from_str(raw_json).map_err(|error| {
            LlmError::InvalidResponse(format!(
                "JSON des questions non conforme : {}",
                super::model_json_error(&error)
            ))
        })?;
        // `dropped` est produit par Nemo seul : ce que le modèle y met est ignoré.
        draft.dropped.clear();
        strip_invisible_question_text(&mut draft.questions);
        normalize_generated_option_keys(&mut draft.questions);
        normalize_generated_option_texts(&mut draft.questions);
        draft.retain_valid_questions(digest_items, allowed_topic_ids, max_questions)?;
        draft.validate(digest_items, allowed_topic_ids, max_questions)?;
        Ok(draft)
    }

    /// Écarte chaque question qui ne respecte pas le contrat, avec une trace du motif. Les
    /// contrôles du lot entier (version, nombre) restent bloquants.
    fn retain_valid_questions(
        &mut self,
        digest_items: &[DigestItem],
        allowed_topic_ids: &[String],
        max_questions: usize,
    ) -> Result<(), LlmError> {
        self.validate_batch_header(max_questions)?;
        let results = self.question_results(digest_items, allowed_topic_ids);
        if results.iter().all(Result::is_ok) {
            return Ok(());
        }
        let mut results = results.into_iter();
        let mut causes = Vec::new();
        self.questions.retain(|_| match results.next() {
            Some(Err(error)) => {
                tracing::warn!(%error, "question générée invalide écartée");
                causes.push(super::dropped_cause(&error));
                false
            }
            _ => true,
        });
        tracing::warn!(dropped = causes.len(), "questions générées : questions invalides écartées");
        self.dropped.extend(causes);
        Ok(())
    }

    fn validate_batch_header(&self, max_questions: usize) -> Result<(), LlmError> {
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
        Ok(())
    }

    pub fn validate(
        &self,
        digest_items: &[DigestItem],
        allowed_topic_ids: &[String],
        max_questions: usize,
    ) -> Result<(), LlmError> {
        self.validate_batch_header(max_questions)?;
        self.question_results(digest_items, allowed_topic_ids).into_iter().collect()
    }

    /// Résultat du contrôle de chaque question, dans l'ordre. Une question rejetée ne réserve
    /// ni son énoncé ni ses éléments du digest : seules les questions valides s'excluent entre
    /// elles.
    fn question_results(
        &self,
        digest_items: &[DigestItem],
        allowed_topic_ids: &[String],
    ) -> Vec<Result<(), LlmError>> {
        let items = digest_items
            .iter()
            .map(|item| (item.id.as_str(), item))
            .collect::<std::collections::HashMap<_, _>>();
        let allowed_topics = allowed_topic_ids.iter().map(String::as_str).collect::<HashSet<_>>();
        let mut used_source_items = HashSet::new();
        let mut prompts = HashSet::new();
        self.questions
            .iter()
            .enumerate()
            .map(|(index, question)| {
                validate_question(
                    index + 1,
                    question,
                    &items,
                    &allowed_topics,
                    &mut used_source_items,
                    &mut prompts,
                )
            })
            .collect()
    }
}

/// Retire des textes écrits par le modèle (énoncé, explication, choix) les caractères
/// invisibles : un trait d'union conditionnel copié d'un PDF ne fait pas perdre la réponse.
/// Les caractères de contrôle restent refusés par la validation.
fn strip_invisible_question_text(questions: &mut [QuestionDraftProposal]) {
    for question in questions {
        question.prompt = nemo_domain::strip_invisible_format(&question.prompt);
        question.explanation = nemo_domain::strip_invisible_format(&question.explanation);
        for option in &mut question.options {
            option.text = nemo_domain::strip_invisible_format(&option.text);
        }
    }
}

fn validate_question<'a>(
    question_number: usize,
    question: &'a QuestionDraftProposal,
    items: &std::collections::HashMap<&str, &DigestItem>,
    allowed_topics: &HashSet<&str>,
    used_source_items: &mut HashSet<&'a str>,
    prompts: &mut HashSet<String>,
) -> Result<(), LlmError> {
    let invalid = |message: String| Err(LlmError::InvalidResponse(message));
    if !matches!(question.question_type.as_str(), "single_choice" | "multi_select" | "true_false") {
        return invalid(format!("type de question invalide dans la question {question_number}"));
    }
    if question.prompt.trim().is_empty() {
        return invalid(format!("énoncé vide dans la question {question_number}"));
    }
    if question.prompt.chars().count() > MAX_PROMPT_CHARS {
        return invalid(format!(
            "énoncé de la question {question_number} trop long (maximum {MAX_PROMPT_CHARS} caractères)"
        ));
    }
    if nemo_domain::has_disallowed_text_char(&question.prompt, true) {
        return invalid(format!(
            "énoncé de la question {question_number} : caractère de contrôle ou invisible interdit"
        ));
    }
    if question.explanation.trim().is_empty() {
        return invalid(format!("explication vide dans la question {question_number}"));
    }
    if question.explanation.chars().count() > MAX_EXPLANATION_CHARS {
        return invalid(format!(
            "explication de la question {question_number} trop longue (maximum {MAX_EXPLANATION_CHARS} caractères)"
        ));
    }
    if nemo_domain::has_disallowed_text_char(&question.explanation, true) {
        return invalid(format!(
            "explication de la question {question_number} : caractère de contrôle ou invisible interdit"
        ));
    }
    let normalized_prompt = normalize_prompt(&question.prompt);
    if normalized_prompt.is_empty() || prompts.contains(&normalized_prompt) {
        return invalid(format!("énoncé vide ou répété dans la question {question_number}"));
    }

    if !(2..=8).contains(&question.options.len()) {
        return invalid(format!("la question {question_number} doit avoir de deux à huit choix"));
    }
    let mut keys = HashSet::new();
    let mut correct_count = 0_usize;
    for option in &question.options {
        if !is_valid_option_key(&option.key) || !keys.insert(option.key.to_ascii_lowercase()) {
            return invalid(format!(
                "clé de choix invalide ou répétée dans la question {question_number}"
            ));
        }
        if option.text.trim().is_empty()
            || option.text.chars().count() > MAX_OPTION_CHARS
            || nemo_domain::has_disallowed_text_char(&option.text, false)
        {
            return invalid(format!(
                "texte d'un choix vide, trop long (maximum {MAX_OPTION_CHARS} caractères) ou avec \
                 un caractère interdit dans la question {question_number}"
            ));
        }
        correct_count += usize::from(option.is_correct);
    }
    match question.question_type.as_str() {
        "single_choice" if correct_count != 1 => {
            return invalid(format!(
                "single_choice exige une seule bonne réponse (question {question_number})"
            ));
        }
        "multi_select" if correct_count == 0 => {
            return invalid(format!(
                "multi_select exige au moins une bonne réponse (question {question_number})"
            ));
        }
        "true_false"
            if question.options.len() != 2
                || correct_count != 1
                || !keys.contains("true")
                || !keys.contains("false") =>
        {
            return invalid(format!(
                "true_false exige les choix true/false et une seule bonne réponse (question {question_number})"
            ));
        }
        _ => {}
    }

    if question.topic_ids.is_empty() {
        return invalid(format!("la question {question_number} doit référencer au moins un topic"));
    }
    if question.topic_ids.len() > MAX_TOPIC_IDS_PER_QUESTION {
        return invalid(format!(
            "la question {question_number} référence trop de topics (maximum {MAX_TOPIC_IDS_PER_QUESTION})"
        ));
    }
    let mut question_topics = HashSet::new();
    if question.topic_ids.iter().any(|topic_id| {
        !allowed_topics.contains(topic_id.as_str()) || !question_topics.insert(topic_id.as_str())
    }) {
        return invalid(format!(
            "topic absent du périmètre ou répété dans la question {question_number}"
        ));
    }

    if question.source_item_ids.is_empty()
        || question.source_item_ids.len() > MAX_SOURCE_ITEMS_PER_QUESTION
    {
        return invalid(format!(
            "la question {question_number} doit référencer entre 1 et {MAX_SOURCE_ITEMS_PER_QUESTION} éléments du digest"
        ));
    }
    let mut source_evidence = Vec::new();
    let mut question_sources = HashSet::new();
    for item_id in &question.source_item_ids {
        let Some(item) = items.get(item_id.as_str()) else {
            return invalid(format!("élément digest inconnu dans la question {question_number}"));
        };
        if !question_sources.insert(item_id.as_str())
            || used_source_items.contains(item_id.as_str())
        {
            return invalid(format!(
                "élément digest associé à plusieurs questions (question {question_number})"
            ));
        }
        source_evidence.extend(item.evidence.iter());
    }
    if question.evidence.is_empty() || question.evidence.len() > 16 {
        return invalid(format!("la question {question_number} doit avoir entre 1 et 16 preuves"));
    }
    let mut evidence_seen = Vec::new();
    for evidence in &question.evidence {
        if !source_evidence.contains(&evidence) || evidence_seen.contains(&evidence) {
            return invalid(format!(
                "preuve absente du digest ou répétée dans la question {question_number}"
            ));
        }
        evidence_seen.push(evidence);
    }
    prompts.insert(normalized_prompt);
    used_source_items.extend(question.source_item_ids.iter().map(String::as_str));
    Ok(())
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

fn normalize_generated_option_texts(questions: &mut [QuestionDraftProposal]) {
    for option in questions.iter_mut().flat_map(|question| question.options.iter_mut()) {
        option.text = super::single_line_option_text(&option.text);
    }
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
