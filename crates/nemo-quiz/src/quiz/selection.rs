use super::*;

/// Nombre de questions proposé par défaut à la CLI.
#[must_use]
pub fn default_quiz_count() -> usize {
    nemo_config::defaults().quiz.count
}
pub const MAX_QUIZ_COUNT: usize = 100;
pub const MAX_REPEAT_INTERVAL_DAYS: u32 = 365;
pub const MAX_TOPIC_FILTER_SIZE: usize = 64;
pub const MAX_MATERIAL_FILTER_SIZE: usize = 64;
pub const MAX_ANSWER_DURATION_MS: u64 = i64::MAX as u64;

/// Requête d'assemblage d'un quiz en mode déterministe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuizSelectionRequest {
    pub course_id: CourseId,
    /// Filtre inclusif : une question est éligible si elle couvre au moins un thème demandé.
    pub topic_ids: Vec<TopicId>,
    /// Filtre inclusif : une question doit citer au moins une ressource demandée.
    #[serde(default)]
    pub material_ids: Vec<MaterialId>,
    pub count: usize,
    /// Évite de reproposer une question avant l'intervalle minimal.
    pub minimum_repeat_interval_days: u32,
    pub intent: Option<String>,
}

impl QuizSelectionRequest {
    pub fn new(
        course_id: CourseId,
        topic_ids: Vec<TopicId>,
        count: usize,
        minimum_repeat_interval_days: u32,
        intent: Option<String>,
    ) -> Result<Self, QuizError> {
        let request = Self {
            course_id,
            topic_ids,
            material_ids: Vec::new(),
            count,
            minimum_repeat_interval_days,
            intent,
        };
        request.validate()?;
        Ok(request)
    }

    /// Ajoute un filtre de ressources au pool candidat sans modifier la sélection historique.
    pub fn with_material_filter(
        mut self,
        material_ids: Vec<MaterialId>,
    ) -> Result<Self, QuizError> {
        self.material_ids = material_ids;
        self.validate()?;
        Ok(self)
    }

    pub fn validate(&self) -> Result<(), QuizError> {
        if !(1..=MAX_QUIZ_COUNT).contains(&self.count) {
            return Err(QuizError::InvalidRequest(format!(
                "le nombre de questions doit être compris entre 1 et {MAX_QUIZ_COUNT}"
            )));
        }
        if self.minimum_repeat_interval_days > MAX_REPEAT_INTERVAL_DAYS {
            return Err(QuizError::InvalidRequest(format!(
                "l'intervalle de répétition ne peut pas dépasser {MAX_REPEAT_INTERVAL_DAYS} jours"
            )));
        }
        if self.topic_ids.len() > MAX_TOPIC_FILTER_SIZE {
            return Err(QuizError::InvalidRequest(format!(
                "le filtre ne peut pas contenir plus de {MAX_TOPIC_FILTER_SIZE} thèmes"
            )));
        }
        let mut topics = HashSet::with_capacity(self.topic_ids.len());
        if self.topic_ids.iter().any(|topic| !topics.insert(*topic)) {
            return Err(QuizError::InvalidRequest(
                "un thème ne peut apparaître qu'une fois dans le filtre".to_owned(),
            ));
        }
        if self.material_ids.len() > MAX_MATERIAL_FILTER_SIZE {
            return Err(QuizError::InvalidRequest(format!(
                "le filtre ne peut pas contenir plus de {MAX_MATERIAL_FILTER_SIZE} ressources"
            )));
        }
        let mut materials = HashSet::with_capacity(self.material_ids.len());
        if self.material_ids.iter().any(|material| !materials.insert(*material)) {
            return Err(QuizError::InvalidRequest(
                "une ressource ne peut apparaître qu'une fois dans le filtre".to_owned(),
            ));
        }
        if let Some(intent) = &self.intent {
            if intent.trim().is_empty() || intent.trim().len() > 500 {
                return Err(QuizError::InvalidRequest(
                    "l'intention doit contenir de 1 à 500 caractères".to_owned(),
                ));
            }
        }
        Ok(())
    }
}

/// Question et version exacte proposées au moteur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuizCandidate {
    pub question: QuizQuestion,
    pub version: QuestionVersion,
}

impl QuizCandidate {
    #[must_use]
    pub fn new(question: QuizQuestion, version: QuestionVersion) -> Self {
        Self { question, version }
    }
}

/// Historique agrégé d'une question, sans effacer les tentatives individuelles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionPerformance {
    pub question_id: QuestionId,
    pub version_id: QuestionVersionId,
    pub attempts: u32,
    pub correct_answers: u32,
    pub last_attempted_at: Option<DateTime<Utc>>,
}

impl QuestionPerformance {
    pub fn validate(&self) -> Result<(), QuizError> {
        validate_performance(self.attempts, self.correct_answers, self.last_attempted_at.as_ref())
    }

    #[must_use]
    pub fn accuracy_basis_points(&self) -> Option<u16> {
        accuracy_basis_points(self.attempts, self.correct_answers)
    }
}

/// Historique agrégé d'un thème, calculé à partir des réponses enregistrées.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopicPerformance {
    pub topic_id: TopicId,
    pub attempts: u32,
    pub correct_answers: u32,
    pub last_attempted_at: Option<DateTime<Utc>>,
}

impl TopicPerformance {
    pub fn validate(&self) -> Result<(), QuizError> {
        validate_performance(self.attempts, self.correct_answers, self.last_attempted_at.as_ref())
    }

    #[must_use]
    pub fn accuracy_basis_points(&self) -> Option<u16> {
        accuracy_basis_points(self.attempts, self.correct_answers)
    }
}

/// Instantané des agrégats nécessaires à la sélection. La source de vérité
/// reste l'historique des réponses, pas cet instantané.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuizHistorySnapshot {
    pub questions: Vec<QuestionPerformance>,
    pub topics: Vec<TopicPerformance>,
}

impl QuizHistorySnapshot {
    pub fn validate(&self) -> Result<(), QuizError> {
        let mut questions = HashSet::with_capacity(self.questions.len());
        for performance in &self.questions {
            performance.validate()?;
            if !questions.insert((performance.question_id, performance.version_id)) {
                return Err(QuizError::InvalidHistory(
                    "historique contenant plusieurs agrégats pour une version de question"
                        .to_owned(),
                ));
            }
        }
        let mut topics = HashSet::with_capacity(self.topics.len());
        for performance in &self.topics {
            performance.validate()?;
            if !topics.insert(performance.topic_id) {
                return Err(QuizError::InvalidHistory(
                    "historique contenant plusieurs agrégats pour un thème".to_owned(),
                ));
            }
        }
        Ok(())
    }
}

/// Explication structurée de l'ordre choisi ; aucune note de difficulté n'intervient.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SelectionRationale {
    NeverAttempted,
    WeakTopic { topic_id: TopicId, accuracy_basis_points: u16 },
    PreviouslyIncorrect { accuracy_basis_points: u16 },
    LongTimeNoReview { days_since_last_attempt: u32 },
    BalancedCoverage,
}

/// Raison explicite d'exclusion du pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExclusionReason {
    DifferentCourse,
    QuestionNotActive,
    NoApprovedActiveVersion,
    TopicFilterMismatch,
    MaterialFilterMismatch,
    RecentlyAnswered,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExcludedQuestion {
    pub question_id: QuestionId,
    pub reason: ExclusionReason,
}

/// Question figée dans le plan : la correction portera sur cette version, même
/// si une révision est approuvée ultérieurement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlannedQuestion {
    pub question_id: QuestionId,
    pub version_id: QuestionVersionId,
    pub version_no: u32,
    pub payload: QuestionPayload,
    pub rationale: SelectionRationale,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopicCoverage {
    pub topic_id: TopicId,
    pub selected_questions: usize,
}

/// Plan déterministe, conservant le pool autorisé et les raisons de sélection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuizPlan {
    pub intent: Option<String>,
    pub course_id: CourseId,
    pub selected_at: DateTime<Utc>,
    pub requested_count: usize,
    pub minimum_repeat_interval_days: u32,
    pub requested_topic_ids: Vec<TopicId>,
    /// Ressources sélectionnées explicitement ; absent des anciens plans.
    #[serde(default)]
    pub requested_material_ids: Vec<MaterialId>,
    pub candidate_question_ids: Vec<QuestionId>,
    pub ordered_questions: Vec<PlannedQuestion>,
    pub topic_coverage: Vec<TopicCoverage>,
    pub excluded_questions: Vec<ExcludedQuestion>,
}

/// Plan immuable enregistré dans le vault avant l'ouverture d'une session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuizPlanRecord {
    pub id: QuizPlanId,
    pub plan: QuizPlan,
    pub created_at: DateTime<Utc>,
}

impl QuizPlanRecord {
    pub fn new(plan: QuizPlan, created_at: DateTime<Utc>) -> Result<Self, QuizError> {
        plan.validate()?;
        if plan.ordered_questions.is_empty() {
            return Err(QuizError::InvalidProposal(
                "un plan sans question ne peut pas être enregistré".to_owned(),
            ));
        }
        Ok(Self { id: QuizPlanId::new(), plan, created_at })
    }
}

/// État persistant d'une session de révision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuizSessionState {
    InProgress,
    Completed,
    Abandoned,
}

impl QuizSessionState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
            Self::Abandoned => "abandoned",
        }
    }
}

/// Métadonnées persistantes d'une tentative complète ou en cours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuizSession {
    pub id: QuizSessionId,
    pub plan_id: QuizPlanId,
    pub course_id: CourseId,
    pub state: QuizSessionState,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub grade: Option<QuizGrade>,
}

impl QuizSession {
    pub fn new(
        plan_id: QuizPlanId,
        plan: &QuizPlan,
        started_at: DateTime<Utc>,
    ) -> Result<Self, QuizError> {
        plan.validate()?;
        if plan.ordered_questions.is_empty() {
            return Err(QuizError::InvalidRequest(
                "aucune question éligible : impossible de démarrer une session vide".to_owned(),
            ));
        }
        Ok(Self {
            id: QuizSessionId::new(),
            plan_id,
            course_id: plan.course_id,
            state: QuizSessionState::InProgress,
            started_at,
            finished_at: None,
            grade: None,
        })
    }

    pub fn validate(&self) -> Result<(), QuizError> {
        let valid_state = match self.state {
            QuizSessionState::InProgress => self.finished_at.is_none() && self.grade.is_none(),
            QuizSessionState::Completed => self.finished_at.is_some() && self.grade.is_some(),
            QuizSessionState::Abandoned => self.finished_at.is_some() && self.grade.is_none(),
        };
        let valid_finish_time =
            self.finished_at.is_none_or(|finished_at| finished_at >= self.started_at);
        if valid_state && valid_finish_time {
            Ok(())
        } else {
            Err(QuizError::InvalidProposal(
                "état, date de fin et correction de session incohérents".to_owned(),
            ))
        }
    }
}

/// Vue complète d'une session, y compris les réponses enregistrées avant la fin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuizSessionDetails {
    pub session: QuizSession,
    pub plan: QuizPlan,
    pub answers: Vec<QuizAnswer>,
}

impl QuizSessionDetails {
    pub fn validate(&self) -> Result<(), QuizError> {
        self.session.validate()?;
        self.plan.validate()?;
        if self.plan.course_id != self.session.course_id
            || self.plan.question_count() == 0
            || self.answers.len() > self.plan.question_count()
        {
            return Err(QuizError::InvalidProposal("session et plan incompatibles".to_owned()));
        }
        let mut seen = HashSet::with_capacity(self.answers.len());
        for answer in &self.answers {
            if answer.answered_at < self.session.started_at
                || self
                    .session
                    .finished_at
                    .is_some_and(|finished_at| answer.answered_at > finished_at)
            {
                return Err(QuizError::InvalidAnswer(
                    "la date de réponse se trouve hors de la fenêtre de la session".to_owned(),
                ));
            }
            if !seen.insert(answer.question_id) {
                return Err(QuizError::InvalidAnswer(
                    "plusieurs réponses enregistrées pour une même question".to_owned(),
                ));
            }
            grade_answer(&self.plan, answer)?;
        }
        if self.session.state == QuizSessionState::Completed {
            if self.answers.len() != self.plan.question_count() {
                return Err(QuizError::InvalidAnswer(
                    "une session terminée doit avoir une réponse pour chaque question".to_owned(),
                ));
            }
            let recomputed = grade_quiz(&self.plan, &self.answers)?;
            if self.session.grade.as_ref() != Some(&recomputed) {
                return Err(QuizError::InvalidProposal(
                    "la correction finale ne correspond pas aux réponses immuables".to_owned(),
                ));
            }
        }
        if self.session.state != QuizSessionState::Completed && self.session.grade.is_some() {
            return Err(QuizError::InvalidProposal(
                "une session non terminée ne peut pas avoir de correction finale".to_owned(),
            ));
        }
        Ok(())
    }
}

impl QuizPlan {
    #[must_use]
    pub fn question_count(&self) -> usize {
        self.ordered_questions.len()
    }

    /// Revalide un plan désérialisé ou reçu d'un adaptateur avant utilisation.
    pub fn validate(&self) -> Result<(), QuizError> {
        if !(1..=MAX_QUIZ_COUNT).contains(&self.requested_count)
            || self.minimum_repeat_interval_days > MAX_REPEAT_INTERVAL_DAYS
            || self.ordered_questions.len() > self.requested_count
            || self.topic_ids_are_invalid()
            || self.material_ids_are_invalid()
            || self
                .intent
                .as_ref()
                .is_some_and(|intent| intent.trim().is_empty() || intent.trim().len() > 500)
        {
            return Err(QuizError::InvalidProposal(
                "les paramètres du plan sont hors limites ou invalides".to_owned(),
            ));
        }

        let mut candidates = HashSet::with_capacity(self.candidate_question_ids.len());
        if self.candidate_question_ids.iter().any(|id| !candidates.insert(*id)) {
            return Err(QuizError::InvalidProposal(
                "le manifeste candidat contient des doublons".to_owned(),
            ));
        }
        let mut excluded = HashSet::with_capacity(self.excluded_questions.len());
        for item in &self.excluded_questions {
            if candidates.contains(&item.question_id) || !excluded.insert(item.question_id) {
                return Err(QuizError::InvalidProposal(
                    "les questions exclues sont dupliquées ou présentes dans le pool candidat"
                        .to_owned(),
                ));
            }
        }

        let mut selected = HashSet::with_capacity(self.ordered_questions.len());
        let mut selected_versions = HashSet::with_capacity(self.ordered_questions.len());
        let mut expected_coverage = BTreeMap::new();
        for item in &self.ordered_questions {
            if !candidates.contains(&item.question_id)
                || !selected.insert(item.question_id)
                || !selected_versions.insert(item.version_id)
            {
                return Err(QuizError::InvalidProposal(
                    "une question ou version sélectionnée est absente du pool ou répétée"
                        .to_owned(),
                ));
            }
            if item.version_no == 0 {
                return Err(QuizError::InvalidProposal(
                    "une version sélectionnée possède un numéro nul".to_owned(),
                ));
            }
            item.payload.validate().map_err(|error| {
                QuizError::InvalidProposal(format!(
                    "le contenu de la question {} est invalide : {error}",
                    item.question_id
                ))
            })?;
            if !self.requested_material_ids.is_empty()
                && !item
                    .payload
                    .evidence
                    .iter()
                    .any(|evidence| self.requested_material_ids.contains(&evidence.material_id))
            {
                return Err(QuizError::InvalidProposal(format!(
                    "la question {} ne respecte pas le filtre de ressources du plan",
                    item.question_id
                )));
            }
            for topic_id in &item.payload.topic_ids {
                *expected_coverage.entry(*topic_id).or_insert(0_usize) += 1;
            }
        }
        let actual_coverage: BTreeMap<TopicId, usize> = self
            .topic_coverage
            .iter()
            .map(|item| (item.topic_id, item.selected_questions))
            .collect();
        if actual_coverage.len() != self.topic_coverage.len()
            || actual_coverage != expected_coverage
        {
            return Err(QuizError::InvalidProposal(
                "la couverture des thèmes ne correspond pas aux questions sélectionnées".to_owned(),
            ));
        }
        Ok(())
    }

    fn topic_ids_are_invalid(&self) -> bool {
        if self.requested_topic_ids.len() > MAX_TOPIC_FILTER_SIZE {
            return true;
        }
        let mut topics = HashSet::with_capacity(self.requested_topic_ids.len());
        self.requested_topic_ids.iter().any(|id| !topics.insert(*id))
    }

    fn material_ids_are_invalid(&self) -> bool {
        if self.requested_material_ids.len() > MAX_MATERIAL_FILTER_SIZE {
            return true;
        }
        let mut materials = HashSet::with_capacity(self.requested_material_ids.len());
        self.requested_material_ids.iter().any(|id| !materials.insert(*id))
    }

    /// Contrôle qu'une proposition d'ordre (par exemple d'un assistant IA)
    /// reste limitée au pool déterministe initial et ne contient pas de doublon.
    pub fn validate_proposed_order(&self, proposed: &[QuestionId]) -> Result<(), QuizError> {
        self.validate()?;
        if proposed.len() > self.requested_count {
            return Err(QuizError::InvalidProposal(format!(
                "la proposition contient plus de questions que le nombre demandé ({})",
                self.requested_count
            )));
        }
        if proposed.len() > self.candidate_question_ids.len() {
            return Err(QuizError::InvalidProposal(
                "la proposition contient plus de questions que le pool candidat".to_owned(),
            ));
        }
        let allowed: HashSet<QuestionId> = self.candidate_question_ids.iter().copied().collect();
        let mut seen = HashSet::with_capacity(proposed.len());
        for question_id in proposed {
            if !allowed.contains(question_id) {
                return Err(QuizError::InvalidProposal(format!(
                    "la question {question_id} ne fait pas partie du pool candidat"
                )));
            }
            if !seen.insert(*question_id) {
                return Err(QuizError::InvalidProposal(format!(
                    "la question {question_id} est répétée dans la proposition"
                )));
            }
        }
        Ok(())
    }
}

/// Construit un plan stable pour le même pool, historique et instant de référence.
pub fn build_deterministic_plan(
    request: &QuizSelectionRequest,
    candidates: &[QuizCandidate],
    history: &QuizHistorySnapshot,
    now: DateTime<Utc>,
) -> Result<QuizPlan, QuizError> {
    request.validate()?;
    history.validate()?;

    let question_history: HashMap<(QuestionId, QuestionVersionId), &QuestionPerformance> = history
        .questions
        .iter()
        .map(|entry| ((entry.question_id, entry.version_id), entry))
        .collect();
    let topic_history: HashMap<TopicId, &TopicPerformance> =
        history.topics.iter().map(|entry| (entry.topic_id, entry)).collect();

    for performance in &history.questions {
        if performance.last_attempted_at.as_ref().is_some_and(|last| last > &now) {
            return Err(QuizError::InvalidHistory(format!(
                "la dernière réponse de {} est postérieure à la date de sélection",
                performance.question_id
            )));
        }
    }
    for performance in &history.topics {
        if performance.last_attempted_at.as_ref().is_some_and(|last| last > &now) {
            return Err(QuizError::InvalidHistory(format!(
                "la dernière réponse du thème {} est postérieure à la date de sélection",
                performance.topic_id
            )));
        }
    }

    let requested_topics: HashSet<TopicId> = request.topic_ids.iter().copied().collect();
    let requested_materials: HashSet<MaterialId> = request.material_ids.iter().copied().collect();
    let mut seen_candidates = HashSet::with_capacity(candidates.len());
    let mut eligible = Vec::new();
    let mut excluded = Vec::new();

    for candidate in candidates {
        let question_id = candidate.question.id;
        if !seen_candidates.insert(question_id) {
            return Err(QuizError::InvalidCandidate(format!(
                "question {question_id} apparaît plusieurs fois dans le pool"
            )));
        }

        if candidate.question.course_id != request.course_id {
            excluded
                .push(ExcludedQuestion { question_id, reason: ExclusionReason::DifferentCourse });
            continue;
        }
        if candidate.question.state != QuestionState::Active {
            excluded
                .push(ExcludedQuestion { question_id, reason: ExclusionReason::QuestionNotActive });
            continue;
        }
        let active_version_matches = candidate.question.active_version_id
            == Some(candidate.version.id)
            && candidate.version.question_id == question_id
            && candidate.version.version_no > 0
            && candidate.version.state == QuestionVersionState::Approved
            && candidate.version.approved_at.is_some();
        if !active_version_matches {
            excluded.push(ExcludedQuestion {
                question_id,
                reason: ExclusionReason::NoApprovedActiveVersion,
            });
            continue;
        }
        let approved_at = candidate.version.approved_at.as_ref().ok_or_else(|| {
            QuizError::InvalidCandidate(format!(
                "la version approuvée {} de la question {question_id} ne possède pas de date d'approbation",
                candidate.version.version_no
            ))
        })?;
        if candidate.version.created_at > now
            || approved_at < &candidate.version.created_at
            || approved_at > &now
        {
            return Err(QuizError::InvalidCandidate(format!(
                "les horodatages de la version approuvée {} de la question {question_id} sont incohérents avec la date de sélection",
                candidate.version.version_no
            )));
        }
        if candidate.question.question_type != candidate.version.payload.question_type {
            return Err(QuizError::InvalidCandidate(format!(
                "le type de la question {question_id} ne correspond pas à sa version approuvée"
            )));
        }
        candidate.version.payload.validate().map_err(|error| {
            QuizError::InvalidCandidate(format!(
                "la version approuvée {} de la question {question_id} est invalide : {error}",
                candidate.version.version_no
            ))
        })?;
        if !candidate.version.payload.is_gradable() {
            return Err(QuizError::InvalidCandidate(format!(
                "la version approuvée {} de la question {question_id} n'est pas corrigible",
                candidate.version.version_no
            )));
        }

        if !requested_topics.is_empty()
            && !candidate
                .version
                .payload
                .topic_ids
                .iter()
                .any(|topic| requested_topics.contains(topic))
        {
            excluded.push(ExcludedQuestion {
                question_id,
                reason: ExclusionReason::TopicFilterMismatch,
            });
            continue;
        }

        if !requested_materials.is_empty()
            && !candidate
                .version
                .payload
                .evidence
                .iter()
                .any(|evidence| requested_materials.contains(&evidence.material_id))
        {
            excluded.push(ExcludedQuestion {
                question_id,
                reason: ExclusionReason::MaterialFilterMismatch,
            });
            continue;
        }

        let performance = question_history.get(&(question_id, candidate.version.id)).copied();
        if let Some(last_attempted_at) =
            performance.and_then(|item| item.last_attempted_at.as_ref())
        {
            let elapsed = now.signed_duration_since(last_attempted_at.to_owned());
            if elapsed.num_seconds() < 0 {
                return Err(QuizError::InvalidHistory(format!(
                    "la dernière réponse de {question_id} est postérieure à la date de sélection"
                )));
            }
            if request.minimum_repeat_interval_days > 0
                && elapsed.num_days() < i64::from(request.minimum_repeat_interval_days)
            {
                excluded.push(ExcludedQuestion {
                    question_id,
                    reason: ExclusionReason::RecentlyAnswered,
                });
                continue;
            }
        }

        let (priority, rationale) =
            candidate_priority(candidate, performance, &topic_history, &requested_topics, &now);
        eligible.push(RankedCandidate { candidate, priority, rationale });
    }

    // Stable candidate manifest, independent of the caller's input ordering.
    let mut candidate_question_ids: Vec<QuestionId> =
        eligible.iter().map(|entry| entry.candidate.question.id).collect();
    candidate_question_ids.sort_unstable();
    excluded.sort_by_key(|entry| entry.question_id);

    let mut selected: Vec<PlannedQuestion> = Vec::with_capacity(request.count.min(eligible.len()));
    let mut remaining = eligible;
    let mut topic_use: HashMap<TopicId, usize> = HashMap::new();

    while selected.len() < request.count && !remaining.is_empty() {
        let best_index = remaining
            .iter()
            .enumerate()
            .max_by(|(_, left), (_, right)| {
                let left_score = diversity_adjusted_score(left, &topic_use, &requested_topics);
                let right_score = diversity_adjusted_score(right, &topic_use, &requested_topics);
                left_score
                    .cmp(&right_score)
                    // Tie-break on stable ID in ascending order, regardless of input order.
                    .then_with(|| right.candidate.question.id.cmp(&left.candidate.question.id))
            })
            .map(|(index, _)| index)
            .ok_or_else(|| QuizError::InvalidCandidate("pool candidat incohérent".to_owned()))?;
        let ranked = remaining.remove(best_index);
        for topic_id in &ranked.candidate.version.payload.topic_ids {
            if requested_topics.is_empty() || requested_topics.contains(topic_id) {
                *topic_use.entry(*topic_id).or_insert(0) += 1;
            }
        }
        selected.push(PlannedQuestion {
            question_id: ranked.candidate.question.id,
            version_id: ranked.candidate.version.id,
            version_no: ranked.candidate.version.version_no,
            payload: ranked.candidate.version.payload.clone(),
            rationale: ranked.rationale,
        });
    }

    let mut coverage: BTreeMap<TopicId, usize> = BTreeMap::new();
    for question in &selected {
        for topic_id in &question.payload.topic_ids {
            *coverage.entry(*topic_id).or_insert(0) += 1;
        }
    }

    let plan = QuizPlan {
        intent: request.intent.clone(),
        course_id: request.course_id,
        selected_at: now,
        requested_count: request.count,
        minimum_repeat_interval_days: request.minimum_repeat_interval_days,
        requested_topic_ids: request.topic_ids.clone(),
        requested_material_ids: request.material_ids.clone(),
        candidate_question_ids,
        ordered_questions: selected,
        topic_coverage: coverage
            .into_iter()
            .map(|(topic_id, selected_questions)| TopicCoverage { topic_id, selected_questions })
            .collect(),
        excluded_questions: excluded,
    };
    plan.validate()?;
    Ok(plan)
}

struct RankedCandidate<'a> {
    candidate: &'a QuizCandidate,
    priority: i64,
    rationale: SelectionRationale,
}

fn candidate_priority(
    candidate: &QuizCandidate,
    question_performance: Option<&QuestionPerformance>,
    topic_history: &HashMap<TopicId, &TopicPerformance>,
    requested_topics: &HashSet<TopicId>,
    now: &DateTime<Utc>,
) -> (i64, SelectionRationale) {
    let question_attempts = question_performance.map_or(0, |item| item.attempts);
    let question_correct = question_performance.map_or(0, |item| item.correct_answers);
    let question_accuracy = accuracy_basis_points(question_attempts, question_correct).unwrap_or(0);
    let question_weakness =
        if question_attempts == 0 { 0_i64 } else { i64::from(10_000_u16 - question_accuracy) };

    let weakest_topic = candidate
        .version
        .payload
        .topic_ids
        .iter()
        .filter(|topic_id| requested_topics.is_empty() || requested_topics.contains(*topic_id))
        .filter_map(|topic_id| {
            topic_history
                .get(topic_id)
                .and_then(|performance| performance.accuracy_basis_points())
                .map(|accuracy| (*topic_id, accuracy))
        })
        .min_by_key(|(_, accuracy)| *accuracy);
    let topic_weakness =
        weakest_topic.map_or(0_i64, |(_, accuracy)| i64::from(10_000_u16 - accuracy));

    let days_since_last = question_performance
        .and_then(|item| item.last_attempted_at.as_ref())
        .map(|last| now.signed_duration_since(last.to_owned()).num_days().max(0) as u32)
        .unwrap_or(365)
        .min(365);
    let never_attempted_bonus = if question_attempts == 0 { 10_000 } else { 0 };

    // Topic weakness matters most, followed by this question's own error rate,
    // then age. Never-seen questions keep a useful place without displacing
    // questions attached to consistently weak topics.
    let priority = topic_weakness * 10
        + question_weakness * 5
        + i64::from(days_since_last) * 50
        + never_attempted_bonus;

    let rationale = if let Some((topic_id, accuracy_basis_points)) =
        weakest_topic.filter(|(_, accuracy)| *accuracy < 10_000)
    {
        SelectionRationale::WeakTopic { topic_id, accuracy_basis_points }
    } else if question_attempts == 0 {
        SelectionRationale::NeverAttempted
    } else if question_correct < question_attempts {
        SelectionRationale::PreviouslyIncorrect { accuracy_basis_points: question_accuracy }
    } else if days_since_last > 0 {
        SelectionRationale::LongTimeNoReview { days_since_last_attempt: days_since_last }
    } else {
        SelectionRationale::BalancedCoverage
    };

    (priority, rationale)
}

fn diversity_adjusted_score(
    candidate: &RankedCandidate<'_>,
    topic_use: &HashMap<TopicId, usize>,
    requested_topics: &HashSet<TopicId>,
) -> i64 {
    let topic_ids: Vec<TopicId> = candidate
        .candidate
        .version
        .payload
        .topic_ids
        .iter()
        .copied()
        .filter(|topic| requested_topics.is_empty() || requested_topics.contains(topic))
        .collect();
    let repeated_topic_use: usize =
        topic_ids.iter().map(|topic| topic_use.get(topic).copied().unwrap_or(0)).sum();
    let penalty_units = repeated_topic_use.saturating_mul(20_000) / topic_ids.len().max(1);
    candidate.priority - i64::try_from(penalty_units).unwrap_or(i64::MAX)
}

fn validate_performance(
    attempts: u32,
    correct_answers: u32,
    last_attempted_at: Option<&DateTime<Utc>>,
) -> Result<(), QuizError> {
    if correct_answers > attempts {
        return Err(QuizError::InvalidHistory(
            "le nombre de réponses correctes dépasse le nombre de tentatives".to_owned(),
        ));
    }
    if (attempts == 0) != last_attempted_at.is_none() {
        return Err(QuizError::InvalidHistory(
            "la date de dernière tentative doit correspondre au compteur de tentatives".to_owned(),
        ));
    }
    Ok(())
}

fn accuracy_basis_points(attempts: u32, correct_answers: u32) -> Option<u16> {
    (attempts > 0).then(|| ((u64::from(correct_answers) * 10_000) / u64::from(attempts)) as u16)
}
