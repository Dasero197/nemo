//! Gestion des questions et de leurs versions : lecture, révision, archivage et revue itérative.

use super::*;

pub(super) const QUESTION_SCAN_PAGE_SIZE: usize = 500;
/// Nombre maximal de questions comparées deux à deux en une commande (coût quadratique).
const COMPARE_QUESTIONS_MAX: usize = 2_000;

impl NemoApp {
    /// Crée une question en brouillon dans le cours explicite ou le contexte courant.
    /// Les IDs de topics et de ressources sont revalidés par le repository contre ce cours.
    pub fn create_question_draft(
        &self,
        payload: QuestionPayload,
        course_reference: Option<&str>,
    ) -> Result<(QuizQuestion, QuestionVersion), AppError> {
        payload.validate_new()?;
        let course = self.resolve_course_for_context(course_reference)?;
        if course.status == CourseStatus::Archived {
            return Err(super::resource_helpers::archived_course_refusal(
                &course,
                "on ne peut pas y créer de question",
            ));
        }
        Ok(self.repository.create_question_draft(course.id, &payload)?)
    }

    /// Cas d'usage typé de création d'une question brouillon.
    #[tracing::instrument(skip_all, fields(operation = "questions.create"))]
    pub fn create_question_draft_use_case(
        &self,
        input: &crate::CreateQuestionDraftInput,
    ) -> Result<ApplicationResult<(QuizQuestion, QuestionVersion)>, AppError> {
        self.create_question_draft(input.payload.clone(), input.course_reference.as_deref())
            .map(ApplicationResult::ok)
    }

    /// Toutes les questions d'un cours, page par page : aucune n'est perdue au-delà de la
    /// taille d'une page (quiz, export Anki, revue, résolution par référence).
    pub(crate) fn all_course_questions(
        &self,
        course_id: CourseId,
        state: Option<QuestionState>,
    ) -> Result<Vec<QuizQuestion>, CoreError> {
        let mut all = Vec::new();
        let mut offset = 0_usize;
        loop {
            let page = self.repository.list_questions_page(
                Some(course_id),
                state,
                offset,
                QUESTION_SCAN_PAGE_SIZE,
            )?;
            let page_len = page.len();
            all.extend(page);
            if page_len < QUESTION_SCAN_PAGE_SIZE {
                return Ok(all);
            }
            offset = offset.checked_add(page_len).ok_or_else(|| {
                CoreError::Conflict("banque de questions trop volumineuse".to_owned())
            })?;
        }
    }

    pub(super) fn load_question_prompt_history(
        &self,
        course_id: CourseId,
    ) -> Result<(HashSet<String>, Vec<String>), AppError> {
        let mut prompt_keys = HashSet::new();
        let mut prompt_examples = Vec::new();
        let mut offset = 0_usize;
        loop {
            let questions = self.repository.list_questions_page(
                Some(course_id),
                None,
                offset,
                QUESTION_SCAN_PAGE_SIZE,
            )?;
            let page_len = questions.len();
            for question in questions {
                if let Some(version) =
                    self.repository.list_question_versions(question.id)?.into_iter().next()
                {
                    prompt_keys.insert(normalize_question_prompt(&version.payload.prompt));
                    if prompt_examples.len() < 100 {
                        prompt_examples.push(version.payload.prompt);
                    }
                }
            }
            if page_len < QUESTION_SCAN_PAGE_SIZE {
                break;
            }
            offset = offset.checked_add(page_len).ok_or_else(|| {
                CoreError::Conflict("historique de questions trop volumineux".to_owned())
            })?;
        }
        Ok((prompt_keys, prompt_examples))
    }

    /// Liste les questions du cours ciblé, avec un aperçu de leur version la plus récente.
    pub fn list_questions(
        &self,
        course_reference: Option<&str>,
        state: Option<QuestionState>,
        limit: usize,
    ) -> Result<Vec<QuestionListEntry>, AppError> {
        Ok(self.list_questions_counted(course_reference, state, limit)?.0)
    }

    /// Comme `list_questions`, mais renvoie aussi le nombre total de questions correspondant
    /// au filtre, pour que l'appelant signale une troncature au lieu de la taire.
    fn list_questions_counted(
        &self,
        course_reference: Option<&str>,
        state: Option<QuestionState>,
        limit: usize,
    ) -> Result<(Vec<QuestionListEntry>, usize), AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        let questions = self.repository.list_questions(Some(course.id), state, limit)?;
        let total = if questions.len() >= limit {
            self.all_course_questions(course.id, state)?.len()
        } else {
            questions.len()
        };
        let entries = questions
            .into_iter()
            .map(|question| {
                let latest =
                    self.repository.list_question_versions(question.id)?.into_iter().next();
                Ok(QuestionListEntry {
                    question,
                    latest_version_no: latest.as_ref().map(|version| version.version_no),
                    latest_version_state: latest.as_ref().map(|version| version.state),
                    latest_prompt: latest.map(|version| version.payload.prompt),
                })
            })
            .collect::<Result<Vec<_>, AppError>>()?;
        Ok((entries, total))
    }

    /// Cas d'usage typé de consultation de la banque de questions.
    #[tracing::instrument(skip_all, fields(operation = "questions.list_questions"))]
    pub fn list_questions_use_case(
        &self,
        input: &crate::ListQuestionsInput,
    ) -> Result<ApplicationResult<Vec<QuestionListEntry>>, AppError> {
        let (entries, total) = self.list_questions_counted(
            input.course_reference.as_deref(),
            input.state,
            input.limit,
        )?;
        let shown = entries.len();
        let mut result = ApplicationResult::ok(entries);
        if total > shown {
            let advice = if input.limit < QUESTION_SCAN_PAGE_SIZE {
                format!(
                    "ajoute `--limit {}` (maximum {QUESTION_SCAN_PAGE_SIZE}) ou `--state`",
                    total.min(QUESTION_SCAN_PAGE_SIZE)
                )
            } else {
                "la limite maximale est atteinte ; ajoute `--state` pour filtrer".to_owned()
            };
            result = result.with_warning(format!(
                "{shown} {} sur {total} ; {advice}.",
                if shown <= 1 { "question affichée" } else { "questions affichées" }
            ));
        }
        Ok(result)
    }

    /// Compare les formulations de questions du cours sans supprimer ni fusionner les ressources.
    /// Cas d'usage typé de comparaison non destructive des formulations de questions.
    #[tracing::instrument(skip_all, fields(operation = "questions.compare_question_formulations"))]
    pub fn compare_question_formulations_use_case(
        &self,
        input: &crate::CompareQuestionFormulationsInput,
    ) -> Result<ApplicationResult<Vec<ResourceSimilarity>>, AppError> {
        let (comparisons, compared, total) = self.compare_question_formulations_counted(
            input.course_reference.as_deref(),
            input.limit,
        )?;
        let mut result = ApplicationResult::ok(comparisons);
        if total > compared {
            result = result.with_warning(format!(
                "{} sur {total} {} ; les doublons \
                 avec les autres ne sont pas signalés. {}",
                if compared <= 1 {
                    format!("seule {compared} question")
                } else {
                    format!("seules {compared} questions")
                },
                if compared <= 1 { "a été comparée" } else { "ont été comparées" },
                if input.limit < COMPARE_QUESTIONS_MAX {
                    format!(
                        "Ajoute `--limit {}` (maximum {COMPARE_QUESTIONS_MAX}) pour en comparer \
                         davantage.",
                        total.min(COMPARE_QUESTIONS_MAX)
                    )
                } else {
                    format!(
                        "La banque dépasse les {COMPARE_QUESTIONS_MAX} questions comparables en \
                         une fois ; retire les questions obsolètes."
                    )
                }
            ));
        }
        Ok(result)
    }

    pub fn compare_question_formulations(
        &self,
        course_reference: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ResourceSimilarity>, AppError> {
        Ok(self.compare_question_formulations_counted(course_reference, limit)?.0)
    }

    /// Renvoie les paires proches, le nombre de questions comparées et le total de la banque.
    fn compare_question_formulations_counted(
        &self,
        course_reference: Option<&str>,
        limit: usize,
    ) -> Result<(Vec<ResourceSimilarity>, usize, usize), AppError> {
        if limit == 0 || limit > COMPARE_QUESTIONS_MAX {
            return Err(CoreError::Conflict(format!(
                "la limite de comparaison doit être comprise entre 1 et {COMPARE_QUESTIONS_MAX}"
            ))
            .into());
        }
        let course = self.resolve_course_for_context(course_reference)?;
        let bank = self.all_course_questions(course.id, None)?;
        let total = bank.len();
        let entries = bank
            .into_iter()
            .take(limit)
            .map(|question| {
                let latest =
                    self.repository.list_question_versions(question.id)?.into_iter().next();
                Ok(QuestionListEntry {
                    question,
                    latest_version_no: latest.as_ref().map(|version| version.version_no),
                    latest_version_state: latest.as_ref().map(|version| version.state),
                    latest_prompt: latest.map(|version| version.payload.prompt),
                })
            })
            .collect::<Result<Vec<_>, AppError>>()?;
        let mut comparisons = Vec::new();
        for left_index in 0..entries.len() {
            let left = &entries[left_index];
            let Some(left_text) = left.latest_prompt.as_deref() else {
                continue;
            };
            for right in entries.iter().skip(left_index + 1) {
                let Some(right_text) = right.latest_prompt.as_deref() else {
                    continue;
                };
                let result = crate::compare_resource_text(
                    &left.question.id.to_string(),
                    left_text,
                    &right.question.id.to_string(),
                    right_text,
                );
                if result.exact_duplicate || result.similarity_percent >= 60 {
                    comparisons.push(result);
                }
            }
        }
        Ok((comparisons, entries.len(), total))
    }

    /// Affiche une question et toutes ses versions sans modifier le contexte courant.
    pub fn show_question(
        &self,
        reference: &str,
        course_reference: Option<&str>,
    ) -> Result<QuestionDetails, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        let question = self.resolve_question_for_course(course.id, reference)?;
        let versions = self.repository.list_question_versions(question.id)?;
        Ok(QuestionDetails { question, versions })
    }

    /// Cas d'usage typé de consultation détaillée d'une question.
    #[tracing::instrument(skip_all, fields(operation = "questions.show_question"))]
    pub fn show_question_use_case(
        &self,
        input: &crate::ShowQuestionInput,
    ) -> Result<ApplicationResult<QuestionDetails>, AppError> {
        self.show_question(&input.question_reference, input.course_reference.as_deref())
            .map(ApplicationResult::ok)
    }

    /// Crée une nouvelle version brouillon ; les versions antérieures restent immuables.
    pub fn revise_question(
        &self,
        reference: &str,
        payload: QuestionPayload,
        course_reference: Option<&str>,
    ) -> Result<QuestionVersion, AppError> {
        payload.validate_new()?;
        let course = self.resolve_course_for_context(course_reference)?;
        if course.status == CourseStatus::Archived {
            return Err(super::resource_helpers::archived_course_refusal(
                &course,
                "on ne peut pas y réviser de question",
            ));
        }
        let question = self.resolve_question_for_course(course.id, reference)?;
        Ok(self.repository.create_question_revision(question.id, &payload)?)
    }

    /// Cas d'usage typé de création d'une nouvelle version brouillon.
    #[tracing::instrument(skip_all, fields(operation = "questions.revise_question"))]
    pub fn revise_question_use_case(
        &self,
        input: &crate::ReviseQuestionInput,
    ) -> Result<ApplicationResult<QuestionVersion>, AppError> {
        self.revise_question(
            &input.question_reference,
            input.payload.clone(),
            input.course_reference.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    /// Vérifie, sans rien modifier, qu'une question existe et que son cours accepte encore
    /// des opérations : la confirmation d'un archivage ne porte que sur ce qui est faisable.
    pub fn check_question_archivable(
        &self,
        reference: &str,
        course_reference: Option<&str>,
    ) -> Result<(), AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        ensure_course_accepts_operations(&course)?;
        self.resolve_question_for_course(course.id, reference)?;
        Ok(())
    }

    /// Archive une question et toutes ses versions sans effacer son historique.
    pub fn archive_question(
        &self,
        reference: &str,
        course_reference: Option<&str>,
    ) -> Result<QuizQuestion, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        ensure_course_accepts_operations(&course)?;
        let question = self.resolve_question_for_course(course.id, reference)?;
        Ok(self.repository.archive_question(question.id)?)
    }

    /// Cas d'usage typé d'archivage d'une question sans suppression d'historique.
    #[tracing::instrument(skip_all, fields(operation = "questions.archive_question"))]
    pub fn archive_question_use_case(
        &self,
        input: &crate::ArchiveQuestionInput,
    ) -> Result<ApplicationResult<QuizQuestion>, AppError> {
        self.archive_question(&input.question_reference, input.course_reference.as_deref())
            .map(ApplicationResult::ok)
    }

    /// Liste les versions immuables d'une question.
    pub fn list_question_versions(
        &self,
        reference: &str,
        course_reference: Option<&str>,
    ) -> Result<Vec<QuestionVersion>, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        let question = self.resolve_question_for_course(course.id, reference)?;
        Ok(self.repository.list_question_versions(question.id)?)
    }

    /// Cas d'usage typé de consultation des versions immuables d'une question.
    #[tracing::instrument(skip_all, fields(operation = "questions.list_question_versions"))]
    pub fn list_question_versions_use_case(
        &self,
        input: &crate::ListQuestionVersionsInput,
    ) -> Result<ApplicationResult<Vec<QuestionVersion>>, AppError> {
        self.list_question_versions(&input.question_reference, input.course_reference.as_deref())
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de démarrage d'une revue humaine des versions de questions.
    #[tracing::instrument(
        skip_all,
        fields(operation = "questions.start_question_review_iteration")
    )]
    pub fn start_question_review_iteration_use_case(
        &self,
        input: &crate::StartQuestionReviewIterationInput,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.start_question_review_iteration(input.course_reference.as_deref())
            .map(ApplicationResult::ok)
    }

    /// Démarre une revue humaine itérative des dernières versions de questions en brouillon.
    /// Les décisions restent provisoires jusqu'à la confirmation du récapitulatif.
    pub fn start_question_review_iteration(
        &self,
        course_reference: Option<&str>,
    ) -> Result<ReviewIteration, AppError> {
        if let Some(current) = self.repository.current_review_iteration()? {
            return Err(super::review_iterations::review_iteration_already_open(&current).into());
        }

        let course = self.resolve_course_for_context(course_reference)?;
        if course.status == CourseStatus::Archived {
            return Err(super::resource_helpers::archived_course_refusal(
                &course,
                "on ne peut pas y revoir ni y activer de questions",
            ));
        }
        let options = vec![
            ReviewOption::new(
                "approve",
                "Approuver",
                Some("Activer cette version dans la banque de questions".to_owned()),
                true,
            )?,
            ReviewOption::new(
                "reject",
                "Rejeter",
                Some("Refuser cette version sans supprimer son historique".to_owned()),
                false,
            )?,
            ReviewOption::new(
                "defer",
                "Reporter",
                Some("Laisser cette version en brouillon pour une revue ultérieure".to_owned()),
                false,
            )?,
            ReviewOption::new(
                "respond",
                "Donner un avis",
                Some("Conserver une remarque sans modifier la question".to_owned()),
                false,
            )?,
        ];

        let mut items = Vec::new();
        for question in self.all_course_questions(course.id, None)? {
            if question.state == QuestionState::Archived {
                continue;
            }
            let Some(version) =
                self.repository.list_question_versions(question.id)?.into_iter().next()
            else {
                continue;
            };
            if !matches!(
                version.state,
                QuestionVersionState::Draft | QuestionVersionState::PendingReview
            ) {
                continue;
            }

            let prompt_preview = version.payload.prompt.chars().take(220).collect::<String>();
            let summary = format!(
                "{} · {} notion(s) · {} preuve(s) · {}",
                question.question_type.label(),
                version.payload.topic_ids.len(),
                version.payload.evidence.len(),
                prompt_preview,
            );
            let details = serde_json::json!({
                "question_id": question.id.to_string(),
                "question_version_id": version.id.to_string(),
                "version_no": version.version_no,
                "question_type": question.question_type.as_str(),
                "prompt": version.payload.prompt,
                "options": version.payload.options,
                "correct_option_ids": version.payload.correct_option_ids,
                "explanation": version.payload.explanation,
                "topic_ids": version.payload.topic_ids,
                "evidence": version.payload.evidence,
                "question_state": question.state.as_str(),
                "version_state": version.state.as_str(),
                "active_version_id": question.active_version_id.map(|id| id.to_string()),
            });
            items.push(ReviewIterationItem::new(
                version.id.to_string(),
                "question_version",
                format!(
                    "{} · {} · v{}",
                    question.question_type.label(),
                    version.id.short_ref(),
                    version.version_no,
                ),
                summary,
                details,
                options.clone(),
            )?);
        }

        if items.is_empty() {
            return Err(CoreError::NotFound {
                entity: "version de question en attente de revue",
                reference: course.name,
            }
            .into());
        }

        let iteration = ReviewIteration::new(
            "question_versions",
            "course",
            course.id.to_string(),
            format!("Revue des questions — {}", course.name),
            items,
        )?;
        self.repository.create_review_iteration(&iteration)?;
        Ok(iteration)
    }

    pub(super) fn apply_question_version_review_iteration(
        &self,
        iteration: &ReviewIteration,
    ) -> Result<(), AppError> {
        let course_id = iteration.scope_ref.parse::<CourseId>().map_err(|_| {
            CoreError::Conflict(
                "le cours associé à cette revue de questions est invalide".to_owned(),
            )
        })?;
        // Une revue ouverte avant l'archivage du cours ne s'applique plus ensuite.
        self.ensure_operations_allowed(course_id)?;
        let mut actions = Vec::new();
        for item in &iteration.items {
            let version_id = item.item_ref.parse::<QuestionVersionId>()?;
            let version = self.repository.get_question_version(version_id)?.ok_or_else(|| {
                CoreError::NotFound {
                    entity: "version de question",
                    reference: item.item_ref.clone(),
                }
            })?;
            let question = self.repository.get_question(version.question_id)?.ok_or_else(|| {
                CoreError::NotFound {
                    entity: "question",
                    reference: version.question_id.to_string(),
                }
            })?;
            if question.course_id != course_id {
                return Err(CoreError::Conflict(
                    "une question de cette revue n'appartient pas au cours indiqué par son périmètre".to_owned(),
                ).into());
            }

            if matches!(item.selected_option.as_deref(), Some("approve" | "reject")) {
                let latest_no = self
                    .repository
                    .list_question_versions(question.id)?
                    .into_iter()
                    .map(|candidate| candidate.version_no)
                    .max()
                    .unwrap_or(version.version_no);
                if version.version_no != latest_no {
                    return Err(CoreError::Conflict(format!(
                        "la question {} a été révisée depuis le début de la revue : la version \
                         v{} n'est plus la dernière (v{latest_no}) et aucun choix n'a été \
                         appliqué. Reporte l'élément {} avec `nemo iter choose <version> defer`, \
                         puis relance `nemo iter confirm`, ou annule la revue avec `nemo iter cancel` \
                         et reprends-la avec `nemo iter start questions`.",
                        question.id.short_ref(),
                        version.version_no,
                        version.id.short_ref(),
                    ))
                    .into());
                }
            }

            match item.selected_option.as_deref() {
                Some("approve") => actions.push(QuestionVersionReviewAction {
                    version_id,
                    action: QuestionVersionReviewActionKind::Approve,
                }),
                Some("reject") => actions.push(QuestionVersionReviewAction {
                    version_id,
                    action: QuestionVersionReviewActionKind::Reject,
                }),
                Some("defer") | Some("respond") => {}
                Some(other) => {
                    return Err(CoreError::Conflict(format!(
                        "choix non pris en charge par l'adaptateur questions : {other}"
                    ))
                    .into());
                }
                None => {
                    return Err(CoreError::Conflict(
                        "un élément du récapitulatif ne possède pas de décision".to_owned(),
                    )
                    .into());
                }
            }
        }
        self.repository.apply_question_version_review_actions(&actions)?;
        Ok(())
    }
}
