use super::*;

/// Type de question autorisé dans le moteur de quiz v1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionType {
    SingleChoice,
    MultiSelect,
    TrueFalse,
}

impl QuestionType {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SingleChoice => "single_choice",
            Self::MultiSelect => "multi_select",
            Self::TrueFalse => "true_false",
        }
    }
}

impl fmt::Display for QuestionType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for QuestionType {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "single_choice" => Ok(Self::SingleChoice),
            "multi_select" => Ok(Self::MultiSelect),
            "true_false" => Ok(Self::TrueFalse),
            _ => Err(DomainError::invalid_field("question.type", value)),
        }
    }
}

/// Option de réponse immuable d'une version de question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionOption {
    pub key: String,
    pub text: String,
    pub is_correct: bool,
}

impl QuestionOption {
    pub fn new(
        key: impl Into<String>,
        text: impl Into<String>,
        is_correct: bool,
    ) -> Result<Self, DomainError> {
        let key = non_empty("question.option.key", key.into(), 24)?;
        if !key.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        }) {
            return Err(DomainError::invalid_field(
                "question.option.key",
                "utilisez des caractères ASCII minuscules, chiffres, _ ou -",
            ));
        }
        let text = non_empty("question.option.text", text.into(), 1_000)?;
        Ok(Self { key, text, is_correct })
    }
}

/// Preuve stable vers une ressource du cours : page PDF ou intervalle audio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionEvidence {
    pub material_id: MaterialId,
    pub page_number: Option<u32>,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub quote_or_excerpt: Option<String>,
}

impl QuestionEvidence {
    pub fn new(
        material_id: MaterialId,
        page_number: Option<u32>,
        start_ms: Option<u64>,
        end_ms: Option<u64>,
        quote_or_excerpt: Option<String>,
    ) -> Result<Self, DomainError> {
        let valid_position = match (page_number, start_ms, end_ms) {
            (Some(page), None, None) => page > 0,
            (None, Some(start), Some(end)) => start < end,
            _ => false,
        };
        let quote_or_excerpt = quote_or_excerpt
            .map(|value| non_empty("question.evidence.quote_or_excerpt", value, 2_000))
            .transpose()?;
        if start_ms.is_some_and(|value| value > i64::MAX as u64)
            || end_ms.is_some_and(|value| value > i64::MAX as u64)
        {
            return Err(DomainError::invalid_field(
                "question.evidence.position",
                "position temporelle hors des limites de stockage",
            ));
        }
        if !valid_position {
            return Err(DomainError::invalid_field(
                "question.evidence.position",
                "une page strictement positive ou un intervalle temporel valide est requis",
            ));
        }
        Ok(Self { material_id, page_number, start_ms, end_ms, quote_or_excerpt })
    }
}

/// Contenu métier validé d'une question ; une version ultérieure crée un nouvel objet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionPayload {
    pub question_type: QuestionType,
    pub prompt: String,
    pub options: Vec<QuestionOption>,
    pub correct_option_ids: Vec<String>,
    pub explanation: String,
    pub topic_ids: Vec<crate::TopicId>,
    pub evidence: Vec<QuestionEvidence>,
}

impl QuestionPayload {
    pub fn new(
        question_type: QuestionType,
        prompt: impl Into<String>,
        options: Vec<QuestionOption>,
        explanation: impl Into<String>,
        topic_ids: Vec<crate::TopicId>,
        evidence: Vec<QuestionEvidence>,
    ) -> Result<Self, DomainError> {
        let prompt = non_empty("question.prompt", prompt.into(), 4_000)?;
        let explanation = non_empty("question.explanation", explanation.into(), 4_000)?;
        if !(2..=8).contains(&options.len()) {
            return Err(DomainError::invalid_field(
                "question.options",
                "deux à huit options sont requises",
            ));
        }
        let mut option_keys = std::collections::HashSet::with_capacity(options.len());
        for option in &options {
            QuestionOption::new(option.key.clone(), option.text.clone(), option.is_correct)?;
            if !option_keys.insert(option.key.to_ascii_lowercase()) {
                return Err(DomainError::invalid_field(
                    "question.options",
                    "les clés d'options doivent être uniques",
                ));
            }
        }
        let correct_count = options.iter().filter(|option| option.is_correct).count();
        match question_type {
            QuestionType::SingleChoice if correct_count != 1 => {
                return Err(DomainError::invalid_field(
                    "question.correct_options",
                    "single_choice exige exactement une bonne réponse",
                ));
            }
            QuestionType::MultiSelect if correct_count == 0 => {
                return Err(DomainError::invalid_field(
                    "question.correct_options",
                    "multi_select exige au moins une bonne réponse",
                ));
            }
            QuestionType::TrueFalse
                if options.len() != 2
                    || correct_count != 1
                    || !option_keys.contains("true")
                    || !option_keys.contains("false") =>
            {
                return Err(DomainError::invalid_field(
                    "question.true_false",
                    "true_false exige les clés true et false avec exactement une bonne réponse",
                ));
            }
            _ => {}
        }
        if evidence.is_empty() || evidence.len() > 16 {
            return Err(DomainError::invalid_field(
                "question.evidence",
                "une à seize preuves sont requises",
            ));
        }
        let mut evidence_keys = std::collections::HashSet::with_capacity(evidence.len());
        for proof in &evidence {
            QuestionEvidence::new(
                proof.material_id,
                proof.page_number,
                proof.start_ms,
                proof.end_ms,
                proof.quote_or_excerpt.clone(),
            )?;
            let key = (proof.material_id, proof.page_number, proof.start_ms, proof.end_ms);
            if !evidence_keys.insert(key) {
                return Err(DomainError::invalid_field(
                    "question.evidence",
                    "une preuve ne peut pas être répétée",
                ));
            }
        }
        if topic_ids.is_empty() || topic_ids.len() > 64 {
            return Err(DomainError::invalid_field(
                "question.topic_ids",
                "une à 64 notions sont requises",
            ));
        }
        let mut unique_topics = std::collections::HashSet::with_capacity(topic_ids.len());
        if topic_ids.iter().any(|topic_id| !unique_topics.insert(*topic_id)) {
            return Err(DomainError::invalid_field(
                "question.topic_ids",
                "les notions doivent être uniques",
            ));
        }
        let correct_option_ids = options
            .iter()
            .filter(|option| option.is_correct)
            .map(|option| option.key.clone())
            .collect();
        Ok(Self {
            question_type,
            prompt,
            options,
            correct_option_ids,
            explanation,
            topic_ids,
            evidence,
        })
    }

    /// Revalide aussi les payloads désérialisés, dont les champs publics peuvent avoir contourné `new`.
    pub fn validate(&self) -> Result<(), DomainError> {
        let rebuilt = Self::new(
            self.question_type,
            self.prompt.clone(),
            self.options.clone(),
            self.explanation.clone(),
            self.topic_ids.clone(),
            self.evidence.clone(),
        )?;
        if rebuilt.correct_option_ids != self.correct_option_ids {
            return Err(DomainError::invalid_field(
                "question.correct_option_ids",
                "ne correspond pas aux options marquées comme correctes",
            ));
        }
        Ok(())
    }
}

/// État global de la question (indépendant de l'état de ses versions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionState {
    Draft,
    Active,
    Disabled,
    Archived,
}

impl QuestionState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Active => "active",
            Self::Disabled => "disabled",
            Self::Archived => "archived",
        }
    }
}

impl fmt::Display for QuestionState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for QuestionState {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "draft" => Ok(Self::Draft),
            "active" => Ok(Self::Active),
            "disabled" => Ok(Self::Disabled),
            "archived" => Ok(Self::Archived),
            _ => Err(DomainError::invalid_field("question.state", value)),
        }
    }
}

/// État de revue d'une version immuable de question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionVersionState {
    Draft,
    PendingReview,
    Approved,
    Rejected,
    Archived,
}

impl QuestionVersionState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::PendingReview => "pending_review",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Archived => "archived",
        }
    }

    #[must_use]
    pub const fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Draft, Self::PendingReview)
                | (Self::Draft, Self::Rejected)
                | (Self::Draft, Self::Archived)
                | (Self::PendingReview, Self::Approved)
                | (Self::PendingReview, Self::Rejected)
                | (Self::PendingReview, Self::Archived)
                | (Self::Approved, Self::Archived)
                | (Self::Rejected, Self::Archived)
        )
    }
}

impl fmt::Display for QuestionVersionState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for QuestionVersionState {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "draft" => Ok(Self::Draft),
            "pending_review" => Ok(Self::PendingReview),
            "approved" => Ok(Self::Approved),
            "rejected" => Ok(Self::Rejected),
            "archived" => Ok(Self::Archived),
            _ => Err(DomainError::invalid_field("question_version.state", value)),
        }
    }
}

/// Question durable, avec un pointeur facultatif vers sa version active.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuizQuestion {
    pub id: crate::QuestionId,
    pub course_id: CourseId,
    pub question_type: QuestionType,
    pub active_version_id: Option<crate::QuestionVersionId>,
    pub state: QuestionState,
    pub created_at: DateTime<Utc>,
}

/// Version immuable du contenu d'une question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionVersion {
    pub id: crate::QuestionVersionId,
    pub question_id: crate::QuestionId,
    pub version_no: u32,
    pub payload: QuestionPayload,
    pub state: QuestionVersionState,
    pub created_at: DateTime<Utc>,
    pub approved_at: Option<DateTime<Utc>>,
}

/// Décision humaine appliquée à une ou plusieurs versions de question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionVersionReviewActionKind {
    Approve,
    Reject,
}

/// Action de revue d'une version ; les décisions groupées sont persistées atomiquement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionVersionReviewAction {
    pub version_id: crate::QuestionVersionId,
    pub action: QuestionVersionReviewActionKind,
}

impl QuestionVersion {
    pub fn draft(
        question_id: crate::QuestionId,
        version_no: u32,
        payload: QuestionPayload,
    ) -> Result<Self, DomainError> {
        if version_no == 0 {
            return Err(DomainError::invalid_field(
                "question_version.version_no",
                "doit être strictement positif",
            ));
        }
        payload.validate()?;
        Ok(Self {
            id: crate::QuestionVersionId::new(),
            question_id,
            version_no,
            payload,
            state: QuestionVersionState::Draft,
            created_at: Utc::now(),
            approved_at: None,
        })
    }

    pub fn transition_to(&mut self, next: QuestionVersionState) -> Result<(), DomainError> {
        if self.state == next {
            return Ok(());
        }
        if !self.state.can_transition_to(next) {
            return Err(DomainError::InvalidTransition {
                entity: "question_version",
                from: self.state.to_string(),
                to: next.to_string(),
            });
        }
        let was_approved = self.state == QuestionVersionState::Approved;
        self.state = next;
        if next == QuestionVersionState::Approved {
            self.approved_at = Some(Utc::now());
        } else if !(was_approved && next == QuestionVersionState::Archived) {
            self.approved_at = None;
        }
        Ok(())
    }
}
