//! Suggestions de topics : génération, revue, acceptation et rejet.

use super::*;

impl SqliteStore {
    pub(super) fn list_topic_suggestions_impl(
        &self,
        course_id: Option<CourseId>,
        state: Option<TopicSuggestionState>,
    ) -> CoreResult<Vec<TopicSuggestion>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection.prepare(
            "SELECT ts.id,ts.target_id,ts.suggested_label,ts.canonical_topic_id,ts.model_run_id,ts.confidence,ts.state,ts.created_at,ts.reason,ts.evidence_json
             FROM tag_suggestions ts JOIN sessions s ON s.id=ts.target_id
             WHERE ts.target_type='session' AND ts.model_run_id IS NOT NULL AND ts.evidence_json<>'[]'
               AND (?1 IS NULL OR s.course_id=?1) AND (?2 IS NULL OR ts.state=?2)
             ORDER BY ts.created_at DESC,ts.id DESC"
        ).map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(
                    params![
                        course_id.map(|value| value.to_string()),
                        state.map(|value| value.as_str())
                    ],
                    row_to_topic_suggestion,
                )
                .map_err(map_sql_error)?,
        )
    }

    pub(super) fn get_topic_suggestion_impl(
        &self,
        id: TopicSuggestionId,
    ) -> CoreResult<Option<TopicSuggestion>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection.query_row(
            "SELECT id,target_id,suggested_label,canonical_topic_id,model_run_id,confidence,state,created_at,reason,evidence_json
             FROM tag_suggestions WHERE id=?1 AND target_type='session' AND model_run_id IS NOT NULL AND evidence_json<>'[]'",
            params![id.to_string()],
            row_to_topic_suggestion,
        ).optional().map_err(map_sql_error)
    }

    pub(super) fn accept_topic_suggestion_impl(
        &self,
        id: TopicSuggestionId,
        proposed_topic: Option<&Topic>,
    ) -> CoreResult<TopicSuggestion> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let mut suggestion = transaction.query_row(
            "SELECT id,target_id,suggested_label,canonical_topic_id,model_run_id,confidence,state,created_at,reason,evidence_json
             FROM tag_suggestions WHERE id=?1 AND target_type='session' AND model_run_id IS NOT NULL AND evidence_json<>'[]'",
            params![id.to_string()], row_to_topic_suggestion,
        ).optional().map_err(map_sql_error)?
            .ok_or_else(|| CoreError::NotFound { entity: "suggestion topic", reference: id.to_string() })?;
        if suggestion.state != TopicSuggestionState::Pending {
            return Err(CoreError::Conflict(
                "cette suggestion a déjà été acceptée ou rejetée".to_owned(),
            ));
        }
        let (course_id, session_status): (String, String) = transaction
            .query_row(
                "SELECT s.course_id,s.status FROM sessions s JOIN courses c ON c.id=s.course_id
             WHERE s.id=?1 AND c.status<>'archived'",
                params![suggestion.target_session_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(map_sql_error)?
            .ok_or_else(|| {
                CoreError::Conflict("la séance ou son cours n'est plus actif".to_owned())
            })?;
        if session_status == "archived" {
            return Err(CoreError::Conflict(
                "impossible d'accepter une suggestion sur une séance archivée".to_owned(),
            ));
        }
        let topic_id = match suggestion.suggested_topic_id {
            Some(topic_id) => {
                if proposed_topic.is_some() {
                    return Err(CoreError::Conflict(
                        "une suggestion de topic existant ne doit pas recevoir un nouveau topic"
                            .to_owned(),
                    ));
                }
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
                        "le topic suggéré n'est plus approuvé dans le cours cible".to_owned(),
                    ));
                }
                topic_id
            }
            None => {
                let topic = proposed_topic.ok_or_else(|| {
                    CoreError::Conflict(
                        "la suggestion d'un nouveau label exige un topic construit".to_owned(),
                    )
                })?;
                if topic.course_id.to_string() != course_id
                    || suggestion.suggested_label.as_deref() != Some(topic.name.as_str())
                {
                    return Err(CoreError::Conflict(
                        "le nouveau topic ne correspond pas au cours ou au label suggéré"
                            .to_owned(),
                    ));
                }
                // Un label déjà porté par un topic approuvé du cours (nom ou alias, casse
                // ignorée) rattache la séance à ce topic au lieu d'échouer : deux suggestions
                // du même label, même dans un lot, aboutissent au même topic.
                match approved_topic_matching(&transaction, topic)? {
                    Some(existing) => existing,
                    None => {
                        validate_topic_course_active(&transaction, topic.course_id)?;
                        validate_topic_parent(
                            &transaction,
                            topic.course_id,
                            topic.parent_id,
                            Some(topic.id),
                        )?;
                        validate_topic_terms_unique(&transaction, topic, &[])?;
                        let aliases_json =
                            serde_json::to_string(&topic.aliases).map_err(|error| {
                                CoreError::Persistence(format!(
                                    "sérialisation des alias du topic : {error}"
                                ))
                            })?;
                        transaction.execute(
                            "INSERT INTO topics(id,course_id,name,slug,parent_id,aliases_json,description,review_state)
                             VALUES (?1,?2,?3,?4,?5,?6,?7,'approved')",
                            params![topic.id.to_string(),topic.course_id.to_string(),topic.name,topic.slug,
                                topic.parent_id.map(|value| value.to_string()),aliases_json,topic.description],
                        ).map_err(map_sql_error)?;
                        topic.id
                    }
                }
            }
        };
        transaction.execute(
            "INSERT INTO session_topics(session_id,topic_id,origin,confidence) VALUES (?1,?2,'assistant',?3)
             ON CONFLICT(session_id,topic_id) DO UPDATE SET
               origin=CASE WHEN session_topics.origin='manual' THEN 'manual' ELSE 'assistant' END,
               confidence=CASE WHEN session_topics.origin='manual' THEN NULL ELSE COALESCE(session_topics.confidence,excluded.confidence) END",
            params![suggestion.target_session_id.to_string(),topic_id.to_string(),suggestion.confidence],
        ).map_err(map_sql_error)?;
        transaction.execute(
            "UPDATE tag_suggestions SET canonical_topic_id=?1,state='accepted' WHERE id=?2 AND state='pending'",
            params![topic_id.to_string(),id.to_string()],
        ).map_err(map_sql_error)?;
        suggestion.suggested_topic_id = Some(topic_id);
        suggestion.state = TopicSuggestionState::Accepted;
        transaction.commit().map_err(map_sql_error)?;
        Ok(suggestion)
    }

    pub(super) fn reject_topic_suggestion_impl(
        &self,
        id: TopicSuggestionId,
    ) -> CoreResult<TopicSuggestion> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let mut suggestion = transaction.query_row(
            "SELECT id,target_id,suggested_label,canonical_topic_id,model_run_id,confidence,state,created_at,reason,evidence_json
             FROM tag_suggestions WHERE id=?1 AND target_type='session' AND model_run_id IS NOT NULL AND evidence_json<>'[]'",
            params![id.to_string()], row_to_topic_suggestion,
        ).optional().map_err(map_sql_error)?
            .ok_or_else(|| CoreError::NotFound { entity: "suggestion topic", reference: id.to_string() })?;
        if suggestion.state != TopicSuggestionState::Pending {
            return Err(CoreError::Conflict(
                "cette suggestion a déjà été acceptée ou rejetée".to_owned(),
            ));
        }
        transaction
            .execute(
                "UPDATE tag_suggestions SET state='rejected' WHERE id=?1 AND state='pending'",
                params![id.to_string()],
            )
            .map_err(map_sql_error)?;
        suggestion.state = TopicSuggestionState::Rejected;
        transaction.commit().map_err(map_sql_error)?;
        Ok(suggestion)
    }

    pub(super) fn apply_topic_suggestion_review_actions_impl(
        &self,
        actions: &[TopicSuggestionReviewAction],
    ) -> CoreResult<Vec<TopicSuggestion>> {
        if actions.is_empty() || actions.len() > 500 {
            return Err(CoreError::Conflict(
                "la revue groupée doit contenir entre 1 et 500 décisions".to_owned(),
            ));
        }
        let mut unique_ids = HashSet::with_capacity(actions.len());
        if actions.iter().any(|action| !unique_ids.insert(action.suggestion_id)) {
            return Err(CoreError::Conflict(
                "une suggestion apparaît plusieurs fois dans la revue groupée".to_owned(),
            ));
        }
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let mut suggestions = Vec::with_capacity(actions.len());

        // Prévalidation complète avant toute mutation : un élément périmé annule tout le lot.
        for action in actions {
            let suggestion = transaction.query_row(
                "SELECT id,target_id,suggested_label,canonical_topic_id,model_run_id,confidence,state,created_at,reason,evidence_json
                 FROM tag_suggestions WHERE id=?1 AND target_type='session' AND model_run_id IS NOT NULL AND evidence_json<>'[]'",
                params![action.suggestion_id.to_string()], row_to_topic_suggestion,
            ).optional().map_err(map_sql_error)?
                .ok_or_else(|| CoreError::NotFound { entity: "suggestion topic", reference: action.suggestion_id.to_string() })?;
            let already_applied = matches!(
                (action.action, suggestion.state),
                (TopicSuggestionReviewActionKind::Accept, TopicSuggestionState::Accepted)
                    | (TopicSuggestionReviewActionKind::Reject, TopicSuggestionState::Rejected)
            );
            if suggestion.state != TopicSuggestionState::Pending && !already_applied {
                return Err(CoreError::Conflict(format!(
                    "la suggestion {} a déjà reçu une décision différente",
                    action.suggestion_id.short_ref()
                )));
            }
            if already_applied {
                suggestions.push(suggestion);
                continue;
            }
            match action.action {
                TopicSuggestionReviewActionKind::Reject if action.proposed_topic.is_some() => {
                    return Err(CoreError::Conflict(
                        "une décision de rejet ne peut pas contenir de nouveau topic".to_owned(),
                    ));
                }
                TopicSuggestionReviewActionKind::Accept
                    if suggestion.suggested_topic_id.is_some()
                        && action.proposed_topic.is_some() =>
                {
                    return Err(CoreError::Conflict(
                        "une suggestion de topic existant ne peut pas créer un nouveau topic"
                            .to_owned(),
                    ));
                }
                TopicSuggestionReviewActionKind::Accept
                    if suggestion.suggested_topic_id.is_none()
                        && action.proposed_topic.is_none() =>
                {
                    return Err(CoreError::Conflict(
                        "l'acceptation d'un nouveau label exige un topic validé".to_owned(),
                    ));
                }
                _ => {}
            }
            suggestions.push(suggestion);
        }

        let mut updated = Vec::with_capacity(actions.len());
        for (action, mut suggestion) in actions.iter().zip(suggestions) {
            if matches!(
                (action.action, suggestion.state),
                (TopicSuggestionReviewActionKind::Accept, TopicSuggestionState::Accepted)
                    | (TopicSuggestionReviewActionKind::Reject, TopicSuggestionState::Rejected)
            ) {
                updated.push(suggestion);
                continue;
            }
            match action.action {
                TopicSuggestionReviewActionKind::Reject => {
                    let changed = transaction.execute(
                        "UPDATE tag_suggestions SET state='rejected' WHERE id=?1 AND state='pending'",
                        params![action.suggestion_id.to_string()],
                    ).map_err(map_sql_error)?;
                    if changed != 1 {
                        return Err(CoreError::Conflict(
                            "la suggestion a changé pendant la validation groupée".to_owned(),
                        ));
                    }
                    suggestion.state = TopicSuggestionState::Rejected;
                }
                TopicSuggestionReviewActionKind::Accept => {
                    let (course_id, session_status): (String, String) = transaction.query_row(
                        "SELECT s.course_id,s.status FROM sessions s JOIN courses c ON c.id=s.course_id
                         WHERE s.id=?1 AND c.status<>'archived'",
                        params![suggestion.target_session_id.to_string()],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    ).optional().map_err(map_sql_error)?
                        .ok_or_else(|| CoreError::Conflict("la séance ou son cours n'est plus actif".to_owned()))?;
                    if session_status == "archived" {
                        return Err(CoreError::Conflict(
                            "impossible d'accepter une suggestion sur une séance archivée"
                                .to_owned(),
                        ));
                    }
                    let topic_id = match suggestion.suggested_topic_id {
                        Some(topic_id) => {
                            let topic_course: Option<String> = transaction.query_row(
                                "SELECT course_id FROM topics WHERE id=?1 AND review_state='approved'",
                                params![topic_id.to_string()], |row| row.get(0),
                            ).optional().map_err(map_sql_error)?;
                            if topic_course.as_deref() != Some(course_id.as_str()) {
                                return Err(CoreError::Conflict(
                                    "le topic suggéré n'est plus approuvé dans le cours cible"
                                        .to_owned(),
                                ));
                            }
                            topic_id
                        }
                        None => {
                            let topic = action.proposed_topic.as_ref().ok_or_else(|| {
                                CoreError::Conflict("la suggestion ne contient pas le topic à créer ; relis-la avec `nemo topics suggestions`".to_owned())
                            })?;
                            if topic.course_id.to_string() != course_id
                                || suggestion.suggested_label.as_deref()
                                    != Some(topic.name.as_str())
                            {
                                return Err(CoreError::Conflict("le nouveau topic ne correspond pas au cours ou au label suggéré".to_owned()));
                            }
                            // Un label déjà porté par un topic approuvé du cours (nom ou alias, casse
                            // ignorée) rattache la séance à ce topic au lieu d'échouer : deux suggestions
                            // du même label, même dans un lot, aboutissent au même topic.
                            match approved_topic_matching(&transaction, topic)? {
                                Some(existing) => existing,
                                None => {
                                    validate_topic_course_active(&transaction, topic.course_id)?;
                                    validate_topic_parent(
                                        &transaction,
                                        topic.course_id,
                                        topic.parent_id,
                                        Some(topic.id),
                                    )?;
                                    validate_topic_terms_unique(&transaction, topic, &[])?;
                                    let aliases_json = serde_json::to_string(&topic.aliases)
                                        .map_err(|error| {
                                            CoreError::Persistence(format!(
                                                "sérialisation des alias du topic : {error}"
                                            ))
                                        })?;
                                    transaction.execute(
                                        "INSERT INTO topics(id,course_id,name,slug,parent_id,aliases_json,description,review_state)
                                         VALUES (?1,?2,?3,?4,?5,?6,?7,'approved')",
                                        params![topic.id.to_string(),topic.course_id.to_string(),topic.name,topic.slug,
                                            topic.parent_id.map(|value| value.to_string()),aliases_json,topic.description],
                                    ).map_err(map_sql_error)?;
                                    topic.id
                                }
                            }
                        }
                    };
                    transaction.execute(
                        "INSERT INTO session_topics(session_id,topic_id,origin,confidence) VALUES (?1,?2,'assistant',?3)
                         ON CONFLICT(session_id,topic_id) DO UPDATE SET
                           origin=CASE WHEN session_topics.origin='manual' THEN 'manual' ELSE 'assistant' END,
                           confidence=CASE WHEN session_topics.origin='manual' THEN NULL ELSE COALESCE(session_topics.confidence,excluded.confidence) END",
                        params![suggestion.target_session_id.to_string(),topic_id.to_string(),suggestion.confidence],
                    ).map_err(map_sql_error)?;
                    let changed = transaction.execute(
                        "UPDATE tag_suggestions SET canonical_topic_id=?1,state='accepted' WHERE id=?2 AND state='pending'",
                        params![topic_id.to_string(),action.suggestion_id.to_string()],
                    ).map_err(map_sql_error)?;
                    if changed != 1 {
                        return Err(CoreError::Conflict(
                            "la suggestion a changé pendant la validation groupée".to_owned(),
                        ));
                    }
                    suggestion.suggested_topic_id = Some(topic_id);
                    suggestion.state = TopicSuggestionState::Accepted;
                }
            }
            updated.push(suggestion);
        }
        transaction.commit().map_err(map_sql_error)?;
        Ok(updated)
    }
}

/// Topic approuvé du cours dont le nom ou un alias égale (casse et accents ignorés) le nom du topic
/// proposé. Le slug ne compte pas : deux noms différents peuvent se simplifier pareil.
fn approved_topic_matching(
    connection: &Connection,
    proposed: &Topic,
) -> CoreResult<Option<TopicId>> {
    let proposed_name = proposed.name.as_str();
    let mut statement = connection
        .prepare(
            "SELECT id,course_id,name,slug,parent_id,aliases_json,description,review_state
         FROM topics WHERE course_id=?1 AND review_state='approved' ORDER BY id",
        )
        .map_err(map_sql_error)?;
    let topics = collect_rows(
        statement
            .query_map(params![proposed.course_id.to_string()], row_to_topic)
            .map_err(map_sql_error)?,
    )?;
    Ok(topics
        .into_iter()
        .find(|existing| {
            std::iter::once(existing.name.as_str())
                .chain(existing.aliases.iter().map(String::as_str))
                .any(|term| nemo_search::same_term(term, proposed_name))
        })
        .map(|existing| existing.id))
}

/// Suggestion encore en attente de la séance qui vise la même cible : même
/// topic existant, ou même nouveau label (comparé sans casse ni espaces de bord).
pub(super) fn pending_suggestion_with_target(
    transaction: &rusqlite::Transaction<'_>,
    session_id: &str,
    topic_id: Option<&str>,
    label: Option<&str>,
) -> CoreResult<Option<String>> {
    let mut statement = transaction
        .prepare(
            "SELECT id,canonical_topic_id,suggested_label FROM tag_suggestions
             WHERE target_type='session' AND target_id=?1 AND state='pending' AND model_run_id IS NOT NULL
             ORDER BY created_at,id",
        )
        .map_err(map_sql_error)?;
    let rows = statement
        .query_map(params![session_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(map_sql_error)?;
    let wanted_label = label.map(|value| value.trim().to_lowercase());
    for row in rows {
        let (id, existing_topic, existing_label) = row.map_err(map_sql_error)?;
        let same_target = match (topic_id, wanted_label.as_deref()) {
            (Some(topic_id), _) => existing_topic.as_deref() == Some(topic_id),
            (None, Some(label)) => {
                existing_topic.is_none()
                    && existing_label.is_some_and(|value| value.trim().to_lowercase() == label)
            }
            (None, None) => false,
        };
        if same_target {
            return Ok(Some(id));
        }
    }
    Ok(None)
}
