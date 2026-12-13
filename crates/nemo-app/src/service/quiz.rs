//! Cas d'utilisation du moteur de quiz et exports de cartes.

use super::*;

impl NemoApp {
    /// Construit et persiste un plan déterministe, puis démarre sa session.
    /// Les thèmes sont résolus dans le cours cible ; aucune question non approuvée n'entre au plan.
    pub fn start_quiz(
        &self,
        course_reference: Option<&str>,
        topic_references: &[String],
        count: usize,
        minimum_repeat_interval_days: u32,
    ) -> Result<QuizSessionDetails, AppError> {
        self.start_quiz_with_resources(
            course_reference,
            topic_references,
            &[],
            count,
            minimum_repeat_interval_days,
        )
    }

    /// Démarre un quiz à partir des questions approuvées qui citent au moins
    /// l'une des ressources explicitement sélectionnées.
    pub fn start_quiz_with_resources(
        &self,
        course_reference: Option<&str>,
        topic_references: &[String],
        resource_references: &[String],
        count: usize,
        minimum_repeat_interval_days: u32,
    ) -> Result<QuizSessionDetails, AppError> {
        if resource_references.len() > MAX_MATERIAL_FILTER_SIZE {
            return Err(CoreError::Conflict(format!(
                "la sélection est limitée à {MAX_MATERIAL_FILTER_SIZE} ressources"
            ))
            .into());
        }
        let course = self.resolve_course_for_context(course_reference)?;
        if course.status == CourseStatus::Archived {
            return Err(CoreError::Conflict(
                "un cours archivé ne peut pas démarrer de nouveau quiz".to_owned(),
            )
            .into());
        }
        let topic_ids = topic_references
            .iter()
            .map(|reference| {
                self.resolve_topic_for_course(course.id, reference).map(|topic| topic.id)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let material_ids = resource_references
            .iter()
            .map(|reference| {
                let material = self.resolve_material(reference)?;
                if material.course_id != course.id {
                    return Err(CoreError::Conflict(format!(
                        "la ressource `{reference}` n'appartient pas au cours `{}`",
                        course.name
                    ))
                    .into());
                }
                Ok(material.id)
            })
            .collect::<Result<Vec<_>, AppError>>()?;
        let request = QuizSelectionRequest::new(
            course.id,
            topic_ids,
            count,
            minimum_repeat_interval_days,
            None,
        )
        .and_then(|request| request.with_material_filter(material_ids))
        .map_err(|error| CoreError::Conflict(error.to_string()))?;
        let questions = self.all_course_questions(course.id, Some(QuestionState::Active))?;
        let mut candidates = Vec::with_capacity(questions.len());
        for question in questions {
            let version_id = question.active_version_id.ok_or_else(|| {
                CoreError::Persistence(format!(
                    "question active {} sans version active",
                    question.id
                ))
            })?;
            let version = self.repository.get_question_version(version_id)?.ok_or_else(|| {
                CoreError::Persistence(format!(
                    "version active {version_id} introuvable pour {}",
                    question.id
                ))
            })?;
            candidates.push(QuizCandidate::new(question, version));
        }
        let history = self.repository.quiz_history(course.id)?;
        // Pris après la lecture de l'historique : une réponse enregistrée entre-temps n'est
        // jamais postérieure à l'instant de sélection.
        let now = Utc::now();
        let plan =
            build_deterministic_plan(&request, &candidates, &history, now).map_err(|error| {
                CoreError::Conflict(format!("sélection du quiz impossible : {error}"))
            })?;
        if plan.ordered_questions.is_empty() {
            let scope = if topic_references.is_empty() {
                format!("le cours `{}`", course.name)
            } else {
                format!("les notions {} du cours `{}`", topic_references.join(", "), course.name)
            };
            return Err(CoreError::NotFound {
                entity: "question éligible",
                reference: format!("aucune question approuvée disponible pour {scope}"),
            }
            .into());
        }
        let record = QuizPlanRecord::new(plan, Utc::now())
            .map_err(|error| CoreError::Conflict(format!("plan de quiz invalide : {error}")))?;
        self.repository.create_quiz_plan(&record)?;
        let session = QuizSession::new(record.id, &record.plan, Utc::now())
            .map_err(|error| CoreError::Conflict(error.to_string()))?;
        Ok(self.repository.create_quiz_session(&session)?)
    }

    /// Charge une session par UUID complet ou référence courte non ambiguë.
    pub fn show_quiz_session(&self, reference: &str) -> Result<QuizSessionDetails, AppError> {
        let query = reference.trim();
        let matches = self
            .repository
            .list_quiz_session_ids()?
            .into_iter()
            .filter(|id| id_matches(&id.to_string(), query))
            .collect::<Vec<_>>();
        let session_id = match matches.len() {
            0 => {
                return Err(CoreError::NotFound {
                    entity: "session de quiz",
                    reference: query.to_owned(),
                }
                .into());
            }
            1 => matches.into_iter().next().ok_or_else(|| {
                CoreError::Persistence("résolution de session incohérente".to_owned())
            })?,
            _ => {
                return Err(CoreError::AmbiguousReference {
                    reference: query.to_owned(),
                    matches: matches.iter().map(|id| id.short_ref()).collect(),
                }
                .into());
            }
        };
        self.repository.get_quiz_session(session_id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "session de quiz", reference: query.to_owned() }.into()
        })
    }

    /// Enregistre une réponse et retourne sa correction déterministe.
    pub fn answer_quiz(
        &self,
        session_id: QuizSessionId,
        answer: &QuizAnswer,
    ) -> Result<GradedAnswer, AppError> {
        Ok(self.repository.record_quiz_answer(session_id, answer)?)
    }

    /// Termine une session après vérification de l'ensemble de ses réponses.
    pub fn finish_quiz(&self, session_id: QuizSessionId) -> Result<QuizSessionDetails, AppError> {
        Ok(self.repository.complete_quiz_session(session_id)?)
    }

    /// Abandonne explicitement une session ; ses réponses ne contribuent pas aux statistiques.
    pub fn abandon_quiz(&self, session_id: QuizSessionId) -> Result<QuizSession, AppError> {
        Ok(self.repository.abandon_quiz_session(session_id)?)
    }

    /// Liste les sessions récentes, éventuellement limitées à un cours.
    pub fn list_quiz_sessions(
        &self,
        course_reference: Option<&str>,
        limit: usize,
    ) -> Result<Vec<QuizSession>, AppError> {
        let course_id = course_reference
            .map(|reference| self.resolve_course(reference).map(|course| course.id))
            .transpose()?;
        Ok(self.repository.list_quiz_sessions(course_id, limit)?)
    }

    /// Cas d'usage typé de consultation de l'historique des quiz.
    #[tracing::instrument(skip_all, fields(operation = "quiz.list_quiz_sessions"))]
    pub fn list_quiz_sessions_use_case(
        &self,
        input: &crate::ListQuizSessionsInput,
    ) -> Result<ApplicationResult<Vec<QuizSession>>, AppError> {
        self.list_quiz_sessions(input.course_reference.as_deref(), input.limit)
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de démarrage d'une session de quiz.
    #[tracing::instrument(skip_all, fields(operation = "quiz.start"))]
    pub fn start_quiz_use_case(
        &self,
        input: &crate::StartQuizInput,
    ) -> Result<ApplicationResult<QuizSessionDetails>, AppError> {
        self.start_quiz_with_resources(
            input.course_reference.as_deref(),
            &input.topic_references,
            &input.resource_references,
            input.count,
            input.minimum_repeat_interval_days,
        )
        .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de consultation d'une session de quiz.
    #[tracing::instrument(skip_all, fields(operation = "quiz.show_quiz_session"))]
    pub fn show_quiz_session_use_case(
        &self,
        input: &crate::ShowQuizSessionInput,
    ) -> Result<ApplicationResult<QuizSessionDetails>, AppError> {
        self.show_quiz_session(&input.session_reference).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé d'enregistrement d'une réponse dans une session de quiz.
    ///
    /// La résolution de la session par référence est effectuée ici ; le repository reçoit
    /// l'ID stable afin de garantir l'atomicité de l'enregistrement.
    #[tracing::instrument(skip_all, fields(operation = "quiz.answer"))]
    pub fn answer_quiz_use_case(
        &self,
        input: &crate::AnswerQuizInput,
    ) -> Result<ApplicationResult<GradedAnswer>, AppError> {
        let session_details = self.show_quiz_session(&input.session_reference)?;
        let answer = QuizAnswer {
            question_id: input.question_id.parse().map_err(|_| {
                nemo_core::CoreError::Conflict(format!(
                    "référence de question invalide : {}",
                    input.question_id
                ))
            })?,
            version_id: input.version_id.parse().map_err(|_| {
                nemo_core::CoreError::Conflict(format!(
                    "référence de version invalide : {}",
                    input.version_id
                ))
            })?,
            selected_option_ids: input.selected_option_ids.clone(),
            elapsed_ms: input.elapsed_ms,
            // Si l'horloge a reculé depuis le début de la session, la réponse est datée de
            // ce début plutôt que refusée.
            answered_at: chrono::Utc::now().max(session_details.session.started_at),
        };
        self.answer_quiz(session_details.session.id, &answer).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de terminaison d'une session de quiz.
    #[tracing::instrument(skip_all, fields(operation = "quiz.finish"))]
    pub fn finish_quiz_use_case(
        &self,
        input: &crate::FinishQuizInput,
    ) -> Result<ApplicationResult<QuizSessionDetails>, AppError> {
        let session_details = self.show_quiz_session(&input.session_reference)?;
        self.finish_quiz(session_details.session.id).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé d'abandon d'une session de quiz.
    #[tracing::instrument(skip_all, fields(operation = "quiz.abandon_quiz"))]
    pub fn abandon_quiz_use_case(
        &self,
        input: &crate::AbandonQuizInput,
    ) -> Result<ApplicationResult<QuizSession>, AppError> {
        let session_details = self.show_quiz_session(&input.session_reference)?;
        self.abandon_quiz(session_details.session.id).map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de consultation des statistiques de quiz.
    #[tracing::instrument(skip_all, fields(operation = "quiz.quiz_statistics"))]
    pub fn quiz_statistics_use_case(
        &self,
        input: &crate::QuizStatisticsInput,
    ) -> Result<ApplicationResult<QuizStatistics>, AppError> {
        self.quiz_statistics(input.course_reference.as_deref(), &input.topic_references)
            .map(ApplicationResult::ok)
    }

    /// Calcule les statistiques question/thème et joint l'historique des sessions.
    pub fn quiz_statistics(
        &self,
        course_reference: Option<&str>,
        topic_references: &[String],
    ) -> Result<QuizStatistics, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        let requested_topics = topic_references
            .iter()
            .map(|reference| {
                self.resolve_topic_for_course(course.id, reference).map(|topic| topic.id)
            })
            .collect::<Result<HashSet<_>, _>>()?;
        let mut topics = self.repository.list_topics(course.id)?;
        let mut history = self.repository.quiz_history(course.id)?;
        if !requested_topics.is_empty() {
            topics.retain(|topic| requested_topics.contains(&topic.id));
            history.topics.retain(|item| requested_topics.contains(&item.topic_id));
            let mut matching_questions = Vec::new();
            for performance in history.questions {
                let version = self.repository.get_question_version(performance.version_id)?;
                if version.is_some_and(|version| {
                    version
                        .payload
                        .topic_ids
                        .iter()
                        .any(|topic_id| requested_topics.contains(topic_id))
                }) {
                    matching_questions.push(performance);
                }
            }
            history.questions = matching_questions;
        }
        Ok(QuizStatistics {
            course_id: course.id,
            course_name: course.name,
            topics,
            history,
            sessions: self.repository.list_quiz_sessions(Some(course.id), 100)?,
        })
    }

    /// Cas d'usage typé de préparation des cartes Anki approuvées.
    #[tracing::instrument(skip_all, fields(operation = "quiz.anki_export_cards"))]
    pub fn anki_export_cards_use_case(
        &self,
        input: &crate::ExportAnkiCardsInput,
    ) -> Result<ApplicationResult<Vec<AnkiExportCard>>, AppError> {
        self.anki_export_cards(input.course_reference.as_deref(), &input.topic_references)
            .map(ApplicationResult::ok)
    }

    /// Produit les cartes Anki depuis les versions actives approuvées uniquement.
    pub fn anki_export_cards(
        &self,
        course_reference: Option<&str>,
        topic_references: &[String],
    ) -> Result<Vec<AnkiExportCard>, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        let requested_topics = topic_references
            .iter()
            .map(|reference| {
                self.resolve_topic_for_course(course.id, reference).map(|topic| topic.id)
            })
            .collect::<Result<HashSet<_>, _>>()?;
        let topics = self.repository.list_topics(course.id)?;
        let topic_names =
            topics.into_iter().map(|topic| (topic.id, topic.slug)).collect::<BTreeMap<_, _>>();
        let questions = self.all_course_questions(course.id, Some(QuestionState::Active))?;
        let mut cards = Vec::new();
        for question in questions {
            let Some(version_id) = question.active_version_id else {
                continue;
            };
            let Some(version) = self.repository.get_question_version(version_id)? else {
                continue;
            };
            if version.state != QuestionVersionState::Approved || version.question_id != question.id
            {
                continue;
            }
            if !requested_topics.is_empty()
                && !version.payload.topic_ids.iter().any(|topic| requested_topics.contains(topic))
            {
                continue;
            }
            let answer = version
                .payload
                .options
                .iter()
                .filter(|option| option.is_correct == Some(true))
                .map(|option| option.text.as_str())
                .collect::<Vec<_>>()
                .join(" ; ");
            let back = format!(
                "{answer}\n\n{}",
                version.payload.explanation.as_deref().unwrap_or_default()
            );
            let tags = version
                .payload
                .topic_ids
                .iter()
                .filter_map(|topic_id| topic_names.get(topic_id).cloned())
                .collect::<Vec<_>>();
            cards.push(AnkiExportCard { front: version.payload.prompt, back, tags });
        }
        cards.sort_by(|left, right| left.front.cmp(&right.front));
        Ok(cards)
    }
}
