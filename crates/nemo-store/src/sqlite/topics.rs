use super::*;

mod crud;
mod links;
mod merge;
mod suggestions;

use suggestions::pending_suggestion_with_target;

impl TopicRepository for SqliteStore {
    fn create_topic(&self, topic: &Topic) -> CoreResult<()> {
        self.create_topic_impl(topic)
    }

    fn get_topic(&self, id: TopicId) -> CoreResult<Option<Topic>> {
        self.get_topic_impl(id)
    }

    fn list_topics(&self, course_id: CourseId) -> CoreResult<Vec<Topic>> {
        self.list_topics_impl(course_id)
    }

    fn update_topic(&self, topic: &Topic) -> CoreResult<()> {
        self.update_topic_impl(topic)
    }

    fn merge_topics(&self, source: TopicId, target: TopicId) -> CoreResult<Topic> {
        self.merge_topics_impl(source, target)
    }

    fn create_topic_relation(&self, relation: &TopicRelation) -> CoreResult<()> {
        self.create_topic_relation_impl(relation)
    }

    fn list_topic_relations(&self, topic_id: TopicId) -> CoreResult<Vec<TopicRelation>> {
        self.list_topic_relations_impl(topic_id)
    }

    fn attach_topic_to_session(&self, topic_id: TopicId, session_id: SessionId) -> CoreResult<()> {
        self.attach_topic_to_session_impl(topic_id, session_id)
    }

    fn detach_topic_from_session(
        &self,
        topic_id: TopicId,
        session_id: SessionId,
    ) -> CoreResult<()> {
        self.detach_topic_from_session_impl(topic_id, session_id)
    }

    fn attach_topic_to_material(
        &self,
        topic_id: TopicId,
        material_id: MaterialId,
    ) -> CoreResult<()> {
        self.attach_topic_to_material_impl(topic_id, material_id)
    }

    fn detach_topic_from_material(
        &self,
        topic_id: TopicId,
        material_id: MaterialId,
    ) -> CoreResult<()> {
        self.detach_topic_from_material_impl(topic_id, material_id)
    }

    fn create_topic_suggestion_run(
        &self,
        run_id: &str,
        provider: &str,
        model: &str,
        input_manifest_path: &str,
        output_path: Option<&str>,
        validation_state: &str,
        created_at: &str,
        suggestions: &[TopicSuggestion],
    ) -> CoreResult<Vec<TopicSuggestion>> {
        if run_id.trim().is_empty()
            || provider.trim().is_empty()
            || model.trim().is_empty()
            || input_manifest_path.trim().is_empty()
            || created_at.trim().is_empty()
            || !matches!(validation_state, "valid" | "invalid" | "failed")
            || (validation_state == "valid" && suggestions.is_empty())
            || (validation_state != "valid" && !suggestions.is_empty())
        {
            return Err(CoreError::Conflict(
                "métadonnées de run de suggestions invalides".to_owned(),
            ));
        }
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let mut unique_targets = HashSet::with_capacity(suggestions.len());
        let mut persisted = Vec::with_capacity(suggestions.len());
        transaction.execute(
            "INSERT INTO assistance_runs(id,purpose,provider,model,input_manifest_path,output_path,validation_state,created_at)
             VALUES (?1,'topic_suggestions',?2,?3,?4,?5,?6,?7)",
            params![run_id, provider, model, input_manifest_path, output_path, validation_state, created_at],
        ).map_err(map_sql_error)?;
        for suggestion in suggestions {
            let target_key = match (
                suggestion.suggested_topic_id,
                suggestion.suggested_label.as_deref(),
            ) {
                (Some(topic_id), None) => format!("id:{topic_id}"),
                (None, Some(label)) if !label.trim().is_empty() => {
                    format!("label:{}", label.trim().to_lowercase())
                }
                _ => return Err(CoreError::Conflict(
                    "une suggestion doit cibler exactement un topic existant ou un nouveau label"
                        .to_owned(),
                )),
            };
            if suggestion.model_run_id != run_id
                || suggestion.state != TopicSuggestionState::Pending
                || !suggestion.confidence.is_finite()
                || !(0.0..=1.0).contains(&suggestion.confidence)
                || suggestion.evidence.is_empty()
                || suggestion.evidence.len() > 16
                || suggestion.reason.trim().is_empty()
                || !unique_targets.insert(target_key)
            {
                return Err(CoreError::Conflict(
                    "suggestion associée à un run différent, déjà décidée, dupliquée ou invalide"
                        .to_owned(),
                ));
            }
            let session_course: Option<(String, String)> = transaction
                .query_row(
                    "SELECT s.course_id,c.status FROM sessions s JOIN courses c ON c.id=s.course_id
                 WHERE s.id=?1 AND s.status<>'archived'",
                    params![suggestion.target_session_id.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(map_sql_error)?;
            let Some((course_id, course_status)) = session_course else {
                return Err(CoreError::NotFound {
                    entity: "séance cible",
                    reference: suggestion.target_session_id.to_string(),
                });
            };
            if course_status == "archived" {
                return Err(CoreError::Conflict(
                    "les suggestions sont interdites dans un cours archivé".to_owned(),
                ));
            }
            let target_session_id = suggestion.target_session_id.to_string();
            for evidence in &suggestion.evidence {
                if evidence
                    .session_id
                    .as_deref()
                    .is_some_and(|value| value != target_session_id.as_str())
                {
                    return Err(CoreError::Conflict(
                        "la séance indiquée par une preuve ne correspond pas à la séance cible"
                            .to_owned(),
                    ));
                }
                let linked_source = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM session_materials WHERE session_id=?1 AND material_id=?2)",
                    params![&target_session_id, &evidence.resource_id],
                    |row| row.get::<_, bool>(0),
                ).map_err(map_sql_error)?;
                if !linked_source {
                    return Err(CoreError::Conflict(
                        "une preuve de suggestion ne provient pas d'une ressource liée à la séance"
                            .to_owned(),
                    ));
                }
            }
            if let Some(topic_id) = suggestion.suggested_topic_id {
                let topic_course: Option<String> = transaction
                    .query_row(
                        "SELECT course_id FROM topics WHERE id=?1 AND review_state='approved'",
                        params![topic_id.to_string()],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(map_sql_error)?;
                if topic_course.as_deref() != Some(course_id.as_str()) {
                    return Err(CoreError::Conflict(
                        "la suggestion référence un topic absent, non approuvé ou hors du cours"
                            .to_owned(),
                    ));
                }
            }
            let evidence_json = serde_json::to_string(&suggestion.evidence).map_err(|error| {
                CoreError::Persistence(format!("sérialisation des preuves de topic : {error}"))
            })?;
            // Une proposition qui vise la même cible qu'une suggestion encore en
            // attente pour la séance la remplace sur place : même identifiant,
            // contenu du nouveau run. Les suggestions décidées ne sont jamais modifiées.
            let replaced = pending_suggestion_with_target(
                &transaction,
                &target_session_id,
                suggestion.suggested_topic_id.map(|value| value.to_string()).as_deref(),
                suggestion.suggested_label.as_deref(),
            )?;
            let effective_id = if let Some(existing_id) = replaced {
                transaction
                    .execute(
                        "UPDATE tag_suggestions SET model_run_id=?2,confidence=?3,reason=?4,evidence_json=?5
                         WHERE id=?1 AND state='pending'",
                        params![
                            existing_id,
                            run_id,
                            suggestion.confidence,
                            suggestion.reason,
                            evidence_json,
                        ],
                    )
                    .map_err(map_sql_error)?;
                existing_id
            } else {
                let id = suggestion.id.to_string();
                transaction.execute(
                    "INSERT INTO tag_suggestions(id,target_type,target_id,suggested_label,canonical_topic_id,model_run_id,confidence,state,created_at,reason,evidence_json)
                     VALUES (?1,'session',?2,?3,?4,?5,?6,'pending',?7,?8,?9)",
                    params![
                        id,
                        target_session_id,
                        suggestion.suggested_label,
                        suggestion.suggested_topic_id.map(|value| value.to_string()),
                        run_id,
                        suggestion.confidence,
                        suggestion.created_at.to_rfc3339(),
                        suggestion.reason,
                        evidence_json,
                    ],
                ).map_err(map_sql_error)?;
                id
            };
            let stored = transaction
                .query_row(
                    "SELECT id,target_id,suggested_label,canonical_topic_id,model_run_id,confidence,state,created_at,reason,evidence_json
                     FROM tag_suggestions WHERE id=?1",
                    params![effective_id],
                    row_to_topic_suggestion,
                )
                .map_err(map_sql_error)?;
            persisted.push(stored);
        }
        transaction.commit().map_err(map_sql_error)?;
        Ok(persisted)
    }

    fn list_topic_suggestions(
        &self,
        course_id: Option<CourseId>,
        state: Option<TopicSuggestionState>,
    ) -> CoreResult<Vec<TopicSuggestion>> {
        self.list_topic_suggestions_impl(course_id, state)
    }

    fn get_topic_suggestion(&self, id: TopicSuggestionId) -> CoreResult<Option<TopicSuggestion>> {
        self.get_topic_suggestion_impl(id)
    }

    fn accept_topic_suggestion(
        &self,
        id: TopicSuggestionId,
        proposed_topic: Option<&Topic>,
    ) -> CoreResult<TopicSuggestion> {
        self.accept_topic_suggestion_impl(id, proposed_topic)
    }

    fn reject_topic_suggestion(&self, id: TopicSuggestionId) -> CoreResult<TopicSuggestion> {
        self.reject_topic_suggestion_impl(id)
    }

    fn apply_topic_suggestion_review_actions(
        &self,
        actions: &[TopicSuggestionReviewAction],
    ) -> CoreResult<Vec<TopicSuggestion>> {
        self.apply_topic_suggestion_review_actions_impl(actions)
    }
}

fn validate_topic_terms_unique(
    connection: &Connection,
    candidate: &Topic,
    ignored_ids: &[TopicId],
) -> CoreResult<()> {
    let candidate_terms = std::iter::once(candidate.name.as_str())
        .chain(std::iter::once(candidate.slug.as_str()))
        .chain(candidate.aliases.iter().map(String::as_str))
        .map(str::to_lowercase)
        .collect::<HashSet<_>>();
    let mut statement = connection
        .prepare(
            "SELECT id,course_id,name,slug,parent_id,aliases_json,description,review_state
         FROM topics WHERE course_id=?1",
        )
        .map_err(map_sql_error)?;
    let existing_topics = collect_rows(
        statement
            .query_map(params![candidate.course_id.to_string()], row_to_topic)
            .map_err(map_sql_error)?,
    )?;
    for existing in existing_topics {
        if ignored_ids.contains(&existing.id) {
            continue;
        }
        let mut terms = std::iter::once(existing.name.as_str())
            .chain(std::iter::once(existing.slug.as_str()))
            .chain(existing.aliases.iter().map(String::as_str));
        if terms.any(|term| candidate_terms.contains(&term.to_lowercase())) {
            return Err(CoreError::Conflict(format!(
                "le nom, le slug ou un alias du topic entre en collision avec `{}`",
                existing.name,
            )));
        }
    }
    Ok(())
}

pub(super) fn validate_topic_course_active(
    connection: &Connection,
    course_id: CourseId,
) -> CoreResult<()> {
    let status: Option<String> = connection
        .query_row(
            "SELECT status FROM courses WHERE id=?1",
            params![course_id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(map_sql_error)?;
    match status.as_deref() {
        // Un cours terminé fige ses sources, pas sa taxonomie ni ses questions.
        Some("active" | "ended") => Ok(()),
        Some("archived") => Err(CoreError::Conflict(
            "le cours est archivé ; sa taxonomie est en lecture seule".to_owned(),
        )),
        Some(_) => Err(CoreError::Conflict("état du cours non reconnu".to_owned())),
        None => {
            Err(CoreError::NotFound { entity: "cours du topic", reference: course_id.to_string() })
        }
    }
}

fn validate_topic_parent(
    connection: &Connection,
    course_id: CourseId,
    parent_id: Option<TopicId>,
    topic_id: Option<TopicId>,
) -> CoreResult<()> {
    let Some(parent_id) = parent_id else {
        return Ok(());
    };
    if topic_id == Some(parent_id) {
        return Err(CoreError::Conflict("un topic ne peut pas être son propre parent".to_owned()));
    }
    let parent_course: Option<String> = connection
        .query_row(
            "SELECT course_id FROM topics WHERE id=?1",
            params![parent_id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(map_sql_error)?;
    match parent_course {
        Some(parent_course) if parent_course == course_id.to_string() => {}
        Some(_) => {
            return Err(CoreError::Conflict(
                "un topic parent doit appartenir au même cours".to_owned(),
            ));
        }
        None => {
            return Err(CoreError::NotFound {
                entity: "topic parent",
                reference: parent_id.to_string(),
            });
        }
    }
    if let Some(topic_id) = topic_id {
        let creates_cycle = connection
            .query_row(
                "WITH RECURSIVE ancestors(id,parent_id) AS (
                SELECT id,parent_id FROM topics WHERE id=?1
                UNION
                SELECT parent.id,parent.parent_id
                FROM topics parent JOIN ancestors child ON parent.id=child.parent_id
             )
             SELECT EXISTS(SELECT 1 FROM ancestors WHERE id=?2)",
                params![parent_id.to_string(), topic_id.to_string()],
                |row| row.get::<_, bool>(0),
            )
            .map_err(map_sql_error)?;
        if creates_cycle {
            return Err(CoreError::Conflict(
                "la hiérarchie des topics ne peut pas contenir de cycle".to_owned(),
            ));
        }
    }
    Ok(())
}
