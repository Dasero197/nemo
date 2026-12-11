use super::*;

impl TopicRepository for SqliteStore {
    fn create_topic(&self, topic: &Topic) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        validate_topic_course_active(&transaction, topic.course_id)?;
        validate_topic_parent(&transaction, topic.course_id, topic.parent_id, Some(topic.id))?;
        validate_topic_terms_unique(&transaction, topic, &[])?;
        let aliases_json = serde_json::to_string(&topic.aliases)
            .map_err(|error| CoreError::Persistence(error.to_string()))?;
        transaction.execute(
            "INSERT INTO topics(id,course_id,name,slug,parent_id,aliases_json,description,review_state)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                topic.id.to_string(),
                topic.course_id.to_string(),
                topic.name,
                topic.slug,
                topic.parent_id.map(|id| id.to_string()),
                aliases_json,
                topic.description,
                topic.review_state.as_str(),
            ],
        ).map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn get_topic(&self, id: TopicId) -> CoreResult<Option<Topic>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection
            .query_row(
                "SELECT id,course_id,name,slug,parent_id,aliases_json,description,review_state
             FROM topics WHERE id=?1",
                params![id.to_string()],
                row_to_topic,
            )
            .optional()
            .map_err(map_sql_error)
    }

    fn list_topics(&self, course_id: CourseId) -> CoreResult<Vec<Topic>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection
            .prepare(
                "SELECT id,course_id,name,slug,parent_id,aliases_json,description,review_state
             FROM topics WHERE course_id=?1 ORDER BY lower(name),id",
            )
            .map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(params![course_id.to_string()], row_to_topic)
                .map_err(map_sql_error)?,
        )
    }

    fn update_topic(&self, topic: &Topic) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        validate_topic_course_active(&transaction, topic.course_id)?;
        validate_topic_parent(&transaction, topic.course_id, topic.parent_id, Some(topic.id))?;
        validate_topic_terms_unique(&transaction, topic, &[topic.id])?;
        let aliases_json = serde_json::to_string(&topic.aliases)
            .map_err(|error| CoreError::Persistence(error.to_string()))?;
        let changed = transaction.execute(
            "UPDATE topics SET name=?1,slug=?2,parent_id=?3,aliases_json=?4,description=?5,review_state=?6
             WHERE id=?7 AND course_id=?8",
            params![
                topic.name,
                topic.slug,
                topic.parent_id.map(|id| id.to_string()),
                aliases_json,
                topic.description,
                topic.review_state.as_str(),
                topic.id.to_string(),
                topic.course_id.to_string(),
            ],
        ).map_err(map_sql_error)?;
        if changed == 0 {
            return Err(CoreError::NotFound { entity: "topic", reference: topic.id.to_string() });
        }
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn merge_topics(&self, source: TopicId, target: TopicId) -> CoreResult<Topic> {
        if source == target {
            return Err(CoreError::Conflict(
                "un topic ne peut pas être fusionné avec lui-même".to_owned(),
            ));
        }
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let source_topic = transaction
            .query_row(
                "SELECT id,course_id,name,slug,parent_id,aliases_json,description,review_state
             FROM topics WHERE id=?1",
                params![source.to_string()],
                row_to_topic,
            )
            .optional()
            .map_err(map_sql_error)?
            .ok_or_else(|| CoreError::NotFound {
                entity: "topic source",
                reference: source.to_string(),
            })?;
        let mut target_topic = transaction
            .query_row(
                "SELECT id,course_id,name,slug,parent_id,aliases_json,description,review_state
             FROM topics WHERE id=?1",
                params![target.to_string()],
                row_to_topic,
            )
            .optional()
            .map_err(map_sql_error)?
            .ok_or_else(|| CoreError::NotFound {
                entity: "topic cible",
                reference: target.to_string(),
            })?;
        if source_topic.course_id != target_topic.course_id {
            return Err(CoreError::Conflict(
                "les topics à fusionner doivent appartenir au même cours".to_owned(),
            ));
        }
        validate_topic_course_active(&transaction, source_topic.course_id)?;
        // La cible ne peut pas être un descendant de la source : la fusion
        // créerait un cycle dans la hiérarchie parent/enfant.
        if target_topic.parent_id != Some(source_topic.id) {
            validate_topic_parent(
                &transaction,
                target_topic.course_id,
                target_topic.parent_id,
                Some(source_topic.id),
            )?;
        }
        target_topic.absorb_aliases_from(&source_topic)?;
        validate_topic_terms_unique(
            &transaction,
            &target_topic,
            &[source_topic.id, target_topic.id],
        )?;
        if target_topic.parent_id == Some(source_topic.id) {
            target_topic.parent_id =
                source_topic.parent_id.filter(|parent| *parent != target_topic.id);
        }
        let aliases_json = serde_json::to_string(&target_topic.aliases)
            .map_err(|error| CoreError::Persistence(error.to_string()))?;
        transaction
            .execute(
                "UPDATE topics SET aliases_json=?1,parent_id=?2,description=?3 WHERE id=?4",
                params![
                    aliases_json,
                    target_topic.parent_id.map(|id| id.to_string()),
                    target_topic.description,
                    target.to_string(),
                ],
            )
            .map_err(map_sql_error)?;

        transaction.execute(
            "INSERT INTO session_topics(session_id,topic_id,origin,confidence)
             SELECT session_id,?1,origin,confidence FROM session_topics WHERE topic_id=?2
             ON CONFLICT(session_id,topic_id) DO UPDATE SET
               origin=CASE WHEN session_topics.origin='manual' OR excluded.origin='manual'
                           THEN 'manual' ELSE session_topics.origin END,
               confidence=CASE WHEN session_topics.origin='manual' OR excluded.origin='manual'
                               THEN NULL ELSE COALESCE(session_topics.confidence,excluded.confidence) END",
            params![target.to_string(), source.to_string()],
        ).map_err(map_sql_error)?;
        transaction
            .execute("DELETE FROM session_topics WHERE topic_id=?1", params![source.to_string()])
            .map_err(map_sql_error)?;
        transaction.execute(
            "INSERT INTO material_topics(material_id,topic_id,origin,confidence)
             SELECT material_id,?1,origin,confidence FROM material_topics WHERE topic_id=?2
             ON CONFLICT(material_id,topic_id) DO UPDATE SET
               origin=CASE WHEN material_topics.origin='manual' OR excluded.origin='manual'
                           THEN 'manual' ELSE material_topics.origin END,
               confidence=CASE WHEN material_topics.origin='manual' OR excluded.origin='manual'
                               THEN NULL ELSE COALESCE(material_topics.confidence,excluded.confidence) END",
            params![target.to_string(), source.to_string()],
        ).map_err(map_sql_error)?;
        transaction
            .execute("DELETE FROM material_topics WHERE topic_id=?1", params![source.to_string()])
            .map_err(map_sql_error)?;
        transaction
            .execute(
                "INSERT OR IGNORE INTO question_topics(question_id,topic_id)
             SELECT question_id,?1 FROM question_topics WHERE topic_id=?2",
                params![target.to_string(), source.to_string()],
            )
            .map_err(map_sql_error)?;
        transaction
            .execute("DELETE FROM question_topics WHERE topic_id=?1", params![source.to_string()])
            .map_err(map_sql_error)?;

        // Les liens directs source↔cible deviendraient des auto-relations : ils sont écartés.
        transaction
            .execute(
                "DELETE FROM topic_relations
             WHERE (source_topic_id=?1 AND target_topic_id=?2)
                OR (source_topic_id=?2 AND target_topic_id=?1)",
                params![source.to_string(), target.to_string()],
            )
            .map_err(map_sql_error)?;
        transaction
            .execute(
                "UPDATE topic_relations SET source_topic_id=?1 WHERE source_topic_id=?2",
                params![target.to_string(), source.to_string()],
            )
            .map_err(map_sql_error)?;
        transaction
            .execute(
                "UPDATE topic_relations SET target_topic_id=?1 WHERE target_topic_id=?2",
                params![target.to_string(), source.to_string()],
            )
            .map_err(map_sql_error)?;
        // Les enfants de la source sont re-rattachés à la cible avant suppression.
        transaction
            .execute(
                "UPDATE topics SET parent_id=?1 WHERE parent_id=?2 AND id<>?1",
                params![target.to_string(), source.to_string()],
            )
            .map_err(map_sql_error)?;
        // Une fusion peut réunir deux arêtes équivalentes ; on garde la provenance
        // manuelle approuvée lorsqu'elle existe, sinon l'enregistrement le plus stable.
        transaction
            .execute(
                "DELETE FROM topic_relations WHERE id IN (
                SELECT id FROM (
                    SELECT id, ROW_NUMBER() OVER (
                        PARTITION BY source_topic_id,target_topic_id,relation_kind
                        ORDER BY CASE WHEN origin='manual' THEN 0 ELSE 1 END,
                                 CASE WHEN approved_at IS NOT NULL THEN 0 ELSE 1 END, id
                    ) AS duplicate_rank
                    FROM topic_relations
                    WHERE source_topic_id=?1 OR target_topic_id=?1
                ) WHERE duplicate_rank>1
            )",
                params![target.to_string()],
            )
            .map_err(map_sql_error)?;
        transaction
            .execute(
                "UPDATE tag_suggestions SET canonical_topic_id=?1 WHERE canonical_topic_id=?2",
                params![target.to_string(), source.to_string()],
            )
            .map_err(map_sql_error)?;
        transaction
            .execute("DELETE FROM topics WHERE id=?1", params![source.to_string()])
            .map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        // `target_topic` reflète déjà les champs modifiés ; ne pas relire via
        // `self.get_topic` ici, car le mutex de connexion est encore détenu.
        Ok(target_topic)
    }

    fn create_topic_relation(&self, relation: &TopicRelation) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let endpoint_courses: Option<(String, String)> = transaction
            .query_row(
                "SELECT source.course_id,target.course_id
             FROM topics source JOIN topics target ON target.id=?2
             WHERE source.id=?1",
                params![relation.source_topic_id.to_string(), relation.target_topic_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(map_sql_error)?;
        let (source_course, target_course) =
            endpoint_courses.ok_or_else(|| CoreError::NotFound {
                entity: "topic de relation",
                reference: format!("{} → {}", relation.source_topic_id, relation.target_topic_id),
            })?;
        if source_course != target_course {
            return Err(CoreError::Conflict(
                "une relation ne peut relier que des topics du même cours".to_owned(),
            ));
        }
        validate_topic_course_active(&transaction, parse_id::<CourseId>(&source_course)?)?;
        let duplicate = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM topic_relations
             WHERE source_topic_id=?1 AND target_topic_id=?2 AND relation_kind=?3)",
                params![
                    relation.source_topic_id.to_string(),
                    relation.target_topic_id.to_string(),
                    relation.relation_kind.as_str()
                ],
                |row| row.get::<_, bool>(0),
            )
            .map_err(map_sql_error)?;
        if duplicate {
            return Err(CoreError::Conflict("cette relation existe déjà".to_owned()));
        }
        transaction.execute(
            "INSERT INTO topic_relations(id,source_topic_id,target_topic_id,relation_kind,origin,confidence,approved_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                relation.id.to_string(),
                relation.source_topic_id.to_string(),
                relation.target_topic_id.to_string(),
                relation.relation_kind.as_str(),
                relation.origin.as_str(),
                relation.confidence,
                relation.approved_at.map(|value| value.to_rfc3339()),
            ],
        ).map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn list_topic_relations(&self, topic_id: TopicId) -> CoreResult<Vec<TopicRelation>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let mut statement = connection.prepare(
            "SELECT id,source_topic_id,target_topic_id,relation_kind,origin,confidence,approved_at
             FROM topic_relations WHERE source_topic_id=?1 OR target_topic_id=?1
             ORDER BY relation_kind,source_topic_id,target_topic_id,id",
        ).map_err(map_sql_error)?;
        collect_rows(
            statement
                .query_map(params![topic_id.to_string()], row_to_topic_relation)
                .map_err(map_sql_error)?,
        )
    }

    fn attach_topic_to_session(&self, topic_id: TopicId, session_id: SessionId) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let same_course = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM topics t
             JOIN courses c ON c.id=t.course_id
             JOIN sessions s ON s.course_id=t.course_id
             WHERE t.id=?1 AND s.id=?2 AND c.status='active' AND s.status<>'archived')",
                params![topic_id.to_string(), session_id.to_string()],
                |row| row.get::<_, bool>(0),
            )
            .map_err(map_sql_error)?;
        if !same_course {
            return Err(CoreError::Conflict(
                "le topic et la séance doivent appartenir au même cours".to_owned(),
            ));
        }
        transaction.execute(
            "INSERT INTO session_topics(session_id,topic_id,origin,confidence) VALUES (?1,?2,'manual',NULL)
             ON CONFLICT(session_id,topic_id) DO UPDATE SET origin='manual',confidence=NULL",
            params![session_id.to_string(), topic_id.to_string()],
        ).map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn detach_topic_from_session(
        &self,
        topic_id: TopicId,
        session_id: SessionId,
    ) -> CoreResult<()> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let changed = connection
            .execute(
                "DELETE FROM session_topics WHERE topic_id=?1 AND session_id=?2",
                params![topic_id.to_string(), session_id.to_string()],
            )
            .map_err(map_sql_error)?;
        if changed == 0 {
            return Err(CoreError::NotFound {
                entity: "association topic-séance",
                reference: format!("{} / {}", topic_id, session_id),
            });
        }
        Ok(())
    }

    fn attach_topic_to_material(
        &self,
        topic_id: TopicId,
        material_id: MaterialId,
    ) -> CoreResult<()> {
        let mut connection = self.lock_store().map_err(CoreError::Persistence)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sql_error)?;
        let same_course = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM topics t
             JOIN courses c ON c.id=t.course_id
             JOIN materials m ON m.course_id=t.course_id
             WHERE t.id=?1 AND m.id=?2 AND m.archived_at IS NULL AND c.status='active')",
                params![topic_id.to_string(), material_id.to_string()],
                |row| row.get::<_, bool>(0),
            )
            .map_err(map_sql_error)?;
        if !same_course {
            return Err(CoreError::Conflict(
                "le topic et la ressource doivent appartenir au même cours".to_owned(),
            ));
        }
        transaction.execute(
            "INSERT INTO material_topics(material_id,topic_id,origin,confidence) VALUES (?1,?2,'manual',NULL)
             ON CONFLICT(material_id,topic_id) DO UPDATE SET origin='manual',confidence=NULL",
            params![material_id.to_string(), topic_id.to_string()],
        ).map_err(map_sql_error)?;
        transaction.commit().map_err(map_sql_error)?;
        Ok(())
    }

    fn detach_topic_from_material(
        &self,
        topic_id: TopicId,
        material_id: MaterialId,
    ) -> CoreResult<()> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        let changed = connection
            .execute(
                "DELETE FROM material_topics WHERE topic_id=?1 AND material_id=?2",
                params![topic_id.to_string(), material_id.to_string()],
            )
            .map_err(map_sql_error)?;
        if changed == 0 {
            return Err(CoreError::NotFound {
                entity: "association topic-ressource",
                reference: format!("{} / {}", topic_id, material_id),
            });
        }
        Ok(())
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
            if course_status != "active" {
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

    fn get_topic_suggestion(&self, id: TopicSuggestionId) -> CoreResult<Option<TopicSuggestion>> {
        let connection = self.lock_store().map_err(CoreError::Persistence)?;
        connection.query_row(
            "SELECT id,target_id,suggested_label,canonical_topic_id,model_run_id,confidence,state,created_at,reason,evidence_json
             FROM tag_suggestions WHERE id=?1 AND target_type='session' AND model_run_id IS NOT NULL AND evidence_json<>'[]'",
            params![id.to_string()],
            row_to_topic_suggestion,
        ).optional().map_err(map_sql_error)
    }

    fn accept_topic_suggestion(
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
             WHERE s.id=?1 AND c.status='active'",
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
                validate_topic_course_active(&transaction, topic.course_id)?;
                validate_topic_parent(
                    &transaction,
                    topic.course_id,
                    topic.parent_id,
                    Some(topic.id),
                )?;
                validate_topic_terms_unique(&transaction, topic, &[])?;
                let aliases_json = serde_json::to_string(&topic.aliases).map_err(|error| {
                    CoreError::Persistence(format!("sérialisation des alias du topic : {error}"))
                })?;
                transaction.execute(
                    "INSERT INTO topics(id,course_id,name,slug,parent_id,aliases_json,description,review_state)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,'approved')",
                    params![topic.id.to_string(),topic.course_id.to_string(),topic.name,topic.slug,
                        topic.parent_id.map(|value| value.to_string()),aliases_json,topic.description],
                ).map_err(map_sql_error)?;
                topic.id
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

    fn reject_topic_suggestion(&self, id: TopicSuggestionId) -> CoreResult<TopicSuggestion> {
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

    fn apply_topic_suggestion_review_actions(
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
                         WHERE s.id=?1 AND c.status='active'",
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
                                CoreError::Conflict("nouveau topic absent".to_owned())
                            })?;
                            if topic.course_id.to_string() != course_id
                                || suggestion.suggested_label.as_deref()
                                    != Some(topic.name.as_str())
                            {
                                return Err(CoreError::Conflict("le nouveau topic ne correspond pas au cours ou au label suggéré".to_owned()));
                            }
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
        Some("active") => Ok(()),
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

/// Suggestion encore en attente de la séance qui vise la même cible : même
/// topic existant, ou même nouveau label (comparé sans casse ni espaces de bord).
fn pending_suggestion_with_target(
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
