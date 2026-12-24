//! Suggestions de topics : génération, décision, acceptation, cumul et revue itérative.

use super::assistance_runs::apply_engine_fields;
use super::topic_suggestions_strategy::{
    TOPIC_SUGGESTIONS_OPERATION_TYPE, TOPIC_SUGGESTIONS_SEMANTIC_VERSION, TopicContext,
    TopicSuggestionsInput, TopicSuggestionsStrategy,
};
use super::*;
use nemo_core::TopicRepository;

/// Dossier des runs de suggestions de topics dans le vault.
const TOPIC_SUGGESTION_RUNS_DIRECTORY: &str = ".nemo/assistance/topic-suggestions";

impl NemoApp {
    /// Accumule les topics validés issus de plusieurs runs d'une même séance en préservant la provenance.
    #[tracing::instrument(skip_all, fields(operation = "topics.accumulate"))]
    pub fn accumulate_topics_from_runs_use_case(
        &self,
        input: &crate::AccumulateTopicsInput,
    ) -> Result<ApplicationResult<AccumulatedTopicsOutcome>, AppError> {
        let session = self.resolve_session(&input.session_reference)?;
        let suggestions = self.store.list_topic_suggestions(
            Some(session.course_id),
            Some(TopicSuggestionState::Accepted),
        )?;
        let course_topics = self.store.list_topics(session.course_id)?;
        let mut seen_fingerprints = HashSet::new();
        let mut runs_used = Vec::new();
        let mut topics = Vec::new();
        let mut deduplicated_count = 0_usize;

        for suggestion in suggestions {
            if suggestion.target_session_id != session.id {
                continue;
            }
            if !input.run_references.is_empty()
                && !input.run_references.iter().any(|reference| {
                    let needle = reference.trim().to_ascii_lowercase();
                    !needle.is_empty()
                        && suggestion.model_run_id.to_ascii_lowercase().starts_with(&needle)
                })
            {
                continue;
            }
            let (topic_id, topic_name) = if let Some(tid) = suggestion.suggested_topic_id {
                let name = course_topics
                    .iter()
                    .find(|t| t.id == tid)
                    .map(|t| t.name.clone())
                    .or_else(|| suggestion.suggested_label.clone())
                    .unwrap_or_else(|| tid.short_ref());
                (tid.to_string(), name)
            } else {
                let name =
                    suggestion.suggested_label.clone().unwrap_or_else(|| suggestion.id.short_ref());
                let matched_id = course_topics
                    .iter()
                    .find(|t| nemo_search::same_term(&t.name, name.trim()))
                    .map(|t| t.id.to_string())
                    .unwrap_or_else(|| suggestion.id.to_string());
                (matched_id, name)
            };
            let fingerprint = normalize_question_prompt(&topic_name);
            let is_duplicate = !seen_fingerprints.insert(fingerprint);
            if is_duplicate {
                deduplicated_count = deduplicated_count.saturating_add(1);
            }
            if !runs_used.contains(&suggestion.model_run_id) {
                runs_used.push(suggestion.model_run_id.clone());
            }
            topics.push(AccumulatedTopicEntry {
                topic_id,
                topic_name,
                source_run_id: suggestion.model_run_id,
                is_duplicate,
            });
        }

        Ok(ApplicationResult::ok(AccumulatedTopicsOutcome {
            session_id: session.id.to_string(),
            total_accumulated: topics.len(),
            deduplicated_count,
            runs_used,
            topics,
        }))
    }

    /// Cas d'usage typé de génération de suggestions de topics avec fournisseur injecté.
    #[tracing::instrument(skip_all, fields(operation = "topics.suggest", run_id = tracing::field::Empty, ai_operation_id = tracing::field::Empty))]
    pub fn suggest_topics_for_session_use_case(
        &self,
        input: &crate::SuggestTopicsForSessionInput,
        route: nemo_ai::AiRoute<'_>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ApplicationResult<TopicSuggestionRunOutcome>, AppError> {
        progress(ExecutionProgress::activity("Préparation du contexte et des notions existantes"));
        let outcome = self.suggest_topics_for_session_with_progress(
            &input.session_reference,
            input.recompute,
            route,
            progress,
        )?;
        progress(ExecutionProgress::activity(format!(
            "Suggestions analysées : {} proposition(s)",
            outcome.suggestion_count,
        )));
        Ok(ApplicationResult::ok(outcome))
    }

    /// Génère des suggestions de rattachement depuis les sources d'une séance.
    /// La taxonomie n'est jamais modifiée : chaque proposition reste pending jusqu'à revue.
    /// Sur des entrées identiques, le résultat précédent est renvoyé tel quel.
    pub fn suggest_topics_for_session(
        &self,
        session_reference: &str,
        route: nemo_ai::AiRoute<'_>,
    ) -> Result<TopicSuggestionRunOutcome, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.suggest_topics_for_session_with_progress(
            session_reference,
            false,
            route,
            &mut no_progress,
        )
    }

    /// Sans `recompute`, des entrées identiques (sources, topics du cours,
    /// profil et modèle) renvoient le run précédent sans appel ni écriture.
    /// Avec `recompute`, une nouvelle opération est calculée puis fusionnée :
    /// une proposition de même cible remplace la suggestion encore en attente.
    fn suggest_topics_for_session_with_progress(
        &self,
        session_reference: &str,
        recompute: bool,
        route: nemo_ai::AiRoute<'_>,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<TopicSuggestionRunOutcome, AppError> {
        progress(ExecutionProgress::activity(
            "Validation du fournisseur et du contexte de notions",
        ));
        let (provider_profile, provider) = (route.profile, route.provider);
        provider_profile
            .validate()
            .map_err(|error| nemo_ai::LlmError::InvalidRequest(error.to_string()))?;
        if provider.id() != provider_profile.kind.as_str() {
            return Err(nemo_ai::LlmError::InvalidRequest(
                "l'adaptateur ne correspond pas au type du profil fournisseur".to_owned(),
            )
            .into());
        }
        if !provider.capabilities().structured_json {
            return Err(nemo_ai::LlmError::Unsupported(
                "le fournisseur ne prend pas en charge les sorties JSON structurées".to_owned(),
            )
            .into());
        }
        ensure_nemo_ai_route(provider)?;
        let TopicSuggestionContext { session, course, packet, input, input_value } =
            self.prepare_topic_suggestion_input(session_reference, progress)?;

        let run_id = Uuid::now_v7().to_string();
        let run_directory = PathBuf::from(TOPIC_SUGGESTION_RUNS_DIRECTORY).join(&run_id);
        let input_relative = run_directory.join("input.json");
        let output_relative = run_directory.join("suggestions.json");
        let manifest_relative = run_directory.join("manifest.json");
        let input_manifest_path = input_relative.to_string_lossy().replace('\\', "/");
        let output_path = output_relative.to_string_lossy().replace('\\', "/");
        let manifest_path = manifest_relative.to_string_lossy().replace('\\', "/");
        let created_at = Utc::now().to_rfc3339();
        let input_manifest = serde_json::json!({
            "schema_version": 2,
            "artifact_kind": "topic_suggestion_input",
            "run_id": &run_id,
            "session_id": session.id.to_string(),
            "course_id": course.id.to_string(),
            "packet_id": &packet.packet_id,
            "input": &input_value,
            "created_at": &created_at,
        });
        // Le dossier du run n'est créé qu'une fois le moteur revenu : un résultat
        // réutilisé ne laisse aucune trace.
        let create_run_directory = || -> Result<(), AppError> {
            self.vault.ensure_directory(&run_directory)?;
            self.write_new_digest_artifact(
                &input_relative,
                &serde_json::to_vec_pretty(&input_manifest).map_err(|error| {
                    CoreError::Persistence(format!(
                        "sérialisation du manifeste d'entrée des notions : {error}"
                    ))
                })?,
            )
        };
        let manifest_base = |status: &str| {
            serde_json::json!({
                "schema_version": 2,
                "artifact_kind": "topic_suggestion_run",
                "run_id": &run_id,
                "ai_operation_type": TOPIC_SUGGESTIONS_OPERATION_TYPE,
                "session_id": session.id.to_string(),
                "session_title": &session.title,
                "course_id": course.id.to_string(),
                "packet_id": &packet.packet_id,
                "provider_profile_id": &provider_profile.id,
                "provider_kind": provider_profile.kind.as_str(),
                "provider_protocol": provider_profile.kind.protocol(),
                "model": &provider_profile.model,
                "prompt_version": TOPIC_SUGGESTION_PROMPT_VERSION,
                "semantic_version": TOPIC_SUGGESTIONS_SEMANTIC_VERSION,
                "status": status,
                "created_at": &created_at,
            })
        };
        let write_manifest = |manifest: &serde_json::Value| -> Result<(), AppError> {
            self.write_new_digest_artifact(
                &manifest_relative,
                &serde_json::to_vec_pretty(manifest).map_err(|error| {
                    CoreError::Persistence(format!(
                        "sérialisation du manifeste des notions : {error}"
                    ))
                })?,
            )
        };
        let record_failed_run = |output: Option<&str>, status: &str| -> Result<(), AppError> {
            self.repository.create_topic_suggestion_run(
                &run_id,
                provider_profile.kind.as_str(),
                &provider_profile.model,
                &input_manifest_path,
                output,
                status,
                &created_at,
                &[],
            )?;
            Ok(())
        };

        let strategy = TopicSuggestionsStrategy::new(input, provider_profile.temperature);
        let (outcome, observed_operation_id) = super::ai_engine_call::execute_on_engine(
            super::ai_engine_call::EngineCall {
                vault: &self.vault,
                route,
                strategy: &strategy,
                input: &input_value,
                operation_id: None,
                policy: if recompute {
                    nemo_ai::AiRunPolicy::Recompute
                } else {
                    nemo_ai::AiRunPolicy::ReuseOrResume
                },
                label: "Suggestions IA de notions",
            },
            &run_id,
            progress,
        );
        let (value, report) = match outcome {
            Ok(result) => result,
            Err(error) => {
                create_run_directory()?;
                let mut failure = manifest_base("failed");
                failure["ai_operation_id"] = serde_json::json!(observed_operation_id);
                failure["failure"] = serde_json::json!(truncate_failure_message(
                    &nemo_core::redact_secrets(&error.to_string())
                ));
                write_manifest(&failure)?;
                record_failed_run(None, "failed")?;
                return Err(error.into());
            }
        };
        if report.reused_result
            && let Some(previous) =
                self.previous_topic_suggestion_run(&report.operation_id, course.id)?
        {
            progress(ExecutionProgress::informational(
                "Entrées identiques : suggestions précédentes renvoyées sans appel IA (`--recompute` pour recalculer)",
            ));
            return Ok(previous);
        }
        create_run_directory()?;
        let draft = super::topic_suggestions_strategy::stage_draft(&value)?;
        let dropped_reasons = draft.dropped.clone();
        self.write_new_digest_artifact(
            &output_relative,
            &serde_json::to_vec_pretty(&draft).map_err(|error| {
                CoreError::Persistence(format!(
                    "sérialisation des suggestions de notions : {error}"
                ))
            })?,
        )?;
        let engine_fields =
            |manifest: &mut serde_json::Value| apply_engine_fields(manifest, &report);
        let suggestions_result = (|| -> Result<Vec<TopicSuggestion>, AppError> {
            let mut suggestions = Vec::with_capacity(draft.suggestions.len());
            let mut suggested_topic_ids = HashSet::new();
            for proposal in draft.suggestions {
                let mut topic_id = proposal
                    .topic_id
                    .map(|value| value.parse::<nemo_domain::TopicId>())
                    .transpose()?;
                let mut suggested_label = proposal.new_topic_label;
                if let Some(label) = suggested_label.as_deref() {
                    let (candidate, existing) =
                        self.proposed_topic_for_label(course.id, label, &[])?;
                    // Un « nouveau » label qui existe déjà comme topic approuvé devient un
                    // rattachement : une seule proposition en collision n'invalide plus le run
                    // (dont le résultat, mis en cache, rejouerait sinon le même échec).
                    if let Some(existing) = existing {
                        topic_id = Some(existing);
                        suggested_label = None;
                    } else {
                        self.ensure_topic_terms_unique(&candidate, &[])?;
                    }
                }
                if let Some(id) = topic_id
                    && !suggested_topic_ids.insert(id)
                {
                    continue;
                }
                let evidence = proposal
                    .evidence
                    .into_iter()
                    .map(|proof| TopicSuggestionEvidence {
                        resource_id: proof.resource_id,
                        session_id: proof.session_id,
                        page_number: proof.page_number,
                        start_ms: proof.start_ms,
                        end_ms: proof.end_ms,
                        quote_or_excerpt: proof.quote_or_excerpt,
                    })
                    .collect();
                suggestions.push(TopicSuggestion::new(
                    session.id,
                    topic_id,
                    suggested_label,
                    proposal.confidence,
                    evidence,
                    proposal.reason,
                    run_id.clone(),
                )?);
            }
            Ok(suggestions)
        })();
        let suggestions = match suggestions_result {
            Ok(suggestions) => suggestions,
            Err(error) => {
                let mut failure = manifest_base("invalid");
                engine_fields(&mut failure);
                failure["failure"] = serde_json::json!(truncate_failure_message(
                    &nemo_core::redact_secrets(&error.to_string())
                ));
                failure["output_path"] = serde_json::json!(output_path);
                write_manifest(&failure)?;
                record_failed_run(Some(&output_path), "invalid")?;
                return Err(error);
            }
        };
        let mut manifest = manifest_base("pending_review");
        engine_fields(&mut manifest);
        manifest["schema_version_response"] = serde_json::json!(TOPIC_SUGGESTION_SCHEMA_VERSION);
        manifest["validation_state"] = serde_json::json!("valid");
        manifest["suggestion_count"] = serde_json::json!(suggestions.len());
        manifest["dropped_suggestions"] = serde_json::json!(dropped_reasons);
        manifest["files"] =
            serde_json::json!({"input": input_manifest_path, "suggestions": output_path});
        write_manifest(&manifest)?;
        let suggestions = self.repository.create_topic_suggestion_run(
            &run_id,
            provider_profile.kind.as_str(),
            &provider_profile.model,
            &input_manifest_path,
            Some(&output_path),
            "valid",
            &created_at,
            &suggestions,
        )?;
        progress(ExecutionProgress::activity(format!(
            "Suggestions de notions validées : {} proposition(s)",
            suggestions.len(),
        )));
        Ok(TopicSuggestionRunOutcome {
            run_id,
            session_id: session.id.to_string(),
            session_title: session.title,
            provider_profile_id: provider_profile.id.clone(),
            provider_kind: provider_profile.kind.as_str().to_owned(),
            model: provider_profile.model.clone(),
            suggestion_count: suggestions.len(),
            validation_state: "valid".to_owned(),
            suggestions,
            input_manifest_path,
            output_path,
            ai_operation_id: report.operation_id.clone(),
            manifest_path,
            reused_existing: false,
            dropped_reasons,
        })
    }

    /// Run de suggestions déjà persisté pour cette opération du moteur, avec
    /// les suggestions qu'il porte encore.
    fn previous_topic_suggestion_run(
        &self,
        operation_id: &str,
        course_id: CourseId,
    ) -> Result<Option<TopicSuggestionRunOutcome>, AppError> {
        let Some((manifest_path, manifest)) = self.find_assistance_manifest(
            TOPIC_SUGGESTION_RUNS_DIRECTORY,
            operation_id,
            "pending_review",
        )?
        else {
            return Ok(None);
        };
        let text = |key: &str| manifest[key].as_str().unwrap_or_default().to_owned();
        let run_id = text("run_id");
        let suggestions = self
            .repository
            .list_topic_suggestions(Some(course_id), None)?
            .into_iter()
            .filter(|suggestion| suggestion.model_run_id == run_id)
            .collect::<Vec<_>>();
        Ok(Some(TopicSuggestionRunOutcome {
            session_id: text("session_id"),
            session_title: text("session_title"),
            provider_profile_id: text("provider_profile_id"),
            provider_kind: text("provider_kind"),
            model: text("model"),
            suggestion_count: suggestions.len(),
            validation_state: "valid".to_owned(),
            suggestions,
            input_manifest_path: manifest["files"]["input"].as_str().unwrap_or_default().to_owned(),
            output_path: manifest["files"]["suggestions"].as_str().unwrap_or_default().to_owned(),
            ai_operation_id: operation_id.to_owned(),
            manifest_path,
            reused_existing: true,
            dropped_reasons: serde_json::from_value(manifest["dropped_suggestions"].clone())
                .unwrap_or_default(),
            run_id,
        }))
    }

    /// Liste les suggestions de topic d'un cours ou du contexte courant.
    pub fn list_topic_suggestions(
        &self,
        course_reference: Option<&str>,
        state: Option<TopicSuggestionState>,
    ) -> Result<Vec<TopicSuggestion>, AppError> {
        let course = self.resolve_course_for_context(course_reference)?;
        Ok(self.repository.list_topic_suggestions(Some(course.id), state)?)
    }

    /// Cas d'usage typé de consultation des suggestions de rattachement.
    #[tracing::instrument(skip_all, fields(operation = "topics.list_topic_suggestions"))]
    pub fn list_topic_suggestions_use_case(
        &self,
        input: &crate::ListTopicSuggestionsInput,
    ) -> Result<ApplicationResult<Vec<TopicSuggestion>>, AppError> {
        self.list_topic_suggestions(input.course_reference.as_deref(), input.state)
            .map(ApplicationResult::ok)
    }

    /// Cas d'usage typé de décision sur une suggestion de topic.
    #[tracing::instrument(skip_all, fields(operation = "topics.decide_topic_suggestion"))]
    pub fn decide_topic_suggestion_use_case(
        &self,
        input: &crate::DecideTopicSuggestionInput,
    ) -> Result<ApplicationResult<TopicSuggestion>, AppError> {
        let suggestion = match input.decision {
            crate::TopicSuggestionDecision::Accept => {
                self.accept_topic_suggestion(&input.suggestion_reference)?
            }
            crate::TopicSuggestionDecision::Reject => {
                self.reject_topic_suggestion(&input.suggestion_reference)?
            }
        };
        Ok(ApplicationResult::ok(suggestion))
    }

    /// Cas d'usage typé de démarrage d'une itération de revue pour les suggestions de topics.
    #[tracing::instrument(skip_all, fields(operation = "topics.start_topic_suggestion_review"))]
    pub fn start_topic_suggestion_review_use_case(
        &self,
        input: &crate::StartTopicSuggestionReviewInput,
    ) -> Result<ApplicationResult<ReviewIteration>, AppError> {
        self.start_topic_suggestion_review_iteration(
            input.session_reference.as_deref(),
            input.course_reference.as_deref(),
        )
        .map(ApplicationResult::ok)
    }

    /// Accepte une suggestion et matérialise son rattachement dans une transaction SQLite.
    pub fn accept_topic_suggestion(&self, reference: &str) -> Result<TopicSuggestion, AppError> {
        let suggestion = self.resolve_topic_suggestion(reference)?;
        self.ensure_operations_allowed_on(ProcessingTarget::Session(suggestion.target_session_id))?;
        let proposed_topic = if let Some(label) = suggestion.suggested_label.as_deref() {
            let session = self.resolve_session(&suggestion.target_session_id.to_string())?;
            // Le store rattache la séance au topic approuvé qui porte déjà ce label.
            let (topic, _) = self.proposed_topic_for_label(session.course_id, label, &[])?;
            Some(topic)
        } else {
            None
        };
        Ok(self.repository.accept_topic_suggestion(suggestion.id, proposed_topic.as_ref())?)
    }

    /// Rejette une suggestion sans modifier le topic ni les associations existantes.
    pub fn reject_topic_suggestion(&self, reference: &str) -> Result<TopicSuggestion, AppError> {
        let suggestion = self.resolve_topic_suggestion(reference)?;
        self.ensure_operations_allowed_on(ProcessingTarget::Session(suggestion.target_session_id))?;
        Ok(self.repository.reject_topic_suggestion(suggestion.id)?)
    }

    /// Démarre la revue itérative générique pour les suggestions d'une séance ou d'un cours.
    /// Une seule itération ouverte est permise dans le vault ; les choix restent provisoires.
    pub fn start_topic_suggestion_review_iteration(
        &self,
        session_reference: Option<&str>,
        course_reference: Option<&str>,
    ) -> Result<ReviewIteration, AppError> {
        if let Some(current) = self.repository.current_review_iteration()? {
            return Err(super::review_iterations::review_iteration_already_open(&current).into());
        }
        let session =
            session_reference.map(|reference| self.resolve_session(reference)).transpose()?;
        if session.is_some() && course_reference.is_some() {
            let explicit_course = self.resolve_course(course_reference.unwrap_or_default())?;
            if Some(explicit_course.id) != session.as_ref().map(|value| value.course_id) {
                return Err(CoreError::Conflict(
                    "la séance et le cours fournis ne correspondent pas".to_owned(),
                )
                .into());
            }
        }
        let course = match session.as_ref() {
            Some(session) => self.repository.get_course(session.course_id)?.ok_or_else(|| {
                CoreError::NotFound {
                    entity: "cours de la séance",
                    reference: session.course_id.to_string(),
                }
            })?,
            None => self.resolve_course_for_context(course_reference)?,
        };
        ensure_course_accepts_operations(&course)?;
        let mut suggestions = self
            .repository
            .list_topic_suggestions(Some(course.id), Some(TopicSuggestionState::Pending))?;
        if let Some(session) = session.as_ref() {
            suggestions.retain(|suggestion| suggestion.target_session_id == session.id);
        }
        if suggestions.is_empty() {
            return Err(CoreError::NotFound {
                entity: "suggestion topic en attente",
                reference: session
                    .as_ref()
                    .map_or_else(|| course.name.clone(), |value| value.title.clone()),
            }
            .into());
        }
        let options = vec![
            ReviewOption::new(
                "accept",
                "Accepter",
                Some("Appliquer la proposition à la taxonomie du cours".to_owned()),
                true,
            )?,
            ReviewOption::new(
                "reject",
                "Rejeter",
                Some("Conserver la décision de rejet dans l'historique".to_owned()),
                false,
            )?,
            ReviewOption::new(
                "defer",
                "Reporter",
                Some("Ne rien appliquer ; la suggestion restera en attente".to_owned()),
                false,
            )?,
            ReviewOption::new(
                "respond",
                "Donner un avis",
                Some(
                    "Conserver un commentaire humain dans l'historique de cette itération"
                        .to_owned(),
                ),
                false,
            )?,
        ];
        let mut items = Vec::with_capacity(suggestions.len());
        for suggestion in suggestions {
            let title = suggestion.suggested_label.clone().unwrap_or_else(|| {
                format!(
                    "Associer à la notion {}",
                    suggestion
                        .suggested_topic_id
                        .map_or_else(|| "inconnue".to_owned(), |id| id.short_ref())
                )
            });
            let summary = format!(
                "Confiance indicative : {:.0} % · {}",
                suggestion.confidence * 100.0,
                suggestion.reason
            );
            let details = serde_json::json!({
                "suggestion_id": suggestion.id.to_string(),
                "session_id": suggestion.target_session_id.to_string(),
                "suggested_topic_id": suggestion.suggested_topic_id.map(|id| id.to_string()),
                "suggested_label": suggestion.suggested_label,
                "confidence": suggestion.confidence,
                "reason": suggestion.reason,
                "evidence": suggestion.evidence,
                "model_run_id": suggestion.model_run_id,
            });
            items.push(ReviewIterationItem::new(
                suggestion.id.to_string(),
                "topic_suggestion",
                title,
                summary,
                details,
                options.clone(),
            )?);
        }
        let scope_type = if session.is_some() { "session" } else { "course" };
        let scope_ref =
            session.as_ref().map_or_else(|| course.id.to_string(), |value| value.id.to_string());
        let scope_title =
            session.as_ref().map_or_else(|| course.name.clone(), |value| value.title.clone());
        let iteration = ReviewIteration::new(
            "topic_suggestions",
            scope_type,
            scope_ref,
            format!("Revue des suggestions de notions — {scope_title}"),
            items,
        )?;
        self.repository.create_review_iteration(&iteration)?;
        Ok(iteration)
    }

    pub(super) fn apply_topic_suggestion_iteration(
        &self,
        iteration: &ReviewIteration,
    ) -> Result<(), AppError> {
        let mut actions = Vec::new();
        // Notions que les actions précédentes du lot vont créer : leurs slugs comptent.
        let mut created: Vec<Topic> = Vec::new();
        for item in &iteration.items {
            let suggestion_id = item.item_ref.parse::<nemo_domain::TopicSuggestionId>()?;
            match item.selected_option.as_deref() {
                Some("accept") | Some("reject") => {
                    let suggestion = self
                        .repository
                        .get_topic_suggestion(suggestion_id)?
                        .ok_or_else(|| CoreError::NotFound {
                            entity: "suggestion topic",
                            reference: item.item_ref.clone(),
                        })?;
                    self.ensure_operations_allowed_on(ProcessingTarget::Session(
                        suggestion.target_session_id,
                    ))?;
                    let (action, proposed_topic) = if item.selected_option.as_deref()
                        == Some("reject")
                    {
                        (TopicSuggestionReviewActionKind::Reject, None)
                    } else if suggestion.state == TopicSuggestionState::Accepted
                        || suggestion.suggested_topic_id.is_some()
                    {
                        (TopicSuggestionReviewActionKind::Accept, None)
                    } else {
                        let label = suggestion.suggested_label.as_deref().ok_or_else(|| {
                                CoreError::Conflict("la suggestion ne propose aucun libellé ; relis-la avec `nemo topics suggestions`".to_owned())
                            })?;
                        let session =
                            self.resolve_session(&suggestion.target_session_id.to_string())?;
                        let (topic, _) =
                            self.proposed_topic_for_label(session.course_id, label, &created)?;
                        created.push(topic.clone());
                        (TopicSuggestionReviewActionKind::Accept, Some(topic))
                    };
                    actions.push(TopicSuggestionReviewAction {
                        suggestion_id,
                        action,
                        proposed_topic,
                    });
                }
                Some("defer") | Some("respond") => {}
                Some(other) => {
                    return Err(CoreError::Conflict(format!(
                        "choix non pris en charge par l'adaptateur de notions : {other}"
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
        if !actions.is_empty() {
            self.repository.apply_topic_suggestion_review_actions(&actions)?;
        }
        Ok(())
    }
}

/// Vrai si le nom ou un alias de `existing` égale (casse et accents ignorés) le nom du label
/// proposé. Le slug simplifié ne compte pas : `C++` et `C#` partagent le slug `c` sans
/// être la même notion.
fn topic_terms_match(existing: &Topic, name: &str) -> bool {
    std::iter::once(existing.name.as_str())
        .chain(existing.aliases.iter().map(String::as_str))
        .any(|term| nemo_search::same_term(term, name))
}

/// Entrées déterministes d'une suggestion de topics, communes au run et à la
/// mesure de sa charge.
struct TopicSuggestionContext {
    session: Session,
    course: Course,
    packet: DigestPreparedPacket,
    input: TopicSuggestionsInput,
    input_value: serde_json::Value,
}

impl NemoApp {
    /// Topic à créer pour un label proposé, avec l'éventuel topic approuvé qui le porte
    /// déjà (même nom ou même alias, casse ignorée ; jamais le seul slug simplifié). Dans
    /// ce cas le store rattache au lieu de créer ; sinon son slug est unique dans le cours
    /// et parmi les notions `pending` du même lot (référence courte pour un nom sans
    /// lettre latine ou un slug déjà pris).
    fn proposed_topic_for_label(
        &self,
        course_id: nemo_domain::CourseId,
        label: &str,
        pending: &[Topic],
    ) -> Result<(Topic, Option<nemo_domain::TopicId>), AppError> {
        let mut topic = Topic::new(course_id, label, slugify(label), None, Vec::new(), None)?;
        let existing = self.repository.list_topics(course_id)?.into_iter().find(|existing| {
            existing.review_state == nemo_domain::TopicReviewState::Approved
                && topic_terms_match(existing, &topic.name)
        });
        match existing {
            Some(existing) => {
                topic.slug = existing.slug;
                Ok((topic, Some(existing.id)))
            }
            None => {
                topic.slug = self.unique_topic_slug_among(&topic, pending)?;
                Ok((topic, None))
            }
        }
    }

    fn prepare_topic_suggestion_input(
        &self,
        session_reference: &str,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<TopicSuggestionContext, AppError> {
        let session = self.resolve_session(session_reference)?;
        if session.status == SessionStatus::Archived {
            return Err(super::resource_helpers::archived_session_refusal(
                &session,
                "impossible d'y suggérer des notions",
            ));
        }
        let course = self.repository.get_course(session.course_id)?.ok_or_else(|| {
            CoreError::NotFound { entity: "cours", reference: session.course_id.to_string() }
        })?;
        if course.status == CourseStatus::Archived {
            return Err(super::resource_helpers::archived_course_refusal(
                &course,
                "on ne peut pas y suggérer de notions",
            ));
        }

        // Même préparation déterministe que le digest (sources et bornes
        // identiques), sans remplacer le paquet actif de la séance.
        let packet = self.prepare_digest_context_without_activation(
            &session.id.to_string(),
            nemo_config::defaults().document_extraction.ocr,
            &nemo_config::defaults().document_extraction.ocr_languages,
        )?;
        progress(ExecutionProgress::activity(format!(
            "Contexte de notions prêt : {} extrait(s)",
            packet.chunks.len(),
        )));
        if packet.chunks.is_empty() {
            return Err(CoreError::Conflict(format!(
                "aucun extrait exploitable pour proposer des notions : {} ; aucun appel IA n'a été effectué",
                packet.empty_packet_advice()
            ))
            .into());
        }
        let existing_topics = self.repository.list_topics(course.id)?;
        let input = TopicSuggestionsInput {
            session_id: packet.session_id.clone(),
            session_title: packet.session_title.clone(),
            authorized_topics: existing_topics
                .iter()
                .map(|topic| TopicContext {
                    id: topic.id.to_string(),
                    name: topic.name.clone(),
                    slug: topic.slug.clone(),
                    aliases: topic.aliases.clone(),
                    description: topic.description.clone(),
                })
                .collect(),
            chunks: packet.chunks.clone(),
        };
        let input_value = input.to_value()?;
        Ok(TopicSuggestionContext { session, course, packet, input, input_value })
    }

    /// Charge d'une suggestion de topics, mesurée sans appel ni écriture. `None`
    /// quand des entrées identiques seraient servies par un résultat déjà calculé.
    pub fn inspect_topic_suggestions_workload(
        &self,
        session_reference: &str,
        recompute: bool,
        route: nemo_ai::AiRoute<'_>,
    ) -> Result<Option<crate::AiWorkload>, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        let context = self.prepare_topic_suggestion_input(session_reference, &mut no_progress)?;
        let strategy = TopicSuggestionsStrategy::new(context.input, route.profile.temperature);
        if !recompute && route.has_completed_result(&self.vault, &strategy, &context.input_value)? {
            return Ok(None);
        }
        let plan = route.plan(&strategy, &context.input_value)?;
        Ok(Some(crate::AiWorkload::from_plan(&plan)))
    }
}
