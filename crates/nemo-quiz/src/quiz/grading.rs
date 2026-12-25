use super::*;

/// Réponse utilisateur à une question du plan. Une liste vide signifie « passée ».
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuizAnswer {
    pub question_id: QuestionId,
    pub version_id: QuestionVersionId,
    pub selected_option_ids: Vec<String>,
    pub elapsed_ms: Option<u64>,
    pub answered_at: DateTime<Utc>,
}

/// Correction immuable calculée depuis la clé de la version approuvée du plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GradedAnswer {
    pub question_id: QuestionId,
    pub version_id: QuestionVersionId,
    pub prompt: String,
    pub selected_option_ids: Vec<String>,
    pub correct_option_ids: Vec<String>,
    pub evidence: Vec<QuestionEvidence>,
    pub is_correct: bool,
    pub elapsed_ms: Option<u64>,
    pub answered_at: DateTime<Utc>,
    pub explanation: String,
}

/// Résultat agrégé du quiz. Le score est stocké en points de base (0 à 10 000)
/// pour éviter les comparaisons et arrondis flottants dans le domaine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuizGrade {
    pub answers: Vec<GradedAnswer>,
    pub correct_count: usize,
    pub total_count: usize,
    pub score_basis_points: u16,
    pub elapsed_total_ms: u64,
}

impl QuizGrade {
    #[must_use]
    pub fn percentage(&self) -> f64 {
        f64::from(self.score_basis_points) / 100.0
    }
}

/// Corrige un quiz complet en comparant exactement les ensembles de réponses.
/// Aucun appel IA n'est effectué ; une sélection partielle ou un oubli est faux.
pub fn grade_answer(plan: &QuizPlan, answer: &QuizAnswer) -> Result<GradedAnswer, QuizError> {
    plan.validate()?;
    if answer.elapsed_ms.is_some_and(|duration| duration > MAX_ANSWER_DURATION_MS) {
        return Err(QuizError::InvalidAnswer(format!(
            "durée de réponse hors limites pour {}",
            answer.question_id
        )));
    }
    let planned = plan
        .ordered_questions
        .iter()
        .find(|item| item.question_id == answer.question_id)
        .ok_or_else(|| {
            QuizError::InvalidAnswer(format!(
                "la question {} ne fait pas partie du plan",
                answer.question_id
            ))
        })?;
    grade_planned_answer(planned, answer)
}

fn grade_planned_answer(
    planned: &PlannedQuestion,
    answer: &QuizAnswer,
) -> Result<GradedAnswer, QuizError> {
    planned.payload.validate().map_err(|error| {
        QuizError::InvalidAnswer(format!("payload invalide pour {} : {error}", planned.question_id))
    })?;
    if !planned.payload.is_gradable() {
        return Err(QuizError::InvalidAnswer(format!(
            "la question {} ne possède pas de corrigé exploitable",
            planned.question_id
        )));
    }
    if answer.version_id != planned.version_id {
        return Err(QuizError::VersionMismatch {
            question_id: planned.question_id,
            expected: planned.version_id,
            received: answer.version_id,
        });
    }
    let selected = validate_selected_options(&planned.payload, &answer.selected_option_ids)?;
    let correct: BTreeSet<String> = planned.payload.correct_option_ids.iter().cloned().collect();
    let is_correct = !selected.is_empty() && selected == correct;
    Ok(GradedAnswer {
        question_id: planned.question_id,
        version_id: planned.version_id,
        prompt: planned.payload.prompt.clone(),
        selected_option_ids: answer.selected_option_ids.clone(),
        correct_option_ids: planned.payload.correct_option_ids.clone(),
        evidence: planned.payload.evidence.clone(),
        is_correct,
        elapsed_ms: answer.elapsed_ms,
        answered_at: answer.answered_at,
        explanation: planned.payload.explanation.clone().unwrap_or_default(),
    })
}

/// Corrige un quiz complet en comparant exactement les ensembles de réponses.
/// Aucun appel IA n'est effectué ; une sélection partielle ou un oubli est faux.
pub fn grade_quiz(plan: &QuizPlan, answers: &[QuizAnswer]) -> Result<QuizGrade, QuizError> {
    plan.validate()?;
    if plan.ordered_questions.is_empty() {
        return Err(QuizError::InvalidAnswer(
            "aucune question disponible dans le plan à corriger".to_owned(),
        ));
    }
    if answers.len() != plan.ordered_questions.len() {
        return Err(QuizError::InvalidAnswer(format!(
            "{} {} pour {} {} du plan",
            answers.len(),
            if answers.len() <= 1 { "réponse reçue" } else { "réponses reçues" },
            plan.ordered_questions.len(),
            if plan.ordered_questions.len() <= 1 { "question" } else { "questions" }
        )));
    }

    let mut answer_by_question = HashMap::with_capacity(answers.len());
    for answer in answers {
        if answer_by_question.insert(answer.question_id, answer).is_some() {
            return Err(QuizError::InvalidAnswer(format!(
                "plusieurs réponses reçues pour {}",
                answer.question_id
            )));
        }
    }

    let mut graded = Vec::with_capacity(plan.ordered_questions.len());
    let mut correct_count = 0_usize;
    let mut elapsed_total_ms = 0_u64;
    let mut planned_ids = HashSet::with_capacity(plan.ordered_questions.len());
    for planned in &plan.ordered_questions {
        if !planned_ids.insert(planned.question_id) {
            return Err(QuizError::InvalidAnswer(format!(
                "le plan contient plusieurs versions de la question {}",
                planned.question_id
            )));
        }
        let answer = answer_by_question.remove(&planned.question_id).ok_or_else(|| {
            QuizError::InvalidAnswer(format!("réponse manquante pour {}", planned.question_id))
        })?;
        let result = grade_planned_answer(planned, answer)?;
        if result.is_correct {
            correct_count += 1;
        }
        elapsed_total_ms =
            elapsed_total_ms.checked_add(result.elapsed_ms.unwrap_or(0)).ok_or_else(|| {
                QuizError::InvalidAnswer("durée totale du quiz hors limites".to_owned())
            })?;
        graded.push(result);
    }
    if !answer_by_question.is_empty() {
        return Err(QuizError::InvalidAnswer(
            "une réponse ne correspond à aucune question du plan".to_owned(),
        ));
    }
    let total_count = graded.len();
    // Arrondi au plus proche : 2 sur 3 donne 66,67 %, pas 66,66 %.
    let score_basis_points = correct_count
        .saturating_mul(20_000)
        .saturating_add(total_count)
        .checked_div(total_count.saturating_mul(2))
        .and_then(|score| u16::try_from(score).ok())
        .unwrap_or(0);

    Ok(QuizGrade {
        answers: graded,
        correct_count,
        total_count,
        score_basis_points,
        elapsed_total_ms,
    })
}

/// Règle de sélection d'une réponse hors clés inconnues : pas d'option répétée, une seule
/// option pour un choix unique ou vrai/faux. Renvoie la phrase du problème, sans identifiant
/// interne, pour que les appelants (corrigé, ligne de commande) disent la même chose.
#[must_use]
pub fn selection_rule_problem(
    payload: &QuestionPayload,
    selected_option_ids: &[String],
) -> Option<String> {
    let mut seen = BTreeSet::new();
    for option_id in selected_option_ids {
        if !seen.insert(option_id.as_str()) {
            return Some(format!("l'option `{option_id}` est répétée"));
        }
    }
    if seen.len() > 1
        && matches!(payload.question_type, QuestionType::SingleChoice | QuestionType::TrueFalse)
    {
        return Some("une seule option peut être sélectionnée pour cette question".to_owned());
    }
    None
}

fn validate_selected_options(
    payload: &QuestionPayload,
    selected_option_ids: &[String],
) -> Result<BTreeSet<String>, QuizError> {
    let known: HashSet<&str> = payload.options.iter().map(|option| option.key.as_str()).collect();
    if let Some(unknown) = selected_option_ids.iter().find(|id| !known.contains(id.as_str())) {
        return Err(QuizError::InvalidAnswer(format!(
            "option inconnue `{unknown}` pour cette question"
        )));
    }
    if let Some(problem) = selection_rule_problem(payload, selected_option_ids) {
        return Err(QuizError::InvalidAnswer(problem));
    }
    Ok(selected_option_ids.iter().cloned().collect())
}
