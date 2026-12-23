use super::*;

/// Type de question autorisé dans le moteur de quiz v1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionType {
    SingleChoice,
    MultiSelect,
    TrueFalse,
    OpenQuestion,
}

impl QuestionType {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SingleChoice => "single_choice",
            Self::MultiSelect => "multi_select",
            Self::TrueFalse => "true_false",
            Self::OpenQuestion => "open_question",
        }
    }

    /// Libellé français du type de question.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::SingleChoice => "choix unique",
            Self::MultiSelect => "choix multiples",
            Self::TrueFalse => "vrai ou faux",
            Self::OpenQuestion => "question ouverte",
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
            "open_question" => Ok(Self::OpenQuestion),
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
    #[serde(default)]
    pub is_correct: Option<bool>,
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
                "utilise des caractères ASCII minuscules, chiffres, _ ou -",
            ));
        }
        let text = non_empty_multiline("question.option.text", text.into(), 1_000)?;
        Ok(Self { key, text, is_correct: Some(is_correct) })
    }

    /// Revalide une option déjà enregistrée : même structure que `new`, sans refuser les
    /// caractères que les versions précédentes acceptaient dans le texte.
    fn check_stored(&self) -> Result<Self, DomainError> {
        let strict = Self::new(self.key.clone(), "x", false)?;
        let text = non_empty_stored_multiline("question.option.text", self.text.clone(), 1_000)?;
        Ok(Self { key: strict.key, text, is_correct: self.is_correct })
    }

    pub fn from_source(
        key: impl Into<String>,
        text: impl Into<String>,
        is_correct: Option<bool>,
    ) -> Result<Self, DomainError> {
        let mut option = Self::new(key, text, is_correct.unwrap_or(false))?;
        option.is_correct = is_correct;
        Ok(option)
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_revision_id: Option<String>,
}

/// Une page à partir de 1, ou un intervalle audio dont la fin suit le début, jamais les deux.
fn position_is_valid(page_number: Option<u32>, start_ms: Option<u64>, end_ms: Option<u64>) -> bool {
    match (page_number, start_ms, end_ms) {
        (Some(page), None, None) => page > 0,
        (None, Some(start), Some(end)) => start < end,
        _ => false,
    }
}

impl QuestionEvidence {
    pub fn new(
        material_id: MaterialId,
        page_number: Option<u32>,
        start_ms: Option<u64>,
        end_ms: Option<u64>,
        quote_or_excerpt: Option<String>,
    ) -> Result<Self, DomainError> {
        let quote_or_excerpt = quote_or_excerpt
            .map(|value| non_empty_multiline("question.evidence.quote_or_excerpt", value, 2_000))
            .transpose()?;
        // Une saisie nouvelle ne garde pas une position incohérente (page 0, intervalle
        // inversé ou vide, page et temps mêlés) sous prétexte qu'un extrait l'accompagne ;
        // seul l'extrait sans aucune position reste permis ici. Les preuves déjà
        // enregistrées passent par `check_stored`, qui ne durcit rien.
        let has_any_position = page_number.is_some() || start_ms.is_some() || end_ms.is_some();
        if has_any_position && !position_is_valid(page_number, start_ms, end_ms) {
            return Err(DomainError::invalid_field(
                "question.evidence.position",
                "une preuve désigne soit une page (à partir de 1), soit un intervalle audio dont la fin suit le début",
            ));
        }
        Self::build(material_id, page_number, start_ms, end_ms, quote_or_excerpt)
    }

    fn build(
        material_id: MaterialId,
        page_number: Option<u32>,
        start_ms: Option<u64>,
        end_ms: Option<u64>,
        quote_or_excerpt: Option<String>,
    ) -> Result<Self, DomainError> {
        let valid_position = position_is_valid(page_number, start_ms, end_ms);
        if start_ms.is_some_and(|value| value > i64::MAX as u64)
            || end_ms.is_some_and(|value| value > i64::MAX as u64)
        {
            return Err(DomainError::invalid_field(
                "question.evidence.position",
                "position temporelle hors des limites de stockage",
            ));
        }
        if !valid_position && quote_or_excerpt.is_none() {
            return Err(DomainError::invalid_field(
                "question.evidence.position",
                "une page, un intervalle temporel valide ou un extrait exact est requis",
            ));
        }
        Ok(Self {
            material_id,
            page_number,
            start_ms,
            end_ms,
            quote_or_excerpt,
            source_revision_id: None,
        })
    }

    pub fn source_extracted(
        material_id: MaterialId,
        page_number: Option<u32>,
        start_ms: Option<u64>,
        end_ms: Option<u64>,
        quote_or_excerpt: Option<String>,
        source_revision_id: Option<String>,
    ) -> Result<Self, DomainError> {
        let evidence = Self::new(material_id, page_number, start_ms, end_ms, quote_or_excerpt)?;
        evidence.finish_source(source_revision_id)
    }

    /// Revalide une preuve déjà enregistrée, sans refuser les caractères que les versions
    /// précédentes acceptaient dans l'extrait.
    fn check_stored(&self) -> Result<Self, DomainError> {
        let quote = self
            .quote_or_excerpt
            .clone()
            .map(|value| {
                non_empty_stored_multiline("question.evidence.quote_or_excerpt", value, 2_000)
            })
            .transpose()?;
        let evidence =
            Self::build(self.material_id, self.page_number, self.start_ms, self.end_ms, quote)?;
        evidence.finish_source(self.source_revision_id.clone())
    }

    fn finish_source(self, source_revision_id: Option<String>) -> Result<Self, DomainError> {
        let evidence = self;
        let (page_number, start_ms, end_ms) =
            (evidence.page_number, evidence.start_ms, evidence.end_ms);
        let has_position = position_is_valid(page_number, start_ms, end_ms);
        if !has_position && evidence.quote_or_excerpt.is_none() {
            return Err(DomainError::invalid_field(
                "question.evidence",
                "un extrait exact est requis sans page ni intervalle temporel",
            ));
        }
        let source_revision_id = source_revision_id
            .map(|value| non_empty("question.evidence.source_revision_id", value, 128))
            .transpose()?;
        Ok(Self { source_revision_id, ..evidence })
    }
}

/// Origine de la question, distincte de son état de revue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionOrigin {
    #[default]
    UserAuthored,
    GeneratedFromDigest,
    SourceExtracted,
}

impl QuestionOrigin {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UserAuthored => "user_authored",
            Self::GeneratedFromDigest => "generated_from_digest",
            Self::SourceExtracted => "source_extracted",
        }
    }

    /// Libellé français de l'origine.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::UserAuthored => "rédigée par toi",
            Self::GeneratedFromDigest => "générée depuis un digest",
            Self::SourceExtracted => "extraite de la source",
        }
    }
}

/// Indique si une réponse exploitable est disponible pour cette version.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionAnswerStatus {
    #[default]
    Available,
    NotInSource,
}

impl QuestionAnswerStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::NotInSource => "not_in_source",
        }
    }

    /// Libellé français de la disponibilité de la réponse.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Available => "disponible",
            Self::NotInSource => "absente de la source",
        }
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
    #[serde(default)]
    pub explanation: Option<String>,
    pub topic_ids: Vec<crate::TopicId>,
    pub evidence: Vec<QuestionEvidence>,
    #[serde(default)]
    pub origin: QuestionOrigin,
    #[serde(default)]
    pub answer_status: QuestionAnswerStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_answer: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_run_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_fingerprint: Option<String>,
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
        let prompt = non_empty_multiline("question.prompt", prompt.into(), 4_000)?;
        let explanation = non_empty_multiline("question.explanation", explanation.into(), 4_000)?;
        let mut payload = Self {
            question_type,
            prompt,
            options,
            correct_option_ids: Vec::new(),
            explanation: Some(explanation),
            topic_ids,
            evidence,
            origin: QuestionOrigin::UserAuthored,
            answer_status: QuestionAnswerStatus::Available,
            expected_answer: None,
            source_run_ids: Vec::new(),
            source_fingerprint: None,
        };
        payload.correct_option_ids = payload.derived_correct_option_ids();
        payload.validate_new()?;
        if !payload.is_gradable() {
            return Err(DomainError::invalid_field(
                "question",
                "une question de quiz doit être corrigible",
            ));
        }
        Ok(payload)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn source_extracted(
        question_type: QuestionType,
        prompt: impl Into<String>,
        options: Vec<QuestionOption>,
        answer_status: QuestionAnswerStatus,
        expected_answer: Option<String>,
        explanation: Option<String>,
        topic_ids: Vec<crate::TopicId>,
        evidence: Vec<QuestionEvidence>,
        source_run_id: impl Into<String>,
        source_fingerprint: impl Into<String>,
    ) -> Result<Self, DomainError> {
        let source_run_id = non_empty("question.source_run_id", source_run_id.into(), 128)?;
        let source_fingerprint =
            non_empty("question.source_fingerprint", source_fingerprint.into(), 128)?;
        let mut payload = Self {
            question_type,
            prompt: prompt.into(),
            options,
            correct_option_ids: Vec::new(),
            explanation,
            topic_ids,
            evidence,
            origin: QuestionOrigin::SourceExtracted,
            answer_status,
            expected_answer,
            source_run_ids: vec![source_run_id],
            source_fingerprint: Some(source_fingerprint),
        };
        payload.correct_option_ids = payload.derived_correct_option_ids();
        payload.validate_new()?;
        Ok(payload)
    }

    pub fn with_origin(mut self, origin: QuestionOrigin) -> Result<Self, DomainError> {
        self.origin = origin;
        self.validate()?;
        Ok(self)
    }

    fn derived_correct_option_ids(&self) -> Vec<String> {
        self.options
            .iter()
            .filter(|option| option.is_correct == Some(true))
            .map(|option| option.key.clone())
            .collect()
    }

    /// Première règle d'un QCM rédigé ou généré que la question viole, dite avec le nombre
    /// trouvé pour que l'auteur sache quoi corriger.
    fn authored_rule_problem(&self) -> Option<String> {
        if self.answer_status != QuestionAnswerStatus::Available {
            return Some(
                "une question rédigée ou générée doit avoir une réponse disponible".to_owned(),
            );
        }
        if self.expected_answer.is_some() {
            return Some(
                "une question rédigée ou générée ne porte pas de réponse attendue libre ; la bonne réponse se marque dans les options".to_owned(),
            );
        }
        if self.topic_ids.is_empty() {
            return Some("au moins une notion est requise (`topic_ids`)".to_owned());
        }
        if !self.is_gradable() {
            let kind = self.question_type.as_str();
            let count = self.options.len();
            let correct =
                self.options.iter().filter(|option| option.is_correct == Some(true)).count();
            let unmarked = self.options.iter().any(|option| option.is_correct.is_none());
            return Some(match self.question_type {
                QuestionType::OpenQuestion => {
                    "une question ouverte ne peut pas être rédigée ni générée : elle n'est pas corrigeable automatiquement".to_owned()
                }
                _ if unmarked => format!(
                    "{kind} : chaque option doit porter `is_correct` (vrai ou faux)"
                ),
                QuestionType::TrueFalse
                    if count != 2
                        || !self.options.iter().any(|option| option.key == "true")
                        || !self.options.iter().any(|option| option.key == "false") =>
                {
                    format!(
                        "true_false : deux options exactement, de clés `true` et `false` ({count} option(s) trouvée(s))"
                    )
                }
                _ if !(2..=8).contains(&count) => {
                    format!("{kind} : de 2 à 8 options sont requises ({count} trouvée(s))")
                }
                QuestionType::MultiSelect => {
                    "multi_select : au moins une option correcte, aucune trouvée".to_owned()
                }
                _ => format!("{kind} : exactement une option correcte, {correct} trouvée(s)"),
            });
        }
        None
    }

    #[must_use]
    pub fn is_gradable(&self) -> bool {
        if self.answer_status != QuestionAnswerStatus::Available {
            return false;
        }
        let correct_count =
            self.options.iter().filter(|option| option.is_correct == Some(true)).count();
        match self.question_type {
            QuestionType::SingleChoice => {
                (2..=8).contains(&self.options.len())
                    && self.options.iter().all(|option| option.is_correct.is_some())
                    && correct_count == 1
            }
            QuestionType::MultiSelect => {
                (2..=8).contains(&self.options.len())
                    && self.options.iter().all(|option| option.is_correct.is_some())
                    && correct_count > 0
            }
            QuestionType::TrueFalse => {
                self.options.len() == 2
                    && self.options.iter().all(|option| option.is_correct.is_some())
                    && correct_count == 1
                    && self.options.iter().any(|option| option.key == "true")
                    && self.options.iter().any(|option| option.key == "false")
            }
            QuestionType::OpenQuestion => false,
        }
    }

    fn validate_common(&self) -> Result<(), DomainError> {
        non_empty_stored_multiline("question.prompt", self.prompt.clone(), 4_000)?;
        if self.options.len() > 8 {
            return Err(DomainError::invalid_field(
                "question.options",
                "huit options au maximum sont autorisées",
            ));
        }
        let mut option_keys = std::collections::HashSet::with_capacity(self.options.len());
        for option in &self.options {
            let checked = option.check_stored()?;
            if checked.key != option.key || !option_keys.insert(option.key.to_ascii_lowercase()) {
                return Err(DomainError::invalid_field(
                    "question.options",
                    "les clés d'options doivent être uniques",
                ));
            }
        }
        if let Some(explanation) = &self.explanation {
            non_empty_stored_multiline("question.explanation", explanation.clone(), 4_000)?;
        }
        if let Some(answer) = &self.expected_answer {
            non_empty_stored_multiline("question.expected_answer", answer.clone(), 4_000)?;
        }
        if self.evidence.is_empty() || self.evidence.len() > 16 {
            return Err(DomainError::invalid_field(
                "question.evidence",
                "une à seize preuves sont requises",
            ));
        }
        let mut evidence_keys = std::collections::HashSet::with_capacity(self.evidence.len());
        for proof in &self.evidence {
            proof.check_stored()?;
            let key = (
                proof.material_id,
                proof.page_number,
                proof.start_ms,
                proof.end_ms,
                proof.quote_or_excerpt.as_deref(),
            );
            if !evidence_keys.insert(key) {
                return Err(DomainError::invalid_field(
                    "question.evidence",
                    "une preuve ne peut pas être répétée",
                ));
            }
        }
        if self.topic_ids.len() > 64 {
            return Err(DomainError::invalid_field(
                "question.topic_ids",
                "64 notions au maximum sont autorisées",
            ));
        }
        let mut unique_topics = std::collections::HashSet::with_capacity(self.topic_ids.len());
        if self.topic_ids.iter().any(|topic_id| !unique_topics.insert(*topic_id)) {
            return Err(DomainError::invalid_field(
                "question.topic_ids",
                "les notions doivent être uniques",
            ));
        }
        let mut run_ids = std::collections::HashSet::with_capacity(self.source_run_ids.len());
        if self.source_run_ids.len() > 16
            || self.source_run_ids.iter().any(|run_id| {
                run_id.trim().is_empty() || run_id.len() > 128 || !run_ids.insert(run_id.as_str())
            })
        {
            return Err(DomainError::invalid_field(
                "question.source_run_ids",
                "les runs sources doivent être non vides, uniques et limités",
            ));
        }
        Ok(())
    }

    /// Validation d'une saisie nouvelle : la structure de `validate` plus le refus des
    /// caractères de contrôle et invisibles. `validate` seule sert à relire des données
    /// enregistrées, que les versions précédentes acceptaient.
    pub fn validate_new(&self) -> Result<(), DomainError> {
        self.validate()?;
        non_empty_multiline("question.prompt", self.prompt.clone(), 4_000)?;
        for option in &self.options {
            non_empty_multiline("question.option.text", option.text.clone(), 1_000)?;
        }
        if let Some(explanation) = &self.explanation {
            non_empty_multiline("question.explanation", explanation.clone(), 4_000)?;
        }
        if let Some(answer) = &self.expected_answer {
            non_empty_multiline("question.expected_answer", answer.clone(), 4_000)?;
        }
        for proof in &self.evidence {
            if let Some(quote) = &proof.quote_or_excerpt {
                non_empty_multiline("question.evidence.quote_or_excerpt", quote.clone(), 2_000)?;
            }
            // Un extrait seul n'est permis que pour une question extraite d'une source ;
            // une question rédigée ou générée désigne une page ou un intervalle audio.
            if self.origin != QuestionOrigin::SourceExtracted
                && !position_is_valid(proof.page_number, proof.start_ms, proof.end_ms)
            {
                return Err(DomainError::invalid_field(
                    "question.evidence",
                    "chaque preuve désigne une page (`page_number`, à partir de 1) ou un intervalle audio (`start_ms` et `end_ms`) ; l'extrait seul ne suffit pas",
                ));
            }
        }
        Ok(())
    }

    /// Revalide aussi les payloads désérialisés, dont les champs publics peuvent avoir contourné `new`.
    pub fn validate(&self) -> Result<(), DomainError> {
        self.validate_common()?;
        let has_source_runs = !self.source_run_ids.is_empty();
        let has_source_fingerprint = self.source_fingerprint.is_some();
        if has_source_runs != has_source_fingerprint {
            return Err(DomainError::invalid_field(
                "question.source",
                "les références de run et l'empreinte source doivent être présentes ensemble",
            ));
        }
        if self.origin != QuestionOrigin::SourceExtracted {
            if let Some(rule) = self.authored_rule_problem() {
                return Err(DomainError::invalid_field("question", rule));
            }
        } else {
            if self.source_run_ids.is_empty()
                || self.source_fingerprint.as_deref().is_none_or(str::is_empty)
            {
                return Err(DomainError::invalid_field(
                    "question.source",
                    "une question extraite doit référencer un run et une empreinte",
                ));
            }
            match self.question_type {
                QuestionType::OpenQuestion if !self.options.is_empty() => {
                    return Err(DomainError::invalid_field(
                        "question.options",
                        "une question ouverte ne doit pas contenir d'options",
                    ));
                }
                QuestionType::OpenQuestion => {}
                _ if !(2..=8).contains(&self.options.len()) => {
                    return Err(DomainError::invalid_field(
                        "question.options",
                        "une question à choix doit contenir de deux à huit options",
                    ));
                }
                _ => {}
            }
            match self.answer_status {
                QuestionAnswerStatus::NotInSource => {
                    if self.expected_answer.is_some()
                        || self.explanation.is_some()
                        || self.options.iter().any(|option| option.is_correct.is_some())
                        || !self.correct_option_ids.is_empty()
                    {
                        return Err(DomainError::invalid_field(
                            "question.answer_status",
                            "une réponse absente de la source ne peut avoir de corrigé",
                        ));
                    }
                }
                QuestionAnswerStatus::Available => match self.question_type {
                    QuestionType::OpenQuestion if self.expected_answer.is_none() => {
                        return Err(DomainError::invalid_field(
                            "question.expected_answer",
                            "une réponse présente pour une question ouverte doit être conservée",
                        ));
                    }
                    QuestionType::OpenQuestion => {}
                    _ if !self.is_gradable() => {
                        return Err(DomainError::invalid_field(
                            "question.options",
                            "les réponses des choix doivent être présentes et cohérentes",
                        ));
                    }
                    _ => {}
                },
            }
        }
        let derived = self.derived_correct_option_ids();
        if derived != self.correct_option_ids {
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

    /// Libellé français de l'état de la question.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Draft => "brouillon",
            Self::Active => "active",
            Self::Disabled => "désactivée",
            Self::Archived => "archivée",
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

    /// Libellé français de l'état de la version.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Draft => "brouillon",
            Self::PendingReview => "en attente de revue",
            Self::Approved => "approuvée",
            Self::Rejected => "rejetée",
            Self::Archived => "archivée",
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
